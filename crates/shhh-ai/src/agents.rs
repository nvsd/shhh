//! Coding agents on this computer as AI accounts, the way herdr shows them: every Claude Code
//! and Codex session is a thread, with what it is doing now (working, waiting on you, idle) under
//! its title. Shhh reads the transcripts the agents already write (`~/.claude/projects`,
//! `~/.codex/sessions`) and never changes them. A reply goes through the agent's own command
//! line (`claude -p --resume`, `codex exec resume`), so it lands in the same session and its
//! answer shows up here when the agent writes it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde_json::Value;
use shhh_core::connector::{Connector, ConnectorError, EventSink, Outgoing, SendReceipt};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, Participant, ThreadKind};
use shhh_core::{Channel, now_unix};

/// Sessions untouched for longer than this aren't loaded at start.
const RECENT: Duration = Duration::from_secs(30 * 24 * 3600);
/// At most this many sessions are read, newest first.
const MAX_SESSIONS: usize = 80;
/// Messages per session loaded at start; older ones come with "load older".
const START_MESSAGES: usize = 160;
/// A first read of a longer transcript takes only its end (Codex sessions reach hundreds of MB).
const TAIL_BYTES: u64 = 4 << 20;
/// The most read for a transcript's first line.
const HEAD_BYTES: u64 = 4 << 20;
/// A session whose transcript changed this recently, mid-turn, counts as working.
const WORKING_WINDOW: u64 = 120;
/// A finished turn waits on you for this long; after that the session is idle.
const WAITING_WINDOW: u64 = 24 * 3600;
/// How long agents wait before their first read, so mail and messages reconnect first.
const STARTUP_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    ClaudeCode,
    Codex,
    Antigravity,
}

impl Agent {
    pub const ALL: [Agent; 3] = [Agent::ClaudeCode, Agent::Codex, Agent::Antigravity];

    pub fn key(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
            Agent::Antigravity => "antigravity",
        }
    }

    pub fn from_key(k: &str) -> Option<Agent> {
        Agent::ALL.into_iter().find(|a| a.key() == k)
    }

    /// The agent an AI account id names (`ai:claude-code`, `ai:codex`, `ai:antigravity`).
    pub fn from_account(id: &shhh_core::AccountId) -> Option<Agent> {
        (id.channel() == Some(Channel::Ai)).then(|| Agent::from_key(id.who())).flatten()
    }

    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Antigravity => "Antigravity",
        }
    }

    /// Where the agent keeps its interactive transcripts. `SHHH_CLAUDE_PROJECTS` /
    /// `SHHH_CODEX_SESSIONS` / `SHHH_ANTIGRAVITY_BRAIN` point elsewhere (tests).
    /// Antigravity uses `~/.gemini/antigravity-cli/brain` because only `agy` CLI sessions can be
    /// replied to via `agy --resume` (desktop-app sessions are isolated and read-only).
    pub fn root(self) -> Option<PathBuf> {
        let (var, rel) = match self {
            Agent::ClaudeCode => ("SHHH_CLAUDE_PROJECTS", ".claude/projects"),
            Agent::Codex => ("SHHH_CODEX_SESSIONS", ".codex/sessions"),
            Agent::Antigravity => ("SHHH_ANTIGRAVITY_BRAIN", ".gemini/antigravity-cli/brain"),
        };
        if let Some(p) = std::env::var_os(var) {
            return Some(PathBuf::from(p));
        }
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        Some(PathBuf::from(home).join(rel))
    }

    /// All directories where the agent keeps interactive transcripts.
    pub fn roots(self) -> Vec<PathBuf> {
        self.root().into_iter().collect()
    }

    /// Agents with transcripts on this computer.
    pub fn present() -> Vec<Agent> {
        Agent::ALL.into_iter().filter(|a| a.roots().into_iter().any(|r| r.is_dir())).collect()
    }

    /// The command that sends `text` into session `id`.
    fn reply_args(self, id: &str, text: &str) -> (&'static str, Vec<String>) {
        match self {
            Agent::ClaudeCode => ("claude", vec!["-p".into(), "--resume".into(), id.into(), text.into()]),
            Agent::Codex => ("codex", vec!["exec".into(), "resume".into(), id.into(), text.into()]),
            Agent::Antigravity => ("agy", vec!["--resume".into(), id.into(), "-p".into(), text.into()]),
        }
    }
}

// ---- sign-in ---------------------------------------------------------------------------------

/// Nothing to sign in to: the account exists when the agent's transcripts do.
pub struct AgentLogin(pub Agent);

#[async_trait]
impl Login for AgentLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if matches!(input, Some(LoginInput::Cancel)) {
            return LoginStep::Failed { reason: "Cancelled".into() };
        }
        let a = self.0;
        if !a.roots().into_iter().any(|r| r.is_dir()) {
            return LoginStep::Failed { reason: format!("There are no {} sessions on this computer.", a.name()) };
        }
        LoginStep::Done(NewAccount {
            channel: Channel::Ai,
            who: a.key().into(),
            label: a.name().into(),
            handle: "sessions on this computer".into(),
            secret: serde_json::to_vec(&serde_json::json!({ "agent": a.key() })).unwrap_or_default(),
        })
    }
}

// ---- transcripts -----------------------------------------------------------------------------

/// What a session is doing, from the end of its transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Mid-turn: the agent is thinking or running tools.
    Working,
    /// The agent finished its turn; your move.
    Waiting,
    Idle,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Activity::Working => "working",
            Activity::Waiting => "waiting on you",
            Activity::Idle => "idle",
        }
    }

    /// The activity a session's subtitle ends with ("shhh · main · waiting on you").
    pub fn from_subtitle(subtitle: &str) -> Option<Activity> {
        let last = subtitle.rsplit(" · ").next()?;
        [Activity::Working, Activity::Waiting, Activity::Idle].into_iter().find(|a| a.label() == last)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub from_me: bool,
    pub text: String,
    pub at: u64,
}

/// One session's transcript, read as it grows.
#[derive(Default)]
pub struct Session {
    pub id: String,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    /// The last thing in the transcript left the turn open.
    pub mid_turn: bool,
    pub last_at: u64,
    lines: u64,
    offset: u64,
    /// Byte position of `partial`'s start, and of the line being read: line ids come from it,
    /// so they stay the same wherever reading started.
    line_at: u64,
    this_line_at: u64,
    partial: String,
    /// Every message so far, for "load older".
    pub entries: Vec<Entry>,
    /// What was last told to the engine, to send thread changes only.
    shown: Option<(String, String)>,
    /// Tool calls (and their results) read from the current line, in order.
    tools: Vec<Entry>,
}

impl Session {
    fn new(id: String) -> Session {
        Session { id, ..Default::default() }
    }

    /// Feeds bytes appended to the transcript; returns the new messages.
    pub fn feed(&mut self, agent: Agent, bytes: &str) -> Vec<Entry> {
        // Walk the lines in place: draining each one off the front would copy the rest of a
        // half-gigabyte transcript once per line.
        let mut buf = std::mem::take(&mut self.partial);
        buf.push_str(bytes);
        let mut start = 0;
        let mut out = Vec::new();
        while let Some(i) = buf[start..].find('\n') {
            let line = &buf[start..start + i];
            self.this_line_at = self.line_at + start as u64;
            start += i + 1;
            self.lines += 1;
            let line = line.trim();
            // Some writers put a record number before the JSON; read from the first brace.
            let Some(v) = serde_json::from_str::<Value>(line)
                .ok()
                .or_else(|| serde_json::from_str(&line[line.find('{')?..]).ok())
            else {
                continue;
            };
            let entry = match agent {
                Agent::ClaudeCode => self.claude_line(&v),
                Agent::Codex => self.codex_line(&v),
                Agent::Antigravity => self.antigravity_line(&v),
            };
            let tools = std::mem::take(&mut self.tools);
            for e in entry.into_iter().chain(tools) {
                if e.from_me && self.first_prompt.is_none() {
                    self.first_prompt = Some(e.text.clone());
                }
                // A tool's result arrives after its call: it updates the call's message.
                match self.entries.iter_mut().rev().take(400).find(|x| x.id == e.id) {
                    Some(old) => *old = e.clone(),
                    None => self.entries.push(e.clone()),
                }
                match out.iter_mut().rev().find(|x: &&mut Entry| x.id == e.id) {
                    Some(old) => *old = e,
                    None => out.push(e),
                }
            }
        }
        self.line_at += start as u64;
        self.partial = buf[start..].to_owned();
        out
    }

    fn line_id(&self) -> String {
        format!("{}:{}", self.id, self.this_line_at)
    }

    /// Starts a first read of a long transcript: its first `HEAD_BYTES` for the session's
    /// details and first prompt (the title), then only its last `TAIL_BYTES` for messages.
    fn read_tail(&mut self, agent: Agent, path: &Path, len: u64) -> Vec<Entry> {
        use std::io::Read;
        let mut head = Vec::new();
        if let Ok(f) = std::fs::File::open(path) {
            let _ = f.take(HEAD_BYTES).read_to_end(&mut head);
        }
        let mut probe = Session::new(self.id.clone());
        probe.feed(agent, &String::from_utf8_lossy(&head));
        self.id = probe.id;
        self.cwd = probe.cwd;
        self.branch = probe.branch;
        self.title = probe.title;
        self.first_prompt = probe.first_prompt;
        let from = len - TAIL_BYTES;
        let bytes = read_from(path, from);
        let skip = bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1);
        self.offset = from + bytes.len() as u64;
        self.line_at = from + skip as u64;
        self.partial.clear();
        self.feed(agent, &String::from_utf8_lossy(&bytes[skip..]))
    }

    fn claude_line(&mut self, v: &Value) -> Option<Entry> {
        if v["isSidechain"].as_bool() == Some(true) {
            return None;
        }
        if let Some(c) = v["cwd"].as_str() {
            self.cwd = Some(c.to_owned());
        }
        if let Some(b) = v["gitBranch"].as_str().filter(|b| !b.is_empty()) {
            self.branch = Some(b.to_owned());
        }
        let at = v["timestamp"].as_str().and_then(iso_time);
        if let Some(t) = at {
            self.last_at = self.last_at.max(t);
        }
        let id = v["uuid"].as_str().map(str::to_owned).unwrap_or_else(|| self.line_id());
        match v["type"].as_str().unwrap_or_default() {
            "summary" => {
                self.title = v["summary"].as_str().map(str::to_owned).or(self.title.take());
                None
            }
            "custom-title" | "ai-title" => {
                let t = ["customTitle", "aiTitle", "title"].iter().find_map(|k| v[*k].as_str());
                self.title = t.map(str::to_owned).or(self.title.take());
                None
            }
            "user" => {
                self.mid_turn = true;
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                    let Some(tid) = b["tool_use_id"].as_str() else { continue };
                    let output = match &b["content"] {
                        Value::String(s) => s.clone(),
                        c => content_text(c, &["text"]),
                    };
                    self.tool_result(tid, &output, b["is_error"].as_bool() == Some(true));
                }
                if v["isMeta"].as_bool() == Some(true)
                    || v["isCompactSummary"].as_bool() == Some(true)
                    || v["isVisibleInTranscriptOnly"].as_bool() == Some(true)
                {
                    return None;
                }
                let text = content_text(&v["message"]["content"], &["text"]);
                let text = text.trim();
                if text.is_empty() || is_injected(text) {
                    return None;
                }
                let text = spoken(text);
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: true, text, at: at.unwrap_or(self.last_at) })
            }
            "assistant" => {
                let content = &v["message"]["content"];
                let uses_tool = content
                    .as_array()
                    .is_some_and(|b| b.iter().any(|b| b["type"] == "tool_use"));
                let stop = v["message"]["stop_reason"].as_str();
                self.mid_turn = uses_tool || stop == Some("tool_use");
                for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let Some(tid) = b["id"].as_str() else { continue };
                    let (verb, detail) = claude_tool(b["name"].as_str().unwrap_or("Tool"), &b["input"], self.cwd.as_deref());
                    self.tools.push(Entry {
                        id: tid.to_owned(),
                        from_me: false,
                        text: tool_body(&verb, &detail, ""),
                        at: at.unwrap_or(self.last_at),
                    });
                }
                let text = content_text(content, &["text"]);
                let text = text.trim();
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: false, text: text.to_owned(), at: at.unwrap_or(self.last_at) })
            }
            _ => None,
        }
    }

    /// Whether `text` from that side already arrived in this turn. Codex writes each message
    /// twice in some versions (an `event_msg` and a `response_item`) and once in others (Codex
    /// Desktop), so both are read and the second copy dropped.
    fn said_this_turn(&self, from_me: bool, text: &str) -> bool {
        self.entries
            .iter()
            .rev()
            .take_while(|e| e.from_me == from_me)
            .any(|e| e.text.trim() == text.trim())
    }

    fn antigravity_line(&mut self, v: &Value) -> Option<Entry> {
        let at = v["created_at"].as_str().and_then(iso_time);
        if let Some(t) = at {
            self.last_at = self.last_at.max(t);
        }
        let id = v["step_index"]
            .as_u64()
            .map(|n| format!("{}:{n}", self.id))
            .unwrap_or_else(|| self.line_id());
        match v["type"].as_str().unwrap_or_default() {
            "USER_INPUT" => {
                if v["source"].as_str() != Some("USER_EXPLICIT") {
                    return None;
                }
                self.mid_turn = true;
                let raw = v["content"].as_str().unwrap_or_default();
                let text = extract_tag(raw, "USER_REQUEST")
                    .unwrap_or_else(|| spoken(raw));
                let text = text.trim();
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: true, text: text.to_owned(), at: at.unwrap_or(self.last_at) })
            }
            "PLANNER_RESPONSE" => {
                let calls = v["tool_calls"].as_array();
                let has_calls = calls.is_some_and(|a| !a.is_empty());
                self.mid_turn = has_calls;
                if let Some(arr) = calls {
                    for (idx, tc) in arr.iter().enumerate() {
                        let name = tc["name"].as_str().unwrap_or("tool");
                        let (verb, detail) = antigravity_tool(name, &tc["args"], self.cwd.as_deref());
                        self.tools.push(Entry {
                            id: format!("{id}:t{idx}"),
                            from_me: false,
                            text: tool_body(&verb, &detail, ""),
                            at: at.unwrap_or(self.last_at),
                        });
                    }
                }
                let text = v["content"].as_str().unwrap_or_default().trim();
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: false, text: text.to_owned(), at: at.unwrap_or(self.last_at) })
            }
            _ => None,
        }
    }

    fn codex_line(&mut self, v: &Value) -> Option<Entry> {
        // Codex Desktop numbers its records ("ordinal") and may wrap the record in an envelope.
        let v = if v["type"].is_string() {
            v
        } else {
            ["item", "record", "rollout_item", "entry", "line"]
                .iter()
                .map(|k| &v[*k])
                .find(|x| x["type"].is_string())
                .unwrap_or(v)
        };
        let entry = self.codex_record(v)?;
        if self.said_this_turn(entry.from_me, &entry.text) {
            return None;
        }
        Some(entry)
    }

    fn codex_record(&mut self, v: &Value) -> Option<Entry> {
        let p = &v["payload"];
        let at = v["timestamp"].as_str().and_then(iso_time);
        if let Some(t) = at {
            self.last_at = self.last_at.max(t);
        }
        let id = self.line_id();
        match (v["type"].as_str().unwrap_or_default(), p["type"].as_str().unwrap_or_default()) {
            ("session_meta", _) => {
                if let Some(i) = p["id"].as_str() {
                    self.id = i.to_owned();
                }
                self.cwd = p["cwd"].as_str().map(str::to_owned).or(self.cwd.take());
                self.branch = p["git"]["branch"].as_str().map(str::to_owned).or(self.branch.take());
                None
            }
            // A goal or name set for the thread is its best title.
            ("event_msg", "thread_goal_updated") | ("event_msg", "thread_name_updated") | ("event_msg", "thread_renamed") => {
                let t = ["title", "name", "goal", "thread_name"]
                    .iter()
                    .find_map(|k| p[*k].as_str().or_else(|| p[*k]["text"].as_str()).or_else(|| p[*k]["title"].as_str()))
                    .map(|t| decode_entities(t).trim().to_owned())
                    .filter(|t| !t.is_empty());
                if t.is_some() {
                    self.title = t;
                }
                None
            }
            ("event_msg", "task_started") => {
                self.mid_turn = true;
                None
            }
            ("event_msg", "task_complete") | ("event_msg", "turn_aborted") => {
                self.mid_turn = false;
                None
            }
            ("event_msg", "user_message") => {
                self.mid_turn = true;
                let text = p["message"].as_str().unwrap_or_default().trim();
                if text.is_empty() || is_injected(text) {
                    return None;
                }
                let text = spoken(text);
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: true, text, at: at.unwrap_or(self.last_at) })
            }
            ("event_msg", "agent_message") => {
                let text = p["message"].as_str().unwrap_or_default().trim();
                if text.is_empty() {
                    return None;
                }
                Some(Entry { id, from_me: false, text: text.to_owned(), at: at.unwrap_or(self.last_at) })
            }
            ("response_item", "message") => {
                let from_me = match p["role"].as_str() {
                    Some("user") => true,
                    Some("assistant") => false,
                    _ => return None,
                };
                // Codex Desktop labels each piece: only "user.text" is the person; AGENTS.md and
                // other instructions also arrive as role "user".
                let kinds = &p["internal_chat_message_metadata_passthrough"]["content_item_kinds"];
                if from_me
                    && let Some(k) = kinds.as_array()
                    && !k.iter().any(|k| k == "user.text")
                {
                    return None;
                }
                let text = content_text(&p["content"], &["input_text", "output_text", "text"]);
                let text = text.trim();
                if text.is_empty() || is_injected(text) || text.starts_with("# AGENTS.md instructions") {
                    return None;
                }
                if from_me {
                    self.mid_turn = true;
                    let text = spoken(text);
                    if text.is_empty() {
                        return None;
                    }
                    return Some(Entry { id, from_me, text, at: at.unwrap_or(self.last_at) });
                }
                Some(Entry { id, from_me, text: text.to_owned(), at: at.unwrap_or(self.last_at) })
            }
            // Codex Desktop also reports finished items as events.
            ("event_msg", "item_completed") => {
                let item = &p["item"];
                let from_me = match item["type"].as_str() {
                    Some("UserMessage") => true,
                    Some("AgentMessage") => false,
                    _ => return None,
                };
                let text = content_text(&item["content"], &["text", "Text", "input_text", "output_text"]);
                let text = text.trim();
                if text.is_empty() || is_injected(text) {
                    return None;
                }
                let text = if from_me { spoken(text) } else { text.to_owned() };
                if text.is_empty() {
                    return None;
                }
                if from_me {
                    self.mid_turn = true;
                }
                Some(Entry { id, from_me, text, at: at.unwrap_or(self.last_at) })
            }
            ("response_item", "function_call") | ("response_item", "custom_tool_call") => {
                self.mid_turn = true;
                let call = p["call_id"].as_str().or(p["id"].as_str())?;
                let input = match (&p["arguments"], &p["input"]) {
                    (Value::String(a), _) => serde_json::from_str(a).unwrap_or_else(|_| Value::String(a.clone())),
                    (Value::Null, i) => i.clone(),
                    (a, _) => a.clone(),
                };
                let (verb, detail) = codex_tool(p["name"].as_str().unwrap_or("tool"), &input, self.cwd.as_deref());
                self.tools.push(Entry { id: format!("{}:{call}", self.id), from_me: false, text: tool_body(&verb, &detail, ""), at: at.unwrap_or(self.last_at) });
                None
            }
            ("response_item", "function_call_output") | ("response_item", "custom_tool_call_output") => {
                let call = p["call_id"].as_str()?;
                let raw = match &p["output"] {
                    Value::String(s) => s.clone(),
                    o => o["output"].as_str().or(o["content"].as_str()).map(str::to_owned).unwrap_or_default(),
                };
                // Some versions wrap the output in JSON with its exit code.
                let (out, failed) = match serde_json::from_str::<Value>(&raw) {
                    Ok(v) if v["output"].is_string() => (
                        v["output"].as_str().unwrap_or_default().to_owned(),
                        v["metadata"]["exit_code"].as_i64().is_some_and(|c| c != 0),
                    ),
                    _ => (raw, false),
                };
                let id = format!("{}:{call}", self.id);
                self.tool_result(&id, &out, failed);
                None
            }
            _ => None,
        }
    }

    /// Puts a tool's output on its call's message.
    fn tool_result(&mut self, id: &str, output: &str, failed: bool) {
        let Some(call) = self.entries.iter().rev().take(400).chain(self.tools.iter()).find(|e| e.id == id) else { return };
        let Some(t) = tool_call(&call.text) else { return };
        let verb = if failed { format!("{}!", t.verb.trim_end_matches('!')) } else { t.verb.to_owned() };
        let text = tool_body(&verb, t.detail, output);
        let e = Entry { text, ..call.clone() };
        self.tools.push(e);
    }

    pub fn activity(&self, modified: u64, now: u64) -> Activity {
        let age = now.saturating_sub(modified);
        match (self.mid_turn, age < WORKING_WINDOW) {
            (true, true) => Activity::Working,
            (false, _) if age < WAITING_WINDOW && self.entries.last().is_some_and(|e| !e.from_me) => {
                Activity::Waiting
            }
            _ => Activity::Idle,
        }
    }

    pub fn title(&self) -> String {
        self.title
            .clone()
            .or_else(|| self.first_prompt.as_deref().map(crate::title_from))
            .unwrap_or_else(|| "Session".into())
    }

    pub fn subtitle(&self, activity: Activity) -> String {
        let mut parts = Vec::new();
        if let Some(dir) = self.cwd.as_deref().and_then(|c| Path::new(c).file_name()).and_then(|f| f.to_str()) {
            parts.push(dir.to_owned());
        }
        if let Some(b) = &self.branch {
            parts.push(b.clone());
        }
        parts.push(activity.label().to_owned());
        parts.join(" · ")
    }
}

/// Marks a message body as one tool call of a coding agent, which the window draws as a compact
/// row: `TOOL_MARK verb TAB detail`, then the tool's output on the lines after. A verb ending in
/// `!` failed. The preview of such a message reads "Ran cargo build".
pub const TOOL_MARK: char = shhh_core::model::TOOL_MARK;

/// One tool call, read back from a message body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolCall<'a> {
    /// "Ran", "Read", "Edited", "Searched", or the tool's own name.
    pub verb: &'a str,
    /// The command, file or pattern.
    pub detail: &'a str,
    pub output: &'a str,
    pub failed: bool,
}

/// The tool call a message body holds, if it is one.
pub fn tool_call(body: &str) -> Option<ToolCall<'_>> {
    let rest = body.strip_prefix(TOOL_MARK)?;
    let (head, output) = rest.split_once('\n').unwrap_or((rest, ""));
    let (verb, detail) = head.split_once('\t').unwrap_or((head, ""));
    let failed = verb.ends_with('!');
    Some(ToolCall { verb: verb.trim_end_matches('!'), detail, output, failed })
}

/// Longest tool output kept: its head and tail.
const TOOL_HEAD: usize = 6000;
const TOOL_TAIL: usize = 2000;

fn tool_body(verb: &str, detail: &str, output: &str) -> String {
    let detail: String = detail.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
    let output = output.trim_end();
    let output = if output.len() > TOOL_HEAD + TOOL_TAIL {
        let head = output.char_indices().take_while(|(i, _)| *i < TOOL_HEAD).last().map_or(0, |(i, c)| i + c.len_utf8());
        let mut tail = output.len() - TOOL_TAIL;
        while !output.is_char_boundary(tail) {
            tail += 1;
        }
        let cut = output[head..tail].lines().count();
        format!("{}\n… {cut} more lines …\n{}", &output[..head], &output[tail..])
    } else {
        output.to_owned()
    };
    if output.is_empty() { format!("{TOOL_MARK}{verb}\t{detail}") } else { format!("{TOOL_MARK}{verb}\t{detail}\n{output}") }
}

/// A path as the session sees it: relative to its folder when inside it.
fn short_path(p: &str, cwd: Option<&str>) -> String {
    if let Some(c) = cwd
        && let Some(rest) = p.strip_prefix(c)
        && let Some(rest) = rest.strip_prefix('/')
    {
        return rest.to_owned();
    }
    p.to_owned()
}

/// What a Claude Code tool call did, in a word, and on what.
fn claude_tool(name: &str, input: &Value, cwd: Option<&str>) -> (String, String) {
    let s = |k: &str| input[k].as_str().unwrap_or_default().to_owned();
    let path = |k: &str| short_path(input[k].as_str().unwrap_or_default(), cwd);
    let name = name.rsplit("__").next().unwrap_or(name);
    match name {
        "Bash" | "BashOutput" => ("Ran".into(), s("command")),
        "Read" => ("Read".into(), path("file_path")),
        "Edit" | "MultiEdit" | "NotebookEdit" => ("Edited".into(), if input["file_path"].is_string() { path("file_path") } else { path("notebook_path") }),
        "Write" => ("Wrote".into(), path("file_path")),
        "Grep" => ("Searched".into(), s("pattern")),
        "Glob" => ("Listed".into(), s("pattern")),
        "LS" => ("Listed".into(), path("path")),
        "WebFetch" => ("Fetched".into(), s("url")),
        "WebSearch" => ("Searched the web".into(), s("query")),
        "Task" | "Agent" => ("Started an agent".into(), s("description")),
        "TodoWrite" => ("Updated the plan".into(), String::new()),
        "Skill" => ("Used skill".into(), s("skill")),
        _ => {
            let first = input.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.replace('_', " "), first.to_owned())
        }
    }
}

/// Extracts `<TAG>...</TAG>` body from an Antigravity user prompt.
fn extract_tag(raw: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = raw.find(&open)? + open.len();
    let end = raw[start..].find(&close)?;
    Some(raw[start..start + end].trim().to_owned())
}

/// What an Antigravity tool call did, in a word, and on what.
fn antigravity_tool(name: &str, args: &Value, cwd: Option<&str>) -> (String, String) {
    let s = |k: &str| {
        args[k]
            .as_str()
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .to_owned()
    };
    let path = |k: &str| short_path(&s(k), cwd);
    match name {
        "run_command" => ("Ran".into(), s("CommandLine")),
        "read_file" => ("Read".into(), path("Path")),
        "edit_file" => ("Edited".into(), path("Path")),
        "write_file" => ("Wrote".into(), path("Path")),
        "search_web" => ("Searched the web".into(), s("query")),
        "invoke_subagent" => ("Started an agent".into(), s("Role")),
        "update_focus" | "update_steps" => ("Updated status".into(), s("focus")),
        _ => {
            let first = args.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.replace('_', " "), first.trim_matches('"').to_owned())
        }
    }
}

/// What a Codex tool call did, in a word, and on what.
fn codex_tool(name: &str, input: &Value, cwd: Option<&str>) -> (String, String) {
    let command = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                // ["bash", "-lc", "the command"] is the command itself.
                match parts.as_slice() {
                    [sh, flag, cmd] if sh.ends_with("sh") && flag.starts_with('-') => (*cmd).to_owned(),
                    _ => parts.join(" "),
                }
            }
            _ => String::new(),
        }
    };
    match name {
        "shell" | "exec" | "exec_command" | "shell_command" | "local_shell" | "container.exec" => {
            let c = [&input["command"], &input["cmd"], input].into_iter().find(|v| !v.is_null()).map(command).unwrap_or_default();
            ("Ran".into(), c)
        }
        "apply_patch" => {
            let patch = input.as_str().map(str::to_owned).unwrap_or_else(|| command(&input["input"]));
            let files: Vec<String> = patch
                .lines()
                .filter_map(|l| ["*** Update File: ", "*** Add File: ", "*** Delete File: "].iter().find_map(|p| l.strip_prefix(p)))
                .map(|f| short_path(f.trim(), cwd))
                .collect();
            ("Edited".into(), files.join(", "))
        }
        "read_file" | "view_image" => ("Read".into(), short_path(input["path"].as_str().unwrap_or_default(), cwd)),
        "update_plan" => ("Updated the plan".into(), String::new()),
        "web_search" => ("Searched the web".into(), input["query"].as_str().unwrap_or_default().to_owned()),
        _ => {
            let first = input.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.rsplit('.').next().unwrap_or(name).replace('_', " "), first.to_owned())
        }
    }
}

/// Text blocks of a message's content (a string, or an array of typed blocks).
fn content_text(content: &Value, kinds: &[&str]) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"].as_str().is_some_and(|t| kinds.contains(&t)))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// What a person actually said in a prompt that arrived wrapped in markup. Sessions started by
/// another program (a wake with `<message …>` inside, a relay with `<note>`) carry the words in
/// those elements; anything else wrapped in tags is reduced to its text. Plain prompts come back
/// unchanged.
pub fn spoken(text: &str) -> String {
    let decoded = unwrap_harness(&decode_entities(text));
    let text = decoded.trim();
    if !text.starts_with('<') {
        return text.to_owned();
    }
    let mut said: Vec<String> = Vec::new();
    for tag in ["message", "cited", "note"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut rest = text;
        while let Some(i) = rest.find(&open) {
            let after = &rest[i + open.len()..];
            // `<messages>` or `<notes>` are other elements.
            if !after.starts_with(['>', ' ', '\n', '\t']) {
                rest = after;
                continue;
            }
            let Some(gt) = after.find('>') else { break };
            let body = &after[gt + 1..];
            let Some(end) = body.find(&close) else { break };
            let t = strip_tags(&body[..end]);
            if !t.is_empty() {
                said.push(t);
            }
            rest = &body[end + close.len()..];
        }
        if !said.is_empty() {
            break;
        }
    }
    if said.is_empty() {
        strip_tags(text)
    } else {
        said.join("\n\n")
    }
}

/// HTML entities decoded, also when encoded more than once (`&amp;amp;#34;`).
fn decode_entities(text: &str) -> String {
    let mut s = text.to_owned();
    for _ in 0..4 {
        if !s.contains('&') {
            break;
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            let end = tail[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '#').map(|e| e + 1);
            let decoded = end.filter(|e| tail[*e..].starts_with(';')).and_then(|e| {
                let name = &tail[1..e];
                let c = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => name.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse().ok(),
                    })
                    .and_then(char::from_u32),
                };
                c.map(|c| (c, e + 1))
            });
            match decoded {
                Some((c, len)) => {
                    out.push(c);
                    rest = &tail[len..];
                }
                None => {
                    out.push('&');
                    rest = &tail[1..];
                }
            }
        }
        out.push_str(rest);
        if out == s {
            break;
        }
        s = out;
    }
    s
}

/// A prompt without the lines a harness put in front of what the person asked:
/// `[Local: work on my computer in "/Users/…"]`, `Local session (from a project …)`.
fn unwrap_harness(text: &str) -> String {
    let mut rest = text.trim_start();
    loop {
        if rest.starts_with("[Local:") {
            match rest.find(']') {
                Some(e) => rest = rest[e + 1..].trim_start(),
                None => return String::new(),
            }
        } else if rest.starts_with("Local session (from a project") {
            rest = match rest.find('\n') {
                Some(e) => rest[e + 1..].trim_start(),
                None => "",
            };
        } else {
            return rest.to_owned();
        }
    }
}

/// Text with every `<…>` tag and `<system-reminder>` block removed and common entities decoded.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("<system-reminder>") {
            match tail.find("</system-reminder>") {
                Some(e) => rest = &tail[e + "</system-reminder>".len()..],
                None => rest = "",
            }
            continue;
        }
        match tail.find('>') {
            Some(e) => {
                out.push(' ');
                rest = &tail[e + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    let out = out
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    lines.join("\n").split("\n\n\n").collect::<Vec<_>>().join("\n\n").trim().to_owned()
}

/// Text the agent or its harness put in the user's turn, not something the person typed.
fn is_injected(text: &str) -> bool {
    const TAGS: [&str; 12] = [
        "This session is being continued from a previous conversation",
        "The summarized conversation",
        "Summary of the conversation so far",
        "<command-",
        "<local-command",
        "<system-reminder>",
        "<environment_context>",
        "<user_instructions>",
        "<user-prompt-submit-hook>",
        "<bash-",
        "Caveat: The messages below",
        "[Request interrupted",
    ];
    TAGS.iter().any(|t| text.starts_with(t))
}

/// Unix seconds from an RFC 3339 time (`2026-12-17T08:55:02.123Z`, or with an offset).
pub fn iso_time(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let hms: Vec<i64> = time.get(..8)?.split(':').filter_map(|p| p.parse().ok()).collect();
    if hms.len() != 3 {
        return None;
    }
    let tail = &time[8..];
    let offset = tail
        .find(['+', '-'])
        .map(|i| {
            let sign = if tail[i..].starts_with('-') { -1 } else { 1 };
            let mut p = tail[i + 1..].split(':').map(|x| x.parse::<i64>().unwrap_or(0));
            sign * (p.next().unwrap_or(0) * 3600 + p.next().unwrap_or(0) * 60)
        })
        .unwrap_or(0);
    // Days from 1970-01-01 (Howard Hinnant's days_from_civil).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2] - offset;
    u64::try_from(secs).ok()
}

// ---- the connector ---------------------------------------------------------------------------

struct Tracked {
    session: Session,
    path: PathBuf,
    modified: u64,
}

pub struct AgentConnector {
    agent: Agent,
    root: PathBuf,
    sink: EventSink,
    /// By transcript path.
    sessions: Mutex<HashMap<PathBuf, Tracked>>,
    /// Sent from Shhh and not yet seen in the transcript: (thread, text, outbox id).
    pending: Mutex<Vec<(String, String, String)>>,
}

impl AgentConnector {
    pub fn new(agent: Agent, sink: EventSink) -> Result<AgentConnector, ConnectorError> {
        let root = agent
            .root()
            .ok_or_else(|| ConnectorError::Fatal(format!("Couldn't find {}'s sessions", agent.name())))?;
        Ok(AgentConnector { agent, root, sink, sessions: Mutex::default(), pending: Mutex::default() })
    }

    /// Transcript files with their modification time, newest first.
    fn transcripts(&self) -> Vec<(PathBuf, u64)> {
        fn walk(dir: &Path, depth: u8, out: &mut Vec<(PathBuf, u64)>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let Ok(md) = e.metadata() else { continue };
                if md.is_dir() && depth > 0 {
                    walk(&p, depth - 1, out);
                } else if md.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
                    let m = md
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    out.push((p, m));
                }
            }
        }
        let mut out = Vec::new();
        if self.agent == Agent::Antigravity {
            // Antigravity: brain/<uuid>/.system_generated/logs/transcript.jsonl (desktop + CLI)
            for root in self.agent.roots() {
                if let Ok(rd) = std::fs::read_dir(&root) {
                    for e in rd.flatten() {
                        let p = e.path().join(".system_generated/logs/transcript.jsonl");
                        if let Ok(md) = std::fs::metadata(&p)
                            && md.is_file()
                        {
                            let m = md
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            out.push((p, m));
                        }
                    }
                }
            }
            out.sort_by_key(|(_, m)| std::cmp::Reverse(*m));
            return out;
        }
        // Claude Code: projects/<dir>/<session>.jsonl. Codex: sessions/YYYY/MM/DD/rollout-*.jsonl.
        let depth = match self.agent {
            Agent::ClaudeCode => 1,
            Agent::Codex => 3,
            Agent::Antigravity => 0,
        };
        walk(&self.root, depth, &mut out);
        out.sort_by_key(|(_, m)| std::cmp::Reverse(*m));
        out
    }

    /// Reads what changed since the last look and tells the engine. The reading is plain file
    /// work, so it runs off the async workers and never holds up other accounts.
    async fn scan(self: &Arc<Self>) -> Result<(), ConnectorError> {
        let me = self.clone();
        let events = tokio::task::spawn_blocking(move || me.collect())
            .await
            .map_err(|e| ConnectorError::Fatal(format!("Couldn't read {}'s sessions: {e}", self.agent.name())))?;
        for (i, e) in events.into_iter().enumerate() {
            self.sink.emit(e).await?;
            if i % 64 == 63 {
                tokio::task::yield_now().await;
            }
        }
        Ok(())
    }

    /// The events for what changed since the last look.
    fn collect(&self) -> Vec<Event> {
        let now = now_unix();
        let files = self.transcripts();
        let ag_meta = if self.agent == Agent::Antigravity {
            self.load_antigravity_meta()
        } else {
            HashMap::new()
        };
        let mut events = Vec::new();
        let (found, mut old, mut beyond, mut added, mut empty) = (files.len(), 0, 0, 0, 0);
        let first_look = self.sessions.lock().unwrap().is_empty();
        if first_look && self.agent == Agent::Antigravity {
            // Remove any previously ingested subagent threads from the inbox.
            for (cid, m) in &ag_meta {
                if m.is_subagent {
                    events.push(Event::ThreadGone { thread: cid.clone() });
                }
            }
            // Remove any previously ingested non-interactive Antigravity desktop-app threads.
            if std::env::var_os("SHHH_ANTIGRAVITY_BRAIN").is_none()
                && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            {
                let desktop_brain = PathBuf::from(home).join(".gemini/antigravity/brain");
                let cli_ids: std::collections::HashSet<String> =
                    files.iter().map(|(p, _)| session_id_for(Agent::Antigravity, p)).collect();
                if let Ok(rd) = std::fs::read_dir(desktop_brain) {
                    for e in rd.flatten() {
                        if let Some(id) = e.file_name().to_str()
                            && !cli_ids.contains(id)
                        {
                            events.push(Event::ThreadGone { thread: id.to_owned() });
                        }
                    }
                }
            }
        }
        {
            let mut sessions = self.sessions.lock().unwrap();
            let mut kept = 0usize;
            for (path, modified) in files {
                let sid = session_id_for(self.agent, &path);
                if ag_meta.get(&sid).is_some_and(|m| m.is_subagent) {
                    continue;
                }
                let known = sessions.contains_key(&path);
                // Only the newest sessions, on every look: an old transcript is never taken in
                // later just because it wasn't read at the start.
                if !known && now.saturating_sub(modified) > RECENT.as_secs() {
                    old += 1;
                    continue;
                }
                if !known && kept >= MAX_SESSIONS {
                    beyond += 1;
                    continue;
                }
                kept += 1;

                let Ok(len) = std::fs::metadata(&path).map(|m| m.len()) else { continue };
                let t = sessions.entry(path.clone()).or_insert_with(|| Tracked {
                    session: Session::new(sid.clone()),
                    path: path.clone(),
                    modified,
                });
                t.modified = modified;
                let mut fresh = Vec::new();
                if len < t.session.offset {
                    // Rewritten from the start: read it again.
                    t.session = Session::new(sid);
                }
                if t.session.offset == 0 && len > TAIL_BYTES + HEAD_BYTES {
                    fresh = t.session.read_tail(self.agent, &t.path, len);
                } else if len > t.session.offset {
                    let bytes = read_from(&t.path, t.session.offset);
                    t.session.offset += bytes.len() as u64;
                    fresh = t.session.feed(self.agent, &String::from_utf8_lossy(&bytes));
                }
                let historical = !known;
                if historical && fresh.len() > START_MESSAGES {
                    fresh.drain(..fresh.len() - START_MESSAGES);
                }
                let s = &mut t.session;
                if let Some(meta) = ag_meta.get(&s.id) {
                    if !meta.title.is_empty() {
                        s.title = Some(meta.title.clone());
                    }
                    if meta.project.is_some() {
                        s.cwd = meta.project.clone();
                    }
                    if meta.branch.is_some() {
                        s.branch = meta.branch.clone();
                    }
                }
                if s.entries.is_empty() {
                    if !known {
                        empty += 1;
                    }
                    continue;
                }
                if !known {
                    added += 1;
                }
                let had_fresh = !fresh.is_empty();
                // Messages before the thread, so the newest one becomes the row's preview.
                for e in fresh {
                    let local_id = if e.from_me { self.take_pending(&s.id, &e.text) } else { None };
                    events.push(Event::Message(MessageUpsert {
                        remote_id: e.id,
                        thread: s.id.clone(),
                        sender: (!e.from_me).then(|| self.agent.key().to_owned()),
                        sender_name: if e.from_me { String::new() } else { self.agent.name().into() },
                        from_me: e.from_me,
                        sent_at: e.at.max(1),
                        parts: vec![Part::text(e.text)],
                        status: MessageStatus::Sent,
                        ai: !e.from_me,
                        local_id,
                        historical,
                        ..Default::default()
                    }));
                }
                let activity = s.activity(modified, now);
                let shown = (s.title(), s.subtitle(activity));
                if s.shown.as_ref() != Some(&shown) || had_fresh {
                    events.push(Event::Thread(ThreadUpsert {
                        remote_id: s.id.clone(),
                        kind: ThreadKind::AiChat,
                        title: Some(shown.0.clone()),
                        subtitle: Some(shown.1.clone()),
                        participants: vec![Participant {
                            remote_id: self.agent.key().into(),
                            name: self.agent.name().into(),
                            handle: None,
                            is_me: false,
                        }],
                        last_activity: Some(s.last_at.max(1)),
                        ..Default::default()
                    }));
                    s.shown = Some(shown);
                }
            }
        }
        if first_look || added > 0 {
            tracing::info!(
                agent = self.agent.key(),
                found,
                added,
                empty,
                skipped_old = old,
                skipped_over_cap = beyond,
                events = events.len(),
                "read agent sessions"
            );
        }
        events
    }

    fn take_pending(&self, thread: &str, text: &str) -> Option<String> {
        let mut p = self.pending.lock().unwrap();
        let i = p.iter().position(|(t, body, _)| t == thread && body.trim() == text.trim())?;
        Some(p.remove(i).2)
    }

    fn session_cwd(&self, thread: &str) -> Option<String> {
        self.sessions
            .lock()
            .unwrap()
            .values()
            .find(|t| t.session.id == thread)
            .and_then(|t| t.session.cwd.clone())
    }

    /// Reads Antigravity's `conversation_summaries.db` (read-only) for real titles, project/repo
    /// workspace names, and subagent nesting depth.
    fn load_antigravity_meta(&self) -> HashMap<String, AgMeta> {
        use rusqlite::{Connection, OpenFlags};
        let mut out = HashMap::new();
        for root in self.agent.roots() {
            let Some(parent) = root.parent() else { continue };
            let db_path = parent.join("conversation_summaries.db");
            if !db_path.is_file() {
                continue;
            }
            let Ok(conn) = Connection::open_with_flags(
                &db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            ) else {
                continue;
            };
            let _ = conn.busy_timeout(Duration::from_millis(100));
            let Ok(mut stmt) = conn.prepare(
                "SELECT conversation_id, title, workspace_uris, nesting_depth, parent_conversation_id \
                 FROM conversation_summaries",
            ) else {
                continue;
            };
            let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1).unwrap_or_default(),
                    r.get::<_, String>(2).unwrap_or_default(),
                    r.get::<_, i64>(3).unwrap_or(0),
                    r.get::<_, String>(4).unwrap_or_default(),
                ))
            }) else {
                continue;
            };
            for row in rows.flatten() {
                let (cid, title, uris, depth, parent_id) = row;
                let (project, branch) = parse_workspace_uris(&uris);
                let is_subagent = depth > 0 || !parent_id.trim().is_empty();
                out.insert(
                    cid,
                    AgMeta {
                        title: title.trim().to_owned(),
                        project,
                        branch,
                        is_subagent,
                    },
                );
            }
        }
        out
    }
}

struct AgMeta {
    title: String,
    project: Option<String>,
    branch: Option<String>,
    is_subagent: bool,
}

/// Extracts `(project_path_or_name, optional_branch)` from Antigravity's JSON `workspace_uris`.
fn parse_workspace_uris(raw: &str) -> (Option<String>, Option<String>) {
    let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw) else {
        return (None, None);
    };
    let Some(first) = arr.first().and_then(Value::as_str) else {
        return (None, None);
    };
    let path = first.strip_prefix("file://").unwrap_or(first).trim_end_matches('/');
    if path.is_empty() {
        return (None, None);
    }
    // Worktrees look like `.../.gemini/antigravity/worktrees/<project>/<branch>`.
    if let Some((_, tail)) = path.split_once("/worktrees/") {
        let mut parts = tail.split('/');
        if let (Some(proj), Some(br)) = (parts.next(), parts.next())
            && !proj.is_empty()
        {
            return (Some(proj.to_owned()), (!br.is_empty()).then(|| br.to_owned()));
        }
    }
    (Some(path.to_owned()), None)
}

fn session_id_for(agent: Agent, path: &Path) -> String {
    if agent == Agent::Antigravity {
        // .../<uuid>/.system_generated/logs/transcript.jsonl -> <uuid>
        if let Some(id) = path.ancestors().nth(3).and_then(|p| p.file_name()).and_then(|s| s.to_str()) {
            return id.to_owned();
        }
    }
    stem_id(path)
}

fn stem_id(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    // Codex: rollout-2026-12-17T08-55-02-<uuid>; the uuid is the last 36 characters.
    match stem.strip_prefix("rollout-") {
        Some(rest) if rest.len() >= 36 => rest[rest.len() - 36..].to_owned(),
        _ => stem.to_owned(),
    }
}

fn read_from(path: &Path, offset: u64) -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path)
        && f.seek(SeekFrom::Start(offset)).is_ok()
    {
        let _ = f.read_to_end(&mut buf);
    }
    // Only whole UTF-8: keep a character cut at the end for the next read. A bad byte inside
    // stays (it's read lossily) rather than throwing away everything after it.
    if let Err(e) = std::str::from_utf8(&buf)
        && e.error_len().is_none()
    {
        buf.truncate(e.valid_up_to());
    }
    buf
}

/// Runs `program args…` through the person's login shell, so it finds the same `claude` or
/// `codex` their terminal does (an app opened from the Finder has a bare PATH).
/// `SHHH_CLAUDE_BIN` / `SHHH_CODEX_BIN` name the program directly instead.
fn agent_command(program: &str, args: &[String], cwd: Option<&str>) -> tokio::process::Command {
    let var = format!("SHHH_{}_BIN", program.to_uppercase());
    let direct = std::env::var_os(&var).map(PathBuf::from).or_else(|| {
        if program == "agy" {
            let p = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".gemini/bin/agy"))?;
            p.is_file().then_some(p)
        } else {
            None
        }
    });
    if let Some(bin) = direct {
        let mut c = tokio::process::Command::new(bin);
        c.args(args);
        if let Some(dir) = cwd.filter(|d| Path::new(d).is_dir()) {
            c.current_dir(dir);
        }
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        return c;
    }
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/sh".into() }
    });
    let mut c = tokio::process::Command::new(shell);
    c.arg("-lc").arg(format!("exec {program} \"$@\"")).arg(program).args(args);
    if let Some(dir) = cwd.filter(|d| Path::new(d).is_dir()) {
        c.current_dir(dir);
    }
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    c
}

#[async_trait]
impl Connector for AgentConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        tokio::time::sleep(STARTUP_DELAY).await;
        self.scan().await?;
        loop {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            self.scan().await?;
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        let cwd = self.session_cwd(&out.thread);
        let mut prompt = out.body.clone();
        if !out.attachments.is_empty() {
            if !prompt.is_empty() {
                prompt.push_str("\n\n");
            }
            prompt.push_str("Attached files:");
            for a in &out.attachments {
                prompt.push_str(&format!("\n- {}", a.path));
            }
        }
        let is_new = out.thread_title.is_empty()
            || out.thread_title == crate::NEW_CHAT_TITLE
            || out.thread.bytes().all(|b| b.is_ascii_digit());
        if self.agent == Agent::Antigravity && is_new {
            let args = vec![
                "-p".into(),
                prompt,
                "--output-format".into(),
                "json".into(),
            ];
            let mut cmd = agent_command("agy", &args, cwd.as_deref());
            cmd.stdout(std::process::Stdio::piped());
            let output = cmd
                .output()
                .await
                .map_err(|e| ConnectorError::Fatal(format!("Couldn't start Antigravity: {e}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let first = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no details");
                return Err(ConnectorError::Fatal(format!("Antigravity failed: {first}")));
            }
            let stdout = String::from_utf8_lossy(&output.stdout);
            let parsed: Value = stdout
                .lines()
                .rev()
                .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
                .unwrap_or(Value::Null);
            let cid = parsed["conversation_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let reply = parsed["response"].as_str().unwrap_or_default().trim().to_owned();
            let now = now_unix();
            let target = cid.clone().unwrap_or_else(|| out.thread.clone());
            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: target.clone(),
                    kind: ThreadKind::AiChat,
                    title: Some(crate::title_from(&out.body)),
                    subtitle: Some("waiting on you".into()),
                    participants: vec![Participant {
                        remote_id: self.agent.key().into(),
                        name: self.agent.name().into(),
                        handle: None,
                        is_me: false,
                    }],
                    last_activity: Some(now.max(1)),
                    ..Default::default()
                }))
                .await?;
            if !reply.is_empty() {
                self.sink
                    .emit(Event::Message(MessageUpsert {
                        remote_id: format!("{}-reply", out.local_id),
                        thread: target,
                        sender: Some(self.agent.key().into()),
                        sender_name: self.agent.name().into(),
                        from_me: false,
                        sent_at: now.max(1),
                        parts: vec![Part::text(reply)],
                        status: MessageStatus::Sent,
                        ai: true,
                        ..Default::default()
                    }))
                    .await?;
            }
            return Ok(SendReceipt {
                thread: cid,
                remote_id: Some(out.local_id),
                sent_at: now,
            });
        }
        let (program, args) = self.agent.reply_args(&out.thread, &prompt);
        let mut child = agent_command(program, &args, cwd.as_deref())
            .spawn()
            .map_err(|e| ConnectorError::Fatal(format!("Couldn't start {}: {e}", self.agent.name())))?;
        self.pending.lock().unwrap().push((out.thread.clone(), out.body.clone(), out.local_id.clone()));
        // The answer arrives through the transcript. Only a failure is reported from here.
        let sink = self.sink.clone();
        let (agent, thread, local) = (self.agent, out.thread.clone(), out.local_id.clone());
        tokio::spawn(async move {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                use tokio::io::AsyncReadExt;
                let _ = e.read_to_string(&mut err).await;
            }
            let Ok(status) = child.wait().await else { return };
            if status.success() {
                return;
            }
            tracing::warn!(agent = agent.key(), code = ?status.code(), "agent reply command failed");
            let first = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no details");
            let first: String = first.chars().take(240).collect();
            let missing = status.code() == Some(127);
            let text = if missing {
                format!("Couldn't find the `{}` command. Is {} installed?", agent.reply_args("", "").0, agent.name())
            } else if agent == Agent::Antigravity && err.contains("trajectory not found") {
                "This chat belongs to the Antigravity desktop app, which keeps its sessions separate from the `agy` CLI. Reply in Antigravity, or use an `agy` CLI session to reply from Shhh.".into()
            } else {
                format!("{} didn't take that message: {first}", agent.name())
            };
            let _ = sink
                .emit(Event::Message(MessageUpsert {
                    remote_id: format!("{local}-error"),
                    thread,
                    sender: Some(agent.key().into()),
                    sender_name: agent.name().into(),
                    sent_at: now_unix(),
                    parts: vec![Part::text(text)],
                    status: MessageStatus::Sent,
                    ..Default::default()
                }))
                .await;
        });
        Ok(SendReceipt { thread: None, remote_id: None, sent_at: now_unix() })
    }

    async fn backfill(
        &self,
        thread: &str,
        before: Option<&str>,
        limit: u32,
    ) -> Result<shhh_core::connector::Backfill, ConnectorError> {
        let sessions = self.sessions.lock().unwrap();
        let Some(t) = sessions.values().find(|t| t.session.id == thread) else {
            return Ok(shhh_core::connector::Backfill { messages: Vec::new(), more: false });
        };
        let all = &t.session.entries;
        let end = before.and_then(|b| all.iter().position(|e| e.id == b)).unwrap_or(all.len());
        let start = end.saturating_sub(limit as usize);
        let messages = all[start..end]
            .iter()
            .map(|e| MessageUpsert {
                remote_id: e.id.clone(),
                thread: thread.to_owned(),
                sender: (!e.from_me).then(|| self.agent.key().to_owned()),
                sender_name: if e.from_me { String::new() } else { self.agent.name().into() },
                from_me: e.from_me,
                sent_at: e.at.max(1),
                parts: vec![Part::text(e.text.clone())],
                status: MessageStatus::Sent,
                ai: !e.from_me,
                historical: true,
                ..Default::default()
            })
            .collect();
        Ok(shhh_core::connector::Backfill { messages, more: start > 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn wrapped_prompts_give_what_was_said() {
        let wake = "<wake reason=\"mention\" current-time=\"x\">\n  <project id=\"p\">\n    <thread ts=\"t\">\n      <message trigger=\"true\" from=\"human\" author=\"Z\" id=\"m\">can you also add a test?</message>\n    </thread>\n  </project>\n</wake>";
        assert_eq!(spoken(wake), "can you also add a test?");
        let relay = "<coordinator-relay><relay from=\"coordinator\"><note>Build the &quot;mini&quot; mode.</note></relay></coordinator-relay>";
        assert_eq!(spoken(relay), "Build the \"mini\" mode.");
        assert_eq!(spoken("<foo>hello</foo> world").split_whitespace().collect::<Vec<_>>(), ["hello", "world"]);
        assert_eq!(spoken("fix the build"), "fix the build");
        assert_eq!(
            spoken("[Local: work on my computer in &amp;amp;#34;/Users/z/app&amp;amp;#34;]\nmake the logo &amp;quot;louder&amp;quot;"),
            "make the logo \"louder\""
        );
        assert_eq!(spoken("Local session (from a project chat)\nship it"), "ship it");
        assert_eq!(spoken("Tom &amp; Jerry &#x41; &bogus; & more"), "Tom & Jerry A &bogus; & more");
        assert!(is_injected("This session is being continued from a previous conversation that ran out of context."));
        let mut s = Session::new("s".into());
        let line = serde_json::json!({"type":"user","uuid":"u","message":{"content": wake}}).to_string() + "\n";
        s.feed(Agent::ClaudeCode, &line);
        assert_eq!(s.title(), "can you also add a test?");
    }

    #[test]
    fn reads_a_claude_code_transcript() {
        let t = [
            r#"{"type":"user","sessionId":"s1","uuid":"u1","cwd":"/Users/z/shhh","gitBranch":"main","timestamp":"2026-12-17T08:00:00Z","message":{"role":"user","content":"fix the discord sign-in"}}"#,
            r#"{"type":"assistant","uuid":"a1","timestamp":"2026-12-17T08:00:05Z","message":{"role":"assistant","content":[{"type":"text","text":"Looking at rest.rs."},{"type":"tool_use","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","uuid":"u2","timestamp":"2026-12-17T08:00:06Z","message":{"role":"user","content":[{"type":"tool_result","content":"..."}]}}"#,
            r#"{"type":"assistant","uuid":"x","isSidechain":true,"message":{"content":[{"type":"text","text":"subagent noise"}]}}"#,
            r#"{"type":"user","uuid":"m","isMeta":true,"message":{"content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"assistant","uuid":"a2","timestamp":"2026-12-17T08:01:00Z","message":{"role":"assistant","stop_reason":"end_turn","content":[{"type":"text","text":"Fixed it."}]}}"#,
            r#"{"type":"summary","summary":"Discord sign-in fix","leafUuid":"a2"}"#,
        ];
        let mut s = Session::new("s1".into());
        // Split mid-line to check partial reads.
        let all = t.join("\n") + "\n";
        let (a, b) = all.split_at(150);
        let mut got = s.feed(Agent::ClaudeCode, a);
        got.extend(s.feed(Agent::ClaudeCode, b));
        let texts: Vec<_> = got.iter().map(|e| (e.from_me, e.text.as_str())).collect();
        assert_eq!(texts, vec![(true, "fix the discord sign-in"), (false, "Looking at rest.rs."), (false, "Fixed it.")]);
        assert_eq!(got[0].id, "u1");
        assert_eq!(s.title(), "Discord sign-in fix");
        let now = iso_time("2026-12-17T08:01:10Z").unwrap();
        assert_eq!(s.activity(now - 10, now), Activity::Waiting);
        assert_eq!(s.subtitle(Activity::Waiting), "shhh · main · waiting on you");
    }

    #[test]
    fn a_tool_call_in_flight_is_working() {
        let mut s = Session::new("s".into());
        s.feed(
            Agent::ClaudeCode,
            "{\"type\":\"user\",\"uuid\":\"u\",\"message\":{\"content\":\"go\"}}\n\
             {\"type\":\"assistant\",\"uuid\":\"a\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\"}]}}\n",
        );
        assert_eq!(s.activity(100, 110), Activity::Working);
        assert_eq!(s.activity(100, 100 + WORKING_WINDOW + 1), Activity::Idle);
    }

    #[test]
    fn reads_a_codex_rollout() {
        let t = [
            r#"{"timestamp":"2026-12-17T08:00:00Z","type":"session_meta","payload":{"id":"c-1","cwd":"/Users/z/app","git":{"branch":"dev"}}}"#,
            r#"{"timestamp":"2026-12-17T08:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"<environment_context>...</environment_context>"}}"#,
            r#"{"timestamp":"2026-12-17T08:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"add a test"}}"#,
            r#"{"timestamp":"2026-12-17T08:00:03Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            r#"{"timestamp":"2026-12-17T08:00:09Z","type":"event_msg","payload":{"type":"agent_message","message":"Added one."}}"#,
            r#"{"timestamp":"2026-12-17T08:00:10Z","type":"event_msg","payload":{"type":"task_complete"}}"#,
        ];
        let mut s = Session::new(stem_id(Path::new(
            "/x/rollout-2026-12-17T08-00-00-0199aaaa-bbbb-cccc-dddd-eeeeeeeeeeee.jsonl",
        )));
        assert_eq!(s.id, "0199aaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
        let got = s.feed(Agent::Codex, &(t.join("\n") + "\n"));
        assert_eq!(s.id, "c-1");
        assert_eq!(got.len(), 2);
        assert_eq!(s.title(), "add a test");
        assert_eq!(s.activity(0, 10), Activity::Waiting);
        assert_eq!(s.subtitle(Activity::Waiting), "app · dev · waiting on you");
    }

    #[test]
    fn reads_a_codex_desktop_rollout() {
        // Codex Desktop (0.177.1): numbered records; each message as a response item and an
        // item_completed event; AGENTS.md arrives as role "user".
        let t = [
            r##"{"timestamp":"2026-12-17T08:00:00Z","ordinal":0,"type":"session_meta","payload":{"id":"d-1","session_id":"d-1","cwd":"/Users/z/app","originator":"Codex Desktop","cli_version":"0.177.1","account_scoped":true,"creator_user_id":"u","source":"vscode"}}"##,
            r##"{"timestamp":"2026-12-17T08:00:01Z","ordinal":1,"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}"##,
            r##"{"timestamp":"2026-12-17T08:00:01Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"be good"}]}}"##,
            r##"{"timestamp":"2026-12-17T08:00:01Z","ordinal":3,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /Users/z/app"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["agents_md.instructions"]}}}"##,
            r##"{"timestamp":"2026-12-17T08:00:02Z","ordinal":4,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the build"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["user.text"]}}}"##,
            r##"{"timestamp":"2026-12-17T08:00:02Z","ordinal":5,"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"m1","content":[{"type":"text","text":"fix the build"}]}}}"##,
            r##"{"timestamp":"2026-12-17T08:00:03Z","ordinal":6,"type":"response_item","payload":{"type":"custom_tool_call","call_id":"c","name":"exec","input":"ls"}}"##,
            r##"{"timestamp":"2026-12-17T08:00:09Z","ordinal":7,"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"Text","text":"Fixed."}],"phase":"final"}}}"##,
            r##"{"timestamp":"2026-12-17T08:00:09Z","ordinal":8,"type":"response_item","payload":{"type":"message","role":"assistant","status":"completed","phase":"final","content":[{"type":"output_text","text":"Fixed.","annotations":[]}]}}"##,
            r##"{"timestamp":"2026-12-17T08:00:10Z","ordinal":9,"type":"event_msg","payload":{"type":"task_complete"}}"##,
        ];
        let mut s = Session::new("x".into());
        let got = s.feed(Agent::Codex, &(t.join("\n") + "\n"));
        assert_eq!(s.id, "d-1");
        assert_eq!(got.iter().map(|e| (e.from_me, e.text.as_str())).collect::<Vec<_>>(), [(true, "fix the build"), (false, "\u{2063}Ran\tls"), (false, "Fixed.")]);
        assert_eq!(s.title(), "fix the build");
        assert_eq!(s.activity(0, 10), Activity::Waiting);
        assert_eq!(s.subtitle(Activity::Waiting), "app · waiting on you");
    }

    #[test]
    fn codex_messages_written_twice_show_once() {
        let t = [
            r#"{"timestamp":"2026-12-17T08:00:00Z","type":"session_meta","payload":{"id":"c-2"}}"#,
            r#"{"timestamp":"2026-12-17T08:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]}}"#,
            r#"{"timestamp":"2026-12-17T08:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"continue"}}"#,
            r#"{"timestamp":"2026-12-17T08:00:02Z","type":"event_msg","payload":{"type":"agent_message","message":"Done."}}"#,
            r#"{"timestamp":"2026-12-17T08:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done."}]}}"#,
            r#"7 {"timestamp":"2026-12-17T08:00:03Z","type":"event_msg","payload":{"type":"user_message","message":"continue"}}"#,
        ];
        let mut s = Session::new("x".into());
        let got = s.feed(Agent::Codex, &(t.join("\n") + "\n"));
        assert_eq!(got.iter().map(|e| (e.from_me, e.text.as_str())).collect::<Vec<_>>(), [(true, "continue"), (false, "Done."), (true, "continue")]);
    }

    #[test]
    fn old_sessions_stay_out_on_later_looks_too() {
        let root = std::env::temp_dir().join(format!("shhh-agents-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let day = root.join("2026/12/17");
        std::fs::create_dir_all(&day).unwrap();
        let line = |id: &str| {
            format!(
                "{{\"timestamp\":\"2026-12-17T08:00:00Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n\
                 {{\"timestamp\":\"2026-12-17T08:00:01Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\",\"message\":\"hi {id}\"}}}}\n"
            )
        };
        let fresh = day.join("rollout-new.jsonl");
        std::fs::write(&fresh, line("new")).unwrap();
        let old = day.join("rollout-old.jsonl");
        std::fs::write(&old, line("old")).unwrap();
        let long_ago = SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(long_ago).unwrap();
        // A bad byte inside a transcript doesn't hide the rest of it.
        let mut bytes = line("bad").into_bytes();
        bytes.splice(40..40, [0xff]);
        std::fs::write(day.join("rollout-bad.jsonl"), bytes).unwrap();

        let (sink, _rx) = EventSink::channel(shhh_core::AccountId::new(Channel::Ai, "codex"), 64);
        let c = AgentConnector { agent: Agent::Codex, root: root.clone(), sink, sessions: Mutex::default(), pending: Mutex::default() };
        let threads = |ev: Vec<Event>| {
            let mut t: Vec<String> = ev
                .into_iter()
                .filter_map(|e| if let Event::Thread(t) = e { Some(t.remote_id) } else { None })
                .collect();
            t.sort();
            t
        };
        assert_eq!(threads(c.collect()), ["new", "rollout-bad"]);
        assert!(threads(c.collect()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_huge_transcript_is_read_from_its_end() {
        let root = std::env::temp_dir().join(format!("shhh-agents-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut body = String::from(r#"{"timestamp":"2026-12-17T08:00:00Z","type":"session_meta","payload":{"id":"big","cwd":"/Users/z/app"}}"#);
        body.push('\n');
        let pad = "x".repeat(1000);
        let mut n = 0;
        while body.len() < 12 << 20 {
            n += 1;
            body += &format!(
                "{{\"timestamp\":\"2026-12-17T08:00:01Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"user_message\",\"message\":\"ask {n}\"}}}}\n\
                 {{\"timestamp\":\"2026-12-17T08:00:02Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"pad\":\"{pad}\"}}}}\n"
            );
        }
        let path = root.join("rollout-big.jsonl");
        std::fs::write(&path, &body).unwrap();
        let (sink, _rx) = EventSink::channel(shhh_core::AccountId::new(Channel::Ai, "codex"), 64);
        let c = AgentConnector { agent: Agent::Codex, root: root.clone(), sink, sessions: Mutex::default(), pending: Mutex::default() };
        let started = std::time::Instant::now();
        let ev = c.collect();
        assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
        let texts: Vec<String> = ev
            .iter()
            .filter_map(|e| if let Event::Message(m) = e { Some(shhh_core::model::plain_text(&m.parts)) } else { None })
            .collect();
        assert_eq!(texts.len(), START_MESSAGES);
        assert_eq!(texts.last().unwrap(), &format!("ask {n}"));
        assert!(ev.iter().any(|e| matches!(e, Event::Thread(t) if t.remote_id == "big" && t.title.as_deref() == Some("ask 1"))));
        // Appending later is read from where it left off, with ids by byte position.
        let at = body.len();
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(br#"{"timestamp":"2026-12-17T09:00:00Z","type":"event_msg","payload":{"type":"agent_message","message":"done"}}"#).unwrap();
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"\n").unwrap();
        let ev = c.collect();
        let ids: Vec<String> = ev.iter().filter_map(|e| if let Event::Message(m) = e { Some(m.remote_id.clone()) } else { None }).collect();
        assert_eq!(ids, [format!("big:{at}")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn times() {
        assert_eq!(iso_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_time("2026-12-17T08:55:02.123Z"), Some(1_797_497_702));
        assert_eq!(iso_time("2026-12-17T02:55:02-06:00"), Some(1_797_497_702));
    }
}
