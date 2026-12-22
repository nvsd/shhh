//! What an AI got ready for a conversation's newest message: whether it needs the person, and
//! the reply they can send as it is.

use serde::{Deserialize, Serialize};

/// Written for one message and shown only while that message is the newest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prepared {
    /// Whether the message is waiting on the person at all.
    pub needs: bool,
    /// What it asks of them, in one short line.
    pub ask: Box<str>,
    /// What sending the reply does, for the button ("Send", "Approve push").
    pub verb: Box<str>,
    /// The reply, ready to send. Empty when there is nothing sensible to say for them.
    pub reply: Box<str>,
    /// The answers to choose from, when it asks to pick one.
    pub options: Vec<Choice>,
}

/// One answer to choose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub title: Box<str>,
    pub detail: Box<str>,
    /// What picking it sends.
    pub reply: Box<str>,
}
