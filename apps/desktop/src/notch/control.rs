//! The voice model's hands on the app itself: small, instant tools that show the feed, read
//! what's on screen, open an item, switch models, hold, write in the composer and hang up.
//! They run here on the island, so they answer at once. Message tools run on the backend
//! ([`crate::talk::tool`]); coding and long jobs go to a worker through `delegate`
//! ([`crate::harness`]).

use rune::Tx;
use serde_json::{Value, json};

use super::enter::Does;
use super::item::{Item, ItemId, Kind};
use super::{Event, Hold, Notch, Source};
use crate::harness::asks::Answer;
use crate::live::Cmd;

/// Each control tool as (name, what it does, JSON Schema of its arguments).
pub fn declarations() -> Vec<(&'static str, &'static str, Value)> {
    let none = json!({ "type": "object", "properties": {} });
    vec![
        ("look", "What the app shows right now: the feed, one numbered timeline of everything that came in, newest first (messages, coding agents and Claude Projects, questions from Shhh's own jobs, accounts needing sign-in, and the conversation with Shhh). needs_user marks what waits on the user; ready is what answer_item would send for them. Also the item on screen, the voice model, who answers typed questions, and whether new messages are held. Instant; use it before naming, opening or answering an item.", none.clone()),
        ("show", "Open the app's panel so the user sees it: feed (what needs them first) or chat (the conversation with Shhh).", json!({ "type": "object", "properties": { "what": { "type": "string", "enum": ["feed", "chat"] } }, "required": ["what"] })),
        ("hide", "Put the panel away, back to the small talking pill.", none.clone()),
        ("open_item", "Open an item from the feed by its number from look, so the user can read it and reply: a conversation, a coding agent, a Claude Project, a sign-in, or the chat with Shhh.", json!({ "type": "object", "properties": { "number": { "type": "integer" } }, "required": ["number"] })),
        ("answer_item", "Answer an item by its number from look: sends what's ready for it, the answer picked by option (from 1), or the user's own words in text. First call it without confirmed: it opens the item and says exactly what would be sent to whom. Read that back, and call again with confirmed true only after the user says yes. Anything that spends money is left for the user to press themselves.", json!({ "type": "object", "properties": { "number": { "type": "integer" }, "option": { "type": "integer" }, "text": { "type": "string" }, "confirmed": { "type": "boolean" } }, "required": ["number"] })),
        ("set_voice_model", "Choose the voice model for the next conversation.", json!({ "type": "object", "properties": { "model": { "type": "string", "enum": ["duplex-1", "4-live"] } }, "required": ["model"] })),
        ("set_answerer", "Choose which AI account answers what the user types to Shhh (a name from look).", json!({ "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] })),
        ("set_folder", "Set the folder coding agents (agy, Claude Code, Codex, OpenCode) work in, such as ~/Projects/shhh. look shows the current one.", json!({ "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] })),
        ("hold", "Hold new messages quietly in the feed (on), or let them drop down again (off).", json!({ "type": "object", "properties": { "on": { "type": "boolean" } }, "required": ["on"] })),
        ("write", "Put text in the bar for the user to edit or send themselves, as a reply to the item on screen or a question to Shhh. Sends nothing.", json!({ "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] })),
        ("stop_work", "Stop every task handed to a worker that is still running, including ones from earlier conversations.", none.clone()),
        ("hang_up", "End this conversation. Say goodbye first.", none),
    ]
}

/// An answer the voice model was told to read back.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    to: ItemId,
    says: Box<str>,
}

impl Notch {
    /// Runs control tool `name`, or returns `None` when it isn't one.
    pub(super) fn control(&mut self, name: &str, args: &Value, tx: &mut Tx) -> Option<Value> {
        let answer = match name {
            "look" => self.look(),
            "show" => {
                if args["what"].as_str() == Some("chat") {
                    self.show_shhh(tx);
                } else {
                    self.on(Event::Show, tx);
                }
                json!({ "ok": true })
            }
            "hide" => {
                self.on(Event::Fold, tx);
                json!({ "ok": true })
            }
            "open_item" => self.open_item(args["number"].as_u64(), tx),
            "answer_item" => self.answer_item(args, tx),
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
                self.on(Event::Show, tx);
                self.write(tx);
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
                let it = self.item_at(entry)?;
                Some(describe(i + 1, &it, self.marked.as_ref() == Some(&it.id)))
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

    /// The item numbered `number` in look.
    fn numbered(&self, number: Option<u64>) -> Result<Item, Value> {
        let index = number.and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1));
        let Some(index) = index else { return Err(json!({ "error": "Give the item's number from look." })) };
        let entry = self.timeline().get(index).copied();
        entry.and_then(|e| self.item_at(e)).map(|it| it.into_owned()).ok_or_else(|| json!({ "error": "There's no item with that number." }))
    }

    fn open_item(&mut self, number: Option<u64>, tx: &mut Tx) -> Value {
        let it = match self.numbered(number) {
            Ok(it) => it,
            Err(why) => return why,
        };
        self.open_on(it.id, tx);
        json!({ "ok": true, "opened": it.who })
    }

    /// Answer an item for the person: what it would send first, and then, once they said yes,
    /// sending it. Nothing waits for undo here, since they heard it before it went.
    fn answer_item(&mut self, args: &Value, tx: &mut Tx) -> Value {
        let it = match self.numbered(args["number"].as_u64()) {
            Ok(it) => it,
            Err(why) => return why,
        };
        if it.private() && args["text"].as_str().is_none() {
            return json!({ "error": "That conversation is private. The user can answer it on screen, or give you the words." });
        }
        if let Kind::Ask(ask) = &it.kind
            && ask.spends
        {
            self.open_on(it.id.clone(), tx);
            return json!({ "error": "This spends money, so only the user can say yes, with ⌘Return on the item. It's on screen." });
        }
        let (who, id) = (it.who.clone(), it.id.clone());
        self.open_on(id, tx);
        if let Some(n) = args["option"].as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1)) {
            self.choose(n);
        }
        let own = args["text"].as_str().map(str::trim).filter(|t| !t.is_empty());
        let does = match (own, &it.kind, &it.thread) {
            (Some(text), Kind::Ask(ask), _) => Does::Answer { id: ask.id, said: Answer::Words(text.into()), spends: false },
            (Some(text), _, Some(thread)) => Does::Send { thread: thread.clone(), text: text.to_owned(), typed: true },
            (Some(_), ..) => return json!({ "error": "That item can't be written to." }),
            (None, ..) => self.button().does,
        };
        let says = match &does {
            Does::Send { text, .. } => text.clone(),
            Does::Answer { said: Answer::Yes(words) | Answer::Words(words), .. } => words.to_string(),
            _ => return json!({ "error": "Nothing is ready for that item. Ask the user what to say and pass it as text." }),
        };
        // A yes is for one item and one answer: numbers move, and what's ready changes, when
        // something new comes in.
        let offer = Offer { to: it.id.clone(), says: says.as_str().into() };
        let agreed = self.offered.take().is_some_and(|o| o == offer);
        if args["confirmed"].as_bool() != Some(true) || !agreed {
            self.offered = Some(offer);
            return json!({ "needs_confirmation": true, "to": who, "would_send": says });
        }
        match does {
            Does::Send { thread, text, .. } => {
                if let Source::Live(feed) = &self.source {
                    feed.cmd(Cmd::Send(thread.clone(), text.clone(), Vec::new()));
                    feed.cmd(Cmd::Read(thread.clone()));
                }
                self.sent(&thread, &text, tx);
            }
            Does::Answer { id, said, .. } => self.answer(id, said, tx),
            _ => {}
        }
        json!({ "ok": true, "sent": says, "to": who })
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

/// An item as the voice model hears about it. What's in a private conversation stays out.
fn describe(number: usize, it: &Item, on_screen: bool) -> Value {
    let kind = match &it.kind {
        Kind::Conversation { .. } => "conversation",
        Kind::Session { .. } => "coding_agent",
        Kind::Project(_) => "claude_project",
        Kind::Alert { .. } => "needs_sign_in",
        Kind::Ask(_) => "question_from_a_job",
        Kind::Shhh => "chat_with_shhh",
    };
    if it.private() {
        return json!({ "number": number, "kind": kind, "from": it.who, "private": true, "needs_user": it.needs, "on_screen": on_screen });
    }
    let options: Vec<&str> = it.options().iter().map(|o| &*o.title).collect();
    let mut said = json!({ "number": number, "kind": kind, "from": it.who, "where": it.source, "says": it.line, "when": it.time, "needs_user": it.needs, "working": it.busy, "on_screen": on_screen });
    if let Some(ready) = it.ready() {
        said["ready"] = json!(ready);
    }
    if !options.is_empty() {
        said["options"] = json!(options);
    }
    if let Kind::Ask(ask) = &it.kind {
        said["spends_money"] = json!(ask.spends);
    }
    said
}
