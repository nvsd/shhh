//! The official plugins.
//!
//! The coding agents are all reached the same way, over the Agent Client Protocol, with the
//! launch commands from the ACP registry (<https://agentclientprotocol.com/get-started/registry>)
//! and Antigravity's own docs (<https://antigravity.google/docs/cli/acp>). Discord, Google
//! Messages and Gmail are the Rust connectors already in this workspace (`shhh-discord`,
//! `shhh-gm`, `shhh-gmail`). A connector that ships its own `plugin.json` is read from there
//! ([`bundled`]), so the catalog and the connector share one manifest. Google Home is Google's
//! own Home MCP server (<https://developers.home.google.com/mcp/home>), reached through
//! `mcp-remote`, which does its OAuth sign-in.

use crate::contract::ContractVersion;
use crate::contribute::{Command, Contributions, Drawer, Target, VoiceIntent};
use crate::manifest::{Category, Manifest, PluginId, Publisher, Runtime, Stage};

/// The Google Home plugin's id.
pub const GOOGLE_HOME: &str = "google-home";
/// Google's Home MCP server.
pub const GOOGLE_HOME_MCP: &str = "https://home.googleapis.com/mcp";
/// The environment variables `mcp-remote` reads the person's own Google OAuth client from. Shhh
/// fills them from the keychain when it starts the server, so the client secret is never in
/// an argument list or a file Shhh writes.
pub const GOOGLE_HOME_CLIENT_ID_ENV: &str = "SHHH_GOOGLE_HOME_CLIENT_ID";
pub const GOOGLE_HOME_CLIENT_SECRET_ENV: &str = "SHHH_GOOGLE_HOME_CLIENT_SECRET";

/// `npx` arguments for Google Home, as Google documents them for `mcp-remote`: Streamable HTTP
/// only, the sign-in callback on `http://127.0.0.1:8989/oauth/callback` (the redirect URI the
/// OAuth client must list), and an offline grant so the refresh token outlives the session.
const GOOGLE_HOME_ARGS: &[&str] = &[
    "-y",
    "mcp-remote",
    GOOGLE_HOME_MCP,
    "8989",
    "--host",
    "127.0.0.1",
    "--transport",
    "http-only",
    "--authorize-param",
    "access_type=offline",
    "--authorize-param",
    "prompt=consent",
    "--static-oauth-client-info",
    r#"{"client_id":"${SHHH_GOOGLE_HOME_CLIENT_ID}","client_secret":"${SHHH_GOOGLE_HOME_CLIENT_SECRET}"}"#,
];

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
        // Home
        plugin(
            GOOGLE_HOME,
            "Google Home",
            "Lights, plugs, locks, thermostats, speakers and automations in Google Home.",
            Category::Home,
            Stage::Preview,
            mcp("npx", GOOGLE_HOME_ARGS),
            Contributions::default(),
        ),
        // Communications
        bundled(include_str!("../../shhh-discord/plugin.json")),
        bundled(include_str!("../../shhh-gm/plugin.json")),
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
