//! Shhh's sign-in keeper.
//!
//! Signing in is the part of Shhh that should change least, so it lives in its own small
//! process, `shhh-auth`, that the app starts once and leaves running. It owns two things:
//!
//! - **Saved logins.** Every account's tokens and cookies go through it to the system keychain.
//!   They live in one keychain item that only this program created. The keychain remembers
//!   which program may read an item; because this program is rebuilt rarely, rebuilding or
//!   crashing the app never signs anyone out or brings up a prompt. Items an older Shhh wrote
//!   one per account are moved in the first time they're read (one last prompt each).
//! - **Your browser's sessions.** It reads cookies (for example Google's or ChatGPT's) from the
//!   browser you already use, so signing in to a web service is: open it in your default
//!   browser, and Shhh picks up the session from there.
//!
//! The app talks to it over a Unix socket in its data folder, one JSON object per line
//! ([`proto`]). Only processes of the same user can connect. Secret values are never logged.
//! Where it isn't available (Windows, Linux without a keychain service), the app keeps its
//! secrets in-process as before.

pub mod browsers;
pub mod proto;

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod server;

pub mod keychain;

/// The keychain service every Shhh secret is filed under (the same one the app has always used).
pub const KEYCHAIN_SERVICE: &str = "app.shhh";

/// The keeper's own keychain item holding every saved login, so macOS asks about one item
/// (and only when the keeper itself is rebuilt), not one per account.
pub const VAULT_SERVICE: &str = "app.shhh.keeper";
pub const VAULT_ACCOUNT: &str = "saved-logins";

/// This build of the keeper's code; an app restarts a keeper whose build differs.
pub const BUILD: &str = env!("SHHH_AUTH_BUILD");

/// What `hello` reports, so an app can tell an old keeper from a new one.
pub const PROTOCOL_VERSION: u32 = 1;
