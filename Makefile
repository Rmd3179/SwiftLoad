# SwiftLoad Makefile

.PHONY: all build run test clean format clippy check release install help

# Default target
all: check

# Build the project
build:
	@echo "🔨 Building SwiftLoad..."
	cargo build

# Run the project
run:
	@echo "🚀 Running SwiftLoad..."
	cargo run

# Run tests
test:
	@echo "🧪 Running tests..."
	cargo test

# Run tests with coverage
test-coverage:
	@echo "📊 Running tests with coverage..."
	cargo tarpaulin --out Html --output-dir coverage

# Format code
format:
	@echo "✨ Formatting code..."
	cargo fmt

# Check code style
check:
	@echo "🔍 Checking code..."
	cargo check

# Run linter
clippy:
	@echo "🔍 Running clippy..."
	cargo clippy -- -D warnings

# Build release version
release:
	@echo "📦 Building release version..."
	cargo build --release

# Install release version
install: release
	@echo "📥 Installing SwiftLoad..."
	@if [ "$(OS)" = "Windows_NT" ]; then \
		cp target/release/swiftload.exe /usr/local/bin/; \
	else \
		cp target/release/swiftload /usr/local/bin/; \
	fi
	@echo "✅ SwiftLoad installed successfully!"

# Clean build artifacts
clean:
	@echo "🧹 Cleaning build artifacts..."
	cargo clean

# Run all checks
all-checks: check format clippy test
	@echo "✅ All checks passed!"

# Rebuild and run
rebuild: clean build run

# Help
help:
	@echo "SwiftLoad Makefile Commands:"
	@echo ""
	@echo "  make build          - Build the project"
	@echo "  make run            - Run the project"
	@echo "  make test           - Run tests"
	@echo "  make test-coverage  - Run tests with coverage"
	@echo "  make format         - Format code"
	@echo "  make check          - Check code"
	@echo "  make clippy         - Run linter"
	@echo "  make release        - Build release version"
	@echo "  make install        - Install release version"
	@echo "  make clean          - Clean build artifacts"
	@echo "  make all-checks     - Run all checks"
	@echo "  make rebuild        - Clean, build and run"
	@echo "  make help           - Show this help message"
	@echo ""
	@echo "Examples:"
	@echo "  make build && make run"
	@echo "  make release && make install"
