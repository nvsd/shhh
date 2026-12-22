//! What else is about the same thing: other conversations whose recent messages share the words
//! that stand out in this one. It only searches what's stored on this Mac; no AI reads anything.

use shhh_core::ThreadId;
use shhh_store::Store;

/// How many related conversations show.
const SHOWN: usize = 2;
/// How many words are looked up.
const WORDS: usize = 8;
/// How many messages each word may bring in. A word that fills this is too common to mean much.
const HITS: u32 = 40;
/// How far back a related message may be, in seconds.
const LATELY: u64 = 21 * 24 * 3_600;
/// How many shared words make something related.
const SHARED: usize = 2;

/// Another conversation, and what it says about the same thing.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub thread: ThreadId,
    pub who: Box<str>,
    pub line: Box<str>,
}

/// Words that say nothing about what a message is about.
const COMMON: &str = " about after again already always another because been before being between both build call came check could
 does doing done down each email even every fine first from give going good great have hello here just know last later like
 look make many maybe message more morning most much need never next only other over please really reply right said same
 sent should some something still such sure take than thank thanks that their them then there these they thing think this
 those through time today tomorrow tonight under until update very want week well were what when where which while will
 with work working would yeah year your yours ";

pub fn find(s: &Store, thread: &ThreadId) -> Vec<Found> {
    let since = shhh_core::now_unix().saturating_sub(LATELY);
    let recent = s.messages(thread, None, 6).unwrap_or_default();
    let mut words: Vec<String> = Vec::with_capacity(WORDS);
    let said = recent.iter().rev().filter(|m| !shhh_core::model::is_tool_call(&m.text));
    for word in said.flat_map(|m| m.text.split(|c: char| !c.is_alphanumeric())) {
        let word = word.to_lowercase();
        if word.chars().count() >= 4 && !COMMON.contains(&format!(" {word} ")) && !words.contains(&word) {
            words.push(word);
            if words.len() == WORDS {
                break;
            }
        }
    }
    // Each other conversation, how many of the words it shares, and its newest message with one.
    let mut found: Vec<(usize, u64, Found)> = Vec::new();
    for word in &words {
        let hits = s.search(word, HITS).unwrap_or_default();
        if hits.len() as u32 == HITS {
            continue;
        }
        let mut counted: Vec<&ThreadId> = Vec::new();
        for hit in hits.iter().filter(|h| h.thread != *thread && h.sent_at >= since) {
            let line = || hit.snippet.replace(['[', ']'], "").split_whitespace().collect::<Vec<_>>().join(" ").into();
            let i = found.iter().position(|(_, _, f)| f.thread == hit.thread).unwrap_or_else(|| {
                found.push((0, hit.sent_at, Found { thread: hit.thread.clone(), who: hit.thread_title.as_str().into(), line: line() }));
                found.len() - 1
            });
            let (shares, at, f) = &mut found[i];
            if hit.sent_at > *at {
                *at = hit.sent_at;
                f.line = line();
            }
            if !counted.contains(&&hit.thread) {
                counted.push(&hit.thread);
                *shares += 1;
            }
        }
    }
    found.retain(|(shares, ..)| *shares >= SHARED);
    found.sort_by_key(|(shares, at, _)| std::cmp::Reverse((*shares, *at)));
    found.into_iter().take(SHOWN).map(|(.., f)| f).collect()
}
