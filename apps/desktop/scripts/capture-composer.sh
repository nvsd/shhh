#!/bin/sh
# Records Shhh's composer drawer on the `message` scene: dismisses the incoming message
# with Later (0.8 s) so the next queued mention arrives, then opens the @ people drawer (2.1 s).
# Writes a 60 fps MP4 and frame-by-frame JSONL motion trace (inspectable with motion-report).
set -eu
OUT=${1:-captures/composer}
mkdir -p "$OUT"
cargo build --profile dev-fast -p shhh-app --bin shhh
TARGET=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
"$TARGET/dev-fast/shhh" \
  --scene message --script apps/desktop/scripts/composer.json --pointer \
  --scale 2 --theme dark --frames 180 --fps 60 \
  --video "$OUT/composer.mp4" --trace "$OUT/composer.jsonl" --trace-all
