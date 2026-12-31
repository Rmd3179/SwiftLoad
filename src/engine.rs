// Multi-connection HTTP(S) download engine with resume, retries and rate limiting.
//
// Layout of a download on disk (next to the final file):
//   <final>             finished file
//   <final>.swiftload.part    sparse part file (written by workers at their offsets)
//   <final>.swiftload.state   JSON resume state: segment table + validators

use futures_util::stream::FuturesUnordered;
use futures_util::StreamExt;
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, ETAG, IF_RANGE,
    LAST_MODIFIED, RANGE,
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

use crate::config::unique_path_for;

pub const PART_SUFFIX: &str = ".swiftload.part";
pub const STATE_SUFFIX: &str = ".swiftload.state";

const MIN_SEGMENT: u64 = 256 * 1024;
const MAX_ATTEMPTS: u32 = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Metadata {
        id: String,
        name: String,
        path: String,
        total: Option<u64>,
        /// Whether the server supports byte ranges (segmented / resumable).
        ranged: bool,
    },
    Progress {
        id: String,
        downloaded: u64,
        total: Option<u64>,
        speed_bps: f64,
        eta_secs: Option<u64>,
    },
    Paused {
        id: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Completed {
        id: String,
        name: String,
        path: String,
        size: u64,
    },
    Failed {
        id: String,
        error: String,
        downloaded: u64,
        total: Option<u64>,
    },
}

#[derive(Debug, Clone)]
pub struct StartRequest {
    pub id: String,
    pub url: String,
    pub dir: PathBuf,
    pub preferred_name: String,
    pub connections: u32,
    /// Known final path (resume / retry); None for a brand new download.
    pub final_path: Option<PathBuf>,
}

enum EngineCmd {
    Start(StartRequest),
    Pause { id: String },
    Remove { id: String, path: Option<String> },
    SetSpeedLimit(Option<u64>),
    Shutdown,
}

/// Handle to the engine thread.
pub struct Engine {
    cmd_tx: UnboundedSender<EngineCmd>,
    pub events: std::sync::mpsc::Receiver<EngineEvent>,
}

impl Engine {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = unbounded_channel();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("swiftload-engine".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .thread_name("swiftload-worker")
                    .build()
                {
                    Ok(rt) => rt,
                    Err(_) => return,
                };
                rt.block_on(engine_main(cmd_rx, evt_tx));
            });
        Self {
            cmd_tx,
            events: evt_rx,
        }
    }

    pub fn start(&self, req: StartRequest) {
        let _ = self.cmd_tx.send(EngineCmd::Start(req));
    }

    pub fn pause(&self, id: &str) {
        let _ = self.cmd_tx.send(EngineCmd::Pause { id: id.to_string() });
    }

    /// Ask the engine to drop a download and its partial file. Reserved for the delete action.
    #[allow(dead_code)]
    pub fn remove(&self, id: &str, path: Option<String>) {
        let _ = self.cmd_tx.send(EngineCmd::Remove {
            id: id.to_string(),
            path,
        });
    }

    pub fn set_speed_limit(&self, bps: Option<u64>) {
        let _ = self.cmd_tx.send(EngineCmd::SetSpeedLimit(bps));
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(EngineCmd::Shutdown);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ---------------------------------------------------------------------------
// Rate limiter (shared token bucket across all connections)

struct Bucket {
    tokens: f64,
    last: Instant,
}

pub struct RateLimiter {
    limit_bps: AtomicU64, // 0 = unlimited
    bucket: Mutex<Bucket>,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            limit_bps: AtomicU64::new(0),
            bucket: Mutex::new(Bucket {
                tokens: 0.0,
                last: Instant::now(),
            }),
        }
    }

    fn set_limit(&self, bps: Option<u64>) {
        self.limit_bps.store(bps.unwrap_or(0), Ordering::Relaxed);
        let mut b = self.bucket.lock().unwrap();
        b.tokens = 0.0;
        b.last = Instant::now();
    }

    async fn acquire(&self, bytes: u64, token: &CancellationToken) -> bool {
        loop {
            if token.is_cancelled() {
                return false;
            }
            let limit = self.limit_bps.load(Ordering::Relaxed);
            if limit == 0 {
                return true;
            }
            let need = bytes as f64;
            let capacity = (limit as f64 * 0.25).max(need);
            let wait = {
                let mut b = self.bucket.lock().unwrap();
                let now = Instant::now();
                let elapsed = now.duration_since(b.last).as_secs_f64();
                b.last = now;
                b.tokens = (b.tokens + elapsed * limit as f64).min(capacity);
                if b.tokens >= need {
                    b.tokens -= need;
                    return true;
                }
                (need - b.tokens) / limit as f64
            };
            let wait = Duration::from_secs_f64(wait.min(0.25));
            tokio::select! {
                _ = token.cancelled() => return false,
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Engine main loop

async fn engine_main(
    mut cmd_rx: UnboundedReceiver<EngineCmd>,
    evt_tx: std::sync::mpsc::Sender<EngineEvent>,
) {
    let client = match reqwest::Client::builder()
        .user_agent(format!("SwiftLoad/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::limited(10))
        .pool_max_idle_per_host(24)
        .build()
    {
        Ok(c) => c,
        Err(_) => return,
    };
    let limiter = Arc::new(RateLimiter::new());
    let paths: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut tasks: HashMap<String, (CancellationToken, tokio::task::JoinHandle<()>)> =
        HashMap::new();

    while let Some(cmd) = cmd_rx.recv().await {
        // Drop handles of tasks that already finished (their events are in the channel).
        tasks.retain(|_, (_, handle)| !handle.is_finished());
        match cmd {
            EngineCmd::Start(req) => {
                let id = req.id.clone();
                let mut previous: Option<tokio::task::JoinHandle<()>> = None;
                if let Some((old_token, old_handle)) = tasks.remove(&id) {
                    old_token.cancel();
                    previous = Some(old_handle);
                }
                let token = CancellationToken::new();
                let task_token = token.clone();
                let client = client.clone();
                let limiter = limiter.clone();
                let evt = evt_tx.clone();
                let paths = paths.clone();
                let handle = tokio::spawn(async move {
                    if let Some(prev) = previous {
                        let _ = prev.await;
                    }
                    run_download(req, client, limiter, task_token, evt, paths).await;
                });
                tasks.insert(id, (token, handle));
            }
            EngineCmd::Pause { id } => {
                // Keep the task entry: a following Start or Remove cancels and awaits
                // the same handle, so state is saved before any cleanup happens.
                if let Some((token, _)) = tasks.get(&id) {
                    token.cancel();
                }
            }
            EngineCmd::Remove { id, path } => {
                let had_task = tasks.remove(&id);
                if let Some((token, _)) = &had_task {
                    token.cancel();
                }
                let handle = had_task.map(|(_, h)| h);
                let known = paths.lock().unwrap().remove(&id);
                let target = path.map(PathBuf::from).or(known);
                tokio::spawn(async move {
                    if let Some(h) = handle {
                        let _ = h.await;
                    }
                    if let Some(p) = target {
                        cleanup_partial(&p);
                    }
                });
            }
            EngineCmd::SetSpeedLimit(bps) => limiter.set_limit(bps),
            EngineCmd::Shutdown => {
                for (_, (token, _)) in tasks.drain() {
                    token.cancel();
                }
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Errors

#[derive(Debug, Clone)]
enum EngineError {
    Cancelled,
    Retryable(String),
    Fatal(String),
    FileChanged,
}

impl EngineError {
    fn message(&self) -> String {
        match self {
            EngineError::Cancelled => "已取消".into(),
            EngineError::Retryable(m) => m.clone(),
            EngineError::Fatal(m) => m.clone(),
            EngineError::FileChanged => "服务器文件已变化".into(),
        }
    }
}

fn is_retryable_status(code: u16) -> bool {
    code == 408 || code == 429 || code >= 500
}

fn friendly_status(status: StatusCode) -> String {
    match status.as_u16() {
        401 => "需要登录 (401)".into(),
        403 => "访问被拒绝 (403)".into(),
        404 => "未找到 (404)".into(),
        410 => "链接已过期 (410)".into(),
        416 => "服务器文件已变化 (416)".into(),
        code => format!("服务器拒绝请求 ({code})"),
    }
}

fn map_reqwest(e: &reqwest::Error) -> EngineError {
    if e.is_timeout() {
        EngineError::Retryable("连接超时".into())
    } else if e.is_connect() {
        EngineError::Retryable("无法连接服务器".into())
    } else {
        EngineError::Retryable("连接中断".into())
    }
}

fn io_err(e: std::io::Error) -> EngineError {
    EngineError::Fatal(format!("磁盘错误：{e}"))
}

// ---------------------------------------------------------------------------
// Resume state

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Segment {
    start: u64,
    end: u64, // exclusive
    done: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ResumeState {
    url: String,
    total: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    final_name: String,
    segments: Vec<Segment>,
}

pub fn part_path_for(final_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}{}", final_path.display(), PART_SUFFIX))
}

fn state_path_for(final_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}{}", final_path.display(), STATE_SUFFIX))
}

fn load_state(path: &Path) -> Option<ResumeState> {
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn save_state(session: &Session) {
    let segments = session.segments.lock().unwrap().clone();
    let state = ResumeState {
        url: session.url.clone(),
        total: session.total,
        etag: session.etag.clone(),
        last_modified: session.last_modified.clone(),
        final_name: session.final_name.clone(),
        segments,
    };
    if let Ok(bytes) = serde_json::to_vec(&state) {
        let tmp = session.state_path.with_extension("state.tmp");
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(&tmp, &session.state_path);
        }
    }
}

/// Remove part + state files of a download.
pub fn cleanup_partial(final_path: &Path) {
    let _ = fs::remove_file(part_path_for(final_path));
    let _ = fs::remove_file(state_path_for(final_path));
}

// ---------------------------------------------------------------------------
// Session

struct Session {
    id: String,
    url: String,
    total: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    final_path: PathBuf,
    final_name: String,
    part_path: PathBuf,
    state_path: PathBuf,
    connections: usize,
    segments: Mutex<Vec<Segment>>,
    downloaded: AtomicU64,
    queue: Mutex<VecDeque<usize>>,
}

impl Session {
    fn new_segmented(
        id: &str,
        url: String,
        total: u64,
        validators: (Option<String>, Option<String>),
        final_path: PathBuf,
        connections: u32,
    ) -> Self {
        let (etag, last_modified) = validators;
        let final_name = final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download.bin")
            .to_string();
        let wanted = connections.clamp(1, 16) as u64;
        let max_segments = (total / MIN_SEGMENT).max(1);
        let n = wanted.min(max_segments).max(1);
        let base = total / n;
        let rem = total % n;
        let mut segments = Vec::with_capacity(n as usize);
        let mut start = 0u64;
        for i in 0..n {
            let len = base + if i < rem { 1 } else { 0 };
            segments.push(Segment {
                start,
                end: start + len,
                done: 0,
            });
            start += len;
        }
        let queue: VecDeque<usize> = (0..segments.len()).collect();
        Self {
            id: id.to_string(),
            url,
            total,
            etag,
            last_modified,
            part_path: part_path_for(&final_path),
            state_path: state_path_for(&final_path),
            final_path,
            final_name,
            connections: connections.clamp(1, 16) as usize,
            segments: Mutex::new(segments),
            downloaded: AtomicU64::new(0),
            queue: Mutex::new(queue),
        }
    }

    fn from_state(id: &str, state: ResumeState, final_path: PathBuf, connections: u32) -> Self {
        let downloaded: u64 = state.segments.iter().map(|s| s.done).sum();
        let queue: VecDeque<usize> = state
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.done < s.end - s.start)
            .map(|(i, _)| i)
            .collect();
        Self {
            id: id.to_string(),
            url: state.url,
            total: state.total,
            etag: state.etag,
            last_modified: state.last_modified,
            part_path: part_path_for(&final_path),
            state_path: state_path_for(&final_path),
            final_path,
            final_name: state.final_name,
            connections: connections.clamp(1, 16) as usize,
            segments: Mutex::new(state.segments),
            downloaded: AtomicU64::new(downloaded),
            queue: Mutex::new(queue),
        }
    }

    fn init_part(&self) -> Result<(), String> {
        let f = fs::File::create(&self.part_path)
            .map_err(|e| format!("无法创建分片文件：{e}"))?;
        f.set_len(self.total)
            .map_err(|e| format!("无法预留磁盘空间：{e}"))?;
        drop(f);
        save_state(self);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Probing

struct ProbeResult {
    total: Option<u64>,
    ranged: bool,
    etag: Option<String>,
    last_modified: Option<String>,
    server_name: Option<String>,
}

fn header_string(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn probe(
    client: &reqwest::Client,
    url: &str,
    token: &CancellationToken,
) -> Result<ProbeResult, EngineError> {
    let mut attempt = 0u32;
    loop {
        if token.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        let request = client
            .get(url)
            .header(RANGE, "bytes=0-0")
            .header(ACCEPT_ENCODING, "identity");
        let sent = tokio::select! {
            _ = token.cancelled() => return Err(EngineError::Cancelled),
            r = tokio::time::timeout(PROBE_TIMEOUT, request.send()) => r,
        };
        let outcome: Result<ProbeResult, EngineError> = match sent {
            Err(_) => Err(EngineError::Retryable("服务器无响应".into())),
            Ok(Err(e)) => Err(map_reqwest(&e)),
            Ok(Ok(resp)) => {
                let status = resp.status();
                let headers = resp.headers().clone();
                if status == StatusCode::PARTIAL_CONTENT {
                    let parsed = headers
                        .get(CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_content_range);
                    match parsed.and_then(|(_, _, total)| total) {
                        Some(total) => Ok(ProbeResult {
                            total: Some(total),
                            ranged: true,
                            etag: header_string(&headers, ETAG),
                            last_modified: header_string(&headers, LAST_MODIFIED),
                            server_name: parse_content_disposition(&headers),
                        }),
                        None => Ok(ProbeResult {
                            total: None,
                            ranged: false,
                            etag: None,
                            last_modified: None,
                            server_name: parse_content_disposition(&headers),
                        }),
                    }
                } else if status.is_success() {
                    // Range not supported (or tiny file): one sequential stream.
                    let total =
                        header_string(&headers, CONTENT_LENGTH).and_then(|s| s.parse::<u64>().ok());
                    Ok(ProbeResult {
                        total,
                        ranged: false,
                        etag: None,
                        last_modified: None,
                        server_name: parse_content_disposition(&headers),
                    })
                } else if status == StatusCode::RANGE_NOT_SATISFIABLE {
                    let total = headers
                        .get(CONTENT_RANGE)
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_content_range)
                        .and_then(|(_, _, t)| t);
                    match total {
                        Some(0) => Ok(ProbeResult {
                            total: Some(0),
                            ranged: true,
                            etag: header_string(&headers, ETAG),
                            last_modified: header_string(&headers, LAST_MODIFIED),
                            server_name: parse_content_disposition(&headers),
                        }),
                        _ => Err(EngineError::Fatal(
                            "The server rejected the download request".into(),
                        )),
                    }
                } else if is_retryable_status(status.as_u16()) {
                    Err(EngineError::Retryable(format!(
                        "服务器错误 ({})",
                        status.as_u16()
                    )))
                } else {
                    Err(EngineError::Fatal(friendly_status(status)))
                }
            }
        };
        match outcome {
            Ok(p) => return Ok(p),
            Err(EngineError::Retryable(msg)) if attempt + 1 < MAX_ATTEMPTS => {
                attempt += 1;
                let wait = Duration::from_millis(800 * (1u64 << attempt));
                tokio::select! {
                    _ = token.cancelled() => return Err(EngineError::Cancelled),
                    _ = tokio::time::sleep(wait) => {}
                }
                let _ = msg;
            }
            Err(e) => return Err(e),
        }
    }
}

/// "bytes 0-99/12345" -> (0, 99, Some(12345)); "bytes */0" -> (0, 0, Some(0))
fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let total = if total_part.trim() == "*" {
        None
    } else {
        Some(total_part.trim().parse::<u64>().ok()?)
    };
    if range_part.trim() == "*" {
        return Some((0, 0, total));
    }
    let (s, e) = range_part.split_once('-')?;
    Some((
        s.trim().parse::<u64>().ok()?,
        e.trim().parse::<u64>().ok()?,
        total,
    ))
}

fn parse_content_disposition(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_DISPOSITION)?.to_str().ok()?;
    for part in value.split(';').skip(1) {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("filename*=") {
            let rest = rest.trim_matches('"');
            if let Some((_, encoded)) = rest.split_once("''") {
                return Some(percent_decode(encoded));
            }
            return Some(percent_decode(rest));
        }
    }
    for part in value.split(';').skip(1) {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("filename=") {
            let name = rest.trim().trim_matches('"').trim_matches('\'');
            if !name.is_empty() {
                return Some(percent_decode(name));
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn sanitize_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c| c == '.' || c == ' ').to_string();
    let mut out: String = cleaned.chars().take(180).collect();
    if out.is_empty() {
        out = "download.bin".into();
    }
    out
}

// ---------------------------------------------------------------------------
// Run a single download task

async fn run_download(
    req: StartRequest,
    client: reqwest::Client,
    limiter: Arc<RateLimiter>,
    token: CancellationToken,
    evt_tx: std::sync::mpsc::Sender<EngineEvent>,
    paths: Arc<Mutex<HashMap<String, PathBuf>>>,
) {
    let id = req.id.clone();

    // --- Resume from an existing state file, if there is one -----------------
    let mut resumed: Option<(PathBuf, ResumeState)> = None;
    if let Some(fp) = &req.final_path {
        if let Some(state) = load_state(&state_path_for(fp)) {
            let part = part_path_for(fp);
            let ok_len = fs::metadata(&part)
                .map(|m| m.len() == state.total)
                .unwrap_or(false);
            let sane = state.total > 0
                && !state.segments.is_empty()
                && state
                    .segments
                    .iter()
                    .all(|s| s.start <= s.end && s.end <= state.total && s.done <= s.end - s.start);
            if ok_len && sane {
                resumed = Some((fp.clone(), state));
            }
        }
    }

    if let Some((final_path, state)) = resumed {
        paths.lock().unwrap().insert(id.clone(), final_path.clone());
        let total = state.total;
        let name = state.final_name.clone();
        let session = Session::from_state(&id, state, final_path, req.connections);
        let _ = evt_tx.send(EngineEvent::Metadata {
            id: id.clone(),
            name: session.final_name.clone(),
            path: session.final_path.to_string_lossy().to_string(),
            total: Some(total),
            ranged: true,
        });
        if total == 0 {
            finalize_empty(&session.final_path, &session.final_name, &id, &evt_tx);
            return;
        }
        let _ = name;
        run_segmented(session, &client, &limiter, &token, &evt_tx).await;
        return;
    }

    // --- Fresh download: probe -------------------------------------------------
    let probe = match probe(&client, &req.url, &token).await {
        Ok(p) => p,
        Err(EngineError::Cancelled) => return,
        Err(e) => {
            let _ = evt_tx.send(EngineEvent::Failed {
                id,
                error: e.message(),
                downloaded: 0,
                total: None,
            });
            return;
        }
    };

    let dir = match &req.final_path {
        Some(fp) => fp
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| req.dir.clone()),
        None => req.dir.clone(),
    };
    let preferred = req
        .final_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| req.preferred_name.clone());
    let wanted_name = sanitize_name(probe.server_name.as_deref().unwrap_or(&preferred));
    if let Err(e) = fs::create_dir_all(&dir) {
        let _ = evt_tx.send(EngineEvent::Failed {
            id,
            error: format!("无法创建下载文件夹：{e}"),
            downloaded: 0,
            total: probe.total,
        });
        return;
    }
    let final_path = unique_path_for(&dir, &wanted_name);
    let final_name = final_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&wanted_name)
        .to_string();
    paths.lock().unwrap().insert(id.clone(), final_path.clone());

    let _ = evt_tx.send(EngineEvent::Metadata {
        id: id.clone(),
        name: final_name.clone(),
        path: final_path.to_string_lossy().to_string(),
        total: probe.total,
        ranged: probe.ranged,
    });

    if probe.total == Some(0) {
        finalize_empty(&final_path, &final_name, &id, &evt_tx);
        return;
    }

    if probe.ranged {
        let total = probe.total.unwrap_or(0);
        let session = Session::new_segmented(
            &id,
            req.url.clone(),
            total,
            (probe.etag.clone(), probe.last_modified.clone()),
            final_path,
            req.connections,
        );
        if let Err(e) = session.init_part() {
            let _ = evt_tx.send(EngineEvent::Failed {
                id,
                error: e,
                downloaded: 0,
                total: Some(total),
            });
            return;
        }
        if token.is_cancelled() {
            cleanup_partial(&session.final_path);
            return;
        }
        run_segmented(session, &client, &limiter, &token, &evt_tx).await;
    } else {
        let info = SingleInfo {
            id: id.clone(),
            url: req.url.clone(),
            final_path,
            total_hint: probe.total,
        };
        run_single(info, &client, &limiter, &token, &evt_tx).await;
    }
}

fn finalize_empty(
    final_path: &Path,
    final_name: &str,
    id: &str,
    evt_tx: &std::sync::mpsc::Sender<EngineEvent>,
) {
    match fs::write(final_path, []) {
        Ok(()) => {
            let _ = evt_tx.send(EngineEvent::Completed {
                id: id.to_string(),
                name: final_name.to_string(),
                path: final_path.to_string_lossy().to_string(),
                size: 0,
            });
        }
        Err(e) => {
            let _ = evt_tx.send(EngineEvent::Failed {
                id: id.to_string(),
                error: format!("无法写入文件：{e}"),
                downloaded: 0,
                total: Some(0),
            });
        }
    }
}

fn finalize_file(part: &Path, final_path: &Path) -> Result<(PathBuf, String), String> {
    let mut target = final_path.to_path_buf();
    if target.exists() {
        let dir = target
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("download")
            .to_string();
        target = unique_path_for(&dir, &name);
    }
    fs::rename(part, &target).map_err(|e| format!("无法完成文件写入：{e}"))?;
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download")
        .to_string();
    Ok((target, name))
}

fn finalize_segmented(session: Arc<Session>, evt_tx: &std::sync::mpsc::Sender<EngineEvent>) {
    match finalize_file(&session.part_path, &session.final_path) {
        Ok((path, name)) => {
            let _ = fs::remove_file(&session.state_path);
            let _ = evt_tx.send(EngineEvent::Completed {
                id: session.id.clone(),
                name,
                path: path.to_string_lossy().to_string(),
                size: session.total,
            });
        }
        Err(e) => {
            let _ = evt_tx.send(EngineEvent::Failed {
                id: session.id.clone(),
                error: e,
                downloaded: session.downloaded.load(Ordering::Relaxed),
                total: Some(session.total),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Segmented download (the main path)

async fn run_segmented(
    session: Session,
    client: &reqwest::Client,
    limiter: &Arc<RateLimiter>,
    token: &CancellationToken,
    evt_tx: &std::sync::mpsc::Sender<EngineEvent>,
) {
    let id = session.id.clone();
    let total = session.total;

    if session.downloaded.load(Ordering::Relaxed) >= total {
        finalize_segmented(Arc::new(session), evt_tx);
        return;
    }

    let session = Arc::new(session);
    let session_cancel = token.child_token();

    let mut workers = FuturesUnordered::new();
    let pending = session.queue.lock().unwrap().len();
    let worker_count = session.connections.min(pending).max(1);
    for _ in 0..worker_count {
        workers.push(worker_loop(
            session.clone(),
            client.clone(),
            limiter.clone(),
            session_cancel.clone(),
        ));
    }

    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_bytes = session.downloaded.load(Ordering::Relaxed);
    let mut last_time = Instant::now();
    let mut speed_ema = 0.0f64;
    let mut first_error: Option<EngineError> = None;
    let mut save_counter = 0u32;

    loop {
        tokio::select! {
            _ = token.cancelled() => {
                session_cancel.cancel();
                while workers.next().await.is_some() {}
                save_state(&session);
                let _ = evt_tx.send(EngineEvent::Paused {
                    id,
                    downloaded: session.downloaded.load(Ordering::Relaxed),
                    total: Some(total),
                });
                return;
            }
            res = workers.next(), if !workers.is_empty() => {
                match res {
                    Some(Ok(())) => {
                        if workers.is_empty() {
                            break;
                        }
                    }
                    Some(Err(e)) => {
                        first_error = Some(e);
                        session_cancel.cancel();
                        while workers.next().await.is_some() {}
                        break;
                    }
                    None => break,
                }
            }
            _ = ticker.tick() => {
                let now = Instant::now();
                let downloaded = session.downloaded.load(Ordering::Relaxed);
                let dt = now.duration_since(last_time).as_secs_f64().max(0.001);
                let instant = downloaded.saturating_sub(last_bytes) as f64 / dt;
                speed_ema = if speed_ema <= 0.0 { instant } else { speed_ema * 0.65 + instant * 0.35 };
                last_bytes = downloaded;
                last_time = now;
                let remaining = total.saturating_sub(downloaded);
                let eta = if speed_ema > 1.0 {
                    Some((remaining as f64 / speed_ema) as u64)
                } else {
                    None
                };
                let _ = evt_tx.send(EngineEvent::Progress {
                    id: id.clone(),
                    downloaded,
                    total: Some(total),
                    speed_bps: speed_ema,
                    eta_secs: eta,
                });
                save_counter += 1;
                if save_counter % 4 == 0 {
                    save_state(&session);
                }
            }
        }
    }

    if token.is_cancelled() {
        save_state(&session);
        let _ = evt_tx.send(EngineEvent::Paused {
            id,
            downloaded: session.downloaded.load(Ordering::Relaxed),
            total: Some(total),
        });
        return;
    }

    if let Some(err) = first_error {
        let downloaded = session.downloaded.load(Ordering::Relaxed);
        match err {
            EngineError::FileChanged => {
                cleanup_partial(&session.final_path);
                let _ = evt_tx.send(EngineEvent::Failed {
                    id,
                    error: "File changed on the server — retry to download it again".into(),
                    downloaded: 0,
                    total: Some(total),
                });
            }
            EngineError::Cancelled => {
                save_state(&session);
                let _ = evt_tx.send(EngineEvent::Paused {
                    id,
                    downloaded,
                    total: Some(total),
                });
            }
            other => {
                save_state(&session);
                let _ = evt_tx.send(EngineEvent::Failed {
                    id,
                    error: other.message(),
                    downloaded,
                    total: Some(total),
                });
            }
        }
        return;
    }

    if session.downloaded.load(Ordering::Relaxed) < total {
        save_state(&session);
        let _ = evt_tx.send(EngineEvent::Failed {
            id,
            error: "Download ended before the whole file arrived".into(),
            downloaded: session.downloaded.load(Ordering::Relaxed),
            total: Some(total),
        });
        return;
    }

    finalize_segmented(session, evt_tx);
}

async fn worker_loop(
    session: Arc<Session>,
    client: reqwest::Client,
    limiter: Arc<RateLimiter>,
    token: CancellationToken,
) -> Result<(), EngineError> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&session.part_path)
        .await
        .map_err(io_err)?;
    loop {
        if token.is_cancelled() {
            return Ok(());
        }
        let next = { session.queue.lock().unwrap().pop_front() };
        let Some(idx) = next else {
            return Ok(());
        };
        let mut attempt = 0u32;
        loop {
            if token.is_cancelled() {
                return Ok(());
            }
            match fetch_segment(&session, &client, &mut file, idx, &token, &limiter).await {
                Ok(()) => break,
                Err(EngineError::Cancelled) => return Ok(()),
                Err(EngineError::Retryable(_)) if attempt + 1 < MAX_ATTEMPTS => {
                    attempt += 1;
                    let wait = Duration::from_millis(750 * (1u64 << attempt));
                    tokio::select! {
                        _ = token.cancelled() => return Ok(()),
                        _ = tokio::time::sleep(wait) => {}
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

async fn fetch_segment(
    session: &Session,
    client: &reqwest::Client,
    file: &mut tokio::fs::File,
    idx: usize,
    token: &CancellationToken,
    limiter: &RateLimiter,
) -> Result<(), EngineError> {
    let (from, to) = {
        let segs = session.segments.lock().unwrap();
        let s = &segs[idx];
        (s.start + s.done, s.end)
    };
    if from >= to {
        return Ok(());
    }
    let mut request = client
        .get(&session.url)
        .header(RANGE, format!("bytes={}-{}", from, to - 1))
        .header(ACCEPT_ENCODING, "identity");
    // Prefer a strong ETag as the If-Range validator; weak ETags are not allowed there.
    if let Some(etag) = session.etag.as_ref().filter(|e| !e.starts_with("W/")) {
        request = request.header(IF_RANGE, etag.clone());
    } else if let Some(lm) = &session.last_modified {
        request = request.header(IF_RANGE, lm.clone());
    }
    let resp = tokio::select! {
        _ = token.cancelled() => return Err(EngineError::Cancelled),
        r = tokio::time::timeout(PROBE_TIMEOUT, request.send()) => match r {
            Err(_) => return Err(EngineError::Retryable("服务器无响应".into())),
            Ok(r) => r.map_err(|e| map_reqwest(&e))?,
        },
    };
    let status = resp.status();
    if status != StatusCode::PARTIAL_CONTENT {
        return if status.is_success() {
            Err(EngineError::FileChanged)
        } else if is_retryable_status(status.as_u16()) {
            Err(EngineError::Retryable(format!(
                "服务器错误 ({})",
                status.as_u16()
            )))
        } else {
            Err(EngineError::Fatal(friendly_status(status)))
        };
    }
    if let Some((start, _end, _total)) = resp
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
    {
        if start != from {
            return Err(EngineError::Retryable(
                "The server sent an unexpected range".into(),
            ));
        }
    }

    let mut stream = resp.bytes_stream();
    let mut offset = from;
    while offset < to {
        let next = tokio::select! {
            _ = token.cancelled() => return Err(EngineError::Cancelled),
            r = tokio::time::timeout(READ_TIMEOUT, stream.next()) => match r {
                Err(_) => return Err(EngineError::Retryable("连接停滞".into())),
                Ok(None) => return Err(EngineError::Retryable("分片完成前连接关闭".into())),
                Ok(Some(Err(e))) => return Err(map_reqwest(&e)),
                Ok(Some(Ok(chunk))) => chunk,
            },
        };
        let remaining = (to - offset) as usize;
        let slice = &next[..next.len().min(remaining)];
        let n = slice.len() as u64;
        if n == 0 {
            continue;
        }
        if !limiter.acquire(n, token).await {
            return Err(EngineError::Cancelled);
        }
        file.seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(io_err)?;
        file.write_all(slice).await.map_err(io_err)?;
        offset += n;
        {
            let mut segs = session.segments.lock().unwrap();
            segs[idx].done += n;
        }
        session.downloaded.fetch_add(n, Ordering::Relaxed);
    }
    let _ = file.flush().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Single-stream fallback (server doesn't support ranges)

struct SingleInfo {
    id: String,
    url: String,
    final_path: PathBuf,
    total_hint: Option<u64>,
}

async fn run_single(
    info: SingleInfo,
    client: &reqwest::Client,
    limiter: &Arc<RateLimiter>,
    token: &CancellationToken,
    evt_tx: &std::sync::mpsc::Sender<EngineEvent>,
) {
    let part_path = part_path_for(&info.final_path);
    let request = client.get(&info.url).header(ACCEPT_ENCODING, "identity");
    let resp = tokio::select! {
        _ = token.cancelled() => return,
        r = tokio::time::timeout(PROBE_TIMEOUT, request.send()) => match r {
            Err(_) => {
                let _ = evt_tx.send(EngineEvent::Failed {
                    id: info.id, error: "服务器无响应".into(),
                    downloaded: 0, total: info.total_hint,
                });
                return;
            }
            Ok(Err(e)) => {
                let _ = evt_tx.send(EngineEvent::Failed {
                    id: info.id, error: map_reqwest(&e).message(),
                    downloaded: 0, total: info.total_hint,
                });
                return;
            }
            Ok(Ok(r)) => r,
        },
    };
    let status = resp.status();
    if !status.is_success() {
        let error = if is_retryable_status(status.as_u16()) {
            format!("服务器错误 ({})", status.as_u16())
        } else {
            friendly_status(status)
        };
        let _ = evt_tx.send(EngineEvent::Failed {
            id: info.id,
            error,
            downloaded: 0,
            total: info.total_hint,
        });
        return;
    }
    let total = resp.content_length().or(info.total_hint);
    let mut file = match tokio::fs::File::create(&part_path).await {
        Ok(f) => f,
        Err(e) => {
            let _ = evt_tx.send(EngineEvent::Failed {
                id: info.id,
                error: format!("无法创建分片文件：{e}"),
                downloaded: 0,
                total,
            });
            return;
        }
    };
    let mut stream = resp.bytes_stream();
    let mut downloaded = 0u64;
    let mut speed_ema = 0.0f64;
    let mut last_bytes = 0u64;
    let mut last_time = Instant::now();
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = token.cancelled() => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                let _ = evt_tx.send(EngineEvent::Paused { id: info.id, downloaded, total });
                return;
            }
            next = tokio::time::timeout(READ_TIMEOUT, stream.next()) => {
                match next {
                    Err(_) => {
                        drop(file);
                        let _ = fs::remove_file(&part_path);
                        let _ = evt_tx.send(EngineEvent::Failed { id: info.id, error: "连接停滞".into(), downloaded, total });
                        return;
                    }
                    Ok(None) => break,
                    Ok(Some(Err(e))) => {
                        drop(file);
                        let _ = fs::remove_file(&part_path);
                        let _ = evt_tx.send(EngineEvent::Failed { id: info.id, error: map_reqwest(&e).message(), downloaded, total });
                        return;
                    }
                    Ok(Some(Ok(chunk))) => {
                        let n = chunk.len() as u64;
                        if n == 0 { continue; }
                        if !limiter.acquire(n, token).await {
                            drop(file);
                            let _ = fs::remove_file(&part_path);
                            let _ = evt_tx.send(EngineEvent::Paused { id: info.id, downloaded, total });
                            return;
                        }
                        if let Err(e) = file.write_all(&chunk).await {
                            drop(file);
                            let _ = fs::remove_file(&part_path);
                            let _ = evt_tx.send(EngineEvent::Failed { id: info.id, error: format!("磁盘错误：{e}"), downloaded, total });
                            return;
                        }
                        downloaded += n;
                    }
                }
            }
            _ = ticker.tick() => {
                let now = Instant::now();
                let dt = now.duration_since(last_time).as_secs_f64().max(0.001);
                let instant = downloaded.saturating_sub(last_bytes) as f64 / dt;
                speed_ema = if speed_ema <= 0.0 { instant } else { speed_ema * 0.65 + instant * 0.35 };
                last_bytes = downloaded;
                last_time = now;
                let eta = match total {
                    Some(t) if speed_ema > 1.0 => Some(((t.saturating_sub(downloaded)) as f64 / speed_ema) as u64),
                    _ => None,
                };
                let _ = evt_tx.send(EngineEvent::Progress {
                    id: info.id.clone(),
                    downloaded,
                    total,
                    speed_bps: speed_ema,
                    eta_secs: eta,
                });
            }
        }
    }

    let _ = file.flush().await;
    drop(file);

    match finalize_file(&part_path, &info.final_path) {
        Ok((path, name)) => {
            let _ = evt_tx.send(EngineEvent::Completed {
                id: info.id,
                name,
                path: path.to_string_lossy().to_string(),
                size: downloaded,
            });
        }
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            let _ = evt_tx.send(EngineEvent::Failed {
                id: info.id,
                error: e,
                downloaded,
                total,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range_parsing() {
        assert_eq!(
            parse_content_range("bytes 0-0/12345"),
            Some((0, 0, Some(12345)))
        );
        assert_eq!(parse_content_range("bytes */0"), Some((0, 0, Some(0))));
        assert_eq!(
            parse_content_range("bytes 100-199/*"),
            Some((100, 199, None))
        );
        assert_eq!(parse_content_range("nonsense"), None);
    }

    #[test]
    fn content_disposition_parsing() {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=\"report final.pdf\"".parse().unwrap(),
        );
        assert_eq!(
            parse_content_disposition(&h).as_deref(),
            Some("report final.pdf")
        );
        h.insert(
            CONTENT_DISPOSITION,
            "attachment; filename*=UTF-8''caf%C3%A9.zip"
                .parse()
                .unwrap(),
        );
        assert_eq!(parse_content_disposition(&h).as_deref(), Some("café.zip"));
    }

    #[test]
    fn name_sanitizing() {
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("a<b>:c?.txt"), "a_b__c_.txt");
        assert_eq!(sanitize_name("   "), "download.bin");
    }

    #[test]
    fn segments_cover_the_file_exactly() {
        let s = Session::new_segmented(
            "dl-1",
            "https://x/f".into(),
            1_048_576,
            (None, None),
            PathBuf::from("/tmp/f"),
            8,
        );
        let segs = s.segments.lock().unwrap();
        assert_eq!(segs.len(), 4); // 1 MiB / 256 KiB
        assert_eq!(segs[0].start, 0);
        assert_eq!(segs.last().unwrap().end, 1_048_576);
        for w in segs.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }
}

#[cfg(test)]
mod net_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::thread;

    struct TestServer {
        addr: String,
        stop: Arc<AtomicBool>,
        ranges: Arc<AtomicUsize>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start(data: Vec<u8>, support_ranges: bool, throttle_ms: u64) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            let stop = Arc::new(AtomicBool::new(false));
            let ranges = Arc::new(AtomicUsize::new(0));
            let stop2 = stop.clone();
            let ranges2 = ranges.clone();
            let data = Arc::new(data);
            let handle = thread::spawn(move || {
                while !stop2.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            // macOS may hand back a non-blocking socket from a
                            // non-blocking listener; make the stream blocking.
                            let _ = stream.set_nonblocking(false);
                            let data = data.clone();
                            let ranges = ranges2.clone();
                            thread::spawn(move || {
                                let _ = serve(stream, &data, support_ranges, throttle_ms, &ranges);
                            });
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                stop,
                ranges,
                handle: Some(handle),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{}", self.addr, path)
        }

        fn range_requests(&self) -> usize {
            self.ranges.load(Ordering::Relaxed)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn serve(
        mut stream: TcpStream,
        data: &[u8],
        support_ranges: bool,
        throttle_ms: u64,
        ranges: &AtomicUsize,
    ) -> std::io::Result<()> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 64 * 1024 {
                break;
            }
        }
        let req = String::from_utf8_lossy(&buf).to_string();
        let mut lines = req.split("\r\n");
        let first = lines.next().unwrap_or("");
        if !first.starts_with("GET ") {
            return Ok(());
        }
        let mut range: Option<(u64, u64)> = None;
        for line in lines {
            let lower = line.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("range: bytes=") {
                if let Some((a, b)) = v.trim().split_once('-') {
                    let s = a.parse::<u64>().unwrap_or(0);
                    let e = b
                        .parse::<u64>()
                        .unwrap_or(data.len().saturating_sub(1) as u64);
                    range = Some((s, e));
                }
            }
        }
        let total = data.len() as u64;
        let (start, end, partial) = match range {
            Some((s, e)) if support_ranges && total > 0 => {
                ranges.fetch_add(1, Ordering::Relaxed);
                (
                    s.min(total - 1),
                    e.min(total - 1).max(s.min(total - 1)),
                    true,
                )
            }
            _ => (0, total.saturating_sub(1), false),
        };
        let len = if total == 0 { 0 } else { end - start + 1 };
        let mut head = if partial {
            format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\n",
                start, end, total
            )
        } else {
            "HTTP/1.1 200 OK\r\n".to_string()
        };
        head.push_str(&format!(
            "Content-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"abc123\"\r\nConnection: close\r\n\r\n",
            len
        ));
        stream.write_all(head.as_bytes())?;
        let chunk = 16 * 1024usize;
        let mut pos = start as usize;
        let stop = pos + len as usize;
        while pos < stop {
            let next = (pos + chunk).min(stop);
            if stream.write_all(&data[pos..next]).is_err() {
                return Ok(());
            }
            let _ = stream.flush();
            if throttle_ms > 0 {
                thread::sleep(Duration::from_millis(throttle_ms));
            }
            pos = next;
        }
        Ok(())
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i.wrapping_mul(31) % 251) as u8).collect()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "swiftload-test-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for(
        engine: &Engine,
        timeout: Duration,
        pred: impl Fn(&EngineEvent) -> bool,
    ) -> Vec<EngineEvent> {
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < timeout {
            while let Ok(ev) = engine.events.try_recv() {
                let hit = pred(&ev);
                seen.push(ev);
                if hit {
                    return seen;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        seen
    }

    #[test]
    fn downloads_file_with_segmented_requests() {
        let data = pattern(1_200_000);
        let server = TestServer::start(data.clone(), true, 0);
        let dir = temp_dir("segmented");
        let engine = Engine::new();
        engine.start(StartRequest {
            id: "dl-1".into(),
            url: server.url("/files/blob.bin"),
            dir: dir.clone(),
            preferred_name: "blob.bin".into(),
            connections: 4,
            final_path: None,
        });
        let seen = wait_for(&engine, Duration::from_secs(20), |ev| {
            matches!(ev, EngineEvent::Completed { .. })
        });
        let completed = seen.iter().find_map(|ev| match ev {
            EngineEvent::Completed {
                path, size, name, ..
            } => Some((path.clone(), *size, name.clone())),
            _ => None,
        });
        let (path, size, name) = completed.expect("download should complete");
        assert_eq!(size, data.len() as u64);
        assert_eq!(name, "blob.bin");
        assert_eq!(fs::read(&path).unwrap(), data);
        assert!(!part_path_for(Path::new(&path)).exists());
        assert!(!PathBuf::from(format!("{}{}", path, STATE_SUFFIX)).exists());
        // 1 probe + 4 parallel segment requests
        assert!(
            server.range_requests() >= 5,
            "expected segmented range requests, got {}",
            server.range_requests()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_saves_state_and_resume_finishes() {
        let data = pattern(1_200_000);
        let server = TestServer::start(data.clone(), true, 3);
        let dir = temp_dir("resume");
        let engine = Engine::new();
        let url = server.url("/blob.bin");
        engine.start(StartRequest {
            id: "dl-2".into(),
            url: url.clone(),
            dir: dir.clone(),
            preferred_name: "blob.bin".into(),
            connections: 4,
            final_path: None,
        });
        let seen = wait_for(&engine, Duration::from_secs(10), |ev| {
            matches!(ev, EngineEvent::Metadata { .. })
        });
        let path = seen
            .iter()
            .find_map(|ev| match ev {
                EngineEvent::Metadata { path, .. } => Some(path.clone()),
                _ => None,
            })
            .expect("metadata event");
        engine.pause("dl-2");
        let paused = wait_for(&engine, Duration::from_secs(10), |ev| {
            matches!(ev, EngineEvent::Paused { .. })
        });
        assert!(
            paused
                .iter()
                .any(|e| matches!(e, EngineEvent::Paused { .. })),
            "download should pause"
        );
        assert!(!Path::new(&path).exists());
        assert!(part_path_for(Path::new(&path)).exists());
        assert!(PathBuf::from(format!("{}{}", path, STATE_SUFFIX)).exists());

        engine.start(StartRequest {
            id: "dl-2".into(),
            url,
            dir: dir.clone(),
            preferred_name: "blob.bin".into(),
            connections: 4,
            final_path: Some(PathBuf::from(&path)),
        });
        let seen = wait_for(&engine, Duration::from_secs(30), |ev| {
            matches!(ev, EngineEvent::Completed { .. })
        });
        assert!(
            seen.iter().any(
                |e| matches!(e, EngineEvent::Completed { size, .. } if *size == data.len() as u64)
            ),
            "download should complete after resume"
        );
        assert_eq!(fs::read(&path).unwrap(), data);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_single_stream_without_range_support() {
        let data = pattern(400_000);
        let server = TestServer::start(data.clone(), false, 0);
        let dir = temp_dir("single");
        let engine = Engine::new();
        engine.start(StartRequest {
            id: "dl-3".into(),
            url: server.url("/blob.bin"),
            dir: dir.clone(),
            preferred_name: "blob.bin".into(),
            connections: 4,
            final_path: None,
        });
        let seen = wait_for(&engine, Duration::from_secs(20), |ev| {
            matches!(ev, EngineEvent::Completed { .. })
        });
        let path = seen
            .iter()
            .find_map(|ev| match ev {
                EngineEvent::Completed { path, .. } => Some(path.clone()),
                _ => None,
            })
            .expect("single-stream download should complete");
        assert_eq!(fs::read(&path).unwrap(), data);
        assert_eq!(server.range_requests(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_cleans_partial_files() {
        let data = pattern(1_200_000);
        let server = TestServer::start(data, true, 4);
        let dir = temp_dir("remove");
        let engine = Engine::new();
        engine.start(StartRequest {
            id: "dl-4".into(),
            url: server.url("/blob.bin"),
            dir: dir.clone(),
            preferred_name: "blob.bin".into(),
            connections: 4,
            final_path: None,
        });
        let seen = wait_for(&engine, Duration::from_secs(10), |ev| {
            matches!(ev, EngineEvent::Metadata { .. })
        });
        let path = seen
            .iter()
            .find_map(|ev| match ev {
                EngineEvent::Metadata { path, .. } => Some(path.clone()),
                _ => None,
            })
            .expect("metadata event");
        engine.remove("dl-4", Some(path.clone()));
        // Removal waits for the cancelled task, then deletes part + state.
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !part_path_for(Path::new(&path)).exists() && !Path::new(&path).exists() {
                let state = PathBuf::from(format!("{}{}", path, STATE_SUFFIX));
                if !state.exists() {
                    let _ = fs::remove_dir_all(&dir);
                    return;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("partial files were not cleaned up after remove");
    }
}
