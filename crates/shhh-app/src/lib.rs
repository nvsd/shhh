//! Shhh's window: one list of conversations from every channel, the open conversation, and the
//! overlays (palette, settings, connect). Built from the design canvas's 13 shared components
//! in `ui::comp`; the screens are in `ui::screens`.
//!
//! `cargo run -p shhh-app` opens the window on your real accounts (the backend in `live`).
//! `cargo run -p shhh-app -- --demo` opens it on the canvas's sample inbox instead.
//! `cargo run -p shhh-app -- --snap target/shhh.png --scene email --theme dark` renders the
//! sample inbox headless; `--list-scenes` names the scenes.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use rune::{AppSpec, Key, KeyEvent, TextEdit, Tx};
use shhh_core::{AccountId, AccountState, Channel, MessageStatus, ThreadId, ThreadKind, now_unix};

pub mod backend;
pub mod connectors;
pub mod discord_md;
pub mod live;
pub mod logs;
pub mod mcp;
pub mod menus;
pub mod mini;
pub mod model;
pub mod ops;
pub mod plain;
pub mod presence;
pub mod sample;
pub mod sandbox;
pub mod rank;
pub mod single;
pub mod ui;
pub mod updater;
pub use shhh_sync::web_window;

/// A command surfaced in the flat command prompt (`⌘K` and `/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slash {
    Summarize,
    Draft,
    CatchUp,
    Hold,
    Archive,
    Pin,
    Mute,
    MarkUnread,
    OpenOriginal,
    Undo,
    Scope(Scope),
    Search,
    New,
    Chat(AccountId),
    Theme(ThemePref),
    Notify(u8),
    ToggleShowText,
    ToggleCatchUp,
    ToggleOpenAtLogin,
    Connect(Channel, Option<&'static str>),
    FixAccount(AccountId),
    RemoveAccount(AccountId),
    Settings,
}

/// One row of the flat command prompt.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashItem {
    pub id: String,
    pub label: String,
    pub sub: String,
    pub key: &'static str,
    pub glyph: Option<ui::icons::Glyph>,
    pub brand: Option<ui::icons::Brand>,
    pub cmd: Slash,
}

use model::{AccountView, Action, Convo, Hit, Msg, Scope, Undo};

/// Below this width the window shows one region at a time, with a back control.
pub const NARROW: f32 = 900.0;
/// The list column's width.
pub const LIST_W: f32 = 344.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// What sits over the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Overlay {
    Palette { new: bool },
    Settings,
    Connect(Connect),
    /// "Remove work mail?"
    Remove(AccountId),
    /// Full-size image preview lightbox.
    Media { remote: String, name: String, size: u64 },
}

/// The steps of adding an account, one card each.
#[derive(Clone, Debug, PartialEq)]
pub enum Connect {
    /// "Add an account": the channel list.
    Pick,
    /// "Waiting for …": finish in the browser.
    Waiting { who: String },
    /// "Before you connect Discord".
    DiscordRisk,
    /// "Scan with Discord" (or Google Messages pairing).
    Qr { data: String, channel: Channel },
    /// "Tap this on your phone".
    Emoji { emoji: String },
    /// "Connect AI": sign in, or paste an API key.
    Key { label: String, hint: String },
    /// "Sign-in didn't finish".
    Failed { reason: String },
    /// "Connected": what was just added, and what happens next.
    Done { what: Vec<String>, texts: bool, mail: bool },
}

/// The "Connected" sheet for what a round of sign-ins added.
pub fn connected_sheet(done: &[Channel]) -> Connect {
    let mut what: Vec<String> = Vec::new();
    for c in done {
        let name = if *c == Channel::Email { "Gmail".to_owned() } else { c.name().to_owned() };
        if !what.contains(&name) {
            what.push(name);
        }
    }
    Connect::Done {
        what,
        texts: done.iter().any(|c| matches!(c, Channel::GoogleMessages | Channel::GoogleFi)),
        mail: done.contains(&Channel::Email),
    }
}

/// The "Connect AI" card's key field: any provider's key, told apart by its prefix.
pub fn ai_key() -> Connect {
    Connect::Key { label: "API key".into(), hint: "Claude, OpenAI or Gemini key".into() }
}

/// Which AI a pasted API key belongs to, by its prefix: (account key, name to show).
pub fn key_provider(key: &str) -> Option<(&'static str, &'static str)> {
    let key = key.trim();
    if key.starts_with("sk-ant-") {
        Some(("claude", "Claude"))
    } else if key.starts_with("sk-") {
        Some(("openai", "OpenAI"))
    } else if key.starts_with("AIza") {
        Some(("gemini", "Gemini"))
    } else {
        None
    }
}

/// The AI summary block at the top of a conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Summary {
    /// First use: what it sends, and to whom. Nothing is sent until the person agrees.
    Consent,
    Loading,
    Ready(String),
    Failed(String),
}

/// Settings that only change how this window behaves.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// 0: people only, 1: mentions and people, 2: nothing.
    pub notify: u8,
    pub show_text: bool,
    pub catch_up: bool,
    pub open_at_login: bool,
    /// Accounts never sent to AI.
    pub private: BTreeSet<AccountId>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { notify: 1, show_text: true, catch_up: false, open_at_login: true, private: BTreeSet::new() }
    }
}

pub struct State {
    pub now: u64,
    pub accounts: Vec<AccountView>,
    /// Accounts seen live in this run: only those can be "reconnecting".
    pub was_live: BTreeSet<shhh_core::AccountId>,
    pub convos: Vec<Convo>,
    /// Messages of conversations opened so far (all of them, in the sample inbox).
    pub messages: BTreeMap<ThreadId, Vec<Msg>>,
    pub selected: Option<ThreadId>,
    /// The selected conversation once it counts as read: opened on purpose, or looked at for a
    /// moment. Passing over a row with J/K, or landing on one after archiving, doesn't count.
    pub read_here: Option<ThreadId>,
    /// The first message that came in since you last looked: the "New" marker goes above it.
    pub fresh_from: Option<String>,
    /// Discord messages whose spoilers were pressed open.
    pub spoilers: std::collections::HashSet<String>,
    /// Folded things unfolded by a press: tool runs ("g/id"), a tool's output ("o/id") and all
    /// of it ("f/id").
    pub unfolded: BTreeSet<String>,
    pub scope: Scope,
    pub scope_open: bool,
    pub searching: bool,
    pub search: TextEdit,
    pub hits: Vec<Hit>,
    pub draft: TextEdit,
    pub draft_ai: bool,
    /// The highlighted row of the `/` command list.
    pub slash_sel: usize,
    /// The email reply's From, To, Cc, Bcc and Subject are unfolded.
    pub email_open: bool,
    /// Emails whose quoted history is unfolded, by message id.
    pub quotes_open: BTreeSet<String>,
    pub overlay: Option<Overlay>,
    pub palette: TextEdit,
    pub palette_sel: usize,
    pub key_field: TextEdit,
    /// The key sheet is answering a sign-in that asked for it, not starting an AI one.
    pub key_answers_login: bool,
    pub theme: ThemePref,
    /// Notifications are held: the hold bar's words.
    pub hold: Option<String>,
    pub dismissed: BTreeSet<String>,
    pub undo: Vec<Undo>,
    pub summary: Option<(ThreadId, Summary)>,
    /// The person agreed to send conversations to their AI provider.
    pub ai_ok: bool,
    /// The answer to "Catch up", shown at the top of the list.
    pub catch_up: Option<String>,
    /// A one-line problem: sending, signing in.
    pub error: Option<String>,
    /// Narrow windows: the conversation is showing instead of the list.
    pub narrow_conv: bool,
    pub prefs: Prefs,
    /// The settings row whose options are open.
    pub expanded: Option<AccountId>,
    /// The backend, on a real run. `None` is the sample inbox.
    pub live: Option<live::Bridge>,
    /// Still waiting for the first data from the backend.
    pub loading: bool,
    /// Photos and video thumbnails shown inline, by attachment remote id (`None`: asked for, or couldn't load).
    pub images: BTreeMap<String, Option<rune::image::Image>>,
    /// Raw bytes for inline images so opening the lightbox can decode at full size.
    pub raw_images: BTreeMap<String, Vec<u8>>,
    /// Full-size image currently shown in `Overlay::Media`.
    pub lightbox_image: Option<rune::image::Image>,
    /// Files attached to the composer draft waiting to be sent.
    pub pending_files: Vec<shhh_core::connector::OutgoingAttachment>,
    pub image_cache: Option<rune::ImageCache>,
    /// What ran from `/` and the palette, and when: ranks them next time.
    pub usage: rank::Usage,
}

impl State {
    fn empty(now: u64) -> State {
        State {
            now,
            accounts: Vec::new(),
            convos: Vec::new(),
            messages: BTreeMap::new(),
            was_live: BTreeSet::new(),
            selected: None,
            read_here: None,
            fresh_from: None,
            spoilers: Default::default(),
            unfolded: BTreeSet::new(),
            scope: Scope::Inbox,
            scope_open: false,
            searching: false,
            search: TextEdit::default(),
            hits: Vec::new(),
            draft: TextEdit::default(),
            draft_ai: false,
            slash_sel: 0,
            email_open: false,
            quotes_open: BTreeSet::new(),
            overlay: None,
            palette: TextEdit::default(),
            palette_sel: 0,
            key_field: TextEdit::default(),
            key_answers_login: false,
            theme: ThemePref::System,
            hold: None,
            dismissed: BTreeSet::new(),
            undo: Vec::new(),
            summary: None,
            ai_ok: false,
            catch_up: None,
            error: None,
            narrow_conv: false,
            prefs: Prefs::default(),
            expanded: None,
            live: None,
            loading: false,
            images: BTreeMap::new(),
            raw_images: BTreeMap::new(),
            lightbox_image: None,
            pending_files: Vec::new(),
            image_cache: None,
            usage: rank::Usage::default(),
        }
    }

    /// The canvas's sample inbox, timed relative to `now`, with Jordan open.
    pub fn sample(now: u64) -> State {
        let mut s = State::empty(now);
        s.accounts = sample::accounts();
        s.convos = sample::convos(now);
        for c in &s.convos {
            let remote = c.id.split().map(|(_, r)| r.to_owned()).unwrap_or_default();
            s.messages.insert(c.id.clone(), sample::messages(&remote, now));
        }
        s.refresh_failed();
        if let Some(id) = s.convos.first().map(|c| c.id.clone()) {
            s.select(id);
        }
        s
    }

    /// A real run: everything comes from the backend as it starts.
    pub fn live(bridge: live::Bridge) -> State {
        let mut s = State::empty(now_unix());
        s.live = Some(bridge);
        s.usage = rank::Usage::load(backend::data_dir().join("commands.json"));
        s.loading = true;
        s
    }

    fn cmd(&self, c: live::Cmd) {
        if let Some(b) = &self.live {
            b.send(c);
        }
    }

    // ---- reading ---------------------------------------------------------------------------

    /// Count of conversations needing your attention (unread human threads + Waiting agent sessions).
    pub fn needs_you_count(&self) -> u32 {
        self.convos.iter().filter(|c| c.needs_you()).count() as u32
    }

    /// Active projects across all AI coding agents and Claude Projects:
    /// `(project_name, total_threads, waiting_threads)`, sorted by most recently active.
    pub fn projects(&self) -> Vec<(String, u32, u32)> {
        let mut by_key: BTreeMap<String, (String, u32, u32, u64)> = BTreeMap::new();
        for c in &self.convos {
            if c.archived {
                continue;
            }
            let Some(proj) = c.project() else { continue };
            let key = proj.to_ascii_lowercase();
            let entry = by_key.entry(key).or_insert_with(|| (proj.to_owned(), 0, 0, 0));
            entry.1 += 1;
            if c.agent == Some(model::Activity::Waiting) || c.unread > 0 {
                entry.2 += 1;
            }
            entry.3 = entry.3.max(c.last_activity);
        }
        let mut out: Vec<(String, u32, u32, u64)> = by_key.into_values().collect();
        out.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.1.cmp(&a.1)));
        out.into_iter().take(12).map(|(name, total, wait, _)| (name, total, wait)).collect()
    }

    /// The conversations the list shows: pinned first, then newest.
    pub fn visible(&self) -> Vec<&Convo> {
        let mut v: Vec<&Convo> = self.convos.iter().filter(|c| self.scope.admits(c)).collect();
        v.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_activity.cmp(&a.last_activity)));
        v
    }

    pub fn current(&self) -> Option<&Convo> {
        self.selected.as_ref().and_then(|id| self.convo(id))
    }

    pub fn convo(&self, id: &ThreadId) -> Option<&Convo> {
        self.convos.iter().find(|c| &c.id == id)
    }

    fn convo_mut(&mut self, id: &ThreadId) -> Option<&mut Convo> {
        self.convos.iter_mut().find(|c| &c.id == id)
    }

    pub fn account(&self, id: &AccountId) -> Option<&AccountView> {
        self.accounts.iter().find(|a| &a.id == id)
    }

    /// An account's label where its channel has more than one account ("work"), else empty.
    pub fn account_label(&self, id: &AccountId) -> String {
        let Some(a) = self.account(id) else { return String::new() };
        // AI rows carry the provider's logo, which already says which account it is.
        let several = a.channel != Channel::Ai && self.accounts.iter().filter(|x| x.channel == a.channel).count() > 1;
        if several { a.label.clone() } else { String::new() }
    }

    pub fn unread_total(&self) -> u32 {
        self.convos.iter().filter(|c| c.in_inbox() && !c.muted).map(|c| c.unread.min(99)).sum()
    }

    pub fn has_ai(&self) -> bool {
        self.accounts.iter().any(|a| a.channel == Channel::Ai)
    }

    /// An AI that can write: a Claude, OpenAI or Gemini account. Read-only AI accounts
    /// (Claude Code, Codex, ChatGPT or Gemini history) don't count.
    pub fn has_model(&self) -> bool {
        self.accounts
            .iter()
            .any(|a| a.channel == Channel::Ai && shhh_ai::providers::Provider::from_key(a.id.who()).is_some())
    }

    pub fn first_run(&self) -> bool {
        self.live.is_some() && !self.loading && self.accounts.is_empty()
    }

    // ---- opening ---------------------------------------------------------------------------

    /// Selects a conversation and marks it read (scenes and tests use it too).
    pub fn select(&mut self, id: ThreadId) {
        self.show(id, true);
    }

    /// Selects a conversation without marking it read yet: the backend marks it read once it
    /// has stayed on screen for a moment (see `live::DWELL`).
    pub fn peek(&mut self, id: ThreadId) {
        self.show(id, false);
    }

    fn show(&mut self, id: ThreadId, read: bool) {
        self.save_draft();
        let Some(c) = self.convo(&id).cloned() else { return };
        if self.selected.as_ref() != Some(&id) {
            self.fresh_from = None;
            if c.unread > 0 {
                let msgs = self.messages.get(&id).map(Vec::as_slice).unwrap_or(&[]);
                let n = (c.unread as usize).min(msgs.len());
                self.fresh_from = msgs.len().checked_sub(n).and_then(|i| msgs.get(i)).map(|m| m.id.clone());
            }
            self.draft.replace_text(c.draft.as_deref().unwrap_or(""));
            self.draft_ai = false;
            self.email_open = false;
        }
        let already = self.read_here.as_ref() == Some(&id);
        if read || already {
            if let Some(c) = self.convo_mut(&id) {
                c.unread = 0;
            }
            self.read_here = Some(id.clone());
        } else {
            self.read_here = None;
        }
        self.selected = Some(id.clone());
        self.error = None;
        if !matches!(&self.summary, Some((t, _)) if t == &id) {
            self.summary = None;
        }
        self.cmd(live::Cmd::Open(id, read && !already));
    }

    pub fn open(&mut self, id: ThreadId, tx: &mut Tx) {
        self.select(id);
        self.narrow_conv = true;
        self.scope_open = false;
        self.scroll_conv(tx);
    }

    /// Puts a freshly shown conversation at its start: an email at the top, so it reads from
    /// the greeting rather than the footer; a chat at its latest message.
    fn scroll_conv(&self, tx: &mut Tx) {
        if self.current().is_some_and(|c| c.is_email()) {
            tx.scroll_to_y("conv/scroll", 0.0);
        } else {
            tx.scroll_to_bottom_instant("conv/scroll");
        }
    }

    /// Keeps the composer's text with its conversation when you leave it.
    fn save_draft(&mut self) {
        let Some(id) = self.selected.clone() else { return };
        let text = self.draft.text.clone();
        let ai = self.draft_ai;
        let Some(c) = self.convo_mut(&id) else { return };
        let new = (!text.trim().is_empty()).then(|| text.clone());
        if c.draft != new {
            c.draft = new;
            self.cmd(live::Cmd::Draft(id, text, ai));
        }
    }

    pub fn back(&mut self) {
        self.narrow_conv = false;
    }

    /// Moves the selection one row down (`1`) or up (`-1`) the visible list.
    pub fn step(&mut self, by: i32, tx: &mut Tx) {
        let ids: Vec<ThreadId> = self.visible().iter().map(|c| c.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        let at = self.selected.as_ref().and_then(|s| ids.iter().position(|i| i == s));
        let next = match at {
            Some(i) => (i as i32 + by).clamp(0, ids.len() as i32 - 1) as usize,
            None => 0,
        };
        let id = ids[next].clone();
        self.peek(id.clone());
        tx.scroll_into_view_in("rows/scroll", format!("row/{}", id.as_str()));
        self.scroll_conv(tx);
    }

    pub fn set_scope(&mut self, scope: Scope, tx: &mut Tx) {
        self.scope = scope;
        self.scope_open = false;
        self.close_search();
        if let Some(id) = self.visible().first().map(|c| c.id.clone())
            && !self.current().is_some_and(|c| self.scope.admits(c))
        {
            self.select(id);
        }
        tx.scroll_to_y("rows/scroll", 0.0);
    }

    // ---- conversation actions ----------------------------------------------------------------

    /// Pin, mute, mark unread or archive: at once, no confirmation, undone with ⌘Z.
    pub fn act(&mut self, id: &ThreadId, action: Action, tx: &mut Tx) {
        let Some(c) = self.convo(id).cloned() else { return };
        let before = match action {
            Action::Pin => c.pinned as u32,
            Action::Mute => c.muted as u32,
            Action::MarkUnread => c.unread,
            Action::Archive => c.archived as u32,
        };
        // Archiving the open conversation moves on to the next one.
        let next = (action == Action::Archive && self.selected.as_ref() == Some(id)).then(|| {
            let v = self.visible();
            let i = v.iter().position(|x| &x.id == id).unwrap_or(0);
            v.get(i + 1).or(i.checked_sub(1).and_then(|j| v.get(j))).map(|x| x.id.clone())
        });
        self.apply(id, action, None);
        self.undo.push(Undo { thread: id.clone(), action, before });
        if let Some(next) = next {
            match next {
                Some(n) => self.peek(n),
                None => self.selected = None,
            }
            self.scroll_conv(tx);
        }
        if action == Action::MarkUnread && self.selected.as_ref() == Some(id) {
            self.save_draft();
            self.selected = None;
            self.read_here = None;
        }
    }

    /// Applies `action`, or puts back `restore` (the value before it) for undo.
    fn apply(&mut self, id: &ThreadId, action: Action, restore: Option<u32>) {
        let Some(c) = self.convo_mut(id) else { return };
        let cmd = match action {
            Action::Pin => {
                c.pinned = restore.map_or(!c.pinned, |v| v != 0);
                live::Cmd::Pin(id.clone(), c.pinned)
            }
            Action::Mute => {
                c.muted = restore.map_or(!c.muted, |v| v != 0);
                live::Cmd::Mute(id.clone(), c.muted)
            }
            Action::MarkUnread => {
                c.unread = restore.unwrap_or(c.unread.max(1));
                if c.unread == 0 { live::Cmd::Read(id.clone()) } else { live::Cmd::Unread(id.clone()) }
            }
            Action::Archive => {
                c.archived = restore.map_or(!c.archived, |v| v != 0);
                live::Cmd::Archive(id.clone(), c.archived)
            }
        };
        self.cmd(cmd);
    }

    pub fn undo(&mut self, tx: &mut Tx) {
        if let Some(u) = self.undo.pop() {
            self.apply(&u.thread, u.action, Some(u.before));
            if u.action == Action::Archive {
                self.open(u.thread, tx);
            }
        }
    }

    pub fn send(&mut self, tx: &mut Tx) {
        if self.slash_query().is_some() {
            let items = self.slash_items();
            if !items.is_empty() {
                let cmd = items[self.slash_sel.min(items.len() - 1)].cmd.clone();
                self.run_slash(cmd, tx);
                return;
            }
        }
        let Some(id) = self.selected.clone() else { return };
        let body = self.draft.text.trim().to_owned();
        let attachments = std::mem::take(&mut self.pending_files);
        if body.is_empty() && attachments.is_empty() {
            return;
        }
        self.now = self.now.max(now_unix());
        if self.live.is_some() {
            self.cmd(live::Cmd::Send(id.clone(), body.clone(), attachments.clone()));
        }
        let now = self.now;
        let msgs = self.messages.entry(id.clone()).or_default();
        let mut m = Msg::text(&format!("local-{}-{}", now, msgs.len()), "You", true, now, &body);
        m.files = attachments
            .iter()
            .map(|a| {
                let kind = model::MediaKind::detect(&a.mime, &a.name);
                let size = std::fs::metadata(&a.path).map(|md| md.len()).unwrap_or(0);
                model::File {
                    name: a.name.clone(),
                    size,
                    mime: a.mime.clone(),
                    kind,
                    image: kind == model::MediaKind::Image,
                    remote: format!("file:{}", a.path),
                }
            })
            .collect();
        m.status = if self.live.is_some() { MessageStatus::Pending } else { MessageStatus::Sent };
        msgs.push(m);
        let preview = if !body.is_empty() {
            body
        } else {
            attachments.first().map(|a| a.name.clone()).unwrap_or_default()
        };
        if let Some(c) = self.convo_mut(&id) {
            c.preview = preview;
            c.preview_from_me = true;
            c.last_activity = now;
            c.draft = None;
            c.archived = false;
        }
        self.draft.clear();
        self.draft_ai = false;
        self.fresh_from = None;
        self.cmd(live::Cmd::Draft(id, String::new(), false));
        tx.scroll_to_bottom("conv/scroll");
    }

    pub fn retry(&mut self, local: &str, _tx: &mut Tx) {
        for msgs in self.messages.values_mut() {
            for m in msgs.iter_mut().filter(|m| m.local_id.as_deref() == Some(local)) {
                m.status = if self.live.is_some() { MessageStatus::Pending } else { MessageStatus::Sent };
            }
        }
        self.refresh_failed();
        self.cmd(live::Cmd::Retry(local.to_owned()));
    }

    pub fn discard(&mut self, local: &str, _tx: &mut Tx) {
        for msgs in self.messages.values_mut() {
            msgs.retain(|m| m.local_id.as_deref() != Some(local));
        }
        self.refresh_failed();
        self.cmd(live::Cmd::Discard(local.to_owned()));
    }

    fn refresh_failed(&mut self) {
        for c in &mut self.convos {
            if let Some(m) = self.messages.get(&c.id) {
                c.failed = m.iter().any(Msg::failed);
            }
        }
    }

    /// "Open in original app": the web version of the channel.
    pub fn open_original(&mut self, tx: &mut Tx) {
        let url = match self.current().map(|c| c.channel) {
            Some(Channel::Discord) => "https://discord.com/channels/@me",
            Some(Channel::Email) => "https://mail.google.com/",
            Some(Channel::GoogleMessages | Channel::GoogleFi) => "https://messages.google.com/web",
            _ => return,
        };
        let _ = tx.open_url(url);
    }

    // ---- AI --------------------------------------------------------------------------------

    /// Ask AI in the header: a summary of this conversation, after a one-time consent.
    pub fn summarize(&mut self, _tx: &mut Tx) {
        let Some(id) = self.selected.clone() else { return };
        if !self.ai_ok {
            self.summary = Some((id, Summary::Consent));
            return;
        }
        if self.live.is_some() {
            self.summary = Some((id.clone(), Summary::Loading));
            self.cmd(live::Cmd::Summarize(id));
        } else {
            let text = sample::summary(&id);
            self.summary = Some((id, Summary::Ready(text)));
        }
    }

    pub fn consent(&mut self, tx: &mut Tx) {
        self.ai_ok = true;
        self.summarize(tx);
    }

    /// ⌘J: AI writes a reply into the composer, in amber, for you to edit or send.
    pub fn ai_draft(&mut self, tx: &mut Tx) {
        let Some(id) = self.selected.clone() else { return };
        if self.live.is_some() && !self.has_model() {
            self.pick(Channel::Ai, tx);
            return;
        }
        if self.live.is_some() {
            self.cmd(live::Cmd::AiDraft(id));
        } else {
            self.draft.replace_text(sample::ai_draft(&id));
            self.draft_ai = true;
        }
        tx.focus("composer", false);
    }

    /// "Catch up": what came in, in a few lines from AI.
    /// Without an AI it opens "Connect AI" and leaves the list and read state alone. With one it
    /// shows Unread but opens nothing, so nothing is marked read behind the person's back.
    pub fn catch_up(&mut self, tx: &mut Tx) {
        if self.live.is_some() && !self.has_model() {
            self.pick(Channel::Ai, tx);
            return;
        }
        self.scope = Scope::Unread;
        self.scope_open = false;
        self.close_search();
        tx.scroll_to_y("rows/scroll", 0.0);
        if self.live.is_some() {
            self.catch_up = Some("Catching up.".into());
            self.cmd(live::Cmd::CatchUp);
        } else {
            self.catch_up = Some(sample::catch_up().into());
        }
    }

    // ---- search ----------------------------------------------------------------------------

    pub fn open_search(&mut self, tx: &mut Tx) {
        self.searching = true;
        self.scope_open = false;
        tx.focus("search", false);
    }

    pub fn close_search(&mut self) {
        self.searching = false;
        self.search.clear();
        self.hits.clear();
    }

    pub fn search_changed(&mut self, _tx: &mut Tx) {
        let q = self.search.text.trim().to_owned();
        if q.is_empty() {
            self.hits.clear();
            return;
        }
        if self.live.is_some() {
            self.cmd(live::Cmd::Search(q));
            return;
        }
        let mut hits: Vec<Hit> = self
            .messages
            .iter()
            .filter_map(|(id, msgs)| msgs.iter().rev().find_map(|m| Hit::find(id, m, &q)))
            .collect();
        hits.sort_by_key(|h| std::cmp::Reverse(h.at));
        self.hits = hits;
    }

    /// Conversations whose name or subtitle matches the search.
    pub fn name_matches(&self, q: &str) -> Vec<&Convo> {
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut v: Vec<&Convo> = self
            .convos
            .iter()
            .filter(|c| c.title.to_lowercase().contains(&q) || c.subtitle.to_lowercase().contains(&q))
            .collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        v
    }

    // ---- notices ---------------------------------------------------------------------------

    pub fn notice_action(&mut self, key: &str, tx: &mut Tx) {
        match key {
            "attention" => self.overlay = Some(Overlay::Settings),
            "offer" => self.connect(tx),
            "offline" | "catchup" => {}
            k => {
                if let Some(a) = self.accounts.iter().find(|a| a.id.as_str() == k).cloned() {
                    match a.state {
                        AccountState::NeedsSignIn(_) => self.sign_in_account(&a.id, tx),
                        _ if a.channel == Channel::Discord => {
                            let _ = tx.open_url("https://discord.com/app");
                        }
                        _ => self.cmd(live::Cmd::Restart(a.id.clone())),
                    }
                }
            }
        }
    }

    pub fn dismiss_notice(&mut self, key: &str) {
        if key == "catchup" {
            self.catch_up = None;
        } else {
            self.dismissed.insert(key.to_owned());
        }
    }

    /// The fix for the open conversation's account: sign in again.
    pub fn fix_account(&mut self, tx: &mut Tx) {
        if let Some(id) = self.current().map(|c| c.account.clone()) {
            self.sign_in_account(&id, tx);
        }
    }

    // ---- starting conversations -------------------------------------------------------------

    /// A new conversation with `to` (an email address, a phone number) from `account`.
    pub fn start_conversation(&mut self, account: AccountId, to: String, tx: &mut Tx) {
        self.overlay = None;
        if self.live.is_some() {
            self.cmd(live::Cmd::Compose(account, vec![to]));
            return;
        }
        let Some(channel) = self.account(&account).map(|a| a.channel) else { return };
        let kind = if channel == Channel::Email { ThreadKind::EmailThread } else { ThreadKind::Direct };
        let id = ThreadId::scoped(&account, &shhh_core::new_thread_id());
        self.convos.push(Convo::started(id.clone(), account, channel, kind, &to, self.now));
        self.started(id, tx);
    }

    /// A new chat with the assistant behind `account`, asking `text` right away when given.
    pub fn new_chat(&mut self, account: AccountId, text: String, tx: &mut Tx) {
        self.overlay = None;
        if self.live.is_some() {
            self.cmd(live::Cmd::NewChat(account, text));
            return;
        }
        let id = ThreadId::scoped(&account, &shhh_core::local_id());
        self.convos.push(Convo::started(id.clone(), account, Channel::Ai, ThreadKind::AiChat, "New chat", self.now));
        self.started(id, tx);
        if !text.trim().is_empty() {
            self.draft.replace_text(text.trim());
            self.send(tx);
        }
    }

    /// Opens a conversation that was just started, ready to write in.
    fn started(&mut self, id: ThreadId, tx: &mut Tx) {
        self.scope = Scope::Inbox;
        self.open(id, tx);
        tx.focus("composer", false);
    }

    // ---- overlays --------------------------------------------------------------------------

    pub fn open_palette(&mut self, new: bool, tx: &mut Tx) {
        self.overlay = Some(Overlay::Palette { new });
        self.palette.clear();
        self.palette_sel = 0;
        self.scope_open = false;
        tx.focus("palette/input", false);
    }

    pub fn close_overlay(&mut self, tx: &mut Tx) {
        if let Some(Overlay::Connect(_)) = &self.overlay {
            self.cmd(live::Cmd::CancelLogin);
        }
        self.key_answers_login = false;
        self.lightbox_image = None;
        self.overlay = None;
        if self.selected.is_some() {
            tx.focus("composer", false);
        }
    }

    /// Opens the native file picker to attach images, videos, or files to the draft.
    pub fn pick_files(&mut self) {
        self.cmd(live::Cmd::PickFiles);
    }

    /// Removes one pending attachment from the composer strip.
    pub fn remove_pending_file(&mut self, index: usize) {
        if index < self.pending_files.len() {
            self.pending_files.remove(index);
        }
    }

    /// Opens an image attachment in the full-size lightbox overlay.
    pub fn open_media(&mut self, remote: String, name: String, size: u64) {
        let full = match (self.raw_images.get(&remote), &self.image_cache) {
            (Some(bytes), Some(cache)) => {
                Some(cache.load_resized(bytes.clone(), [1200.0, 900.0], 2.0, rune::SurfaceFit::Fit))
            }
            _ => self.images.get(&remote).cloned().flatten(),
        };
        self.lightbox_image = full;
        self.overlay = Some(Overlay::Media { remote, name, size });
    }

    /// Downloads (if needed) and opens any attachment (video, audio, PDF, image) in its native macOS app.
    pub fn open_attachment(&mut self, remote: String, name: String) {
        if remote.is_empty() {
            return;
        }
        let Some(thread) = self.selected.clone() else { return };
        self.cmd(live::Cmd::OpenAttachment { thread, remote, name });
    }

    pub fn open_settings(&mut self) {
        self.overlay = Some(Overlay::Settings);
        self.scope_open = false;
    }

    /// "Add account": the channel list.
    pub fn connect(&mut self, _tx: &mut Tx) {
        self.overlay = Some(Overlay::Connect(Connect::Pick));
    }

    /// Picked a channel in the connect list (or first run).
    pub fn pick(&mut self, c: Channel, tx: &mut Tx) {
        match c {
            Channel::Email => self.begin_login(Channel::Email, None, tx),
            Channel::GoogleMessages | Channel::GoogleFi => self.begin_login(Channel::GoogleMessages, None, tx),
            Channel::Discord => self.overlay = Some(Overlay::Connect(Connect::DiscordRisk)),
            Channel::Ai => {
                self.key_answers_login = false;
                self.overlay = Some(Overlay::Connect(ai_key()));
            }
            Channel::Other => self.begin_login(Channel::Other, None, tx),
        }
    }

    /// Signs an account in again: the same flow, straight to its sign-in.
    pub fn sign_in(&mut self, c: Channel, tx: &mut Tx) {
        match c {
            Channel::Email => self.begin_login(Channel::Email, None, tx),
            Channel::GoogleMessages | Channel::GoogleFi => self.begin_login(Channel::GoogleMessages, None, tx),
            Channel::Discord => self.begin_login(Channel::Discord, None, tx),
            other => self.pick(other, tx),
        }
    }

    /// Signs one account in again using its [`connectors::ConnectorSpec`].
    pub fn sign_in_account(&mut self, id: &AccountId, tx: &mut Tx) {
        if let Some(spec) = connectors::by_account(id) {
            if spec.kind == connectors::Kind::AiApi {
                self.pick(Channel::Ai, tx);
            } else {
                self.begin_login(spec.channel, spec.variant, tx);
            }
        } else if let Some(c) = id.channel() {
            self.sign_in(c, tx);
        }
    }

    /// Starts the real sign-in. Without a backend it walks the sample through the same cards.
    pub fn begin_login(&mut self, c: Channel, variant: Option<&'static str>, _tx: &mut Tx) {
        let who = connectors::by_login(c, variant)
            .map(|s| s.waiting_who)
            .unwrap_or("the network");
        self.overlay = Some(Overlay::Connect(Connect::Waiting { who: who.into() }));
        let channel = if c == Channel::GoogleFi { Channel::GoogleMessages } else { c };
        self.cmd(live::Cmd::Login(channel, variant));
    }

    /// The "Connect" button on the API key card.
    pub fn submit_key(&mut self, tx: &mut Tx) {
        let key = self.key_field.text.trim().to_owned();
        if key.is_empty() {
            return;
        }
        if std::mem::take(&mut self.key_answers_login) {
            self.key_field.clear();
            self.overlay = Some(Overlay::Connect(Connect::Waiting { who: "Google".into() }));
            self.cmd(live::Cmd::LoginSecret(key));
            return;
        }
        // Not a key we can place: leave it in the field, where the line under it says why.
        let Some((provider, name)) = key_provider(&key) else { return };
        self.key_field.clear();
        self.overlay = Some(Overlay::Connect(Connect::Waiting { who: name.into() }));
        if self.live.is_some() {
            self.cmd(live::Cmd::LoginKey(provider, key));
        } else {
            self.close_overlay(tx);
        }
    }

    pub fn remove_account(&mut self, id: &AccountId) {
        self.accounts.retain(|a| &a.id != id);
        self.convos.retain(|c| &c.account != id);
        if self.current().is_none() {
            self.selected = None;
        }
        self.overlay = Some(Overlay::Settings);
        self.cmd(live::Cmd::Remove(id.clone()));
    }

    // ---- keys ------------------------------------------------------------------------------

    /// Ctrl+N / Ctrl+P move down and up whatever list is open (palette, `/` commands, the scope
    /// menu, any dialog's rows); with nothing open they cycle chats. Tab / Shift+Tab cycle chats
    /// too while nothing is focused (or only an empty composer is) and nothing is open.
    pub fn nav_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if let Some(by) = ctrl_np(ev) {
            if let Some(o) = &self.overlay {
                if let Overlay::Palette { new } = o {
                    let n = ui::screens::palette_len(self, *new);
                    if n > 0 {
                        self.palette_sel = wrap(self.palette_sel.min(n - 1), by, n);
                    }
                } else {
                    let scope = format!("overlay/{}", ui::screens::overlay_tag(o));
                    if by > 0 { tx.focus_next_in(scope, true) } else { tx.focus_previous_in(scope, true) }
                }
            } else if self.scope_open {
                if by > 0 { tx.focus_next_in("scope/menu", true) } else { tx.focus_previous_in("scope/menu", true) }
            } else if self.slash_query().is_some() {
                let n = self.slash_items().len();
                if n > 0 {
                    self.slash_sel = wrap(self.slash_sel.min(n - 1), by, n);
                }
            } else {
                self.cycle(by, tx);
            }
            return true;
        }
        if ev.key != Key::Tab || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || ev.mods.logo {
            return false;
        }
        let free = match tx.focused() {
            None => true,
            Some("composer") => self.draft.text.trim().is_empty(),
            _ => false,
        };
        if !free || self.overlay.is_some() || self.scope_open || self.slash_query().is_some() {
            return false;
        }
        self.cycle(if ev.mods.shift { -1 } else { 1 }, tx);
        true
    }

    /// Moves to the next (`1`) or previous (`-1`) chat in the list, wrapping at either end.
    pub fn cycle(&mut self, by: i32, tx: &mut Tx) {
        let ids: Vec<ThreadId> = self.visible().iter().map(|c| c.id.clone()).collect();
        let n = ids.len();
        if n == 0 {
            return;
        }
        let at = self.selected.as_ref().and_then(|s| ids.iter().position(|i| i == s));
        let next = match at {
            Some(i) => wrap(i, by, n),
            None if by < 0 => n - 1,
            None => 0,
        };
        let id = ids[next].clone();
        self.peek(id.clone());
        tx.scroll_into_view_in("rows/scroll", format!("row/{}", id.as_str()));
        self.scroll_conv(tx);
    }

    /// Window-wide shortcuts. Letters (J, K, E, U, P, M, R) only work outside text fields.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let typing = tx.focused().is_some_and(|k| k == "composer" || k == "search" || k == "palette/input" || k == "key");
        if ev.is_command('k') {
            if matches!(self.overlay, Some(Overlay::Palette { .. })) {
                self.close_overlay(tx);
            } else {
                self.open_palette(false, tx);
            }
            return true;
        }
        if ev.is_command('n') {
            self.open_palette(true, tx);
            return true;
        }
        if ev.is_command(',') {
            self.open_settings();
            return true;
        }
        if ev.is_command('h') && ev.mods.shift {
            self.toggle_hold();
            return true;
        }
        if ev.is_command('f') {
            self.open_search(tx);
            return true;
        }
        if ev.is_command('j') {
            self.ai_draft(tx);
            return true;
        }
        if ev.is_command('z') && !typing {
            self.undo(tx);
            return true;
        }
        if let Key::Command(c) = ev.key
            && let Some(scope) = c.to_digit(10).and_then(menus::scope_for)
        {
            self.set_scope(scope, tx);
            return true;
        }
        if ev.key == Key::Escape {
            return self.escape(tx);
        }
        if typing || self.overlay.is_some() || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
            return false;
        }
        let id = self.selected.clone();
        match &ev.key {
            Key::Down => self.step(1, tx),
            Key::Up => self.step(-1, tx),
            Key::Text(t) => match t.as_str() {
                "j" => self.step(1, tx),
                "k" => self.step(-1, tx),
                "r" => tx.focus("composer", true),
                "/" => self.open_search(tx),
                "e" | "u" | "p" | "m" => {
                    let Some(id) = id else { return false };
                    let a = match t.as_str() {
                        "e" => Action::Archive,
                        "u" => Action::MarkUnread,
                        "p" => Action::Pin,
                        _ => Action::Mute,
                    };
                    self.act(&id, a, tx);
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// Escape steps back one level: overlay, then search, then the composer, then the
    /// narrow conversation.
    pub fn escape(&mut self, tx: &mut Tx) -> bool {
        if self.overlay.is_some() {
            self.close_overlay(tx);
        } else if self.scope_open {
            self.scope_open = false;
        } else if self.searching {
            self.close_search();
        } else if self.draft_ai || self.slash_query().is_some() {
            self.draft.clear();
            self.draft_ai = false;
            self.slash_sel = 0;
        } else if tx.focused() == Some("composer") {
            tx.blur();
        } else if self.narrow_conv {
            self.narrow_conv = false;
        } else {
            return false;
        }
        true
    }

    // ---- `/` commands in the composer, as in mini mode --------------------------------------

    /// What follows `/` while the composer holds only a command being typed.
    pub fn slash_query(&self) -> Option<String> {
        let t = self.draft.text.as_str();
        (t.starts_with('/') && !t.contains(char::is_whitespace)).then(|| t[1..].to_lowercase())
    }

    /// Every command in the app as one flat ranked list, filtered by `q`.
    /// Surfaces actions from every submenu (conversation toolbar, scope/view menu, settings,
    /// and account connection sheets) directly in the prompt.
    pub fn ranked_commands(&self, q: &str) -> Vec<(f32, SlashItem)> {
        use ui::icons::{Brand, Glyph};

        let ai = self.has_ai();
        let ai_brand = self
            .accounts
            .iter()
            .find(|a| a.channel == Channel::Ai)
            .map(|a| Brand::of(Channel::Ai, a.id.as_str()));
        let current = self.current();
        let conv = current.is_some();
        let held = self.hold.is_some();
        let pinned = current.is_some_and(|c| c.pinned);
        let muted = current.is_some_and(|c| c.muted);
        let archived = current.is_some_and(|c| c.archived);

        let mut all: Vec<(f32, SlashItem)> = Vec::new();
        let mut push = |ctx: f32,
                        id: String,
                        label: String,
                        sub: String,
                        key: &'static str,
                        glyph: Option<Glyph>,
                        brand: Option<Brand>,
                        cmd: Slash| {
            all.push((ctx, SlashItem { id, label, sub, key, glyph, brand, cmd }));
        };

        // Conversation actions (previously in header / hover bar / shortcuts).
        if ai && conv {
            push(0.6, "summarize".into(), "Summarize".into(), "AI sums up this conversation".into(), "", ai_brand.is_none().then_some(Glyph::File), ai_brand, Slash::Summarize);
            push(0.6, "draft".into(), "Draft a reply".into(), "AI writes, you send".into(), "⌘J", ai_brand.is_none().then_some(Glyph::Reply), ai_brand, Slash::Draft);
        }
        if conv {
            push(
                0.55,
                "archive".into(),
                if archived { "Move to Inbox" } else { "Archive" }.into(),
                if archived { "Put this conversation back in Inbox" } else { "Put this conversation away until something new arrives" }.into(),
                "E",
                Some(Glyph::Archive),
                None,
                Slash::Archive,
            );
            push(
                0.45,
                "pin".into(),
                if pinned { "Unpin" } else { "Pin" }.into(),
                if pinned { "Remove this conversation from the top" } else { "Keep this conversation at the top" }.into(),
                "P",
                Some(Glyph::Pin),
                None,
                Slash::Pin,
            );
            push(
                0.45,
                "mute".into(),
                if muted { "Unmute" } else { "Mute" }.into(),
                if muted { "Resume notifications for this conversation" } else { "Mute notifications for this conversation" }.into(),
                "M",
                Some(Glyph::Mute),
                None,
                Slash::Mute,
            );
            push(0.45, "unread".into(), "Mark unread".into(), "Mark this conversation as unread".into(), "U", Some(Glyph::Unread), None, Slash::MarkUnread);
            push(0.35, "open-original".into(), "Open in original app".into(), "Open this conversation in its source app".into(), "", Some(Glyph::Open), None, Slash::OpenOriginal);
        }
        if !self.undo.is_empty() {
            push(0.6, "undo".into(), "Undo".into(), "Undo the last conversation action".into(), "⌘Z", Some(Glyph::Back), None, Slash::Undo);
        }

        // Everyday messaging, search & AI commands.
        push(0.35, "new".into(), "New message".into(), "Pick who it goes to".into(), "⌘N", Some(Glyph::Plus), None, Slash::New);
        push(0.35, "search".into(), "Search".into(), "Search conversations and messages".into(), "⌘F", Some(Glyph::Search), None, Slash::Search);
        push(0.35, "catchup".into(), "Catch up".into(), "AI sums up what you missed".into(), "", ai_brand.is_none().then_some(Glyph::Inbox), ai_brand, Slash::CatchUp);
        push(
            0.35,
            "hold".into(),
            if held { "Stop holding notifications" } else { "Hold notifications" }.into(),
            if held { "Notifications come through again" } else { "Hold notifications; everything still arrives" }.into(),
            "⌘⇧H",
            Some(Glyph::Hold),
            None,
            Slash::Hold,
        );

        // New AI chats (previously only in the New Message sub-palette).
        for a in self.accounts.iter().filter(|a| a.channel == Channel::Ai) {
            let Some(name) = model::chat_name(&a.id) else { continue };
            push(
                0.25,
                format!("chat:{}", a.id.as_str()),
                format!("New chat with {name}"),
                "Start a new AI conversation".into(),
                "",
                None,
                Some(Brand::of(Channel::Ai, a.id.as_str())),
                Slash::Chat(a.id.clone()),
            );
        }

        // Views / Scopes (previously in the Scope dropdown and View submenu).
        push(0.25, "scope:inbox".into(), "Show Inbox".into(), "Switch to Inbox".into(), "⌘1", Some(Glyph::Inbox), None, Slash::Scope(Scope::Inbox));
        push(0.25, "scope:needs-you".into(), "Show Needs you".into(), "Unread messages and agents waiting on you".into(), "", Some(Glyph::Alert), None, Slash::Scope(Scope::NeedsYou));
        push(0.2, "scope:unread".into(), "Show Unread".into(), "Switch to Unread".into(), "⌘2", Some(Glyph::Dot), None, Slash::Scope(Scope::Unread));
        push(0.2, "scope:people".into(), "Show People".into(), "Human conversations (Fi, Discord, Email)".into(), "", Some(Glyph::Inbox), None, Slash::Scope(Scope::People));
        for (i, ch) in model::CHANNELS.iter().enumerate() {
            let accounts: Vec<_> = self
                .accounts
                .iter()
                .filter(|a| {
                    if *ch == Channel::GoogleFi {
                        matches!(a.channel, Channel::GoogleFi | Channel::GoogleMessages)
                    } else {
                        a.channel == *ch
                    }
                })
                .collect();
            let has_convos = self.convos.iter().any(|c| {
                if *ch == Channel::GoogleFi {
                    matches!(c.channel, Channel::GoogleFi | Channel::GoogleMessages)
                } else {
                    c.channel == *ch
                }
            });
            if accounts.is_empty() && !has_convos {
                continue;
            }
            if *ch == Channel::Ai {
                for a in accounts {
                    push(
                        0.15,
                        format!("scope:{}", a.id.as_str()),
                        format!("Show {}", a.label),
                        format!("Filter list to {}", if a.handle.is_empty() { &a.label } else { &a.handle }),
                        "",
                        None,
                        Some(Brand::of(a.channel, a.id.as_str())),
                        Slash::Scope(Scope::Account(a.id.clone())),
                    );
                }
                continue;
            }
            let key: &'static str = match i {
                0 => "⌘3",
                1 => "⌘4",
                2 => "⌘5",
                _ => "",
            };
            let short = model::short(*ch);
            push(
                0.15,
                format!("scope:{}", ch.key()),
                format!("Show {short}"),
                format!("Filter list to {short}"),
                key,
                None,
                Some((*ch).into()),
                Slash::Scope(Scope::Channel(*ch)),
            );
            if accounts.len() > 1 {
                for a in accounts {
                    push(
                        0.1,
                        format!("scope:{}", a.id.as_str()),
                        format!("Show {}", a.label),
                        format!("Filter list to {}", if a.handle.is_empty() { &a.label } else { &a.handle }),
                        "",
                        None,
                        Some(Brand::of(a.channel, a.id.as_str())),
                        Slash::Scope(Scope::Account(a.id.clone())),
                    );
                }
            }
        }
        for (proj, total, waiting) in self.projects() {
            let sub = if waiting > 0 {
                format!("{total} sessions · {waiting} waiting")
            } else {
                format!("{total} sessions")
            };
            push(
                0.2,
                format!("scope:project:{}", proj.to_ascii_lowercase()),
                format!("Project: {proj}"),
                sub,
                "",
                Some(Glyph::File),
                None,
                Slash::Scope(Scope::Project(proj)),
            );
        }
        push(0.15, "scope:archived".into(), "Show Archived".into(), "Switch to Archived".into(), "⌘6", Some(Glyph::Archive), None, Slash::Scope(Scope::Archived));

        // Connect accounts, driven from the unified ConnectorSpec registry.
        for spec in connectors::prompt_specs() {
            push(
                0.1,
                format!("connect:{}", spec.id),
                format!("Connect {}", spec.name),
                spec.summary.into(),
                "",
                None,
                Some(spec.brand),
                Slash::Connect(spec.channel, spec.variant),
            );
        }
        push(0.1, "connect:ai-key".into(), "Connect AI with API key".into(), "Paste a Claude, OpenAI or Gemini API key".into(), "", Some(Glyph::Plus), None, Slash::Connect(Channel::Ai, None));

        // Per-account actions (previously unfolded inside Settings → Accounts).
        for a in &self.accounts {
            let brand = Brand::of(a.channel, a.id.as_str());
            match &a.state {
                AccountState::NeedsSignIn(_) => {
                    push(0.5, format!("fix:{}", a.id.as_str()), format!("Sign in again: {}", a.label), a.handle.clone(), "", None, Some(brand), Slash::FixAccount(a.id.clone()));
                }
                AccountState::Degraded(_) => {
                    push(0.5, format!("fix:{}", a.id.as_str()), format!("Retry {}", a.label), a.handle.clone(), "", None, Some(brand), Slash::FixAccount(a.id.clone()));
                }
                _ => {}
            }
            push(0.05, format!("remove:{}", a.id.as_str()), format!("Remove {}", a.label), format!("Disconnect {}", if a.handle.is_empty() { &a.label } else { &a.handle }), "", None, Some(brand), Slash::RemoveAccount(a.id.clone()));
        }

        // Settings & Preferences (previously inside Settings modal subsections).
        push(0.1, "theme:system".into(), "Theme: System".into(), if self.theme == ThemePref::System { "Current · Match macOS appearance" } else { "Match macOS appearance" }.into(), "", Some(Glyph::More), None, Slash::Theme(ThemePref::System));
        push(0.1, "theme:light".into(), "Theme: Light".into(), if self.theme == ThemePref::Light { "Current · Light appearance" } else { "Switch to light appearance" }.into(), "", Some(Glyph::More), None, Slash::Theme(ThemePref::Light));
        push(0.1, "theme:dark".into(), "Theme: Dark".into(), if self.theme == ThemePref::Dark { "Current · Dark appearance" } else { "Switch to dark appearance" }.into(), "", Some(Glyph::More), None, Slash::Theme(ThemePref::Dark));

        push(0.08, "notify:people".into(), "Notify: People only".into(), if self.prefs.notify == 0 { "Current · Only direct messages" } else { "Only notify for direct messages" }.into(), "", Some(Glyph::Hold), None, Slash::Notify(0));
        push(0.08, "notify:mentions".into(), "Notify: Mentions and people".into(), if self.prefs.notify == 1 { "Current · Direct messages and mentions" } else { "Notify for direct messages and mentions" }.into(), "", Some(Glyph::Hold), None, Slash::Notify(1));
        push(0.08, "notify:nothing".into(), "Notify: Nothing".into(), if self.prefs.notify == 2 { "Current · Notifications off" } else { "Turn off notifications" }.into(), "", Some(Glyph::Mute), None, Slash::Notify(2));

        push(
            0.05,
            "toggle:show-text".into(),
            if self.prefs.show_text { "Hide message text in notifications" } else { "Show message text in notifications" }.into(),
            "Notification preview".into(),
            "",
            Some(Glyph::More),
            None,
            Slash::ToggleShowText,
        );
        push(
            0.05,
            "toggle:catch-up".into(),
            if self.prefs.catch_up { "Disable catch up on launch" } else { "Enable catch up on launch" }.into(),
            "AI summary when Shhh opens".into(),
            "",
            ai_brand.is_none().then_some(Glyph::Inbox),
            ai_brand,
            Slash::ToggleCatchUp,
        );
        push(
            0.05,
            "toggle:open-at-login".into(),
            if self.prefs.open_at_login { "Don't open at login" } else { "Open at login" }.into(),
            "Launch Shhh when you log in".into(),
            "",
            Some(Glyph::More),
            None,
            Slash::ToggleOpenAtLogin,
        );
        push(0.25, "settings".into(), "Settings".into(), "Accounts and settings".into(), "⌘,", Some(Glyph::More), None, Slash::Settings);

        let now = self.now;
        let mut ranked: Vec<(f32, SlashItem)> = all
            .into_iter()
            .filter_map(|(context, it)| {
                let score = self.usage.score(&it.id, q, &[&it.label, &it.id, &it.sub], context, now)?;
                Some((score, it))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        ranked
    }

    /// The commands `/` offers here, filtered by what was typed after it.
    pub fn slash_items(&self) -> Vec<SlashItem> {
        let Some(q) = self.slash_query() else { return Vec::new() };
        self.ranked_commands(&q).into_iter().map(|(_, it)| it).collect()
    }

    /// Executes any flat command (used by both `/` and `⌘K`).
    pub fn run_command(&mut self, cmd: Slash, tx: &mut Tx) {
        match cmd {
            Slash::Summarize => self.summarize(tx),
            Slash::Draft => self.ai_draft(tx),
            Slash::CatchUp => self.catch_up(tx),
            Slash::Hold => self.toggle_hold(),
            Slash::Archive => {
                if let Some(id) = self.selected.clone() {
                    self.act(&id, Action::Archive, tx);
                }
            }
            Slash::Pin => {
                if let Some(id) = self.selected.clone() {
                    self.act(&id, Action::Pin, tx);
                }
            }
            Slash::Mute => {
                if let Some(id) = self.selected.clone() {
                    self.act(&id, Action::Mute, tx);
                }
            }
            Slash::MarkUnread => {
                if let Some(id) = self.selected.clone() {
                    self.act(&id, Action::MarkUnread, tx);
                }
            }
            Slash::OpenOriginal => self.open_original(tx),
            Slash::Undo => self.undo(tx),
            Slash::Scope(scope) => self.set_scope(scope, tx),
            Slash::Search => self.open_search(tx),
            Slash::New => self.open_palette(true, tx),
            Slash::Chat(account) => self.new_chat(account, String::new(), tx),
            Slash::Theme(pref) => self.theme = pref,
            Slash::Notify(level) => self.prefs.notify = level,
            Slash::ToggleShowText => self.prefs.show_text = !self.prefs.show_text,
            Slash::ToggleCatchUp => self.prefs.catch_up = !self.prefs.catch_up,
            Slash::ToggleOpenAtLogin => self.prefs.open_at_login = !self.prefs.open_at_login,
            Slash::Connect(Channel::Email, None) => self.begin_login(Channel::Email, None, tx),
            Slash::Connect(Channel::GoogleMessages, None) => self.begin_login(Channel::GoogleMessages, None, tx),
            Slash::Connect(Channel::Discord, None) => self.pick(Channel::Discord, tx),
            Slash::Connect(Channel::Ai, None) => self.pick(Channel::Ai, tx),
            Slash::Connect(ch, variant) => self.begin_login(ch, variant, tx),
            Slash::FixAccount(id) => {
                if matches!(self.account(&id).map(|a| &a.state), Some(AccountState::NeedsSignIn(_))) {
                    self.sign_in_account(&id, tx);
                } else {
                    self.notice_action(id.as_str(), tx);
                }
            }
            Slash::RemoveAccount(id) => self.overlay = Some(Overlay::Remove(id)),
            Slash::Settings => self.open_settings(),
        }
    }

    pub fn run_slash(&mut self, cmd: Slash, tx: &mut Tx) {
        let q = self.slash_query().unwrap_or_default();
        if let Some(it) = self.slash_items().into_iter().find(|it| it.cmd == cmd) {
            self.usage.record(&it.id, &q, now_unix());
        }
        self.draft.clear();
        self.slash_sel = 0;
        self.run_command(cmd, tx);
    }

    /// Arrows move through the `/` list, Enter or Tab runs the highlighted command.
    pub fn slash_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.slash_query().is_none() {
            return false;
        }
        let items = self.slash_items();
        match ev.key {
            Key::Down => self.slash_sel = (self.slash_sel + 1).min(items.len().saturating_sub(1)),
            Key::Up => self.slash_sel = self.slash_sel.saturating_sub(1),
            Key::Enter | Key::Tab if !items.is_empty() => {
                let cmd = items[self.slash_sel.min(items.len() - 1)].cmd.clone();
                self.run_slash(cmd, tx);
            }
            _ => return false,
        }
        true
    }

    pub fn toggle_hold(&mut self) {
        self.hold = match self.hold {
            Some(_) => None,
            None => Some("Holding notifications. Everything still arrives here.".into()),
        };
    }

    // ---- backend ---------------------------------------------------------------------------

    /// Takes in what the backend sent since the last frame.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let Some(b) = &self.live else { return false };
        let updates = b.drain();
        if updates.is_empty() {
            return false;
        }
        for u in updates {
            self.receive(u, tx);
        }
        true
    }

    fn receive(&mut self, u: live::Update, tx: &mut Tx) {
        use live::Update as U;
        match u {
            U::Data { accounts, convos } => {
                self.loading = false;
                self.now = now_unix();
                // Keep what this window changed and the backend hasn't seen yet: the open
                // conversation is read here, once it counts as read.
                let open = self.read_here.clone().filter(|r| self.selected.as_ref() == Some(r));
                self.accounts = accounts;
                for a in &self.accounts {
                    if a.state == AccountState::Live {
                        self.was_live.insert(a.id.clone());
                    }
                }
                self.convos = convos;
                if let Some(id) = &open
                    && let Some(c) = self.convo_mut(id)
                {
                    c.unread = 0;
                }
                if self.selected.is_none()
                    && let Some(id) = self.visible().first().map(|c| c.id.clone())
                {
                    self.peek(id);
                }
                if let Some(Overlay::Connect(Connect::Waiting { .. })) = &self.overlay
                    && !self.accounts.is_empty()
                {
                    // nothing: the login step closes it
                }
            }
            U::Messages { thread, msgs } => {
                // Photos and video thumbnails show inline: ask for each one's bytes once.
                for f in msgs.iter().flat_map(|m| &m.files) {
                    let wants_thumb = matches!(f.kind, model::MediaKind::Image | model::MediaKind::Video);
                    if wants_thumb && !f.remote.is_empty() && !self.images.contains_key(&f.remote) {
                        self.images.insert(f.remote.clone(), None);
                        self.cmd(live::Cmd::Fetch {
                            thread: thread.clone(),
                            remote: f.remote.clone(),
                            name: f.name.clone(),
                            video: f.kind == model::MediaKind::Video,
                        });
                    }
                }
                let first = !self.messages.contains_key(&thread);
                let at_end = self.messages.get(&thread).map(Vec::len) != Some(msgs.len());
                self.messages.insert(thread.clone(), msgs);
                self.refresh_failed();
                if at_end && self.selected.as_ref() == Some(&thread) {
                    // An email stays where you are reading it; a chat follows what comes in.
                    if !self.current().is_some_and(|c| c.is_email()) {
                        tx.scroll_to_bottom("conv/scroll");
                    } else if first {
                        tx.scroll_to_y("conv/scroll", 0.0);
                    }
                }
            }
            U::Blob { remote, bytes } => {
                if let Some(b) = &bytes {
                    if self.raw_images.len() >= 64 {
                        if let Some(oldest) = self.raw_images.keys().next().cloned() {
                            self.raw_images.remove(&oldest);
                        }
                    }
                    self.raw_images.insert(remote.clone(), b.clone());
                }
                let img = match (bytes, &self.image_cache) {
                    (Some(b), Some(cache)) => {
                        Some(cache.load_resized(b, [320.0, 360.0], 2.0, rune::SurfaceFit::Fit))
                    }
                    _ => None,
                };
                self.images.insert(remote, img);
            }
            U::PickedFiles(files) => {
                for f in files {
                    let remote = format!("file:{}", f.path);
                    let kind = model::MediaKind::detect(&f.mime, &f.name);
                    if kind == model::MediaKind::Image
                        && !self.images.contains_key(&remote)
                        && let Ok(bytes) = std::fs::read(&f.path)
                        && let Some(cache) = &self.image_cache
                    {
                        self.raw_images.insert(remote.clone(), bytes.clone());
                        let img = cache.load_resized(bytes, [320.0, 360.0], 2.0, rune::SurfaceFit::Fit);
                        self.images.insert(remote, Some(img));
                    }
                    self.pending_files.push(f);
                }
            }
            U::Read(thread) => {
                if self.selected.as_ref() == Some(&thread) {
                    self.read_here = Some(thread.clone());
                    if let Some(c) = self.convo_mut(&thread) {
                        c.unread = 0;
                    }
                }
            }
            U::Hits { query, hits } => {
                if query == self.search.text.trim() {
                    self.hits = hits;
                }
            }
            U::Login(step) => {
                use shhh_core::LoginStep as L;
                let next = match step {
                    L::OpenBrowser { url } => {
                        let _ = tx.open_url_redacted(&url);
                        Some(Connect::Waiting { who: "Google".into() })
                    }
                    L::ShowQr { data, .. } => {
                        let channel = match &self.overlay {
                            Some(Overlay::Connect(Connect::Qr { channel, .. })) => *channel,
                            _ => Channel::Discord,
                        };
                        Some(Connect::Qr { data, channel })
                    }
                    L::Confirming { who } => Some(Connect::Waiting { who }),
                    L::WebSignIn { url, local_storage, .. } => Some(Connect::Waiting {
                        who: if url.contains("chatgpt.com") {
                            "ChatGPT"
                        } else if url.contains("claude.ai") {
                            "Claude"
                        } else if url.contains("gemini.google") {
                            "Gemini"
                        } else if url.contains("messages.google") {
                            "Google Messages"
                        } else if url.contains("discord.com") {
                            // Discord clears its token from localStorage while a tab is open; once
                            // Shhh falls back to the built-in window, local_storage is cleared.
                            if local_storage.is_empty() { "Discord" } else { "your Discord tab" }
                        } else {
                            "Google"
                        }
                        .into(),
                    }),
                    L::ConfirmEmoji { emoji } => Some(Connect::Emoji { emoji }),
                    L::AskSecret { label, hint, url } => {
                        // Where to make the thing it asks for (a Google Cloud client).
                        if let Some(url) = url {
                            let _ = tx.open_url_redacted(&url);
                        }
                        self.key_answers_login = true;
                        Some(Connect::Key { label, hint })
                    }
                    L::Done(acct) => Some(connected_sheet(&[acct.channel])),
                    L::Failed { reason } => Some(Connect::Failed { reason }),
                };
                self.overlay = next.map(Overlay::Connect);
            }
            U::Summary { thread, result } => {
                self.summary = Some((thread, match result {
                    Ok(t) => Summary::Ready(t),
                    Err(e) => Summary::Failed(e),
                }));
            }
            U::Draft { thread, result } => match result {
                Ok(t) if self.selected.as_ref() == Some(&thread) => {
                    self.draft.replace_text(&t);
                    self.draft_ai = true;
                }
                Ok(_) => {}
                Err(e) => self.error = Some(e),
            },
            // No usable AI (none added, or its key is gone): ask for one rather than show the error.
            U::CatchUp(Err(e)) if e.starts_with("Add ") => {
                self.catch_up = None;
                self.pick(Channel::Ai, tx);
            }
            U::CatchUp(r) => {
                self.catch_up = Some(r.unwrap_or_else(|e| plain::plain(None, &e, plain::Context::App)))
            }
            U::Error(e) => self.error = Some(e),
            U::Show => rune_notify::bring_to_front(),
            U::Started(id) => self.started(id, tx),
            U::Moved { from, to } => {
                if let Some(m) = self.messages.remove(&from) {
                    self.messages.entry(to.clone()).or_insert(m);
                }
                if self.selected.as_ref() == Some(&from) {
                    self.selected = Some(to);
                }
            }
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State::sample(now_unix())
    }
}

fn select_remote(s: &mut State, remote: &str) {
    if let Some(id) = s.convos.iter().find(|c| c.id.split().is_some_and(|(_, r)| r == remote)).map(|c| c.id.clone()) {
        s.select(id);
    }
}

/// The window, on the sample inbox. `main` swaps in the backend for a real run.
pub fn app_spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((420.0, 480.0)),
        fonts: ui::theme::FONTS,
        families: ui::theme::FAMILIES,
        scenes: &[
            ("main", |_| {}),
            ("light", |s| s.theme = ThemePref::Light),
            ("dark", |s| s.theme = ThemePref::Dark),
            ("group", |s| select_remote(s, "family")),
            ("email", |s| select_remote(s, "priya")),
            ("email-receipt", |s| select_remote(s, "northwind")),
            ("email-digest", |s| select_remote(s, "digest")),
            ("email-quoted", |s| {
                select_remote(s, "priya");
                s.quotes_open.insert("p2".into());
            }),
            ("email-open", |s| {
                select_remote(s, "priya");
                s.email_open = true;
            }),
            ("ai", |s| select_remote(s, "meal")),
            ("agent", |s| select_remote(s, "cc-build")),
            ("agent-open", |s| {
                select_remote(s, "cc-build");
                let ids: Vec<String> = s.messages.values().flatten().filter(|m| ["b2", "b3", "b6", "b7"].iter().any(|x| m.id.ends_with(x))).map(|m| m.id.clone()).collect();
                for id in ids {
                    s.unfolded.insert(format!("g/{id}"));
                    s.unfolded.insert(format!("o/{id}"));
                }
            }),
            ("slash", |s| {
                select_remote(s, "jordan");
                s.draft.replace_text("/");
            }),
            ("discord", |s| select_remote(s, "help")),
            ("voicemail", |s| select_remote(s, "pharmacy")),
            ("draft", |s| {
                select_remote(s, "jordan");
                s.draft.replace_text(sample::ai_draft(&s.selected.clone().unwrap()));
                s.draft_ai = true;
            }),
            ("summary", |s| {
                let id = s.selected.clone().unwrap();
                s.summary = Some((id.clone(), Summary::Ready(sample::summary(&id))));
            }),
            ("consent", |s| {
                let id = s.selected.clone().unwrap();
                s.summary = Some((id, Summary::Consent));
            }),
            ("unread", |s| s.scope = Scope::Unread),
            ("caughtup", |s| {
                for c in &mut s.convos {
                    c.unread = 0;
                }
                s.scope = Scope::Unread;
            }),
            ("scope", |s| s.scope_open = true),
            ("search", |s| {
                s.searching = true;
                s.search.replace_text("invoice");
                s.search_changed_now();
            }),
            ("nomatch", |s| {
                s.searching = true;
                s.search.replace_text("zebra");
                s.search_changed_now();
            }),
            ("palette", |s| s.overlay = Some(Overlay::Palette { new: false })),
            ("new", |s| s.overlay = Some(Overlay::Palette { new: true })),
            ("settings", |s| {
                s.overlay = Some(Overlay::Settings);
                s.expanded = s.accounts.iter().find(|a| a.label == "work").map(|a| a.id.clone());
            }),
            ("connect", |s| s.overlay = Some(Overlay::Connect(Connect::Pick))),
            ("waiting", |s| s.overlay = Some(Overlay::Connect(Connect::Waiting { who: "Gmail".into() }))),
            ("discord-risk", |s| s.overlay = Some(Overlay::Connect(Connect::DiscordRisk))),
            ("qr", |s| {
                s.overlay = Some(Overlay::Connect(Connect::Qr { data: "https://discord.com/ra/abcdefghijklmnop".into(), channel: Channel::Discord }))
            }),
            ("emoji", |s| s.overlay = Some(Overlay::Connect(Connect::Emoji { emoji: "🦊".into() }))),
            ("key", |s| s.overlay = Some(Overlay::Connect(ai_key()))),
            ("connected", |s| {
                s.overlay = Some(Overlay::Connect(connected_sheet(&[Channel::GoogleMessages, Channel::GoogleFi])))
            }),
            ("failed", |s| {
                s.overlay = Some(Overlay::Connect(Connect::Failed {
                    reason: "Google closed the window before you approved. Nothing was connected.".into(),
                }))
            }),
            ("remove", |s| {
                let id = s.accounts.iter().find(|a| a.label == "work").map(|a| a.id.clone()).unwrap();
                s.overlay = Some(Overlay::Remove(id));
            }),
            ("signedout", |s| {
                for a in &mut s.accounts {
                    if a.label == "work" {
                        a.state = AccountState::NeedsSignIn("Sign in again".into());
                    }
                }
                select_remote(s, "priya");
            }),
            ("errors", raw_errors),
            ("errors-settings", |s| {
                raw_errors_more(s);
                s.overlay = Some(Overlay::Settings);
            }),
            ("attention", |s| {
                for a in &mut s.accounts {
                    match a.channel {
                        Channel::Email if a.label == "work" => a.state = AccountState::NeedsSignIn("Sign in again".into()),
                        Channel::GoogleMessages => a.state = AccountState::Degraded("Google Messages can't reach your phone.".into()),
                        Channel::Discord => a.state = AccountState::Degraded("Discord has limited this account for unusual activity.".into()),
                        _ => {}
                    }
                }
            }),
            ("offline", |s| {
                for a in &mut s.accounts {
                    a.state = AccountState::Offline;
                }
            }),
            ("hold", |s| s.toggle_hold()),
            ("archived", |s| s.scope = Scope::Archived),
            ("first", |s| {
                s.accounts.clear();
                s.convos.clear();
                s.selected = None;
                s.live = Some(live::Bridge::detached());
                s.loading = false;
            }),
            ("narrow-conv", |s| s.narrow_conv = true),
        ],
        poll: Some(|s, _, tx| s.poll(tx)),
        on_key: Some(|s, ev, tx| s.key(ev, tx)),
        setup: Some(|s, waker| {
            s.image_cache = Some(rune::ImageCache::new(waker.clone()));
            if let Some(b) = &s.live {
                b.set_waker(waker);
            }
        }),
        ..AppSpec::new("Shhh", (1280.0, 800.0), State::default, ui::screens::view)
    }
}

impl State {
    /// `search_changed` for scenes and tests, which have no `Tx`.
    pub fn search_changed_now(&mut self) {
        let q = self.search.text.trim().to_owned();
        self.hits = self
            .messages
            .iter()
            .filter_map(|(id, msgs)| msgs.iter().rev().find_map(|m| Hit::find(id, m, &q)))
            .collect();
        self.hits.sort_by_key(|h| std::cmp::Reverse(h.at));
    }
}

/// Scene state: accounts failing the way the real networks do, with their raw words.
fn raw_errors(s: &mut State) {
    for a in &mut s.accounts {
        match (a.channel, a.label.as_str()) {
            (Channel::Email, "home") => {
                a.state = AccountState::Degraded(
                    "Quota exceeded for quota metric 'Total Query Cost' and limit 'Total Query Cost per minute per user' \
                     of service 'gmail.googleapis.com' for consumer 'project_number:1234567890'."
                        .into(),
                )
            }
            (Channel::Ai, _) => {
                a.label = "Claude Projects".into();
                a.state = AccountState::NeedsSignIn("Claude Projects session expired".into());
            }
            _ => {}
        }
    }
}

/// [`raw_errors`] plus a third failing account, for the Settings list.
fn raw_errors_more(s: &mut State) {
    raw_errors(s);
    let mut gemini = s.accounts.iter().find(|a| a.channel == Channel::Ai).cloned().expect("an AI account");
    gemini.id = AccountId("ai:gemini".into());
    gemini.label = "Gemini".into();
    gemini.state = AccountState::Degraded("gemini.google.com returned HTTP 503".into());
    s.accounts.push(gemini);
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod menu_tests;

/// `i` moved by `by` in a list of `n`, wrapping at either end.
fn wrap(i: usize, by: i32, n: usize) -> usize {
    (i as i64 + by as i64).rem_euclid(n as i64) as usize
}

/// Ctrl+N (`1`) or Ctrl+P (`-1`), the Emacs list keys. On macOS only, where Ctrl is not the
/// shortcut key; elsewhere Ctrl+N stays New message.
pub fn ctrl_np(ev: &KeyEvent) -> Option<i32> {
    if !cfg!(target_os = "macos") || !ev.mods.ctrl || ev.mods.cmd || ev.mods.alt || ev.mods.shift {
        return None;
    }
    let c = match &ev.key {
        Key::Command(c) => c.to_ascii_lowercase(),
        Key::Text(t) if t.chars().count() == 1 => t.chars().next()?.to_ascii_lowercase(),
        _ => return None,
    };
    match c {
        'n' | '\u{e}' => Some(1),
        'p' | '\u{10}' => Some(-1),
        _ => None,
    }
}
