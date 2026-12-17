//! Discord's QR sign-in ("remote auth", v2): the same flow as the QR code on discord.com/login.
//!
//! Shhh makes an RSA key, shows `https://discord.com/ra/<fingerprint>` as a QR code, the person
//! scans it with the Discord phone app and taps Log in, and the token comes back encrypted to
//! our key. No password, no form.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::{SinkExt, StreamExt};
use rsa::pkcs8::EncodePublicKey;
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::rest::Rest;

pub const GATEWAY: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

/// What the sign-in flow reports, in order.
#[derive(Debug)]
pub enum Progress {
    Qr(String),
    Scanned { id: String, username: String },
    Token { token: String, id: String, username: String },
    Failed(String),
}

pub struct Keys {
    private: RsaPrivateKey,
    public_der: Vec<u8>,
}

impl Keys {
    pub fn generate() -> Result<Keys, String> {
        let private = RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).map_err(|e| e.to_string())?;
        let public_der = RsaPublicKey::from(&private)
            .to_public_key_der()
            .map_err(|e| e.to_string())?
            .as_bytes()
            .to_vec();
        Ok(Keys { private, public_der })
    }

    pub fn encoded_public(&self) -> String {
        STANDARD.encode(&self.public_der)
    }

    pub fn fingerprint(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(&self.public_der))
    }

    pub fn decrypt(&self, b64: &str) -> Result<Vec<u8>, String> {
        let bytes = STANDARD.decode(b64.trim()).map_err(|e| e.to_string())?;
        self.private
            .decrypt(Oaep::new::<Sha256>(), &bytes)
            .map_err(|e| format!("couldn't decrypt: {e}"))
    }

    /// For tests: encrypt to our own public key, as Discord does.
    pub fn encrypt_for(&self, plain: &[u8]) -> String {
        let public = RsaPublicKey::from(&self.private);
        STANDARD.encode(
            public
                .encrypt(&mut rand::rngs::OsRng, Oaep::new::<Sha256>(), plain)
                .expect("encrypt"),
        )
    }
}

/// Runs one sign-in to the end, reporting each step. `gateway` is [`GATEWAY`] outside tests.
pub async fn run(gateway: &str, mut rest: Rest, tx: mpsc::Sender<Progress>) {
    // Cookies, fingerprint and build number load while the QR code is up.
    let prep = tokio::spawn(async move {
        rest.prepare_anon().await;
        rest
    });
    if let Err(e) = attempt(gateway, prep, &tx).await {
        let _ = tx.send(Progress::Failed(e)).await;
    }
}

async fn attempt(gateway: &str, prep: tokio::task::JoinHandle<Rest>, tx: &mpsc::Sender<Progress>) -> Result<(), String> {
    let mut prep = Some(prep);
    let keys = tokio::task::spawn_blocking(Keys::generate)
        .await
        .map_err(|e| e.to_string())??;
    let mut req = gateway.into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut()
        .insert("Origin", "https://discord.com".parse().expect("header"));
    req.headers_mut()
        .insert("User-Agent", crate::rest::USER_AGENT.parse().expect("header"));
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| format!("couldn't reach Discord: {e}"))?;
    let (mut write, mut read) = ws.split();

    let mut beat = tokio::time::interval(std::time::Duration::from_secs(3600));
    beat.tick().await;
    let mut user: Option<(String, String)> = None;

    loop {
        let msg = tokio::select! {
            m = read.next() => m,
            _ = beat.tick() => {
                write.send(WsMessage::text(json!({"op": "heartbeat"}).to_string())).await.map_err(|e| e.to_string())?;
                continue;
            }
        };
        let text = match msg {
            Some(Ok(WsMessage::Text(t))) => t.to_string(),
            Some(Ok(WsMessage::Close(frame))) => {
                let code = frame.as_ref().map(|f| u16::from(f.code)).unwrap_or(1000);
                return Err(match code {
                    4003 => "The QR code expired. Try again.".into(),
                    1000 => "Discord ended the sign-in.".into(),
                    c => format!("Discord closed the sign-in ({c})."),
                });
            }
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(e.to_string()),
            None => return Err("Discord closed the connection.".into()),
        };
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let send = |v: Value| WsMessage::text(v.to_string());
        match v["op"].as_str().unwrap_or_default() {
            "hello" => {
                let ms = v["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1000);
                beat = tokio::time::interval(std::time::Duration::from_millis(ms));
                beat.tick().await;
                write
                    .send(send(json!({"op": "init", "encoded_public_key": keys.encoded_public()})))
                    .await
                    .map_err(|e| format!("You approved it, but Discord wouldn't hand over the sign-in. {e}"))?;
            }
            "nonce_proof" => {
                let nonce = keys.decrypt(v["encrypted_nonce"].as_str().unwrap_or_default())?;
                write
                    .send(send(json!({"op": "nonce_proof", "nonce": URL_SAFE_NO_PAD.encode(nonce)})))
                    .await
                    .map_err(|e| format!("You approved it, but Discord wouldn't hand over the sign-in. {e}"))?;
            }
            "pending_remote_init" => {
                let fp = v["fingerprint"].as_str().unwrap_or_default();
                if fp != keys.fingerprint() {
                    return Err("Discord answered for a different key. Try again.".into());
                }
                let _ = tx.send(Progress::Qr(format!("https://discord.com/ra/{fp}"))).await;
            }
            "pending_ticket" => {
                let plain = keys.decrypt(v["encrypted_user_payload"].as_str().unwrap_or_default())?;
                let s = String::from_utf8_lossy(&plain).into_owned();
                // id:discriminator:avatar:username
                let mut it = s.splitn(4, ':');
                let id = it.next().unwrap_or_default().to_owned();
                let username = it.nth(2).unwrap_or_default().to_owned();
                user = Some((id.clone(), username.clone()));
                let _ = tx.send(Progress::Scanned { id, username }).await;
            }
            "pending_login" => {
                let ticket = v["ticket"].as_str().unwrap_or_default();
                let rest = prep.take().ok_or("Discord sent the sign-in twice.")?.await.map_err(|e| e.to_string())?;
                let answer = rest
                    .post_anon("/users/@me/remote-auth/login", &json!({ "ticket": ticket }))
                    .await
                    .map_err(|e| format!("You approved it, but Discord wouldn't hand over the sign-in. {e}"))?;
                let token = keys.decrypt(answer["encrypted_token"].as_str().unwrap_or_default())?;
                let token = String::from_utf8(token).map_err(|e| e.to_string())?;
                let (id, username) = user.clone().unwrap_or_default();
                let _ = tx.send(Progress::Token { token, id, username }).await;
                let _ = write.close().await;
                return Ok(());
            }
            "cancel" => return Err("Sign-in was cancelled on the phone.".into()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_roundtrip_and_fingerprint_is_url_safe() {
        let k = Keys::generate().unwrap();
        let fp = k.fingerprint();
        assert_eq!(fp.len(), 43);
        assert!(!fp.contains('=') && !fp.contains('+') && !fp.contains('/'));
        let c = k.encrypt_for(b"hello");
        assert_eq!(k.decrypt(&c).unwrap(), b"hello");
    }
}
