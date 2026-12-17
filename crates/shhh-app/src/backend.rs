//! Wiring the backend into the app: the keychain, where the database lives, and every
//! connector. The window doesn't use it yet (it still shows sample data until the design is
//! approved); `shhh-cli` does.

use std::path::PathBuf;
use std::sync::Arc;

use rune::credentials::Credentials;
use shhh_core::{AccountId, Channel, SecretStore};
use shhh_sync::{Engine, EngineConfig, EngineHandle, Registry};

/// The keychain service every Shhh secret lives under; the account id is the keychain account.
pub const KEYCHAIN_SERVICE: &str = "app.shhh";

/// Secrets in the OS keychain (macOS Keychain, Windows Credential Manager, Secret Service),
/// through Rune. In headless runs Rune keeps them in memory instead.
#[derive(Clone)]
pub struct KeychainSecrets(Credentials);

impl Default for KeychainSecrets {
    /// The system keychain, or memory when this machine has none (a Linux box without a Secret
    /// Service): secrets then last for the run only, and never touch the disk.
    fn default() -> Self {
        let system = Credentials::system();
        match system.read_account(KEYCHAIN_SERVICE, "shhh:probe") {
            Err(rune::credentials::CredentialError::Unsupported) => KeychainSecrets(Credentials::memory()),
            _ => KeychainSecrets(system),
        }
    }
}

impl KeychainSecrets {
    pub fn is_persistent(&self) -> bool {
        self.0.is_persistent()
    }
}

impl SecretStore for KeychainSecrets {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        self.0
            .read_account(KEYCHAIN_SERVICE, key)
            .map(|c| c.map(|c| c.secret().to_vec()))
            .map_err(|e| e.to_string())
    }

    fn put(&self, key: &str, secret: &[u8]) -> Result<(), String> {
        self.0.write_account(KEYCHAIN_SERVICE, key, secret).map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.delete_account(KEYCHAIN_SERVICE, key).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Saved logins kept by `shhh-auth`, the long-lived sign-in keeper (macOS): the keychain items
/// belong to that rarely-rebuilt program, so rebuilding or crashing the app never signs anyone
/// out or brings up a keychain prompt. Same keychain service and keys as [`KeychainSecrets`],
/// so nothing moves.
#[cfg(unix)]
pub struct KeeperSecrets(shhh_auth::client::Client);

#[cfg(unix)]
impl SecretStore for KeeperSecrets {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        self.0.get(key)
    }

    fn put(&self, key: &str, secret: &[u8]) -> Result<(), String> {
        self.0.put(key, secret)
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.0.delete(key)
    }
}

/// Where saved logins live: the keeper on macOS when it's there, else the keychain in-process
/// (`true` when they last beyond this run).
pub fn secret_store() -> (Arc<dyn SecretStore>, bool) {
    #[cfg(target_os = "macos")]
    if std::env::var_os("SHHH_NO_AUTH_KEEPER").is_none()
        && let Some(c) = shhh_auth::client::Client::connect(&data_dir())
    {
        return (Arc::new(KeeperSecrets(c)), true);
    }
    let k = KeychainSecrets::default();
    let persistent = k.is_persistent();
    (Arc::new(k), persistent)
}

/// Every network Shhh can connect to.
pub fn registry() -> Registry {
    Registry::new()
        .with(shhh_gmail::GmailFactory)
        .with(shhh_discord::DiscordFactory::default())
        .with(shhh_gm::GmFactory)
        .with(shhh_ai::AiFactory)
        .with(crate::sandbox::SandboxFactory)
}

/// Where the database goes: `SHHH_DATA_DIR`, else the platform's app-data folder.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SHHH_DATA_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(h) = home {
            return h.join("Library/Application Support/Shhh");
        }
    } else if cfg!(windows) {
        if let Some(a) = std::env::var_os("APPDATA") {
            return PathBuf::from(a).join("Shhh");
        }
    } else if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(x).join("shhh");
    } else if let Some(h) = home {
        return h.join(".local/share/shhh");
    }
    PathBuf::from("shhh-data")
}

/// Opens the database and starts every saved account.
pub async fn start(autostart: bool) -> Result<EngineHandle, shhh_sync::EngineError> {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let (secrets, persistent) = secret_store();
    // The database key lives in the keychain. Without one that persists, an encrypted database
    // couldn't be opened again next time, so it stays plain (dev boxes, CI).
    let encrypt = persistent;
    // The person's own Google client, if they pasted one before.
    shhh_sync::oauth::use_google_store(secrets.clone());
    let engine = Engine::start(EngineConfig {
        db_path: dir.join(if encrypt { "shhh.db" } else { "shhh-plain.db" }),
        secrets,
        registry: registry(),
        encrypt,
        autostart,
    })
    .await?;
    if autostart {
        add_local_agents(&engine, &dir).await;
    }
    Ok(engine)
}

/// Keeps Claude Code and Codex as AI accounts whenever their sessions are on this computer:
/// nothing to sign in to. Runs on every start, so an agent account that went missing or got
/// stuck signed out comes back by itself. Only removing it on purpose keeps it away (a
/// `removed-<key>` marker in the data folder, cleared when it's added again).
pub async fn add_local_agents(engine: &EngineHandle, dir: &std::path::Path) {
    let have = engine.accounts().await.unwrap_or_default();
    for agent in shhh_ai::agents::Agent::present() {
        // Earlier builds marked "added once" and then never looked again.
        let _ = std::fs::remove_file(dir.join(format!("added-{}", agent.key())));
        if dir.join(removed_marker(agent.key())).exists() {
            continue;
        }
        let id = AccountId::new(Channel::Ai, agent.key());
        if have.iter().any(|a| a.id == id && !matches!(a.state, shhh_core::model::AccountState::NeedsSignIn(_))) {
            continue;
        }
        let Ok(mut flow) = engine.login(Channel::Ai, Some(agent.key())) else { continue };
        if let shhh_core::LoginStep::Done(_) = flow.next(None).await {
            tracing::info!(agent = agent.key(), "added local agent sessions");
        }
    }
}

fn removed_marker(key: &str) -> String {
    format!("removed-{key}")
}

/// Call when someone removes an account: a removed Claude Code or Codex stays removed.
pub fn note_removed(id: &AccountId) {
    if let Some(a) = shhh_ai::agents::Agent::from_account(id) {
        let _ = std::fs::write(data_dir().join(removed_marker(a.key())), b"");
    }
}

/// Call when someone adds an account by hand: Claude Code or Codex comes back on every start.
pub fn note_added(channel: Channel, variant: Option<&str>) {
    if channel == Channel::Ai
        && let Some(a) = variant.and_then(shhh_ai::agents::Agent::from_key)
    {
        let _ = std::fs::remove_file(data_dir().join(removed_marker(a.key())));
    }
}
