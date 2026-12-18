#!/usr/bin/env bash
# Installs a build as "Shhh Dev.app" in ~/Applications and relaunches it without the window
# blinking (the repo's scripts/mac-app). Pass app arguments after the binary path:
#   apps/desktop/scripts/bundle.sh target/release/shhh --live
#   MAC_APP_FLAGS="--wait-idle 20" apps/desktop/scripts/bundle.sh ...   (unattended rebuilds)
set -euo pipefail
cd "$(dirname "$0")/.."
BIN=${1:-../../target/release/shhh}
shift || true
test -x "$BIN" || { echo "no binary at $BIN (build with: cargo build --release -p shhh-app)" >&2; exit 1; }
APP_NAME=${SHHH_APP_NAME:-Shhh Dev}
BUNDLE_ID=${SHHH_BUNDLE_ID:-app.shhh.desktop.local}
# shellcheck disable=SC2086
exec ../../scripts/mac-app --name "$APP_NAME" --id "$BUNDLE_ID" --exe shhh \
  --bin "$BIN" --icon assets/icon-dev/icon.icns ${MAC_APP_FLAGS:-} -- "$@"
