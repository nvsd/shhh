#!/usr/bin/env bash
# Single entry point for all cheap guardrails to run before pushing (scripts/guardrails/run.mjs):
#   - file-size        (repo-wide 800-warn / 1500-error Rust file-size ratchet)
#   - folder-shape     (prefix families and folder breadth)
#   - text-clip        (no descender-clipping text layouts)
#   - private-strings  (no private tailnet hosts, CGNAT IPs, personal home paths, or machine hostname guards)
#   - secrets          (no API keys, tokens or private keys in the repository)
#
# The slow compile/lint check stays separate: scripts/clippy.sh
#
# Usage: scripts/guardrails.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
exec bash "$ROOT/scripts/guardrails/run-js.sh" "$ROOT/scripts/guardrails/run.mjs" "$@"
