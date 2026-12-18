//! Ranking for the `/` commands and the palette, the way launchers do it.
//!
//! A row's score adds four things:
//! - **Match quality** (fzf, VS Code): an exact name beats a prefix, a prefix beats the start of
//!   a later word, then initials ("cu" → Catch Up), then a plain substring, then letters in
//!   order with gaps, which lose a little per gap.
//! - **Frecency** (Firefox, zoxide, Raycast): each past use counts by how recent it is (within
//!   the hour 4, the day 2, the week 1, the month 0.5, older 0.25), summed over the last 16 uses
//!   and log-damped so one habit can't drown a strong match.
//! - **Learned picks** (Alfred's knowledge, Raycast): what you ran after typing this query (or
//!   a shorter start of it) before comes first next time you type it.
//! - **Context**: the caller's own boost, e.g. conversation commands while one is open.
//!
//! Uses are kept in `<data dir>/commands.json` on a real run, and only in memory otherwise.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const KEEP_USES: usize = 16;
const KEEP_QUERIES: usize = 24;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    /// When it ran, newest last.
    uses: Vec<u64>,
    /// How often it ran right after this query was typed.
    picks: BTreeMap<String, u32>,
}

#[derive(Debug, Default)]
pub struct Usage {
    items: BTreeMap<String, Entry>,
    path: Option<PathBuf>,
}

impl Usage {
    /// Uses saved on disk, kept up to date as more come.
    pub fn load(path: PathBuf) -> Usage {
        let items = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Usage { items, path: Some(path) }
    }

    /// `id` ran at `now`, chosen after typing `query`.
    pub fn record(&mut self, id: &str, query: &str, now: u64) {
        let e = self.items.entry(id.to_owned()).or_default();
        e.uses.push(now);
        if e.uses.len() > KEEP_USES {
            e.uses.drain(..e.uses.len() - KEEP_USES);
        }
        let q = query.trim().to_lowercase();
        if !q.is_empty() {
            *e.picks.entry(q).or_default() += 1;
            if e.picks.len() > KEEP_QUERIES {
                // Forget the least picked query.
                if let Some(k) = e.picks.iter().min_by_key(|(_, n)| **n).map(|(k, _)| k.clone()) {
                    e.picks.remove(&k);
                }
            }
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let Ok(bytes) = serde_json::to_vec(&self.items) else { return };
        let path = path.clone();
        std::thread::spawn(move || {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        });
    }

    /// How much, and how lately, `id` has been used.
    pub fn frecency(&self, id: &str, now: u64) -> f32 {
        let Some(e) = self.items.get(id) else { return 0.0 };
        let sum: f32 = e
            .uses
            .iter()
            .map(|&t| match now.saturating_sub(t) {
                a if a < 3_600 => 4.0,
                a if a < 86_400 => 2.0,
                a if a < 7 * 86_400 => 1.0,
                a if a < 30 * 86_400 => 0.5,
                _ => 0.25,
            })
            .sum();
        (1.0 + sum).ln()
    }

    /// How often `id` was picked after typing `query`, or a shorter start of it.
    pub fn learned(&self, id: &str, query: &str) -> f32 {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return 0.0;
        }
        let Some(e) = self.items.get(id) else { return 0.0 };
        let n: u32 = e.picks.iter().filter(|(k, _)| q.starts_with(k.as_str()) || k.starts_with(q.as_str())).map(|(_, n)| *n).sum();
        (1.0 + n as f32).ln()
    }

    /// The whole score; `None` when `query` doesn't match any of `names` (the first name is
    /// the main one, the rest count for a little less).
    pub fn score(&self, id: &str, query: &str, names: &[&str], context: f32, now: u64) -> Option<f32> {
        let q = query.trim();
        let m = if q.is_empty() {
            1.0
        } else {
            names
                .iter()
                .enumerate()
                .filter_map(|(i, n)| fuzzy(q, n).map(|s| if i == 0 { s } else { s * 0.7 }))
                .fold(None, |a: Option<f32>, s| Some(a.map_or(s, |a| a.max(s))))?
        };
        Some(m * 10.0 + self.frecency(id, now) * 2.0 + self.learned(id, q) * 4.0 + context)
    }
}

/// How well `query` matches `text`, from 1 (the same) down to about 0.2 (scattered letters),
/// or `None`.
pub fn fuzzy(query: &str, text: &str) -> Option<f32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(1.0);
    }
    let t_low = text.to_lowercase();
    let qs: String = q.iter().collect();
    let flat: String = t_low.chars().filter(|c| !c.is_whitespace()).collect();
    if flat == qs {
        return Some(1.0);
    }
    if t_low.starts_with(&qs) || flat.starts_with(&qs) {
        return Some(0.9);
    }
    let words: Vec<&str> = t_low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().skip(1).any(|w| w.starts_with(&qs)) {
        return Some(0.8);
    }
    let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if initials.starts_with(&qs) {
        return Some(0.75);
    }
    if t_low.contains(&qs) {
        return Some(0.6);
    }
    // Letters in order: fewer and shorter gaps, and letters on word starts, score higher.
    let t: Vec<char> = t_low.chars().collect();
    let mut qi = 0;
    let mut gaps = 0usize;
    let mut starts = 0usize;
    let mut last: Option<usize> = None;
    for (i, c) in t.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            if i == 0 || !t[i - 1].is_alphanumeric() {
                starts += 1;
            }
            if let Some(l) = last {
                if i > l + 1 {
                    gaps += 1;
                }
            }
            last = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    let s = 0.5 - 0.06 * gaps as f32 + 0.05 * starts as f32;
    Some(s.clamp(0.2, 0.55))
}
