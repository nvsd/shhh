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
pub mod commands;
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
pub mod rank;
pub mod sample;
pub mod sandbox;
pub mod single;
pub mod tray;
pub mod ui;
pub mod updater;
pub use shhh_sync::web_window;

/// A command `/` runs from the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slash {
    Summarize,
    Draft,
    CatchUp,
    Hold,
    Archive,
    New,
    Settings,
}

/// One row of the `/` list.
#[derive(Clone, Debug, PartialEq)]
pub struct SlashItem {
    pub id: &'static str,
    pub label: &'static str,
    pub sub: &'static str,
    pub key: &'static str,
    pub glyph: ui::icons::Glyph,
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
    Settings,
    Connect(Connect),
    /// "Remove work mail?"
    Remove(AccountId),
}

/// The steps of adding an account, one card each.
#[derive(Clone, Debug, PartialEq)]
pub enum Connect {
    /// "Add an account": the channel list.
    Pick,
    /// "Connect from Google": Gmail and Google Messages (which carries Google Fi texts) under one sign-in.
    Google { mail: bool, messages: bool },
    /// "Waiting for Google": finish in the browser.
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

/// An ad-hoc AI answer shown in the thin composer's top drawer.
#[derive(Clone, Debug, PartialEq)]
pub enum AiAnswer {
    Thinking(String),
    Ready { question: String, answer: String },
    Failed { question: String, error: String },
}

/// Latest published Shhh release, shown in Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LatestVersion {
    #[default]
    Checking,
    Known(String),
    Unavailable,
}

/// Settings that only change how this window behaves.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// 0: people only, 1: mentions and people, 2: nothing.
    pub notify: u8,
    pub show_text: bool,
    pub catch_up: bool,
    pub open_at_login: bool,
    /// Keep Shhh running in the background and show an icon in the top bar / menu bar.
    pub run_in_background: bool,
    /// Accounts never sent to AI.
    pub private: BTreeSet<AccountId>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            notify: 1,
            show_text: true,
            catch_up: false,
            open_at_login: true,
            run_in_background: true,
            private: BTreeSet::new(),
        }
    }
}

impl Prefs {
    pub fn load(dir: &std::path::Path) -> Prefs {
        std::fs::read_to_string(dir.join("prefs.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &std::path::Path) {
        let _ = std::fs::create_dir_all(dir);
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let tmp = dir.join("prefs.json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(tmp, dir.join("prefs.json"));
            }
        }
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
    /// `false` = thin composer + slide-up drawers (primary mode); `true` = expanded 2-pane view.
    pub expanded_view: bool,
    /// In thin mode, whether the thread/AI drawer behind the composer is open.
    pub drawer_open: bool,
    /// Ad-hoc AI answer shown in the thin mode's top drawer.
    pub ai_answer: Option<AiAnswer>,
    /// Brief inline feedback note in thin mode (e.g. "Archived Jordan") with Undo.
    pub status_note: Option<String>,
    /// Slide-up command drawer behind the composer (`⌘K` or `/`).
    pub cmd_open: bool,
    /// When `cmd_open`, filter to conversations (`⌘N`).
    pub cmd_new: bool,
    pub palette: TextEdit,
    pub palette_sel: usize,
    pub key_field: TextEdit,
    /// The key sheet is answering a sign-in that asked for it, not starting an AI one.
    pub key_answers_login: bool,
    /// Sign-ins still to run after this one ("Connect from Google" with more than one picked).
    pub login_queue: Vec<Channel>,
    /// What this round of sign-ins has connected so far, for the "Connected" sheet.
    pub login_done: Vec<Channel>,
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
    /// The latest release version fetched from the update endpoint.
    pub latest_version: LatestVersion,
    /// An update download/install is currently in progress.
    pub updating: bool,
    /// The backend, on a real run. `None` is the sample inbox.
    pub live: Option<live::Bridge>,
    /// Still waiting for the first data from the backend.
    pub loading: bool,
    /// Handle to the running Rune app (present in live GUI runs).
    app_handle: Option<rune::AppHandle<State>>,
    /// Live top bar / menu bar icon when `prefs.run_in_background` is enabled.
    tray: Option<rune::Tray>,
    /// Photos shown inline, by attachment remote id (`None`: asked for, or couldn't load).
    pub images: BTreeMap<String, Option<rune::image::Image>>,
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
            expanded_view: false,
            drawer_open: false,
            ai_answer: None,
            status_note: None,
            cmd_open: false,
            cmd_new: false,
            palette: TextEdit::default(),
            palette_sel: 0,
            key_field: TextEdit::default(),
            key_answers_login: false,
            login_queue: Vec::new(),
            login_done: Vec::new(),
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
            latest_version: LatestVersion::Checking,
            updating: false,
            live: None,
            loading: false,
            app_handle: None,
            tray: None,
            images: BTreeMap::new(),
            image_cache: None,
            usage: rank::Usage::default(),
        }
    }

    /// The canvas's sample inbox, timed relative to `now`, with Jordan open.
    pub fn sample(now: u64) -> State {
        let mut s = State::empty(now);
        s.expanded_view = true;
        s.latest_version = LatestVersion::Known(updater::current_version().to_owned());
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

    /// A real run: starts in thin composer + drawers mode; `⌘E` promotes to the expanded view.
    pub fn live(bridge: live::Bridge, app_handle: rune::AppHandle<State>) -> State {
        let dir = backend::data_dir();
        let mut s = State::empty(now_unix());
        s.expanded_view = false;
        s.prefs = Prefs::load(&dir);
        if let Some(tag) = updater::cached_latest_version(&dir) {
            s.latest_version = LatestVersion::Known(tag);
        }
        s.live = Some(bridge);
        s.app_handle = Some(app_handle);
        s.usage = rank::Usage::load(dir.join("commands.json"));
        s.loading = true;
        s
    }

    /// Saves preferences to disk during a live run (no-op in demo/headless/tests).
    pub fn save_prefs(&self) {
        if self.app_handle.is_some() {
            self.prefs.save(&backend::data_dir());
        }
    }

    /// Creates or drops the top bar / menu bar icon to match `prefs.run_in_background`.
    pub fn sync_tray(&mut self) {
        if self.prefs.run_in_background {
            let unread = self.unread_total();
            if let Some(tray) = &self.tray {
                tray::update_unread(tray, unread);
            } else if let Some(handle) = self.app_handle.clone() {
                self.tray = tray::create(handle, unread);
            }
        } else {
            self.tray = None;
        }
    }

    /// Toggles background/topbar mode, persisting the preference and updating the tray icon.
    pub fn toggle_run_in_background(&mut self) {
        self.prefs.run_in_background = !self.prefs.run_in_background;
        self.save_prefs();
        self.sync_tray();
    }

    /// Returns the newer version string (formatted for display) if an update is available.
    pub fn update_available(&self) -> Option<&str> {
        let LatestVersion::Known(tag) = &self.latest_version else {
            return None;
        };
        if updater::is_version_newer(updater::current_version(), tag) {
            Some(updater::display_version(tag))
        } else {
            None
        }
    }

    /// Downloads, installs, and relaunches into the latest version.
    pub fn install_update(&mut self) {
        if self.updating {
            return;
        }
        self.updating = true;
        self.error = None;
        self.cmd(live::Cmd::InstallUpdate);
    }

    /// Requests a fresh latest-version check from the backend.
    pub fn refresh_latest_version(&mut self) {
        if self.live.is_some() {
            if matches!(self.latest_version, LatestVersion::Unavailable) {
                self.latest_version = LatestVersion::Checking;
            }
            self.cmd(live::Cmd::CheckUpdate);
        }
    }

    fn cmd(&self, c: live::Cmd) {
        if let Some(b) = &self.live {
            b.send(c);
        }
    }

    // ---- reading ---------------------------------------------------------------------------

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
        self.drawer_open = true;
        self.ai_answer = None;
        self.status_note = None;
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

    /// Promotes from thin composer + drawers to the expanded 2-pane view, or collapses back,
    /// preserving the active conversation, draft, and undo stack with zero state loss.
    pub fn toggle_expanded(&mut self, tx: &mut Tx) {
        self.expanded_view = !self.expanded_view;
        self.cmd_open = false;
        self.status_note = None;
        if self.expanded_view && self.selected.is_none()
            && let Some(id) = self.visible().first().map(|c| c.id.clone())
        {
            self.select(id);
        }
        tx.scroll_to_bottom_instant("conv/scroll");
    }

    pub fn set_expanded(&mut self, expanded: bool, tx: &mut Tx) {
        if self.expanded_view != expanded {
            self.toggle_expanded(tx);
        }
    }

    /// Closes the top thread/AI drawer in thin mode while keeping the composer focused.
    pub fn close_drawer(&mut self) {
        self.drawer_open = false;
        self.ai_answer = None;
    }

    /// Opens the newest unread conversation directly into the drawer (or expands if none).
    pub fn open_next_unread(&mut self, tx: &mut Tx) {
        let next = self
            .convos
            .iter()
            .filter(|c| !c.archived && c.hot())
            .max_by_key(|c| c.last_activity)
            .map(|c| c.id.clone());
        if let Some(id) = next {
            self.open(id, tx);
            tx.focus("composer", false);
        } else {
            self.set_expanded(true, tx);
        }
    }

    /// Asks AI a question directly from the thin composer and displays the reply in the top drawer.
    pub fn ask_ai(&mut self, question: String) {
        let q = question.trim().to_owned();
        if q.is_empty() {
            return;
        }
        self.status_note = None;
        self.drawer_open = true;
        if self.live.is_some() {
            self.ai_answer = Some(AiAnswer::Thinking(q.clone()));
            self.cmd(live::Cmd::AskAi(q));
        } else {
            self.ai_answer = Some(AiAnswer::Ready {
                question: q,
                answer: "You have 4 unread conversations: Jordan confirmed dinner Thursday, #help wrapped up, Northwind sent invoice #2041, and Corner Pharmacy left a voicemail.".into(),
            });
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
        if !self.expanded_view {
            self.expanded_view = true;
        }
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
        if !self.expanded_view {
            let verb = match action {
                Action::Archive => if before == 0 { "Archived" } else { "Unarchived" },
                Action::Pin => if before == 0 { "Pinned" } else { "Unpinned" },
                Action::Mute => if before == 0 { "Muted" } else { "Unmuted" },
                Action::MarkUnread => "Marked unread:",
            };
            self.status_note = Some(format!("{verb} {}", c.title));
            if matches!(action, Action::Archive | Action::MarkUnread) {
                self.drawer_open = false;
            }
        }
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
            self.status_note = None;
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
                let cmd = items[self.slash_sel.min(items.len() - 1)].cmd;
                self.run_slash(cmd, tx);
                return;
            }
        }
        let body = self.draft.text.trim().to_owned();
        if body.is_empty() {
            return;
        }
        // In thin mode without an open conversation drawer (or while viewing an AI answer),
        // the composer defaults to asking AI directly.
        if !self.expanded_view && (!self.drawer_open || self.ai_answer.is_some() || self.selected.is_none()) {
            self.draft.clear();
            self.draft_ai = false;
            self.ask_ai(body);
            return;
        }
        let Some(id) = self.selected.clone() else { return };
        self.now = self.now.max(now_unix());
        if self.live.is_some() {
            self.cmd(live::Cmd::Send(id.clone(), body.clone()));
        }
        let now = self.now;
        let msgs = self.messages.entry(id.clone()).or_default();
        let mut m = Msg::text(&format!("local-{}-{}", now, msgs.len()), "You", true, now, &body);
        m.status = if self.live.is_some() { MessageStatus::Pending } else { MessageStatus::Sent };
        msgs.push(m);
        if let Some(c) = self.convo_mut(&id) {
            c.preview = body;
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
        self.cmd_open = true;
        self.cmd_new = new;
        self.overlay = None;
        self.palette.clear();
        self.palette_sel = 0;
        self.scope_open = false;
        tx.focus("composer", false);
    }

    pub fn close_commands(&mut self) {
        self.cmd_open = false;
        self.cmd_new = false;
        self.palette.clear();
        self.palette_sel = 0;
    }

    pub fn close_overlay(&mut self, tx: &mut Tx) {
        if let Some(Overlay::Connect(_)) = &self.overlay {
            self.cmd(live::Cmd::CancelLogin);
        }
        self.key_answers_login = false;
        self.login_queue.clear();
        self.login_done.clear();
        self.overlay = None;
        if self.selected.is_some() {
            tx.focus("composer", false);
        }
    }

    pub fn open_settings(&mut self) {
        self.close_commands();
        self.overlay = Some(Overlay::Settings);
        self.scope_open = false;
        self.refresh_latest_version();
    }

    /// "Add account": the channel list.
    pub fn connect(&mut self, _tx: &mut Tx) {
        self.overlay = Some(Overlay::Connect(Connect::Pick));
    }

    /// Picked a channel in the connect list (or first run).
    pub fn pick(&mut self, c: Channel, tx: &mut Tx) {
        self.overlay = Some(Overlay::Connect(match c {
            Channel::Email | Channel::GoogleMessages | Channel::GoogleFi => Connect::Google {
                mail: c == Channel::Email,
                messages: c != Channel::Email,
            },
            Channel::Discord => Connect::DiscordRisk,
            Channel::Ai => {
                self.key_answers_login = false;
                ai_key()
            }
            Channel::Other => {
                self.begin_login(Channel::Other, None, tx);
                return;
            }
        }));
    }

    /// Signs an account in again: the same flow, straight to its sign-in.
    pub fn sign_in(&mut self, c: Channel, tx: &mut Tx) {
        match c {
            Channel::Email => self.begin_login(Channel::Email, None, tx),
            Channel::Discord => self.begin_login(Channel::Discord, None, tx),
            other => self.pick(other, tx),
        }
    }

    /// Signs one account in again. Claude Code and Codex have nothing to sign in to: they're
    /// added again straight away.
    pub fn sign_in_account(&mut self, id: &AccountId, tx: &mut Tx) {
        // AI accounts that read a website (or Claude Code) go straight back to that sign-in.
        let web = match id.as_str().strip_prefix("ai:") {
            Some("claude-projects") => Some("claude-projects"),
            Some("gemini-ultra") => Some("gemini-ultra"),
            Some("chatgpt-web") => Some("chatgpt-web"),
            _ => None,
        };
        if let Some(v) = web {
            self.begin_login(Channel::Ai, Some(v), tx);
        } else if let Some(a) = shhh_ai::agents::Agent::from_account(id) {
            self.begin_login(Channel::Ai, Some(a.key()), tx);
        } else if let Some(c) = id.channel() {
            self.sign_in(c, tx);
        }
    }

    /// "Continue with Google": runs one sign-in per thing picked, Gmail first. Google
    /// Messages and Google Fi share one pairing (Fi texts come through Google Messages).
    pub fn continue_google(&mut self, mail: bool, messages: bool, fi: bool, tx: &mut Tx) {
        let mut plan = Vec::new();
        if mail {
            plan.push(Channel::Email);
        }
        if messages || fi {
            plan.push(Channel::GoogleMessages);
        }
        if fi {
            // Not a sign-in of its own: marks the Messages pairing as carrying Fi too.
            plan.push(Channel::GoogleFi);
        }
        if plan.is_empty() {
            return;
        }
        let first = plan.remove(0);
        self.login_done.clear();
        self.login_queue = plan;
        self.begin_login(first, None, tx);
    }

    /// Starts the real sign-in. Without a backend it walks the sample through the same cards.
    pub fn begin_login(&mut self, c: Channel, variant: Option<&'static str>, _tx: &mut Tx) {
        let step = match (c, variant) {
            (Channel::Email, _) => Connect::Waiting { who: "Google".into() },
            (Channel::Discord, _) => Connect::Qr { data: "https://discord.com/ra/sample".into(), channel: c },
            (Channel::GoogleMessages | Channel::GoogleFi, _) => {
                Connect::Qr { data: "https://messages.google.com/sample".into(), channel: c }
            }
            (Channel::Ai, Some("claude-projects")) => Connect::Waiting { who: "Claude Projects".into() },
            (Channel::Ai, Some("gemini-ultra")) => Connect::Waiting { who: "Gemini".into() },
            (Channel::Ai, Some("chatgpt-web")) => Connect::Waiting { who: "ChatGPT".into() },
            (Channel::Ai, Some(k)) if shhh_ai::agents::Agent::from_key(k).is_some() => {
                Connect::Waiting { who: shhh_ai::agents::Agent::from_key(k).map_or("", |a| a.name()).into() }
            }
            _ => Connect::Waiting { who: "the network".into() },
        };
        self.overlay = Some(Overlay::Connect(step));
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
            if self.cmd_open {
                let n = commands::query_commands(self, &self.palette.text, self.cmd_new).len();
                if n > 0 {
                    self.palette_sel = wrap(self.palette_sel.min(n - 1), by, n);
                }
            } else if let Some(o) = &self.overlay {
                let scope = format!("overlay/{}", ui::screens::overlay_tag(o));
                if by > 0 { tx.focus_next_in(scope, true) } else { tx.focus_previous_in(scope, true) }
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
        let typing = tx.focused().is_some_and(|k| k == "composer" || k == "search" || k == "key");
        if ev.is_command('k') {
            if self.cmd_open && !self.cmd_new {
                self.close_commands();
            } else {
                self.open_palette(false, tx);
            }
            return true;
        }
        if ev.is_command('n') {
            self.open_palette(true, tx);
            return true;
        }
        if ev.is_command('e') {
            self.toggle_expanded(tx);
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
            if !self.expanded_view {
                self.expanded_view = true;
            }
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
        if typing || self.overlay.is_some() || self.cmd_open || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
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

    /// Escape steps back one level: overlay, command drawer, scope menu, search, AI draft,
    /// thin-mode top drawer, composer blur, then narrow conversation.
    pub fn escape(&mut self, tx: &mut Tx) -> bool {
        if self.overlay.is_some() {
            self.close_overlay(tx);
        } else if self.cmd_open {
            self.close_commands();
        } else if self.scope_open {
            self.scope_open = false;
        } else if self.searching {
            self.close_search();
        } else if self.draft_ai || self.slash_query().is_some() {
            self.draft.clear();
            self.draft_ai = false;
            self.slash_sel = 0;
        } else if !self.expanded_view && (self.ai_answer.is_some() || self.drawer_open) {
            self.close_drawer();
        } else if !self.expanded_view && self.status_note.is_some() {
            self.status_note = None;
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

    /// The commands `/` offers here, filtered by what was typed after it.
    pub fn slash_items(&self) -> Vec<SlashItem> {
        let Some(q) = self.slash_query() else { return Vec::new() };
        let ai = self.has_ai();
        let conv = self.selected.is_some();
        let held = self.hold.is_some();
        let all = [
            ("summarize", "Summarize", "AI sums up this conversation", "", ui::icons::Glyph::Ai, Slash::Summarize, ai && conv),
            ("draft", "Draft a reply", "AI writes, you send", "⌘J", ui::icons::Glyph::Ai, Slash::Draft, ai && conv),
            ("catchup", "Catch up", "AI sums up what you missed", "", ui::icons::Glyph::Ai, Slash::CatchUp, ai),
            ("hold", if held { "Stop holding" } else { "Hold" }, if held { "Notifications come through again" } else { "Hold notifications; everything still arrives" }, "⌘⇧H", ui::icons::Glyph::Hold, Slash::Hold, true),
            ("archive", "Archive", "Put this conversation away until something new arrives", "", ui::icons::Glyph::Archive, Slash::Archive, conv),
            ("new", "New message", "Pick who it goes to", "⌘N", ui::icons::Glyph::Plus, Slash::New, true),
            ("settings", "Settings", "Accounts and settings", "⌘,", ui::icons::Glyph::More, Slash::Settings, true),
        ];
        let now = self.now;
        let mut ranked: Vec<(f32, SlashItem)> = all
            .into_iter()
            .filter(|(.., on)| *on)
            .filter_map(|(id, label, sub, key, glyph, cmd, _)| {
                // Context: what acts on the open conversation leads while one is open.
                let context = match cmd {
                    Slash::Summarize | Slash::Draft | Slash::Archive => 0.5,
                    _ => 0.0,
                };
                let score = self.usage.score(id, &q, &[label, id, sub], context, now)?;
                Some((score, SlashItem { id, label, sub, key, glyph, cmd }))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        ranked.into_iter().map(|(_, it)| it).collect()
    }

    pub fn run_slash(&mut self, cmd: Slash, tx: &mut Tx) {
        let q = self.slash_query().unwrap_or_default();
        if let Some(it) = self.slash_items().into_iter().find(|it| it.cmd == cmd) {
            self.usage.record(it.id, &q, now_unix());
        }
        self.draft.clear();
        self.slash_sel = 0;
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
            Slash::New => self.open_palette(true, tx),
            Slash::Settings => self.open_settings(),
        }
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
                let cmd = items[self.slash_sel.min(items.len() - 1)].cmd;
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
                self.sync_tray();
            }
            U::Messages { thread, msgs } => {
                // Photos show inline: ask for each one's bytes once.
                for f in msgs.iter().flat_map(|m| &m.files) {
                    if f.image && !f.remote.is_empty() && !self.images.contains_key(&f.remote) {
                        self.images.insert(f.remote.clone(), None);
                        self.cmd(live::Cmd::Fetch(thread.clone(), f.remote.clone()));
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
                let img = match (bytes, &self.image_cache) {
                    (Some(b), Some(cache)) => {
                        Some(cache.load_resized(b, [280.0, 360.0], 2.0, rune::SurfaceFit::Fit))
                    }
                    _ => None,
                };
                self.images.insert(remote, img);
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
                    L::WebSignIn { url, .. } => Some(Connect::Waiting {
                        who: if url.contains("chatgpt.com") {
                            "ChatGPT"
                        } else if url.contains("claude.ai") {
                            "Claude"
                        } else if url.contains("gemini.google") {
                            "Gemini"
                        } else if url.contains("messages.google") {
                            "Google Messages"
                        } else if url.contains("discord.com") {
                            // Discord hides its token from a logged-in tab; reading the session
                            // needs the tab closed (live.rs polls the browser, no window).
                            "you to close your Discord tab"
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
                    L::Done(acct) => {
                        let ch = if acct.channel == Channel::GoogleMessages && self.login_queue.contains(&Channel::GoogleFi) {
                            self.login_queue.retain(|c| *c != Channel::GoogleFi);
                            self.login_done.push(Channel::GoogleMessages);
                            Channel::GoogleFi
                        } else {
                            acct.channel
                        };
                        self.login_done.push(ch);
                        if let Some(c) = (!self.login_queue.is_empty()).then(|| self.login_queue.remove(0)) {
                            self.begin_login(c, None, tx);
                            return;
                        }
                        let done = std::mem::take(&mut self.login_done);
                        Some(connected_sheet(&done))
                    }
                    L::Failed { reason } => {
                        self.login_queue.clear();
                        self.login_done.clear();
                        Some(Connect::Failed { reason })
                    }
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
                self.catch_up = Some(r.unwrap_or_else(|e| plain::plain(None, &e, plain::Context::App)));
            }
            U::AiAnswer { question, result } => {
                self.drawer_open = true;
                self.ai_answer = Some(match result {
                    Ok(answer) => AiAnswer::Ready { question, answer },
                    Err(error) => AiAnswer::Failed { question, error },
                });
            }
            U::LatestVersion(res) => match res {
                Ok(tag) => self.latest_version = LatestVersion::Known(tag),
                Err(_) => {
                    if !matches!(self.latest_version, LatestVersion::Known(_)) {
                        self.latest_version = LatestVersion::Unavailable;
                    }
                }
            },
            U::UpdateFinished(res) => {
                self.updating = false;
                match res {
                    Ok(tag) => self.latest_version = LatestVersion::Known(tag),
                    Err(e) => self.error = Some(e),
                }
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
            ("palette", |s| {
                s.cmd_open = true;
                s.cmd_new = false;
            }),
            ("palette-gemini", |s| {
                s.cmd_open = true;
                s.cmd_new = false;
                s.palette.replace_text("gemini");
            }),
            ("new", |s| {
                s.cmd_open = true;
                s.cmd_new = true;
            }),
            ("settings", |s| {
                s.overlay = Some(Overlay::Settings);
                s.expanded = s.accounts.iter().find(|a| a.label == "work").map(|a| a.id.clone());
            }),
            ("connect", |s| s.overlay = Some(Overlay::Connect(Connect::Pick))),
            ("google", |s| s.overlay = Some(Overlay::Connect(Connect::Google { mail: true, messages: true }))),
            ("waiting", |s| s.overlay = Some(Overlay::Connect(Connect::Waiting { who: "Google".into() }))),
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
            ("update", |s| s.latest_version = LatestVersion::Known("v0.2.0".into())),
            ("thin", |s| {
                s.expanded_view = false;
                s.drawer_open = false;
            }),
            ("thin-drawer", |s| {
                s.expanded_view = false;
                s.drawer_open = true;
            }),
            ("thin-ai", |s| {
                s.expanded_view = false;
                s.ask_ai("What's unread right now?".into());
            }),
            ("thin-cmd", |s| {
                s.expanded_view = false;
                s.cmd_open = true;
            }),
        ],
        poll: Some(|s, _, tx| s.poll(tx)),
        on_key: Some(|s, ev, tx| s.key(ev, tx)),
        setup: Some(|s, waker| {
            s.image_cache = Some(rune::ImageCache::new(waker.clone()));
            if let Some(b) = &s.live {
                b.set_waker(waker);
            }
            s.sync_tray();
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
