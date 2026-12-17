//! Flat, keyboard-first command registry for Shhh's slide-up command drawer (`⌘K` or `/`).
//!
//! Follows the evidence-backed flat verb–noun + slash-command pattern (Raycast / Linear /
//! Superhuman / Slack): every app action, setting, sign-in flow, scope filter, and contextual
//! conversation action lives in one searchable list with zero submenus and zero extra picker
//! dialogs. Multi-token fuzzy matching scores against title, canonical `/syntax`, and keywords
//! (so typing `gemini`, `dark`, `archive`, `topbar`, or `/connect` immediately surfaces the
//! right action).

use shhh_core::{AccountId, AccountState, Channel, ThreadId, ThreadKind};
use rune::Tx;

use crate::model::{self, Action, Scope};
use crate::ui::comp::OptionItem;
use crate::ui::icons::{Brand, Glyph};
use crate::{State, ThemePref};

/// A single executable entry in the command drawer.
#[derive(Clone, Debug)]
pub struct CommandEntry {
    pub group: String,
    pub item: OptionItem,
    pub exec: Exec,
}

/// What running a command does — every variant executes directly without opening a submenu.
#[derive(Clone, Debug)]
pub enum Exec {
    Open(ThreadId),
    NewMessage,
    // Contextual conversation actions
    ConvAction(ThreadId, Action),
    Summarize,
    AiDraft,
    OpenOriginal,
    Undo,
    // Direct account sign-in (no intermediate picker dialog)
    Connect(Channel, Option<&'static str>),
    ConnectKey(String),
    FixAccount(AccountId),
    RemoveAccount(AccountId),
    // Navigation & search
    SetScope(Scope),
    Search,
    // Settings (direct toggles / values — no dialog needed)
    OpenSettings,
    SetTheme(ThemePref),
    SetNotify(u8),
    ToggleShowText,
    ToggleCatchUp,
    ToggleOpenAtLogin,
    ToggleRunInBackground,
    // App-wide & updates
    ToggleExpanded,
    NextUnread,
    ToggleHold,
    CatchUp,
    CheckUpdate,
    InstallUpdate,
}

struct Candidate {
    group: &'static str,
    label: String,
    syntax: String,
    keywords: String,
    glyph: Option<Glyph>,
    brand: Option<Brand>,
    key: &'static str,
    exec: Exec,
    /// Priority boost when query is empty (higher shows earlier).
    priority: i32,
}

/// Builds the flat, ranked list of matching commands and conversations for the current `query`.
///
/// When `new_only` is true (`⌘N`), only conversations are listed.
pub fn query_commands(s: &State, raw_query: &str, new_only: bool) -> Vec<CommandEntry> {
    let trimmed = raw_query.trim();
    let is_slash = trimmed.starts_with('/');
    let q = trimmed.trim_start_matches('/').trim().to_lowercase();
    let tokens: Vec<&str> = q.split_whitespace().collect();

    let mut out: Vec<CommandEntry> = Vec::new();

    // Inline API key shortcut: `/key <api-key>` executes directly with no dialog.
    if !new_only
        && let Some(rest) = trimmed
            .strip_prefix("/key ")
            .or_else(|| trimmed.strip_prefix("key "))
            .map(str::trim)
            .filter(|k| k.len() >= 10 && !k.contains(char::is_whitespace))
    {
        let provider = if rest.starts_with("sk-ant-") {
            "Claude"
        } else if rest.starts_with("sk-") {
            "OpenAI"
        } else {
            "Gemini"
        };
        out.push(CommandEntry {
            group: "Connect".into(),
            item: OptionItem {
                label: format!("Connect {provider} API key"),
                glyph: Some(Glyph::Ai),
                sub: "/key".into(),
                tall: true,
                ..OptionItem::default()
            },
            exec: Exec::ConnectKey(rest.to_owned()),
        });
        return out;
    }

    // 1. Conversations (shown in ⌘N, or when not explicitly prefixed with `/`).
    if new_only || !is_slash {
        let mut convos: Vec<&model::Convo> = s
            .convos
            .iter()
            .filter(|c| !new_only || c.kind != ThreadKind::Channel)
            .filter(|c| {
                if tokens.is_empty() {
                    true
                } else {
                    let hay = format!(
                        "{} {} {}",
                        c.title.to_lowercase(),
                        c.subtitle.to_lowercase(),
                        c.brand().name().to_lowercase()
                    );
                    tokens.iter().all(|t| token_matches(&hay, t))
                }
            })
            .collect();
        convos.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        let limit = if new_only {
            12
        } else if tokens.is_empty() {
            3
        } else {
            5
        };
        let group = if new_only {
            "Conversations"
        } else if tokens.is_empty() {
            "Recent"
        } else {
            "Conversations"
        };
        for c in convos.into_iter().take(limit) {
            let label_acct = s.account_label(&c.account);
            out.push(CommandEntry {
                group: group.to_owned(),
                item: OptionItem {
                    label: c.title.clone(),
                    channel: Some(c.brand()),
                    sub: if label_acct.is_empty() { c.subtitle.clone() } else { label_acct },
                    tall: true,
                    ..OptionItem::default()
                },
                exec: Exec::Open(c.id.clone()),
            });
        }
    }

    if new_only {
        return out;
    }

    // 2. Flat command catalog: contextual, sign-in, navigation, settings, updates.
    let candidates = build_catalog(s);

    if tokens.is_empty() {
        // Default view (empty query): contextual + top everyday commands.
        let mut ranked: Vec<Candidate> = candidates.into_iter().filter(|c| c.priority > 0).collect();
        ranked.sort_by_key(|a| std::cmp::Reverse(a.priority));
        for c in ranked.into_iter().take(12) {
            out.push(to_entry(c));
        }
        return out;
    }

    let mut scored: Vec<(i32, Candidate)> = candidates
        .into_iter()
        .filter_map(|c| {
            let score = score_candidate(&c, &q, &tokens)?;
            Some((score + c.priority / 10, c))
        })
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, c) in scored.into_iter().take(16) {
        out.push(to_entry(c));
    }

    out
}

fn to_entry(c: Candidate) -> CommandEntry {
    CommandEntry {
        group: c.group.to_owned(),
        item: OptionItem {
            label: c.label,
            channel: c.brand,
            glyph: c.glyph,
            sub: c.syntax,
            key: c.key.to_owned(),
            tall: true,
            ..OptionItem::default()
        },
        exec: c.exec,
    }
}

fn build_catalog(s: &State) -> Vec<Candidate> {
    let mut list = Vec::with_capacity(48);
    let ai = s.has_ai();

    // ── Contextual (open conversation) ──────────────────────────────────────────────────────
    if let Some(c) = s.current() {
        let id = c.id.clone();
        list.push(Candidate {
            group: "This conversation",
            label: if c.archived { "Unarchive conversation".into() } else { "Archive conversation".into() },
            syntax: "/archive".into(),
            keywords: "archive done hide inbox".into(),
            glyph: Some(Glyph::Archive),
            brand: None,
            key: "E",
            exec: Exec::ConvAction(id.clone(), Action::Archive),
            priority: 100,
        });
        list.push(Candidate {
            group: "This conversation",
            label: if c.pinned { "Unpin conversation".into() } else { "Pin conversation".into() },
            syntax: "/pin".into(),
            keywords: "pin unpin star top".into(),
            glyph: Some(Glyph::Pin),
            brand: None,
            key: "P",
            exec: Exec::ConvAction(id.clone(), Action::Pin),
            priority: 95,
        });
        list.push(Candidate {
            group: "This conversation",
            label: if c.muted { "Unmute conversation".into() } else { "Mute conversation".into() },
            syntax: "/mute".into(),
            keywords: "mute unmute silence quiet".into(),
            glyph: Some(Glyph::Mute),
            brand: None,
            key: "M",
            exec: Exec::ConvAction(id.clone(), Action::Mute),
            priority: 90,
        });
        list.push(Candidate {
            group: "This conversation",
            label: "Mark unread".into(),
            syntax: "/unread".into(),
            keywords: "unread mark read later".into(),
            glyph: Some(Glyph::Unread),
            brand: None,
            key: "U",
            exec: Exec::ConvAction(id, Action::MarkUnread),
            priority: 85,
        });
        if ai && c.channel != Channel::Ai {
            list.push(Candidate {
                group: "This conversation",
                label: "Summarize with AI".into(),
                syntax: "/summarize".into(),
                keywords: "summarize summary ai tldr ask".into(),
                glyph: Some(Glyph::Ai),
                brand: None,
                key: "",
                exec: Exec::Summarize,
                priority: 82,
            });
        }
        if ai {
            list.push(Candidate {
                group: "This conversation",
                label: "Draft reply with AI".into(),
                syntax: "/draft".into(),
                keywords: "draft reply ai write compose".into(),
                glyph: Some(Glyph::Ai),
                brand: None,
                key: "⌘J",
                exec: Exec::AiDraft,
                priority: 80,
            });
        }
        list.push(Candidate {
            group: "This conversation",
            label: "Open in original app".into(),
            syntax: "/open".into(),
            keywords: "open external browser app original".into(),
            glyph: Some(Glyph::Open),
            brand: None,
            key: "",
            exec: Exec::OpenOriginal,
            priority: 40,
        });
    }

    if !s.undo.is_empty() {
        list.push(Candidate {
            group: "Actions",
            label: "Undo last action".into(),
            syntax: "/undo".into(),
            keywords: "undo revert back".into(),
            glyph: Some(Glyph::Back),
            brand: None,
            key: "⌘Z",
            exec: Exec::Undo,
            priority: 75,
        });
    }

    // ── Updates ─────────────────────────────────────────────────────────────────────────────
    if let Some(ver) = s.update_available() {
        list.push(Candidate {
            group: "Updates",
            label: format!("Update now to {ver}"),
            syntax: "/update now".into(),
            keywords: "update upgrade install latest version new release".into(),
            glyph: Some(Glyph::Open),
            brand: None,
            key: "",
            exec: Exec::InstallUpdate,
            priority: 110,
        });
    }
    list.push(Candidate {
        group: "Updates",
        label: "Check for updates".into(),
        syntax: "/update check".into(),
        keywords: "update version latest check release".into(),
        glyph: Some(Glyph::More),
        brand: None,
        key: "",
        exec: Exec::CheckUpdate,
        priority: 0,
    });

    // ── Core actions ────────────────────────────────────────────────────────────────────────
    list.push(Candidate {
        group: "Actions",
        label: if s.expanded_view {
            "Collapse to composer".into()
        } else {
            "Expand full inbox".into()
        },
        syntax: if s.expanded_view { "/compact".into() } else { "/expand".into() },
        keywords: "expand collapse compact thin mini full window inbox view layout".into(),
        glyph: Some(Glyph::Open),
        brand: None,
        key: "⌘E",
        exec: Exec::ToggleExpanded,
        priority: 72,
    });
    if s.unread_total() > 0 {
        list.push(Candidate {
            group: "Actions",
            label: format!("Next unread ({} unread)", s.unread_total()),
            syntax: "/next".into(),
            keywords: "next unread inbox triage open message".into(),
            glyph: Some(Glyph::Dot),
            brand: None,
            key: "",
            exec: Exec::NextUnread,
            priority: 71,
        });
    }
    list.push(Candidate {
        group: "Actions",
        label: "New message".into(),
        syntax: "/new".into(),
        keywords: "new message compose dm chat write".into(),
        glyph: Some(Glyph::Plus),
        brand: None,
        key: "⌘N",
        exec: Exec::NewMessage,
        priority: 70,
    });
    if ai {
        list.push(Candidate {
            group: "Actions",
            label: "Catch up".into(),
            syntax: "/catchup".into(),
            keywords: "catch up summary unread ai".into(),
            glyph: Some(Glyph::Ai),
            brand: None,
            key: "",
            exec: Exec::CatchUp,
            priority: 65,
        });
    }
    list.push(Candidate {
        group: "Actions",
        label: if s.hold.is_some() { "Stop holding notifications".into() } else { "Hold notifications".into() },
        syntax: "/hold".into(),
        keywords: "hold dnd do not disturb pause notifications quiet".into(),
        glyph: Some(Glyph::Hold),
        brand: None,
        key: "⌘⇧H",
        exec: Exec::ToggleHold,
        priority: 60,
    });
    list.push(Candidate {
        group: "Actions",
        label: "Search messages".into(),
        syntax: "/search".into(),
        keywords: "search find grep query".into(),
        glyph: Some(Glyph::Search),
        brand: None,
        key: "/",
        exec: Exec::Search,
        priority: 55,
    });
    list.push(Candidate {
        group: "Settings",
        label: "Open settings".into(),
        syntax: "/settings".into(),
        keywords: "settings preferences accounts config".into(),
        glyph: Some(Glyph::More),
        brand: None,
        key: "⌘,",
        exec: Exec::OpenSettings,
        priority: 50,
    });

    // ── Sign in / Connect (direct, flat, no picker dialog) ──────────────────────────────────
    type SignInSpec = (&'static str, &'static str, &'static str, Brand, Channel, Option<&'static str>);
    let sign_ins: [SignInSpec; 7] = [
        ("Sign in to Gemini Ultra", "/connect gemini", "gemini google ultra ai sign in login add account", Brand::Gemini, Channel::Ai, Some("gemini-ultra")),
        ("Sign in to Claude Projects", "/connect claude", "claude anthropic projects ai sign in login add account", Brand::Claude, Channel::Ai, Some("claude-projects")),
        ("Sign in to ChatGPT", "/connect chatgpt", "chatgpt openai ai sign in login add account", Brand::OpenAi, Channel::Ai, Some("chatgpt-web")),
        ("Sign in to Gmail", "/connect gmail", "gmail email mail google sign in login add account", Brand::Gmail, Channel::Email, None),
        ("Sign in to Google Messages", "/connect messages", "google messages sms text android sign in login add account", Brand::Messages, Channel::GoogleMessages, None),
        ("Sign in to Google Fi", "/connect fi", "google fi phone sms voicemail sign in login add account", Brand::Fi, Channel::GoogleFi, None),
        ("Sign in to Discord", "/connect discord", "discord chat server dm sign in login add account", Brand::Discord, Channel::Discord, None),
    ];
    for (label, syntax, keywords, brand, ch, variant) in sign_ins {
        list.push(Candidate {
            group: "Sign in",
            label: label.into(),
            syntax: syntax.into(),
            keywords: keywords.into(),
            glyph: None,
            brand: Some(brand),
            key: "",
            exec: Exec::Connect(ch, variant),
            priority: 0,
        });
    }

    // Account troubleshooting / management (flat, no submenus)
    for a in &s.accounts {
        let brand = Brand::of(a.channel, a.id.as_str());
        if matches!(a.state, AccountState::NeedsSignIn(_) | AccountState::Degraded(_)) {
            list.push(Candidate {
                group: "Accounts",
                label: format!("Sign in again: {}", a.label),
                syntax: format!("/reconnect {}", a.label.to_lowercase()),
                keywords: format!("reconnect sign in fix {} {}", a.label, a.handle),
                glyph: None,
                brand: Some(brand),
                key: "",
                exec: Exec::FixAccount(a.id.clone()),
                priority: 88,
            });
        }
        list.push(Candidate {
            group: "Accounts",
            label: format!("Remove account: {}", a.label),
            syntax: format!("/remove {}", a.label.to_lowercase()),
            keywords: format!("remove delete disconnect sign out {} {}", a.label, a.handle),
            glyph: None,
            brand: Some(brand),
            key: "",
            exec: Exec::RemoveAccount(a.id.clone()),
            priority: 0,
        });
    }

    // ── Navigation / Scopes ─────────────────────────────────────────────────────────────────
    type ScopeSpec = (&'static str, &'static str, &'static str, Option<Glyph>, Option<Brand>, &'static str, Scope);
    let scopes: [ScopeSpec; 8] = [
        ("Go to Inbox", "/go inbox", "inbox all home", Some(Glyph::Inbox), None, "⌘1", Scope::Inbox),
        ("Go to Unread", "/go unread", "unread new filter", Some(Glyph::Dot), None, "⌘2", Scope::Unread),
        ("Go to Messages", "/go messages", "messages sms text", None, Some(Brand::Messages), "⌘3", Scope::Channel(Channel::GoogleMessages)),
        ("Go to Fi", "/go fi", "fi voicemail", None, Some(Brand::Fi), "⌘4", Scope::Channel(Channel::GoogleFi)),
        ("Go to Discord", "/go discord", "discord servers", None, Some(Brand::Discord), "⌘5", Scope::Channel(Channel::Discord)),
        ("Go to Email", "/go email", "email gmail mail", None, Some(Brand::Gmail), "⌘6", Scope::Channel(Channel::Email)),
        ("Go to AI", "/go ai", "ai claude chatgpt gemini", None, Some(Brand::Ai), "⌘7", Scope::Channel(Channel::Ai)),
        ("Go to Archived", "/go archived", "archived done history", Some(Glyph::Archive), None, "⌘8", Scope::Archived),
    ];
    for (label, syntax, keywords, glyph, brand, key, scope) in scopes {
        list.push(Candidate {
            group: "Go to",
            label: label.into(),
            syntax: syntax.into(),
            keywords: format!("go view filter {keywords}"),
            glyph,
            brand,
            key,
            exec: Exec::SetScope(scope),
            priority: 0,
        });
    }

    // ── Direct Settings commands (no dialog required) ───────────────────────────────────────
    let themes: [(&str, &str, ThemePref); 3] = [
        ("Theme: System", "/theme system", ThemePref::System),
        ("Theme: Light", "/theme light", ThemePref::Light),
        ("Theme: Dark", "/theme dark", ThemePref::Dark),
    ];
    for (label, syntax, pref) in themes {
        list.push(Candidate {
            group: "Settings",
            label: if s.theme == pref { format!("{label} (active)") } else { label.into() },
            syntax: syntax.into(),
            keywords: format!("appearance color mode {label}"),
            glyph: Some(Glyph::More),
            brand: None,
            key: "",
            exec: Exec::SetTheme(pref),
            priority: 0,
        });
    }

    let notifies: [(&str, &str, u8); 3] = [
        ("Notify: People only", "/notify people", 0),
        ("Notify: Mentions and people", "/notify mentions", 1),
        ("Notify: Nothing", "/notify nothing", 2),
    ];
    for (label, syntax, val) in notifies {
        list.push(Candidate {
            group: "Settings",
            label: if s.prefs.notify == val { format!("{label} (active)") } else { label.into() },
            syntax: syntax.into(),
            keywords: format!("notifications alerts {label}"),
            glyph: Some(Glyph::Hold),
            brand: None,
            key: "",
            exec: Exec::SetNotify(val),
            priority: 0,
        });
    }

    list.push(Candidate {
        group: "Settings",
        label: if s.prefs.run_in_background {
            "Disable run in background & top bar".into()
        } else {
            "Enable run in background & top bar".into()
        },
        syntax: "/background".into(),
        keywords: "background topbar top bar menu bar tray keep running".into(),
        glyph: Some(Glyph::More),
        brand: None,
        key: "",
        exec: Exec::ToggleRunInBackground,
        priority: 0,
    });
    list.push(Candidate {
        group: "Settings",
        label: if s.prefs.open_at_login {
            "Disable open at login".into()
        } else {
            "Enable open at login".into()
        },
        syntax: "/login".into(),
        keywords: "open at login startup launch boot".into(),
        glyph: Some(Glyph::More),
        brand: None,
        key: "",
        exec: Exec::ToggleOpenAtLogin,
        priority: 0,
    });
    list.push(Candidate {
        group: "Settings",
        label: if s.prefs.show_text {
            "Hide message text in notifications".into()
        } else {
            "Show message text in notifications".into()
        },
        syntax: "/notify preview".into(),
        keywords: "show message text preview notifications privacy".into(),
        glyph: Some(Glyph::More),
        brand: None,
        key: "",
        exec: Exec::ToggleShowText,
        priority: 0,
    });
    list.push(Candidate {
        group: "Settings",
        label: if s.prefs.catch_up {
            "Disable catch up on launch".into()
        } else {
            "Enable catch up on launch".into()
        },
        syntax: "/ai catchup".into(),
        keywords: "catch up on launch ai startup".into(),
        glyph: Some(Glyph::Ai),
        brand: None,
        key: "",
        exec: Exec::ToggleCatchUp,
        priority: 0,
    });

    list
}

/// Runs the selected command directly against `State`.
pub fn execute(s: &mut State, exec: Exec, tx: &mut Tx) {
    s.close_commands();
    match exec {
        Exec::Open(id) => {
            s.open(id, tx);
            tx.focus("composer", false);
        }
        Exec::NewMessage => s.open_palette(true, tx),
        Exec::ConvAction(id, action) => s.act(&id, action, tx),
        Exec::Summarize => s.summarize(tx),
        Exec::AiDraft => s.ai_draft(tx),
        Exec::OpenOriginal => s.open_original(tx),
        Exec::Undo => s.undo(tx),
        Exec::Connect(ch, variant) => s.begin_login(ch, variant, tx),
        Exec::ConnectKey(key) => {
            s.key_field.replace_text(&key);
            s.submit_key(tx);
        }
        Exec::FixAccount(id) => {
            if let Some(a) = s.account(&id).cloned() {
                if matches!(a.state, AccountState::NeedsSignIn(_)) {
                    s.sign_in(a.channel, tx);
                } else {
                    s.notice_action(id.as_str(), tx);
                }
            }
        }
        Exec::RemoveAccount(id) => s.remove_account(&id),
        Exec::SetScope(scope) => s.set_scope(scope, tx),
        Exec::Search => s.open_search(tx),
        Exec::OpenSettings => s.open_settings(),
        Exec::SetTheme(pref) => s.theme = pref,
        Exec::SetNotify(n) => {
            s.prefs.notify = n;
            s.save_prefs();
        }
        Exec::ToggleShowText => {
            s.prefs.show_text = !s.prefs.show_text;
            s.save_prefs();
        }
        Exec::ToggleCatchUp => {
            s.prefs.catch_up = !s.prefs.catch_up;
            s.save_prefs();
        }
        Exec::ToggleOpenAtLogin => {
            s.prefs.open_at_login = !s.prefs.open_at_login;
            s.save_prefs();
        }
        Exec::ToggleRunInBackground => s.toggle_run_in_background(),
        Exec::ToggleExpanded => s.toggle_expanded(tx),
        Exec::NextUnread => s.open_next_unread(tx),
        Exec::ToggleHold => s.toggle_hold(),
        Exec::CatchUp => s.catch_up(tx),
        Exec::CheckUpdate => s.refresh_latest_version(),
        Exec::InstallUpdate => s.install_update(),
    }
}

/// Scores a candidate against the normalized query & whitespace-separated tokens.
fn score_candidate(c: &Candidate, full_q: &str, tokens: &[&str]) -> Option<i32> {
    let label = c.label.to_lowercase();
    let syntax = c.syntax.trim_start_matches('/').to_lowercase();
    let hay = format!("{label} {syntax} {} {}", c.keywords.to_lowercase(), c.group.to_lowercase());

    if !tokens.iter().all(|t| token_matches(&hay, t)) {
        return None;
    }

    let mut score = 0;
    if syntax == full_q || label == full_q {
        score += 1000;
    } else if syntax.starts_with(full_q) || label.starts_with(full_q) {
        score += 500;
    } else if label.contains(full_q) || syntax.contains(full_q) {
        score += 300;
    }
    for tok in tokens {
        if label.contains(tok) {
            score += 120;
        } else if syntax.contains(tok) {
            score += 100;
        } else if c.keywords.to_lowercase().contains(tok) {
            score += 60;
        } else {
            score += 20;
        }
    }
    Some(score)
}

/// Matches `needle` against `haystack` as an exact substring, or as an ordered subsequence within
/// a single word (so abbreviations like `gmni` match `gemini`, without false positives across
/// unrelated words).
fn token_matches(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.contains(needle) {
        return true;
    }
    haystack
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| !word.is_empty() && fuzzy_contains(word, needle))
}

/// Ordered character subsequence match within a single word.
fn fuzzy_contains(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || haystack.contains(needle) {
        return true;
    }
    let mut chars = needle.chars();
    let mut want = match chars.next() {
        Some(c) => c,
        None => return true,
    };
    for h in haystack.chars() {
        if h == want {
            match chars.next() {
                Some(next) => want = next,
                None => return true,
            }
        }
    }
    false
}
