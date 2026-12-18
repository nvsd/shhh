//! Conversation through the [Gemini Live API](https://ai.google.dev/gemini-api/docs/live-api):
//! one WebSocket carries the user's voice up and the model's voice, transcripts and function
//! calls down. The model hears when the user starts talking over it and says so
//! ([`LiveEvent::Interrupted`]).
//!
//! The session runs on its own thread. The microphone's callback hands it audio through an
//! [`AudioSink`]; it sends 50 ms batches, reads with a short timeout in between, and reports what
//! it reads on the conversation's channel.

mod wire;

use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::engine::{AudioSink, LiveEngine, LiveEvent, LiveSession, LiveSetup, Wake};

const HOST: &str = "generativelanguage.googleapis.com";
const PATH: &str = "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// The Live model the API's own quick start uses.
pub const DEFAULT_MODEL: &str = "models/gemini-live-1";
/// 50 ms of 16 kHz audio: how much the session gathers before it sends.
const BATCH: usize = 800;
/// How long one read waits before the session looks at what it has to send.
const READ_WAIT: Duration = Duration::from_millis(15);

/// Gemini Live as a [`LiveEngine`].
pub struct GeminiLive {
    /// The user's Gemini API key, read from the keychain by the caller.
    key: Arc<str>,
    model: Box<str>,
}

impl GeminiLive {
    pub fn new(key: Arc<str>) -> GeminiLive {
        GeminiLive {
            key,
            model: DEFAULT_MODEL.into(),
        }
    }

    /// Another Live model, such as `models/gemini-4-live`.
    pub fn with_model(mut self, model: &str) -> GeminiLive {
        self.model = model.into();
        self
    }
}

impl LiveEngine for GeminiLive {
    fn id(&self) -> &'static str {
        "gemini-live"
    }

    fn name(&self) -> &'static str {
        "Gemini Live"
    }

    fn connect(
        &self,
        setup: LiveSetup,
        events: Sender<LiveEvent>,
        wake: Wake,
    ) -> Box<dyn LiveSession> {
        let (tx, rx) = mpsc::channel();
        let (key, model) = (self.key.clone(), self.model.clone());
        let report = (events.clone(), wake.clone());
        let spawned = std::thread::Builder::new()
            .name("shhh-gemini-live".into())
            .spawn(move || {
                let why = run(&key, &model, &setup, &rx, &events, &wake);
                if events.send(LiveEvent::Closed(scrub(&why, &key))).is_ok() {
                    wake();
                }
            });
        if let Err(e) = spawned {
            let (events, wake) = report;
            if events
                .send(LiveEvent::Closed(format!(
                    "Couldn't start Gemini Live: {e}"
                )))
                .is_ok()
            {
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

/// What the app sends the session's thread.
enum Up {
    Audio(Vec<i16>),
    Text(String),
    ToolResult {
        id: String,
        name: String,
        result: serde_json::Value,
    },
    Close,
}

struct GeminiSession {
    tx: Sender<Up>,
    audio: AudioSink,
}

impl LiveSession for GeminiSession {
    fn audio_input(&self) -> AudioSink {
        self.audio.clone()
    }

    fn send_text(&mut self, text: &str) {
        let _ = self.tx.send(Up::Text(text.to_owned()));
    }

    fn tool_result(&mut self, id: &str, name: &str, result: serde_json::Value) {
        let _ = self.tx.send(Up::ToolResult {
            id: id.to_owned(),
            name: name.to_owned(),
            result,
        });
    }

    fn close(&mut self) {
        let _ = self.tx.send(Up::Close);
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Where the session's link is.
enum Link {
    /// Sending and reading.
    Open,
    /// A close was sent; reading until the server closes too.
    Closing,
}

/// Runs one conversation to its end and returns why it ended.
fn run(
    key: &str,
    model: &str,
    setup: &LiveSetup,
    rx: &Receiver<Up>,
    events: &Sender<LiveEvent>,
    wake: &Wake,
) -> String {
    let mut socket = match open(key) {
        Ok(socket) => socket,
        Err(why) => return why,
    };
    if let Err(e) = socket.send(Message::text(wire::setup(model, setup).to_string())) {
        return format!("Gemini Live: {e}");
    }
    let mut link = Link::Open;
    let mut pending: Vec<i16> = Vec::with_capacity(BATCH * 2);
    let mut read = Vec::new();
    loop {
        // What the app sent: audio gathers, everything else goes now.
        if let Link::Open = link {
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
                    Up::Text(text) => Message::text(wire::text(&text).to_string()),
                    Up::ToolResult { id, name, result } => {
                        Message::text(wire::tool_result(&id, &name, result).to_string())
                    }
                    Up::Close => {
                        let frame = CloseFrame {
                            code: CloseCode::Normal,
                            reason: "".into(),
                        };
                        let _ = socket.close(Some(frame));
                        link = Link::Closing;
                        break;
                    }
                };
                if let Err(e) = socket.send(msg) {
                    return format!("Gemini Live: {e}");
                }
            }
            if pending.len() >= BATCH && matches!(link, Link::Open) {
                let msg = Message::text(wire::audio(&pending));
                pending.clear();
                pending.shrink_to(BATCH * 4);
                if let Err(e) = socket.send(msg) {
                    return format!("Gemini Live: {e}");
                }
            }
        }
        // What the server sent.
        match socket.read() {
            Ok(Message::Text(text)) => deliver(text.as_str(), &mut read, events, wake),
            Ok(Message::Binary(bytes)) => {
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    deliver(text, &mut read, events, wake);
                }
            }
            Ok(Message::Close(frame)) => {
                return match (link, frame) {
                    (Link::Closing, _) => "Hung up".to_owned(),
                    (Link::Open, Some(f)) if !f.reason.is_empty() => {
                        format!("Gemini Live closed: {}", f.reason)
                    }
                    (Link::Open, _) => "Gemini Live closed the conversation".to_owned(),
                };
            }
            Ok(_) => {}
            // Nothing to read within READ_WAIT: go round and send what gathered.
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return "Hung up".to_owned();
            }
            Err(e) => return format!("Gemini Live: {e}"),
        }
    }
}

fn deliver(text: &str, read: &mut Vec<LiveEvent>, events: &Sender<LiveEvent>, wake: &Wake) {
    wire::read(text, read);
    if read.is_empty() {
        return;
    }
    for event in read.drain(..) {
        let _ = events.send(event);
    }
    wake();
}

/// Connects the WebSocket with the app's shared TLS roots (`net-trust`).
fn open(key: &str) -> Result<Socket, String> {
    let url = format!("wss://{HOST}{PATH}?key={key}");
    let tcp = TcpStream::connect((HOST, 443)).map_err(|e| format!("Couldn't reach Gemini: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let timer = tcp
        .try_clone()
        .map_err(|e| format!("Couldn't reach Gemini: {e}"))?;
    let (socket, _) = tungstenite::client_tls_with_config(
        url.as_str(),
        tcp,
        None,
        net_trust::rustls_client_config().map(tungstenite::Connector::Rustls),
    )
    .map_err(|e| format!("Couldn't connect to Gemini Live: {e}"))?;
    timer
        .set_read_timeout(Some(READ_WAIT))
        .map_err(|e| format!("Gemini Live: {e}"))?;
    Ok(socket)
}

/// Keeps the API key out of anything the user sees or the log keeps.
fn scrub(text: &str, key: &str) -> String {
    if key.is_empty() {
        text.to_owned()
    } else {
        text.replace(key, "…")
    }
}
