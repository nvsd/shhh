# Shhh: what we're building

Shhh is a personal assistant that lives on your laptop and can see everything on it. You mostly
talk to it. When you need a screen, the whole interface is one **composer with drawers**, and
nothing else.

## Decisions

| Question | Decision |
| --- | --- |
| Platform | **macOS first.** Windows and Linux later. |
| Models | **Local or cloud**, per task. Voice and AI can run on-device or call a cloud model. |
| Stack | **Rust + [Rune](https://github.com/anomalyco/rune)** (AnomalyCo's GPU UI engine). Fixed. |
| Voice | Start from **[Hex](https://github.com/anomalyco/hex)** (AnomalyCo, MIT) for transcription. |
| Coding agents | Over the **[Agent Client Protocol](https://agentclientprotocol.com) (ACP)**, the open standard editors use to drive coding agents. |
| Tool plugins | Over the **[Model Context Protocol](https://modelcontextprotocol.io) (MCP)** where a good server exists. |

## The nucleus

The nucleus is the part every install has. It holds:

- **The composer with drawers.** One input. Drawers slide out from it for whatever a plugin
  needs to show: a thread, a diff, a page, a list.
- **Transcription.** Push to talk or always listening, turned into text in the composer.
- **Conversational voice.** Two-way speech: you talk, it answers out loud, you interrupt.
- **The harness.** Finds plugins, asks for macOS permissions when a plugin first needs them,
  starts and restarts plugins, and routes what you say to the right one.

## Plugins

Everything else is a plugin, and every plugin, official or community, ships the same
`plugin.json` manifest (`crates/shhh-plugin`):

- **Category:** Coding, Communications, Control, Productivity, Shopping, or Other. The composer
  groups drawers by category and voice routing narrows by it first.
- **Publisher:** official or community.
- **Runtime:** how the nucleus talks to it.
  - `builtin`: a Rust connector compiled into Shhh (official only).
  - `acp`: a coding agent subprocess speaking ACP over stdin/stdout.
  - `mcp`: a tool server subprocess speaking MCP over stdin/stdout.

  ACP and MCP plugins are plain subprocesses, so community plugins can be written in any
  language.
- **Permissions:** files, network, screen, accessibility, browser, messages, microphone. Most
  map onto a macOS privacy prompt.

Each turned-on plugin runs through one explicit state machine (`shhh_plugin::lifecycle`): off,
starting, running, backing off, stopping, failed.

## First official plugins

| Plugin | Category | Runtime | Status |
| --- | --- | --- | --- |
| Chrome | Control | MCP (`chrome-devtools-mcp`) | Preview |
| Computer | Control | Built in | Planned |
| Discord | Communications | Built in (`shhh-discord`) | Preview |
| Google Messages (incl. Google Fi) | Communications | Built in (`shhh-gm`) | Preview |
| Gmail | Communications | Built in (`shhh-gmail`) | Preview |
| Antigravity | Coding | ACP (`agy acp`) | Preview |
| Codex | Coding | ACP (`@agentclientprotocol/codex-acp`) | Preview |
| Claude Code | Coding | ACP (`@agentclientprotocol/claude-agent-acp`) | Preview |
| OpenCode | Coding | ACP (`opencode acp`) | Preview |

## Voice notes

Hex already does local, on-device speech-to-text on macOS (Parakeet, Whisper, Qwen3-ASR and
others), and it exposes a local API, a CLI (`hex transcribe`, `hex dictation`) and a TypeScript
SDK. Shhh can either talk to a running Hex or embed the same models. Hex does not do
text-to-speech or two-way conversation, so **conversational voice is still open**: a local TTS
plus turn-taking, or a cloud realtime voice model.

## Open questions

1. Conversational voice: local TTS or a cloud realtime model first?
2. Talk to a running Hex app, or embed its speech models in Shhh?
3. Where community plugins are listed and installed from (a registry, git URLs, or both).
