# Shhh

One app for every way you communicate: Google Messages, Google Fi, Discord, email, AI
assistants, and whatever comes next, in a single inbox. Built with
[Rune](https://github.com/anomalyco/rune), the GPU-rendered Rust UI framework behind OpenCode's
desktop client.

![Inbox, dark](docs/screenshots/inbox-dark.png)

## What's here

- **One list** of every conversation from every channel, pinned first, then newest. Each row has
  the channel's mark, the name, the age, a one-line preview and the unread count. The title is a
  scope control (Inbox, Unread, one channel, one account, Archived; ⌘1 to ⌘8), and search covers
  every channel, archived included.
- **The conversation**: your messages sit right in a soft bubble, theirs are plain text, AI text
  is amber. Day dividers, a New marker, delivery state, Retry or Delete on a failed send, and a
  composer that says where the message goes. Email replies unfold From, To, Cc and Subject.
- **Palette** (⌘K, ⌘N for a new message), **settings** (⌘,), connecting accounts, first run, Ask
  AI (a summary, after a one-time consent), ⌘J for an AI draft, and Hold (⌘⇧H).
- Keyboard first: J and K (or arrows) move, R replies, E archives, U marks unread, P pins, M mutes,
  ⌘Z undoes, Escape steps back. Below 900 points wide it shows one region at a time.
- **Mini mode** (`--mini`): a composer that floats above your other windows. A drawer grows up
  from behind it when something arrives (a message, an AI result, an alert) so you can reply in
  place, and one grows down under it for `/` commands, the `@` picker and status. It runs on sample
  data for now.
- Light and dark themes follow the system, or pick one in settings.

The window runs on the backend that connects real accounts (Gmail, Discord, Google Messages and
Fi, Claude, ChatGPT, Gemini); see [docs/backend.md](docs/backend.md). `--demo` opens it on the
design's sample inbox instead, and headless renders always use the sample.

The look is Seven Years, Zack's design system: its tokens converted to Rune in `ui/theme.rs`
(surfaces, inks, hairlines, the purple accent, type scale, shadows; Inter and JetBrains Mono), and
its components rebuilt in `crates/shhh-app/src/ui/comp.rs` (composer, two-line row, message, panel
header, buttons, banner, menu, dialog, switch, shortcut, count, tag). Change one and every screen
follows. Rows carry each source's logo; Shhh never uses sparkles.

![The window, dark](docs/screenshots/window-dark.png)

![Mini mode, light](docs/screenshots/mini-light.png)

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/shhh-core` | Model, the `Connector` and `Login` traits, events. `mock` is the sample network `shhh-cli add sandbox` uses. |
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
cargo run -p shhh-app                      # open the window on your accounts
cargo run -p shhh-app -- --demo            # open it on the sample inbox
cargo run -p shhh-app -- --mini            # mini mode, floating over your desktop
cargo test --workspace                     # backend + headless UI tests
cargo run -p shhh-app --bin shhh-cli -- accounts   # the backend from a terminal
# render headless, no display needed:
cargo run -p shhh-app -- --snap target/shhh.png --theme dark
cargo run -p shhh-app -- --snap target/shhh.png --scene email   # also: group, ai, palette, settings, connect, first…
cargo run -p shhh-app -- --mini --snap target/mini.png --scene both   # --list-scenes names the rest
```

On Linux, opening a window needs `libxkbcommon0` and `libwayland-client0` (see Rune's README).
