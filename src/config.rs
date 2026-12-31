// Application settings and on-disk storage (cross-platform paths, no extra deps).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub download_dir: String,
    /// Connections (segments fetched in parallel) per download.
    pub connections: u32,
    /// How many downloads may run at the same time.
    pub max_concurrent: u32,
    /// Global speed limit in KB/s; 0 = unlimited.
    pub speed_limit_kbps: u32,
    /// Resume unfinished downloads automatically when SwiftLoad starts.
    pub auto_resume: bool,
    /// UI theme: "light" or "dark".
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir().to_string_lossy().to_string(),
            connections: 8,
            max_concurrent: 3,
            speed_limit_kbps: 0,
            auto_resume: false,
            theme: "light".to_string(),
        }
    }
}

impl Settings {
    /// Clamp values to sane ranges and fill in an empty download folder.
    pub fn normalized(mut self) -> Self {
        self.connections = self.connections.clamp(1, 16);
        self.max_concurrent = self.max_concurrent.clamp(1, 10);
        if self.download_dir.trim().is_empty() {
            self.download_dir = default_download_dir().to_string_lossy().to_string();
        }
        if self.theme != "dark" {
            self.theme = "light".to_string();
        }
        self
    }

    pub fn speed_limit_bps(&self) -> Option<u64> {
        if self.speed_limit_kbps == 0 {
            None
        } else {
            Some(self.speed_limit_kbps as u64 * 1024)
        }
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_download_dir() -> PathBuf {
    home_dir().join("Downloads").join("SwiftLoad")
}

/// Per-user application data folder.
pub fn data_dir() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        home_dir().join("Library").join("Application Support")
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Roaming"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"))
    };
    let dir = base.join("SwiftLoad");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Write JSON atomically (temp file + rename).
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value).unwrap_or_default())?;
    fs::rename(&tmp, path)
}

pub fn load_settings() -> Settings {
    let s: Settings = read_json(&data_dir().join("settings.json"));
    s.normalized()
}

pub fn save_settings(settings: &Settings) {
    let _ = write_json(&data_dir().join("settings.json"), settings);
}

/// Shorten a path under the user's home folder to `~/...` for display.
pub fn shorten_home(path: &str) -> String {
    let home = home_dir().to_string_lossy().to_string();
    let trimmed = path.trim();
    if trimmed == home {
        return "~".to_string();
    }
    for sep in ['/', '\\'] {
        let prefix = format!("{home}{sep}");
        if let Some(rest) = trimmed.strip_prefix(&prefix) {
            return format!("~{sep}{rest}");
        }
    }
    trimmed.to_string()
}

/// Free and total bytes of the filesystem containing `path`.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    disk_space_impl(path)
}

#[cfg(unix)]
fn disk_space_impl(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let block = if st.f_frsize > 0 {
        st.f_frsize as u64
    } else {
        st.f_bsize as u64
    };
    let total = (st.f_blocks as u64).saturating_mul(block);
    let free = (st.f_bavail as u64).saturating_mul(block);
    Some((free, total))
}

#[cfg(windows)]
fn disk_space_impl(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        None
    } else {
        Some((free, total))
    }
}

#[cfg(not(any(unix, windows)))]
fn disk_space_impl(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// Ensure the download directory exists and return it.
pub fn ensure_download_dir(settings: &Settings) -> PathBuf {
    let dir = PathBuf::from(settings.download_dir.trim());
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Unique final path inside `dir`: "name.ext", "name (1).ext", ...
/// Also avoids clobbering an existing `.swiftload.part` / `.swiftload.state`.
pub fn unique_path_for(dir: &Path, name: &str) -> PathBuf {
    let free = |candidate: &Path| {
        let part = PathBuf::from(format!("{}.swiftload.part", candidate.display()));
        let state = PathBuf::from(format!("{}.swiftload.state", candidate.display()));
        !candidate.exists() && !part.exists() && !state.exists()
    };
    let candidate = dir.join(name);
    if free(&candidate) {
        return candidate;
    }
    let name_path = Path::new(name);
    let stem = name_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let ext = name_path.extension().and_then(|s| s.to_str());
    for n in 1..10_000 {
        let candidate_name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(candidate_name);
        if free(&candidate) {
            return candidate;
        }
    }
    dir.join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_clamped() {
        let s = Settings {
            download_dir: "  ".into(),
            connections: 99,
            max_concurrent: 0,
            speed_limit_kbps: 10,
            auto_resume: true,
            theme: "bogus".into(),
        }
        .normalized();
        assert_eq!(s.connections, 16);
        assert_eq!(s.max_concurrent, 1);
        assert!(!s.download_dir.trim().is_empty());
        assert_eq!(s.speed_limit_bps(), Some(10 * 1024));
        assert_eq!(s.theme, "light");
    }
}
