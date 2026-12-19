//! Tool calls into `script` plugins. A plugin's VM isn't `Send`, so one thread owns every
//! script plugin's VM, loads each on its first call, and answers calls in turn.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use serde_json::Value;
use shhh_plugin::{Manifest, PluginId};
use shhh_plugin_script::{Data, ScriptPlugin};
use tokio::sync::oneshot;

struct Call {
    dir: PathBuf,
    manifest: Manifest,
    tool: Box<str>,
    input: Value,
    reply: oneshot::Sender<Result<Value, String>>,
}

fn runner() -> &'static std::sync::Mutex<Sender<Call>> {
    static RUNNER: OnceLock<std::sync::Mutex<Sender<Call>>> = OnceLock::new();
    RUNNER.get_or_init(|| {
        let (tx, rx) = channel::<Call>();
        let spawned = std::thread::Builder::new().name("shhh-scripts".into()).spawn(move || {
            let mut loaded: HashMap<PluginId, ScriptPlugin> = HashMap::new();
            while let Ok(call) = rx.recv() {
                let id = call.manifest.id.clone();
                if !loaded.contains_key(&id) {
                    match ScriptPlugin::load(&call.dir, call.manifest) {
                        Ok(p) => {
                            loaded.insert(id.clone(), p);
                        }
                        Err(e) => {
                            let _ = call.reply.send(Err(format!("couldn't load the plugin: {e}")));
                            continue;
                        }
                    }
                }
                let Some(plugin) = loaded.get(&id) else { continue };
                let answer = plugin
                    .call_tool(&call.tool, Data::from_json(&call.input))
                    .map(|d| d.to_json())
                    .map_err(|e| e.to_string());
                let _ = call.reply.send(answer);
            }
        });
        if let Err(e) = spawned {
            tracing::error!(%e, "couldn't start the script plugin thread");
        }
        std::sync::Mutex::new(tx)
    })
}

/// Calls `tool` on the script plugin in `dir`.
pub async fn call(dir: PathBuf, manifest: Manifest, tool: &str, input: Value) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let call = Call { dir, manifest, tool: tool.into(), input, reply };
    let sent = {
        let tx = runner().lock().unwrap_or_else(|e| e.into_inner());
        tx.send(call)
    };
    sent.map_err(|_| "script plugins aren't running".to_owned())?;
    answer.await.map_err(|_| "the plugin stopped".to_owned())?
}
