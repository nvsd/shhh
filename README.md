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
- Light and dark themes follow the system.

Data is sample data for now. Nothing is connected to a real account yet.

## Layout

| Crate | What it holds |
| --- | --- |
| `crates/shhh-core` | Rune-free model: `Channel`, `Thread`, `Message`, the `Source` trait every connector implements, and `Inbox`, which merges sources, filters, searches and routes replies. `mock` has sample data. |
| `crates/shhh-app` | The Rune window (`view`, `State`) and the `shhh` binary. |

### Adding a channel

1. Add a variant to `Channel` (name, glyph, colour, reply hint).
2. Implement `Source` for it (`threads()` and `send()`).
3. Pass it to `Inbox::new` alongside the others.

## Run it

Needs Rust 1.99.1 (pinned in `rust-toolchain.toml`, rustup installs it).

```sh
cargo run -p shhh-app                      # open the window
cargo test --workspace                     # model + headless UI tests
# render headless, no display needed:
cargo run -p shhh-app -- --snap target/shhh.png --theme dark
cargo run -p shhh-app -- --snap target/shhh.png --scene discord   # also: email, ai, unread, search, draft
```

On Linux, opening a window needs `libxkbcommon0` and `libwayland-client0` (see Rune's README).
