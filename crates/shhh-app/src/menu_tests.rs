//! The menu bar and what assistive technology sees.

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

fn scene(name: &str) -> Runtime<State> {
    let mut rt = runtime();
    let f = app_spec().scenes.iter().find(|(n, _)| *n == name).map(|(_, f)| *f).unwrap();
    rt.update(|s, _| f(s));
    settle(&mut rt);
    rt
}

/// Every node of the accessibility tree: (key, role, name).
fn nodes(rt: &Runtime<State>) -> Vec<(String, String, String)> {
    fn walk(v: &serde_json::Value, out: &mut Vec<(String, String, String)>) {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
        out.push((s("key"), s("role"), s("name")));
        for c in v.get("children").and_then(|c| c.as_array()).into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&rt.accessibility_json(), &mut out);
    out
}

fn has(rt: &Runtime<State>, key: &str, role: &str, name: &str) -> bool {
    nodes(rt).iter().any(|(k, r, n)| k == key && r == role && n == name)
}

#[test]
fn the_title_scope_switcher_settings_and_dialogs_are_accessible() {
    let rt = runtime();
    assert!(has(&rt, "scope", "button", "Inbox"), "the list title is a button named by its scope");
    let rt = scene("scope");
    assert!(has(&rt, "scope/menu", "list-box", "Show"));
    assert!(has(&rt, "scope/inbox", "list-box-option", "Inbox"));
    assert!(has(&rt, "scope/archived", "list-box-option", "Archived"));
    let rt = scene("settings");
    assert!(has(&rt, "settings", "dialog", "Accounts and settings"));
    assert!(nodes(&rt).iter().any(|(k, r, _)| k.starts_with("acct/") && r == "button"), "account rows");
    assert!(has(&rt, "show-text", "switch", "Show message text in notifications") || nodes(&rt).iter().any(|(k, r, _)| k == "show-text" && r == "switch"));
    let rt = scene("palette");
    assert!(has(&rt, "palette", "dialog", "Command palette"));
    let rt = scene("connect");
    assert!(nodes(&rt).iter().any(|(_, r, n)| r == "dialog" && !n.is_empty()), "the connect sheet");
}

#[test]
fn menus_run_the_same_actions_as_the_keys() {
    let items = menus::items();
    let find = |id: &str| items.iter().find(|i| i.item_id() == id).unwrap_or_else(|| panic!("{id} in the menus"));
    let mut rt = runtime();
    let settings = find("settings").clone();
    rt.update(move |s, tx| {
        settings.invoke(s, tx);
    });
    assert_eq!(rt.state.overlay, Some(Overlay::Settings));
    let new = find("new-message").clone();
    rt.update(move |s, tx| {
        s.overlay = None;
        new.invoke(s, tx);
    });
    assert!(rt.state.cmd_open && rt.state.cmd_new);
    let archived = find("scope-8").clone();
    rt.update(move |s, tx| {
        s.cmd_open = false;
        s.overlay = None;
        archived.invoke(s, tx);
    });
    assert_eq!(rt.state.scope, model::Scope::Archived);
    for (d, _) in menus::SCOPES {
        assert!(find(&format!("scope-{d}")).key_equivalent_shortcut().is_some());
    }
    assert_eq!(find("settings").key_equivalent_shortcut().map(|k| k.to_string()).as_deref().map(|k| k.contains("comma")), Some(true));
}
