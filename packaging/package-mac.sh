#!/bin/zsh
# Builds a macOS distribution for SwiftLoad:
#   universal binary (arm64 + x86_64) -> SwiftLoad.app -> signed -> .dmg
# Output lands in dist/. Requires: rustup targets aarch64-apple-darwin and
# x86_64-apple-darwin, iconutil/hdiutil (macOS built-ins).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

echo "==> release builds ($VERSION)"
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

echo "==> app icon"
swiftc -O packaging/icon.swift -o "$TMP/icon"
mkdir -p "$TMP/SwiftLoad.iconset"
print -r -- '16 icon_16x16
32 icon_16x16@2x
32 icon_32x32
64 icon_32x32@2x
128 icon_128x128
256 icon_128x128@2x
256 icon_256x256
512 icon_256x256@2x
512 icon_512x512
1024 icon_512x512@2x' | while read -r sz name; do
  "$TMP/icon" "$sz" "$TMP/SwiftLoad.iconset/$name.png" >/dev/null
done
iconutil -c icns "$TMP/SwiftLoad.iconset" -o "$TMP/AppIcon.icns"

echo "==> bundle"
rm -rf dist/SwiftLoad.app
mkdir -p dist/SwiftLoad.app/Contents/MacOS dist/SwiftLoad.app/Contents/Resources
lipo -create \
  target/aarch64-apple-darwin/release/swiftload \
  target/x86_64-apple-darwin/release/swiftload \
  -output dist/SwiftLoad.app/Contents/MacOS/swiftload
cp macos/Info.plist dist/SwiftLoad.app/Contents/Info.plist
cp "$TMP/AppIcon.icns" dist/SwiftLoad.app/Contents/Resources/AppIcon.icns
print -r -- 'APPL????' > dist/SwiftLoad.app/Contents/PkgInfo

echo "==> ad-hoc sign"
codesign --force --deep -s - dist/SwiftLoad.app

echo "==> dmg"
mkdir -p "$TMP/dmg"
cp -R dist/SwiftLoad.app "$TMP/dmg/"
ln -s /Applications "$TMP/dmg/Applications"
rm -f "dist/SwiftLoad-$VERSION-macos-universal.dmg"
hdiutil create -volname SwiftLoad -srcfolder "$TMP/dmg" -ov -format UDZO \
  "dist/SwiftLoad-$VERSION-macos-universal.dmg" >/dev/null

echo "==> done"
lipo -archs dist/SwiftLoad.app/Contents/MacOS/swiftload
ls -lh dist/