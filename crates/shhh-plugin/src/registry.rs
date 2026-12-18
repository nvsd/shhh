//! The nucleus's index of everything turned-on plugins add.
//!
//! When a plugin is turned on, the harness [`add`](Registry::add)s its manifest's contributions;
//! when the plugin reports tools at runtime (MCP `tools/list`, a built-in connector), it
//! [`set_runtime_tools`](Registry::set_runtime_tools); when the plugin is turned off or fails, it
//! [`withdraw`](Registry::withdraw)s everything at once. The composer draws drawers and the
//! palette from here, and voice routing reads the intents from here.

use std::collections::BTreeMap;

use crate::contribute::{Command, Contributions, Drawer, LocalId, Tool, VoiceIntent};
use crate::manifest::{Category, Manifest, PluginId};

/// Every turned-on plugin's contributions, by plugin.
#[derive(Debug, Default)]
pub struct Registry {
    plugins: BTreeMap<PluginId, Entry>,
    version: u64,
}

#[derive(Debug)]
struct Entry {
    category: Category,
    declared: Contributions,
    runtime_tools: Box<[Tool]>,
}

impl Registry {
    /// Adds a plugin's declared contributions, replacing any it had.
    pub fn add(&mut self, manifest: &Manifest) {
        self.plugins.insert(
            manifest.id.clone(),
            Entry {
                category: manifest.category,
                declared: manifest.contributes.clone(),
                runtime_tools: Box::new([]),
            },
        );
        self.version += 1;
    }

    /// Replaces the tools a running plugin reported. Ignored for a plugin that isn't added.
    pub fn set_runtime_tools(&mut self, plugin: &PluginId, tools: Box<[Tool]>) {
        if let Some(entry) = self.plugins.get_mut(plugin) {
            entry.runtime_tools = tools;
            self.version += 1;
        }
    }

    /// Withdraws everything a plugin added. Returns whether it had added anything.
    pub fn withdraw(&mut self, plugin: &PluginId) -> bool {
        let had = self.plugins.remove(plugin).is_some();
        if had {
            self.version += 1;
        }
        had
    }

    /// Moves on every change, so views can memoize on it.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn contains(&self, plugin: &PluginId) -> bool {
        self.plugins.contains_key(plugin)
    }

    pub fn drawers(&self) -> impl Iterator<Item = (&PluginId, &Drawer)> {
        self.plugins
            .iter()
            .flat_map(|(id, e)| e.declared.drawers.iter().map(move |d| (id, d)))
    }

    pub fn commands(&self) -> impl Iterator<Item = (&PluginId, &Command)> {
        self.plugins
            .iter()
            .flat_map(|(id, e)| e.declared.commands.iter().map(move |c| (id, c)))
    }

    /// Every tool: the declared ones, then the runtime ones whose names weren't declared.
    pub fn tools(&self) -> impl Iterator<Item = (&PluginId, &Tool)> {
        self.plugins.iter().flat_map(|(id, e)| {
            let declared = e.declared.tools.iter();
            let extra = e
                .runtime_tools
                .iter()
                .filter(|t| !e.declared.tools.iter().any(|d| d.name == t.name));
            declared.chain(extra).map(move |t| (id, t))
        })
    }

    /// Every voice intent, with its plugin's category so routing can narrow by it first.
    pub fn voice(&self) -> impl Iterator<Item = (&PluginId, Category, &VoiceIntent)> {
        self.plugins
            .iter()
            .flat_map(|(id, e)| e.declared.voice.iter().map(move |v| (id, e.category, v)))
    }

    pub fn drawer(&self, plugin: &PluginId, id: &LocalId) -> Option<&Drawer> {
        let entry = self.plugins.get(plugin)?;
        entry.declared.drawers.iter().find(|d| &d.id == id)
    }

    pub fn command(&self, plugin: &PluginId, id: &LocalId) -> Option<&Command> {
        let entry = self.plugins.get(plugin)?;
        entry.declared.commands.iter().find(|c| &c.id == id)
    }
}
