#!/bin/bash

# SwiftLoad Run Script

echo "🚀 Starting SwiftLoad..."

# Check if Rust is installed
if ! command -v cargo &> /dev/null; then
    echo "❌ Rust/Cargo not found. Please install Rust from https://rustup.rs/"
    exit 1
fi

# Check if Slint is available
if ! cargo check --message-format short 2>&1 | grep -q "slint"; then
    echo "⚠️  Slint dependencies not found. Building project..."
    cargo build
else
    echo "✅ Dependencies found. Running project..."
    cargo run
fi
