# AGENTS.md

Working rules for anyone (human or agent) building Shhh — a native Rust desktop unified messaging & AI app built on **Rune** (`anomalyco/rune`).

**Goal: maximum productivity and iteration speed. Get from request to the running app as fast as possible.**

## Product rules

- **Never describe Shhh as quiet or calm.** The name is ironic. Not in copy, docs or design.
- **Never use sparkle icons.** Show the real source logo (Claude, OpenAI, Gemini, Gmail, Discord, Messages) instead.
- **Follow the Seven Years design system** for everything: components, type, colour, spacing. Its tokens are converted to Rune in `crates/shhh-app/src/ui/theme.rs`.

## Workspace layout

- **`crates/shhh-core`**: domain model, traits, and mock data. Zero UI (`rune`) or connector dependencies.
- **`crates/shhh-store`**, **`crates/shhh-index`**, **`crates/shhh-vault`**, **`crates/shhh-sync`**: local SQLite store, full-text search index, encrypted credential vault, and sync/OAuth engine.
- **`crates/shhh-gmail`**, **`crates/shhh-discord`**, **`crates/shhh-gm`**, **`crates/shhh-ai`**: provider connectors and AI backends (Gemini web/API, Claude, ChatGPT, etc.). Keep connectors decoupled from `shhh-app` and `rune`.
- **`crates/shhh-web`**: standalone webview auth/session helper binary.
- **`crates/shhh-app`**: Rune desktop UI (`shhh`) and CLI/MCP server (`shhh-cli`).

Rune comes from `anomalyco/rune` as a git dependency pinned in the workspace root `Cargo.toml`. Keep every `anomalyco/rune` dependency and patch on the same `rev` (enforced by `scripts/arch-check.sh`); pin only revisions on Rune's `dev` branch.

## Working here

- **Before pushing (cheap guardrails):** run `scripts/guardrails.sh`. Requires Bun or Node.js 18+ (no Python), runs all checks in `scripts/guardrails/run.mjs`, and exits non-zero on any failure:
  - `scripts/arch-check.sh`: enforces workspace manifest completeness, zero crate dependency cycles (`cargo metadata`), core/connector isolation from `shhh-app`/`rune`, a single `anomalyco/rune` `rev` pin, zero `use crate::*;` wildcards in `crates/shhh-app/src/`, and no persistent `.backdrop_blur()`.
  - `scripts/file-size.sh`: repo-wide Rust line-count monitor and 1,500-line ratchet across tracked `.rs` files under `crates/`; warns `> 800`, errors `> 1500` unless ratcheted in `scripts/file-size-exceptions.txt` (ceilings only go down).
  - `scripts/folder-shape.sh`: enforces prefix-family subfolders and folder breadth (`> 40` warn, `> 60` error).
  - `scripts/guardrails/text-clip.mjs`: catches high-signal Rune descender-clipping patterns (tight monospace `TextStyle` under `.truncate_fade`/`.live_text`, `.single_line()` inputs with `.truncate_fade` missing `lh >= 20`, and 2D `.clip_fade_linear(l, 0.0, r, 0.0)` / tight `row().clip_soft(0.0)` hugging `text(...)`).
  - `scripts/guardrails/private-strings.mjs`: keeps private tailnet hostnames (`*.ts.net`, except `*.example.ts.net`), CGNAT/Tailscale `100.64.0.0/10` IPs, personal `/Users/<name>` or `C:\Users\<name>` paths, and machine hostname guards out of scripts and config files.
- **Compile, lint & verification:**
  - `scripts/clippy.sh`: zero clippy diagnostics (`-D warnings`) across the workspace (`scripts/clippy.sh -p shhh-app` for a single crate).
  - `cargo test --workspace` (or `cargo test -p shhh-app --lib` during focused iteration).
  - Visual verification via headless Rune snapshots: `cargo run -p shhh-app -- --snap <path.png> --scene <scene> --theme dark|light`.
- **Convention:** keep personal paths (`/Users/<real-name>`), tailnet hostnames (`*.ts.net`, except `*.example.ts.net`), real session IDs, tokens, and credentials out of code, scripts, and commits.

## Explicit state machines

No implicit state machines. Any behaviour with modes or phases is an explicit state machine (for example: lifecycle, connection and reconnect, streaming, send/queue, drag, popovers and menus, drawers, focus, dialogs, quit, update, animation, and request/retry).

- **No encoded state:** don't encode state in combinations of `bool`s, `Option`s, timestamps, counters, or `dismissed`/`pending`/`loading` flags.
- **Shape:**
  - One `enum State` whose variants carry only the data valid in that state, so illegal states can't be represented.
  - One transition function, `step(&mut State, Event) -> Effects`. Effects (I/O, timers, redraws, focus moves) are returned for the caller to run, not performed inside the transition.
  - Timers and async completions arrive as events.
- **Touched code:** if you touch code that contains an implicit state machine, convert it in the same change.

## Rune UI, motion & text-clip invariants

- **Always-visible composer & drawer tuck:** the composer stays visible across every mode and state; `⌘K` and contextual drawers slide up tucked behind the composer pill rather than spawning modal submenus or nested picker dialogs.
- **Main-axis collapse wrappers:** build `.h(0.0)` collapse wrappers with `col()`, never `el()` (which cross-stretches children on Frame 0), keep `.clip_soft(0.0)` on the enclosing growth row, and place standalone row `.pt(...)` outside the folding inner box.
- **Single-axis horizontal clipping:** prefer `.clip_x()`, `.clip_fade_x(...)`, `.clip_fade_x_edges(...)`, or `.clip_fade_x_linear(...)` over 2D `.clip_fade_linear(l, 0.0, r, 0.0)` or tight `row().clip_soft(0.0)` hugging `text(...)`, so descenders inherit vertical clip bounds from the enclosing ancestor.
- **Single-line inputs with fade:** give `.single_line()` text inputs using `.truncate_fade(...)` a line height `lh >= 20.0` (or explicit `.h(>= 20.0)`).
- **Opaque sticky headers & whole-point growth:** give `.sticky_top(...)` headers an opaque `.fill(...)`, and pair animated `.growth(...).virtual_rows(...)` stacks with `.whole_rows()`.

## Memory & performance guardrails

- **No persistent `.backdrop_blur()`:** on macOS Metal it flips `CAMetalLayer` to `framebufferOnly = false`, disables AFBC, and pins ~42–135 MiB AGX blit slabs. Restrict `.backdrop_blur()` to transient overlays only (annotate with `// backdrop-blur: transient` if ever needed).
- **Bounded caches & collections:** bound caches and monotonic collections with `shrink_to` hysteresis, remove empty map keys when draining, share HTTP clients behind `Arc` / `OnceLock`, and avoid per-frame allocations on idle frames.
- **Narrow invalidations & `RetainedRegion`:** avoid hashing or cloning whole thread/message collections on hot paths; cap decorative animations at `30 fps`; restrict `RetainedRegion` to isolated high-frequency leaf islands (never wrap scroll, sticky, or input containers).
- **Instant navigation:** never debounce visible thread/drawer switching — coalesce only background network/sync side effects and cancel abandoned foreground fetches.

## Rust best practices

Write low-bloat, allocation-disciplined, strict-provenance Rust:

- **Compile & codegen:** split `>= 15`-line generic `impl Into/AsRef` entrypoints into thin `#[inline]` shells + non-generic inner functions, outline cold error paths with `#[cold] #[inline(never)]`, `Box::pin` large cold sub-futures, and put `#[track_caller]` on indexing/invariant helpers.
- **Layout & allocations:** keep `Result<T, E>` small and hot enums `<= 128 B` by boxing cold payloads, freeze immutable strings/slices to `Box<str>` / `Box<[T]>` / `Arc<str>` / `Arc<[T]>`, reuse buffers via `clone_from` + `shrink_to`, pack optional indices as `Option<NonZeroU32>`, compact via `Vec::retain`, and use lazy `*_else` thunks.
- **Strings & Serde:** skip `format!` on lookup keys and hot builders (use tuples, `Display` adapters, and single-pass `Cow<'_, str>` scans), use ASCII `eq_ignore_ascii_case` fast paths while preserving Unicode parity, stream `serde_json::to_writer`, call `T::deserialize(&val)` without cloning `Value`, and mark borrowed wire `Cow<'de, str>` fields `#[serde(borrow)]`.
- **Loops, maps & math:** narrow slices once before loops (`chunks_exact`), drain `try_recv()` channels in bounded batches before mutating UI state, use `.entry()` to avoid double lookups, use `sort_unstable*` only with deterministic tie-breakers, prefer `x * x` over `powi(2)`/`powf(2.0)`, and cache launch `env::var_os` flags in `OnceLock`.
- **Locks & filesystem I/O:** lift `.lock()` / `.read()` / `.write()` into standalone `let` bindings outside `if let` / `while let` / `match` headers, swap and `drop` heavy collections outside locks, prefer OS `Mutex` + RAII guards over spinlocks, check `#[must_use]` `flush()` results, and use `DirEntry::file_type()`.
- **Unsafe & FFI:** avoid `unsafe` in core/connector/UI crates; where platform/FFI code requires it, use strict-provenance pointer APIs (`.addr()`, `.wrapping_byte_add()`, `ptr::from_ref`, `&raw const`/`&raw mut`) and wrap OS handles in RAII types immediately.
