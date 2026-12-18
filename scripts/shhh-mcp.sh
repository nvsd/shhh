#!/usr/bin/env bash
# Starts Shhh's MCP server for Claude Code (see .mcp.json) without compiling first, so the
# connection doesn't time out. If the Shhh app is open, the server drives the app itself.
#
#   scripts/shhh-mcp.sh            real data folder (drives the open app, or its own engine)
#   scripts/shhh-mcp.sh --sandbox  ./.shhh-dev, safe for testing
#
# Picks the first shhh-cli it finds: $SHHH_CLI, target/release, target/release/Shhh.app,
# /Applications/Shhh.app, target/debug. With none built it falls back to `cargo run --release`,
# which will likely outlast Claude Code's 30 s connect timeout the first time: run
# `cargo build --release -p shhh-app --bin shhh-cli` once, then /mcp to reconnect.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

for bin in \
  "${SHHH_CLI:-}" \
  "$ROOT/target/release/shhh-cli" \
  "$ROOT/target/release/Shhh.app/Contents/MacOS/shhh-cli" \
  "/Applications/Shhh.app/Contents/MacOS/shhh-cli" \
  "$ROOT/target/debug/shhh-cli"; do
  if [[ -n "$bin" && -x "$bin" ]]; then
    exec "$bin" mcp "$@"
  fi
done

echo "shhh-mcp: no shhh-cli built yet; compiling (cargo build --release -p shhh-app --bin shhh-cli)" >&2
exec cargo run -q --release -p shhh-app --bin shhh-cli -- mcp "$@"
