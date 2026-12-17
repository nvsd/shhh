#!/usr/bin/env bash
# Runs all cheap repository guardrails for shhh.
#   - scripts/guardrails/arch-check.mjs      (workspace crates, rune pin, isolation, no persistent backdrop_blur)
#   - scripts/guardrails/file-size.mjs       (Rust file-size monitor + 1,500-line exception ratchet)
#   - scripts/guardrails/folder-shape.mjs    (prefix-family subfolders & folder breadth)
#   - scripts/guardrails/text-clip.mjs       (Rune descender-clipping text layout guardrails)
#   - scripts/guardrails/private-strings.mjs (no private tailnet hosts, CGNAT IPs, personal paths, or hostname guards)
#
# Slow compile/lint checks remain separate:
#   - scripts/clippy.sh
#   - cargo test --workspace
#
# Usage: scripts/guardrails.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
exec bash "$ROOT/scripts/guardrails/run-js.sh" "$ROOT/scripts/guardrails/run.mjs" "$@"
