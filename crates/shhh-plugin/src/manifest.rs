//! The manifest every plugin ships as `plugin.json` at its root.
//!
//! ```json
//! {
//!   "contract": "1.0",
//!   "id": "codex",
//!   "name": "Codex",
//!   "version": "0.1.0",
//!   "description": "OpenAI's coding agent.",
//!   "category": "coding",
//!   "publisher": "official",
//!   "stage": "preview",
//!   "runtime": { "kind": "acp", "command": "npx", "args": ["-y", "@agentclientprotocol/codex-acp@0.3.0"] },
//!   "contributes": { "voice": [{ "phrases": ["ask codex to {task}"], "run": "agent" }] }
//! }
//! ```
//!
//! Fields this build doesn't know are ignored, so a manifest written for a newer 1.x contract
//! still loads (see [`crate::contract`]).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::contract::{ContractVersion, Support};
use crate::contribute::Contributions;

/// A plugin's id: lowercase ASCII letters, digits and `-`, starting with a letter, at most 64
/// bytes. Community plugins are namespaced by their author (`ada-weather`); official ids are
/// short (`discord`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PluginId(Box<str>);

impl PluginId {
    pub fn new(id: &str) -> Result<Self, ManifestError> {
        let ok = !id.is_empty()
            && id.len() <= 64
            && id.as_bytes()[0].is_ascii_lowercase()
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if ok {
            Ok(PluginId(id.into()))
        } else {
            Err(ManifestError::BadId(id.into()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PluginId {
    type Error = ManifestError;
    fn try_from(id: String) -> Result<Self, ManifestError> {
        PluginId::new(&id)
    }
}

impl From<PluginId> for String {
    fn from(id: PluginId) -> String {
        id.0.into()
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a plugin is for. The composer groups drawers by category, and voice routing narrows a
/// request to one category before it picks a plugin. Unknown categories from newer manifests
/// read as [`Category::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// Coding agents: Antigravity, Codex, Claude Code, OpenCode.
    Coding,
    /// People: Discord, Google Messages (and Google Fi texts), mail.
    Communications,
    /// Driving the machine itself: Chrome, the desktop and its apps.
    Control,
    /// The house: lights, plugs, locks, thermostats, speakers (Google Home). Since contract 1.1.
    Home,
    /// Calendars, notes, documents, tasks.
    Productivity,
    /// Finding and buying things.
    Shopping,
    #[serde(other)]
    Other,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Coding,
        Category::Communications,
        Category::Control,
        Category::Home,
        Category::Productivity,
        Category::Shopping,
        Category::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Coding => "Coding",
            Category::Communications => "Communications",
            Category::Control => "Control",
            Category::Home => "Home",
            Category::Productivity => "Productivity",
            Category::Shopping => "Shopping",
            Category::Other => "Other",
        }
    }
}

/// Who publishes a plugin. Only official plugins may use [`Runtime::Builtin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Publisher {
    Official,
    Community,
}

/// How far along a plugin is. Planned plugins show in the catalog but can't be turned on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Planned,
    Preview,
    Stable,
}

/// How the nucleus runs a plugin. What the plugin adds is declared separately, in
/// [`Manifest::contributes`], the same way for every runtime.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Runtime {
    /// Compiled into Shhh; `connector` names the Rust connector the harness starts
    /// (`discord`, `google-messages`, `gmail`, `computer`).
    Builtin { connector: Box<str> },
    /// A coding agent over the Agent Client Protocol (<https://agentclientprotocol.com>):
    /// JSON-RPC over the subprocess's stdin/stdout. Shhh is the ACP client.
    Acp {
        command: Box<str>,
        #[serde(default)]
        args: Box<[Box<str>]>,
    },
    /// A tool server over the Model Context Protocol (<https://modelcontextprotocol.io>),
    /// started as a stdio subprocess. Its tools become actions the assistant can take.
    Mcp {
        command: Box<str>,
        #[serde(default)]
        args: Box<[Box<str>]>,
    },
    /// JavaScript files in the plugin's folder, run in a confined Psychoscript VM inside Shhh
    /// (Rune's scripting engine, the one OpenCode Desktop runs its plugins on). This is how a
    /// community plugin draws a drawer: its entry module exports a `render(view)` function per
    /// drawer, built with `@rune/ui`. See `crates/shhh-plugin-script`.
    Script {
        /// The entry module, relative to the plugin's folder.
        #[serde(default = "default_entry")]
        entry: Box<str>,
    },
}

fn default_entry() -> Box<str> {
    "init.js".into()
}

impl Runtime {
    /// Whether the plugin's tools are only known once it runs (MCP `tools/list`, a built-in
    /// connector), so the manifest need not declare them.
    pub fn tools_at_runtime(&self) -> bool {
        matches!(self, Runtime::Builtin { .. } | Runtime::Mcp { .. })
    }

    /// Whether the plugin is an agent that takes prompts (ACP).
    pub fn has_agent(&self) -> bool {
        matches!(self, Runtime::Acp { .. })
    }
}

/// One plugin's `plugin.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The plugin contract this manifest was written against.
    pub contract: ContractVersion,
    pub id: PluginId,
    pub name: Box<str>,
    pub version: Box<str>,
    pub description: Box<str>,
    pub category: Category,
    pub publisher: Publisher,
    pub stage: Stage,
    pub runtime: Runtime,
    /// What the plugin adds: drawers, commands, tools, voice intents.
    #[serde(default)]
    pub contributes: Contributions,
}

impl Manifest {
    /// Reads and checks a `plugin.json`. A manifest for a newer minor contract loads; the
    /// caller can tell from [`Manifest::support`] and warn once.
    pub fn from_json(text: &str) -> Result<Manifest, ManifestError> {
        // Read the contract first, so a manifest from another major version fails on that and
        // not on whatever else changed in it.
        #[derive(Deserialize)]
        struct Head {
            contract: ContractVersion,
        }
        let head: Head = serde_json::from_str(text).map_err(ManifestError::Json)?;
        if head.contract.support() == Support::WrongMajor {
            return Err(ManifestError::Contract(head.contract));
        }
        let manifest: Manifest = serde_json::from_str(text).map_err(ManifestError::Json)?;
        manifest.check()?;
        Ok(manifest)
    }

    /// How well this build supports the manifest's contract.
    pub fn support(&self) -> Support {
        self.contract.support()
    }

    /// The rules serde can't express.
    pub fn check(&self) -> Result<(), ManifestError> {
        if self.name.trim().is_empty() {
            return Err(ManifestError::Empty("name"));
        }
        if self.version.trim().is_empty() {
            return Err(ManifestError::Empty("version"));
        }
        if self.contract.support() == Support::WrongMajor {
            return Err(ManifestError::Contract(self.contract));
        }
        match &self.runtime {
            Runtime::Builtin { .. } if self.publisher == Publisher::Community => {
                return Err(ManifestError::BuiltinNotOfficial);
            }
            Runtime::Acp { command, .. } | Runtime::Mcp { command, .. }
                if command.trim().is_empty() =>
            {
                return Err(ManifestError::Empty("runtime.command"));
            }
            Runtime::Script { entry } if !is_relative_js(entry) => {
                return Err(ManifestError::BadEntry(entry.clone()));
            }
            _ => {}
        }
        self.contributes
            .check(self.runtime.tools_at_runtime(), self.runtime.has_agent())
    }
}

/// A script entry stays inside the plugin's folder, names a module the VM can load, and uses only
/// ASCII letters, digits, `.`, `_`, `-` and `/`.
fn is_relative_js(entry: &str) -> bool {
    let plain = entry
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'));
    let inside = !entry.starts_with('/')
        && entry
            .split('/')
            .all(|part| !part.is_empty() && part != "..");
    let js = [".js", ".jsx", ".ts", ".tsx"]
        .iter()
        .any(|ext| entry.ends_with(ext));
    plain && inside && js
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("plugin id {0:?} must be lowercase letters, digits and '-', starting with a letter")]
    BadId(Box<str>),
    #[error("{0} is empty")]
    Empty(&'static str),
    #[error("only official plugins can be built in")]
    BuiltinNotOfficial,
    #[error("plugin.json: {0}")]
    Json(serde_json::Error),
    #[error("plugin contract {0} is not supported; this Shhh runs {current}", current = ContractVersion::CURRENT)]
    Contract(ContractVersion),
    #[error(
        "script entry {0:?} must be a .js, .jsx, .ts or .tsx file inside the plugin's folder, named with ASCII letters, digits, '.', '_', '-' and '/'"
    )]
    BadEntry(Box<str>),
    #[error("two {0}s are named {1:?}")]
    Duplicate(&'static str, Box<str>),
    #[error("no {0} is named {1:?}")]
    Unknown(&'static str, Box<str>),
    #[error("a voice intent runs the agent, but only ACP plugins have one")]
    NoAgent,
}
