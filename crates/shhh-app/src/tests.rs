use super::*;
use rune::{Env, Runtime};

const NOW: u64 = 1_800_000_000;

fn runtime() -> Runtime<State> {
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(State::sample(NOW), ui::screens::view, (1280.0, 800.0), env);
    rt.on_key = app_spec().on_key;
    rt.frame(0.0);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn id(rt: &Runtime<State>, remote: &str) -> ThreadId {
    rt.state.convos.iter().find(|c| c.id.as_str().ends_with(&format!("/{remote}"))).unwrap().id.clone()
}

fn key(rt: &mut Runtime<State>, key: Key, cmd: bool, shift: bool) {
    let mods = rune::Mods { cmd, shift, ..Default::default() };
    rt.key(KeyEvent { key, mods });
    settle(rt);
}

#[test]
fn the_list_shows_every_channel_and_opens_the_pinned_conversation() {
    let rt = runtime();
    for remote in ["jordan", "help", "northwind", "pharmacy", "meal"] {
        let id = id(&rt, remote);
        assert!(rt.find(&format!("row/{}", id.as_str())).is_some(), "{remote} is listed");
    }
    assert_eq!(rt.state.selected, Some(id(&rt, "jordan")));
}

#[test]
fn clicking_a_row_opens_it_and_marks_it_read() {
    let mut rt = runtime();
    let help = id(&rt, "help");
    assert_eq!(rt.state.convo(&help).unwrap().unread, 1);
    click(&mut rt, &format!("row/{}", help.as_str()));
    assert_eq!(rt.state.selected, Some(help.clone()));
    assert_eq!(rt.state.convo(&help).unwrap().unread, 0);
    assert!(rt.state.fresh_from.is_some(), "the New marker sits above what came in");
}

#[test]
fn send_appends_and_clears_the_composer() {
    let mut rt = runtime();
    let before = rt.state.messages[&id(&rt, "jordan")].len();
    rt.update(|s, _| s.draft.replace_text("omw"));
    settle(&mut rt);
    click(&mut rt, "send");
    let msgs = &rt.state.messages[&id(&rt, "jordan")];
    assert_eq!(msgs.len(), before + 1);
    assert_eq!(msgs.last().unwrap().text, "omw");
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn archive_moves_on_and_undo_brings_it_back() {
    let mut rt = runtime();
    let jordan = id(&rt, "jordan");
    rt.update(|s, tx| s.act(&jordan.clone(), Action::Archive, tx));
    settle(&mut rt);
    assert!(rt.state.convo(&jordan).unwrap().archived);
    assert_ne!(rt.state.selected, Some(jordan.clone()));
    assert!(rt.find(&format!("row/{}", jordan.as_str())).is_none());
    key(&mut rt, Key::Command('z'), true, false);
    assert!(!rt.state.convo(&jordan).unwrap().archived);
}

#[test]
fn scope_shortcuts_filter_the_list() {
    let mut rt = runtime();
    key(&mut rt, Key::Command('5'), true, false);
    assert_eq!(rt.state.scope, Scope::Channel(Channel::Discord));
    assert!(rt.state.visible().iter().all(|c| c.channel == Channel::Discord));
    key(&mut rt, Key::Command('2'), true, false);
    assert!(rt.state.visible().iter().all(|c| c.unread > 0));
}

#[test]
fn palette_opens_with_cmd_k_and_escape_closes_it() {
    let mut rt = runtime();
    key(&mut rt, Key::Command('k'), true, false);
    assert!(rt.state.cmd_open && !rt.state.cmd_new);
    assert!(rt.state.overlay.is_none(), "⌘K opens the slide-up drawer, not a modal overlay");
    assert!(rt.find("palette").is_some());
    assert!(rt.find("composer").is_some(), "composer stays visible when ⌘K is open");
    key(&mut rt, Key::Escape, false, false);
    assert!(!rt.state.cmd_open);
    assert!(rt.find("composer").is_some());
}

#[test]
fn search_finds_messages_in_every_channel() {
    let mut rt = runtime();
    rt.update(|s, tx| {
        s.open_search(tx);
        s.search.replace_text("invoice");
        s.search_changed(tx);
    });
    settle(&mut rt);
    assert!(rt.state.hits.iter().any(|h| h.thread == id(&rt, "northwind")));
}

#[test]
fn hold_toggles_with_its_shortcut() {
    let mut rt = runtime();
    key(&mut rt, Key::Command('h'), true, true);
    assert!(rt.state.hold.is_some());
    assert!(rt.find("hold").is_some());
}

#[test]
fn ask_ai_asks_once_before_sending_anything() {
    let mut rt = runtime();
    rt.update(|s, tx| s.summarize(tx));
    settle(&mut rt);
    assert!(matches!(rt.state.summary, Some((_, Summary::Consent))));
    click(&mut rt, "summary/ok");
    assert!(matches!(rt.state.summary, Some((_, Summary::Ready(_)))));
}

#[test]
fn a_failed_send_can_be_deleted() {
    let mut rt = runtime();
    let family = id(&rt, "family");
    rt.update(|s, tx| s.open(family.clone(), tx));
    settle(&mut rt);
    assert!(rt.state.convo(&family).unwrap().failed);
    click(&mut rt, "delete/local-f4");
    assert!(!rt.state.convo(&family).unwrap().failed);
}

#[test]
fn narrow_windows_show_one_region() {
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(State::sample(NOW), ui::screens::view, (600.0, 800.0), env);
    rt.frame(0.0);
    assert!(rt.find("list").is_some());
    assert!(rt.find("conv").is_none());
    let help = id(&rt, "help");
    click(&mut rt, &format!("row/{}", help.as_str()));
    assert!(rt.find("conv").is_some());
    click(&mut rt, "back");
    assert!(rt.find("list").is_some());
}

#[test]
fn settings_shows_background_toggle_and_versions() {
    let mut rt = runtime();
    rt.update(|s, _| s.open_settings());
    settle(&mut rt);

    assert!(rt.find("settings").is_some());
    assert!(rt.find("background").is_some(), "Run in background switch is rendered");
    assert!(rt.find("settings/current-version").is_some(), "Current version row is rendered");
    assert!(rt.find("settings/latest-version").is_some(), "Latest version row is rendered");

    // Toggle run in background via state helper (may be below the scroll fold in 600px viewport).
    assert!(rt.state.prefs.run_in_background);
    rt.update(|s, _| s.toggle_run_in_background());
    settle(&mut rt);
    assert!(!rt.state.prefs.run_in_background);

    // Check update-available state renders cleanly.
    rt.update(|s, _| s.latest_version = LatestVersion::Known("v9.9.9".into()));
    settle(&mut rt);
    assert!(rt.find("settings/latest-version").is_some());
    assert!(updater::is_version_newer(updater::current_version(), "v9.9.9"));

    // Check unavailable state exposes Retry link.
    rt.update(|s, _| s.latest_version = LatestVersion::Unavailable);
    settle(&mut rt);
    assert!(rt.find("version/retry").is_some());
}

#[test]
fn prefs_round_trip_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let prefs = Prefs {
        run_in_background: false,
        open_at_login: false,
        notify: 2,
        ..Prefs::default()
    };
    prefs.save(dir.path());

    let loaded = Prefs::load(dir.path());
    assert_eq!(loaded, prefs);
}

#[test]
fn floating_update_button_appears_at_bottom_left_and_triggers_update() {
    let mut rt = runtime();
    // Hidden when already on the latest version.
    assert!(rt.find("update/pill").is_none());

    // Appears at bottom-left when a newer version is available.
    rt.update(|s, _| s.latest_version = LatestVersion::Known("v0.2.0".into()));
    settle(&mut rt);
    let (px, py) = rt.find("update/pill").expect("update pill is rendered");
    assert!(px < 240.0, "update pill sits on the left: x={px}");
    assert!(py > 700.0, "update pill floats near the bottom: y={py}");

    // Clicking "Update now" switches into updating state.
    click(&mut rt, "update/now");
    assert!(rt.state.updating);
    assert!(rt.find("update/now").is_none(), "button replaced by updating status");
    assert!(rt.find("update/pill").is_some(), "pill stays visible while updating");
}

#[test]
fn commands_cover_gemini_signin_settings_and_contextual_actions_without_submenus() {
    let mut rt = runtime();

    // Typing "gemini" directly surfaces "Sign in to Gemini Ultra" with /connect gemini syntax,
    // without false-matching unrelated providers.
    let gemini = commands::query_commands(&rt.state, "gemini", false);
    assert!(
        gemini.iter().any(|c| c.item.label.contains("Gemini") && c.item.sub == "/connect gemini"),
        "gemini query should surface direct Gemini Ultra sign-in"
    );
    assert!(
        !gemini.iter().any(|c| c.item.sub == "/connect discord"),
        "gemini query should not match unrelated Discord sign-in"
    );

    // Typing "dark" directly changes theme without opening Settings dialog.
    let dark = commands::query_commands(&rt.state, "dark", false);
    let dark_cmd = dark.into_iter().find(|c| c.item.sub == "/theme dark").expect("theme dark command");
    rt.update(|s, tx| commands::execute(s, dark_cmd.exec, tx));
    assert_eq!(rt.state.theme, ThemePref::Dark);
    assert!(rt.state.overlay.is_none(), "direct setting command should not open a modal dialog");

    // Typing "topbar" toggles run in background directly without opening Settings.
    assert!(rt.state.prefs.run_in_background);
    let bg = commands::query_commands(&rt.state, "topbar", false);
    let bg_cmd = bg.into_iter().find(|c| c.item.sub == "/background").expect("background command");
    rt.update(|s, tx| commands::execute(s, bg_cmd.exec, tx));
    assert!(!rt.state.prefs.run_in_background);
    assert!(rt.state.overlay.is_none());

    // Typing "archive" archives the currently open conversation directly.
    let current = rt.state.selected.clone().unwrap();
    let arch = commands::query_commands(&rt.state, "archive", false);
    let arch_cmd = arch.into_iter().find(|c| c.item.sub == "/archive").expect("contextual archive command");
    rt.update(|s, tx| commands::execute(s, arch_cmd.exec, tx));
    assert!(rt.state.convo(&current).unwrap().archived);
}

#[test]
fn composer_is_always_visible_across_empty_narrow_and_first_run() {
    // 1. Wide window with no conversation selected.
    let mut rt = runtime();
    rt.update(|s, _| s.selected = None);
    settle(&mut rt);
    assert!(rt.find("composer").is_some(), "composer visible with no conversation selected");

    // 2. First run (no accounts connected).
    rt.update(|s, _| {
        s.accounts.clear();
        s.convos.clear();
        s.selected = None;
        s.live = Some(live::Bridge::detached());
        s.loading = false;
    });
    settle(&mut rt);
    assert!(rt.find("first").is_some());
    assert!(rt.find("composer").is_some(), "composer visible on first run");

    // 3. Narrow window on list screen.
    let env = Env { system_dark: true, scale: 1.0 };
    let mut narrow = Runtime::new(State::sample(NOW), ui::screens::view, (600.0, 800.0), env);
    narrow.frame(0.0);
    assert!(narrow.find("list").is_some());
    assert!(narrow.find("composer").is_some(), "composer visible on narrow list screen");
}

#[test]
fn thin_mode_composer_drawers_and_cmd_e_promotion() {
    let mut rt = runtime();

    // Collapse to thin composer + drawers mode with ⌘E.
    key(&mut rt, Key::Command('e'), true, false);
    assert!(!rt.state.expanded_view);
    assert!(rt.find("thin").is_some());
    assert!(rt.find("composer").is_some());
    assert!(rt.find("thin/unread").is_some(), "ambient unread pill is visible");
    assert!(rt.find("thin/expand").is_some(), "expand affordance is visible");

    // Typing a question and pressing Send with no open thread drawer asks AI in the top drawer.
    rt.update(|s, _| s.draft.replace_text("What's unread?"));
    settle(&mut rt);
    click(&mut rt, "send");
    assert!(matches!(rt.state.ai_answer, Some(AiAnswer::Ready { .. })));
    assert!(rt.find("thin/drawer").is_some(), "AI answer appears in slide-up top drawer");

    // Escape closes the AI drawer while keeping the composer visible.
    key(&mut rt, Key::Escape, false, false);
    assert!(rt.state.ai_answer.is_none());
    assert!(!rt.state.drawer_open);
    assert!(rt.find("composer").is_some());

    // Clicking the ambient unread pill opens the newest unread thread right in the top drawer.
    click(&mut rt, "thin/unread");
    assert!(rt.state.drawer_open);
    assert!(rt.find("thin/drawer").is_some());
    assert!(rt.find("drawer/archive").is_some(), "inline triage actions sit in drawer header");

    // Keep a draft and promote to expanded view with ⌘E: 100% state continuity.
    let active = rt.state.selected.clone();
    rt.update(|s, _| s.draft.replace_text("checking now"));
    settle(&mut rt);
    key(&mut rt, Key::Command('e'), true, false);
    assert!(rt.state.expanded_view);
    assert_eq!(rt.state.selected, active);
    assert_eq!(rt.state.draft.text, "checking now");
    assert!(rt.find("list").is_some());
    assert!(rt.find("composer").is_some());

    // Collapse back with ⌘E and archive inline from the drawer -> shows Undo status strip.
    key(&mut rt, Key::Command('e'), true, false);
    assert!(!rt.state.expanded_view);
    click(&mut rt, "drawer/archive");
    assert!(rt.state.status_note.is_some());
    assert!(rt.find("thin/undo").is_some());
}

#[test]
fn slash_in_the_composer_runs_commands() {
    let mut rt = runtime();
    rt.update(|s, _| s.draft.replace_text("/hol"));
    settle(&mut rt);
    assert!(rt.find("slash/hold").is_some());
    assert!(rt.find("slash/new").is_none());
    rt.update(|s, tx| s.send(tx));
    settle(&mut rt);
    assert!(rt.state.hold.is_some());
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.find("slash/menu").is_none());
}

#[test]
fn slash_followed_by_text_is_sent_as_text() {
    let mut rt = runtime();
    rt.update(|s, _| s.draft.replace_text("/shrug ok"));
    settle(&mut rt);
    assert!(rt.find("slash/menu").is_none());
}

#[test]
fn catch_up_opens_nothing_and_marks_nothing_read() {
    let mut rt = runtime();
    let before = rt.state.selected.clone();
    let unread: Vec<u32> = rt.state.convos.iter().map(|c| c.unread).collect();
    rt.update(|s, tx| s.catch_up(tx));
    settle(&mut rt);
    assert_eq!(rt.state.selected, before);
    assert_eq!(rt.state.convos.iter().map(|c| c.unread).collect::<Vec<_>>(), unread);
    assert!(rt.state.catch_up.is_some());
}

#[test]
fn api_keys_are_told_apart_by_prefix() {
    use crate::key_provider;
    assert_eq!(key_provider("sk-ant-api03-abc"), Some(("claude", "Claude")));
    assert_eq!(key_provider("  sk-proj-abc "), Some(("openai", "OpenAI")));
    assert_eq!(key_provider("AIzaSyAbc"), Some(("gemini", "Gemini")));
    assert_eq!(key_provider("hello"), None);
}

#[test]
fn passing_over_rows_with_j_and_k_leaves_them_unread() {
    let mut rt = runtime();
    let unread: Vec<ThreadId> = rt.state.convos.iter().filter(|c| c.unread > 0).map(|c| c.id.clone()).collect();
    assert!(!unread.is_empty());
    for _ in 0..8 {
        key(&mut rt, Key::Text("j".into()), false, false);
    }
    for _ in 0..3 {
        key(&mut rt, Key::Text("k".into()), false, false);
    }
    for id in &unread {
        assert!(rt.state.convo(id).unwrap().unread > 0, "{} stays unread", id.as_str());
    }
    assert_eq!(rt.state.read_here, None);
    // The backend says it stayed on screen long enough: now it counts as read.
    let on = rt.state.selected.clone().unwrap();
    rt.update(|s, tx| s.receive(live::Update::Read(on.clone()), tx));
    assert_eq!(rt.state.convo(&on).unwrap().unread, 0);
    assert_eq!(rt.state.read_here, Some(on));
}

#[test]
fn archiving_moves_on_without_reading_the_next_one() {
    let mut rt = runtime();
    let help = id(&rt, "help");
    rt.update(|s, _| s.select(help.clone()));
    settle(&mut rt);
    let next = {
        let v = rt.state.visible();
        let i = v.iter().position(|c| c.id == help).unwrap();
        v[i + 1].id.clone()
    };
    let before = rt.state.convo(&next).unwrap().unread;
    key(&mut rt, Key::Text("e".into()), false, false);
    assert_eq!(rt.state.selected, Some(next.clone()));
    assert_eq!(rt.state.convo(&next).unwrap().unread, before);
}

#[test]
fn a_long_account_alert_wraps_clear_of_its_button() {
    let mut rt = runtime();
    let why = "Quota exceeded for quota metric 'Queries' and limit 'Queries per minute per user' of service 'gmail.googleapis.com' for consumer 'project_number:123456789'.".to_owned();
    rt.update(|s, _| {
        s.accounts.push(model::AccountView {
            id: AccountId("email/me@example.com".into()),
            channel: Channel::Email,
            label: "me@example.com".into(),
            handle: "me@example.com".into(),
            state: AccountState::Degraded(why.clone()),
            loading: false,
        });
    });
    settle(&mut rt);
    let key = "notice/email/me@example.com";
    let text = rt.presented(&format!("{key}/text")).expect("the alert text is on screen").0;
    let button = rt.presented(&format!("{key}/act")).expect("Try again is on screen").0;
    assert!(text[0] + text[2] <= button[0] + 0.5, "text {text:?} runs under the button {button:?}");
    assert!(text[3] > 24.0, "the long text wraps onto more lines: {text:?}");
}
