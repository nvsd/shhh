//! What Discord can do to a DM besides sending: react, edit and delete the person's own
//! messages. The gateway echoes each change back (`MESSAGE_UPDATE`, `MESSAGE_DELETE`), so the
//! store follows on its own.

use serde_json::{Value, json};
use shhh_core::{Action, ConnectorError};

use crate::DiscordConnector;

impl DiscordConnector {
    pub(crate) async fn act_on(&self, channel: &str, action: &Action) -> Result<(), ConnectorError> {
        match action {
            Action::React { message, emoji } => {
                let path = format!("/channels/{channel}/messages/{message}/reactions/{}/@me", encode(emoji));
                self.api_method("PUT", &path, None).await
            }
            Action::Unreact { message, emoji } => {
                let path = format!("/channels/{channel}/messages/{message}/reactions/{}/@me", encode(emoji));
                self.api_method("DELETE", &path, None).await
            }
            Action::Edit { message, text } => {
                self.api_method("PATCH", &format!("/channels/{channel}/messages/{message}"), Some(&json!({ "content": text }))).await
            }
            Action::Delete { message } => self.api_method("DELETE", &format!("/channels/{channel}/messages/{message}"), None).await,
            // Read state, archive and mute stay in Shhh for DMs.
            _ => Err(ConnectorError::Unsupported),
        }
    }

    /// A request with any method, through the web view or straight to the API like the rest.
    async fn api_method(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(), ConnectorError> {
        if self.use_web() {
            return self.web_fetch(method, path, body, &[]).await.map(|_| ());
        }
        let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| ConnectorError::Fatal(e.to_string()))?;
        self.rest().await.send(m, path, body).await.map(|_| ())
    }
}

/// An emoji for a URL path: a Unicode emoji percent-encoded, or a custom one as `name:id`.
fn encode(emoji: &str) -> String {
    let mut out = String::with_capacity(emoji.len() * 3);
    for b in emoji.trim().trim_matches(|c| matches!(c, '<' | '>' | ':')).bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
