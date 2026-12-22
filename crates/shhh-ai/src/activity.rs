//! What a coding agent's session is doing, and the subtitle that carries it from the connector to
//! the feed: "Shhh · shhh · main · 2 of 5: Build it · working".

use crate::project_thread::Progress;

/// What a session is doing, from the end of its transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Mid-turn: the agent is thinking or running tools.
    Working,
    /// The agent finished its turn; your move.
    Waiting,
    Idle,
    /// A Claude Project's thread that was marked resolved: nobody owes anything.
    Resolved,
}

impl Activity {
    const ALL: [Activity; 4] = [Activity::Working, Activity::Waiting, Activity::Idle, Activity::Resolved];

    pub fn label(self) -> &'static str {
        match self {
            Activity::Working => "working",
            Activity::Waiting => "waiting on you",
            Activity::Idle => "idle",
            Activity::Resolved => "resolved",
        }
    }

    /// The activity a session's subtitle ends with ("shhh · main · waiting on you").
    pub fn from_subtitle(subtitle: &str) -> Option<Activity> {
        let last = subtitle.rsplit(" · ").next()?;
        Activity::ALL.into_iter().find(|a| a.label() == last)
    }
}

/// How far along its checklist a session's subtitle says it is: the part before its activity.
pub fn progress_in(subtitle: &str) -> Option<Progress> {
    let mut parts = subtitle.rsplit(" · ");
    parts.next().filter(|last| Activity::ALL.iter().any(|a| a.label() == *last))?;
    Progress::parse(parts.next()?)
}
