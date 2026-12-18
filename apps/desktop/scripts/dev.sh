#!/usr/bin/env bash
# One-command dev build and install of "Shhh Dev.app" into ~/Applications.
#   apps/desktop/scripts/dev.sh              build (dev-fast profile), install, relaunch with --live
#   apps/desktop/scripts/dev.sh --release    same with the release profile
# Skips the relaunch when the binary is unchanged.
set -uo pipefail
export PATH="$HOME/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
APP_NAME=${SHHH_APP_NAME:-Shhh Dev}
APP="$HOME/Applications/$APP_NAME.app"
INSTALLED="$APP/Contents/MacOS/shhh"
STAMP="$HOME/.cache/shhh-build-sha"
PROFILE=dev-fast; CARGO_FLAGS=(--profile dev-fast)
for a in "$@"; do
  case "$a" in
    --release) PROFILE=release; CARGO_FLAGS=(--release) ;;
    *) echo "unknown argument: $a" >&2; exit 2 ;;
  esac
done
if [ "$PROFILE" = dev-fast ] \
  && [ "${SHHH_PACKAGED:-}" != 1 ] \
  && [ "${SHHH_BUILD_CHANNEL:-local}" = local ]; then
  # Keep English embedded and load the other locales on demand via `SHHH_I18N_DEV_DIR`
  # (`OUT_DIR/i18n`, matching `scripts/dev-fast.sh`) without enabling `apps/desktop`'s macOS
  # font-bundle `cfg(bundle_assets)` (~8 MiB less `.rodata` per relink; set `=0` to embed all).
  if [ "${SHHH_BUNDLE_ASSETS:-}" != 1 ]; then
    export SHHH_BUNDLE_I18N="${SHHH_BUNDLE_I18N:-1}"
  fi
fi

say() { echo "$(date '+%F %T') $*"; }
pids() { local p; for p in $(pgrep -x shhh); do ps -o command= -p "$p" | grep -qF "$INSTALLED" && echo "$p"; done | sort | tr '\n' ' '; }
overlaps() { local p; for p in $1; do case " $2 " in *" $p "*) return 0;; esac; done; return 1; }

start=$SECONDS
bin="$ROOT/target/$PROFILE/shhh"
( cd "$ROOT" && cargo build -p shhh-app ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"} ) || { say "build failed"; exit 1; }
test -x "$bin" || { say "no binary at $bin after build"; exit 1; }
sha=$(shasum "$bin" | cut -d" " -f1)
if [ "$(cat "$STAMP" 2>/dev/null)" = "$sha" ] && [ -n "$(pids)" ]; then
  say "binary unchanged, not relaunching ($((SECONDS - start))s)"
  exit 0
fi
before="$(pids)"
"$ROOT/apps/desktop/scripts/bundle.sh" "$bin" --live >/dev/null || { say "bundle.sh failed"; exit 1; }
mkdir -p "$(dirname "$STAMP")"; echo "$sha" > "$STAMP"
after=""
for _ in $(seq 1 50); do
  after="$(pids)"
  if [ -n "$after" ] && ! overlaps "$before" "$after"; then
    say "relaunched: pid ${before:-none} -> $after ($((SECONDS - start))s)"
    echo "done in ${SECONDS}s"
    exit 0
  fi
  sleep 0.2
done
say "FAILED: running pid did not change after relaunch (before: ${before:-none}, now: ${after:-none})"
exit 1
