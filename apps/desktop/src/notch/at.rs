//! The `@` list: everyone and everywhere Shhh can write to (people, email addresses, Discord
//! usernames, conversations, AI chats and coding agents, Discord servers and channels), and a
//! Discord server opened into its text and voice channels.

use rune::{Key, KeyEvent, Tx};

use super::{Notch, Source, To, compose, mode};
use crate::directory::{Entry, Go};

/// How deep the `@` list is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Everything that matches what follows `@`.
    #[default]
    Everything,
    /// Inside a Discord server: its text and voice channels.
    Server { id: Box<str>, name: Box<str> },
}

impl Notch {
    /// Sees each key before the bar does. Asks for a fresh directory while `@` is being
    /// typed, forgets a server once `@` is gone, and lets Backspace on an empty search leave
    /// the server. Returns whether it used the key.
    pub(super) fn at_key(&mut self, ev: &KeyEvent) -> bool {
        let menu = compose::menu(&self.input.text);
        let typing_at = matches!(menu, Some(compose::Menu::At(_)));
        if !typing_at {
            self.at = Scope::Everything;
        }
        if (typing_at || matches!(&ev.key, Key::Text(t) if t.contains('@')))
            && let Source::Live(feed) = &mut self.source
        {
            feed.want_directory();
        }
        if matches!(menu, Some(compose::Menu::At(""))) && ev.key == Key::Backspace && self.leave_server() {
            return true;
        }
        false
    }

    /// Back out of a server to everything. Returns whether there was one to leave.
    pub(super) fn leave_server(&mut self) -> bool {
        if self.at == Scope::Everything {
            return false;
        }
        self.at = Scope::Everything;
        self.sel = 0;
        true
    }

    /// The server the list is inside, if any.
    pub(super) fn server_name(&self) -> Option<&str> {
        match &self.at {
            Scope::Everything => None,
            Scope::Server { name, .. } => Some(name),
        }
    }

    /// The rows for what follows `@`.
    pub(super) fn at_entries(&self, q: &str) -> Vec<&Entry> {
        match &self.at {
            Scope::Everything => self.directory.search(q),
            Scope::Server { id, .. } => self.directory.channels(id, q),
        }
    }

    /// A row of the `@` list was picked.
    pub(super) fn go(&mut self, entry: Entry, tx: &mut Tx) {
        let kept = self.input.text.rfind('@').map_or(String::new(), |at| self.input.text[..at].to_owned());
        self.sel = 0;
        match entry.go {
            Go::Server { id, .. } => {
                // Into the server: the list shows its channels, and typing searches them.
                self.at = Scope::Server { id, name: entry.name };
                self.input.replace_text(format!("{kept}@"));
            }
            Go::Voice { server, id } => {
                self.at = Scope::Everything;
                self.input.replace_text(&kept);
                if let Source::Live(_) = self.source {
                    crate::directory::join_voice(&server, &id);
                }
                self.note(false, format!("Opening {} in Discord. Press Join Voice there to talk.", entry.name));
                self.show_shhh(tx);
                return;
            }
            Go::Thread(thread) => {
                self.at = Scope::Everything;
                self.input.replace_text(&kept);
                return self.set_mode(mode::Event::Write(To::Person { name: entry.name.into(), thread }), tx);
            }
            go => {
                self.at = Scope::Everything;
                self.input.replace_text(&kept);
                return self.set_mode(mode::Event::Write(To::New { name: entry.name.into(), go }), tx);
            }
        }
        tx.focus("input", false);
    }

}
