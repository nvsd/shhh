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
    /// The folder coding agents work in; `None` is the home folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Box<str>>,
    /// The shortcut that opens Shhh from any app, such as `Alt+Space`; `None` is
    /// [`SHORTCUT`]. Read at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<Box<str>>,
}

/// Opens Shhh from any app, unless another was picked.
pub const SHORTCUT: &str = "Alt+Space";

/// The shortcut that opens Shhh.
pub fn shortcut() -> Box<str> {
    load().shortcut.unwrap_or_else(|| SHORTCUT.into())
}

/// The shortcut the way a Mac writes it: `⌥ space`.
pub fn shortcut_keys() -> String {
    let shortcut = shortcut();
    let keys: Vec<&str> = shortcut
        .split('+')
        .map(|key| match key.trim() {
            k if k.eq_ignore_ascii_case("alt") || k.eq_ignore_ascii_case("option") => "⌥",
            k if k.eq_ignore_ascii_case("cmd") || k.eq_ignore_ascii_case("mod") || k.eq_ignore_ascii_case("super") => "⌘",
            k if k.eq_ignore_ascii_case("ctrl") || k.eq_ignore_ascii_case("control") => "⌃",
            k if k.eq_ignore_ascii_case("shift") => "⇧",
            k if k.eq_ignore_ascii_case("space") => "space",
            k => k,
        })
        .collect();
    keys.join(" ")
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

/// The folder coding agents work in: the one picked, while it still exists, else home.
pub fn folder() -> PathBuf {
    let picked = load().folder.map(|f| PathBuf::from(&*f)).filter(|f| f.is_dir());
    picked.unwrap_or_else(home)
}

/// Makes `path` (absolute, `~/…`, or relative to the current folder) the agents' folder.
/// Returns the folder, or why it can't be.
pub fn set_folder(path: &str) -> Result<PathBuf, String> {
    let path = path.trim();
    let wanted = match path.strip_prefix('~') {
        Some(rest) => home().join(rest.trim_start_matches('/')),
        None if path.is_empty() => home(),
        None => folder().join(path),
    };
    let found = wanted.canonicalize().map_err(|_| format!("There's no folder at {}.", wanted.display()))?;
    if !found.is_dir() {
        return Err(format!("{} isn't a folder.", found.display()));
    }
    let mut choices = load();
    choices.folder = Some(found.to_string_lossy().into());
    save(&choices);
    Ok(found)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}
