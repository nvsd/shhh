#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/target/release/Shhh.app"
BIN="$ROOT/target/release/shhh"
CLI="$ROOT/target/release/shhh-cli"
GM="$ROOT/target/release/shhh-gm"
ICNS="$ROOT/crates/shhh-app/assets/icon/AppIcon.icns"

WEB="$ROOT/target/release/shhh-web"

# Always rebuild, so the bundle never ships stale binaries (cargo skips what's up to date).
echo "Building release binaries..."
(cd "$ROOT" && cargo build --release --workspace)

if [[ ! -x "$GM" ]]; then
  echo "warning: the Google Messages helper (shhh-gm) wasn't built. Install Go (brew install go) and run this again." >&2
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/shhh"
[[ -x "$CLI" ]] && cp "$CLI" "$APP/Contents/MacOS/shhh-cli"
[[ -x "$GM" ]] && cp "$GM" "$APP/Contents/MacOS/shhh-gm"
cp "$WEB" "$APP/Contents/MacOS/shhh-web"
cp "$ICNS" "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Shhh</string>
  <key>CFBundleDisplayName</key>
  <string>Shhh</string>
  <key>CFBundleIdentifier</key>
  <string>app.shhh.desktop</string>
  <key>CFBundleVersion</key>
  <string>0.1.0</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleExecutable</key>
  <string>shhh</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP"
echo "Bundled: $APP"
