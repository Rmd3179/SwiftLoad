@echo off
REM SwiftLoad Run Script for Windows

echo 🚀 Starting SwiftLoad...

REM Check if Rust is installed
cargo --version >nul 2>&1
if errorlevel 1 (
    echo ❌ Rust/Cargo not found. Please install Rust from https://rustup.rs/
    pause
    exit /b 1
)

REM Check if Slint is available
cargo check --message-format short >nul 2>&1
if errorlevel 1 (
    echo ⚠️  Slint dependencies not found. Building project...
    cargo build
) else (
    echo ✅ Dependencies found. Running project...
    cargo run
)

pause
