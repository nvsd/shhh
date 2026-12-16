# Shhh

One app for every way you communicate: Google Messages, Google Fi, Discord, email, AI
assistants, and whatever comes next, in a single inbox. Built with
[Rune](https://github.com/anomalyco/rune), the GPU-rendered Rust UI framework behind OpenCode's
desktop client.

![Inbox, dark](docs/screenshots/inbox-dark.png)

## What's here

- **Sidebar** with every thread from every channel, sorted by recent activity (pinned first), each
  with an avatar, a channel badge, preview, age and unread count. Search across people, subjects
  and message text, and filter by All, Unread, or a single channel.
- **Conversation panel** with a header that says which channel and handle you're talking on,
  chat bubbles (sender names in group threads), and a composer that replies through the thread's
  own channel.
- **Mini mode** (`--mini`): a composer that floats above your other windows. A drawer grows up
  from behind it when something arrives (a message, an AI result, an alert) so you can reply in
  place, and one grows down under it for `/` commands, the `@` picker and status. It runs on sample
  data for now.
- Light and dark themes follow the system.

The window still shows sample data. The backend that connects real accounts (Gmail, Discord,
Google Messages and Fi, Claude, ChatGPT, Gemini) is in place and usable from `shhh-cli`; see
[docs/backend.md](docs/backend.md).

![Mini mode, light](docs/screenshots/mini-light.png)

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/shhh-core` | Model, the `Connector` and `Login` traits, events. `mock` has the sample data the window shows. |
| `crates/shhh-store` | Encrypted SQLite (SQLCipher) with full-text search and the outbox. |
| `crates/shhh-sync` | The engine: single writer, per-account supervisor, outbox, sign-in, OAuth. |
| `crates/shhh-gmail`, `shhh-discord`, `shhh-gm`, `shhh-ai` | One connector per network. |
| `bridge/gm` | Go helper embedding libgm for Google Messages and Fi (AGPL-3.0). |
| `crates/shhh-app` | The Rune window, the `shhh` and `shhh-cli` binaries. |

### Adding a channel

1. Add a variant to `Channel` (name, glyph, colour, reply hint).
2. Write a crate with a `Connector` (streams events, sends) and a `Login` (the sign-in steps).
3. Register its factory in `crates/shhh-app/src/backend.rs`.

## Run it

Needs Rust 1.99.1 (pinned in `rust-toolchain.toml`, rustup installs it).

```sh
cargo run -p shhh-app                      # open the window
cargo run -p shhh-app -- --mini            # mini mode, floating over your desktop
cargo test --workspace                     # backend + headless UI tests
cargo run -p shhh-app --bin shhh-cli -- accounts   # the backend from a terminal
# render headless, no display needed:
cargo run -p shhh-app -- --snap target/shhh.png --theme dark
cargo run -p shhh-app -- --snap target/shhh.png --scene discord   # also: email, ai, unread, search, draft
cargo run -p shhh-app -- --mini --snap target/mini.png --scene both   # --list-scenes names the rest
```

On Linux, opening a window needs `libxkbcommon0` and `libwayland-client0` (see Rune's README).
