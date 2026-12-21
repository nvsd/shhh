# Architecture

Shhh is a nucleus plus plugins ([`docs/vision.md`](docs/vision.md)). This page maps that onto the
workspace. The backend's crates, sign-in flows and data folder are in
[`docs/backend.md`](docs/backend.md).

## Crates

```text
apps/desktop (shhh-app: bin shhh, bin shhh-cli)
 ├─ shhh-ai ─────────┐
 ├─ shhh-discord ────┤
 ├─ shhh-gm ─────────┼─ shhh-sync ─┬─ shhh-store ─ shhh-core
 ├─ shhh-gmail ──────┘             └─ shhh-auth
 ├─ shhh-index ─ shhh-core
 └─ shhh-core

shhh-voice ─┬─ shhh-plugin
            ├─ hex-client ─ net-trust, harness-log
            └─ net-trust
shhh-plugin-script ─ shhh-plugin
shhh-plugin, shhh-voice, shhh-plugin-script   (not linked by the app yet)
shhh-vault, shhh-web   (standalone)
```

| Crate | Part of | What it holds |
| --- | --- | --- |
| `apps/desktop` (`shhh-app`) | Nucleus | The window (composer and drawers), `backend.rs` (keychain, data folder, connector registry), `shhh-cli`. |
| `shhh-plugin` | Nucleus | `plugin.json` manifest, contract version, contributions and their registry, categories, the official catalog, the plugin lifecycle state machine. |
| `shhh-plugin-script` | Nucleus | Runs `script` plugins: JavaScript in Rune's Psychoscript VM. |
| `shhh-voice` | Nucleus | Voice: its state machine, microphone and speaker, the `Transcriber` and `LiveEngine` traits, Hex and Gemini Live. |
| `hex-client` | Nucleus | Hex's local API, taken from OpenCode Desktop. |
| `shhh-core` | Nucleus | The model (accounts, threads, messages), the `Connector` and `Login` traits, events. |
| `shhh-store` | Nucleus | SQLite (SQLCipher) with FTS5, migrations, outbox. |
| `shhh-sync` | Nucleus | The single writer, connector supervisor, sign-in flows, OAuth. |
| `shhh-index` | Nucleus | Hybrid search (vectors, filters, fuzzy match). |
| `shhh-vault` | Nucleus | End-to-end encrypted backup. |
| `shhh-auth`, `shhh-web` | Nucleus | The sign-in keeper (keychain, browser sessions) and the sign-in window. |
| `shhh-discord` | Plugin: Discord | DMs and group DMs. |
| `shhh-gm` (+ `bridge/gm`) | Plugin: Google Messages | Texts, including Google Fi, through a Go helper; its `plugin.json` and tools (`shhh_gm::plugin`). |
| `shhh-gmail` | Plugin: Gmail | Mail, any number of accounts. |
| `shhh-ai` | Plugins: AI | Claude, ChatGPT, Gemini, Antigravity, and Claude Code / Codex sessions as threads. |

Release infrastructure, not linked by the app yet ([`docs/releasing.md`](docs/releasing.md)):

| Crate | What it holds |
| --- | --- |
| `win-install` | Per-user Windows install, uninstall, and `shhh://` registration. |
| `update-delta`, `tar-zst` | Binary delta updates and safe `.tar.zst` unpacking. |
| `authenticode` | Windows signature checks and Shhh's publisher allowlist. |
| `net-trust`, `ureq-web` | Certificate trust for every HTTPS request; `ureq`'s API in a browser. |
| `browser-policy`, `harness-log` | URL, file and DevTools policy for an embedded browser; a record of external opens. |
| `otlp-lite` | A small OTLP trace and log exporter. |
| `rune-drive` | The simulation endpoint for OpenCode Drive, anomalyco's tool for driving a Rune app headless (it keeps that tool's names, such as `OPENCODE_DRIVE`). |

## Where new code goes

| You're adding | Put it in |
| --- | --- |
| A coding agent | A catalog entry with an `acp` runtime in `crates/shhh-plugin/src/catalog.rs`. |
| A tool the assistant can use (browser, files, an app) | A catalog entry with an `mcp` runtime, when a good MCP server exists. |
| A new network or service that needs Rust | A `crates/shhh-<name>` crate implementing `shhh_core::Connector` and `Login`, registered in `apps/desktop/src/backend.rs`, with its `plugin.json` (`builtin` runtime) beside it and a `plugin` module for its tools, added to the catalog with `bundled(include_str!(...))`. |
| A dictation or conversation engine | A `Transcriber` or `LiveEngine` in `crates/shhh-voice`. |
| A plugin with its own drawer, without native code | A `script` plugin (`crates/shhh-plugin-script/sample/counter`). |
| Something with modes or phases | An explicit state machine (`enum State` + `step`), like `shhh_plugin::lifecycle` ([`AGENTS.md`](AGENTS.md)). |
| UI | `apps/desktop/src/ui/` and the composer, which grows out of the notch (`apps/desktop/src/notch/`). |

## Guardrails

`scripts/guardrails.sh` runs the cheap checks in `scripts/guardrails/run.mjs` (file size, folder
shape, text clipping, private strings, committed secrets); `scripts/clippy.sh` runs clippy with
`-D warnings`. CI runs the guardrails and `cargo check --workspace` on every pull request.
