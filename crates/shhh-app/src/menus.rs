//! The native menu bar: Settings… in the app menu, File (New Message, Search) and View (the
//! list's scopes, ⌘1–⌘8), on top of Rune's standard Edit and Window menus. Each item runs the
//! same `State` method as its shortcut, so the menus, the keys and the palette agree.

use rune::{App, MenuItem, Shortcut, Tx};
use shhh_core::Channel;

use crate::State;
use crate::model::Scope;

fn key(s: &str) -> Shortcut {
    s.parse().unwrap_or_else(|e| panic!("menu shortcut {s}: {e:?}"))
}

/// The scope each of ⌘1–⌘8 shows, with its menu title.
pub const SCOPES: [(char, &str); 8] = [
    ('1', "Inbox"),
    ('2', "Unread"),
    ('3', "Google Messages"),
    ('4', "Google Fi"),
    ('5', "Discord"),
    ('6', "Email"),
    ('7', "AI"),
    ('8', "Archived"),
];

/// The scope `digit` (1–8) switches to.
pub fn scope_for(digit: u32) -> Option<Scope> {
    Some(match digit {
        1 => Scope::Inbox,
        2 => Scope::Unread,
        3 => Scope::Channel(Channel::GoogleMessages),
        4 => Scope::Channel(Channel::GoogleFi),
        5 => Scope::Channel(Channel::Discord),
        6 => Scope::Channel(Channel::Email),
        7 => Scope::Channel(Channel::Ai),
        8 => Scope::Archived,
        _ => return None,
    })
}

/// Every item Shhh adds to the menu bar.
pub fn items() -> Vec<MenuItem<State>> {
    let mut v = vec![
        MenuItem::new("Settings…", |s: &mut State, _: &mut Tx| s.open_settings())
            .id("settings")
            .key_equivalent(key("mod+comma")),
        MenuItem::new("New Message", |s: &mut State, tx: &mut Tx| s.open_palette(true, tx))
            .id("new-message")
            .menu("File")
            .key_equivalent(key("mod+n")),
        MenuItem::new("Go to Conversation…", |s: &mut State, tx: &mut Tx| s.open_palette(false, tx))
            .id("go-to")
            .menu("File")
            .key_equivalent(key("mod+k")),
        MenuItem::separator().menu("File"),
        MenuItem::new("Search", |s: &mut State, tx: &mut Tx| s.open_search(tx))
            .id("search")
            .menu("File")
            .key_equivalent(key("mod+f")),
    ];
    for (d, title) in SCOPES {
        let n = d.to_digit(10).unwrap_or(1);
        v.push(
            MenuItem::with_action(title, move |s: &mut State, tx: &mut Tx| {
                if let Some(scope) = scope_for(n) {
                    s.set_scope(scope, tx);
                }
            })
            .id(format!("scope-{d}"))
            .menu("View")
            .key_equivalent(key(&format!("mod+{d}"))),
        );
    }
    v.push(MenuItem::separator().menu("View"));
    v.push(
        MenuItem::new("Hold Notifications", |s: &mut State, _: &mut Tx| s.toggle_hold())
            .id("hold")
            .menu("View")
            .key_equivalent(key("mod+shift+h")),
    );
    v
}

/// The main window's app with its menu bar.
pub fn app() -> App<State> {
    items().into_iter().fold(App::new(crate::app_spec()), App::menu_item).on_key_capture(|s, ev, tx| s.nav_key(ev, tx))
}
