# Changelog

## [0.2.0] - 2026-12-30

Real download engine, persistence and settings.

### Added
- **Multi-connection HTTP(S) engine** (`src/engine.rs`): reqwest (rustls) + Tokio runtime on
  a background thread. Probes with `Range: bytes=0-0`, splits files into byte-range
  segments (up to 16) fetched by parallel workers writing at their own offsets into a
  preallocated `.swiftload.part` file.
- **Resume**: `.swiftload.state` journal (segment table + `ETag`/`Last-Modified`) saved
  atomically; pause/quit/restart continues from stored offsets; `If-Range` detects a file
  that changed on the server.
- **Retries** with exponential backoff for transient network and server errors.
- **Single-stream fallback** for servers without byte-range support.
- **Queueing**: up to `max_concurrent` downloads run at once, the rest wait as *Queued* and
  start automatically when slots free up.
- **Global speed limit** (token-bucket limiter shared by all connections).
- **Settings dialog**: download folder, connections per download, simultaneous downloads,
  speed limit, auto-resume on launch.
- **Persistence** (`src/config.rs`, `download_manager.rs`): `settings.json` and
  `downloads.json` in the per-user app data folder, written atomically.
- **UI**: Queued status/filter, queued card styling, retry button for failed rows, ETA per
  row, footer shows save folder and speed limit.
- **Engine events** (`Metadata`, `Progress`, `Paused`, `Completed`, `Failed`) drained on a
  150 ms Slint timer; downloads list saved about once a second while active and immediately
  on terminal events.
- **Tests** (13 total): new local TCP HTTP-server integration tests for segmented
  downloads, pause → state → resume, single-stream fallback, and partial-file cleanup on
  remove; plus resume-state and segment-planning unit tests.
- `unique_path_for` avoids overwriting existing files or partials (`name (1).ext`).

### Changed
- `name_from_url` now ignores the host (bare-domain URLs fall back to `download.bin`).
- Removing a row or clearing completed downloads keeps finished files on disk and removes
  partial files of unfinished downloads.
- `Cargo.toml` version bumped to 0.2.0; added `tokio`, `tokio-util`, `reqwest`,
  `futures-util`.
- `Download` gained `downloaded`, `total`, `path`, `dir`, `speed_bps`, `eta` and
  `DownloadStatus::Queued`.

### Removed
- Simulated `DownloadManager::tick()` progress engine and the seeded demo downloads.
- `config.example.toml` now documents the real `settings.json` format.

### Known limitations
- No torrents/magnets, video extraction, browser integration, scheduler, per-site rules,
  mirrors, checksums or tray yet.
- Changing connections/simultaneous limits applies to new and resumed downloads.
  `max_concurrent` is enforced for newly started downloads immediately.
- Non-range servers restart from zero after a pause (no resume without ranges).

## [0.1.0] - 2026-12-30

First working Rust + Slint desktop version.

### Added
- Cross-platform Slint UI (`src/swiftload.slint`) with Calm Velocity palette,
  ambient glows and Apple HIG-style layout (top bar, sidebar, toolbar, list, footer).
- `DownloadManager` (`src/download_manager.rs`): add by URL, pause/resume,
  remove, pause-all, resume-all, clear-completed, counts, total active speed.
- Simulated progress engine (`tick()`, 500 ms Slint timer).
- Add-download dialog (validates `http(s)://`, derives file name from URL).
- Search filter + sidebar status filters (All / Active / Paused / Completed / Failed).
- Per-row actions (pause/resume, remove) and live status summary.
- 5 unit tests for the download manager.
- macOS `Info.plist` and Windows manifest for packaging.
