// SwiftLoad — Calm Velocity download manager.
// Cross-platform desktop UI with Rust + Slint (macOS, Windows, Linux).

mod config;
mod download_manager;
mod engine;

use config::Settings;
use download_manager::{
    category_of, ext_of, extract_links, format_bytes, format_capacity, format_eta, format_speed,
    format_row_time, host_label, name_from_url, Download, DownloadManager, DownloadStatus,
};
use engine::{Engine, EngineEvent, StartRequest};
use slint::{ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

fn to_info(d: &Download, queue_pos: Option<usize>) -> DownloadInfo {
    let meta = if d.status == DownloadStatus::Active {
        let host = host_label(&d.url);
        let size = if d.total.is_some() || !d.size.is_empty() {
            &d.size
        } else {
            "?"
        };
        let ext = ext_of(&d.name);
        format!("{host} \u{b7} {size} \u{b7} {ext}",)
    } else {
        d.name.clone()
    };
    let micro = if d.status == DownloadStatus::Active {
        format!(
            "{} 路 \u{b7} {}",
            d.lanes,
            if d.ranged { "可续传" } else { "单流下载" }
        )
    } else {
        String::new()
    };
    DownloadInfo {
        id: d.id.clone().into(),
        name: d.name.clone().into(),
        status: d.status.as_str().into(),
        progress: d.progress as i32,
        speed: d.speed.clone().into(),
        eta: d.eta.clone().into(),
        ext: ext_of(&d.name).into(),
        category: category_of(&d.name).into(),
        meta: meta.into(),
        micro: micro.into(),
        pill: match d.status {
            DownloadStatus::Queued => {
                let pos = queue_pos.unwrap_or(0) + 1;
                format!("排队 \u{b7} #{pos}")
            }
            _ => String::new(),
        }
        .into(),
        time: format_row_time(d.added_at).into(),
        priority: d.priority as i32,
        error: d.error.clone().unwrap_or_default().into(),
    }
}

/// Show a saved file in the system file manager.
fn reveal_path(path: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").args(["-R", path]).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .args(["/select,", path])
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Open a saved file with the system's default application.
fn open_path(path: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

/// Copy text into the system clipboard using the platform's own helper.
fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("pbcopy");
        c.stdin(std::process::Stdio::piped());
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("clip");
        c.stdin(std::process::Stdio::piped());
        c
    };
    #[cfg(target_os = "linux")]
    let mut cmd = {
        let (name, args): (&str, Vec<&str>) = if which("wl-copy") {
            ("wl-copy", vec![])
        } else if which("xclip") {
            ("xclip", vec!["-selection", "clipboard"])
        } else if which("xsel") {
            ("xsel", vec!["--clipboard", "--input"])
        } else {
            return;
        };
        let mut c = std::process::Command::new(name);
        c.args(args);
        c.stdin(std::process::Stdio::piped());
        c
    };
    if let Ok(mut child) = cmd.spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

/// True when `name` exists somewhere on PATH (without spawning it).
#[cfg(target_os = "linux")]
fn which(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|p| p.join(name).is_file())
}

/// Ask the platform for a folder. None when the user cancels.
fn pick_dir() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"选择下载文件夹\")",
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let trimmed = raw.trim_end_matches('/');
        Some(if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        })
    }
    #[cfg(target_os = "windows")]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; \
            $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
            $d.ShowNewFolderButton = $true; \
            if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { $d.SelectedPath }";
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if path.is_empty() {
            None
        } else {
            Some(path)
        }
    }
    #[cfg(target_os = "linux")]
    {
        for (cmd, args) in [
            ("zenity", vec!["--file-selection", "--directory"]),
            ("kdialog", vec!["--getexistingdirectory", "."]),
        ] {
            if let Ok(out) = std::process::Command::new(cmd).args(&args).output() {
                if out.status.success() {
                    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !path.is_empty() {
                        return Some(path);
                    }
                }
            }
        }
        None
    }
}

/// Sentence under the reveal toggle, matched to the platform file manager.
fn reveal_sub() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "在访达中显示已保存的文件"
    }
    #[cfg(target_os = "windows")]
    {
        "在资源管理器中显示已保存的文件"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "在文件管理器中显示已保存的文件"
    }
}

/// The inspector payload for one download.
/// Build the inspector sparkline from recent speed samples: a line path, a
/// closed area path for the gradient fill, and the end dot position — all in
/// the 204 x 44 viewbox the inspector chart uses.
fn sparkline(history: &[f64]) -> (String, String, f64, f64) {
    const W: f64 = 204.0;
    const H: f64 = 44.0;
    const PAD: f64 = 3.0;
    if history.len() < 2 {
        return (String::new(), String::new(), 0.0, 0.0);
    }
    let peak = history.iter().cloned().fold(0.0f64, f64::max);
    // Scale against the observed peak, with a floor so a near-zero speed is
    // not stretched into a dramatic curve.
    let scale = peak.max(131_072.0); // 128 KB/s
    let n = history.len();
    let pts: Vec<(f64, f64)> = history
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = PAD + (W - 2.0 * PAD) * i as f64 / (n - 1) as f64;
            let y = H - PAD - (H - 2.0 * PAD) * (v / scale).clamp(0.0, 1.0);
            (x, y.max(1.0))
        })
        .collect();
    let mut line = String::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        line.push_str(if i == 0 { "M" } else { " L" });
        line.push_str(&format!(" {x:.1} {y:.1}"));
    }
    let (fx, _) = pts[0];
    let (lx, ly) = pts[n - 1];
    let area = format!("{line} L {lx:.1} {H} L {fx:.1} {H} Z");
    (line, area, lx, ly)
}

fn selected_info(st: &AppState, id: &str) -> SelectedInfo {
    let Some(d) = st.manager.get(id) else {
        return SelectedInfo {
            idle: true,
            ..Default::default()
        };
    };
    let host = host_label(&d.url);
    let ext = ext_of(&d.name);
    let total = d.total.unwrap_or(0);
    let size_or_q = if d.total.is_some() {
        format_bytes(total)
    } else {
        "?".to_string()
    };
    let badge = match d.status {
        DownloadStatus::Active => "下载中",
        DownloadStatus::Queued => "排队中",
        DownloadStatus::Paused => "已暂停",
        DownloadStatus::Completed => "已完成",
        DownloadStatus::Failed => "失败",
    };
    let badge_kind = match d.status {
        DownloadStatus::Completed => "ok",
        DownloadStatus::Failed => "danger",
        DownloadStatus::Active => "info",
        _ => "neutral",
    };
    let details = match d.path.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => format!("已保存到 {} · {}", config::shorten_home(p), size_or_q),
        None => format!("保存位置 · {}", config::shorten_home(&d.dir)),
    };
    let size_line = format!(
        "{} / {}",
        format_bytes(d.downloaded),
        if d.total.is_some() {
            format_bytes(total)
        } else {
            "未知大小".to_string()
        }
    );
    let queue = match d.status {
        DownloadStatus::Queued => format!(
            "队列中排第 #{} 位",
            st.manager.queue_position(&d.id).unwrap_or(0) + 1
        ),
        _ => String::new(),
    };
    let (spark, spark_area, dot_x, dot_y) = sparkline(&d.speed_history);
    let action = match d.status {
        DownloadStatus::Active | DownloadStatus::Queued => "暂停下载",
        DownloadStatus::Paused => "继续下载",
        DownloadStatus::Failed => "重试下载",
        DownloadStatus::Completed => "打开文件夹",
    };
    let action_kind = match d.status {
        DownloadStatus::Active => "active",
        DownloadStatus::Queued => "queued",
        DownloadStatus::Paused => "paused",
        DownloadStatus::Failed => "failed",
        DownloadStatus::Completed => "completed",
    };
    SelectedInfo {
        idle: false,
        id: d.id.clone().into(),
        title: d.name.clone().into(),
        meta: format!("{host} · {size_or_q}").into(),
        ext: ext.into(),
        category: category_of(&d.name).into(),
        badge: badge.into(),
        badge_kind: badge_kind.into(),
        details: details.into(),
        progress: d.progress as i32,
        percent: format!("{}%", d.progress).into(),
        speed: if d.status == DownloadStatus::Active {
            d.speed.clone()
        } else {
            String::new()
        }
        .into(),
        size_line: size_line.into(),
        eta: d.eta.clone().into(),
        lane_cells: d.lanes.min(16) as i32,
        lanes_text: format!("{} 路", d.lanes).into(),
        lane_note: if d.ranged {
            "服务器支持字节范围 — 从中断处继续".to_string()
        } else {
            "服务器未返回范围 — 以单流下载".to_string()
        }
        .into(),
        host: d.url.clone().into(),
        host_label: host.into(),
        https: d.url.starts_with("https://"),
        dest: config::shorten_home(&d.dir).into(),
        reveal: d.reveal,
        reveal_sub: reveal_sub().into(),
        has_chart: d.speed_history.len() >= 2,
        now: format_speed(d.speed_bps).into(),
        peak: format_speed(d.speed_history.iter().cloned().fold(0.0f64, f64::max)).into(),
        avg: if d.speed_history.len() >= 2 {
            let sum: f64 = d.speed_history.iter().sum();
            format!("平均 {}", format_speed(sum / d.speed_history.len() as f64))
        } else {
            String::new()
        }
        .into(),
        spark: spark.into(),
        spark_area: spark_area.into(),
        dot_x: dot_x as f32,
        dot_y: dot_y as f32,
        queue: queue.into(),
        priority_text: format!("优先级 · {}", d.priority_name()).into(),
        action: action.into(),
        action_kind: action_kind.into(),
    }
}

/// Toolbar title for a sidebar view key.
fn view_title(view: &str) -> &'static str {
    match view {
        "active" => "进行中的下载",
        "completed" => "已完成",
        "video" => "视频",
        "audio" => "音频",
        "archive" => "压缩包",
        "doc" => "文档",
        "queues" => "队列与调度",
        "grabber" => "链接抓取",
        "mini" => "迷你模式",
        _ => "全部下载",
    }
}

/// Pull http(s) URLs out of arbitrary text, in order, without duplicates.
struct AppState {
    manager: DownloadManager,
    engine: Engine,
    settings: Settings,
    /// Ids whose engine task is currently alive.
    running: HashSet<String>,
    dirty: bool,
    tick_count: u64,
    filter_text: String,
    status_filter: String,
    /// Category key of the sidebar category view ("", all categories).
    category_filter: String,
    /// Download shown in the inspector ("" = nothing selected).
    selected_id: String,
    /// Folder chosen in the New Download sheet, overriding the default.
    pending_dir: Option<String>,
    /// Last contents pushed to each list model; unchanged data must not reset
    /// the model (reset recreates rows and wipes hover state → flicker).
    last_active: Vec<DownloadInfo>,
    last_queued: Vec<DownloadInfo>,
    last_done: Vec<DownloadInfo>,
}

fn apply_progress(d: &mut Download, downloaded: u64, total: Option<u64>) {
    d.downloaded = downloaded;
    if let Some(total) = total {
        d.total = Some(total);
        d.size = format_bytes(total);
        d.progress = if total == 0 {
            100
        } else {
            ((downloaded as f64 / total as f64) * 100.0)
                .floor()
                .clamp(0.0, 100.0) as u32
        };
    } else if downloaded > 0 && d.total.is_none() {
        d.size = format_bytes(downloaded);
    }
}

/// Hand a queued download to the engine. Caller must later `pump_locked` once
/// (or right away) so the engine can be fed more work if a slot is free.
fn start_download_locked(st: &mut AppState, id: &str) -> bool {
    if st.running.contains(id) {
        return false;
    }
    let Some(d) = st.manager.get(id).cloned() else {
        return false;
    };
    if d.status == DownloadStatus::Completed {
        return false;
    }
    let dir = if d.dir.trim().is_empty() {
        st.settings.download_dir.clone()
    } else {
        d.dir.clone()
    };
    let final_path = d
        .path
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    let req = StartRequest {
        id: d.id.clone(),
        url: d.url.clone(),
        dir: PathBuf::from(dir),
        preferred_name: d.name.clone(),
        connections: st.settings.connections,
        final_path,
    };
    st.running.insert(d.id.clone());
    if let Some(dm) = st.manager.get_mut(id) {
        dm.status = DownloadStatus::Active;
        dm.error = None;
        dm.speed = "0 B/s".to_string();
        dm.speed_bps = 0.0;
        dm.eta.clear();
        dm.speed_history.clear();
    }
    st.engine.start(req);
    st.dirty = true;
    true
}

/// Start queued downloads (oldest first) while there are free slots.
fn pump_locked(st: &mut AppState) {
    let limit = st.settings.max_concurrent.max(1) as usize;
    while st.running.len() < limit {
        let next = st.manager.next_queued_id();
        match next {
            Some(id) => {
                if !start_download_locked(st, &id) {
                    break;
                }
            }
            None => break,
        }
    }
}

/// Pause one download: stop its engine task (if running) and mark it paused.
fn pause_locked(st: &mut AppState, id: &str) {
    let was_running = st.running.remove(id);
    if was_running {
        st.engine.pause(id);
    }
    if let Some(d) = st.manager.get_mut(id) {
        if matches!(d.status, DownloadStatus::Active | DownloadStatus::Queued) {
            d.status = DownloadStatus::Paused;
            d.speed = "0 B/s".to_string();
            d.speed_bps = 0.0;
            d.eta.clear();
            st.dirty = true;
        }
    }
}

/// Remove one download for good: stop its engine task (cleaning up the partial
/// file), drop it from the manager and refill any freed slot from the queue.
fn remove_download_locked(st: &mut AppState, id: &str) -> bool {
    let Some(d) = st.manager.get(id) else {
        return false;
    };
    let path = d.path.clone();
    let was_running = st.running.remove(id);
    if was_running {
        st.engine.remove(id, path);
    }
    st.manager.remove(id);
    st.dirty = true;
    st.manager.save();
    if was_running {
        pump_locked(st);
    }
    true
}

/// Apply one engine event. Returns true when the list should be saved right away.
fn apply_engine_event(st: &mut AppState, ev: EngineEvent) -> bool {
    match ev {
        EngineEvent::Metadata {
            id,
            name,
            path,
            total,
            ranged,
        } => {
            if let Some(d) = st.manager.get_mut(&id) {
                d.name = name;
                d.path = Some(path);
                if let Some(total) = total {
                    d.total = Some(total);
                    d.size = format_bytes(total);
                }
                d.ranged = ranged;
                st.dirty = true;
                return true;
            }
            false
        }
        EngineEvent::Progress {
            id,
            downloaded,
            total,
            speed_bps,
            eta_secs,
        } => {
            if let Some(d) = st.manager.get_mut(&id) {
                apply_progress(d, downloaded, total);
                d.speed_bps = speed_bps;
                d.speed = format_speed(speed_bps);
                d.eta = eta_secs.map(format_eta).unwrap_or_default();
                d.status = DownloadStatus::Active;
                // Keep ~60 recent samples for the inspector sparkline.
                d.speed_history.push(speed_bps);
                if d.speed_history.len() > 60 {
                    let drop = d.speed_history.len() - 60;
                    d.speed_history.drain(..drop);
                }
                st.dirty = true;
            }
            false
        }
        EngineEvent::Paused {
            id,
            downloaded,
            total,
        } => {
            // A stale Paused event can arrive after an immediate resume.
            if st.running.contains(&id) {
                return false;
            }
            if let Some(d) = st.manager.get_mut(&id) {
                apply_progress(d, downloaded, total);
                d.status = DownloadStatus::Paused;
                d.speed = "0 B/s".to_string();
                d.speed_bps = 0.0;
                d.eta.clear();
                return true;
            }
            false
        }
        EngineEvent::Completed {
            id,
            name,
            path,
            size,
        } => {
            st.running.remove(&id);
            if let Some(d) = st.manager.get_mut(&id) {
                d.name = name;
                d.path = Some(path);
                d.total = Some(size);
                d.downloaded = size;
                d.size = format_bytes(size);
                d.progress = 100;
                d.status = DownloadStatus::Completed;
                d.speed = "0 B/s".to_string();
                d.speed_bps = 0.0;
                d.eta.clear();
                d.error = None;
                if d.reveal {
                    if let Some(p) = d.path.clone() {
                        reveal_path(&p);
                    }
                }
                return true;
            }
            false
        }
        EngineEvent::Failed {
            id,
            error,
            downloaded,
            total,
        } => {
            let was_running = st.running.remove(&id);
            if !was_running {
                return false;
            }
            if let Some(d) = st.manager.get_mut(&id) {
                apply_progress(d, downloaded, total);
                d.status = DownloadStatus::Failed;
                d.error = Some(error);
                d.speed = "0 B/s".to_string();
                d.speed_bps = 0.0;
                d.eta.clear();
                return true;
            }
            false
        }
    }
}

fn drain_events(st: &mut AppState) {
    let events: Vec<EngineEvent> = st.engine.events.try_iter().collect();
    let mut persist_now = false;
    for ev in events {
        persist_now |= apply_engine_event(st, ev);
    }
    if persist_now {
        st.manager.save();
        st.dirty = false;
    }
    pump_locked(st);
}

/// Push `new` into `model` only when it differs from `cache`. Every
/// `set_vec` resets the model, which recreates all row components and wipes
/// their hover state — at a 150 ms tick that reads as flicker.
fn set_model_if_changed<T: PartialEq + Clone + 'static>(
    model: &VecModel<T>,
    cache: &mut Vec<T>,
    new: Vec<T>,
) {
    if *cache != new {
        *cache = new.clone();
        model.set_vec(new);
    }
}

fn refresh(
    ui: &slint::Weak<SwiftloadUi>,
    _model: &Rc<VecModel<DownloadInfo>>,
    active_model: &Rc<VecModel<DownloadInfo>>,
    queued_model: &Rc<VecModel<DownloadInfo>>,
    done_model: &Rc<VecModel<DownloadInfo>>,
    state: &Rc<RefCell<AppState>>,
) {
    let (active, queued, done) = {
        let st = state.borrow();
        let in_view = |d: &Download| {
            st.status_filter == "all" || d.status.as_str() == st.status_filter
        };
        let in_category = |d: &Download| {
            st.category_filter.is_empty() || category_of(&d.name) == st.category_filter
        };
        let active: Vec<DownloadInfo> = st
            .manager
            .downloads()
            .iter()
            .filter(|d| d.status == DownloadStatus::Active)
            .filter(|d| in_view(d))
            .filter(|d| in_category(d))
            .filter(|d| {
                st.filter_text.is_empty() || d.name.to_lowercase().contains(&st.filter_text)
            })
            .map(|d| {
                let qpos = st.manager.queue_position(&d.id);
                to_info(d, qpos)
            })
            .collect();
        let queued: Vec<DownloadInfo> = st
            .manager
            .downloads()
            .iter()
            .filter(|d| d.status == DownloadStatus::Queued)
            .filter(|d| in_view(d))
            .filter(|d| in_category(d))
            .filter(|d| {
                st.filter_text.is_empty() || d.name.to_lowercase().contains(&st.filter_text)
            })
            .map(|d| {
                let qpos = st.manager.queue_position(&d.id);
                to_info(d, qpos)
            })
            .collect();
        let done: Vec<DownloadInfo> = st
            .manager
            .downloads()
            .iter()
            .filter(|d| matches!(d.status, DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Paused))
            .filter(|d| in_view(d))
            .filter(|d| in_category(d))
            .filter(|d| {
                st.filter_text.is_empty() || d.name.to_lowercase().contains(&st.filter_text)
            })
            .map(|d| {
                let qpos = st.manager.queue_position(&d.id);
                to_info(d, qpos)
            })
            .collect();
        (active, queued, done)
    };
    {
        let mut st = state.borrow_mut();
        set_model_if_changed(active_model, &mut st.last_active, active);
        set_model_if_changed(queued_model, &mut st.last_queued, queued);
        set_model_if_changed(done_model, &mut st.last_done, done);
    }
    let st = state.borrow();
    // Sidebar counts always show the whole library, not the filtered view.
    let mut c_all = 0usize;
    let mut c_active = 0usize;
    let mut c_completed = 0usize;
    let mut c_queued = 0usize;
    let mut c_video = 0usize;
    let mut c_audio = 0usize;
    let mut c_archive = 0usize;
    let mut c_doc = 0usize;
    for d in st.manager.downloads() {
        c_all += 1;
        match d.status {
            DownloadStatus::Active => c_active += 1,
            DownloadStatus::Queued => c_queued += 1,
            DownloadStatus::Completed => c_completed += 1,
            _ => {}
        }
        match category_of(&d.name) {
            "video" => c_video += 1,
            "audio" => c_audio += 1,
            "archive" => c_archive += 1,
            "doc" => c_doc += 1,
            _ => {}
        }
    }
    if let Some(ui) = ui.upgrade() {
        let total = st.manager.downloads().len();
        let active_c = st.manager.active_count();
        let queued_c = st.manager.queued_count();
        let completed = st.manager.completed_count();
        let mut text = format!(
            "共 {} 个 · 进行中 {} · 已完成 {}",
            total, active_c, completed
        );
        if queued_c > 0 {
            text.push_str(&format!(" · 排队 {}", queued_c));
        }
        if active_c > 0 {
            text.push_str(&format!(
                " · 总速 {:.1} MB/s",
                st.manager.total_speed_mbps()
            ));
        }
        ui.set_footer_left(text.into());
        // Live pill beside the toolbar title: total speed, else queue depth.
        let pill = if active_c > 0 {
            format!("{:.1} MB/s", st.manager.total_speed_mbps())
        } else if queued_c > 0 {
            format!("排队 {queued_c}")
        } else {
            String::new()
        };
        ui.set_active_pill(pill.into());
        ui.set_active_pill_on(active_c > 0);
        let limit = st.settings.speed_limit_kbps;
        ui.set_footer_right(if limit == 0 {
            "不限速".into()
        } else {
            format!("限速 {} KB/s", limit).into()
        });
        let dir_short = match &st.pending_dir {
            Some(p) => config::shorten_home(p),
            None => config::shorten_home(&st.settings.download_dir),
        };
        ui.set_new_dir_short(dir_short.into());
        ui.set_count_all(c_all as i32);
        ui.set_count_active(c_active as i32);
        ui.set_count_completed(c_completed as i32);
        ui.set_count_queued(c_queued as i32);
        ui.set_count_video(c_video as i32);
        ui.set_count_audio(c_audio as i32);
        ui.set_count_archive(c_archive as i32);
        ui.set_count_doc(c_doc as i32);
        // Sidebar storage card: free / total bytes of the download drive.
        if let Some((free, total)) =
            config::disk_space(std::path::Path::new(&st.settings.download_dir))
        {
            let used = total.saturating_sub(free);
            let frac = if total == 0 {
                0.0
            } else {
                (used as f32 / total as f32).clamp(0.0, 1.0)
            };
            ui.set_storage_free(format_capacity(free).into());
            ui.set_storage_of(format!("共 {}", format_capacity(total)).into());
            ui.set_storage_used(
                format!(
                    "已用 {} · {:.0}%",
                    format_capacity(used),
                    frac * 100.0
                )
                .into(),
            );
            ui.set_storage_frac(frac);
        }
        // Keep the inspector in sync with the selected row.
        let sel_gone = st.selected_id.is_empty() || st.manager.get(&st.selected_id).is_none();
        if sel_gone {
            ui.set_selected_id(SharedString::default());
            ui.set_selected(SelectedInfo {
                idle: true,
                ..Default::default()
            });
        } else {
            ui.set_selected_id(st.selected_id.clone().into());
            ui.set_selected(selected_info(&st, &st.selected_id));
        }
    }
}

/// Fill the manager with a few finished-looking downloads so screenshots show
/// a populated window. Only used by the `screenshot` feature.
#[cfg(feature = "screenshot")]
fn seed_demo(state: &Rc<RefCell<AppState>>) {
    let dir = state.borrow().settings.download_dir.clone();
    let specs: [(&str, &str, DownloadStatus, u32, &str, &str, u8); 4] = [
        (
            "https://mirror.example.com/ubuntu-24.04-desktop-amd64.iso",
            "ubuntu-24.04-desktop-amd64.iso",
            DownloadStatus::Active,
            62,
            "12.4 MB/s",
            "4.7 / 7.4 GB · 剩余 5 分钟",
            2,
        ),
        (
            "https://dl.example.org/blender-4.2-linux-x64.tar.xz",
            "blender-4.2-linux-x64.tar.xz",
            DownloadStatus::Active,
            18,
            "6.1 MB/s",
            "56 / 310 MB · 剩余 41 秒",
            1,
        ),
        (
            "https://static.rust-lang.org/dist/rust-1.83.0-src.tar.gz",
            "rust-1.83.0-src.tar.gz",
            DownloadStatus::Queued,
            0,
            "0 B/s",
            "",
            1,
        ),
        (
            "https://github.com/godotengine/godot/releases/download/4.3-stable/Godot_v4.3-stable.zip",
            "Godot_v4.3-stable.zip",
            DownloadStatus::Completed,
            100,
            "",
            "212 MB · 已完成",
            1,
        ),
    ];
    let mut st = state.borrow_mut();
    let bytes: [(u64, Option<u64>, f64); 4] = [
        (4_957_919_232, Some(7_949_381_120), 12_400_000.0),
        (58_720_256, Some(325_058_560), 6_100_000.0),
        (0, None, 0.0),
        (222_295_936, Some(222_295_936), 0.0),
    ];
    for (i, (url, name, status, progress, speed, size, priority)) in specs.into_iter().enumerate() {
        let d = st.manager.add_with(url, &dir, Some(name), true, priority);
        if let Some(dm) = st.manager.get_mut(&d.id) {
            dm.status = status;
            dm.progress = progress;
            dm.speed = speed.to_string();
            dm.size = size.to_string();
            dm.downloaded = bytes[i].0;
            dm.total = bytes[i].1;
            dm.speed_bps = bytes[i].2;
            dm.lanes = if status == DownloadStatus::Active { 8 } else { 0 };
            dm.ranged = status == DownloadStatus::Active;
            dm.timestamp = format!("09:{:02}", i + 1);
            if status == DownloadStatus::Active {
                // Synthetic ramp so the inspector sparkline shows in shots.
                let base = bytes[i].2;
                dm.speed_history = (0..40)
                    .map(|k| {
                        let wobble = 0.72 + 0.28 * ((k as f64 / 6.0).sin().abs());
                        base * wobble * (0.8 + 0.2 * k as f64 / 40.0)
                    })
                    .collect();
            }
        }
    }
    st.dirty = false;
}

fn main() -> Result<(), slint::PlatformError> {
    let ui = SwiftloadUi::new()?;
    ui.set_view("all".into());
    ui.set_view_title("全部下载".into());
    ui.set_selected(SelectedInfo {
        idle: true,
        ..Default::default()
    });

    let model: Rc<VecModel<DownloadInfo>> = Rc::new(VecModel::from(Vec::<DownloadInfo>::new()));
    let active_model: Rc<VecModel<DownloadInfo>> = Rc::new(VecModel::from(Vec::<DownloadInfo>::new()));
    let queued_model: Rc<VecModel<DownloadInfo>> = Rc::new(VecModel::from(Vec::<DownloadInfo>::new()));
    let done_model: Rc<VecModel<DownloadInfo>> = Rc::new(VecModel::from(Vec::<DownloadInfo>::new()));
    let grab_model: Rc<VecModel<GrabbedLink>> = Rc::new(VecModel::from(Vec::<GrabbedLink>::new()));
    // Source of truth for the grabber list; the model mirrors it.
    let grab_links: Rc<RefCell<Vec<GrabbedLink>>> = Rc::new(RefCell::new(Vec::new()));
    ui.set_active_items(ModelRc::from(active_model.clone()));
    ui.set_queued_items(ModelRc::from(queued_model.clone()));
    ui.set_done_items(ModelRc::from(done_model.clone()));
    ui.set_grabbed_links(ModelRc::from(grab_model.clone()));

    let settings = config::load_settings();
    let _ = config::ensure_download_dir(&settings);
    // Apply the persisted theme before the event loop starts; the root's
    // change handler copies it into the palette on the first loop iteration,
    // before the first frame. SWIFTLOAD_THEME overrides for screenshots.
    let theme_mode = std::env::var("SWIFTLOAD_THEME")
        .ok()
        .filter(|m| m == "dark" || m == "light")
        .unwrap_or_else(|| settings.theme.clone());
    ui.set_theme_mode(theme_mode.into());
    let engine = Engine::new();
    engine.set_speed_limit(settings.speed_limit_bps());

    let manager = DownloadManager::load();
    let state = Rc::new(RefCell::new(AppState {
        manager,
        engine,
        settings,
        running: HashSet::new(),
        dirty: false,
        tick_count: 0,
        filter_text: String::new(),
        status_filter: "all".to_string(),
        category_filter: String::new(),
        selected_id: String::new(),
        pending_dir: None,
        last_active: Vec::new(),
        last_queued: Vec::new(),
        last_done: Vec::new(),
    }));

    // Optionally pick unfinished downloads back up on launch.
    {
        let mut st = state.borrow_mut();
        if st.settings.auto_resume {
            for d in st.manager.downloads_mut() {
                if d.status == DownloadStatus::Paused {
                    d.status = DownloadStatus::Queued;
                }
            }
        }
        pump_locked(&mut st);
    }
    refresh(&ui.as_weak(), &model, &active_model, &queued_model, &done_model, &state);

    // Open the add-download dialog
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_open_add(move || {
            let mut st = state.borrow_mut();
            st.pending_dir = None;
            if let Some(ui) = weak.upgrade() {
                ui.set_new_url(SharedString::default());
                ui.set_new_name(SharedString::default());
                ui.set_new_priority(1);
                ui.set_new_queue(true);
                ui.set_new_reveal(true);
                ui.set_new_auto(true);
                ui.set_new_valid(false);
                ui.set_new_https(true);
                ui.set_new_host(SharedString::default());
                ui.set_new_ext("FILE".into());
                ui.set_new_category("other".into());
                ui.set_new_category_label("文件".into());
                ui.set_new_detected_name(SharedString::default());
                ui.set_new_ready(SharedString::default());
                ui.set_new_size_note(SharedString::default());
                ui.set_new_dir_short(config::shorten_home(&st.settings.download_dir).into());
                ui.set_add_error(SharedString::default());
                ui.set_add_open(true);
            }
        });
    }

    // Close the add-download dialog
    {
        let weak = ui.as_weak();
        ui.on_close_add(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_add_open(false);
                ui.set_add_error(SharedString::default());
            }
        });
    }

    // Open the settings dialog
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_open_settings(move || {
            if let Some(ui) = weak.upgrade() {
                let st = state.borrow();
                ui.set_settings_dir(st.settings.download_dir.clone().into());
                ui.set_settings_connections(st.settings.connections as i32);
                ui.set_settings_max_concurrent(st.settings.max_concurrent as i32);
                ui.set_settings_speed_limit(st.settings.speed_limit_kbps.to_string().into());
                ui.set_settings_auto_resume(st.settings.auto_resume);
                ui.set_settings_error(SharedString::default());
                ui.set_settings_open(true);
            }
        });
    }

    // Close the settings dialog
    {
        let weak = ui.as_weak();
        ui.on_close_settings(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_settings_open(false);
                ui.set_settings_error(SharedString::default());
            }
        });
    }

    // Theme flipped in the settings dialog: the palette already follows via
    // the root's change handler; persist the choice right away.
    {
        let state = state.clone();
        ui.on_theme_changed(move |mode: SharedString| {
            // Screenshot runs override the theme via env; do not persist that.
            if std::env::var_os("SWIFTLOAD_THEME").is_some() {
                return;
            }
            let mode = if mode.as_str() == "dark" { "dark" } else { "light" };
            let mut st = state.borrow_mut();
            if st.settings.theme != mode {
                st.settings.theme = mode.to_string();
                config::save_settings(&st.settings);
            }
        });
    }

    // Save settings: persist, apply the speed limit, and start queued work if slots opened up.
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_save_settings(move || {
            let Some(ui) = weak.upgrade() else { return };
            let dir = ui.get_settings_dir().trim().to_string();
            if dir.is_empty() {
                ui.set_settings_error("请选择下载文件夹。".into());
                return;
            }
            let limit_text = ui.get_settings_speed_limit().trim().to_string();
            let limit: u32 = match limit_text.parse::<u32>() {
                Ok(v) => v.min(10_000_000),
                Err(_) => {
                    ui.set_settings_error(
                        "速度限制必须是整数 KB/s（0 表示不限速）。".into(),
                    );
                    return;
                }
            };
            let connections = ui.get_settings_connections().clamp(1, 16) as u32;
            let max_concurrent = ui.get_settings_max_concurrent().clamp(1, 10) as u32;
            let auto_resume = ui.get_settings_auto_resume();
            {
                let mut st = state.borrow_mut();
                let old_limit = st.settings.speed_limit_kbps;
                // The theme is applied and persisted as soon as it changes, so
                // just carry the current value over.
                let theme = st.settings.theme.clone();
                st.settings = Settings {
                    download_dir: dir,
                    connections,
                    max_concurrent,
                    speed_limit_kbps: limit,
                    auto_resume,
                    theme,
                }
                .normalized();
                if let Err(e) = std::fs::create_dir_all(&st.settings.download_dir) {
                    ui.set_settings_error(format!("无法使用该文件夹：{e}").into());
                    return;
                }
                config::save_settings(&st.settings);
                if st.settings.speed_limit_kbps != old_limit {
                    st.engine.set_speed_limit(st.settings.speed_limit_bps());
                }
                pump_locked(&mut st);
            }
            ui.set_settings_open(false);
            ui.set_settings_error(SharedString::default());
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Live link detection while the URL field is edited (no download yet)
    {
        let weak = ui.as_weak();
        ui.on_add_url_edited(move |url: SharedString| {
            let trimmed = url.trim().to_string();
            let Some(ui) = weak.upgrade() else { return };
            if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
                ui.set_add_error(if trimmed.is_empty() {
                    SharedString::default()
                } else {
                    "Enter a valid http(s) link.".into()
                });
                ui.set_new_valid(false);
                ui.set_new_host(SharedString::default());
                ui.set_new_ext("FILE".into());
                ui.set_new_category("other".into());
                ui.set_new_category_label("文件".into());
                ui.set_new_detected_name(SharedString::default());
                ui.set_new_ready(SharedString::default());
                ui.set_new_size_note(SharedString::default());
                return;
            }
            ui.set_add_error(SharedString::default());
            let host = host_label(&trimmed);
            let name = name_from_url(&trimmed);
            let ext = ext_of(&name);
            let cat = category_of(&name);
            ui.set_new_valid(true);
            ui.set_new_https(trimmed.starts_with("https://"));
            ui.set_new_host(host.clone().into());
            ui.set_new_ready(
                format!("{ext} · {host} · 服务器允许范围请求时可续传")
                    .into(),
            );
            ui.set_new_ext(ext.into());
            ui.set_new_category(cat.into());
            ui.set_new_category_label(download_manager::category_label(cat).into());
            ui.set_new_detected_name(name.into());
            ui.set_new_size_note(SharedString::default());
        });
    }

    // File name typed by hand turns Auto off; emptying it turns Auto back on
    {
        let weak = ui.as_weak();
        ui.on_add_name_edited(move |name: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            let auto = name.trim().is_empty();
            ui.set_new_auto(auto);
        });
    }

    // Back to the server's filename
    {
        let weak = ui.as_weak();
        ui.on_add_use_auto(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_new_auto(true);
                ui.set_new_name(SharedString::default());
            }
        });
    }

    // Start the download from the sheet
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_submit_add(move || {
            let Some(ui) = weak.upgrade() else { return };
            let url = ui.get_new_url().trim().to_string();
            if !url.starts_with("http://") && !url.starts_with("https://") {
                ui.set_add_error("Enter a valid http(s) link.".into());
                return;
            }
            let name = ui.get_new_name().trim().to_string();
            let name_opt = if name.is_empty() {
                None
            } else {
                Some(name.as_str())
            };
            let priority = ui.get_new_priority().clamp(0, 2) as u8;
            let reveal = ui.get_new_reveal();
            let queue = ui.get_new_queue();
            {
                let mut st = state.borrow_mut();
                let dir = st
                    .pending_dir
                    .clone()
                    .unwrap_or_else(|| st.settings.download_dir.clone());
                let d = st.manager.add_with(&url, &dir, name_opt, reveal, priority);
                if !queue {
                    if let Some(dm) = st.manager.get_mut(&d.id) {
                        dm.status = DownloadStatus::Paused;
                        dm.speed = "0 B/s".to_string();
                    }
                }
                pump_locked(&mut st);
                st.pending_dir = None;
                st.dirty = true;
            }
            ui.set_add_open(false);
            ui.set_add_error(SharedString::default());
            ui.set_new_url(SharedString::default());
            ui.set_new_name(SharedString::default());
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Folder choosers for the sheet and the settings dialog
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_pick_add_dir(move || {
            if let Some(dir) = pick_dir() {
                let mut st = state.borrow_mut();
                st.pending_dir = Some(dir.clone());
                if let Some(ui) = weak.upgrade() {
                    ui.set_new_dir_short(config::shorten_home(&dir).into());
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_pick_settings_dir(move || {
            if let Some(dir) = pick_dir() {
                if let Some(ui) = weak.upgrade() {
                    ui.set_settings_dir(dir.into());
                }
            }
        });
    }

    // Sidebar navigation: list filters, sheet views and grabber
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_set_view(move |v: SharedString| {
            let v = v.to_string();
            {
                let mut st = state.borrow_mut();
                st.category_filter = match v.as_str() {
                    "video" | "audio" | "archive" | "doc" => v.clone(),
                    _ => String::new(),
                };
                st.status_filter = match v.as_str() {
                    "active" => "active",
                    "completed" => "completed",
                    "queues" => "queued",
                    _ => "all",
                }
                .to_string();
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_view(v.clone().into());
                ui.set_view_title(view_title(&v).into());
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Row selection drives the inspector; clicking the same row again clears it
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_select_item(move |id: SharedString| {
            let id = id.to_string();
            {
                let mut st = state.borrow_mut();
                if !id.is_empty() && st.selected_id == id {
                    st.selected_id = String::new();
                } else {
                    st.selected_id = id;
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Inspector primary action: pause / resume / retry, or open the folder
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_inspector_action(move |id: SharedString| {
            let id = id.to_string();
            let completed = {
                let st = state.borrow();
                st.manager
                    .get(&id)
                    .map(|d| d.status == DownloadStatus::Completed)
                    .unwrap_or(false)
            };
            if completed {
                if let Some(path) = state
                    .borrow()
                    .manager
                    .get(&id)
                    .and_then(|d| d.path.clone())
                {
                    reveal_path(&path);
                }
                return;
            }
            {
                let mut st = state.borrow_mut();
                let status = st.manager.get(&id).map(|d| d.status);
                match status {
                    Some(DownloadStatus::Active) | Some(DownloadStatus::Queued) => {
                        pause_locked(&mut st, &id)
                    }
                    Some(DownloadStatus::Paused) | Some(DownloadStatus::Failed) => {
                        if let Some(d) = st.manager.get_mut(&id) {
                            d.status = DownloadStatus::Queued;
                            d.error = None;
                            d.speed = "0 B/s".to_string();
                            d.speed_bps = 0.0;
                            d.eta.clear();
                            st.dirty = true;
                        }
                        pump_locked(&mut st);
                    }
                    _ => {}
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Reveal toggle in the inspector
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_toggle_reveal(move |id: SharedString| {
            let id = id.to_string();
            {
                let mut st = state.borrow_mut();
                if let Some(d) = st.manager.get_mut(&id) {
                    d.reveal = !d.reveal;
                }
                st.dirty = true;
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Change the destination folder of one download
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_change_dest(move |id: SharedString| {
            let id = id.to_string();
            if let Some(dir) = pick_dir() {
                let mut st = state.borrow_mut();
                if let Some(d) = st.manager.get_mut(&id) {
                    d.dir = dir;
                }
                st.dirty = true;
                st.manager.save();
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Link grabber: find, tick, clear and queue the links in the pasted text
    {
        let weak = ui.as_weak();
        let grab_model = grab_model.clone();
        let grab_links = grab_links.clone();
        ui.on_grab_find(move || {
            let Some(ui) = weak.upgrade() else { return };
            let text = ui.get_grabber_text().to_string();
            let links: Vec<GrabbedLink> = extract_links(&text)
                .into_iter()
                .map(|u| GrabbedLink {
                    url: u.clone().into(),
                    label: name_from_url(&u).into(),
                    host: host_label(&u).into(),
                    checked: true,
                })
                .collect();
            let checked = links.iter().filter(|l| l.checked).count() as i32;
            *grab_links.borrow_mut() = links.clone();
            grab_model.set_vec(links);
            ui.set_grabber_checked(checked);
            ui.set_grabber_error(if checked == 0 {
                "No http(s) links found in that text.".into()
            } else {
                SharedString::default()
            });
        });
    }
    {
        let weak = ui.as_weak();
        let grab_links = grab_links.clone();
        let grab_model = grab_model.clone();
        ui.on_grab_toggle(move |idx: i32| {
            let Some(ui) = weak.upgrade() else { return };
            let mut links = grab_links.borrow_mut();
            if let Some(l) = links.get_mut(idx as usize) {
                l.checked = !l.checked;
            }
            let checked = links.iter().filter(|l| l.checked).count() as i32;
            let snapshot = links.clone();
            drop(links);
            grab_model.set_vec(snapshot);
            ui.set_grabber_checked(checked);
        });
    }
    {
        let weak = ui.as_weak();
        let grab_links = grab_links.clone();
        let grab_model = grab_model.clone();
        ui.on_grab_clear(move || {
            let Some(ui) = weak.upgrade() else { return };
            grab_links.borrow_mut().clear();
            grab_model.set_vec(Vec::new());
            ui.set_grabber_text(SharedString::default());
            ui.set_grabber_checked(0);
            ui.set_grabber_error(SharedString::default());
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        let grab_links = grab_links.clone();
        let grab_model = grab_model.clone();
        ui.on_grab_download(move || {
            let chosen: Vec<String> = grab_links
                .borrow()
                .iter()
                .filter(|l| l.checked)
                .map(|l| l.url.to_string())
                .collect();
            if chosen.is_empty() {
                return;
            }
            {
                let mut st = state.borrow_mut();
                let dir = st.settings.download_dir.clone();
                for url in &chosen {
                    st.manager.add_with(url, &dir, None, true, 1);
                }
                pump_locked(&mut st);
                st.status_filter = "all".to_string();
                st.category_filter = String::new();
                st.dirty = true;
            }
            grab_links.borrow_mut().clear();
            grab_model.set_vec(Vec::new());
            if let Some(ui) = weak.upgrade() {
                ui.set_grabber_text(SharedString::default());
                ui.set_grabber_checked(0);
                ui.set_grabber_error(SharedString::default());
                ui.set_view("all".into());
                ui.set_view_title("全部下载".into());
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Pause all
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_pause_all(move || {
            {
                let mut st = state.borrow_mut();
                for id in st.manager.pause_all_ids() {
                    st.running.remove(&id);
                    st.engine.pause(&id);
                }
                // Queued rows are also marked paused by pause_all_ids().
                st.dirty = true;
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Resume all
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_resume_all(move || {
            {
                let mut st = state.borrow_mut();
                if st.manager.resume_all_queued() {
                    st.dirty = true;
                }
                pump_locked(&mut st);
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Clear completed
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_clear_completed(move || {
            {
                let mut st = state.borrow_mut();
                let completed: Vec<String> = st
                    .manager
                    .downloads()
                    .iter()
                    .filter(|d| d.status == DownloadStatus::Completed)
                    .map(|d| d.id.clone())
                    .collect();
                if !completed.is_empty() {
                    st.manager.clear_completed();
                    st.dirty = true;
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Pause / resume / retry a single row
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_toggle_pause(move |id: SharedString| {
            let id = id.as_str();
            {
                let mut st = state.borrow_mut();
                let status = st.manager.get(id).map(|d| d.status);
                match status {
                    Some(DownloadStatus::Active) | Some(DownloadStatus::Queued) => {
                        pause_locked(&mut st, id);
                    }
                    Some(DownloadStatus::Paused) | Some(DownloadStatus::Failed) => {
                        if let Some(d) = st.manager.get_mut(id) {
                            d.status = DownloadStatus::Queued;
                            d.error = None;
                            d.speed = "0 B/s".to_string();
                            d.speed_bps = 0.0;
                            d.eta.clear();
                            st.dirty = true;
                        }
                        pump_locked(&mut st);
                    }
                    _ => {}
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Delete a single row (hover trash button)
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_remove_item(move |id: SharedString| {
            {
                let mut st = state.borrow_mut();
                remove_download_locked(&mut st, id.as_str());
                if st.selected_id == id.as_str() {
                    st.selected_id = String::new();
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Reveal a completed download in Finder / Explorer
    {
        let state = state.clone();
        ui.on_open_folder(move |id: SharedString| {
            if let Some(path) = state
                .borrow()
                .manager
                .get(id.as_str())
                .and_then(|d| d.path.clone())
            {
                reveal_path(&path);
            }
        });
    }

    // Right-click context menu: remember which row and where, then open it
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_context_menu(move |id: SharedString, x: f32, y: f32| {
            let Some(ui) = weak.upgrade() else { return };
            let status = state
                .borrow()
                .manager
                .get(id.as_str())
                .map(|d| d.status.as_str().to_string())
                .unwrap_or_default();
            ui.set_ctx_id(id);
            ui.set_ctx_status(status.into());
            ui.set_ctx_x(x);
            ui.set_ctx_y(y);
            ui.set_ctx_open(true);
        });
    }

    // Context menu: open the saved file with the default application
    {
        let state = state.clone();
        ui.on_open_file(move |id: SharedString| {
            if let Some(path) = state
                .borrow()
                .manager
                .get(id.as_str())
                .and_then(|d| d.path.clone())
            {
                open_path(&path);
            }
        });
    }

    // Context menu: copy the download URL to the clipboard
    {
        let state = state.clone();
        ui.on_copy_link(move |id: SharedString| {
            if let Some(url) = state.borrow().manager.get(id.as_str()).map(|d| d.url.clone()) {
                copy_to_clipboard(&url);
            }
        });
    }

    // Context menu: throw away progress and the partial file, requeue from zero
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_redownload(move |id: SharedString| {
            {
                let mut st = state.borrow_mut();
                if st.running.remove(id.as_str()) {
                    st.engine.remove(id.as_str(), None);
                }
                if let Some(d) = st.manager.get_mut(id.as_str()) {
                    d.status = DownloadStatus::Queued;
                    d.downloaded = 0;
                    d.total = None;
                    d.size = "0 B".to_string();
                    d.progress = 0;
                    d.speed = "0 B/s".to_string();
                    d.speed_bps = 0.0;
                    d.eta.clear();
                    d.error = None;
                    d.lanes = 0;
                    d.ranged = false;
                    d.path = None;
                    st.dirty = true;
                }
                pump_locked(&mut st);
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Search filter
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        ui.on_filter_changed(move |text: SharedString| {
            state.borrow_mut().filter_text = text.trim().to_lowercase();
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    // Engine tick: drain engine events, start queued work, update the UI.
    let timer = Timer::default();
    {
        let weak = ui.as_weak();
        let state = state.clone();
        let model = model.clone();
        let active_model = active_model.clone();
        let queued_model = queued_model.clone();
        let done_model = done_model.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
            {
                let mut st = state.borrow_mut();
                drain_events(&mut st);
                st.tick_count += 1;
                // Progress updates arrive several times a second; persist them
                // about once a second instead of on every tick.
                if st.dirty && st.tick_count % 6 == 0 {
                    st.manager.save();
                    st.dirty = false;
                }
            }
            refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
        });
    }

    #[cfg(feature = "screenshot")]
    if let Some(pos) = std::env::args().position(|a| a == "--screenshot") {
        let path = std::env::args()
            .nth(pos + 1)
            .unwrap_or_else(|| "/tmp/swiftload.png".to_string());
        let shot_state = std::env::args()
            .nth(pos + 2)
            .unwrap_or_else(|| "main".to_string());
        let result: Result<(), Box<dyn std::error::Error>> = (|| {
            let weak = ui.as_weak();
            match shot_state.as_str() {
                "add" => {
                    let url = "https://mirror.example.com/ubuntu-24.04-desktop-amd64.iso";
                    ui.set_add_open(true);
                    ui.set_new_url(url.into());
                    let host = host_label(url);
                    let name = name_from_url(url);
                    let ext = ext_of(&name);
                    let cat = category_of(&name);
                    ui.set_new_valid(true);
                    ui.set_new_https(true);
                    ui.set_new_host(host.clone().into());
                    ui.set_new_ext(ext.clone().into());
                    ui.set_new_category(cat.into());
                    ui.set_new_category_label(download_manager::category_label(cat).into());
                    ui.set_new_detected_name(name.into());
                    ui.set_new_ready(
                        format!("{ext} · {host} · 服务器允许范围请求时可续传")
                            .into(),
                    );
                }
                "settings" => {
                    let st = state.borrow();
                    ui.set_settings_dir(st.settings.download_dir.clone().into());
                    ui.set_settings_connections(st.settings.connections as i32);
                    ui.set_settings_max_concurrent(st.settings.max_concurrent as i32);
                    ui.set_settings_speed_limit(st.settings.speed_limit_kbps.to_string().into());
                    ui.set_settings_auto_resume(st.settings.auto_resume);
                    ui.set_settings_open(true);
                }
                "grabber" => {
                    let text = "Release notes:\nhttps://mirror.example.com/ubuntu-24.04-desktop-amd64.iso\nalso try https://dl.example.org/blender-4.2-linux-x64.tar.xz (mirror)\nftp://old.example.com/not-a-web-link.zip";
                    let links: Vec<GrabbedLink> = extract_links(text)
                        .into_iter()
                        .map(|u| GrabbedLink {
                            url: u.clone().into(),
                            label: name_from_url(&u).into(),
                            host: host_label(&u).into(),
                            checked: true,
                        })
                        .collect();
                    let checked = links.len() as i32;
                    *grab_links.borrow_mut() = links.clone();
                    grab_model.set_vec(links);
                    ui.set_grabber_text(text.into());
                    ui.set_grabber_checked(checked);
                    ui.set_view("grabber".into());
                    ui.set_view_title(view_title("grabber").into());
                }
                "sel-done" => {
                    seed_demo(&state);
                    let id = state
                        .borrow()
                        .manager
                        .downloads()
                        .iter()
                        .find(|d| d.status == DownloadStatus::Completed)
                        .map(|d| d.id.clone())
                        .unwrap_or_default();
                    state.borrow_mut().selected_id = id;
                    refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
                }
                "ctx" => {
                    seed_demo(&state);
                    let id = state
                        .borrow()
                        .manager
                        .downloads()
                        .iter()
                        .find(|d| d.status == DownloadStatus::Completed)
                        .map(|d| d.id.clone())
                        .unwrap_or_default();
                    refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
                    ui.set_ctx_id(id.into());
                    ui.set_ctx_status("completed".into());
                    ui.set_ctx_x(320.0);
                    ui.set_ctx_y(300.0);
                    ui.set_ctx_open(true);
                }
                "demo" | "selected" => {
                    seed_demo(&state);
                    if shot_state == "selected" {
                        let id = state
                            .borrow()
                            .manager
                            .downloads()
                            .iter()
                            .find(|d| d.status == DownloadStatus::Active)
                            .map(|d| d.id.clone())
                            .unwrap_or_default();
                        state.borrow_mut().selected_id = id;
                    }
                    refresh(&weak, &model, &active_model, &queued_model, &done_model, &state);
                }
                _ => {}
            }
            // The window is resizable now; pin the deterministic capture size.
            ui.window().set_size(slint::LogicalSize::new(1060.0, 680.0));
            // No event loop runs in screenshot mode, so flush pending change
            // handlers (the theme sync) manually before rendering.
            slint::platform::update_timers_and_animations();
            ui.show()?;
            let snap = ui.window().take_snapshot()?;
            let (w, h) = (snap.width(), snap.height());
            let mut enc = png::Encoder::new(std::fs::File::create(&path)?, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header()?;
            writer.write_image_data(snap.as_bytes())?;
            println!("wrote {path} {w}x{h}");
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("screenshot failed: {e}");
        }
        return Ok(());
    }

    ui.run()
}
