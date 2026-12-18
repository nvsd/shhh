//! What a plugin adds to Shhh: drawers, commands, tools and voice intents.
//!
//! A plugin never reaches into the nucleus. It declares what it adds under `contributes` in its
//! `plugin.json`, the nucleus adds those to its [`Registry`](crate::Registry), and when the plugin
//! is turned off or unloaded the nucleus withdraws all of them at once. How the plugin runs (its
//! [`Runtime`](crate::Runtime)) doesn't change how its contributions are declared.
//!
//! ```json
//! "contributes": {
//!   "drawers":  [{ "id": "inbox", "title": "Discord" }],
//!   "commands": [{ "id": "reply", "title": "Reply on Discord", "keys": "mod+shift+d", "slash": "discord" }],
//!   "tools":    [{ "name": "send_message", "description": "Send a Discord DM.", "input": { "type": "object" } }],
//!   "voice":    [{ "phrases": ["message {person} on discord"], "run": { "tool": "send_message" } }]
//! }
//! ```
//!
//! MCP plugins also contribute every tool their server lists at runtime (`tools/list`), and ACP
//! plugins contribute their agent; neither needs to be declared here. Contribution kinds a newer
//! contract adds are ignored by older Shhh builds (see [`crate::contract`]).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::manifest::ManifestError;

/// A contribution's id, unique within its kind in one plugin. Same rules as a plugin id:
/// lowercase ASCII letters, digits and `-`, starting with a letter, at most 64 bytes. The nucleus
/// keys it as `<plugin>.<id>`.
pub type LocalId = crate::PluginId;

/// Everything one plugin adds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contributions {
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub drawers: Box<[Drawer]>,
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub commands: Box<[Command]>,
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub tools: Box<[Tool]>,
    #[serde(default, skip_serializing_if = "<[_]>::is_empty")]
    pub voice: Box<[VoiceIntent]>,
}

/// A drawer that slides out of the composer to show what the plugin needs to: a thread, a diff,
/// a page, a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drawer {
    pub id: LocalId,
    pub title: Box<str>,
    /// An icon name from Shhh's icon set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Box<str>>,
}

/// Something the user can run from the command palette, a key binding or a `/` command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub id: LocalId,
    pub title: Box<str>,
    /// A key binding such as `mod+shift+d` (`mod` is ⌘ on macOS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Box<str>>,
    /// The word after `/` in the composer, without the slash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slash: Option<Box<str>>,
    /// The drawer the command opens, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<LocalId>,
}

/// An action the assistant can take on the user's behalf.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub name: Box<str>,
    pub description: Box<str>,
    /// A JSON Schema object for the tool's input. MCP tools and built-ins report theirs at
    /// runtime (`tools/list`); a script plugin declares it here. None means no input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<serde_json::Value>,
}

/// Things the user may say that should go to this plugin. The nucleus routes an utterance by
/// category first, then by these phrases. `{name}` marks a slot the router fills from what was
/// said (`"message {person} on discord"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceIntent {
    pub phrases: Box<[Box<str>]>,
    pub run: Target,
}

/// What a voice intent runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    /// One of this plugin's [`Command`]s, by id.
    Command(LocalId),
    /// One of this plugin's tools, by name.
    Tool(Box<str>),
    /// Hand the utterance to the plugin's agent as a prompt (ACP plugins).
    Agent,
}

impl Contributions {
    /// The rules serde can't express. `tools_at_runtime` is true for runtimes whose tools are
    /// only known once the plugin runs (MCP and built-ins), so a voice intent may name a tool
    /// that isn't declared; `has_agent` is true for ACP plugins.
    pub(crate) fn check(
        &self,
        tools_at_runtime: bool,
        has_agent: bool,
    ) -> Result<(), ManifestError> {
        unique("drawer", self.drawers.iter().map(|d| d.id.as_str()))?;
        unique("command", self.commands.iter().map(|c| c.id.as_str()))?;
        unique("tool", self.tools.iter().map(|t| &*t.name))?;
        for drawer in &self.drawers {
            nonempty("drawer title", &drawer.title)?;
        }
        for tool in &self.tools {
            nonempty("tool name", &tool.name)?;
        }
        for command in &self.commands {
            nonempty("command title", &command.title)?;
            if let Some(opens) = &command.opens
                && !self.drawers.iter().any(|d| &d.id == opens)
            {
                return Err(ManifestError::Unknown("drawer", opens.as_str().into()));
            }
        }
        for intent in &self.voice {
            if intent.phrases.iter().all(|p| p.trim().is_empty()) {
                return Err(ManifestError::Empty("voice phrases"));
            }
            match &intent.run {
                Target::Command(id) if !self.commands.iter().any(|c| &c.id == id) => {
                    return Err(ManifestError::Unknown("command", id.as_str().into()));
                }
                Target::Tool(name)
                    if !tools_at_runtime && !self.tools.iter().any(|t| &t.name == name) =>
                {
                    return Err(ManifestError::Unknown("tool", name.clone()));
                }
                Target::Agent if !has_agent => return Err(ManifestError::NoAgent),
                _ => {}
            }
        }
        Ok(())
    }
}

fn unique<'a>(kind: &'static str, ids: impl Iterator<Item = &'a str>) -> Result<(), ManifestError> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(ManifestError::Duplicate(kind, id.into()));
        }
    }
    Ok(())
}

fn nonempty(what: &'static str, text: &str) -> Result<(), ManifestError> {
    if text.trim().is_empty() {
        Err(ManifestError::Empty(what))
    } else {
        Ok(())
    }
}
