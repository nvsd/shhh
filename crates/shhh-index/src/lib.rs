//! `shhh-index`: sub-2ms local-first hybrid search & Mini Mode intelligence for Shhh.
//!
//! Combines five high-leverage Rust data structures:
//! - [`VectorSlab`]: two-stage 1-bit Hamming + `simsimd` `i8` SIMD brute-force vector scan
//!   (32x/4x smaller than `f32`, 100% recall at personal-inbox scale, zero HNSW tombstones).
//! - [`FilterBitmaps`]: [`roaring::RoaringBitmap`] inverted filter sets per channel, account,
//!   and `from_me` flag for nanosecond pre-filtering before scoring.
//! - [`MiniPalette`]: `nucleo-matcher` Smith-Waterman fuzzy matcher for 60fps Mini Mode `/` & `@`.
//! - [`rrf_fuse`]: Reciprocal Rank Fusion merging SQLite FTS5 BM25 + SIMD vector + fuzzy hits.
//! - [`SalienceHeap`] & [`ProvenanceDoc`]: lazy exponential-decay urgency queue for Mini Mode
//!   slide-ups and live span-level amber AI provenance tracking.

pub mod draft_ring;
pub mod embed;
pub mod palette;
pub mod provenance;
pub mod rrf;
pub mod salience;
pub mod slab;

pub use draft_ring::{SpeculativeDraft, SpeculativeDraftRing};
pub use embed::{Embedder, FeatureHashEmbedder};
pub use palette::{MiniPalette, PaletteHit, PaletteItem, PaletteKind};
pub use provenance::{ProvenanceDoc, ProvenanceSpan, SpanOrigin};
pub use rrf::{FusedHit, rrf_fuse};
pub use salience::{SalienceEntry, SalienceHeap};
pub use slab::{FilterBitmaps, SearchFilter, VectorHit, VectorSlab};

use std::collections::HashMap;
use shhh_core::{AccountId, Channel, MessageId, ThreadId};

/// Lightweight metadata stored alongside each indexed `messages.seq` row.
#[derive(Clone, Debug)]
pub struct IndexedDoc {
    pub seq: u32,
    pub message_id: MessageId,
    pub thread_id: ThreadId,
    pub account_id: AccountId,
    pub channel: Channel,
    pub sender_name: String,
    pub from_me: bool,
    pub sent_at: u64,
}

/// Unified in-memory hybrid index synchronized incrementally from `shhh-store`'s `messages.seq`.
pub struct HybridIndex {
    embedder: Box<dyn Embedder>,
    slab: VectorSlab,
    filters: FilterBitmaps,
    docs: HashMap<u32, IndexedDoc>,
    high_water_seq: u32,
}

impl HybridIndex {
    /// Creates a new hybrid index backed by the given embedder (default: [`FeatureHashEmbedder`]).
    pub fn new(embedder: Box<dyn Embedder>) -> Self {
        let dims = embedder.dims();
        Self {
            embedder,
            slab: VectorSlab::new(dims),
            filters: FilterBitmaps::default(),
            docs: HashMap::new(),
            high_water_seq: 0,
        }
    }

    /// Creates a hybrid index with the built-in zero-dependency 256-dim [`FeatureHashEmbedder`].
    pub fn with_default_embedder() -> Self {
        Self::new(Box::new(FeatureHashEmbedder::new(256)))
    }

    /// Highest `messages.seq` ingested so far.
    pub fn high_water_seq(&self) -> u32 {
        self.high_water_seq
    }

    /// Total number of indexed messages.
    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Indexes (or re-indexes) a single message row from `shhh-store`.
    pub fn upsert(&mut self, doc: IndexedDoc, text: &str) {
        let seq = doc.seq;
        let combined = if doc.sender_name.is_empty() {
            text.to_owned()
        } else {
            format!("{} {}", doc.sender_name, text)
        };
        let vec = self.embedder.embed(&combined);
        self.slab.upsert(seq, &vec);
        self.filters.insert(seq, doc.channel, &doc.account_id.0, doc.from_me);
        if seq > self.high_water_seq {
            self.high_water_seq = seq;
        }
        self.docs.insert(seq, doc);
    }

    /// Removes a deleted message from the vector slab and filter bitmaps.
    pub fn remove(&mut self, seq: u32) {
        if let Some(doc) = self.docs.remove(&seq) {
            self.slab.remove(seq);
            self.filters.remove(seq, doc.channel, &doc.account_id.0, doc.from_me);
        }
    }

    /// Runs a two-stage 1-bit Hamming + `simsimd` `i8` vector search pre-filtered by Roaring bitmaps.
    pub fn search_vectors(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Vec<(VectorHit, &IndexedDoc)> {
        if query.trim().is_empty() || self.docs.is_empty() || limit == 0 {
            return Vec::new();
        }
        let qvec = self.embedder.embed(query);
        let allowed = self.filters.resolve(filter);
        self.slab
            .search(&qvec, allowed.as_ref(), filter.min_score, limit)
            .into_iter()
            .filter_map(|hit| self.docs.get(&hit.seq).map(|d| (hit, d)))
            .collect()
    }

    /// Looks up indexed metadata by `messages.seq`.
    pub fn doc(&self, seq: u32) -> Option<&IndexedDoc> {
        self.docs.get(&seq)
    }
}
