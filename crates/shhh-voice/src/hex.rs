//! Dictation through [Hex](https://github.com/anomalyco/hex), the local speech-to-text app.
//!
//! Hex records the microphone the user chose in Hex with the model the user chose in Hex, sends
//! the words so far, and answers the whole transcript when Shhh finishes. An installed Hex that
//! isn't running is started. The client is `crates/hex-client`, taken from OpenCode Desktop.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};

use hex_client::{Cmd, Heard as HexHeard};

use crate::engine::{Dictation, Heard, Transcriber, Wake};

/// The name Shhh records under, which Hex shows in its history.
const SOURCE: &str = "Shhh";

/// Hex as a [`Transcriber`].
pub struct HexTranscriber {
    /// Hex's data folder, where it writes `local-api.json` while it runs.
    support: PathBuf,
}

impl HexTranscriber {
    /// Hex in its usual data folder: `HEX_APPLICATION_SUPPORT_DIR` if set, else
    /// `~/Library/Application Support/hex` on macOS (`$XDG_DATA_HOME/hex` on Linux).
    pub fn new() -> HexTranscriber {
        HexTranscriber::with_support(default_support())
    }

    /// Hex with its data folder at `support`.
    pub fn with_support(support: PathBuf) -> HexTranscriber {
        HexTranscriber { support }
    }

    /// Whether Hex is installed or running, so the mic button can show only when it can work.
    pub fn present(&self) -> bool {
        hex_client::discovery(&self.support).exists() || hex_client::installed()
    }
}

impl Default for HexTranscriber {
    fn default() -> Self {
        HexTranscriber::new()
    }
}

fn default_support() -> PathBuf {
    if let Some(dir) = std::env::var_os("HEX_APPLICATION_SUPPORT_DIR") {
        return dir.into();
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/hex")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map_or_else(|| home.join(".local/share"), PathBuf::from)
            .join("hex")
    }
}

impl Transcriber for HexTranscriber {
    fn id(&self) -> &'static str {
        "hex"
    }

    fn name(&self) -> &'static str {
        "Hex"
    }

    fn start(&self, heard: Sender<Heard>, wake: Wake) -> Box<dyn Dictation> {
        let (cmds, rx) = mpsc::channel();
        let support = self.support.clone();
        let report = (heard.clone(), wake.clone());
        let spawned = std::thread::Builder::new()
            .name("shhh-hex-dictation".into())
            .spawn(move || {
                let file = hex_client::discovery(&support);
                hex_client::dictate(&file, &support, SOURCE, &rx, &mut |h| {
                    let h = match h {
                        HexHeard::Ready => Heard::Ready,
                        HexHeard::Partial { stable, tentative } => {
                            Heard::Partial { stable, tentative }
                        }
                        HexHeard::Words(words) => Heard::Words(words),
                        HexHeard::Failed(problem) => Heard::Failed(problem.says),
                    };
                    if heard.send(h).is_ok() {
                        wake();
                    }
                });
            });
        match spawned {
            Ok(_) => Box::new(HexDictation { cmds }),
            Err(e) => {
                let (heard, wake) = report;
                if heard
                    .send(Heard::Failed(format!("Couldn't start dictation: {e}")))
                    .is_ok()
                {
                    wake();
                }
                Box::new(Failed)
            }
        }
    }
}

struct HexDictation {
    cmds: Sender<Cmd>,
}

impl Dictation for HexDictation {
    fn stop(&mut self) {
        // A dictation that already ended has dropped its receiver; nothing to finish.
        let _ = self.cmds.send(Cmd::Stop);
    }

    fn cancel(&mut self) {
        let _ = self.cmds.send(Cmd::Cancel);
    }
}

/// A dictation whose thread never started; it already reported why.
struct Failed;

impl Dictation for Failed {
    fn stop(&mut self) {}
    fn cancel(&mut self) {}
}
