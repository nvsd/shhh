//! Google Messages for Shhh, which also carries Google Fi texts (Fi texting runs through Google
//! Messages on the phone now, so one pairing covers both; threads on the Fi line are labelled
//! Fi).
//!
//! Google Messages has no API. The only working client is libgm (Go, from mautrix-gmessages),
//! so Shhh runs it in a small helper process, `shhh-gm`, and talks to it in JSON lines over
//! stdin/stdout. The helper keeps nothing on disk: the session lives in the keychain and is
//! handed over at start; every rotation comes back as a `session` event.
//!
//! Pairing: Google turned off QR pairing, so this uses the Google-account path. The sign-in
//! sheet opens Google's sign-in in a small window, passes the cookies (and the BotGuard token
//! the page makes) to the helper, then shows the emoji to tap on the phone.
//!
//! Shhh runs all of this as the official `google-messages` plugin: [`plugin`] holds its
//! manifest (`plugin.json`, beside this crate) and the tools it gives the assistant.

#![forbid(unsafe_code)]

pub mod helper;
pub mod plugin;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use shhh_core::connector::{Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{CookieWanted, Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, Participant, Reaction, ThreadKind};
use shhh_core::Channel;
use shhh_sync::ConnectorFactory;

use crate::helper::{Helper, HelperEvent};

/// Where the sign-in window starts.
pub const SIGN_IN_URL: &str =
    "https://accounts.google.com/AccountChooser?continue=https://messages.google.com/web/config";

/// Cookies libgm needs from the sign-in window.
pub fn wanted_cookies() -> Vec<CookieWanted> {
    [
        ("OSID", "messages.google.com", true),
        ("SID", ".google.com", true),
        ("HSID", ".google.com", true),
        ("SSID", ".google.com", true),
        ("APISID", ".google.com", true),
        ("SAPISID", ".google.com", true),
        ("__Secure-1PSIDTS", ".google.com", false),
    ]
    .into_iter()
    .map(|(n, d, r)| CookieWanted { name: n.into(), domain: d.into(), required: r })
    .collect()
}

#[derive(Default)]
pub struct GmFactory;

impl ConnectorFactory for GmFactory {
    fn channel(&self) -> Channel {
        Channel::GoogleMessages
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        let session: Value = serde_json::from_slice(&init.secret)
            .map_err(|_| ConnectorError::NeedsSignIn("Pair with your phone again".into()))?;
        Ok(Arc::new(GmConnector {
            session: Mutex::new(session),
            sink: init.sink,
            helper: Mutex::new(None),
            seen: Mutex::new(HashMap::new()),
        }))
    }

    fn login(&self, _variant: Option<&str>) -> Box<dyn Login> {
        Box::new(GmLogin::default())
    }
}

// ---- sign-in -------------------------------------------------------------------------------

#[derive(Default)]
pub struct GmLogin {
    helper: Option<(Helper, tokio::sync::mpsc::Receiver<HelperEvent>)>,
    cookies: BTreeMap<String, String>,
    profile: Option<String>,
    waiting_for_emoji: bool,
    started: bool,
}

impl GmLogin {
    async fn helper(&mut self) -> Result<&mut (Helper, tokio::sync::mpsc::Receiver<HelperEvent>), String> {
        if self.helper.is_none() {
            self.helper = Some(Helper::spawn().await.map_err(|e| e.to_string())?);
        }
        Ok(self.helper.as_mut().unwrap())
    }

    async fn submit(&mut self, botguard: Option<String>) -> LoginStep {
        let params = json!({ "cookies": self.cookies, "botguard": botguard.unwrap_or_default() });
        let result = match self.helper().await {
            Ok((h, _)) => h.call("login.start", params).await,
            Err(e) => return LoginStep::Failed { reason: e },
        };
        match result {
            Ok(v) if v["step"] == "botguard" => LoginStep::WebSignIn {
                url: v["url"].as_str().unwrap_or("https://messages.google.com/web/config").into(),
                cookies: Vec::new(),
                extract_js: v["extract_js"].as_str().map(str::to_owned),
                local_storage: Vec::new(),
                visible: false,
            },
            Ok(v) if v["step"] == "emoji" => {
                self.waiting_for_emoji = true;
                LoginStep::ConfirmEmoji { emoji: v["emoji"].as_str().unwrap_or("?").into() }
            }
            Ok(v) => LoginStep::Failed { reason: format!("unexpected answer from the helper: {v}") },
            Err(e) => LoginStep::Failed { reason: e },
        }
    }
}

#[async_trait]
impl Login for GmLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            Some(LoginInput::Cancel) => {
                if let Some((h, _)) = &self.helper {
                    let _ = h.call("login.cancel", json!({})).await;
                }
                LoginStep::Failed { reason: "Cancelled".into() }
            }
            Some(LoginInput::Cookies(mut c)) => {
                if let Some(p) = c.remove("__shhh_profile").filter(|s| !s.is_empty()) {
                    self.profile = Some(p);
                }
                let botguard = c.remove("botguard_token");
                if self.cookies.is_empty() {
                    let missing: Vec<String> = wanted_cookies()
                        .into_iter()
                        .filter(|w| w.required && !c.contains_key(&w.name))
                        .map(|w| w.name)
                        .collect();
                    if !missing.is_empty() {
                        return LoginStep::Failed {
                            reason: format!("Google sign-in didn't finish (missing {}).", missing.join(", ")),
                        };
                    }
                }
                self.cookies.extend(c);
                self.submit(botguard).await
            }
            Some(LoginInput::Secret(_)) => LoginStep::Failed { reason: "Not expected here".into() },
            None if self.waiting_for_emoji => {
                let Some((h, events)) = self.helper.as_mut() else {
                    return LoginStep::Failed { reason: "No pairing in progress".into() };
                };
                let result = h.call("login.wait", json!({})).await;
                let mut session = None;
                while let Ok(ev) = events.try_recv() {
                    if ev.event == "session" {
                        session = Some(ev.data);
                    }
                }
                match (result, session) {
                    (Ok(v), Some(mut session)) => {
                        if let Some(p) = &self.profile
                            && let Some(obj) = session.as_object_mut()
                        {
                            obj.insert("shhh_profile".into(), Value::String(p.clone()));
                        }
                        let email = v["email"].as_str().unwrap_or_default().to_lowercase();
                        LoginStep::Done(NewAccount {
                            channel: Channel::GoogleMessages,
                            who: if email.is_empty() { "phone".into() } else { email.clone() },
                            label: "Messages".into(),
                            handle: email,
                            secret: serde_json::to_vec(&session).unwrap_or_default(),
                        })
                    }
                    (Ok(_), None) => LoginStep::Failed { reason: "Paired, but no session came back".into() },
                    (Err(e), _) => LoginStep::Failed { reason: e },
                }
            }
            None if !self.started => {
                self.started = true;
                // Say so now, not after the person has signed in to Google.
                if helper::locate().is_none() {
                    return LoginStep::Failed { reason: helper::SpawnError::NotFound.to_string() };
                }
                LoginStep::WebSignIn { url: SIGN_IN_URL.into(), cookies: wanted_cookies(), extract_js: None, local_storage: Vec::new(), visible: false }
            }
            None => LoginStep::Failed { reason: "Waiting for the sign-in window".into() },
        }
    }
}

// ---- the connector -------------------------------------------------------------------------

pub struct GmConnector {
    session: Mutex<Value>,
    sink: EventSink,
    helper: Mutex<Option<Helper>>,
    /// Message timestamps (microseconds), for backfill cursors.
    seen: Mutex<HashMap<String, i64>>,
}

impl GmConnector {
    fn helper(&self) -> Result<Helper, ConnectorError> {
        self.helper
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| ConnectorError::Transient("not connected".into()))
    }

    async fn on_event(&self, ev: HelperEvent) -> Result<(), ConnectorError> {
        let d = &ev.data;
        match ev.event.as_str() {
            "session" => {
                let mut next = d.clone();
                {
                    let mut sess = self.session.lock().unwrap();
                    if let Some(prof) = sess.get("shhh_profile").cloned()
                        && let Some(obj) = next.as_object_mut()
                    {
                        obj.entry("shhh_profile").or_insert(prof);
                    }
                    *sess = next.clone();
                }
                let secret = serde_json::to_vec(&next).unwrap_or_default();
                self.sink.emit(Event::Secret { secret }).await?;
            }
            "status" => {
                let raw_state = d["state"].as_str().unwrap_or_default();
                let detail = d["detail"].as_str().unwrap_or_default().to_owned();
                tracing::info!(state = raw_state, %detail, "google messages helper status");
                let state = match raw_state {
                    "live" => AccountState::Live,
                    "connecting" => AccountState::Connecting,
                    "phone_offline" => AccountState::Degraded("Phone offline".into()),
                    "logged_out" => return Err(ConnectorError::NeedsSignIn(detail)),
                    "error" => return Err(ConnectorError::Transient(detail)),
                    _ => AccountState::Degraded(detail),
                };
                self.sink.emit(Event::Account { state }).await?;
            }
            "conversation" => self.sink.emit(Event::Thread(to_thread(d))).await?,
            "message" => {
                let m = to_message(d);
                if let Some(ts) = d["ts"].as_i64() {
                    self.seen.lock().unwrap().insert(m.remote_id.clone(), ts);
                }
                self.sink.emit(Event::Message(m)).await?;
            }
            "typing" => {
                self.sink
                    .emit(Event::Typing {
                        thread: d["conversation_id"].as_str().unwrap_or_default().into(),
                        who: d["participant_id"].as_str().unwrap_or_default().into(),
                    })
                    .await?
            }
            "synced" => self.sink.emit(Event::Cursor { cursor: "synced".into() }).await?,
            _ => {}
        }
        Ok(())
    }
}

/// A conversation as a thread. Threads on a Google Fi line are labelled Fi.
pub fn to_thread(d: &Value) -> ThreadUpsert {
    let people: Vec<Participant> = d["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Participant {
            remote_id: p["id"].as_str().unwrap_or_default().into(),
            name: p["name"].as_str().filter(|s| !s.is_empty()).or(p["number"].as_str()).unwrap_or_default().into(),
            handle: p["number"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
            is_me: p["is_me"].as_bool().unwrap_or(false),
        })
        .collect();
    let is_group = d["is_group"].as_bool().unwrap_or(false);
    let others: Vec<&Participant> = people.iter().filter(|p| !p.is_me).collect();
    let subtitle = if is_group {
        format!("{} people", others.len() + 1)
    } else {
        others.first().and_then(|p| p.handle.clone()).unwrap_or_default()
    };
    let fi = is_fi(d["carrier"].as_str().unwrap_or_default());
    ThreadUpsert {
        remote_id: d["id"].as_str().unwrap_or_default().into(),
        kind: if is_group { ThreadKind::Group } else { ThreadKind::Direct },
        title: d["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
        subtitle: Some(subtitle),
        participants: people,
        // Google only says read or unread; local counting keeps the number.
        unread: (!d["unread"].as_bool().unwrap_or(false)).then_some(0),
        pinned: d["pinned"].as_bool(),
        last_activity: d["last_ts"].as_i64().filter(|t| *t > 0).map(|t| (t / 1_000_000) as u64),
        channel_hint: Some(if fi { Channel::GoogleFi } else { Channel::GoogleMessages }),
        ..Default::default()
    }
}

/// Whether a SIM's carrier name is Google Fi ("Google Fi", "Fi", "Project Fi", "Fi Network",
/// "Google Fi Wireless"): "fi" as a word of its own.
pub fn is_fi(carrier: &str) -> bool {
    carrier.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "fi")
}

pub fn to_message(d: &Value) -> MessageUpsert {
    let status = d["status"].as_str().unwrap_or_default();
    let mut parts = Vec::new();
    if let Some(t) = d["text"].as_str().filter(|t| !t.is_empty()) {
        parts.push(Part::text(t));
    }
    for m in d["media"].as_array().into_iter().flatten() {
        parts.push(Part::Attachment {
            // The key rides along so the bytes can be fetched later (see `fetch`).
            remote: match m["key"].as_str().filter(|k| !k.is_empty()) {
                Some(k) => format!("gm:{}#{k}", m["id"].as_str().unwrap_or_default()),
                None => format!("gm:{}", m["id"].as_str().unwrap_or_default()),
            },
            name: m["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("photo").into(),
            mime: m["mime"].as_str().unwrap_or("application/octet-stream").into(),
            size: m["size"].as_u64().unwrap_or(0),
            sha256: None,
        });
    }
    let reactions: Vec<Reaction> = d["reactions"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(emoji, by)| Reaction {
            emoji: emoji.clone(),
            by: by.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        })
        .collect();
    let from_me = d["from_me"].as_bool().unwrap_or(false);
    let name = d["sender_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(d["sender_number"].as_str())
        .unwrap_or_default();
    MessageUpsert {
        remote_id: d["id"].as_str().unwrap_or_default().into(),
        thread: d["conversation_id"].as_str().unwrap_or_default().into(),
        sender: (!from_me).then(|| d["sender_id"].as_str().unwrap_or_default().to_owned()),
        sender_name: if from_me { String::new() } else { name.into() },
        from_me,
        sent_at: (d["ts"].as_i64().unwrap_or(0) / 1_000_000).max(0) as u64,
        parts,
        status: map_status(status),
        reply_to: d["reply_to"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
        reactions: Some(reactions),
        local_id: d["tmp_id"]
            .as_str()
            .and_then(|t| t.strip_prefix("tmp_"))
            .filter(|t| t.chars().all(|c| c.is_ascii_digit()) && !t.is_empty())
            .map(str::to_owned),
        historical: d["old"].as_bool().unwrap_or(false),
        ..Default::default()
    }
}

fn map_status(s: &str) -> MessageStatus {
    if s.contains("FAILED") {
        MessageStatus::Failed("Not delivered".into())
    } else if s.contains("DISPLAYED") {
        MessageStatus::Read
    } else if s.contains("DELIVERED") {
        MessageStatus::Delivered
    } else if s.contains("SENDING") || s.contains("YET_TO_SEND") || s.contains("RESENDING") {
        MessageStatus::Pending
    } else {
        MessageStatus::Sent
    }
}

impl GmConnector {
    /// Silently grabs fresh Google cookies from `shhh-web` (which already holds the active Google
    /// session) and patches `self.session["cookies"]` so rotated `__Secure-1PSIDTS` / `OSID`
    /// cookies never bounce Google Messages out on reconnect.
    async fn refresh_cookies(&self) -> bool {
        let profile = self
            .session
            .lock()
            .unwrap()
            .get("shhh_profile")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let opened = match profile.as_deref() {
            Some(p) => shhh_sync::web_window::WebWindow::open_profile(p),
            None => shhh_sync::web_window::WebWindow::open(),
        };
        let mut w = match opened {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e, "google messages silent cookie refresh: couldn't open shhh-web");
                return false;
            }
        };
        let cookies = wanted_cookies();
        let fut = w.ask("Google Messages", SIGN_IN_URL, &cookies, None, false);
        let Ok(Ok(found)) = tokio::time::timeout(std::time::Duration::from_secs(12), fut).await else {
            tracing::warn!("google messages silent cookie refresh timed out or failed");
            return false;
        };
        if !found.contains_key("OSID") || !found.contains_key("SID") {
            return false;
        }
        let secret = {
            let mut sess = self.session.lock().unwrap();
            let map = sess
                .as_object_mut()
                .and_then(|o| o.entry("cookies").or_insert_with(|| json!({})).as_object_mut());
            let Some(map) = map else { return false };
            for (k, v) in found {
                map.insert(k, Value::String(v));
            }
            serde_json::to_vec(&*sess).unwrap_or_default()
        };
        if !secret.is_empty() {
            let _ = self.sink.emit(Event::Secret { secret }).await;
        }
        tracing::info!("google messages cookies refreshed silently via shhh-web");
        true
    }

    async fn run_once(&self, cursor: Option<&str>) -> Result<(), ConnectorError> {
        let (helper, mut events) = Helper::spawn().await.map_err(|e| ConnectorError::Fatal(e.to_string()))?;
        *self.helper.lock().unwrap() = Some(helper.clone());
        let session = self.session.lock().unwrap().clone();
        let start = helper.call("start", json!({ "session": session, "full_sync": cursor.is_none() }));
        let mut start = std::pin::pin!(start);
        let mut started = false;
        loop {
            tokio::select! {
                r = &mut start, if !started => {
                    started = true;
                    if let Err(e) = r {
                        tracing::warn!(error = %e, "google messages helper start failed");
                        // A logged-out status usually arrived first and returns NeedsSignIn;
                        // drain what's queued so it wins over the generic error.
                        while let Ok(ev) = events.try_recv() {
                            self.on_event(ev).await?;
                        }
                        return Err(ConnectorError::Transient(e));
                    }
                }
                ev = events.recv() => match ev {
                    Some(ev) => self.on_event(ev).await?,
                    None => {
                        tracing::warn!("google messages helper event stream closed");
                        *self.helper.lock().unwrap() = None;
                        return Err(ConnectorError::Transient("the Google Messages helper stopped".into()));
                    }
                },
            }
        }
    }
}

#[async_trait]
impl Connector for GmConnector {
    fn channel(&self) -> Channel {
        Channel::GoogleMessages
    }

    async fn run(self: Arc<Self>, cursor: Option<String>) -> Result<(), ConnectorError> {
        let mut last_refresh: Option<std::time::Instant> = None;
        loop {
            match self.run_once(cursor.as_deref()).await {
                Err(ConnectorError::NeedsSignIn(_)) => {
                    if last_refresh.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60)) {
                        tracing::warn!("google messages still signed out right after silent cookie refresh");
                        return Err(ConnectorError::NeedsSignIn("Google signed this device out".into()));
                    }
                    tracing::info!("google messages reported signed out; attempting silent cookie refresh");
                    if self.refresh_cookies().await {
                        last_refresh = Some(std::time::Instant::now());
                        continue;
                    }
                    return Err(ConnectorError::NeedsSignIn("Google signed this device out".into()));
                }
                other => return other,
            }
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        // A first text to a number: the helper finds or starts the conversation with it.
        let new = shhh_core::is_new_thread(&out.thread);
        if new && out.recipients.is_empty() {
            return Err(ConnectorError::Fatal("No one to send this to".into()));
        }
        let v = self
            .helper()?
            .call(
                "send",
                json!({
                    "conversation_id": if new { "" } else { out.thread.as_str() },
                    "to": if new { out.recipients.clone() } else { Vec::new() },
                    "text": out.body,
                    "tmp_id": out.local_id,
                    "reply_to": out.reply_to.unwrap_or_default(),
                    "files": out.attachments,
                }),
            )
            .await
            .map_err(ConnectorError::Transient)?;
        // The real id arrives with the echo, which carries our tmp id.
        Ok(SendReceipt {
            thread: if new { v["conversation_id"].as_str().filter(|c| !c.is_empty()).map(str::to_owned) } else { None },
            remote_id: None,
            sent_at: shhh_core::now_unix(),
        })
    }

    async fn act(&self, thread: &str, action: &shhh_core::Action) -> Result<(), ConnectorError> {
        use shhh_core::Action;
        let (name, message, emoji) = match action {
            Action::React { message, emoji } => ("react", message.as_str(), emoji.as_str()),
            Action::Unreact { message, emoji } => ("unreact", message.as_str(), emoji.as_str()),
            Action::Delete { message } => ("delete", message.as_str(), ""),
            Action::Mute(true) => ("mute", "", ""),
            Action::Mute(false) => ("unmute", "", ""),
            Action::MarkUnread => ("mark_unread", "", ""),
            _ => return Err(ConnectorError::Unsupported),
        };
        self.helper()?
            .call("act", json!({ "conversation_id": thread, "action": name, "message_id": message, "emoji": emoji }))
            .await
            .map(|_| ())
            .map_err(ConnectorError::Fatal)
    }

    async fn mark_read(&self, thread: &str, up_to: &str) -> Result<(), ConnectorError> {
        self.helper()?
            .call("mark_read", json!({ "conversation_id": thread, "message_id": up_to }))
            .await
            .map(|_| ())
            .map_err(ConnectorError::Transient)
    }

    async fn backfill(&self, thread: &str, before: Option<&str>, limit: u32) -> Result<Backfill, ConnectorError> {
        let before_ts = before.and_then(|b| self.seen.lock().unwrap().get(b).copied()).unwrap_or(0);
        let v = self
            .helper()?
            .call(
                "backfill",
                json!({
                    "conversation_id": thread,
                    "count": limit.min(100),
                    "before_id": if before_ts > 0 { before.unwrap_or_default() } else { "" },
                    "before_ts": before_ts,
                }),
            )
            .await
            .map_err(ConnectorError::Transient)?;
        // The messages themselves arrive as events, marked old.
        Ok(Backfill { messages: Vec::new(), more: v["more"].as_bool().unwrap_or(false) })
    }

    async fn fetch(&self, remote: &str) -> Result<Vec<u8>, ConnectorError> {
        use base64::Engine as _;
        let (id, key) = remote
            .strip_prefix("gm:")
            .and_then(|r| r.split_once('#'))
            .ok_or(ConnectorError::Unsupported)?;
        let v = self
            .helper()?
            .call("media", json!({ "id": id, "key": key }))
            .await
            .map_err(ConnectorError::Transient)?;
        base64::engine::general_purpose::STANDARD
            .decode(v["data"].as_str().unwrap_or_default())
            .map_err(ConnectorError::fatal)
    }

    async fn sign_out(&self) -> Result<(), ConnectorError> {
        if let Ok(h) = self.helper() {
            let _ = h.call("logout", json!({})).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_conversations_and_messages() {
        let t = to_thread(&json!({
            "id": "c1", "name": "Ada", "is_group": false, "unread": true, "pinned": false,
            "last_ts": 1_700_000_000_000_000i64, "carrier": "Google Fi",
            "participants": [
                {"id": "1", "name": "", "number": "+1 555-0100", "is_me": true},
                {"id": "2", "name": "Ada", "number": "+1 555-0199", "is_me": false}
            ]
        }));
        assert_eq!(t.channel_hint, Some(Channel::GoogleFi));
        assert_eq!(t.subtitle.as_deref(), Some("+1 555-0199"));
        assert_eq!(t.unread, None);
        assert_eq!(t.last_activity, Some(1_700_000_000));
        assert_eq!(t.participants[0].name, "+1 555-0100");

        for c in ["Google Fi", "Fi", "Project Fi", "Fi Network", "Google Fi Wireless"] {
            assert!(is_fi(c), "{c}");
        }
        for c in ["T-Mobile", "Verizon Wireless", "Wifi Calling", "", "Fido"] {
            assert!(!is_fi(c), "{c}");
        }

        let t2 = to_thread(&json!({"id": "c2", "carrier": "T-Mobile", "unread": false, "participants": []}));
        assert_eq!(t2.channel_hint, Some(Channel::GoogleMessages));
        assert_eq!(t2.unread, Some(0));

        let m = to_message(&json!({
            "id": "m1", "conversation_id": "c1", "from_me": true, "ts": 1_700_000_001_000_000i64,
            "text": "on my way", "media": [{"id": "x", "name": "", "mime": "image/jpeg", "size": 10}],
            "status": "OUTGOING_DISPLAYED", "tmp_id": "tmp_123", "reactions": {"👍": ["2"]}, "old": false
        }));
        assert_eq!(m.status, MessageStatus::Read);
        assert_eq!(m.local_id.as_deref(), Some("123"));
        assert_eq!(m.parts.len(), 2);
        assert_eq!(m.sent_at, 1_700_000_001);
        assert_eq!(m.reactions.unwrap()[0].by, vec!["2"]);
    }

    #[tokio::test]
    async fn sign_in_starts_with_the_google_window_and_checks_cookies() {
        let mut l = GmLogin::default();
        match l.next(None).await {
            LoginStep::WebSignIn { url, cookies, extract_js, .. } => {
                assert_eq!(url, SIGN_IN_URL);
                assert!(cookies.iter().any(|c| c.name == "OSID" && c.required));
                assert!(extract_js.is_none());
            }
            s => panic!("{s:?}"),
        }
        let step = l.next(Some(LoginInput::Cookies(BTreeMap::from([("SID".into(), "x".into())])))).await;
        assert!(matches!(step, LoginStep::Failed { reason } if reason.contains("OSID")));
    }
}
