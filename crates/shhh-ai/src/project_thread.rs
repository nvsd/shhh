//! What a Claude Project's thread does through its project's own tools, read from its transcript:
//! what it posted to the person, the checklist it keeps, its name, and whether it waits on
//! anyone. To the thread these are tool calls; to the person they are the conversation. Also the
//! project chat's messages that are records (a thread started, a card) instead of words.

use serde_json::Value;

use crate::steps::tool_body;

/// The verb a checklist's tool call is kept under.
const CHECKLIST: &str = "Checklist";
/// Starts a checklist's output, so the call's own result doesn't replace it.
const STEPS: &str = "Steps:\n";
/// The longest step a subtitle carries, in characters.
const NOW_MAX: usize = 80;

/// The project tools that only keep the thread running. Nothing in them is for the person.
const PLUMBING: [&str; 22] = [
    "react",
    "unreact",
    "no_reply_needed",
    "read_thread",
    "read_project_chat",
    "read_messages_by_id",
    "list_threads",
    "list_devices",
    "list_prs",
    "list_project_artifacts",
    "message_coordinator",
    "message_thread",
    "rename_thread",
    "set_thread_resolved",
    "set_thread_reminder",
    "close_decision",
    "edit_message",
    "mark_draft_sent",
    "connect_device",
    "remote_control_status",
    "set_effort_level",
    "switch_model",
];

/// Whether a kept tool call is one of those, by the verb it was kept under before they were
/// left out.
pub fn is_plumbing(verb: &str) -> bool {
    PLUMBING.iter().any(|p| p.split('_').eq(verb.split(' ')))
}

// ── A checklist ─────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Done,
    Doing,
    ToDo,
}

/// The steps a thread shows the person, as it last wrote them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checklist {
    pub steps: Vec<(Mark, Box<str>)>,
}

impl Checklist {
    /// A header, then a step a line, each led by ✓, ✱ or ○.
    pub fn read(text: &str) -> Option<Checklist> {
        let step = |line: &str| {
            let line = line.trim();
            let mut chars = line.chars();
            let mark = match chars.next()? {
                '✓' | '✔' => Mark::Done,
                '✱' | '✳' => Mark::Doing,
                '○' | '◯' => Mark::ToDo,
                _ => return None,
            };
            let says = chars.as_str().trim_start_matches('\u{fe0f}').trim();
            (!says.is_empty()).then(|| (mark, says.into()))
        };
        let steps: Vec<_> = text.lines().filter_map(step).collect();
        (!steps.is_empty()).then_some(Checklist { steps })
    }

    /// The checklist a kept tool call holds.
    pub fn of_call(verb: &str, output: &str) -> Option<Checklist> {
        if verb == CHECKLIST { Checklist::read(output.strip_prefix(STEPS)?) } else { None }
    }

    pub fn progress(&self) -> Progress {
        let done = self.steps.iter().filter(|(mark, _)| *mark == Mark::Done).count();
        let now = self.steps.iter().find(|(mark, _)| *mark == Mark::Doing).map_or("", |(_, says)| says);
        Progress { done, of: self.steps.len(), now: now.into() }
    }
}

/// Whether a kept call's output has to stay when the call's result comes in.
pub(crate) fn keeps_output(output: &str) -> bool {
    crate::steps::diff(output).is_some() || output.starts_with(STEPS)
}

/// How far along a checklist is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub of: usize,
    /// The step it's on, when it named one.
    pub now: Box<str>,
}

impl Progress {
    /// As a subtitle carries it: "2 of 5: Build it".
    pub(crate) fn part(&self) -> String {
        let now: String = self.now.replace(" · ", ", ").chars().take(NOW_MAX).collect();
        if now.is_empty() { format!("{} of {}", self.done, self.of) } else { format!("{} of {}: {now}", self.done, self.of) }
    }

    pub(crate) fn parse(part: &str) -> Option<Progress> {
        let (counts, now) = part.split_once(": ").unwrap_or((part, ""));
        let (done, of) = counts.split_once(" of ")?;
        Some(Progress { done: done.parse().ok()?, of: of.parse().ok().filter(|of| *of > 0)?, now: now.into() })
    }
}

// ── The thread ──────────────────────────────────────────────────────────────────────────────

/// Where a thread and the person stand, from the last thing it posted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Standing {
    /// It never posted: a session that talks in its own replies.
    #[default]
    Plain,
    /// The person spoke, or it said how it's going: it owes the next word.
    Underway,
    /// It asked for something, or is ready for a go-ahead.
    AsksYou,
    /// It gave its result.
    Reported,
    Resolved,
}

/// One thing that moves a thread's standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    PersonSpoke,
    /// It keeps a checklist, which is for the person too.
    Kept,
    Progress,
    Asked,
    Result,
    Resolved(bool),
}

impl Standing {
    pub fn step(&mut self, moved: Moved) {
        *self = match (*self, moved) {
            // Only its own tools show that it talks through them.
            (Standing::Plain, Moved::PersonSpoke) => Standing::Plain,
            (Standing::Plain, Moved::Kept) => Standing::Underway,
            (was, Moved::Kept) => was,
            (_, Moved::PersonSpoke | Moved::Progress) => Standing::Underway,
            (_, Moved::Asked) => Standing::AsksYou,
            // The last word on a resolved thread leaves it resolved.
            (Standing::Resolved, Moved::Result) => Standing::Resolved,
            (_, Moved::Result) => Standing::Reported,
            (_, Moved::Resolved(true)) => Standing::Resolved,
            (Standing::Resolved, Moved::Resolved(false)) => Standing::Underway,
            (was, Moved::Resolved(false)) => was,
        };
    }
}

/// What a transcript says about the project thread it is.
#[derive(Clone, Debug, Default)]
pub struct Thread {
    /// Its name in the project.
    pub title: Option<Box<str>>,
    pub standing: Standing,
    pub progress: Option<Progress>,
}

/// What one project tool call comes to.
pub enum Did {
    /// Words for the person.
    Said(String),
    /// Something to keep as a tool call, by its message body.
    Step(String),
    Nothing,
}

impl Thread {
    /// Whether it talks to the person by posting, so its other words are notes to itself.
    pub fn posts(&self) -> bool {
        self.standing != Standing::Plain
    }

    /// Takes in a tool call, when it's one of the project's own.
    pub fn call(&mut self, name: &str, input: &Value) -> Option<Did> {
        let name = name.strip_prefix("mcp__hearthbot__")?;
        let s = |k: &str| input[k].as_str().unwrap_or_default().trim();
        Some(match name {
            "post_message" => {
                self.standing.step(match s("update_type") {
                    "needs_you" | "ready" => Moved::Asked,
                    "progress" => Moved::Progress,
                    _ => Moved::Result,
                });
                Did::Said(with_links(s("text"), &input["attached_outputs"]))
            }
            "request_decision" => {
                self.standing.step(Moved::Asked);
                Did::Said(decision(input))
            }
            "update_progress_checklist" => match Checklist::read(s("text")) {
                Some(list) => {
                    let progress = list.progress();
                    let body = tool_body(CHECKLIST, &progress.part(), &format!("{STEPS}{}", s("text")));
                    self.progress = Some(progress);
                    self.standing.step(Moved::Kept);
                    Did::Step(body)
                }
                None => Did::Nothing,
            },
            "rename_thread" => {
                if !s("title").is_empty() {
                    self.title = Some(s("title").into());
                }
                Did::Nothing
            }
            "set_thread_resolved" => {
                self.standing.step(Moved::Resolved(input["resolved"].as_bool() == Some(true)));
                Did::Nothing
            }
            name if PLUMBING.contains(&name) => Did::Nothing,
            _ => return None,
        })
    }

    /// Takes in a raw transcript line that names the thread, as its instructions do:
    /// `Thread title: "Fix the export"`, with its quotes escaped as the JSON line holds them.
    /// They come first, so a name it has since taken stays.
    pub fn named_in(&mut self, line: &str) {
        const KEY: &str = "Thread title: \\\"";
        let Some(i) = line.find(KEY).filter(|_| self.title.is_none()) else { return };
        let after = &line[i + KEY.len()..];
        // Quoted all the way to the end of its line.
        let Some(end) = after.find("\\\"\\n") else { return };
        let title = after[..end].replace("\\\\\\\"", "\"").replace("\\\"", "\"");
        if !title.is_empty() && title.len() <= 200 && !title.contains("\\n") {
            self.title = Some(title.into());
        }
    }
}

/// A post, and the links it attached that it doesn't already hold.
fn with_links(text: &str, attached: &Value) -> String {
    let mut out = text.to_owned();
    for a in attached.as_array().into_iter().flatten() {
        let Some(link) = a["ref"].as_str().filter(|r| r.starts_with("https://") && !text.contains(*r)) else { continue };
        let title = a["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Artifact");
        out.push_str(&format!("\n\n[{title}]({link})"));
    }
    out
}

/// A decision card, as words: the question, then its answers.
fn decision(input: &Value) -> String {
    let mut out = input["question"].as_str().unwrap_or_default().to_owned();
    let picks = input["recommended"].as_u64();
    for (i, o) in input["options"].as_array().into_iter().flatten().enumerate() {
        let (label, then) = (o["label"].as_str().unwrap_or_default(), o["consequence"].as_str().unwrap_or_default());
        let best = if picks == Some(i as u64) { " (recommended)" } else { "" };
        out.push_str(&format!("{}{}. **{label}**{best}: {then}", if i == 0 { "\n\n" } else { "\n" }, i + 1));
    }
    out
}

// ── The project's chat ──────────────────────────────────────────────────────────────────────

/// Where a project, or one of its threads (by its first message's id), is on claude.ai.
pub fn web_url(project: &str, thread: Option<&str>) -> String {
    let base = format!("{}/code/project/{project}", crate::claude_projects::WEB_BASE);
    match thread {
        Some(t) => format!("{base}?thread={t}"),
        None => base,
    }
}

/// What a message of a project's chat says. Some are records the page draws as cards, sent as
/// JSON: those come down to their words, or to nothing when they only say where a message went.
pub(crate) fn chat_words(project: &str, body: &str) -> Option<String> {
    let body = body.trim();
    let record = body.starts_with('{').then(|| serde_json::from_str::<Value>(body).ok()).flatten();
    let Some(record) = record.filter(|r| r["kind"].is_string()) else {
        return (!body.is_empty()).then(|| body.to_owned());
    };
    let s = |k: &str| record[k].as_str().map(str::trim).filter(|t| !t.is_empty());
    match record["kind"].as_str()? {
        "message_routed" => None,
        "thread_started" => Some(thread_link(s("title")?, None, &web_url(project, s("thread_root_id")))),
        _ => s("text").map(str::to_owned),
    }
}

/// A thread the chat points to, on a line of its own: `[Thread: Fix the export (working)](https…)`.
pub(crate) fn thread_link(title: &str, status: Option<&str>, url: &str) -> String {
    let title = title.replace(['[', ']', '\n'], " ");
    match status.filter(|s| !s.is_empty()) {
        Some(status) => format!("[Thread: {title} ({status})]({url})"),
        None => format!("[Thread: {title}]({url})"),
    }
}

/// A thread some line of a project's chat points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub title: Box<str>,
    /// As the network says it ("working"), or empty.
    pub status: Box<str>,
    pub url: Box<str>,
}

impl Pointer {
    pub fn read(line: &str) -> Option<Pointer> {
        let rest = line.trim().strip_prefix("[Thread: ")?;
        let (label, url) = match rest.split_once("](") {
            Some((label, url)) => (label, url.strip_suffix(')')?),
            // How they were kept before they linked anywhere.
            None => (rest.strip_suffix(']')?, ""),
        };
        let (title, status) = match label.rsplit_once(" (") {
            Some((title, status)) if status.ends_with(')') && !status.contains(' ') => (title, status.trim_end_matches(')')),
            _ => (label, ""),
        };
        Some(Pointer { title: title.into(), status: status.into(), url: url.into() })
    }
}
