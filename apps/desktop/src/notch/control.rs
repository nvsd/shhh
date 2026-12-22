//! The voice model's hands on the app itself: small, instant tools that show the feed, read
//! what's on screen, open an item, switch models, hold, write in the composer and hang up.
//! They run here on the island, so they answer at once. Message tools run on the backend
//! ([`crate::talk::tool`]); coding and long jobs go to a worker through `delegate`
//! ([`crate::harness`]).

use rune::Tx;
use serde_json::{Value, json};

use super::{Drawer, Entry, Event, Hold, Notch, Source};

/// Each control tool as (name, what it does, JSON Schema of its arguments).
pub fn declarations() -> Vec<(&'static str, &'static str, Value)> {
    let drawer = json!({ "type": "string", "enum": ["feed", "chat"] });
    let none = json!({ "type": "object", "properties": {} });
    vec![
        ("look", "What the app shows right now: the feed, one numbered timeline of everything that came in, newest first (messages, coding agents and Claude Projects, accounts needing sign-in, and the conversation with Shhh), plus the voice model, who answers typed questions, and whether new messages are held. Instant; use it before naming or opening an item.", none.clone()),
        ("show", "Open the app's panel so the user sees it: feed (everything that came in, one timeline) or chat (the conversation with Shhh).", json!({ "type": "object", "properties": { "drawer": drawer }, "required": ["drawer"] })),
        ("hide", "Put the panel away, back to the small talking pill.", none.clone()),
        ("open_item", "Open an item from the feed by its number from look, so the user can read it and reply: a conversation, a coding agent, a Claude Project, a sign-in, or the chat with Shhh.", json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] })),
        ("set_voice_model", "Choose the voice model for the next conversation.", json!({ "type": "object", "properties": { "model": { "type": "string", "enum": ["duplex-1", "4-live"] } }, "required": ["model"] })),
        ("set_answerer", "Choose which AI account answers what the user types to Shhh (a name from look).", json!({ "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] })),
        ("set_folder", "Set the folder coding agents (agy, Claude Code, Codex, OpenCode) work in, such as ~/Projects/shhh. look shows the current one.", json!({ "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] })),
        ("hold", "Hold new messages quietly in the inbox (on), or let them drop down again (off).", json!({ "type": "object", "properties": { "on": { "type": "boolean" } }, "required": ["on"] })),
        ("write", "Put text in the composer for the user to edit or send themselves. Sends nothing.", json!({ "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] })),
        ("stop_work", "Stop every task handed to a worker that is still running, including ones from earlier conversations.", none.clone()),
        ("hang_up", "End this conversation. Say goodbye first.", none),
    ]
}

impl Notch {
    /// Runs control tool `name`, or returns `None` when it isn't one.
    pub(super) fn control(&mut self, name: &str, args: &Value, tx: &mut Tx) -> Option<Value> {
        let answer = match name {
            "look" => self.look(),
            "show" => {
                let drawer = match args["drawer"].as_str() {
                    Some("chat") => Drawer::Chat,
                    _ => Drawer::Feed,
                };
                self.on(Event::Show(drawer), tx);
                json!({ "ok": true })
            }
            "hide" => {
                self.on(Event::Fold, tx);
                json!({ "ok": true })
            }
            "open_item" => self.open_item(args["number"].as_u64(), tx),
            "set_voice_model" => {
                let i = usize::from(args["model"].as_str() == Some("4-live"));
                let (model, name, _) = crate::choices::VOICE_MODELS[i];
                let mut choices = crate::choices::load();
                choices.voice = Some(model.into());
                crate::choices::save(&choices);
                json!({ "ok": true, "voice_model": name, "takes_effect": "next conversation" })
            }
            "set_answerer" => self.set_answerer(args["name"].as_str().unwrap_or_default()),
            "set_folder" => match crate::choices::set_folder(args["path"].as_str().unwrap_or_default()) {
                Ok(folder) => json!({ "ok": true, "folder": folder.display().to_string() }),
                Err(why) => json!({ "error": why }),
            },
            "hold" => {
                self.hold = if args["on"].as_bool() == Some(true) { Hold::Holding } else { Hold::Off };
                json!({ "ok": true, "holding": self.hold == Hold::Holding })
            }
            "write" => {
                self.input.replace_text(args["text"].as_str().unwrap_or_default());
                json!({ "ok": true })
            }
            "stop_work" => json!({ "stopped": self.stop_runs() }),
            "hang_up" => {
                self.on(Event::Hangup, tx);
                json!({ "ok": true })
            }
            _ => return None,
        };
        Some(answer)
    }

    fn look(&self) -> Value {
        let feed: Vec<Value> = self
            .timeline()
            .into_iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                let number = i + 1;
                Some(match entry {
                    Entry::Alert(j) => {
                        let a = self.alerts.get(j)?;
                        json!({ "number": number, "kind": "needs_sign_in", "account": a.name, "problem": a.why })
                    }
                    Entry::Message(j) => {
                        let r = self.inbox.get(j)?;
                        json!({ "number": number, "kind": "conversation", "from": r.title, "says": r.body, "when": r.time, "unread": r.unread })
                    }
                    Entry::Agent(j) => {
                        let a = self.agents.get(j)?;
                        json!({ "number": number, "kind": "agent", "agent": a.name, "task": a.task, "status": a.status, "working": a.busy, "unread": a.unread() })
                    }
                    Entry::Shhh => {
                        let last = self.chat.last().map(|s| s.text.as_str());
                        json!({ "number": number, "kind": "chat_with_shhh", "last": last })
                    }
                })
            })
            .collect();
        let (answerers, answering) = match &self.source {
            Source::Live(feed) => {
                let (all, current) = feed.answerers();
                let names: Vec<&str> = all.iter().map(|(_, name, _)| name.as_str()).collect();
                let now = all.iter().find(|(id, ..)| Some(id) == current).map(|(_, name, _)| name.clone());
                (json!(names), json!(now))
            }
            Source::Demo { .. } => (json!([]), Value::Null),
        };
        json!({
            "feed": feed,
            "voice_model": crate::choices::voice().1,
            "answers_typed_questions": answering,
            "can_answer": answerers,
            "holding_new_messages": self.hold == Hold::Holding,
            "coding_agents_folder": crate::choices::folder().display().to_string(),
        })
    }

    fn open_item(&mut self, number: Option<u64>, tx: &mut Tx) -> Value {
        let Some(index) = number.and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1)) else {
            return json!({ "error": "Give the item's number from look." });
        };
        let Some(&entry) = self.timeline().get(index) else {
            return json!({ "error": "There's no item with that number." });
        };
        let name = match entry {
            Entry::Alert(i) => self.alerts.get(i).map(|a| a.name.clone()),
            Entry::Message(i) => self.inbox.get(i).map(|r| r.title.clone()),
            Entry::Agent(i) => self.agents.get(i).map(|a| a.name.clone()),
            Entry::Shhh => Some("the chat with Shhh".to_owned()),
        };
        self.on(Event::Show(Drawer::Feed), tx);
        self.open_entry(entry, tx);
        json!({ "ok": true, "opened": name })
    }

    fn set_answerer(&mut self, name: &str) -> Value {
        let Source::Live(feed) = &mut self.source else {
            return json!({ "error": "No AI accounts in the demo." });
        };
        let wanted = name.to_lowercase();
        let found = feed.answerers().0.iter().find(|(_, n, _)| n.to_lowercase().contains(&wanted)).cloned();
        match found {
            Some((id, name, _)) => {
                feed.ask_with(id);
                json!({ "ok": true, "answers_typed_questions": name })
            }
            None => json!({ "error": "No connected AI account by that name. Use one from look." }),
        }
    }
}
