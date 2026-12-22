# Shhh: what we're building

Shhh is a personal assistant that lives on your laptop and can see everything on it. You mostly
talk to it. When you need a screen, the whole interface is **one feed in the notch**, driven from
the keyboard, and nothing else.

## Decisions

| Question | Decision |
| --- | --- |
| Platform | **macOS first.** Windows and Linux later. |
| Models | **Local or cloud**, per task. Voice and AI can run on-device or call a cloud model. |
| Stack | **Rust + [Rune](https://github.com/anomalyco/rune)** (AnomalyCo's GPU UI engine). Fixed. |
| Voice | **Core**, with swappable engines: [Hex](https://github.com/anomalyco/hex) for dictation, Gemini Live for conversation. |
| Coding agents | Over the **[Agent Client Protocol](https://agentclientprotocol.com) (ACP)**, the open standard editors use to drive coding agents. |
| Tool plugins | Over the **[Model Context Protocol](https://modelcontextprotocol.io) (MCP)** where a good server exists. |

## The nucleus

The nucleus is the part every install has. It holds:

- **The feed.** Everything that came in, from people, agents and Shhh's own jobs, in one list, with
  the selected item beside it and one bar under it. Shhh gets the answer ready, the bar's button
  says what Return does, and Return moves on to the next item that needs you. Money takes ⌘Return.
- **Transcription.** Push to talk or always listening, turned into text in the bar.
- **Conversational voice.** Two-way speech: you talk, it answers out loud, you interrupt.
- **The harness.** Finds plugins, starts and restarts them, adds what they contribute to
  the feed and `/`, and routes what you say to the right one.

## Plugins

Everything else is a plugin, and every plugin, official or community, ships the same
`plugin.json` manifest (`crates/shhh-plugin`):

- **Category:** Coding, Communications, Control, Home, Productivity, Shopping, or Other. Voice
  routing narrows by it first.
- **Publisher:** official or community.
- **Contract:** the plugin contract version it was written against (`"1.0"`). Minor versions
  only add, so a plugin for 1.0 runs on every 1.x Shhh, and fields Shhh doesn't know yet are
  ignored. Only a new major version may remove anything.
- **Runtime:** how the nucleus runs it.
  - `builtin`: a Rust connector compiled into Shhh (official only).
  - `acp`: a coding agent subprocess speaking ACP over stdin/stdout.
  - `mcp`: a tool server subprocess speaking MCP over stdin/stdout.

  - `script`: JavaScript in Rune's confined Psychoscript VM, the engine OpenCode Desktop runs
    its plugins on (`crates/shhh-plugin-script`). This is how a community plugin draws a
    drawer without shipping native code; `crates/shhh-plugin-script/sample/counter` is one.

  ACP and MCP plugins are plain subprocesses, so community plugins can be written in any
  language.
- **Contributes:** what it adds, declared the same way whatever the runtime: **drawers**,
  **commands** (palette, key binding, `/` word), **tools** the assistant can call, and
  **voice** intents (phrases that run a command, a tool, or hand the words to an agent). MCP
  plugins also add the tools their server lists, and ACP plugins add their agent.
  `shhh_plugin::Registry` holds what turned-on plugins add and withdraws it all when one stops.

There is no plugin permission system: a plugin the user turns on can do what its runtime can.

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

## Voice

Voice is core: it is part of the nucleus, not a plugin, and can't be turned off. The nucleus owns
the microphone, the speaker, turn-taking and interruptions, and hands what you say to plugins.
What listens and talks is an **engine** behind a trait (`crates/shhh-voice`), so a better one
replaces it with a setting:

| Kind | Trait | First engine |
| --- | --- | --- |
| Dictation: press, talk, words land in the bar | `Transcriber` | **Hex**, on-device, through its local API (`crates/hex-client`, from OpenCode Desktop) |
| Conversation: talk back and forth, interrupt, let it act | `LiveEngine` | **Gemini Live**, over its WebSocket API |

In a conversation, every tool, command and coding agent that turned-on plugins contribute is a
function the model can call, with the plugin's voice phrases in its description, so "text Sam I'm
running late" or "ask Codex to fix the build" works mid-sentence. OpenAI's Realtime API or a local
text-to-speech pipeline would be other `LiveEngine`s.

## Open questions

1. Where community plugins are listed and installed from (a registry, git URLs, or both).
