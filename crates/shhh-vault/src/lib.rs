//! `shhh-vault`: Zero-knowledge encrypted packfile storage, personal `zstd` dictionaries,
//! and Negentropy-style range-based set reconciliation for Cloudflare R2 & multi-Mac sync.

pub mod dict;
pub mod negentropy;
pub mod pack;

pub use dict::PersonalDict;
pub use negentropy::{RangeFingerprint, RangeRecord, RangeReconciler};
pub use pack::{ChunkRef, PackError, PackManifest, PackStore, VaultKey};
