//! Runs Shhh's `script` plugins.
//!
//! A script plugin is a folder with a `plugin.json` whose runtime is
//! `{ "kind": "script", "entry": "init.js" }` and some JavaScript. Shhh runs it in Rune's
//! Psychoscript VM, the same engine OpenCode Desktop runs its plugins on: plain CommonJS (or
//! TypeScript/JSX, compiled on load), no build step, and `require` confined to the plugin's own
//! folder plus `@rune/ui` and `@rune/signal`. The VM has no file system, network or process
//! access, and each call into it has a time and memory budget.
//!
//! The entry module exports one object, keyed by what the manifest declares under
//! `contributes`:
//!
//! ```js
//! const ui = require("@rune/ui");
//! let count = 0;
//! module.exports = {
//!     drawers: {
//!         // A drawer's `render(view)`: return a tree of `@rune/ui` nodes.
//!         counter(view) {
//!             return ui.col({ pad: 16, gap: 8 }, [
//!                 ui.text(`Pressed ${count} times`),
//!                 ui.row({ key: "inc", px: 10, py: 4, radius: 6, onPress() { count += 1; } }, ["Press"]),
//!             ]);
//!         },
//!     },
//!     commands: {
//!         reset() { count = 0; },
//!     },
//!     tools: {
//!         // Gets the call's input and returns its result, both plain JSON-like values.
//!         count(input) { return { count }; },
//!     },
//! };
//! ```
//!
//! [`ScriptPlugin`] wraps one plugin's VM. The host draws a drawer with
//! [`ScriptPlugin::drawer`], runs a command with [`ScriptPlugin::run_command`], calls a tool with
//! [`ScriptPlugin::call_tool`], and drives the VM's timers and tasks with
//! [`ScriptPlugin::poll`] from its frame loop.

#![forbid(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use rune::{Cx, El, Tx, Waker};
pub use rune_psychoscript::{Data, ScriptError};
use rune_psychoscript::{Reload, Script, ScriptOptions, Sources};
use shhh_plugin::contribute::LocalId;
use shhh_plugin::{Manifest, Runtime};

/// The module Shhh adds to every script plugin as its real entry. It loads the plugin's entry
/// and lays its `drawers`, `commands` and `tools` out flat (`drawer:<id>`, `command:<id>`,
/// `tool:<name>`), which is how the VM looks exports up by name.
const SHIM: &str = "__shhh_entry__.js";

/// One running script plugin.
pub struct ScriptPlugin {
    manifest: Manifest,
    dir: PathBuf,
    script: Script,
}

impl ScriptPlugin {
    /// Starts the plugin in `dir`. A plugin whose code fails to compile or start still loads: its
    /// drawers show the error, and [`ScriptPlugin::error`] says why.
    pub fn load(dir: &Path, manifest: Manifest) -> io::Result<ScriptPlugin> {
        let sources = sources(dir, &manifest)?;
        let name = manifest.id.as_str().to_owned();
        let options = ScriptOptions::new()
            .on_log(move |level, line| eprintln!("plugin {name} {level:?}: {line}"));
        let script = Script::with_options(manifest.id.as_str(), sources, options);
        Ok(ScriptPlugin {
            manifest,
            dir: dir.to_owned(),
            script,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Reads the plugin's files again and swaps them in, keeping the running VM if the new code
    /// fails to compile or start.
    pub fn reload(&self) -> io::Result<Result<Reload, ScriptError>> {
        Ok(self.script.reload(sources(&self.dir, &self.manifest)?))
    }

    /// Draws drawer `id`, memoized until the script's state changes.
    pub fn drawer<S: 'static>(&self, cx: &Cx<S>, id: &LocalId) -> El {
        self.script.surface(cx, &key("drawer", id.as_str()))
    }

    /// Runs command `id` as a task in the VM.
    pub fn run_command(&self, id: &LocalId) -> Result<(), ScriptError> {
        self.script.call(&key("command", id.as_str()), [])
    }

    /// Calls tool `name` with `input` and returns what it returned.
    pub fn call_tool(&self, name: &str, input: Data) -> Result<Data, ScriptError> {
        self.script.query(&key("tool", name), [input])
    }

    /// Runs the VM's due timers, tasks and finished host calls. Call it from the frame loop.
    pub fn poll(&self, now: f64, tx: &mut Tx) -> bool {
        self.script.poll(now, tx)
    }

    /// Lets the VM wake the window when an async result arrives.
    pub fn set_waker(&self, waker: Waker) {
        self.script.set_waker(waker);
    }

    /// Why the plugin stopped, if it did.
    pub fn error(&self) -> Option<ScriptError> {
        self.script.error()
    }
}

fn key(kind: &str, id: &str) -> String {
    let mut key = String::with_capacity(kind.len() + 1 + id.len());
    key.push_str(kind);
    key.push(':');
    key.push_str(id);
    key
}

fn sources(dir: &Path, manifest: &Manifest) -> io::Result<Sources> {
    let Runtime::Script { entry } = &manifest.runtime else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("plugin {} is not a script plugin", manifest.id),
        ));
    };
    if &**entry == SHIM {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{SHIM} is reserved"),
        ));
    }
    // `entry` was checked to stay inside the folder when the manifest was read.
    let shim = format!(
        "const p = require({path:?});\n\
         const out = {{}};\n\
         for (const kind of [\"drawers\", \"commands\", \"tools\"]) {{\n\
         \x20   const table = (p && p[kind]) || {{}};\n\
         \x20   const prefix = kind === \"drawers\" ? \"drawer:\" : kind === \"commands\" ? \"command:\" : \"tool:\";\n\
         \x20   for (const name of Object.keys(table)) out[prefix + name] = table[name];\n\
         }}\n\
         module.exports = out;\n",
        path = format!("./{entry}"),
    );
    Ok(Sources::from_dir(dir)?.with(SHIM, shim).entry(SHIM))
}
