//! The manifest every plugin ships as `plugin.json` at its root.
//!
//! ```json
//! {
//!   "id": "codex",
//!   "name": "Codex",
//!   "version": "0.1.0",
//!   "description": "OpenAI's coding agent.",
//!   "category": "coding",
//!   "publisher": "official",
//!   "stage": "preview",
//!   "runtime": { "kind": "acp", "command": "npx", "args": ["-y", "@agentclientprotocol/codex-acp"] },
//!   "permissions": ["files", "network"]
//! }
//! ```

use std::fmt;

use serde::{Deserialize, Serialize};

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
    /// Calendars, notes, documents, tasks.
    Productivity,
    /// Finding and buying things.
    Shopping,
    #[serde(other)]
    Other,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Coding,
        Category::Communications,
        Category::Control,
        Category::Productivity,
        Category::Shopping,
        Category::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Coding => "Coding",
            Category::Communications => "Communications",
            Category::Control => "Control",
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

/// How the nucleus talks to a plugin.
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
}

/// What a plugin asks to use. Most map onto a macOS privacy prompt, which Shhh shows only
/// when a plugin that needs it is first turned on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    /// Read and write files (Files and Folders / Full Disk Access).
    Files,
    /// Reach the internet.
    Network,
    /// See the screen (Screen Recording).
    Screen,
    /// Click and type in other apps (Accessibility).
    Accessibility,
    /// Drive a browser.
    Browser,
    /// Read and send messages on the user's behalf.
    Messages,
    /// Hear the microphone directly, beyond what the nucleus transcribes.
    Microphone,
}

/// One plugin's `plugin.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: PluginId,
    pub name: Box<str>,
    pub version: Box<str>,
    pub description: Box<str>,
    pub category: Category,
    pub publisher: Publisher,
    pub stage: Stage,
    pub runtime: Runtime,
    #[serde(default)]
    pub permissions: Box<[Permission]>,
}

impl Manifest {
    /// Reads and checks a `plugin.json`.
    pub fn from_json(text: &str) -> Result<Manifest, ManifestError> {
        let manifest: Manifest = serde_json::from_str(text).map_err(ManifestError::Json)?;
        manifest.check()?;
        Ok(manifest)
    }

    /// The rules serde can't express.
    pub fn check(&self) -> Result<(), ManifestError> {
        if self.name.trim().is_empty() {
            return Err(ManifestError::Empty("name"));
        }
        if self.version.trim().is_empty() {
            return Err(ManifestError::Empty("version"));
        }
        match &self.runtime {
            Runtime::Builtin { .. } if self.publisher == Publisher::Community => {
                Err(ManifestError::BuiltinNotOfficial)
            }
            Runtime::Acp { command, .. } | Runtime::Mcp { command, .. }
                if command.trim().is_empty() =>
            {
                Err(ManifestError::Empty("runtime.command"))
            }
            _ => Ok(()),
        }
    }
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
}
