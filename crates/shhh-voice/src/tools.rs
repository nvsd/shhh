//! Plugin contributions as functions the live model can call.
//!
//! During a conversation the model can do anything a turned-on plugin offers: call any tool,
//! run any command, or hand a request to a coding agent. Each becomes one function declaration;
//! voice phrases a plugin gave for it are added to its description, so the model knows when to
//! reach for it. [`Functions::resolve`] turns a call back into the plugin and the thing to run.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use shhh_plugin::contribute::{LocalId, Target};
use shhh_plugin::{PluginId, Registry};

use crate::engine::FunctionDecl;

/// What a function call runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// A plugin's tool, with the call's arguments as its input.
    Tool { plugin: PluginId, name: Box<str> },
    /// A plugin's command.
    Command { plugin: PluginId, id: LocalId },
    /// A plugin's coding agent, with the call's `prompt` argument as the prompt.
    Agent { plugin: PluginId },
    /// One of the app's own tools (its inbox, messages, search), run by the app itself.
    App { name: Box<str> },
}

/// The functions for one conversation, and what each runs.
#[derive(Debug, Default)]
pub struct Functions {
    pub declarations: Vec<FunctionDecl>,
    calls: BTreeMap<String, Call>,
}

impl Functions {
    /// Every tool, command and agent the turned-on plugins in `registry` offer.
    pub fn from_registry(registry: &Registry) -> Functions {
        let mut out = Functions::default();
        for (plugin, tool) in registry.tools() {
            let target = Target::Tool(tool.name.clone());
            let description = with_phrases(&tool.description, registry, plugin, &target);
            let parameters = tool
                .input
                .clone()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let call = Call::Tool {
                plugin: plugin.clone(),
                name: tool.name.clone(),
            };
            out.add(plugin, &tool.name, description, parameters, call);
        }
        for (plugin, command) in registry.commands() {
            let target = Target::Command(command.id.clone());
            let description = with_phrases(&command.title, registry, plugin, &target);
            let parameters = json!({ "type": "object", "properties": {} });
            let call = Call::Command {
                plugin: plugin.clone(),
                id: command.id.clone(),
            };
            out.add(plugin, command.id.as_str(), description, parameters, call);
        }
        let mut agents: Vec<&PluginId> = registry
            .voice()
            .filter(|(_, _, v)| v.run == Target::Agent)
            .map(|(p, _, _)| p)
            .collect();
        agents.dedup();
        for plugin in agents {
            let description = with_phrases(
                &format!("Hand a coding task to the {plugin} coding agent."),
                registry,
                plugin,
                &Target::Agent,
            );
            let parameters = json!({
                "type": "object",
                "properties": { "prompt": { "type": "string", "description": "What the agent should do." } },
                "required": ["prompt"],
            });
            out.add(
                plugin,
                "agent",
                description,
                parameters,
                Call::Agent {
                    plugin: plugin.clone(),
                },
            );
        }
        out
    }

    /// Adds one of the app's own tools, under its own name (`[a-z_]`, at most 64 bytes).
    pub fn add_app(&mut self, name: &str, description: String, parameters: Value) {
        let name = self.unique(name);
        self.declarations.push(FunctionDecl {
            name: name.clone(),
            description,
            parameters,
        });
        let call = Call::App { name: name.as_str().into() };
        self.calls.insert(name, call);
    }

    /// What the function `name` runs.
    pub fn resolve(&self, name: &str) -> Option<&Call> {
        self.calls.get(name)
    }

    fn add(
        &mut self,
        plugin: &PluginId,
        what: &str,
        description: String,
        parameters: Value,
        call: Call,
    ) {
        let name = self.unique(&function_name(plugin.as_str(), what));
        self.declarations.push(FunctionDecl {
            name: name.clone(),
            description,
            parameters,
        });
        self.calls.insert(name, call);
    }

    fn unique(&self, base: &str) -> String {
        if !self.calls.contains_key(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| {
                let suffix = format!("_{n}");
                let keep = base.len().min(64 - suffix.len());
                format!("{}{suffix}", &base[..keep])
            })
            .find(|name| !self.calls.contains_key(name))
            .unwrap_or_default()
    }
}

/// `<plugin>__<what>` with only the characters function names allow, at most 64 bytes.
fn function_name(plugin: &str, what: &str) -> String {
    let mut name = String::with_capacity(plugin.len() + 2 + what.len());
    let clean = |c: char| {
        if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '_'
        }
    };
    name.extend(plugin.chars().map(clean));
    name.push_str("__");
    name.extend(what.chars().map(clean));
    name.truncate(64);
    name
}

fn with_phrases(base: &str, registry: &Registry, plugin: &PluginId, target: &Target) -> String {
    let mut text = base.to_owned();
    let phrases = registry
        .voice()
        .filter(|(p, _, v)| *p == plugin && &v.run == target)
        .flat_map(|(_, _, v)| v.phrases.iter());
    let mut first = true;
    for phrase in phrases {
        text.push_str(if first {
            " Use it when the user says things like: \""
        } else {
            "\", \""
        });
        text.push_str(phrase);
        first = false;
    }
    if !first {
        text.push_str("\".");
    }
    text
}
