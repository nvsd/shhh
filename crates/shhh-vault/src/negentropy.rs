//! Negentropy-style Range-Based Set Reconciliation (Meyer, arXiv:2212.13567).
//!
//! Lets two Shhh devices compare `(timestamp, id)` sets in `O(d log(n/d))` bytes by recursively
//! bisecting range fingerprints instead of transferring full message ID lists.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RangeRecord {
    pub timestamp: u64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeFingerprint {
    pub start_ts: u64,
    pub end_ts: u64,
    pub count: usize,
    pub fingerprint: [u8; 16],
}

pub struct RangeReconciler {
    records: Vec<RangeRecord>,
}

impl RangeReconciler {
    pub fn new(mut records: Vec<RangeRecord>) -> Self {
        records.sort();
        records.dedup();
        Self { records }
    }

    /// Computes an order-independent XOR-of-BLAKE3 fingerprint over `[start_ts, end_ts)`.
    pub fn fingerprint(&self, start_ts: u64, end_ts: u64) -> RangeFingerprint {
        let mut xor = [0u8; 16];
        let mut count = 0usize;
        for r in &self.records {
            if r.timestamp >= start_ts && r.timestamp < end_ts {
                let mut h = blake3::Hasher::new();
                h.update(&r.timestamp.to_le_bytes());
                h.update(r.id.as_bytes());
                let digest = h.finalize();
                for (x, d) in xor.iter_mut().zip(digest.as_bytes()) {
                    *x ^= d;
                }
                count += 1;
            }
        }
        RangeFingerprint { start_ts, end_ts, count, fingerprint: xor }
    }

    /// Recursively bisects `[start_ts, end_ts)` against a peer to find `(need_from_peer,
    /// have_for_peer)` IDs while skipping all matching subranges in O(1).
    pub fn reconcile_against(
        &self,
        peer: &RangeReconciler,
        start_ts: u64,
        end_ts: u64,
        leaf_threshold: usize,
    ) -> (Vec<String>, Vec<String>, usize) {
        let mut diff = Diff::default();
        self.bisect(peer, start_ts, end_ts, leaf_threshold.max(1), &mut diff);
        (diff.need, diff.have, diff.rounds)
    }

    fn bisect(
        &self,
        peer: &RangeReconciler,
        start_ts: u64,
        end_ts: u64,
        leaf_threshold: usize,
        diff: &mut Diff,
    ) {
        let Diff { need, have, rounds } = diff;
        *rounds += 1;
        let mine = self.fingerprint(start_ts, end_ts);
        let theirs = peer.fingerprint(start_ts, end_ts);
        if mine.fingerprint == theirs.fingerprint && mine.count == theirs.count {
            return; // entire subrange identical!
        }

        if end_ts.saturating_sub(start_ts) <= 1 || (mine.count <= leaf_threshold && theirs.count <= leaf_threshold) {
            let my_ids: std::collections::HashSet<&str> = self
                .records
                .iter()
                .filter(|r| r.timestamp >= start_ts && r.timestamp < end_ts)
                .map(|r| r.id.as_str())
                .collect();
            let their_ids: std::collections::HashSet<&str> = peer
                .records
                .iter()
                .filter(|r| r.timestamp >= start_ts && r.timestamp < end_ts)
                .map(|r| r.id.as_str())
                .collect();
            for id in &their_ids {
                if !my_ids.contains(id) {
                    need.push((*id).to_owned());
                }
            }
            for id in &my_ids {
                if !their_ids.contains(id) {
                    have.push((*id).to_owned());
                }
            }
            return;
        }

        let mid = start_ts + (end_ts - start_ts) / 2;
        self.bisect(peer, start_ts, mid, leaf_threshold, diff);
        self.bisect(peer, mid, end_ts, leaf_threshold, diff);
    }
}

/// What a reconciliation found so far: IDs to fetch from the peer, IDs to send it, and rounds.
#[derive(Default)]
struct Diff {
    need: Vec<String>,
    have: Vec<String>,
    rounds: usize,
}
