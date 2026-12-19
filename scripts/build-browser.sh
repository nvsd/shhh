#!/usr/bin/env bash
# Builds Shhh Browser (apps/browser-engine), the CEF browser that drops from the notch, into
# target/browser/shhh-browser.app. Shhh finds it there in a development build, and
# scripts/bundle-mac.sh puts it inside Shhh.app.
#
# The first build downloads CEF (a few hundred MB, kept in ~/Library/Caches/Shhh/cef, or
# $CEF_PATH) and builds its C++ wrapper, which needs CMake and Ninja: brew install cmake ninja.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/browser"
APP="$OUT/shhh-browser.app"

[[ "$(uname)" == "Darwin" ]] || { echo "Shhh Browser builds on macOS only, for now." >&2; exit 1; }
for tool in cmake ninja; do
  command -v "$tool" >/dev/null 2>&1 || { echo "Shhh Browser needs $tool to build CEF's wrapper: brew install cmake ninja" >&2; exit 1; }
done

export CARGO_TARGET_DIR="$OUT"
export CEF_PATH="${CEF_PATH:-$HOME/Library/Caches/Shhh/cef}"
echo "Building Shhh Browser..."
(cd "$ROOT/apps/browser-engine" && cargo build --release --bins)

BIN="$OUT/release/shhh-browser"
HELPER="$OUT/release/shhh-browser-helper"
FRAMEWORK="$APP/Contents/Frameworks/Chromium Embedded Framework.framework"
if [[ -d "$FRAMEWORK" ]]; then
  # Already bundled: CEF doesn't change between builds, so only the two binaries are copied.
  changed=0
  cmp -s "$BIN" "$APP/Contents/MacOS/shhh-browser" || { cp "$BIN" "$APP/Contents/MacOS/shhh-browser"; changed=1; }
  for kind in "" " (GPU)" " (Renderer)" " (Plugin)" " (Alerts)"; do
    name="shhh-browser Helper$kind"
    dst="$APP/Contents/Frameworks/$name.app/Contents/MacOS/$name"
    cmp -s "$HELPER" "$dst" || { cp "$HELPER" "$dst"; changed=1; }
  done
  [[ "$changed" == 1 ]] || { echo "Shhh Browser is up to date: $APP"; exit 0; }
else
  rm -rf "$APP"
  "$OUT/release/shhh-browser-bundle" "$OUT/release" "$OUT"
fi

# Ad-hoc, like Shhh.app (scripts/bundle-mac.sh), unless SHHH_SIGN_IDENTITY names one.
codesign --force --deep --sign "${SHHH_SIGN_IDENTITY:--}" "$APP"
echo "Built: $APP"
