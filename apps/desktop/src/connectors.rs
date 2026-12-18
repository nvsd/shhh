//! Single registry of every connector Shhh supports.
//!
//! Adding a connector means adding one [`ConnectorSpec`] entry to [`ALL`]: the flat command
//! prompt (`⌘K` and `/`), CLI & MCP `add` / `sign_in_start`, "Waiting for …" copy, brand mark,
//! and account re-sign-in routing all read from this table.

use shhh_core::{AccountId, Channel};

use crate::ui::icons::Brand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Messaging or email channel (Gmail, Google Messages, Discord).
    Channel,
    /// Consumer web-session AI connector (Claude Projects, Gemini Ultra, ChatGPT).
    AiWeb,
    /// Local coding agent on this Mac (Claude Code, Codex, Antigravity).
    LocalAgent,
    /// API-key AI provider (Claude, OpenAI, Gemini).
    AiApi,
    /// Offline test network.
    Sandbox,
}

#[derive(Clone, Copy, Debug)]
pub struct ConnectorSpec {
    /// Canonical id used in commands (`connect:<id>`) and CLI/MCP (`add <id>`).
    pub id: &'static str,
    /// Extra CLI/MCP aliases that resolve to this connector.
    pub aliases: &'static [&'static str],
    /// Display name ("Gmail", "Google Messages", "Gemini Ultra", "Antigravity").
    pub name: &'static str,
    /// Short description shown in the command prompt and Add Account list.
    pub summary: &'static str,
    /// Label shown on the "Waiting for …" card while signing in.
    pub waiting_who: &'static str,
    /// Underlying engine channel.
    pub channel: Channel,
    /// Optional variant passed to `EngineHandle::login` / `State::begin_login`.
    pub variant: Option<&'static str>,
    /// Official source logo.
    pub brand: Brand,
    /// How this connector is grouped in UI flows.
    pub kind: Kind,
    /// Whether `Connect <name>` appears in the flat command prompt (`⌘K` / `/`).
    pub in_prompt: bool,
}

/// Every connector Shhh knows about, in display order.
pub const ALL: &[ConnectorSpec] = &[
    ConnectorSpec {
        id: "gmail",
        aliases: &["email"],
        name: "Gmail",
        summary: "Add a Gmail account",
        waiting_who: "Gmail",
        channel: Channel::Email,
        variant: None,
        brand: Brand::Gmail,
        kind: Kind::Channel,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "messages",
        aliases: &["gm", "fi", "sms", "google-messages"],
        name: "Google Messages",
        summary: "Pair your phone for texts and Fi",
        waiting_who: "Google Messages",
        channel: Channel::GoogleMessages,
        variant: None,
        brand: Brand::Messages,
        kind: Kind::Channel,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "discord",
        aliases: &[],
        name: "Discord",
        summary: "Add your Discord account",
        waiting_who: "Discord",
        channel: Channel::Discord,
        variant: None,
        brand: Brand::Discord,
        kind: Kind::Channel,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "claude-projects",
        aliases: &["claude_projects", "projects"],
        name: "Claude Projects",
        summary: "Bring in your claude.ai chats",
        waiting_who: "Claude Projects",
        channel: Channel::Ai,
        variant: Some("claude-projects"),
        brand: Brand::Claude,
        kind: Kind::AiWeb,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "gemini-ultra",
        aliases: &["gemini_ultra", "gemini-web", "ultra"],
        name: "Gemini Ultra",
        summary: "Bring in your gemini.google.com chats",
        waiting_who: "Gemini",
        channel: Channel::Ai,
        variant: Some("gemini-ultra"),
        brand: Brand::Gemini,
        kind: Kind::AiWeb,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "chatgpt-web",
        aliases: &["chatgpt-history"],
        name: "ChatGPT",
        summary: "Bring in your chatgpt.com chats",
        waiting_who: "ChatGPT",
        channel: Channel::Ai,
        variant: Some("chatgpt-web"),
        brand: Brand::OpenAi,
        kind: Kind::AiWeb,
        in_prompt: false,
    },
    ConnectorSpec {
        id: "claude-code",
        aliases: &["claudecode", "cc"],
        name: "Claude Code",
        summary: "Local Claude Code sessions on this Mac",
        waiting_who: "Claude Code",
        channel: Channel::Ai,
        variant: Some("claude-code"),
        brand: Brand::Claude,
        kind: Kind::LocalAgent,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "codex",
        aliases: &[],
        name: "Codex",
        summary: "Local Codex sessions on this Mac",
        waiting_who: "Codex",
        channel: Channel::Ai,
        variant: Some("codex"),
        brand: Brand::OpenAi,
        kind: Kind::LocalAgent,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "antigravity-remote",
        aliases: &["antigravity_remote", "agy-remote"],
        name: "Antigravity Remote",
        summary: "Live Antigravity Desktop chats over Remote Control",
        waiting_who: "Antigravity Remote",
        channel: Channel::Ai,
        variant: Some("antigravity-remote"),
        brand: Brand::Antigravity,
        kind: Kind::AiWeb,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "antigravity",
        aliases: &["agy"],
        name: "Antigravity",
        summary: "Local Antigravity sessions on this Mac",
        waiting_who: "Antigravity",
        channel: Channel::Ai,
        variant: Some("antigravity"),
        brand: Brand::Antigravity,
        kind: Kind::LocalAgent,
        in_prompt: true,
    },
    ConnectorSpec {
        id: "claude",
        aliases: &["anthropic"],
        name: "Claude",
        summary: "Claude API key",
        waiting_who: "Claude",
        channel: Channel::Ai,
        variant: Some("claude"),
        brand: Brand::Claude,
        kind: Kind::AiApi,
        in_prompt: false,
    },
    ConnectorSpec {
        id: "openai",
        aliases: &["chatgpt"],
        name: "OpenAI",
        summary: "OpenAI API key",
        waiting_who: "OpenAI",
        channel: Channel::Ai,
        variant: Some("openai"),
        brand: Brand::OpenAi,
        kind: Kind::AiApi,
        in_prompt: false,
    },
    ConnectorSpec {
        id: "gemini",
        aliases: &[],
        name: "Gemini",
        summary: "Gemini API key",
        waiting_who: "Gemini",
        channel: Channel::Ai,
        variant: Some("gemini"),
        brand: Brand::Gemini,
        kind: Kind::AiApi,
        in_prompt: false,
    },
    ConnectorSpec {
        id: "sandbox",
        aliases: &["test"],
        name: "Sandbox",
        summary: "Offline test network",
        waiting_who: "Sandbox",
        channel: Channel::Other,
        variant: None,
        brand: Brand::Other,
        kind: Kind::Sandbox,
        in_prompt: false,
    },
];

/// Resolves any canonical id or CLI/MCP alias (case-insensitive).
pub fn by_id(name: &str) -> Option<&'static ConnectorSpec> {
    let q = name.trim().to_ascii_lowercase();
    ALL.iter().find(|s| s.id == q || s.aliases.iter().any(|a| *a == q))
}

/// Resolves a `(channel, variant)` login pair to its spec.
pub fn by_login(channel: Channel, variant: Option<&str>) -> Option<&'static ConnectorSpec> {
    let ch = if channel == Channel::GoogleFi { Channel::GoogleMessages } else { channel };
    ALL.iter().find(|s| s.channel == ch && s.variant == variant)
}

/// Resolves an existing account id (e.g. `ai:gemini-ultra`, `email:a@b.com`) to its spec.
pub fn by_account(id: &AccountId) -> Option<&'static ConnectorSpec> {
    let ch = id.channel()?;
    if ch == Channel::Ai {
        let who = id.who().to_ascii_lowercase();
        let base = who.split(':').next().unwrap_or(who.as_str());
        ALL.iter().find(|s| s.channel == Channel::Ai && s.variant == Some(base))
    } else {
        by_login(ch, None)
    }
}

/// All connectors surfaced as `Connect <name>` commands in the flat command prompt.
pub fn prompt_specs() -> impl Iterator<Item = &'static ConnectorSpec> {
    ALL.iter().filter(|s| s.in_prompt)
}

/// Comma-separated list of canonical network names for CLI/MCP help and error messages.
pub fn network_list() -> String {
    ALL.iter().map(|s| s.id).collect::<Vec<_>>().join(", ")
}
