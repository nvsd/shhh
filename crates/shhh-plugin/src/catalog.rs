//! The official plugins.
//!
//! The coding agents are all reached the same way, over the Agent Client Protocol, with the
//! launch commands from the ACP registry (<https://agentclientprotocol.com/get-started/registry>)
//! and Antigravity's own docs (<https://antigravity.google/docs/cli/acp>). Discord, Google
//! Messages and Gmail are the Rust connectors already in this workspace (`shhh-discord`,
//! `shhh-gm`, `shhh-gmail`).

use crate::manifest::{Category, Manifest, Permission, PluginId, Publisher, Runtime, Stage};

/// Every official plugin, in the order the catalog shows them.
pub fn official() -> Vec<Manifest> {
    use Permission::*;
    vec![
        // Control
        plugin(
            "chrome",
            "Chrome",
            "Drive Chrome: open pages, read them, click and fill forms.",
            Category::Control,
            Stage::Preview,
            mcp("npx", &["-y", "chrome-devtools-mcp@latest"]),
            &[Browser, Network],
        ),
        plugin(
            "computer",
            "Computer",
            "See the screen and drive the desktop and its apps.",
            Category::Control,
            Stage::Planned,
            builtin("computer"),
            &[Screen, Accessibility, Files],
        ),
        // Communications
        plugin(
            "discord",
            "Discord",
            "Read and send Discord DMs and group DMs.",
            Category::Communications,
            Stage::Preview,
            builtin("discord"),
            &[Messages, Network],
        ),
        plugin(
            "google-messages",
            "Google Messages",
            "Read and send texts through Google Messages, including Google Fi.",
            Category::Communications,
            Stage::Preview,
            builtin("google-messages"),
            &[Messages, Network],
        ),
        plugin(
            "gmail",
            "Gmail",
            "Read, search and reply to mail in any number of Gmail accounts.",
            Category::Communications,
            Stage::Preview,
            builtin("gmail"),
            &[Messages, Network],
        ),
        // Coding
        plugin(
            "antigravity",
            "Antigravity",
            "Google's coding agent (agy).",
            Category::Coding,
            Stage::Preview,
            acp("agy", &["acp"]),
            &[Files, Network],
        ),
        plugin(
            "codex",
            "Codex",
            "OpenAI's coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("npx", &["-y", "@agentclientprotocol/codex-acp"]),
            &[Files, Network],
        ),
        plugin(
            "claude-code",
            "Claude Code",
            "Anthropic's coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("npx", &["-y", "@agentclientprotocol/claude-agent-acp"]),
            &[Files, Network],
        ),
        plugin(
            "opencode",
            "OpenCode",
            "The open-source coding agent.",
            Category::Coding,
            Stage::Preview,
            acp("opencode", &["acp"]),
            &[Files, Network],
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
    permissions: &[Permission],
) -> Manifest {
    Manifest {
        // Official ids are literals above; a bad one is a typo caught on first run.
        id: PluginId::new(id).expect("official plugin id"),
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        description: description.into(),
        category,
        publisher: Publisher::Official,
        stage,
        runtime,
        permissions: permissions.into(),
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
