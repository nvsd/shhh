#!/usr/bin/env bash
# Runs `cargo clippy --no-deps --all-targets -- -D warnings` across the workspace.
# Extra cargo arguments (such as -p, --locked, --features) pass through.
# Usage: scripts/clippy.sh [cargo args...] [-- rustc/clippy args...]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"

cargo_args=()
rustc_args=()
has_pkg=0
has_workspace=0
in_rustc=0

while [ "$#" -gt 0 ]; do
  if [ "$in_rustc" -eq 1 ]; then
    rustc_args+=("$1")
    shift
    continue
  fi
  case "$1" in
    -h|--help)
      sed -n '2,4s/^# \{0,1\}//p' "$ROOT/scripts/clippy.sh"
      exit 0
      ;;
    --)
      in_rustc=1
      shift
      ;;
    --workspace)
      has_workspace=1
      cargo_args+=("$1")
      shift
      ;;
    -p|--package)
      has_pkg=1
      cargo_args+=("$1" "$2")
      shift 2
      ;;
    -p*|--package=*)
      has_pkg=1
      cargo_args+=("$1")
      shift
      ;;
    *)
      cargo_args+=("$1")
      shift
      ;;
  esac
done

if [ "$has_pkg" -eq 0 ] && [ "$has_workspace" -eq 0 ]; then
  cargo_args=(--workspace "${cargo_args[@]}")
fi

echo "==> clippy: ${cargo_args[*]}"
exec cargo clippy --no-deps --all-targets "${cargo_args[@]}" -- -D warnings "${rustc_args[@]}"
