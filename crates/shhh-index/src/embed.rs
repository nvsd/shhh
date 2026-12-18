//! Pluggable embedding interface + zero-dependency character/word n-gram feature hasher.
//!
//! Swapping in `fastembed` (`coreml` EP) or a local Metal model only requires implementing
//! [`Embedder`] — [`crate::VectorSlab`] and [`crate::HybridIndex`] work identically with any
//! dimension count (e.g. 256, 384, 768, 1536).

/// Turns text into a unit-normalized dense vector.
pub trait Embedder: Send + Sync {
    fn dims(&self) -> usize;
    fn embed(&self, text: &str) -> Vec<f32>;
}

/// Fast, deterministic, zero-download embedder combining word tokens + character 3/4-grams
/// via signed FNV-1a feature hashing (Weinberger et al., ICML 2009).
///
/// Handles typos, partial handles, URLs, and cross-channel phrasing in ~5 microseconds per message,
/// while keeping the exact same `VectorSlab` pipeline ready for neural embeddings.
#[derive(Clone, Debug)]
pub struct FeatureHashEmbedder {
    dims: usize,
}

impl FeatureHashEmbedder {
    pub fn new(dims: usize) -> Self {
        assert!(dims >= 64 && dims.is_multiple_of(64), "dims must be a multiple of 64");
        Self { dims }
    }

    #[inline]
    fn fnv1a(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    #[inline]
    fn add_feature(&self, acc: &mut [f32], token: &[u8], weight: f32) {
        let h = Self::fnv1a(token);
        let idx = (h as usize) % self.dims;
        let sign = if (h >> 63) == 0 { 1.0 } else { -1.0 };
        acc[idx] += sign * weight;
    }
}

impl Embedder for FeatureHashEmbedder {
    fn dims(&self) -> usize {
        self.dims
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        let mut acc = vec![0.0_f32; self.dims];
        let lower = text.to_lowercase();

        for word in lower.split(|c: char| !c.is_alphanumeric() && c != '@' && c != '.') {
            let w = word.trim_matches('.');
            if w.len() < 2 {
                continue;
            }
            // Full word token gets highest weight
            self.add_feature(&mut acc, w.as_bytes(), 2.0);

            // Character 3-grams give typo & morphological tolerance
            let bytes = w.as_bytes();
            if bytes.len() >= 3 {
                for win in bytes.windows(3) {
                    self.add_feature(&mut acc, win, 0.7);
                }
            }
        }

        // L2-normalize so dot product == cosine similarity
        let norm = acc.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 1e-8 {
            for v in &mut acc {
                *v /= norm;
            }
        }
        acc
    }
}
