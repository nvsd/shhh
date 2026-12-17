//! Fixed-capacity circular ring buffer for pre-warmed speculative amber drafts.
//!
//! When a high-salience message slides up behind Mini Mode, its pre-computed `ProvenanceDoc`
//! amber draft is already waiting here in RAM — and old unused drafts automatically evict so
//! memory stays strictly bounded.

use std::collections::VecDeque;
use shhh_core::ThreadId;
use crate::ProvenanceDoc;

#[derive(Clone, Debug)]
pub struct SpeculativeDraft {
    pub thread: ThreadId,
    pub doc: ProvenanceDoc,
    pub created_at: u64,
}

pub struct SpeculativeDraftRing {
    capacity: usize,
    slots: VecDeque<SpeculativeDraft>,
}

impl SpeculativeDraftRing {
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self { capacity: cap, slots: VecDeque::with_capacity(cap) }
    }

    /// Inserts or refreshes a speculative amber draft, evicting the oldest slot if full.
    pub fn put(&mut self, thread: ThreadId, text: impl Into<String>, now: u64) {
        self.slots.retain(|d| d.thread != thread);
        if self.slots.len() >= self.capacity {
            self.slots.pop_front();
        }
        self.slots.push_back(SpeculativeDraft {
            thread,
            doc: ProvenanceDoc::from_ai(text),
            created_at: now,
        });
    }

    pub fn get(&self, thread: &ThreadId) -> Option<&SpeculativeDraft> {
        self.slots.iter().rev().find(|d| &d.thread == thread)
    }

    pub fn take(&mut self, thread: &ThreadId) -> Option<SpeculativeDraft> {
        let idx = self.slots.iter().position(|d| &d.thread == thread)?;
        self.slots.remove(idx)
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}
