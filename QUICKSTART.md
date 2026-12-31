# SwiftLoad - Quick Start Guide

Get SwiftLoad up and running in minutes!

## Installation

### Option 1: From Source (Recommended for Development)

#### macOS

1. Install Rust:
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source $HOME/.cargo/env
```

2. Clone and build:
```bash
git clone https://github.com/swiftload/swiftload.git
cd swiftload
cargo build --release
```

3. Run:
```bash
./target/release/swiftload
```

#### Windows

1. Install Rust:
   - Download from https://rustup.rs/
   - Run the installer
   - Restart your terminal

2. Clone and build:
```bash
git clone https://github.com/swiftload/swiftload.git
cd swiftload
cargo build --release
```

3. Run:
```bash
cargo run --release
```

### Option 2: Using Scripts

#### macOS/Linux
```bash
chmod +x run.sh
./run.sh
```

#### Windows
```bash
run.bat
```

## First Steps

### Adding Your First Download

1. Click **"New Download"** button in the toolbar
2. Paste the URL you want to download
3. Click **"Add"** or press `⌘N` (macOS) / `Ctrl+N` (Windows)

### Managing Downloads

- **Pause**: Click the pause button on a download item
- **Resume**: Click the resume button on a paused download
- **Remove**: Right-click on a download and select "Remove"
- **Clear Completed**: Click "Clear Completed" in the toolbar

### Using Queues

1. Select a queue from the sidebar (e.g., "Default Queue")
2. Downloads will be added to the selected queue
3. You can create custom queues for organizing downloads

### Filtering Downloads

Use the filter bar to:
- Search by name
- Sort by name, size, progress, or speed
- Filter by status (Active, Paused, Completed, Failed)

## Keyboard Shortcuts

| Shortcut | Action |
|----------|--------|
| `⌘N` / `Ctrl+N` | New Download |
| `⌘P` / `Ctrl+P` | Pause All |
| `⌘R` / `Ctrl+R` | Resume All |
| `⌘C` / `Ctrl+C` | Clear Completed |
| `⌘L` / `Ctrl+L` | Show Log |
| `⌘S` / `Ctrl+S` | Settings |
| `Escape` | Pause download |
| `Space` | Resume download |

## Configuration

Create a `config.toml` file in the SwiftLoad directory with your preferences:

```toml
[download]
directory = "~/Downloads"
max_concurrent = 5
bandwidth_limit = 0

[ui]
theme = "light"
window_width = 1000
window_height = 700
```

See `config.example.toml` for all available options.

## Troubleshooting

### Build Fails

**Problem**: Build fails with "slint not found"

**Solution**:
```bash
cargo build
```

### UI Doesn't Load

**Problem**: Application launches but UI is blank

**Solution**:
1. Make sure you have Rust 1.70 or later
2. Update Slint: `cargo update slint`
3. Clear cache: `cargo clean`

### Downloads Don't Start

**Problem**: Downloads show as active but don't progress

**Solution**:
1. Check your internet connection
2. Verify the URL is valid
3. Check the log for errors (`⌘L`)

### Memory Issues

**Problem**: Application uses too much memory

**Solution**:
1. Reduce `max_concurrent` in config
2. Close unused queues
3. Clear completed downloads regularly

## Next Steps

- Read the [full documentation](https://docs.swiftload.dev)
- Join our [Discord community](https://discord.gg/swiftload)
- Report bugs via [GitHub Issues](https://github.com/swiftload/swiftload/issues)
- Contribute to the project!

## Getting Help

- **Documentation**: https://docs.swiftload.dev
- **Discord**: https://discord.gg/swiftload
- **GitHub**: https://github.com/swiftload/swiftload/issues
- **Twitter**: @SwiftLoadApp

## Support

If you need help, please:
1. Check the [troubleshooting section](#troubleshooting)
2. Search existing [issues](https://github.com/swiftload/swiftload/issues)
3. Open a new [issue](https://github.com/swiftload/swiftload/issues/new)
4. Join our [Discord](https://discord.gg/swiftload) for real-time help
