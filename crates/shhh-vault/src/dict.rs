//! Personal per-channel `zstd` dictionaries.
//!
//! Standard compression barely shrinks short (<500 B) SMS and Discord messages. Training a small
//! 16–32 KiB dictionary on a person's own channel corpus shrinks short messages 2x–5x *before*
//! AEAD encryption into SQLite or R2 packfiles.

use std::io;

#[derive(Clone)]
pub struct PersonalDict {
    raw: Vec<u8>,
}

impl PersonalDict {
    /// Trains a `zstd` dictionary of `max_bytes` (e.g. 16_384 or 32_768) from sample messages.
    pub fn train<S: AsRef<[u8]>>(samples: &[S], max_bytes: usize) -> io::Result<Self> {
        let slices: Vec<&[u8]> = samples.iter().map(|s| s.as_ref()).collect();
        let raw = zstd::dict::from_samples(&slices, max_bytes)?;
        Ok(Self { raw })
    }

    pub fn from_bytes(raw: Vec<u8>) -> Self {
        Self { raw }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.raw
    }

    /// Compresses a single short message using this personal dictionary.
    pub fn compress(&self, input: &[u8], level: i32) -> io::Result<Vec<u8>> {
        let mut c = zstd::bulk::Compressor::with_dictionary(level, &self.raw)?;
        c.compress(input)
    }

    /// Decompresses a payload previously compressed with this dictionary.
    pub fn decompress(&self, compressed: &[u8], max_decoded_bytes: usize) -> io::Result<Vec<u8>> {
        let mut d = zstd::bulk::Decompressor::with_dictionary(&self.raw)?;
        d.decompress(compressed, max_decoded_bytes)
    }
}
