//! One line of a conversation as the notch draws it: words, or one thing a coding agent did.

use std::borrow::Cow;

use shhh_ai::project_thread::{Checklist, is_plumbing};

use crate::model::{Msg, MsgKind};

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub mine: bool,
    /// Who said it, in a group ("" otherwise).
    pub who: Box<str>,
    /// When, in Unix seconds (0: not worth saying).
    pub at: u64,
    pub body: Body,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Words(String),
    Step(Step),
    /// The checklist a project's thread keeps, as it wrote it then.
    Plan(Checklist),
}

/// Something a coding agent did.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// "Ran", "Edited".
    pub verb: Box<str>,
    /// The command, file or pattern.
    pub detail: Box<str>,
    pub failed: bool,
    /// What it changed, when it edited a file.
    pub diff: Vec<Change>,
}

/// One line of a code change.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Kept(Box<str>),
    Added(Box<str>),
    Removed(Box<str>),
}

impl Said {
    pub fn new(mine: bool, text: impl Into<String>) -> Said {
        Said { mine, who: "".into(), at: 0, body: Body::Words(text.into()) }
    }

    /// `msg` as it shows, or nothing when it has no words. `group`: messages name their sender.
    pub fn read(msg: &Msg, group: bool) -> Option<Said> {
        let body = match (&msg.kind, shhh_ai::agents::tool_call(&msg.text)) {
            (MsgKind::Tool, Some(t)) if is_plumbing(t.verb) => return None,
            (MsgKind::Tool, Some(t)) if let Some(plan) = Checklist::of_call(t.verb, t.output) => Body::Plan(plan),
            (MsgKind::Tool, Some(t)) => Body::Step(Step {
                verb: t.verb.into(),
                detail: t.detail.into(),
                failed: t.failed,
                diff: shhh_ai::steps::diff(t.output).map(read_diff).unwrap_or_default(),
            }),
            _ => {
                let text = msg.text.trim();
                let files = || msg.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
                let text = if text.is_empty() { files() } else { text.to_owned() };
                if text.is_empty() {
                    return None;
                }
                Body::Words(text)
            }
        };
        let who = if group && !msg.from_me { msg.sender.as_str().into() } else { "".into() };
        Some(Said { mine: msg.from_me, who, at: msg.sent_at, body })
    }

    /// What it says, on one line of the feed.
    pub fn words(&self) -> Cow<'_, str> {
        match &self.body {
            Body::Words(text) => Cow::Borrowed(text),
            Body::Step(step) => Cow::Owned(format!("{} {}", step.verb, step.detail)),
            Body::Plan(plan) => {
                let p = plan.progress();
                Cow::Owned(format!("{} of {} {}", p.done, p.of, p.now))
            }
        }
    }
}

fn read_diff(diff: &str) -> Vec<Change> {
    diff.lines()
        .map(|line| match line.split_at_checked(1) {
            Some(("+", rest)) => Change::Added(rest.into()),
            Some(("-", rest)) => Change::Removed(rest.into()),
            Some((_, rest)) => Change::Kept(rest.into()),
            None => Change::Kept("".into()),
        })
        .collect()
}
