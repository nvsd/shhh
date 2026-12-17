#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/target/release/Shhh.app"
BIN="$ROOT/target/release/shhh"
CLI="$ROOT/target/release/shhh-cli"
GM="$ROOT/target/release/shhh-gm"
ICNS="$ROOT/crates/shhh-app/assets/icon/AppIcon.icns"

WEB="$ROOT/target/release/shhh-web"
AUTH="$ROOT/target/release/shhh-auth"

# Always rebuild, so the bundle never ships stale binaries (cargo skips what's up to date).
echo "Building release binaries..."
(cd "$ROOT" && cargo build --release --workspace)

# Without Go, cargo can't build the Google Messages helper (shhh-gm), so take the one CI built
# for the latest GitHub release. Set SHHH_NO_FETCH=1 to skip that.
REPO="${SHHH_RELEASE_REPO:-nvsd/shhh}"
fetch_gm() {
  [[ "$(uname -m)" == "arm64" ]] || { echo "Releases only carry an Apple silicon helper." >&2; return 1; }
  local base="https://github.com/$REPO/releases/latest/download"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  echo "Go isn't installed, so fetching the Google Messages helper from the latest release..."
  if curl -fsSL "$base/shhh-gm-macos-arm64" -o "$tmp/shhh-gm"; then
    # Check it against the release's checksums when they list it.
    if curl -fsSL "$base/SHA256SUMS.txt" -o "$tmp/sums" && grep -q " shhh-gm-macos-arm64\$" "$tmp/sums"; then
      local want got
      want="$(awk '$2 == "shhh-gm-macos-arm64" { print $1 }' "$tmp/sums")"
      got="$(shasum -a 256 "$tmp/shhh-gm" | awk '{ print $1 }')"
      [[ "$want" == "$got" ]] || { echo "The downloaded helper doesn't match the release checksum." >&2; return 1; }
    fi
  else
    # Older releases only have the app itself: take the helper out of it.
    curl -fsSL "$base/Shhh-macos-arm64.tar.gz" -o "$tmp/app.tar.gz" || return 1
    tar -xzf "$tmp/app.tar.gz" -C "$tmp" Shhh.app/Contents/MacOS/shhh-gm || return 1
    mv "$tmp/Shhh.app/Contents/MacOS/shhh-gm" "$tmp/shhh-gm"
  fi
  chmod +x "$tmp/shhh-gm"
  mv "$tmp/shhh-gm" "$GM"
}

if ! command -v go >/dev/null 2>&1 && [[ "${SHHH_NO_FETCH:-0}" == "0" ]]; then
  fetch_gm || echo "warning: couldn't fetch the Google Messages helper; keeping whatever is in target/release." >&2
fi

if [[ ! -x "$GM" ]]; then
  echo "warning: there's no Google Messages helper (shhh-gm), so Google Messages won't connect. Install Go (brew install go) or check your network, and run this again." >&2
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/shhh"
[[ -x "$CLI" ]] && cp "$CLI" "$APP/Contents/MacOS/shhh-cli"
[[ -x "$GM" ]] && cp "$GM" "$APP/Contents/MacOS/shhh-gm"
cp "$WEB" "$APP/Contents/MacOS/shhh-web"
# The sign-in keeper. A copy that is already running keeps running (and keeps everyone signed in).
cp "$AUTH" "$APP/Contents/MacOS/shhh-auth"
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
