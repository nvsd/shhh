//! Lazy-evaluated exponential-decay salience queue for Mini Mode slide-ups.
//!
//! Avoids writing to SQLite on every timer tick: stores `(base_score, updated_at)` and computes
//! `base_score * exp(-lambda * (now - updated_at))` lazily on query.

use std::collections::HashMap;
use shhh_core::ThreadId;

#[derive(Clone, Debug)]
pub struct SalienceEntry {
    pub thread: ThreadId,
    pub base_score: f64,
    pub updated_at: u64,
}

pub struct SalienceHeap {
    /// Decay rate `ln(2) / half_life_secs`.
    lambda: f64,
    entries: HashMap<ThreadId, SalienceEntry>,
}

impl SalienceHeap {
    /// Creates a decay heap with the given half-life in seconds (e.g., 1800s = 30 min).
    pub fn with_half_life(half_life_secs: f64) -> Self {
        let half_life = half_life_secs.max(1.0);
        Self {
            lambda: std::f64::consts::LN_2 / half_life,
            entries: HashMap::new(),
        }
    }

    /// Computes decayed salience at `now` (Unix seconds).
    #[inline]
    pub fn decayed_score(&self, entry: &SalienceEntry, now: u64) -> f64 {
        let dt = now.saturating_sub(entry.updated_at) as f64;
        entry.base_score * (-self.lambda * dt).exp()
    }

    /// Adds urgency pressure to a thread (first decaying any existing pressure to `now`).
    pub fn bump(&mut self, thread: ThreadId, delta: f64, now: u64) {
        let current = self
            .entries
            .get(&thread)
            .map(|e| self.decayed_score(e, now))
            .unwrap_or(0.0);
        self.entries.insert(
            thread.clone(),
            SalienceEntry {
                thread,
                base_score: (current + delta).max(0.0),
                updated_at: now,
            },
        );
    }

    /// Clears salience when the user reads or replies to a thread.
    pub fn clear(&mut self, thread: &ThreadId) {
        self.entries.remove(thread);
    }

    /// Returns the top-`limit` threads exceeding `min_threshold` at `now`, highest urgency first.
    pub fn top(&self, now: u64, min_threshold: f64, limit: usize) -> Vec<(ThreadId, f64)> {
        let mut ranked: Vec<(ThreadId, f64)> = self
            .entries
            .values()
            .map(|e| (e.thread.clone(), self.decayed_score(e, now)))
            .filter(|(_, s)| *s >= min_threshold)
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked.truncate(limit);
        ranked
    }
}
