//! The official plugins.
//!
//! The coding agents are all reached the same way, over the Agent Client Protocol, with the
//! launch commands from the ACP registry (<https://agentclientprotocol.com/get-started/registry>)
//! and Antigravity's own docs (<https://antigravity.google/docs/cli/acp>). Discord, Google
//! Messages and Gmail are the Rust connectors already in this workspace (`shhh-discord`,
//! `shhh-gm`, `shhh-gmail`). A connector that ships its own `plugin.json` is read from there
//! ([`bundled`]), so the catalog and the connector share one manifest.

use crate::contract::ContractVersion;
use crate::contribute::{Command, Contributions, Drawer, Target, VoiceIntent};
use crate::manifest::{Category, Manifest, PluginId, Publisher, Runtime, Stage};

/// Every official plugin, in the order the catalog shows them.
pub fn official() -> Vec<Manifest> {
    vec![
        // Control
        plugin(
            "chrome",
            "Chrome",
            "Drive Chrome: open pages, read them, click and fill forms.",
            Category::Control,
            Stage::Preview,
            mcp("npx", &["-y", "chrome-devtools-mcp@latest"]),
            Contributions {
                voice: Box::new([voice(
                    &["open {url} in chrome", "go to {url}"],
                    Target::Tool("navigate_page".into()),
                )]),
                ..Contributions::default()
            },
        ),
        plugin(
            "computer",
            "Computer",
            "See the screen and drive the desktop and its apps.",
            Category::Control,
            Stage::Planned,
            builtin("computer"),
            Contributions::default(),
        ),
        // Communications
        plugin(
            "discord",
            "Discord",
            "Read and send Discord DMs and group DMs.",
            Category::Communications,
            Stage::Preview,
            builtin("discord"),
            inbox("Discord", "discord"),
        ),
        plugin(
            "google-messages",
            "Google Messages",
            "Read and send texts through Google Messages, including Google Fi.",
            Category::Communications,
            Stage::Preview,
            builtin("google-messages"),
            inbox("Google Messages", "texts"),
        ),
        bundled(include_str!("../../shhh-gmail/plugin.json")),
        // Coding
        plugin(
            "antigravity",
            "Antigravity",
            "Google's coding agent (agy).",
            Category::Coding,
            Stage::Preview,
            acp("agy", &["acp"]),
            agent("Antigravity"),
        ),
        plugin(
            "codex",
            "Codex",
            "OpenAI's coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("npx", &["-y", "@agentclientprotocol/codex-acp"]),
            agent("Codex"),
        ),
        plugin(
            "claude-code",
            "Claude Code",
            "Anthropic's coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("npx", &["-y", "@agentclientprotocol/claude-agent-acp"]),
            agent("Claude Code"),
        ),
        plugin(
            "opencode",
            "OpenCode",
            "The open-source coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("opencode", &["acp"]),
            agent("OpenCode"),
        ),
    ]
}

/// The official plugins in one category.
pub fn in_category(category: Category) -> impl Iterator<Item = Manifest> {
    official()
        .into_iter()
        .filter(move |m| m.category == category)
}

fn plugin(
    id: &str,
    name: &str,
    description: &str,
    category: Category,
    stage: Stage,
    runtime: Runtime,
    contributes: Contributions,
) -> Manifest {
    Manifest {
        contract: ContractVersion::CURRENT,
        // Official ids are literals above; a bad one is a typo caught on first run.
        id: PluginId::new(id).expect("official plugin id"),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        description: description.into(),
        category,
        publisher: Publisher::Official,
        stage,
        runtime,
        contributes,
    }
}

/// An official plugin whose manifest ships beside its connector as `plugin.json`.
fn bundled(json: &str) -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    Manifest::from_json(json).expect("bundled plugin.json")
}

fn id(text: &str) -> PluginId {
    PluginId::new(text).expect("official contribution id")
}

fn voice(phrases: &[&str], run: Target) -> VoiceIntent {
    VoiceIntent {
        phrases: phrases.iter().map(|&p| p.into()).collect(),
        run,
    }
}

/// A messaging plugin: its inbox drawer, a command and `/` word that open it, and the voice
/// phrases that do the same. Sending goes through the connector's tools, which it lists at
/// runtime.
fn inbox(name: &str, word: &str) -> Contributions {
    let slash: String = word.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    Contributions {
        drawers: Box::new([Drawer {
            id: id("inbox"),
            title: name.into(),
            icon: None,
        }]),
        commands: Box::new([Command {
            id: id("open"),
            title: format!("Open {name}").into(),
            keys: None,
            slash: Some(slash.into()),
            opens: Some(id("inbox")),
        }]),
        tools: Box::new([]),
        voice: Box::new([voice(
            &[&format!("open {word}"), &format!("check my {word}")],
            Target::Command(id("open")),
        )]),
    }
}

/// A coding agent: a session drawer, a command that starts one, and voice phrases that hand
/// the rest of what was said to the agent as a prompt.
fn agent(name: &str) -> Contributions {
    let lower = name.to_ascii_lowercase();
    let slash: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    Contributions {
        drawers: Box::new([Drawer {
            id: id("session"),
            title: name.into(),
            icon: None,
        }]),
        commands: Box::new([Command {
            id: id("new"),
            title: format!("New {name} session").into(),
            keys: None,
            slash: Some(slash.into()),
            opens: Some(id("session")),
        }]),
        tools: Box::new([]),
        voice: Box::new([voice(
            &[
                &format!("ask {lower} to {{task}}"),
                &format!("have {lower} {{task}}"),
            ],
            Target::Agent,
        )]),
    }
}

fn builtin(connector: &str) -> Runtime {
    Runtime::Builtin {
        connector: connector.into(),
    }
}

fn acp(command: &str, args: &[&str]) -> Runtime {
    Runtime::Acp {
        command: command.into(),
        args: args.iter().map(|&a| a.into()).collect(),
    }
}

fn mcp(command: &str, args: &[&str]) -> Runtime {
    Runtime::Mcp {
        command: command.into(),
        args: args.iter().map(|&a| a.into()).collect(),
    }
}
