//! Zero-knowledge `FastCDC` + keyed `BLAKE3` + `XChaCha20-Poly1305` multi-MB packfile vault.
//!
//! Designed specifically for Cloudflare R2:
//! - Chunks large blobs/snapshots with FastCDC gear-hash chunking.
//! - Fingerprints chunks using **keyed BLAKE3** (prevents cross-vault hash-oracle probing).
//! - Pads chunks into fixed size buckets before encryption (prevents length side-channel leaks).
//! - Encrypts each chunk with `XChaCha20-Poly1305` using a random 192-bit nonce and chunk-id AAD.
//! - Bundles chunks into immutable multi-MB packfiles + one signed `PackManifest` (`GetObject`,
//!   never `ListObjectsV2` which bills 12x higher on R2).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use fastcdc::v2020::FastCDC;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PackError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("aead encryption/decryption failed")]
    Crypto,
    #[error("missing chunk {0}")]
    MissingChunk(String),
    #[error("corrupt padded payload")]
    CorruptPadding,
}

/// 256-bit master vault key (stored in OS keychain; subkeys derived via BLAKE3 KDF).
#[derive(Clone)]
pub struct VaultKey {
    master: [u8; 32],
}

impl VaultKey {
    pub fn from_bytes(master: [u8; 32]) -> Self {
        Self { master }
    }

    pub fn random() -> Self {
        let mut master = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut master);
        Self { master }
    }

    fn hash_key(&self) -> [u8; 32] {
        blake3::derive_key("shhh-vault-chunk-id-v1", &self.master)
    }

    fn aead_key(&self) -> [u8; 32] {
        blake3::derive_key("shhh-vault-xchacha20-v1", &self.master)
    }

    fn manifest_mac_key(&self) -> [u8; 32] {
        blake3::derive_key("shhh-vault-manifest-mac-v1", &self.master)
    }

    /// Keyed BLAKE3 chunk fingerprint (hex) — identical chunks dedup within one vault only.
    pub fn chunk_id(&self, plaintext: &[u8]) -> String {
        blake3::keyed_hash(&self.hash_key(), plaintext).to_hex().to_string()
    }
}

/// Pads `plaintext` as `[u32_le_len || plaintext || zero_pad]` up to the next 256-byte bucket.
fn pad_bucket(plaintext: &[u8]) -> Vec<u8> {
    let raw_len = 4 + plaintext.len();
    let bucket = ((raw_len + 255) / 256) * 256;
    let mut out = Vec::with_capacity(bucket);
    out.extend_from_slice(&(plaintext.len() as u32).to_le_bytes());
    out.extend_from_slice(plaintext);
    out.resize(bucket, 0);
    out
}

fn unpad_bucket(padded: &[u8]) -> Result<Vec<u8>, PackError> {
    if padded.len() < 4 {
        return Err(PackError::CorruptPadding);
    }
    let len = u32::from_le_bytes(padded[0..4].try_into().unwrap()) as usize;
    if 4 + len > padded.len() {
        return Err(PackError::CorruptPadding);
    }
    Ok(padded[4..4 + len].to_vec())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkRef {
    pub chunk_id: String,
    pub pack_id: String,
    pub offset: u64,
    pub length: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackManifest {
    pub version: u32,
    pub chunks: HashMap<String, ChunkRef>,
    /// Keyed BLAKE3 MAC over canonical manifest payload.
    pub mac: String,
}

/// Local/R2-compatible packfile vault storing encrypted chunks in multi-MB packs + one manifest.
pub struct PackStore {
    root: PathBuf,
    key: VaultKey,
    manifest: PackManifest,
    active_pack: String,
}

impl PackStore {
    pub fn open(root: impl AsRef<Path>, key: VaultKey) -> Result<Self, PackError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("packs"))?;
        let manifest_path = root.join("manifest.json");
        let manifest = if manifest_path.exists() {
            let bytes = fs::read(&manifest_path)?;
            let m: PackManifest = serde_json::from_slice(&bytes)?;
            let expected = Self::compute_mac(&key, m.version, &m.chunks);
            if m.mac != expected {
                return Err(PackError::Crypto);
            }
            m
        } else {
            PackManifest {
                version: 1,
                chunks: HashMap::new(),
                mac: Self::compute_mac(&key, 1, &HashMap::new()),
            }
        };
        Ok(Self {
            root,
            key,
            manifest,
            active_pack: "pack-0001.enc".to_owned(),
        })
    }

    fn compute_mac(key: &VaultKey, version: u32, chunks: &HashMap<String, ChunkRef>) -> String {
        let mut keys: Vec<&String> = chunks.keys().collect();
        keys.sort();
        let mut hasher = blake3::Hasher::new_keyed(&key.manifest_mac_key());
        hasher.update(&version.to_le_bytes());
        for k in keys {
            let c = &chunks[k];
            hasher.update(c.chunk_id.as_bytes());
            hasher.update(c.pack_id.as_bytes());
            hasher.update(&c.offset.to_le_bytes());
            hasher.update(&c.length.to_le_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }

    /// Splits `data` using FastCDC, deduplicates & encrypts new chunks into the active packfile,
    /// and returns the ordered list of `chunk_id`s that reconstruct `data`.
    pub fn put_blob(&mut self, data: &[u8]) -> Result<Vec<String>, PackError> {
        let mut ids = Vec::new();
        if data.len() < 4096 {
            ids.push(self.put_chunk(data)?);
        } else {
            let cdc = FastCDC::new(data, 4096, 16384, 65536);
            for chunk in cdc {
                let slice = &data[chunk.offset..chunk.offset + chunk.length];
                ids.push(self.put_chunk(slice)?);
            }
        }
        self.save_manifest()?;
        Ok(ids)
    }

    fn put_chunk(&mut self, plaintext: &[u8]) -> Result<String, PackError> {
        let cid = self.key.chunk_id(plaintext);
        if self.manifest.chunks.contains_key(&cid) {
            return Ok(cid); // deduplicated!
        }

        let padded = pad_bucket(plaintext);
        let cipher = XChaCha20Poly1305::new((&self.key.aead_key()).into());
        let mut nonce_bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = XNonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, Payload { msg: &padded, aad: cid.as_bytes() })
            .map_err(|_| PackError::Crypto)?;

        // Pack frame: [24-byte nonce || ciphertext]
        let pack_path = self.root.join("packs").join(&self.active_pack);
        let mut file = OpenOptions::new().create(true).append(true).open(&pack_path)?;
        let offset = file.metadata()?.len();
        file.write_all(&nonce_bytes)?;
        file.write_all(&ciphertext)?;
        let length = (24 + ciphertext.len()) as u32;

        self.manifest.chunks.insert(
            cid.clone(),
            ChunkRef {
                chunk_id: cid.clone(),
                pack_id: self.active_pack.clone(),
                offset,
                length,
            },
        );
        Ok(cid)
    }

    /// Reconstructs a blob by fetching and decrypting only its exact packfile byte ranges
    /// (identical to HTTP `Range` GETs against Cloudflare R2).
    pub fn get_blob(&self, chunk_ids: &[String]) -> Result<Vec<u8>, PackError> {
        let cipher = XChaCha20Poly1305::new((&self.key.aead_key()).into());
        let mut out = Vec::new();
        for cid in chunk_ids {
            let cref = self
                .manifest
                .chunks
                .get(cid)
                .ok_or_else(|| PackError::MissingChunk(cid.clone()))?;
            let pack_path = self.root.join("packs").join(&cref.pack_id);
            let mut file = File::open(&pack_path)?;
            file.seek(SeekFrom::Start(cref.offset))?;
            let mut frame = vec![0u8; cref.length as usize];
            file.read_exact(&mut frame)?;
            if frame.len() < 24 {
                return Err(PackError::Crypto);
            }
            let nonce = XNonce::from_slice(&frame[0..24]);
            let padded = cipher
                .decrypt(nonce, Payload { msg: &frame[24..], aad: cid.as_bytes() })
                .map_err(|_| PackError::Crypto)?;
            let plain = unpad_bucket(&padded)?;
            out.extend_from_slice(&plain);
        }
        Ok(out)
    }

    pub fn chunk_count(&self) -> usize {
        self.manifest.chunks.len()
    }

    fn save_manifest(&mut self) -> Result<(), PackError> {
        self.manifest.mac =
            Self::compute_mac(&self.key, self.manifest.version, &self.manifest.chunks);
        let bytes = serde_json::to_vec_pretty(&self.manifest)?;
        fs::write(self.root.join("manifest.json"), bytes)?;
        Ok(())
    }
}
