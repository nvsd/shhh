//! The models the person picked in the notch: which voice model `/talk` uses, and which AI
//! account answers what they type to Shhh. Kept in `choices.json` in the data folder (no
//! secrets: a model name and an account id).

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The voice models a conversation can use, as (model, name for people, short name).
pub const VOICE_MODELS: [(&str, &str, &str); 2] = [
    ("models/gemini-live-duplex-1", "Gemini Live Duplex 1", "Duplex 1"),
    ("models/gemini-4-live", "Gemini 4 Live", "4 Live"),
];

/// What `choices.json` holds, read once: the notch asks on every frame.
static CACHE: Mutex<Option<Choices>> = Mutex::new(None);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Choices {
    /// One of [`VOICE_MODELS`]; `None` is the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Box<str>>,
    /// The AI account that answers typed questions; `None` is the first one connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Box<str>>,
}

fn path() -> PathBuf {
    crate::backend::data_dir().join("choices.json")
}

/// What was picked; nothing picked if the file is missing or unreadable.
pub fn load() -> Choices {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .get_or_insert_with(|| std::fs::read(path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default())
        .clone()
}

/// Saves `choices`. A failure is reported: the pick still holds until Shhh restarts.
pub fn save(choices: &Choices) {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache = Some(choices.clone());
    drop(cache);
    let result = serde_json::to_vec_pretty(choices)
        .map_err(|e| e.to_string())
        .and_then(|raw| std::fs::write(path(), raw).map_err(|e| e.to_string()));
    if let Err(e) = result {
        crate::problems::report(format!("Couldn't save your model choice: {e}"));
    }
}

/// The voice model in use, its name and its short name.
pub fn voice() -> (&'static str, &'static str, &'static str) {
    let picked = load().voice;
    VOICE_MODELS.into_iter().find(|(m, ..)| picked.as_deref() == Some(*m)).unwrap_or(VOICE_MODELS[0])
}
