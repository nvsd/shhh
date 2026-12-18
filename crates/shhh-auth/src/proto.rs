//! The wire format: one JSON request per line, one JSON reply per line.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A cookie the caller needs, by name and the domain it's set for (`.google.com`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub name: String,
    pub domain: String,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Hello,
    /// A saved secret, by key.
    Get { key: String },
    /// Saves a secret. `value` is base64.
    Put { key: String, value: String },
    Delete { key: String },
    /// Looks for these cookies in the browsers on this computer, the default browser first.
    Cookies { wanted: Vec<Wanted> },
    /// Reads local-storage keys for `origin` (e.g. "https://discord.com") from the browsers.
    Storage { origin: String, keys: Vec<String> },
    /// Exit (a newer app wants a newer keeper).
    Quit,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Reply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `get`: the secret, base64; absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// `cookies`: what was found (only when every required one was).
    /// `storage`: the local-storage values found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookies: Option<BTreeMap<String, String>>,
    /// `cookies`: the browser they came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// `hello`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// `hello`: the keeper's [`crate::BUILD`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// `cookies`/`storage`: one line per browser looked at, for the app's log (never values):
    /// which profiles had a database, how many rows matched, the keychain outcome, decrypt counts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diag: Vec<String>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("ok", &self.ok)
            .field("error", &self.error)
            .field("browser", &self.browser)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Reply {
    pub fn ok() -> Reply {
        Reply { ok: true, ..Reply::default() }
    }

    pub fn err(e: impl Into<String>) -> Reply {
        Reply { ok: false, error: Some(e.into()), ..Reply::default() }
    }
}
