//! Plain words for what went wrong.
//!
//! Connectors and the engine describe failures for the log: HTTP statuses, Google's quota
//! metrics, `needs sign-in:` prefixes. Everything a person reads goes through here first and
//! comes out as one sentence that says what happened and what to do next. The raw text stays in
//! the state and the log; only what is drawn changes.

use shhh_core::Channel;

use crate::model::AccountView;

/// Where the sentence is shown, which decides the next step it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// An account's banner or its Settings row. The engine retries on its own.
    Account,
    /// A message that didn't go out.
    Send,
    /// A sign-in that didn't finish.
    SignIn,
    /// Anything else the app tried for you (a summary, a draft, catch-up).
    App,
}

/// The kinds of trouble worth telling apart, because each has its own next step.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Cancelled,
    SignIn,
    /// Quota or rate limit: the network asked Shhh to slow down.
    Slow,
    /// Can't reach the network at all.
    Unreachable,
    /// The network's servers are failing.
    Down,
    Keychain,
    NoGoogleClient,
    /// Already a sentence a person can read; kept, tidied.
    Human(String),
    /// Anything else: internals nobody should have to read.
    Technical,
}

/// What a person calls this account in a sentence: "Work mail", "Claude Projects", "Discord".
/// Only email accounts are "mail"; an AI account is named by its provider.
pub fn account_name(a: &AccountView, several: bool) -> String {
    let name = match a.channel {
        Channel::Email if several => format!("{} mail", a.label),
        Channel::Discord | Channel::GoogleMessages | Channel::GoogleFi
            if several && !a.label.to_lowercase().contains(&a.channel.name().to_lowercase()) =>
        {
            format!("{} ({})", a.channel.name(), a.label)
        }
        _ if a.label.trim().is_empty() => network(a).to_owned(),
        _ => a.label.clone(),
    };
    capital(&name)
}

/// The network an account talks to, as a person names it: "Gmail", "Gemini", "Discord".
pub fn network(a: &AccountView) -> &str {
    match a.channel {
        Channel::Email => "Gmail",
        Channel::Ai if !a.label.trim().is_empty() => &a.label,
        c => c.name(),
    }
}

/// One plain sentence for `raw`, about `net` when it is known.
pub fn plain(net: Option<&str>, raw: &str, ctx: Context) -> String {
    let raw = strip(raw);
    let guessed = net.map(str::to_owned).or_else(|| guess_network(raw));
    let net = guessed.as_deref();
    let it = net.unwrap_or("The service");
    let retries = ctx == Context::Account;
    match classify(raw) {
        Kind::Cancelled => match ctx {
            Context::SignIn => "You closed the sign-in before it finished. Nothing was connected.".into(),
            _ => "Cancelled.".into(),
        },
        Kind::SignIn => match (ctx, net) {
            (Context::SignIn, Some(n)) => format!("{n} still needs you to sign in. Try again and finish signing in."),
            (Context::SignIn, None) => "The sign-in didn't go through. Try again and finish signing in.".into(),
            (Context::Send, Some(n)) => format!("Sign in to {n} again, then resend."),
            (_, Some(n)) => format!("{n} needs you to sign in again."),
            (_, None) => "Sign in again to keep going.".into(),
        },
        Kind::Slow if retries => format!("{it} asked Shhh to slow down. It picks up again on its own."),
        Kind::Slow => format!("{it} asked Shhh to slow down. Try again in a minute."),
        Kind::Unreachable => match (ctx, net) {
            (Context::Account, Some(n)) => format!("Can't reach {n}. Shhh keeps trying."),
            (Context::Send, Some(n)) => format!("Can't reach {n}. Check your connection, then resend."),
            (_, Some(n)) => format!("Can't reach {n}. Check your connection, then try again."),
            (_, None) => "Can't reach the internet. Check your connection, then try again.".into(),
        },
        Kind::Down if retries => format!("{it} is having trouble right now. Shhh keeps trying."),
        Kind::Down => format!("{it} is having trouble right now. Try again in a few minutes."),
        Kind::Keychain => "Shhh couldn't open your keychain. Unlock it, then try again.".into(),
        Kind::NoGoogleClient => "Shhh needs your Google client before it can sign in. Sign in again to add it.".into(),
        Kind::Human(s) => s,
        Kind::Technical => match (ctx, net) {
            (Context::Account, Some(n)) => format!("Something went wrong with {n}. Try again."),
            (Context::Send, _) => "Something went wrong. Try sending it again.".into(),
            (Context::SignIn, _) => "Something went wrong while signing in. Try again.".into(),
            _ => "Something went wrong. Try again.".into(),
        },
    }
}

/// Drops the engine's own prefixes ("needs sign-in: ").
fn strip(raw: &str) -> &str {
    let mut s = raw.trim();
    for p in ["needs sign-in:", "Needs sign-in:"] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.trim_start();
        }
    }
    s
}

fn guess_network(raw: &str) -> Option<String> {
    const NAMES: [&str; 9] =
        ["Gmail", "Gemini", "Discord", "Claude Projects", "Claude", "ChatGPT", "Google Messages", "Google Fi", "Google"];
    let first = raw.split(|c: char| !c.is_alphanumeric() && c != ' ').next().unwrap_or("");
    NAMES.iter().find(|n| first.starts_with(*n)).map(|n| (*n).to_owned())
}

fn classify(raw: &str) -> Kind {
    let l = raw.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    if l.is_empty() {
        return Kind::Technical;
    }
    if l == "cancelled" || l == "canceled" {
        return Kind::Cancelled;
    }
    if l.starts_with("no google oauth client") {
        return Kind::NoGoogleClient;
    }
    if l.starts_with("keychain") {
        return Kind::Keychain;
    }
    // A connector's own sentence that already says what to do next: keep it as written.
    if raw.contains(" then ") && raw.trim_end().ends_with('.') && raw.chars().next().is_some_and(char::is_uppercase) {
        return Kind::Human(raw.to_owned());
    }
    if has(&[
        "quota",
        "rate limit",
        "ratelimit",
        "rate_limit",
        "resource_exhausted",
        "too many requests",
        "429",
        "slow down",
    ]) {
        return Kind::Slow;
    }
    if has(&[
        "error sending request",
        "dns error",
        "failed to lookup",
        "connection refused",
        "connection reset",
        "connection closed",
        "timed out",
        "timeout",
        "network is unreachable",
        "no route to host",
    ]) {
        return Kind::Unreachable;
    }
    if has(&[
        "http 5",
        "500 internal",
        "502",
        "503",
        "504",
        "internal error",
        "backend error",
        "service unavailable",
        "bad gateway",
        "server error",
    ]) {
        return Kind::Down;
    }
    if has(&[
        "sign in",
        "sign-in",
        "signed out",
        "signed this device out",
        "invalid_grant",
        "unauthorized",
        "session expired",
        "access wasn't granted",
        "refused the key",
    ]) {
        return Kind::SignIn;
    }
    // A sentence with the details after a colon: keep the sentence, drop the details.
    if let Some((head, _)) = raw.split_once(": ")
        && human(head)
    {
        return Kind::Human(sentence(head));
    }
    if human(raw) { Kind::Human(sentence(raw)) } else { Kind::Technical }
}

/// Reads like something written for a person: a capitalised sentence of reasonable length,
/// with none of the marks that come with code, JSON or HTTP.
fn human(s: &str) -> bool {
    let s = s.trim();
    let l = s.to_lowercase();
    s.chars().next().is_some_and(char::is_uppercase)
        && s.len() <= 160
        && s.contains(' ')
        && !s.contains(['{', '}', '[', ']', '`', '"', '_', '<', '>', '\\', '/'])
        && !s.contains("::")
        && !["http", "json", "error", "status", "line ", "column", "expected ", "unexpected", "os error", "metric"]
            .iter()
            .any(|w| l.contains(w))
}

fn sentence(s: &str) -> String {
    let s = capital(s.trim());
    if s.ends_with(['.', '!', '?']) { s } else { format!("{s}.") }
}

pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Context::*;

    #[test]
    fn gemini_sign_in_drops_the_prefix() {
        let s = plain(None, "needs sign-in: Gemini redirected to Google sign-in. Sign in again.", SignIn);
        assert_eq!(s, "Gemini still needs you to sign in. Try again and finish signing in.");
    }

    #[test]
    fn google_quota_is_a_slow_down() {
        let raw = "Quota exceeded for quota metric 'Total Query Cost' and limit 'Total Query Cost per minute' \
                   of service 'gmail.googleapis.com' for consumer 'project_number:123'.";
        assert_eq!(plain(Some("Gmail"), raw, Account), "Gmail asked Shhh to slow down. It picks up again on its own.");
        assert_eq!(plain(Some("Gmail"), raw, Send), "Gmail asked Shhh to slow down. Try again in a minute.");
    }

    #[test]
    fn network_failures() {
        let raw = "error sending request for url (https://gmail.googleapis.com/gmail/v1/users/me/history)";
        assert_eq!(plain(Some("Gmail"), raw, Account), "Can't reach Gmail. Shhh keeps trying.");
        assert_eq!(plain(Some("Gemini"), "gemini.google.com returned HTTP 503", Account), "Gemini is having trouble right now. Shhh keeps trying.");
    }

    #[test]
    fn human_sentences_stay() {
        let s = "Discord has limited this account for unusual activity.";
        assert_eq!(plain(Some("Discord"), s, Account), s);
        assert_eq!(plain(None, "Signed in, but saving the account failed: SqliteFailure(Error { code: 5 })", SignIn), "Signed in, but saving the account failed.");
        assert_eq!(plain(None, "There are no Codex sessions on this computer", SignIn), "There are no Codex sessions on this computer.");
    }

    #[test]
    fn internals_never_show() {
        for raw in ["not found: Requested entity was not found.", "expected value at line 1 column 1", "unexpected answer from the helper: {\"ok\":1}"] {
            let s = plain(Some("Gmail"), raw, Account);
            assert_eq!(s, "Something went wrong with Gmail. Try again.", "{raw}");
        }
        assert_eq!(plain(None, "Cancelled", SignIn), "You closed the sign-in before it finished. Nothing was connected.");
        assert_eq!(plain(None, "Keychain: item not found", Account), "Shhh couldn't open your keychain. Unlock it, then try again.");
    }

    #[test]
    fn only_email_is_mail() {
        let a = |channel, label: &str| AccountView {
            id: shhh_core::AccountId(label.into()),
            channel,
            label: label.into(),
            handle: String::new(),
            state: shhh_core::AccountState::Live,
            loading: false,
        };
        assert_eq!(account_name(&a(Channel::Email, "work"), true), "Work mail");
        assert_eq!(account_name(&a(Channel::Email, "Gmail"), false), "Gmail");
        assert_eq!(account_name(&a(Channel::Ai, "Claude Projects"), true), "Claude Projects");
        assert_eq!(account_name(&a(Channel::Discord, "zack"), true), "Discord (zack)");
    }
}
