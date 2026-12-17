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
    let secrets = KeychainSecrets::default();
    // The database key lives in the keychain. Without one that persists, an encrypted database
    // couldn't be opened again next time, so it stays plain (dev boxes, CI).
    let encrypt = secrets.is_persistent();
    let secrets: Arc<dyn SecretStore> = Arc::new(secrets);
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

/// Adds Claude Code and Codex as AI accounts the first time their sessions are found on this
/// computer: nothing to sign in to. Each is added once; removing it keeps it removed.
pub async fn add_local_agents(engine: &EngineHandle, dir: &std::path::Path) {
    let have: Vec<String> = engine
        .accounts()
        .await
        .map(|a| a.into_iter().map(|a| a.id.to_string()).collect())
        .unwrap_or_default();
    for agent in shhh_ai::agents::Agent::present() {
        let id = AccountId::new(Channel::Ai, agent.key()).to_string();
        let marker = dir.join(format!("added-{}", agent.key()));
        if have.contains(&id) || marker.exists() {
            continue;
        }
        let Ok(mut flow) = engine.login(Channel::Ai, Some(agent.key())) else { continue };
        if let shhh_core::LoginStep::Done(_) = flow.next(None).await {
            let _ = std::fs::write(&marker, b"");
            tracing::info!(agent = agent.key(), "added local agent sessions");
        }
    }
}
