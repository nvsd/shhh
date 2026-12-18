#!/usr/bin/env bash
# Scaffolds a Shhh plugin (plugin.json plus, for script plugins, its entry module).
# Thin wrapper around scripts/new-plugin.mjs using Bun (preferred) or Node.js >= 18.
# Usage: scripts/new-plugin.sh <id> [--runtime script|acp|mcp] [--category <name>] [--help]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec bash "$ROOT/scripts/guardrails/run-js.sh" "$ROOT/scripts/new-plugin.mjs" "$@"
