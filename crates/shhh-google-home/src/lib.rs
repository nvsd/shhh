//! Google Home for Shhh, free and without a Google Cloud project: the same private "foyer" API
//! that home.google.com and the Google Home app use, signed in with a Google master token.
//!
//! The API is undocumented. Google can change it without notice, and then this plugin stops
//! working until it's updated. What it speaks is written down in [`foyer`].
//!
//! Signing in ([`sign_in`]): Shhh's sign-in window shows Google's own "EmbeddedSetup" page;
//! once the person signs in, the page sets an `oauth_token` cookie, which Shhh trades once for a
//! master token (`aas_et/…`) at `android.clients.google.com/auth` (gpsoauth). The master token
//! goes in the keychain, never the database, log or config. It can mint tokens for the whole
//! Google account, so treat it like a password; signing out of Google or changing the password
//! revokes it.
//!
//! Each call mints a short-lived bearer for the Google Home Android app from the master token
//! ([`auth`]), caches it until just before it expires, and posts positional JSON to foyer.

#![forbid(unsafe_code)]

mod auth;
pub mod foyer;
pub mod plugin;

use serde::{Deserialize, Serialize};
use shhh_core::AccountId;
use shhh_core::login::CookieWanted;
use shhh_sync::EngineHandle;
use shhh_sync::web_window::WebWindow;

/// The keychain item holding [`Secret`].
pub const SECRET_KEY: &str = "google-home";

/// Google's sign-in page that ends by setting the `oauth_token` cookie.
const EMBEDDED_SETUP: &str = "https://accounts.google.com/EmbeddedSetup";

/// What Shhh keeps in the keychain. Never logged.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secret {
    master_token: String,
    /// The made-up Android device id the master token was issued to; later token requests send
    /// the same one.
    android_id: String,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The saved sign-in, if there is one.
pub async fn secret(engine: &EngineHandle) -> Option<Secret> {
    let raw = engine.secret(&AccountId(SECRET_KEY.into())).await.ok()??;
    serde_json::from_slice(&raw).ok()
}

/// Opens Google's sign-in in Shhh's sign-in window, trades the result for a master token and
/// saves it. Returns how many devices the account reaches, as a check that it works.
pub async fn sign_in(engine: &EngineHandle) -> Result<usize, String> {
    let mut window = WebWindow::open()?;
    let wanted = [CookieWanted { name: "oauth_token".into(), domain: "accounts.google.com".into(), required: true }];
    let cookies = window.ask("Sign in to Google Home", EMBEDDED_SETUP, &wanted, None, true).await?;
    drop(window);
    let oauth_token = cookies.get("oauth_token").ok_or("Google didn't finish the sign-in.")?;
    let android_id = format!("{:016x}", rand::random::<u64>());
    let master_token = auth::exchange(oauth_token, &android_id).await?;
    let secret = Secret { master_token, android_id };
    let devices = foyer::Client::new(secret.clone()).home_graph().await?.devices.len();
    let raw = serde_json::to_vec(&secret).map_err(|e| e.to_string())?;
    engine.save_secret(SECRET_KEY, raw).await.map_err(|e| e.to_string())?;
    auth::forget_bearer();
    Ok(devices)
}

/// Forgets the master token. Google keeps it valid until the person signs out of their Google
/// account's devices or changes the password.
pub async fn sign_out(engine: &EngineHandle) -> Result<(), String> {
    auth::forget_bearer();
    engine.forget_secret(SECRET_KEY).await.map_err(|e| e.to_string())
}
