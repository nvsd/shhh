//! Google Home for agent workers: Google's Home MCP server (the official `google-home` plugin,
//! [`shhh_plugin::catalog`]), attached to an ACP agent's session beside Shhh's own tools, so
//! "turn off the kitchen lights" can go to agy or Claude Code like any other task.
//!
//! Google's server takes OAuth from the person's own Google Cloud OAuth client (a Home Premium
//! Advanced feature, early access). `shhh-cli google-home <client.json>` saves that client in
//! the keychain and runs the sign-in once; after that `mcp-remote` refreshes the grant itself.
//! The client reaches `mcp-remote` only through its environment ([`catalog::GOOGLE_HOME_CLIENT_ID_ENV`]).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shhh_core::{AccountId, SecretStore};
use shhh_plugin::{Runtime, catalog};
use shhh_sync::EngineHandle;

/// The keychain item holding the OAuth client.
const SECRET_KEY: &str = "google-home:oauth-client";

/// The person's Google Cloud OAuth client for the Home API. Never logged.
#[derive(Serialize, Deserialize)]
struct Client {
    client_id: String,
    client_secret: String,
}

/// The Google Home MCP server for an ACP session, when its OAuth client is saved.
pub async fn acp_server(engine: &EngineHandle) -> Option<Value> {
    let raw = engine.secret(&AccountId(SECRET_KEY.into())).await.ok()??;
    let client: Client = serde_json::from_slice(&raw).ok()?;
    let (command, args) = launch()?;
    let Some(command) = super::acp::resolve(&command) else {
        tracing::warn!("Google Home is set up but {command} isn't on this Mac; the agent runs without it");
        return None;
    };
    Some(json!({
        "name": "google_home",
        "command": command,
        "args": args,
        "env": [
            { "name": catalog::GOOGLE_HOME_CLIENT_ID_ENV, "value": client.client_id },
            { "name": catalog::GOOGLE_HOME_CLIENT_SECRET_ENV, "value": client.client_secret },
        ],
    }))
}

/// Saves the OAuth client from the JSON file Google Cloud downloads (`client_secret_….json`), then
/// signs in once in the browser and lists the Home tools, so the first spoken request doesn't
/// wait on a consent screen. `forget` removes it.
pub async fn setup(secrets: &dyn SecretStore, arg: Option<&str>) -> Result<(), String> {
    if arg == Some("forget") {
        secrets.delete(SECRET_KEY)?;
        println!("Forgot the Google Home client. Revoke Shhh's access in the Google Home app too.");
        return Ok(());
    }
    let client = match arg {
        Some(path) => {
            let client = read_client(path)?;
            secrets.put(SECRET_KEY, &serde_json::to_vec(&client).map_err(|e| e.to_string())?)?;
            println!("Saved the Google Home client in the keychain; you can delete {path}.");
            client
        }
        None => {
            let raw = secrets.get(SECRET_KEY)?.ok_or(USAGE)?;
            serde_json::from_slice(&raw).map_err(|e| format!("The saved Google Home client is unreadable: {e}"))?
        }
    };
    let (command, args) = launch().ok_or("The Google Home plugin is missing from the catalog")?;
    let command = super::acp::resolve(&command).ok_or_else(|| format!("{command} isn't installed; install Node.js first."))?;
    // `mcp-remote-client` takes the same arguments as `mcp-remote`, signs in, lists the tools and exits.
    let rest = args.iter().skip_while(|a| a.as_str() != "mcp-remote").skip(1);
    println!("Signing in to Google Home in your browser…");
    let status = tokio::process::Command::new(command)
        .args(["-y", "-p", "mcp-remote", "mcp-remote-client"])
        .args(rest)
        .env(catalog::GOOGLE_HOME_CLIENT_ID_ENV, &client.client_id)
        .env(catalog::GOOGLE_HOME_CLIENT_SECRET_ENV, &client.client_secret)
        .status()
        .await
        .map_err(|e| format!("Couldn't start the sign-in: {e}"))?;
    if !status.success() {
        return Err("The Google Home sign-in didn't finish. Check the client's redirect URI is http://127.0.0.1:8989/oauth/callback.".into());
    }
    println!("Google Home is ready: voice tasks for agy, Claude Code, Codex and OpenCode can use it.");
    Ok(())
}

const USAGE: &str = "usage: shhh-cli google-home <client_secret.json> | google-home | google-home forget
Google's Home MCP server needs a Google Home Premium Advanced plan and your own OAuth client:
https://developers.home.google.com/mcp/home (Web application, redirect URI
http://127.0.0.1:8989/oauth/callback). Download its JSON and pass the file here.";

/// The client from Google Cloud's download (`{"web": {...}}` or `{"installed": {...}}`) or a
/// plain `{"client_id", "client_secret"}`.
fn read_client(path: &str) -> Result<Client, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Couldn't read {path}: {e}"))?;
    let json: Value = serde_json::from_str(&text).map_err(|e| format!("{path} isn't JSON: {e}"))?;
    let inner = json.get("web").or_else(|| json.get("installed")).unwrap_or(&json);
    serde_json::from_value(inner.clone()).map_err(|_| format!("{path} has no client_id and client_secret"))
}

/// The plugin's `command` and `args` from the catalog, so there is one definition.
fn launch() -> Option<(String, Vec<String>)> {
    let plugin = catalog::official().into_iter().find(|m| m.id.as_str() == catalog::GOOGLE_HOME)?;
    match plugin.runtime {
        Runtime::Mcp { command, args } => Some((command.into(), args.iter().map(|a| a.to_string()).collect())),
        _ => None,
    }
}
