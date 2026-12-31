// Download list model and persistence for SwiftLoad.

use crate::config;
use serde::{Deserialize, Serialize};

fn default_priority() -> u8 {
    1
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Download {
    pub id: String,
    pub url: String,
    pub name: String,
    pub size: String,
    pub progress: u32, // 0..=100
    pub speed: String,
    #[serde(default)]
    pub speed_bps: f64,
    #[serde(default)]
    pub eta: String,
    pub status: DownloadStatus,
    pub timestamp: String,
    pub error: Option<String>,
    // Engine / persistence fields
    #[serde(default)]
    pub downloaded: u64,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub dir: String,
    /// Unix seconds when the download was added (0 for legacy records).
    #[serde(default)]
    pub added_at: i64,
    /// Reveal the saved file in the system file manager when it completes.
    #[serde(default = "default_true")]
    pub reveal: bool,
    /// Queue priority: 0 = Low, 1 = Normal, 2 = High.
    #[serde(default = "default_priority")]
    pub priority: u8,
    /// Connections used when the download last started (0 = not started yet).
    #[serde(default)]
    pub lanes: u32,
    /// Whether the server supports byte ranges (multi-lane downloads).
    #[serde(default)]
    pub ranged: bool,
    /// Recent speed samples (bytes/s) feeding the inspector sparkline.
    /// Ephemeral display data — not persisted.
    #[serde(skip)]
    pub speed_history: Vec<f64>,
}

impl Download {
    pub fn priority_name(&self) -> &'static str {
        match self.priority {
            0 => "低",
            2 => "高",
            _ => "中",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadStatus {
    Queued,
    Active,
    Paused,
    Completed,
    Failed,
}

impl DownloadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Active => "active",
            DownloadStatus::Paused => "paused",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Failed => "failed",
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedList {
    #[serde(default)]
    downloads: Vec<Download>,
    #[serde(default)]
    next_id: u64,
}

pub struct DownloadManager {
    downloads: Vec<Download>, // newest first (display order)
    next_id: u64,
}

impl Default for DownloadManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DownloadManager {
    pub fn new() -> Self {
        Self {
            downloads: Vec::new(),
            next_id: 1,
        }
    }

    /// Restore the download list; anything that was running becomes paused.
    pub fn load() -> Self {
        let path = config::data_dir().join("downloads.json");
        let saved: PersistedList = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut downloads = saved.downloads;
        for d in &mut downloads {
            if matches!(d.status, DownloadStatus::Active | DownloadStatus::Queued) {
                d.status = DownloadStatus::Paused;
                d.speed = "0 B/s".to_string();
                d.speed_bps = 0.0;
                d.eta.clear();
            }
        }
        let max_num = downloads
            .iter()
            .filter_map(|d| d.id.strip_prefix("dl-").and_then(|n| n.parse::<u64>().ok()))
            .max()
            .unwrap_or(0);
        let next_id = saved.next_id.max(max_num + 1).max(1);
        Self { downloads, next_id }
    }

    pub fn save(&self) {
        let list = PersistedList {
            downloads: self.downloads.clone(),
            next_id: self.next_id,
        };
        let _ = config::write_json(&config::data_dir().join("downloads.json"), &list);
    }

    /// Queue a new download from a URL. It starts running when a slot is free.
    // Reserved for callers that do not customise name, reveal or priority.
    #[allow(dead_code)]
    pub fn add(&mut self, url: &str, dir: &str) -> Download {
        self.add_with(url, dir, None, true, 1)
    }

    /// Queue a new download with a custom file name, reveal flag and priority.
    pub fn add_with(
        &mut self,
        url: &str,
        dir: &str,
        name: Option<&str>,
        reveal: bool,
        priority: u8,
    ) -> Download {
        let url = url.trim().to_string();
        let custom = name.and_then(|n| {
            let cleaned = sanitize_file_name(n);
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        });
        let name = custom.unwrap_or_else(|| name_from_url(&url));
        let now = unix_now();
        let download = Download {
            id: format!("dl-{}", self.next_id),
            url,
            name,
            size: "0 B".to_string(),
            progress: 0,
            speed: "0 B/s".to_string(),
            speed_bps: 0.0,
            eta: String::new(),
            status: DownloadStatus::Queued,
            timestamp: format_clock(now),
            error: None,
            downloaded: 0,
            total: None,
            path: None,
            dir: dir.to_string(),
            added_at: now,
            reveal,
            priority: priority.min(2),
            lanes: 0,
            ranged: false,
            speed_history: Vec::new(),
        };
        self.next_id += 1;
        self.downloads.insert(0, download.clone());
        download
    }

    /// The queued download that should start next: highest priority first,
    /// oldest first within the same priority.
    pub fn next_queued_id(&self) -> Option<String> {
        let mut best: Option<&Download> = None;
        // downloads are newest-first, so iterating in reverse visits oldest first.
        for d in self.downloads.iter().rev() {
            if d.status != DownloadStatus::Queued {
                continue;
            }
            match best {
                Some(b) if d.priority <= b.priority => {}
                _ => best = Some(d),
            }
        }
        best.map(|d| d.id.clone())
    }

    /// 1-based position of a queued download in the start order.
    pub fn queue_position(&self, id: &str) -> Option<usize> {
        let mut queued: Vec<&Download> = self
            .downloads
            .iter()
            .rev()
            .filter(|d| d.status == DownloadStatus::Queued)
            .collect();
        queued.sort_by_key(|a| std::cmp::Reverse(a.priority));
        queued.iter().position(|d| d.id == id).map(|p| p + 1)
    }

    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }

    pub fn downloads_mut(&mut self) -> &mut Vec<Download> {
        &mut self.downloads
    }

    pub fn get(&self, id: &str) -> Option<&Download> {
        self.downloads.iter().find(|d| d.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Download> {
        self.downloads.iter_mut().find(|d| d.id == id)
    }

    /// Drop a download from the library. Reserved for the delete action.
    #[allow(dead_code)]
    pub fn remove(&mut self, id: &str) -> Option<Download> {
        let idx = self.downloads.iter().position(|d| d.id == id)?;
        Some(self.downloads.remove(idx))
    }

    pub fn clear_completed(&mut self) {
        self.downloads
            .retain(|d| d.status != DownloadStatus::Completed);
    }

    pub fn active_count(&self) -> usize {
        self.downloads
            .iter()
            .filter(|d| d.status == DownloadStatus::Active)
            .count()
    }

    pub fn completed_count(&self) -> usize {
        self.downloads
            .iter()
            .filter(|d| d.status == DownloadStatus::Completed)
            .count()
    }

    pub fn total_speed_mbps(&self) -> f32 {
        let bps: f64 = self
            .downloads
            .iter()
            .filter(|d| d.status == DownloadStatus::Active)
            .map(|d| d.speed_bps)
            .sum();
        (bps / (1024.0 * 1024.0)) as f32
    }

    pub fn queued_count(&self) -> usize {
        self.downloads
            .iter()
            .filter(|d| d.status == DownloadStatus::Queued)
            .count()
    }

    /// Pause every active or queued download; returns ids whose engine task is running.
    pub fn pause_all_ids(&mut self) -> Vec<String> {
        let mut to_pause = Vec::new();
        for d in &mut self.downloads {
            if matches!(d.status, DownloadStatus::Active | DownloadStatus::Queued) {
                if d.status == DownloadStatus::Active {
                    to_pause.push(d.id.clone());
                }
                d.status = DownloadStatus::Paused;
                d.speed = "0 B/s".to_string();
                d.speed_bps = 0.0;
                d.eta.clear();
            }
        }
        to_pause
    }

    /// Put every paused download back in the queue; returns true if anything changed.
    pub fn resume_all_queued(&mut self) -> bool {
        let mut changed = false;
        for d in &mut self.downloads {
            if d.status == DownloadStatus::Paused {
                d.status = DownloadStatus::Queued;
                d.error = None;
                changed = true;
            }
        }
        changed
    }
}

/// Derive a display name from a URL's last path segment (never the host).
pub fn name_from_url(url: &str) -> String {
    let cleaned = url.split(['?', '#']).next().unwrap_or(url);
    let after_scheme = cleaned
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(cleaned);
    let path = after_scheme
        .split_once('/')
        .map(|(_, path)| path)
        .unwrap_or("");
    let last = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");
    let decoded = percent_decode(last);
    let last = decoded.trim();
    if last.is_empty() {
        "download.bin".to_string()
    } else {
        last.to_string()
    }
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

/// Make a user-provided file name safe to use on macOS, Windows and Linux.
pub fn sanitize_file_name(name: &str) -> String {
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
    cleaned.chars().take(180).collect()
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn local_offset() -> time::UtcOffset {
    time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)
}

/// "09:42" local time for a unix timestamp.
pub fn format_clock(secs: i64) -> String {
    match time::OffsetDateTime::from_unix_timestamp(secs) {
        Ok(dt) => {
            let dt = dt.to_offset(local_offset());
            format!("{:02}:{:02}", dt.hour(), dt.minute())
        }
        Err(_) => String::new(),
    }
}

fn month_num(month: time::Month) -> &'static str {
    match month {
        time::Month::January => "1",
        time::Month::February => "2",
        time::Month::March => "3",
        time::Month::April => "4",
        time::Month::May => "5",
        time::Month::June => "6",
        time::Month::July => "7",
        time::Month::August => "8",
        time::Month::September => "9",
        time::Month::October => "10",
        time::Month::November => "11",
        time::Month::December => "12",
    }
}

/// Row time label: "09:42" today, "昨天" yesterday, "12月28日" this year, else with year.
pub fn format_row_time(secs: i64) -> String {
    if secs <= 0 {
        return "—".to_string();
    }
    let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(secs) else {
        return "—".to_string();
    };
    let offset = local_offset();
    let dt = dt.to_offset(offset);
    let now = time::OffsetDateTime::now_utc().to_offset(offset);
    let today = now.date();
    let date = dt.date();
    if date == today {
        format!("{:02}:{:02}", dt.hour(), dt.minute())
    } else if date == today - time::Duration::days(1) {
        "昨天".to_string()
    } else if date.year() == today.year() {
        format!("{}月{}日", month_num(date.month()), date.day())
    } else {
        format!(
            "{}年{}月{}日",
            date.year(),
            month_num(date.month()),
            date.day()
        )
    }
}

/// Host part of a URL without scheme, credentials or port; empty if not parseable.
pub fn host_of(url: &str) -> String {
    let after = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let authority = after.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next().unwrap_or("").to_lowercase();
    if host.contains('.') || host == "localhost" {
        host
    } else {
        String::new()
    }
}

/// Host plus the first path segment, e.g. `vimeo.com/912884`, for the source row.
pub fn host_label(url: &str) -> String {
    let host = host_of(url);
    if host.is_empty() {
        return "Direct link".to_string();
    }
    let after = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let path = after.split(['?', '#']).next().unwrap_or(after);
    let mut parts = path.split('/').filter(|s| !s.is_empty());
    let _host_part = parts.next();
    let first = parts.next().unwrap_or("");
    let joined = if first.is_empty() {
        host
    } else {
        format!("{host}/{first}")
    };
    let joined = percent_decode(&joined);
    truncate_chars(&joined, 26)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Uppercase extension of a filename without the dot, or `FILE` when there is none.
pub fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && !ext.is_empty()
                && ext.len() <= 6
                && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            ext.to_uppercase()
        }
        _ => "文件".to_string(),
    }
}

/// Coarse media category derived from a download's extension.
pub fn category_of(name_or_ext: &str) -> &'static str {
    let raw = match name_or_ext.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_string(),
        _ => name_or_ext.to_string(),
    };
    let ext = raw.trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mkv" | "mov" | "avi" | "webm" | "flv" | "wmv" | "mpg" | "mpeg"
        | "ts" | "3gp" | "ogv" => "video",
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "opus" | "wma" | "aiff" | "alac" => {
            "audio"
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "tgz" | "iso" | "dmg" | "pkg"
        | "msi" | "zst" | "cab" => "archive",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf"
        | "epub" | "csv" | "pages" | "numbers" | "key" => "doc",
        _ => "other",
    }
}

pub fn category_label(category: &str) -> &'static str {
    match category {
        "video" => "视频",
        "audio" => "音频",
        "archive" => "压缩包",
        "doc" => "文档",
        _ => "文件",
    }
}

/// Compact capacity without trailing `.0`: `512 GB`, `1.5 TB`, `850 MB`.
pub fn format_capacity(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 || (value - value.round()).abs() < 0.05 {
        format!("{:.0} {}", value, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Extract http(s) links from arbitrary pasted text, one per line, without duplicates.
pub fn extract_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &text[i..];
        let lower_rest = rest.get(..8).map(|s| s.to_ascii_lowercase());
        let starts = lower_rest
            .as_deref()
            .map(|r| r.starts_with("http://") || r.starts_with("https://"))
            .unwrap_or(false);
        if starts {
            let mut end = rest.len();
            for (j, c) in rest.char_indices() {
                if c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | '`')
                {
                    end = j;
                    break;
                }
            }
            let mut link = rest[..end].trim_end_matches(['.', ',', ';', ':']).to_string();
            if let Some(stripped) = link.strip_suffix("&amp;") {
                link = stripped.to_string();
            }
            if link.len() > 8 && !out.contains(&link) {
                out.push(link);
            }
            i += end.max(1);
        } else {
            let step = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            i += step;
        }
    }
    out
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

pub fn format_speed(bps: f64) -> String {
    if bps < 1024.0 {
        format!("{bps:.0} B/s")
    } else if bps < 1024.0 * 1024.0 {
        format!("{:.1} KB/s", bps / 1024.0)
    } else {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    }
}

pub fn format_eta(secs: u64) -> String {
    if secs < 60 {
        format!("剩余 0:{secs:02}")
    } else if secs < 3600 {
        format!("剩余 {}:{:02}", secs / 60, secs % 60)
    } else {
        format!("剩余 {} 时 {:02} 分", secs / 3600, (secs % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_from_url_basics() {
        assert_eq!(
            name_from_url("https://example.com/files/report.pdf?token=1"),
            "report.pdf"
        );
        assert_eq!(name_from_url("https://example.com/download/"), "download");
        assert_eq!(name_from_url("https://example.com/"), "download.bin");
        assert_eq!(name_from_url("https://example.com"), "download.bin");
        assert_eq!(name_from_url("https://example.com/a%20b.txt"), "a b.txt");
    }

    #[test]
    fn add_starts_queued_with_incrementing_ids() {
        let mut m = DownloadManager::new();
        let a = m.add("https://example.com/a.zip", "/tmp");
        let b = m.add("https://example.com/b.zip", "/tmp");
        assert_eq!(a.id, "dl-1");
        assert_eq!(b.id, "dl-2");
        assert_eq!(a.status, DownloadStatus::Queued);
        assert_eq!(m.downloads().len(), 2);
    }

    #[test]
    fn format_helpers() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_speed(2048.0), "2.0 KB/s");
        assert_eq!(format_eta(42), "剩余 0:42");
        assert_eq!(format_eta(125), "剩余 2:05");
        assert_eq!(format_eta(3725), "剩余 1 时 02 分");
    }

    #[test]
    fn host_and_category_helpers() {
        assert_eq!(host_of("https://vimeo.com/912884/aurora.mp4?x=1"), "vimeo.com");
        assert_eq!(host_of("http://user:pw@cdn.example.org:8080/a.bin"), "cdn.example.org");
        assert_eq!(host_of("not a url"), "");
        assert_eq!(host_label("https://vimeo.com/912884/aurora.mp4"), "vimeo.com/912884");
        assert_eq!(ext_of("Aurora — 4K Short Film.mp4"), "MP4");
        assert_eq!(ext_of("README"), "文件");
        assert_eq!(category_of("song.flac"), "audio");
        assert_eq!(category_of("ubuntu.iso"), "archive");
        assert_eq!(category_of("paper.pdf"), "doc");
        assert_eq!(category_of("blob.bin"), "other");
        assert_eq!(category_of("mp4"), "video");
        assert_eq!(format_capacity(512 * 1024 * 1024 * 1024), "512 GB");
    }

    #[test]
    fn extract_links_dedupes_and_trims() {
        let links = extract_links(
            "See https://example.com/a.zip, and (http://example.org/b.bin). Again https://example.com/a.zip",
        );
        assert_eq!(
            links,
            vec![
                "https://example.com/a.zip".to_string(),
                "http://example.org/b.bin".to_string()
            ]
        );
        assert!(extract_links("no links here").is_empty());
    }

    #[test]
    fn priority_queue_orders_high_first_then_oldest() {
        let mut m = DownloadManager::new();
        let a = m.add("https://example.com/a.zip", "/tmp");
        let b = m.add_with("https://example.com/b.zip", "/tmp", Some("custom.zip"), false, 2);
        let c = m.add("https://example.com/c.zip", "/tmp");
        assert_eq!(b.name, "custom.zip");
        assert!(!b.reveal);
        assert_eq!(m.next_queued_id().as_deref(), Some(b.id.as_str()));
        assert_eq!(m.queue_position(&b.id), Some(1));
        assert_eq!(m.queue_position(&a.id), Some(2));
        m.get_mut(&b.id).unwrap().status = DownloadStatus::Completed;
        assert_eq!(m.next_queued_id().as_deref(), Some(a.id.as_str()));
        assert_eq!(m.queue_position(&c.id), Some(2));
    }

    #[test]
    fn clear_completed_keeps_others() {
        let mut m = DownloadManager::new();
        let a = m.add("https://example.com/a.zip", "/tmp");
        let b = m.add("https://example.com/b.zip", "/tmp");
        m.get_mut(&a.id).unwrap().status = DownloadStatus::Completed;
        m.clear_completed();
        assert_eq!(m.downloads().len(), 1);
        assert_eq!(m.downloads()[0].id, b.id);
    }
}
