# Shhh

A voice-first personal assistant for your Mac. It runs on your laptop, can see everything on
it, and does things for you through plugins. You mostly talk to it; when you need a screen, the
whole interface is one feed in the notch, driven from the keyboard.

Built in Rust on [Rune](https://github.com/anomalyco/rune). macOS first.

See [docs/vision.md](docs/vision.md) for what we're building and the decisions so far.

## Shape

- **Nucleus:** the feed, transcription, conversational voice, and the harness
  that runs plugins.
- **Plugins:** everything else. Each has a category (Coding, Communications, Control,
  Productivity, Shopping) and runs built in, as a coding agent over the
  [Agent Client Protocol](https://agentclientprotocol.com), or as a tool server over
  [MCP](https://modelcontextprotocol.io). Official plugins ship with Shhh; anyone can publish
  their own.

First official plugins: Chrome, Computer, Discord, Google Messages (incl. Google Fi), Gmail, and
the coding agents Antigravity, Codex, Claude Code and OpenCode.

## Run from source

```sh
cargo run -p shhh-app --bin shhh
```

## Layout

| Path | What it holds |
| --- | --- |
| `apps/desktop` | The app (`shhh-app`): the feed in the notch, and `shhh-cli`. |
| `crates/shhh-plugin` | The plugin system: manifest, contract version, contributions, registry, official catalog, lifecycle. |
| `crates/shhh-voice`, `crates/hex-client` | Voice: dictation through Hex and conversation through Gemini Live, behind swappable engine traits. |
| `crates/shhh-plugin-script` | Runs `script` plugins (JavaScript in Rune's Psychoscript VM) and a sample plugin. |
| `crates/shhh-core` | The model and the `Connector` / `Login` traits built-in plugins implement. |
| `crates/shhh-store`, `shhh-sync`, `shhh-index`, `shhh-vault` | Local database, sync engine, search, encrypted backup. |
| `crates/shhh-discord`, `shhh-gm`, `shhh-gmail`, `shhh-ai` | Built-in connectors. |
| `crates/shhh-auth`, `shhh-web` | Sign-in keeper and sign-in window. |
| `bridge/gm` | The Go helper behind Google Messages. |

Backend details: [docs/backend.md](docs/backend.md).

## Writing a plugin

`scripts/new-plugin.sh <id>` scaffolds one: `plugin.json` written against the current plugin
contract, plus a working drawer, command, tool and voice phrase for script plugins. Pass
`--runtime acp` or `--runtime mcp` with `--command` and `--arg` to wrap an existing agent or tool
server, and `--help` for the rest.

## Checks

Before opening a pull request, run `scripts/guardrails.sh` and `scripts/clippy.sh`.
