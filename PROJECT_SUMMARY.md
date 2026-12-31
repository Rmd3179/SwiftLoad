# SwiftLoad — Project Summary

Cross-platform (macOS / Windows / Linux) download manager built with **Rust + Slint 1.19**,
styled with the Calm Velocity design system and Apple HIG principles.

## Status: v0.2.0 (real download engine)

Compiles cleanly (`cargo check`, `clippy`), 13 tests pass, app launches on macOS. Real
segmented HTTP(S) downloads work with resume, queueing, speed limit, persistence and a
Settings dialog. Feature parity work with the reference project
(`anefzaoui/misterdownloadmanager`, clean-room) continues from here.

## Stack

- Rust 2021, `slint` 1.19 (winit + femtovg backend by default)
- `slint-build` compiles `src/swiftload.slint` at build time (`build.rs`)
- `tokio` (multi-thread runtime), `tokio-util` (`CancellationToken`), `reqwest` 0.12
  (rustls, stream, http2), `futures-util`
- `serde` / `serde_json` for settings and download-list persistence

## Files

| Path | Purpose |
|---|---|
| `src/main.rs` | Entry point, app state, scheduling (`pump`), Slint callbacks, 150 ms event/UI timer |
| `src/config.rs` | `Settings`, cross-platform app data paths, atomic JSON writes, `unique_path_for` |
| `src/download_manager.rs` | Download model, `DownloadStatus`, list persistence, formatting helpers |
| `src/engine.rs` | Multi-connection HTTP engine: probe, segment planner, workers, resume state, rate limiter |
| `src/swiftload.slint` | Declarative UI: palette, components, main window, Add + Settings dialogs |
| `build.rs` | Compiles the Slint UI |
| `Cargo.toml` | Dependencies and release profile |
| `macos/Info.plist`, `windows/SwiftLoad.manifest` | Platform packaging metadata |
| `design/` | Penpot exported screens and foundations boards |

## Engine overview

- **Main loop** (`engine_main`): owns `reqwest::Client`, rate limiter, map of active task
  tokens/handles. Commands: `Start`, `Pause`, `Remove`, `SetSpeedLimit`, `Shutdown`.
- **Probe**: `GET` with `Range: bytes=0-0` and `Accept-Encoding: identity`; reads
  `Content-Range`, `Content-Length`, `ETag`, `Last-Modified`, `Content-Disposition`.
- **Segmented path**: file split into `connections` segments (min 256 KiB); workers pull
  segment indexes from a shared `VecDeque`, `seek` + `write_all` into the preallocated
  `.swiftload.part`, retry transient errors, update per-segment `done` counters.
- **Resume**: `.swiftload.state` JSON holds URL, total, validators and segment table;
  atomic write; `If-Range` protects against changed files (`FileChanged` → cleanup).
- **Single-stream fallback**: used when the server ignores `Range` (200 response).
- **Rate limiter**: shared token bucket (global KB/s limit, 0 = unlimited), cancellable
  waits.
- **Events to UI**: `Metadata`, `Progress` (250 ms, EMA speed + ETA), `Paused`, `Completed`,
  `Failed`.

## UI structure

- **Top bar** — brand mark, "SwiftLoad / Calm velocity downloads", CALM VELOCITY pill
- **Sidebar** — LIBRARY filters (All / Active / Queued / Paused / Completed / Failed),
  QUEUES and SCHEDULE sections (visual placeholders), version footer
- **Toolbar** — New Download (primary), Pause All, Resume All, Clear Completed, Settings,
  search field
- **List** — `DownloadCard` rows: status glyph (queued/active/paused/completed/failed),
  name + status, size · time · speed · ETA (or error on failed rows), progress bar,
  percent, pause/resume/retry and remove buttons. Active rows get a blue border + soft glow.
- **Footer** — counts (active/queued/completed), total active speed, save folder, speed limit
- **Add-download dialog** — URL input with `http(s)://` validation and inline error
- **Settings dialog** — download folder, connections stepper, simultaneous downloads
  stepper, speed limit, auto-resume checkbox, inline error

## Persistence

Per-user app data folder (`~/Library/Application Support/SwiftLoad` on macOS,
`%APPDATA%\SwiftLoad` on Windows, `~/.local/share/SwiftLoad` on Linux):

- `settings.json` — `download_dir`, `connections`, `max_concurrent`, `speed_limit_kbps`,
  `auto_resume`
- `downloads.json` — download list + `next_id`; running downloads restore as paused (unless
  auto-resume is enabled)

## Commands

```bash
cargo run --release   # build + launch
cargo test            # 13 tests (unit + local HTTP server integration)
cargo check           # fast type check
cargo fmt / cargo clippy --all-targets
```

Network note: `static.crates.io` was unreachable from this machine; crates were fetched
via the rsproxy mirror configured in `~/.cargo/config.toml`.

## Next steps (parity roadmap)

1. Per-download options: custom headers/User-Agent, referer, per-site rules, mirrors.
2. Scheduler (start/stop times), bandwidth scheduling, per-queue concurrency.
3. Torrent/magnet support, video extraction (yt-dlp/ffmpeg), gallery/playlist support.
4. Browser integration / clipboard watching, M3U8/HLS downloads.
5. Integrity checks (checksums), FTP, proxy settings.
6. Tray icon, notifications, keyboard shortcuts, macOS `.app` bundle and Windows installer.
