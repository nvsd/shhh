//! Adding an account: a small state machine the UI renders as one sheet.
//!
//! The caller drives it with [`Login::next`]: pass `None` to start and to wait while a step
//! needs nothing typed (a browser tab is open, a QR code is on screen, an emoji is waiting to be
//! tapped), and pass `Some(input)` to answer a step that asks for something. It ends with
//! [`LoginStep::Done`] or [`LoginStep::Failed`].

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::Channel;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum LoginStep {
    /// Open this URL in the system browser (Sign in with Google, Sign in with ChatGPT). Call
    /// `next(None)` to wait for the browser to come back.
    OpenBrowser { url: String },
    /// Show this as a QR code with `hint` beside it (Discord: scan with the phone app). Call
    /// `next(None)` to wait for the scan.
    ShowQr { data: String, hint: String },
    /// The person scanned the code; show who they are while they confirm on the phone.
    Confirming { who: String },
    /// Open `url` in an embedded sign-in window and, when the person has signed in, answer with
    /// [`LoginInput::Cookies`] holding the named cookies. When `extract_js` is set, also run it
    /// in the page and add the object it produces to the map. `local_storage` names storage keys
    /// to read for the page's origin and add to the map too. With `visible`, the window shows
    /// while the script runs (the script waits for the person to finish signing in); otherwise
    /// the script runs out of sight.
    WebSignIn {
        url: String,
        cookies: Vec<CookieWanted>,
        extract_js: Option<String>,
        /// Local-storage keys to read for the page's origin (Discord keeps its token here, not
        /// in a cookie). Read from the person's own browser like cookies; added to the map.
        #[serde(default)]
        local_storage: Vec<String>,
        #[serde(default)]
        visible: bool,
    },
    /// Show this emoji; the person taps the same one on the phone. Call `next(None)` to wait.
    ConfirmEmoji { emoji: String },
    /// One text field (the Claude API key). Answer with [`LoginInput::Secret`].
    AskSecret {
        label: String,
        hint: String,
        url: Option<String>,
    },
    Done(NewAccount),
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieWanted {
    pub name: String,
    pub domain: String,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginInput {
    Secret(String),
    Cookies(BTreeMap<String, String>),
    Cancel,
}

/// A freshly signed-in account. The engine saves `secret` in the keychain and the rest in the
/// store.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    pub channel: Channel,
    /// Who it is on the network: an address, a user id, a provider name. With the channel this
    /// makes the account id, so signing in to the same address twice updates one account.
    pub who: String,
    pub label: String,
    pub handle: String,
    pub secret: Vec<u8>,
}

impl std::fmt::Debug for NewAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewAccount")
            .field("channel", &self.channel)
            .field("who", &self.who)
            .field("label", &self.label)
            .field("handle", &self.handle)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[async_trait]
pub trait Login: Send {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep;
}
