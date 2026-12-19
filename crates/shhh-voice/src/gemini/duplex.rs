//! Conversation through [Gemini Live Duplex 1](https://ai.google.dev/gemini-api/docs/live-api/duplex):
//! a full-duplex model that listens and talks at the same time, on the Live Interactions API
//! (`/v1beta/interactions/live`), not `BidiGenerateContent`.
//!
//! What differs from [`super::GeminiLive`]:
//! - Function calls are asynchronous: the model keeps talking while a tool runs and speaks the
//!   result when its `function_result` arrives.
//! - The microphone streams without a break (the model stalls, and the session ends after 60 s,
//!   without audio). The mic sends silence as samples like any other, so nothing extra is needed.
//! - No typed turns, and no "interrupted" event: the model handles barge-in itself.
//! - The server drains connections now and then; the session reconnects to the same
//!   interaction when it says so.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use tungstenite::Message;

use super::{Credential, GeminiSession, Socket, Up, open, scrub};
use crate::engine::{LiveEngine, LiveEvent, LiveSession, LiveSetup, Wake};

/// The model this engine talks to unless told otherwise.
pub const DUPLEX_MODEL: &str = "gemini-live-duplex-1";
const PATH: &str = "/v1beta/interactions/live";
/// 100 ms of 16 kHz audio: the chunk size the API's own examples send.
const CHUNK: usize = 1600;
/// The most audio kept while the session is still being created (one second).
const PRE_ROLL: usize = 16_000;

/// Gemini Live Duplex 1 as a [`LiveEngine`].
pub struct GeminiDuplex {
    credential: Credential,
    model: Box<str>,
}

impl GeminiDuplex {
    pub fn new(credential: Credential) -> GeminiDuplex {
        GeminiDuplex { credential, model: DUPLEX_MODEL.into() }
    }

    /// Another model on the Live Interactions API, such as `gemini-live-1`.
    pub fn with_model(mut self, model: &str) -> GeminiDuplex {
        self.model = model.trim_start_matches("models/").into();
        self
    }
}

impl LiveEngine for GeminiDuplex {
    fn id(&self) -> &'static str {
        "gemini-live-duplex"
    }

    fn name(&self) -> &'static str {
        "Gemini Live Duplex"
    }

    fn connect(&self, setup: LiveSetup, events: Sender<LiveEvent>, wake: Wake) -> Box<dyn LiveSession> {
        let (tx, rx) = mpsc::channel();
        let (credential, model) = (self.credential.clone(), self.model.clone());
        let report = (events.clone(), wake.clone());
        let spawned = std::thread::Builder::new().name("shhh-gemini-duplex".into()).spawn(move || {
            let why = run(&credential, &model, &setup, &rx, &events, &wake);
            if events.send(LiveEvent::Closed(scrub(&why, credential.secret()))).is_ok() {
                wake();
            }
        });
        if let Err(e) = spawned {
            let (events, wake) = report;
            if events.send(LiveEvent::Closed(format!("Couldn't start Gemini Live Duplex: {e}"))).is_ok() {
                wake();
            }
        }
        let audio = tx.clone();
        Box::new(GeminiSession {
            tx,
            audio: Arc::new(move |pcm: &[i16]| {
                let _ = audio.send(Up::Audio(pcm.to_vec()));
            }),
        })
    }
}

/// Where the session stands with the server.
/// How long the server has to accept a new conversation before Shhh gives up on it.
const CREATE_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

enum Leg {
    /// `interaction.create` was sent at `since`; waiting for the interaction's id.
    Creating { since: std::time::Instant },
    /// Attached to interaction `id`.
    Attached { id: String },
    /// The server is draining this connection: reconnect to `id` once it closes.
    Draining { id: String },
    /// Hung up; reading until the server confirms.
    Closing,
}

/// What one server event means for the session.
enum Read {
    Nothing,
    Created(String),
    Drain,
    End(String),
}

/// Runs one conversation to its end and returns why it ended.
fn run(credential: &Credential, model: &str, setup: &LiveSetup, rx: &Receiver<Up>, events: &Sender<LiveEvent>, wake: &Wake) -> String {
    let mut socket = match open(credential, PATH, false) {
        Ok(socket) => socket,
        Err(why) => return why,
    };
    if let Err(e) = socket.send(Message::text(create(model, setup).to_string())) {
        return format!("Gemini Live Duplex: {e}");
    }
    let mut leg = Leg::Creating { since: std::time::Instant::now() };
    let mut pending: Vec<i16> = Vec::with_capacity(CHUNK * 2);
    // Whose words each open transcript is (`true`: the user's), by transcript id.
    let mut sources: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::new();
    loop {
        // What the app sent.
        loop {
            let up = match rx.try_recv() {
                Ok(up) => up,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => Up::Close,
            };
            let msg = match up {
                Up::Audio(pcm) => {
                    pending.extend_from_slice(&pcm);
                    continue;
                }
                // Duplex 1 takes no typed turns.
                Up::Text(_) => continue,
                Up::ToolResult { id, name, result } => {
                    let is_error = result.get("error").is_some();
                    json!({ "event_type": "function_result", "call_id": id, "name": name, "is_error": is_error, "result": result })
                }
                Up::Close => {
                    leg = Leg::Closing;
                    json!({ "event_type": "interaction.complete" })
                }
            };
            if let Err(e) = socket.send(Message::text(msg.to_string())) {
                return format!("Gemini Live Duplex: {e}");
            }
            if matches!(leg, Leg::Closing) {
                break;
            }
        }
        match leg {
            Leg::Attached { .. } | Leg::Draining { .. } => {
                while pending.len() >= CHUNK {
                    let msg = Message::text(audio(&pending[..CHUNK]));
                    pending.drain(..CHUNK);
                    if let Err(e) = socket.send(msg) {
                        return format!("Gemini Live Duplex: {e}");
                    }
                }
            }
            Leg::Creating { since } if since.elapsed() > CREATE_LIMIT => {
                return "Gemini Live Duplex didn't answer. Check your connection and try again.".to_owned();
            }
            Leg::Creating { .. } if pending.len() > PRE_ROLL => {
                let extra = pending.len() - PRE_ROLL;
                pending.drain(..extra);
            }
            Leg::Creating { .. } | Leg::Closing => {}
        }
        // What the server sent.
        let text = match socket.read() {
            Ok(Message::Text(text)) => text.as_str().to_owned(),
            // The Interactions API sends its JSON events as binary frames.
            Ok(Message::Binary(bytes)) => match String::from_utf8(bytes.to_vec()) {
                Ok(text) => text,
                Err(_) => continue,
            },
            Ok(Message::Close(frame)) => {
                if let Leg::Draining { id } = &leg {
                    match reconnect(credential, id) {
                        Ok(fresh) => {
                            socket = fresh;
                            leg = Leg::Attached { id: id.clone() };
                            continue;
                        }
                        Err(why) => return why,
                    }
                }
                return match (&leg, frame) {
                    (Leg::Closing, _) => "Hung up".to_owned(),
                    (_, Some(f)) if !f.reason.is_empty() => format!("Gemini Live Duplex closed: {}", f.reason),
                    _ => "Gemini Live Duplex closed the conversation".to_owned(),
                };
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                if let Leg::Draining { id } = &leg {
                    match reconnect(credential, id) {
                        Ok(fresh) => {
                            socket = fresh;
                            leg = Leg::Attached { id: id.clone() };
                            continue;
                        }
                        Err(why) => return why,
                    }
                }
                return "Hung up".to_owned();
            }
            Err(e) => return format!("Gemini Live Duplex: {e}"),
        };
        match read(&text, &mut sources, &mut out) {
            Read::Nothing => {}
            Read::Created(id) => {
                if matches!(leg, Leg::Creating { .. }) {
                    leg = Leg::Attached { id };
                }
            }
            Read::Drain => {
                if let Leg::Attached { id } = &leg {
                    leg = Leg::Draining { id: id.clone() };
                }
            }
            Read::End(why) => {
                deliver(&mut out, events, wake);
                return why;
            }
        }
        deliver(&mut out, events, wake);
    }
}

fn deliver(out: &mut Vec<LiveEvent>, events: &Sender<LiveEvent>, wake: &Wake) {
    if out.is_empty() {
        return;
    }
    for event in out.drain(..) {
        let _ = events.send(event);
    }
    wake();
}

/// A fresh connection to interaction `id`, after the server drained the last one.
fn reconnect(credential: &Credential, id: &str) -> Result<Socket, String> {
    let mut socket = open(credential, PATH, false)?;
    let msg = json!({ "event_type": "interaction.connect", "id": id });
    socket.send(Message::text(msg.to_string())).map_err(|e| format!("Gemini Live Duplex: {e}"))?;
    Ok(socket)
}

/// The session: model, instructions, the functions it may call, and its voice.
fn create(model: &str, setup: &LiveSetup) -> Value {
    let mut generation = json!({ "thinking_level": "low" });
    if let Some(voice) = &setup.voice {
        generation["speech_config"] = json!({ "voice": voice });
    }
    let mut msg = json!({ "event_type": "interaction.create", "model": model, "store": false, "generation_config": generation });
    if !setup.instructions.is_empty() {
        msg["system_instruction"] = Value::String(setup.instructions.clone());
    }
    if !setup.functions.is_empty() {
        let tools: Vec<Value> = setup
            .functions
            .iter()
            .map(|f| {
                let mut tool = json!({ "type": "function", "name": f.name, "description": f.description });
                if let Some(params) = super::schema::gemini(&f.parameters) {
                    tool["parameters"] = params;
                }
                tool
            })
            .collect();
        msg["tools"] = Value::Array(tools);
    }
    msg
}

/// 100 ms of the user's voice: mono 16-bit little-endian PCM at 16 kHz.
fn audio(pcm: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(pcm.len() * 2);
    for s in pcm {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    let data = B64.encode(bytes);
    // Built by hand: this goes out ten times a second for the whole call.
    let mut msg = String::with_capacity(data.len() + 48);
    msg.push_str(r#"{"event_type":"input.audio.append","data":""#);
    msg.push_str(&data);
    msg.push_str(r#""}"#);
    msg
}

/// Reads one server event into what it carries.
fn read(text: &str, sources: &mut HashMap<String, bool>, out: &mut Vec<LiveEvent>) -> Read {
    let Ok(ev) = serde_json::from_str::<Value>(text) else { return Read::Nothing };
    let s = |k: &str| ev.get(k).and_then(Value::as_str);
    match s("event_type").unwrap_or_default() {
        "interaction.created" => {
            out.push(LiveEvent::Ready);
            return Read::Created(s("interaction_id").or_else(|| s("id")).unwrap_or_default().to_owned());
        }
        "output.audio.append" => {
            if let Some(bytes) = s("data").and_then(|d| B64.decode(d).ok()) {
                out.push(LiveEvent::Audio(bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()));
            }
        }
        "output.transcript.start" => {
            if let Some(id) = s("transcript_id") {
                sources.insert(id.to_owned(), s("source") == Some("user"));
            }
        }
        "output.transcript.delta" if s("transcription_type") != Some("interim") => {
            let user = s("transcript_id").and_then(|id| sources.get(id).copied()).unwrap_or(s("source") == Some("user"));
            if let Some(t) = s("text").filter(|t| !t.is_empty()) {
                out.push(if user { LiveEvent::UserText(t.to_owned()) } else { LiveEvent::AssistantText(t.to_owned()) });
            }
        }
        "output.transcript.stop" => {
            if let Some(id) = s("transcript_id") {
                sources.remove(id);
            }
        }
        "function_call" => {
            if let (Some(id), Some(name)) = (s("call_id"), s("name")) {
                let args = ev.get("arguments").cloned().unwrap_or(Value::Null);
                out.push(LiveEvent::ToolCall { id: id.to_owned(), name: name.to_owned(), args });
            }
        }
        "interaction.status_update" => match s("status") {
            Some("idle") => out.push(LiveEvent::TurnComplete),
            Some("failed") => return Read::End("Gemini Live Duplex: the conversation failed".into()),
            Some("cancelled" | "completed") => return Read::End("Hung up".into()),
            _ => {}
        },
        "interaction.requires_reconnection" => return Read::Drain,
        "interaction.completed" | "interaction.cancelled" => return Read::End("Hung up".into()),
        "error" => {
            let why = ev.pointer("/error/message").and_then(Value::as_str).or_else(|| s("message")).unwrap_or("error");
            return Read::End(format!("Gemini Live Duplex: {why}"));
        }
        _ => {}
    }
    Read::Nothing
}
