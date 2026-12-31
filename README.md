# SwiftLoad

Calm velocity download manager — a cross-platform desktop app built with **Rust + Slint**.
Runs natively on **macOS** and **Windows** (and Linux), styled after Apple's Human Interface Guidelines.

## v0.2 status

Real multi-connection HTTP(S) download engine with resume, retries, queueing and a speed limit.
Settings and the download list persist across restarts.

### What works

- **Segmented downloads** — files are split into up to 16 byte-range segments fetched in
  parallel (default 8, configurable in Settings). Servers without `Range` support fall back
  to a single stream.
- **Resume** — a `.swiftload.part` sparse file and `.swiftload.state` journal are kept next to
  the download. Pausing, quitting or losing the connection keeps completed bytes; resuming
  (even after a restart) continues from the last saved segment offsets. `If-Range` detects a
  file that changed on the server.
- **Automatic retries** — probes and segments retry transient failures (timeouts, dropped
  connections, 408/429/5xx) with exponential backoff.
- **Queue** — up to 10 downloads run at once (default 3); the rest wait as *Queued* and start
  automatically when a slot frees up. Pause All / Resume All and per-row pause, resume,
  retry (failed) and remove.
- **Speed limit** — a global token-bucket limiter shared by all connections
  (Settings → KB/s, 0 = unlimited).
- **Persistence** — settings and the download list live in the per-user app data folder;
  unfinished downloads come back paused (or resume automatically when
  *Resume unfinished downloads on launch* is enabled).
- **UI** — sidebar filters (All / Active / Queued / Paused / Completed / Failed), live search,
  real progress, speed and ETA per row, total active speed in the footer, Add Download
  dialog and Settings dialog.
- **File naming** — uses `Content-Disposition` when the server provides it, otherwise the
  URL's last path segment; names are sanitized and never overwrite existing files
  (`name (1).ext`).
- **Persistence of finished files** — removing a row or clearing completed downloads never
  deletes files already on disk; partial files of unfinished downloads are cleaned up.

### Not there yet

- Torrents / magnets, video extraction (yt-dlp/ffmpeg), browser integration, scheduler,
  per-site rules, mirrors, FTP, checksums, system tray. The reference project for feature
  parity is [`anefzaoui/misterdownloadmanager`](https://github.com/anefzaoui/misterdownloadmanager);
  SwiftLoad is a clean-room implementation inspired by its feature set.

## Settings

Open **Settings** in the toolbar:

| Setting | Meaning |
|---|---|
| Download folder | Where new files are saved (created on demand) |
| Connections per download | Parallel byte-range connections (1–16) |
| Simultaneous downloads | How many downloads run at once (1–10) |
| Speed limit (KB/s) | Global cap; `0` = unlimited |
| Resume unfinished downloads on launch | Re-queue paused downloads when the app starts |

Settings and state are stored as JSON under the per-user app data folder:

- macOS: `~/Library/Application Support/SwiftLoad/`
- Windows: `%APPDATA%\SwiftLoad\`
- Linux: `~/.local/share/SwiftLoad/`

See `config.example.toml` for a sample `settings.json`.

## Run

Requirements: Rust 1.75+ (install via https://rustup.rs).

```bash
cargo run --release
```

First build downloads the dependency tree (Slint, reqwest with rustls, tokio). If crates.io
is slow from your network, add the rsproxy mirror to `~/.cargo/config.toml`:

```toml
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"
```

## Test

```bash
cargo test
```

13 tests: URL naming, settings clamping, formatting, resume-state parsing, segment
planning, plus local-HTTP-server integration tests for segmented downloads, pause/resume,
single-stream fallback and partial-file cleanup.

## Project layout

```
SwiftLoad/
├── Cargo.toml
├── build.rs                 # compiles src/swiftload.slint
├── src/
│   ├── main.rs              # app entry, callbacks, scheduling, engine event pump
│   ├── config.rs            # settings, app data paths, atomic JSON writes
│   ├── download_manager.rs  # download model, persistence, status helpers
│   ├── engine.rs            # multi-connection HTTP engine (tokio + reqwest)
│   └── swiftload.slint      # declarative UI (Calm Velocity palette)
├── design/                  # Penpot exports & design reference
├── macos/Info.plist
└── windows/SwiftLoad.manifest
```

## How the engine works

- `Engine` owns a Tokio runtime on a background thread; the UI talks to it through a
  command channel (`Start`, `Pause`, `Remove`, `SetSpeedLimit`, `Shutdown`) and drains
  `EngineEvent`s on a 150 ms Slint timer.
- A fresh download is **probed** with `GET Range: bytes=0-0` to learn size, range support
  and validators (`ETag`, `Last-Modified`, `Content-Disposition`).
- When ranges are supported, the file is split into segments (≥ 256 KiB each) and a pool of
  worker tasks pulls segment indexes from a shared queue. Each worker writes with
  `seek` + `write_all` at its own offset into the preallocated `.part` file, so one HTTP
  connection per worker streams a segment to completion.
- Progress is computed from atomically updated downloaded counters; speed is an
  exponential moving average over 250 ms samples; ETA is derived from speed.
- State is saved atomically (temp + rename) on pause, failure, completion and about once a
  second while downloading.

## Design tokens (Calm Velocity)

| Token | Value |
|---|---|
| Background | `#F4F4F7` |
| Surface | `#FFFFFF` |
| Border | `#DDDDE3` |
| Text | `#1D1D1F` |
| Primary | `#007AFF` |
| Success | `#34C759` |
| Warning | `#FF9500` |
| Error | `#FF3B30` |

## License

MIT
