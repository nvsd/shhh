#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/target/release/Shhh.app"
BIN="$ROOT/target/release/shhh"
CLI="$ROOT/target/release/shhh-cli"
GM="$ROOT/target/release/shhh-gm"
ICNS="$ROOT/apps/desktop/assets/icon/AppIcon.icns"

WEB="$ROOT/target/release/shhh-web"
AUTH="$ROOT/target/release/shhh-auth"

# Always rebuild, so the bundle never ships stale binaries (cargo skips what's up to date).
echo "Building release binaries..."
(cd "$ROOT" && cargo build --release --workspace)

# Without Go, cargo can't build the Google Messages helper (shhh-gm), so take the one CI built
# for the latest GitHub release. Set SHHH_NO_FETCH=1 to skip that.
REPO="${SHHH_RELEASE_REPO:-nvsd/shhh}"
GM_FROM="cargo build"
fetch_gm() {
  [[ "$(uname -m)" == "arm64" ]] || { echo "Releases only carry an Apple silicon helper." >&2; return 1; }
  local base="https://github.com/$REPO/releases/latest/download"
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  local get=(curl -fSL --retry 3 --retry-all-errors --connect-timeout 15)
  echo "Go isn't installed, so fetching the Google Messages helper from the latest release..."
  echo "  trying $base/shhh-gm-macos-arm64"
  if "${get[@]}" -s "$base/shhh-gm-macos-arm64" -o "$tmp/shhh-gm" 2>/dev/null; then
    # Check it against the release's checksums when they list it.
    if "${get[@]}" -s "$base/SHA256SUMS.txt" -o "$tmp/sums" 2>/dev/null && grep -q " shhh-gm-macos-arm64\$" "$tmp/sums"; then
      local want got
      want="$(awk '$2 == "shhh-gm-macos-arm64" { print $1 }' "$tmp/sums")"
      got="$(shasum -a 256 "$tmp/shhh-gm" | awk '{ print $1 }')"
      [[ "$want" == "$got" ]] || { echo "  the downloaded helper doesn't match the release checksum" >&2; return 1; }
    fi
    GM_FROM="release asset shhh-gm-macos-arm64"
  else
    # This release has no separate helper: take it out of the app download.
    echo "  not there; taking it out of $base/Shhh-macos-arm64.tar.gz"
    rm -f "$tmp/shhh-gm"
    "${get[@]}" -# "$base/Shhh-macos-arm64.tar.gz" -o "$tmp/app.tar.gz" || { echo "  couldn't download the app" >&2; return 1; }
    tar -xzf "$tmp/app.tar.gz" -C "$tmp" Shhh.app/Contents/MacOS/shhh-gm || { echo "  the app download has no shhh-gm" >&2; return 1; }
    mv "$tmp/Shhh.app/Contents/MacOS/shhh-gm" "$tmp/shhh-gm"
    GM_FROM="Shhh-macos-arm64.tar.gz from the latest release"
  fi
  chmod +x "$tmp/shhh-gm"
  mv -f "$tmp/shhh-gm" "$GM"
}

if ! command -v go >/dev/null 2>&1 && [[ "${SHHH_NO_FETCH:-0}" == "0" ]]; then
  if ! fetch_gm; then
    GM_FROM="an older build left in target/release (the download failed)"
    echo "warning: couldn't fetch the Google Messages helper." >&2
  fi
fi

if [[ -x "$GM" ]]; then
  echo "Google Messages helper: $GM_FROM ($(stat -f '%Sm' "$GM" 2>/dev/null || date -r "$GM"), sha256 $(shasum -a 256 "$GM" | cut -c1-12))"
fi

# The browser that drops from the notch (apps/browser-engine). It needs CMake and Ninja the
# first time; without them Shhh still builds, and /browse says how to get it.
BROWSER="$ROOT/target/browser/shhh-browser.app"
if [[ "${SHHH_NO_BROWSER:-0}" == "0" ]]; then
  "$ROOT/scripts/build-browser.sh" || echo "warning: Shhh Browser didn't build, so /browse won't work in this bundle." >&2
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
if [[ -d "$BROWSER" ]]; then
  mkdir -p "$APP/Contents/Helpers"
  ditto "$BROWSER" "$APP/Contents/Helpers/shhh-browser.app"
fi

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
  <key>NSMicrophoneUsageDescription</key>
  <string>Shhh listens when you talk to it or dictate.</string>
</dict>
</plist>
PLIST

# Ad-hoc by default. macOS ties permissions such as the microphone to an ad-hoc build's exact
# signature, so it asks again after every rebuild; name a signing identity from your keychain
# in SHHH_SIGN_IDENTITY (even a self-signed one) to keep them.
codesign --force --deep --sign "${SHHH_SIGN_IDENTITY:--}" "$APP"
echo "Bundled: $APP"
