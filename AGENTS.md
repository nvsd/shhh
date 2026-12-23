# Shhh

Shhh is a voice-first personal assistant for the Mac, built in Rust on
[Rune](https://github.com/anomalyco/rune). A small nucleus (one keyboard-first feed in the notch,
transcription, conversational voice, and the harness that runs plugins) plus plugins that do the
work. Read [`docs/vision.md`](docs/vision.md) for the product and [`ARCHITECTURE.md`](ARCHITECTURE.md)
for the crates. All commands run from the repository root.

## Layout

- **`apps/desktop`** (`shhh-app`): the app. Binary `shhh` (the window) and `shhh-cli` (the
  backend from a terminal).
  - `src/notch`: the island UI: everything that came in on the left (`list.rs`), the selected item on
    the right (`pane.rs`), and one bar (`bar.rs`) whose button says what Return does (`enter.rs`,
    which also has the keys: j k l h, Ctrl+N and Ctrl+P, Return, i, /, s, d, u, v, q, Esc, 1 to 9, ?). `mode.rs` is
    whether keys move or type; `nav.rs` moves the selection; `window.rs` is the overlay, the
    shortcut that opens it from any app (⌥Space; `shortcut` in `choices.json`) and handing the
    keyboard back. Check changes headless: `shhh --demo --list-scenes`, then `--scene NAME --snap
    out.png`, with `--script` for keys. `notch/voice.rs` wires dictation (Hex) and `/talk` (Gemini
    Live Duplex 1 by default, Gemini 4 Live with `SHHH_GEMINI_LIVE_MODEL=gemini-4-live`) into
    it. `v` starts and ends a conversation.
  - `notch/control.rs`: the live model's quick tools on the app itself (look, show, hide,
    open_item, answer_item, set_voice_model, set_answerer, set_folder, hold, write, stop_work, hang_up), run on
    the island and answered at once. `notch/island.rs` is the island's state machine.
  - `notch/item.rs`: what the feed holds, named by `ItemId`; `notch/gather.rs` makes items from the
    store and decides which need the person. `notch/act.rs`: sending, Archive and Later on an item,
    with undo (a sent reply waits five seconds in the outbox: `shhh_store`'s `held.rs`).
    `notch/page.rs`: what the right side shows for each kind of item.
    `notch/project.rs`: a Claude Project and its threads (chat, checklist, pull requests and
    artifacts); `shhh_ai::project_thread` reads those from a thread's transcript and the project's
    chat. `notch/prose.rs`: an agent's markdown.
  - `src/prepare.rs`: gets each new message that isn't private ready with the person's AI account:
    what it asks, a reply to send with Return, options to pick (`shhh_core::Prepared`).
    `src/privacy.rs` keeps private conversations out of every AI, tool and agent; `/` has the
    command that marks one. `src/related.rs`: items about the same thing, by local search.
    Later is `shhh_store::Triage::Later`; `src/later.rs` brings items back when they're due.
  - `src/harness`: the harness behind voice. The live model does quick work (messages,
    Google Home, plugins) itself: a few core tools are declared, and every other Shhh tool
    is reached by category through `find_tools` / `use_tool` (`harness/toolbox.rs`); sends
    wait for `confirmed` (`talk.rs`). Coding and long jobs go through its `delegate` tool, which hands them to a
    worker it may name: a coding agent over ACP (`harness/acp.rs`: agy, Claude Code, Codex, OpenCode, on the user's own subscriptions,
    given the app's tools through `shhh-cli mcp`) or a model through
    [rig](https://docs.rs/rig-core) (`harness/models.rs`: Claude, Gemini, OpenAI keys from the
    keychain). Default: agy when installed, else Claude; `SHHH_VOICE_WORKER` overrides it.
    Coding agents work in the folder picked with `/folder <path>` (or `set_folder`, or
    delegate's `folder`), kept in `choices.json`; home until one is picked.
    Workers get every tool, no turn or time limit, and keep running after a hang-up
    (`stop_work` stops them). A run's sends are held until the user confirms, for that run
    alone (`harness::held`, the run named to `shhh-cli mcp` through `SHHH_RUN`).
    A worker that needs the person asks with `ask_user` (`harness/asks.rs`): the question is an
    item in the feed, and the worker waits for the answer. One that spends money takes ⌘Return
    and can't be answered by voice.
  - `src/plugins`: the plugin host. Every `mcp` and `script` plugin that is on (official ones
    not planned, plus `<data folder>/plugins/<id>` and `$SHHH_PLUGINS_DIR`) registers its
    tools as `<plugin>__<tool>`: declared ones, and what an MCP server lists (kept in
    `plugin-tools.json`). The voice model, delegate workers and `shhh-cli mcp` all call them.
    MCP plugins start on first use and stop after 10 idle minutes. `shhh-cli plugins` lists them.
    The built-in messaging plugins (Discord, Google Messages, Gmail) are named the same way
    but run in `src/mcp.rs` on the app's engine; the conversation tools they share (read
    state, archive, mute, pin, drafts, attachments, react, edit, delete) live in
    `shhh_sync::thread_tools`, and network-side changes go through `Connector::act`. Sends,
    reactions, edits, deletes and unlocking are held until the user confirms.
- **`apps/browser-engine`** (`shhh-browser`): the browser that drops from the notch, CEF through
  [cef-rs](https://github.com/tauri-apps/cef-rs) in a frameless window at 50%, 80% or full screen.
  Its own workspace (CEF is a large download and a CMake build): `scripts/build-browser.sh`
  (needs `brew install cmake ninja`), and `scripts/bundle-mac.sh` puts it in `Shhh.app`. Shhh
  starts it on `/browse` and drives it over stdin (`apps/desktop/src/browser.rs`,
  `notch/web.rs`); put away for two minutes, it quits. Agents drive the page through CDP with
  the `browser_open` / `browser_cdp` / `browser_events` / `browser_close` MCP tools (`browser_agent.rs`: full input and scripts, screenshots as images), carried over that same stdin
  (CEF's `SendDevToolsMessage`): never open a remote-debugging port. Type-check it from anywhere with
  `cargo check --features check --target aarch64-apple-darwin` in its folder.
- **`crates/shhh-*`**: the nucleus and the built-in plugins.
  - `shhh-plugin`: the plugin system (manifest, contract version, contributions, registry,
    categories, official catalog, lifecycle). `shhh-plugin-script` runs `script` plugins.
  - `shhh-voice`: voice, which is core: its state machine, mic and speaker, and the swappable
    `Transcriber` (Hex, through `hex-client`) and `LiveEngine` (Gemini Live) engines.
  - `shhh-core`: the model and the `Connector` / `Login` traits that built-in plugins implement.
  - `shhh-store`, `shhh-sync`, `shhh-index`, `shhh-vault`: database, sync engine, search, backup.
  - `shhh-discord`, `shhh-gm`, `shhh-gmail`, `shhh-ai`: built-in connectors.
  - `shhh-auth`, `shhh-web`: the sign-in keeper and the sign-in window.
- **`crates/*` without the prefix**: shared infrastructure for release builds (Windows install,
  update deltas, Authenticode, network trust, browser policy). The app doesn't link them yet.
- **`bridge/gm`**: the Go helper behind Google Messages.

Rune comes from `anomalyco/rune` as a git dependency pinned in the root `Cargo.toml`. Keep every
`anomalyco/rune` dependency and patch on the same rev; pin only revs on Rune's `dev` branch and
land upstream fixes in `anomalyco/rune` first.

## Plugins

Every plugin, official or community, ships a `plugin.json` (`shhh_plugin::Manifest`) with a
`contract` version (minor versions only add), a category, what it `contributes` (drawers,
commands, tools, voice intents) and a runtime:

- `builtin`: a Rust connector in this workspace (official plugins only).
- `acp`: a coding agent over the [Agent Client Protocol](https://agentclientprotocol.com).
- `mcp`: a tool server over the [Model Context Protocol](https://modelcontextprotocol.io).
- `script`: JavaScript (or TypeScript/JSX) in Rune's Psychoscript VM (`crates/shhh-plugin-script`).

Start a new plugin with `scripts/new-plugin.sh <id>` (`--runtime script|acp|mcp`, `--category`,
`--help`; `pwsh scripts/new-plugin.ps1` on Windows). It writes `plugin.json` against the current
contract (`ContractVersion::CURRENT`) and, for script plugins, an entry module that implements
every drawer, command and tool it declares, into `./local-plugins/<id>` (git-ignored).

There is no plugin permission system. Voice engines are not plugins: add one as a
`Transcriber` or `LiveEngine` in `crates/shhh-voice`.

Add an official plugin to `crates/shhh-plugin/src/catalog.rs`. Prefer ACP or MCP over a new
built-in connector when a good agent or server already exists.

## No preemptive limits

Give the person and their agents the full capability first (see
[nerfing](https://zack.md/agents/nerfing.md)). Don't add a cap, timeout, turn limit, tool
allowlist, cooldown, size limit or approval step on your own, and don't write closed lists of
what the voice model or workers "can do" in prompts. If you see a risk, write it down for Zack
to decide; a limit goes in only when real use shows it's needed. Memory bounds (below) and the
confirm-before-send hold stay.

## No tests

Application code only: no new unit tests, `#[test]` code, `tests.rs` / `*_tests.rs` files, mocks,
golden or snapshot files. Verify a change by building and running the app. (Some crates still
carry older tests; don't add to them.)

## Working here

- **Before opening a PR:** run `scripts/guardrails.sh` (or `pwsh scripts/guardrails.ps1`). It
  needs Bun or Node.js 18+ and runs the checks in `scripts/guardrails/run.mjs`: the 800 / 1,500
  line file-size ratchet (`scripts/file-size-exceptions.txt`), folder shape, descender-clipping
  text layouts, private strings, and committed secrets (API keys, OAuth
  secrets, tokens, private keys).
- **Slow check:** `scripts/clippy.sh` (zero clippy diagnostics, `-D warnings`).
- **Build and run:** `cargo run -p shhh-app --bin shhh`. `scripts/bundle-mac.sh` builds
  `Shhh.app`. Releases: [`docs/releasing.md`](docs/releasing.md).
- Keep personal paths (`/Users/<real-name>`), tailnet hostnames (`*.ts.net`, except
  `*.example.ts.net`), real session IDs, and credentials out of code, scripts, and commits.
  Secrets go in the keychain through `shhh-auth`, never in the database, logs or config.

## Explicit state machines

No implicit state machines. Any behaviour with modes or phases is an explicit state machine:
plugin lifecycle, connection and reconnect, sign-in, voice capture and turn-taking, streaming,
send and queue, drawers, focus, update, animation, request and retry.

- **No encoded state:** don't encode state in combinations of `bool`s, `Option`s, timestamps,
  counters, `dismissed`/`pending`/`loading` flags or high-water marks.
- **Shape:**
  - One `enum State` whose variants carry only the data valid in that state, so illegal states
    can't be represented.
  - One transition function, `step(&mut State, Event) -> Effects`. Effects (I/O, timers,
    redraws, focus moves) are returned for the caller to run, not performed inside the
    transition. `shhh_plugin::lifecycle` is the model.
  - Timers and async completions arrive as events.
- **Touched code:** if you touch code that contains an implicit state machine, convert it in the
  same change.

## Memory and performance

Shhh runs all day in the background, so keep it light: real private memory (macOS
`phys_footprint`, Linux `RssAnon`) within about 200 MB active and 100 MB idle.

- Never add a persistent `.backdrop_blur()`: on macOS Metal it flips `CAMetalLayer` to
  `framebufferOnly = false` and pins large GPU blit buffers (transient overlays only).
- Bound every cache and growing collection (a byte or entry cap, with `shrink_to` when it
  drains), and remove empty map keys when draining.
- Never debounce or throttle what the person sees or does (typing, scrolling, switching
  drawers); coalesce only invisible background work, and cancel fetches the person has moved
  away from.
- Plugins that aren't in use stay asleep: no polling of idle plugins.

## Rust best practices

Write low-bloat, allocation-disciplined, strict-provenance Rust. See
[`docs/rust-best-practices.md`](docs/rust-best-practices.md) for the patterns:

- **Compile & codegen:** split large generic `impl Into/AsRef` entrypoints into thin `#[inline]`
  shells + non-generic inner functions, outline slow paths with `#[cold] #[inline(never)]`, and
  `Box::pin` large cold sub-futures.
- **Layout & allocations:** keep `Result<T, E> <= 16 B` and hot enums `<= 128 B` by boxing cold
  payloads, freeze immutable tails to `Box<str>` / `Box<[T]>` / `Arc<str>`, and reuse buffers.
- **Strings & Serde:** skip `format!` on lookup keys and hot builders, stream
  `serde_json::to_writer`, and borrow wire strings with `#[serde(borrow)]`.
- **Locks & I/O:** take locks in standalone `let` bindings, never in `if let` / `match` headers;
  drop heavy collections outside locks; check `flush()` results.
- **Unsafe & FFI:** `#![forbid(unsafe_code)]` in model and logic crates; in platform/FFI code use
  strict-provenance pointer APIs and wrap OS handles in RAII types right away.
