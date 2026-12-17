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
use shhh_core::{AccountId, AccountState, Channel, MessageStatus, ThreadId, now_unix};

pub mod backend;
pub mod commands;
pub mod live;
pub mod logs;
pub mod mcp;
pub mod mini;
pub mod model;
pub mod ops;
pub mod sample;
pub mod sandbox;
pub mod tray;
pub mod ui;
pub mod updater;
pub use shhh_sync::web_window;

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
    /// "Connect from Google": Gmail, Google Messages and Google Fi under one sign-in.
    Google { mail: bool, messages: bool, fi: bool },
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
    pub convos: Vec<Convo>,
    /// Messages of conversations opened so far (all of them, in the sample inbox).
    pub messages: BTreeMap<ThreadId, Vec<Msg>>,
    pub selected: Option<ThreadId>,
    /// The first message that came in since you last looked: the "New" marker goes above it.
    pub fresh_from: Option<String>,
    pub scope: Scope,
    pub scope_open: bool,
    pub searching: bool,
    pub search: TextEdit,
    pub hits: Vec<Hit>,
    pub draft: TextEdit,
    pub draft_ai: bool,
    /// The email reply's From, To, Cc, Bcc and Subject are unfolded.
    pub email_open: bool,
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
}

impl State {
    fn empty(now: u64) -> State {
        State {
            now,
            accounts: Vec::new(),
            convos: Vec::new(),
            messages: BTreeMap::new(),
            selected: None,
            fresh_from: None,
            scope: Scope::Inbox,
            scope_open: false,
            searching: false,
            search: TextEdit::default(),
            hits: Vec::new(),
            draft: TextEdit::default(),
            draft_ai: false,
            email_open: false,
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
        let several = self.accounts.iter().filter(|x| x.channel == a.channel).count() > 1;
        if several { a.label.clone() } else { String::new() }
    }

    pub fn unread_total(&self) -> u32 {
        self.convos.iter().filter(|c| !c.archived && !c.muted).map(|c| c.unread.min(99)).sum()
    }

    pub fn has_ai(&self) -> bool {
        self.accounts.iter().any(|a| a.channel == Channel::Ai)
    }

    pub fn first_run(&self) -> bool {
        self.live.is_some() && !self.loading && self.accounts.is_empty()
    }

    // ---- opening ---------------------------------------------------------------------------

    /// Selects a conversation without UI side effects (scenes and tests use it too).
    pub fn select(&mut self, id: ThreadId) {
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
        if let Some(c) = self.convo_mut(&id) {
            c.unread = 0;
        }
        self.selected = Some(id.clone());
        self.error = None;
        if !matches!(&self.summary, Some((t, _)) if t == &id) {
            self.summary = None;
        }
        self.cmd(live::Cmd::Open(id));
    }

    pub fn open(&mut self, id: ThreadId, tx: &mut Tx) {
        self.select(id);
        self.narrow_conv = true;
        self.drawer_open = true;
        self.ai_answer = None;
        self.status_note = None;
        self.scope_open = false;
        tx.scroll_to_bottom_instant("conv/scroll");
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
        self.select(id.clone());
        tx.scroll_into_view_in("rows/scroll", format!("row/{}", id.as_str()));
        tx.scroll_to_bottom_instant("conv/scroll");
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
                Some(n) => self.select(n),
                None => self.selected = None,
            }
            tx.scroll_to_bottom_instant("conv/scroll");
        }
        if action == Action::MarkUnread && self.selected.as_ref() == Some(id) {
            self.save_draft();
            self.selected = None;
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
        if self.live.is_some() {
            self.cmd(live::Cmd::AiDraft(id));
        } else {
            self.draft.replace_text(sample::ai_draft(&id));
            self.draft_ai = true;
        }
        tx.focus("composer", false);
    }

    /// "Catch up": what came in, in a few lines from AI.
    pub fn catch_up(&mut self, tx: &mut Tx) {
        self.set_scope(Scope::Unread, tx);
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
                        AccountState::NeedsSignIn(_) => self.sign_in(a.channel, tx),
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
        if let Some(c) = self.current().map(|c| c.channel) {
            self.sign_in(c, tx);
        }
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
                messages: c == Channel::GoogleMessages,
                fi: c == Channel::GoogleFi,
            },
            Channel::Discord => Connect::DiscordRisk,
            Channel::Ai => Connect::Key { label: "Claude API key".into(), hint: "Starts with sk-ant-".into() },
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

    /// Starts the real sign-in. Without a backend it walks the sample through the same cards.
    pub fn begin_login(&mut self, c: Channel, variant: Option<&'static str>, _tx: &mut Tx) {
        let step = match (c, variant) {
            (Channel::Email, _) => Connect::Waiting { who: "Google".into() },
            (Channel::Discord, _) => Connect::Qr { data: "https://discord.com/ra/sample".into(), channel: c },
            (Channel::GoogleMessages | Channel::GoogleFi, _) => {
                Connect::Qr { data: "https://messages.google.com/sample".into(), channel: c }
            }
            (Channel::Ai, Some("claude-projects")) => Connect::Waiting { who: "Claude Projects".into() },
            (Channel::Ai, Some("gemini-ultra")) => Connect::Waiting { who: "Gemini Ultra".into() },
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
        let provider = if key.starts_with("sk-ant-") {
            "claude"
        } else if key.starts_with("sk-") {
            "openai"
        } else {
            "gemini"
        };
        self.key_field.clear();
        self.overlay = Some(Overlay::Connect(Connect::Waiting { who: "your AI provider".into() }));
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
            && let Some(d) = c.to_digit(10)
            && (1..=8).contains(&d)
        {
            let scope = match d {
                1 => Scope::Inbox,
                2 => Scope::Unread,
                3 => Scope::Channel(Channel::GoogleMessages),
                4 => Scope::Channel(Channel::GoogleFi),
                5 => Scope::Channel(Channel::Discord),
                6 => Scope::Channel(Channel::Email),
                7 => Scope::Channel(Channel::Ai),
                _ => Scope::Archived,
            };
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
        } else if self.draft_ai {
            self.draft.clear();
            self.draft_ai = false;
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
                // conversation is read here.
                let open = self.selected.clone();
                self.accounts = accounts;
                self.convos = convos;
                if let Some(id) = &open
                    && let Some(c) = self.convo_mut(id)
                {
                    c.unread = 0;
                }
                if self.selected.is_none()
                    && let Some(id) = self.visible().first().map(|c| c.id.clone())
                {
                    self.select(id);
                }
                if let Some(Overlay::Connect(Connect::Waiting { .. })) = &self.overlay
                    && !self.accounts.is_empty()
                {
                    // nothing: the login step closes it
                }
                self.sync_tray();
            }
            U::Messages { thread, msgs } => {
                let at_end = self.messages.get(&thread).map(Vec::len) != Some(msgs.len());
                self.messages.insert(thread.clone(), msgs);
                self.refresh_failed();
                if at_end && self.selected.as_ref() == Some(&thread) {
                    tx.scroll_to_bottom("conv/scroll");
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
                            "ChatGPT".into()
                        } else if url.contains("gemini.google.com") {
                            "Gemini".into()
                        } else {
                            "Google".into()
                        },
                    }),
                    L::ConfirmEmoji { emoji } => Some(Connect::Emoji { emoji }),
                    L::AskSecret { label, hint, .. } => Some(Connect::Key { label, hint }),
                    L::Done(_) => None,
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
            U::CatchUp(r) => self.catch_up = Some(r.unwrap_or_else(|e| e)),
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
            ("email-open", |s| {
                select_remote(s, "priya");
                s.email_open = true;
            }),
            ("ai", |s| select_remote(s, "meal")),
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
            ("google", |s| s.overlay = Some(Overlay::Connect(Connect::Google { mail: true, messages: true, fi: false }))),
            ("waiting", |s| s.overlay = Some(Overlay::Connect(Connect::Waiting { who: "Google".into() }))),
            ("discord-risk", |s| s.overlay = Some(Overlay::Connect(Connect::DiscordRisk))),
            ("qr", |s| {
                s.overlay = Some(Overlay::Connect(Connect::Qr { data: "https://discord.com/ra/abcdefghijklmnop".into(), channel: Channel::Discord }))
            }),
            ("emoji", |s| s.overlay = Some(Overlay::Connect(Connect::Emoji { emoji: "🦊".into() }))),
            ("key", |s| s.overlay = Some(Overlay::Connect(Connect::Key { label: "Claude API key".into(), hint: "Starts with sk-ant-".into() }))),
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

#[cfg(test)]
mod tests;
