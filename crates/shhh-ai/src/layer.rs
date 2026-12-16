//! The AI layer: three actions that run only when the person asks, and report exactly which
//! messages went to the model.

use shhh_core::connector::ConnectorError;
use shhh_core::model::{HistoryTurn, MessageId};
use shhh_core::ThreadId;
use shhh_sync::EngineHandle;

use crate::providers::{Model, Turn};

/// How many of the latest messages a draft or summary sees.
pub const CONTEXT_MESSAGES: u32 = 40;

/// What an action produced and what it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiResult {
    pub text: String,
    /// Every message that was sent to the model, so the UI can show them.
    pub used: Vec<MessageId>,
}

fn transcript(history: &[HistoryTurn]) -> String {
    let mut s = String::new();
    for h in history {
        let who = if h.from_me { "Me" } else { h.author.as_str() };
        s.push_str(&format!("{who}: {}\n", h.text.replace('\n', "\n  ")));
    }
    s
}

async fn thread_context(
    engine: &EngineHandle,
    thread: &ThreadId,
) -> (String, Vec<HistoryTurn>, Vec<MessageId>) {
    let t = thread.clone();
    engine
        .query(move |s| {
            let title = s.thread(&t).ok().flatten().map(|t| t.title).unwrap_or_default();
            let msgs = s.messages(&t, None, CONTEXT_MESSAGES).unwrap_or_default();
            let ids = msgs.iter().map(|m| m.id.clone()).collect();
            let history = s.history(&t, CONTEXT_MESSAGES).unwrap_or_default();
            (title, history, ids)
        })
        .await
}

/// Writes a reply in the person's voice. The draft goes to the composer, never sent on its own.
pub async fn draft_reply(
    model: &dyn Model,
    engine: &EngineHandle,
    thread: &ThreadId,
    instruction: Option<&str>,
) -> Result<AiResult, ConnectorError> {
    let (title, history, used) = thread_context(engine, thread).await;
    if history.is_empty() {
        return Err(ConnectorError::Fatal("Nothing to reply to yet".into()));
    }
    let system = "You draft replies for the person whose messages are marked \"Me\". Match \
                  their tone, length and language from the conversation. Write only the reply \
                  text: no greeting line unless they use one, no sign-off unless they use one, \
                  no quotes, no commentary.";
    let mut ask = format!("Conversation \"{title}\":\n\n{}\nWrite my next message.", transcript(&history));
    if let Some(i) = instruction.filter(|i| !i.trim().is_empty()) {
        ask.push_str(&format!(" It should: {i}"));
    }
    let text = model.complete(system, &[Turn { user: true, text: ask }], false).await?;
    Ok(AiResult { text: text.trim().to_owned(), used })
}

/// A few lines that say what a long thread is about and what's waiting on the person.
pub async fn summarise(
    model: &dyn Model,
    engine: &EngineHandle,
    thread: &ThreadId,
) -> Result<AiResult, ConnectorError> {
    let (title, history, used) = thread_context(engine, thread).await;
    if history.is_empty() {
        return Err(ConnectorError::Fatal("Nothing to summarise".into()));
    }
    let system = "Summarise conversations for the person marked \"Me\" in at most four short \
                  lines of plain text. Lead with anything they need to answer or do.";
    let ask = format!("Conversation \"{title}\":\n\n{}", transcript(&history));
    let text = model.complete(system, &[Turn { user: true, text: ask }], true).await?;
    Ok(AiResult { text: text.trim().to_owned(), used })
}

const STOPWORDS: &[&str] = &[
    "about", "after", "again", "also", "and", "any", "are", "did", "does", "for", "from", "has",
    "have", "how", "into", "just", "last", "said", "say", "says", "that", "the", "their", "them",
    "then", "there", "they", "this", "was", "what", "when", "where", "which", "who", "why",
    "will", "with", "would", "you", "your",
];

/// Search words from a question.
pub fn keywords(question: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in question.split(|c: char| !c.is_alphanumeric() && c != '@' && c != '.') {
        let w = w.trim_matches('.').to_lowercase();
        if w.chars().count() >= 3 && !STOPWORDS.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Answers a question from the local store: keyword retrieval over every account, the top
/// matches go to the model, the answer cites them.
pub async fn ask_inbox(
    model: &dyn Model,
    engine: &EngineHandle,
    question: &str,
) -> Result<AiResult, ConnectorError> {
    let words = keywords(question);
    let q = question.to_owned();
    let hits = engine
        .query(move |s| {
            let mut hits = s.search(&q, 20).unwrap_or_default();
            for w in &words {
                for h in s.search(w, 10).unwrap_or_default() {
                    if !hits.iter().any(|x| x.message == h.message) {
                        hits.push(h);
                    }
                }
            }
            hits.truncate(30);
            let full: Vec<_> = hits
                .into_iter()
                .filter_map(|h| s.message(&h.message).ok().flatten().map(|m| (h, m)))
                .collect();
            full
        })
        .await;
    if hits.is_empty() {
        return Ok(AiResult { text: "Nothing in your messages matches that.".into(), used: Vec::new() });
    }
    let mut ctx = String::new();
    for (i, (h, m)) in hits.iter().enumerate() {
        let who = if m.from_me { "Me".to_owned() } else { m.sender_name.clone() };
        let body: String = m.text.chars().take(1500).collect();
        ctx.push_str(&format!(
            "[{}] {} · \"{}\" · {} · {}\n{}\n\n",
            i + 1,
            h.channel.name(),
            h.thread_title,
            who,
            m.sent_at,
            body
        ));
    }
    let system = "You answer questions about the person's own messages using only the numbered \
                  excerpts given. Cite excerpts like [2]. If they don't contain the answer, say \
                  so. Timestamps are Unix seconds.";
    let ask = format!("Excerpts:\n\n{ctx}Question: {question}");
    let text = model.complete(system, &[Turn { user: true, text: ask }], false).await?;
    Ok(AiResult {
        text: text.trim().to_owned(),
        used: hits.into_iter().map(|(h, _)| h.message).collect(),
    })
}
