//! Reciprocal Rank Fusion (Cormack, Clarke & Büttcher, SIGIR 2009).
//!
//! Merges heterogeneous ranked lists (SQLite FTS5 BM25 + `VectorSlab` SIMD + `nucleo` fuzzy)
//! without requiring score calibration across engines.

use std::collections::HashMap;

/// Default RRF smoothing constant (`k = 60` per Cormack et al.).
pub const DEFAULT_RRF_K: f32 = 60.0;

#[derive(Clone, Debug, PartialEq)]
pub struct FusedHit<Id> {
    pub id: Id,
    pub score: f32,
    /// Bitmask of which ranked lists contributed to this hit.
    pub sources: u8,
}

/// Fuses multiple ranked ID lists (best-first) into one combined ranking.
///
/// Each list can carry an optional weight (e.g. `1.0` for FTS5 BM25, `1.0` for SIMD vector).
pub fn rrf_fuse<Id>(lists: &[(&[Id], f32)], k: f32, limit: usize) -> Vec<FusedHit<Id>>
where
    Id: Eq + std::hash::Hash + Clone,
{
    if limit == 0 {
        return Vec::new();
    }
    let mut scores: HashMap<Id, (f32, u8)> = HashMap::new();

    for (list_idx, (ids, weight)) in lists.iter().enumerate() {
        let bit = if list_idx < 8 { 1_u8 << list_idx } else { 0 };
        for (rank, id) in ids.iter().enumerate() {
            let delta = weight / (k + (rank as f32) + 1.0);
            let entry = scores.entry(id.clone()).or_insert((0.0, 0));
            entry.0 += delta;
            entry.1 |= bit;
        }
    }

    let mut out: Vec<FusedHit<Id>> = scores
        .into_iter()
        .map(|(id, (score, sources))| FusedHit { id, score, sources })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(limit);
    out
}
