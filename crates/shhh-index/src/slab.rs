//! Two-stage 1-bit Hamming + `simsimd` `i8` quantized flat vector slab with Roaring pre-filters.
//!
//! Why flat SIMD instead of HNSW for a personal inbox (<500k messages)?
//! - Zero HNSW graph RAM overhead and zero delete-tombstone recall collapse.
//! - Stage 1 packs each vector into `dims / 64` `u64` words (32x smaller than `f32`) and scans
//!   via hardware XOR + `count_ones()` (`popcnt`).
//! - Stage 2 rescores the top-K candidates using `simsimd::SpatialSimilarity::dot` over the
//!   contiguous `i8` slab (4x smaller than `f32`, ~34–40 GB/s on Apple Silicon NEON).

use std::collections::HashMap;
use roaring::RoaringBitmap;
use shhh_core::Channel;
use simsimd::SpatialSimilarity;

#[derive(Clone, Debug, PartialEq)]
pub struct VectorHit {
    pub seq: u32,
    pub score: f32,
}

#[derive(Clone, Debug)]
pub struct SearchFilter {
    pub channel: Option<Channel>,
    pub account_id: Option<String>,
    pub from_me: Option<bool>,
    /// Minimum cosine similarity (`0.0..=1.0`) required to return a vector hit.
    pub min_score: f32,
}

impl Default for SearchFilter {
    fn default() -> Self {
        Self {
            channel: None,
            account_id: None,
            from_me: None,
            min_score: 0.18,
        }
    }
}

/// Inverted RoaringBitmap filter sets for nanosecond predicate intersection.
#[derive(Default)]
pub struct FilterBitmaps {
    by_channel: HashMap<Channel, RoaringBitmap>,
    by_account: HashMap<String, RoaringBitmap>,
    from_me_yes: RoaringBitmap,
    from_me_no: RoaringBitmap,
}

impl FilterBitmaps {
    pub fn insert(&mut self, seq: u32, channel: Channel, account_id: &str, from_me: bool) {
        self.by_channel.entry(channel).or_default().insert(seq);
        self.by_account.entry(account_id.to_owned()).or_default().insert(seq);
        if from_me {
            self.from_me_yes.insert(seq);
        } else {
            self.from_me_no.insert(seq);
        }
    }

    pub fn remove(&mut self, seq: u32, channel: Channel, account_id: &str, from_me: bool) {
        if let Some(bm) = self.by_channel.get_mut(&channel) {
            bm.remove(seq);
        }
        if let Some(bm) = self.by_account.get_mut(account_id) {
            bm.remove(seq);
        }
        if from_me {
            self.from_me_yes.remove(seq);
        } else {
            self.from_me_no.remove(seq);
        }
    }

    /// Returns `None` if no filter predicates are active; otherwise returns the intersected bitmap.
    pub fn resolve(&self, filter: &SearchFilter) -> Option<RoaringBitmap> {
        let mut acc: Option<RoaringBitmap> = None;

        let mut intersect = |bm: Option<&RoaringBitmap>| {
            match (acc.as_mut(), bm) {
                (None, Some(b)) => acc = Some(b.clone()),
                (None, None) => acc = Some(RoaringBitmap::new()),
                (Some(a), Some(b)) => *a &= b,
                (Some(a), None) => a.clear(),
            }
        };

        if let Some(ch) = filter.channel {
            intersect(self.by_channel.get(&ch));
        }
        if let Some(acct) = filter.account_id.as_deref() {
            intersect(self.by_account.get(acct));
        }
        if let Some(me) = filter.from_me {
            intersect(Some(if me { &self.from_me_yes } else { &self.from_me_no }));
        }
        acc
    }
}

/// Contiguous two-stage quantized vector slab (`u64` 1-bit + `i8` SIMD).
pub struct VectorSlab {
    dims: usize,
    bit_words: usize,
    seqs: Vec<u32>,
    slot_by_seq: HashMap<u32, usize>,
    /// 1-bit sign-quantized bitvectors (`seqs.len() * bit_words`).
    bits: Vec<u64>,
    /// Symmetric int8-quantized vectors (`seqs.len() * dims`).
    i8s: Vec<i8>,
}

impl VectorSlab {
    pub fn new(dims: usize) -> Self {
        assert!(dims >= 64 && dims.is_multiple_of(64), "dims must be a multiple of 64");
        Self {
            dims,
            bit_words: dims / 64,
            seqs: Vec::new(),
            slot_by_seq: HashMap::new(),
            bits: Vec::new(),
            i8s: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.seqs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.seqs.is_empty()
    }

    fn quantize_into(&self, vec: &[f32], bits_out: &mut [u64], i8_out: &mut [i8]) {
        debug_assert_eq!(vec.len(), self.dims);
        bits_out.fill(0);
        for (i, &v) in vec.iter().enumerate() {
            if v >= 0.0 {
                bits_out[i / 64] |= 1_u64 << (i % 64);
            }
            let scaled = (v * 127.0).clamp(-127.0, 127.0).round() as i8;
            i8_out[i] = scaled;
        }
    }

    pub fn upsert(&mut self, seq: u32, vec: &[f32]) {
        assert_eq!(vec.len(), self.dims);
        if let Some(&slot) = self.slot_by_seq.get(&seq) {
            let b_start = slot * self.bit_words;
            let i_start = slot * self.dims;
            let mut b_tmp = vec![0_u64; self.bit_words];
            let mut i_tmp = vec![0_i8; self.dims];
            self.quantize_into(vec, &mut b_tmp, &mut i_tmp);
            self.bits[b_start..b_start + self.bit_words].copy_from_slice(&b_tmp);
            self.i8s[i_start..i_start + self.dims].copy_from_slice(&i_tmp);
            return;
        }

        let slot = self.seqs.len();
        self.seqs.push(seq);
        self.slot_by_seq.insert(seq, slot);
        let b_start = self.bits.len();
        let i_start = self.i8s.len();
        self.bits.resize(b_start + self.bit_words, 0);
        self.i8s.resize(i_start + self.dims, 0);

        let mut b_tmp = vec![0_u64; self.bit_words];
        let mut i_tmp = vec![0_i8; self.dims];
        self.quantize_into(vec, &mut b_tmp, &mut i_tmp);
        self.bits[b_start..].copy_from_slice(&b_tmp);
        self.i8s[i_start..].copy_from_slice(&i_tmp);
    }

    /// O(1) swap-remove: zero tombstones, zero memory leaks!
    pub fn remove(&mut self, seq: u32) {
        let Some(slot) = self.slot_by_seq.remove(&seq) else {
            return;
        };
        let last = self.seqs.len() - 1;
        self.seqs.swap_remove(slot);

        let b_slot = slot * self.bit_words;
        let b_last = last * self.bit_words;
        if slot != last {
            let moved_seq = self.seqs[slot];
            self.slot_by_seq.insert(moved_seq, slot);
            for k in 0..self.bit_words {
                self.bits[b_slot + k] = self.bits[b_last + k];
            }
            let i_slot = slot * self.dims;
            let i_last = last * self.dims;
            for k in 0..self.dims {
                self.i8s[i_slot + k] = self.i8s[i_last + k];
            }
        }
        self.bits.truncate(last * self.bit_words);
        self.i8s.truncate(last * self.dims);
    }

    /// Two-stage search:
    /// 1. 1-bit Hamming distance scan (`XOR` + `count_ones()`) to shortlist `rescore_k` candidates.
    /// 2. `simsimd` `i8` SIMD dot-product rescore for exact ranking.
    pub fn search(
        &self,
        query: &[f32],
        allowed: Option<&RoaringBitmap>,
        min_score: f32,
        limit: usize,
    ) -> Vec<VectorHit> {
        if self.seqs.is_empty() || limit == 0 {
            return Vec::new();
        }
        assert_eq!(query.len(), self.dims);

        let mut q_bits = vec![0_u64; self.bit_words];
        let mut q_i8 = vec![0_i8; self.dims];
        self.quantize_into(query, &mut q_bits, &mut q_i8);

        // Stage 1: ultra-fast 1-bit Hamming shortlist (over-fetch 8x, min 64)
        let shortlist_k = (limit * 8).max(64).min(self.seqs.len());
        let mut stage1: Vec<(u32, usize)> = Vec::with_capacity(self.seqs.len());

        for (slot, &seq) in self.seqs.iter().enumerate() {
            if let Some(bm) = allowed
                && !bm.contains(seq)
            {
                continue;
            }
            let base = slot * self.bit_words;
            let mut hamming: u32 = 0;
            for (a, b) in self.bits[base..base + self.bit_words].iter().zip(q_bits.iter()) {
                hamming += (a ^ b).count_ones();
            }
            stage1.push((hamming, slot));
        }

        if stage1.is_empty() {
            return Vec::new();
        }

        if stage1.len() > shortlist_k {
            stage1.select_nth_unstable_by_key(shortlist_k, |&(h, _)| h);
            stage1.truncate(shortlist_k);
        }

        // Stage 2: simsimd i8 SIMD dot-product rescore
        let scale = 1.0 / (127.0_f32 * 127.0_f32);
        let mut scored: Vec<VectorHit> = stage1
            .into_iter()
            .filter_map(|(_, slot)| {
                let start = slot * self.dims;
                let row = &self.i8s[start..start + self.dims];
                let dot = i8::dot(&q_i8, row).unwrap_or(0.0) as f32 * scale;
                (dot >= min_score).then_some(VectorHit { seq: self.seqs[slot], score: dot })
            })
            .collect();

        scored.sort_by(|a, b| b.score.total_cmp(&a.score));
        scored.truncate(limit);
        scored
    }
}
