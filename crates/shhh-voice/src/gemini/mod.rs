//! Conversation through the [Gemini Live API](https://ai.google.dev/gemini-api/docs/live-api):
//! one WebSocket carries the user's voice up and the model's voice, transcripts and function
//! calls down. The model hears when the user starts talking over it and says so
//! ([`LiveEvent::Interrupted`]).
//!
//! The session runs on its own thread. The microphone's callback hands it audio through an
//! [`AudioSink`]; it sends 50 ms batches, reads with a short timeout in between, and reports what
//! it reads on the conversation's channel.

mod duplex;
mod schema;
mod wire;

pub use duplex::{DUPLEX_MODEL, GeminiDuplex};

use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::engine::{AudioSink, LiveEngine, LiveEvent, LiveSession, LiveSetup, Wake};

const HOST: &str = "generativelanguage.googleapis.com";
const PATH: &str = "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// The Live model used when the caller doesn't pick one from the API's model list.
pub const DEFAULT_MODEL: &str = "models/gemini-3.1-flash-live-preview";
/// 50 ms of 16 kHz audio: how much the session gathers before it sends.
pub(super) const BATCH: usize = 800;
/// How long one read waits before the session looks at what it has to send.
pub(super) const READ_WAIT: Duration = Duration::from_millis(15);

/// How Shhh proves who it is to Gemini. Both come from the keychain through the caller.
#[derive(Clone)]
pub enum Credential {
    /// An API key from AI Studio.
    Key(Arc<str>),
    /// A Google OAuth access token, billed to `project` when there is one.
    Bearer {
        token: Arc<str>,
        project: Option<Arc<str>>,
    },
}

impl Credential {
    /// What must never show in an error or a log.
    pub(super) fn secret(&self) -> &str {
        match self {
            Credential::Key(key) => key,
            Credential::Bearer { token, .. } => token,
        }
    }
}

/// Gemini Live as a [`LiveEngine`].
pub struct GeminiLive {
    credential: Credential,
    model: Box<str>,
}

impl GeminiLive {
    /// Gemini Live with an API key.
    pub fn new(key: Arc<str>) -> GeminiLive {
        GeminiLive::with_credential(Credential::Key(key))
    }

    pub fn with_credential(credential: Credential) -> GeminiLive {
        GeminiLive {
            credential,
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
        let (credential, model) = (self.credential.clone(), self.model.clone());
        let report = (events.clone(), wake.clone());
        let spawned = std::thread::Builder::new()
            .name("shhh-gemini-live".into())
            .spawn(move || {
                let why = run(&credential, &model, &setup, &rx, &events, &wake);
                if events
                    .send(LiveEvent::Closed(scrub(&why, credential.secret())))
                    .is_ok()
                {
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
pub(super) enum Up {
    Audio(Vec<i16>),
    Text(String),
    ToolResult {
        id: String,
        name: String,
        result: serde_json::Value,
    },
    Close,
}

pub(super) struct GeminiSession {
    pub(super) tx: Sender<Up>,
    pub(super) audio: AudioSink,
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

pub(super) type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Where the session's link is.
enum Link {
    /// Sending and reading.
    Open,
    /// A close was sent; reading until the server closes too.
    Closing,
}

/// Runs one conversation to its end and returns why it ended.
fn run(
    credential: &Credential,
    model: &str,
    setup: &LiveSetup,
    rx: &Receiver<Up>,
    events: &Sender<LiveEvent>,
    wake: &Wake,
) -> String {
    let mut socket = match open(credential, PATH, true) {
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
/// `path` is the endpoint on [`HOST`]. An API key goes in the query when `key_in_query`, else
/// in the `x-goog-api-key` header.
pub(super) fn open(credential: &Credential, path: &str, key_in_query: bool) -> Result<Socket, String> {
    let url = match credential {
        Credential::Key(key) if key_in_query => format!("wss://{HOST}{path}?key={key}"),
        _ => format!("wss://{HOST}{path}"),
    };
    let mut request = url
        .into_client_request()
        .map_err(|e| format!("Couldn't connect to Gemini Live: {e}"))?;
    if let (Credential::Key(key), false) = (credential, key_in_query) {
        let key = HeaderValue::try_from(&**key).map_err(|_| "Gemini: the API key is malformed".to_owned())?;
        request.headers_mut().insert("x-goog-api-key", key);
    }
    if let Credential::Bearer { token, project } = credential {
        let headers = request.headers_mut();
        let bearer = HeaderValue::try_from(format!("Bearer {token}"))
            .map_err(|_| "Gemini Live: the Google sign-in token is malformed".to_owned())?;
        headers.insert("authorization", bearer);
        if let Some(project) = project.as_deref().and_then(|p| HeaderValue::try_from(p).ok()) {
            headers.insert("x-goog-user-project", project);
        }
    }
    let tcp = TcpStream::connect((HOST, 443)).map_err(|e| format!("Couldn't reach Gemini: {e}"))?;
    let _ = tcp.set_nodelay(true);
    let timer = tcp
        .try_clone()
        .map_err(|e| format!("Couldn't reach Gemini: {e}"))?;
    let (socket, _) = tungstenite::client_tls_with_config(
        request,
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
pub(super) fn scrub(text: &str, key: &str) -> String {
    if key.is_empty() {
        text.to_owned()
    } else {
        text.replace(key, "…")
    }
}
