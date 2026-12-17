//! The Discord user gateway: one websocket, identified like the web client, zlib-stream
//! compressed, with heartbeats and resume.

use std::future::Future;
use std::time::Duration;

use flate2::{Decompress, FlushDecompress, Status};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use shhh_core::connector::ConnectorError;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub const GATEWAY: &str = "wss://gateway.discord.gg/?encoding=json&v=9&compress=zlib-stream";

/// What the web client asks for on identify (deduplicated users, read state as entries, …).
const CAPABILITIES: u64 = 30_717;

/// Kept across reconnects so a dropped socket resumes instead of identifying again.
#[derive(Default, Debug, Clone)]
pub struct Session {
    pub id: Option<String>,
    pub seq: Option<u64>,
    pub resume_url: Option<String>,
}

#[derive(Debug)]
pub enum GatewayError {
    /// The token was refused (close 4004).
    Auth,
    /// The event handler failed (the engine is stopping).
    Sink(ConnectorError),
    Other(String),
}

/// Inflates a zlib-stream: one zlib context for the whole connection, each message ending in
/// `00 00 ff ff`.
#[derive(Default)]
pub struct Inflater {
    z: Option<Decompress>,
    buf: Vec<u8>,
}

impl Inflater {
    /// Feeds one binary frame; returns the text once a whole message has arrived.
    pub fn push(&mut self, frame: &[u8]) -> Result<Option<String>, String> {
        self.buf.extend_from_slice(frame);
        if !self.buf.ends_with(&[0, 0, 0xff, 0xff]) {
            return Ok(None);
        }
        let z = self.z.get_or_insert_with(|| Decompress::new(true));
        let input = std::mem::take(&mut self.buf);
        let mut out = Vec::with_capacity(input.len() * 4);
        let mut offset = 0;
        loop {
            if out.capacity() - out.len() < 4096 {
                out.reserve(out.capacity().max(16 * 1024));
            }
            let before = z.total_in();
            let status = z
                .decompress_vec(&input[offset..], &mut out, FlushDecompress::Sync)
                .map_err(|e| e.to_string())?;
            offset += (z.total_in() - before) as usize;
            match status {
                Status::StreamEnd => break,
                _ if offset >= input.len() && out.len() < out.capacity() => break,
                _ => {}
            }
        }
        String::from_utf8(out).map(Some).map_err(|e| e.to_string())
    }
}

/// Connects once and runs until the socket ends. `Ok` means the connection was live and ended
/// in a way worth reconnecting (resume when `session` still has an id).
pub async fn connect<F, Fut>(
    url: &str,
    token: &str,
    build: u64,
    session: &mut Session,
    mut on_dispatch: F,
) -> Result<(), GatewayError>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Result<(), ConnectorError>>,
{
    let target = match (&session.id, &session.resume_url) {
        (Some(_), Some(r)) => with_query(r, url),
        _ => url.to_owned(),
    };
    tracing::info!(
        target = %target,
        resuming = session.id.is_some(),
        build,
        token_len = token.len(),
        "discord gateway connecting"
    );
    let mut req = target.into_client_request().map_err(|e| GatewayError::Other(e.to_string()))?;
    req.headers_mut().insert("Origin", "https://discord.com".parse().expect("header"));
    req.headers_mut().insert("User-Agent", crate::rest::USER_AGENT.parse().expect("header"));
    let (ws, resp) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "discord gateway handshake failed");
            GatewayError::Other(format!("couldn't reach Discord: {e}"))
        })?;
    tracing::info!(status = resp.status().as_u16(), "discord gateway connected");
    let (mut write, mut read) = ws.split();
    let mut inflater = Inflater::default();

    let mut beat = tokio::time::interval(Duration::from_secs(3600));
    beat.tick().await;
    let mut acked = true;
    let mut live = false;

    loop {
        let frame = tokio::select! {
            f = read.next() => f,
            _ = beat.tick() => {
                if !acked {
                    return Err(GatewayError::Other("Discord stopped answering heartbeats".into()));
                }
                acked = false;
                let hb = json!({"op": 1, "d": session.seq});
                write.send(WsMessage::text(hb.to_string())).await.map_err(|e| GatewayError::Other(e.to_string()))?;
                continue;
            }
        };
        let text = match frame {
            Some(Ok(WsMessage::Text(t))) => t.to_string(),
            Some(Ok(WsMessage::Binary(b))) => match inflater.push(&b).map_err(GatewayError::Other)? {
                Some(t) => t,
                None => continue,
            },
            Some(Ok(WsMessage::Close(frame))) => {
                let code = frame.as_ref().map(|f| u16::from(f.code)).unwrap_or(1000);
                let reason = frame.as_ref().map(|f| f.reason.as_str()).unwrap_or("");
                tracing::warn!(code, reason, live, seq = ?session.seq, "discord gateway closed");
                return match code {
                    4004 => Err(GatewayError::Auth),
                    // Bad sequence, session timed out or invalid: identify afresh next time.
                    4007 | 4009 => {
                        *session = Session::default();
                        if live { Ok(()) } else { Err(GatewayError::Other(format!("closed {code}"))) }
                    }
                    4010..=4014 => Err(GatewayError::Other(format!("Discord refused the connection ({code})"))),
                    _ if live => Ok(()),
                    _ => Err(GatewayError::Other(format!("Discord closed the connection ({code})"))),
                };
            }
            Some(Ok(_)) => continue,
            Some(Err(e)) => {
                tracing::warn!(error = %e, live, "discord gateway read error");
                return if live { Ok(()) } else { Err(GatewayError::Other(e.to_string())) };
            }
            None => {
                tracing::warn!(live, "discord gateway stream ended");
                return if live { Ok(()) } else { Err(GatewayError::Other("connection ended".into())) };
            }
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(s) = v["s"].as_u64() {
            session.seq = Some(s);
        }
        match v["op"].as_u64().unwrap_or(99) {
            10 => {
                let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1000);
                // The first beat goes at a random point in the first interval, as the docs ask.
                let jitter = rand::random::<u64>() % ms;
                beat = tokio::time::interval_at(
                    tokio::time::Instant::now() + Duration::from_millis(jitter),
                    Duration::from_millis(ms),
                );
                let (op_sent, hello) = match (&session.id, session.seq) {
                    (Some(id), Some(seq)) => (6, json!({"op": 6, "d": {"token": token, "session_id": id, "seq": seq}})),
                    _ => (2, identify(token, build)),
                };
                tracing::info!(heartbeat_ms = ms, op_sent, build, "discord gateway hello -> sending auth");
                write
                    .send(WsMessage::text(hello.to_string()))
                    .await
                    .map_err(|e| GatewayError::Other(e.to_string()))?;
            }
            11 => acked = true,
            1 => {
                let hb = json!({"op": 1, "d": session.seq});
                write.send(WsMessage::text(hb.to_string())).await.map_err(|e| GatewayError::Other(e.to_string()))?;
            }
            7 => {
                tracing::info!("discord gateway requested reconnect (op 7)");
                return Ok(());
            }
            9 => {
                let resumable = v["d"].as_bool().unwrap_or(false);
                tracing::warn!(resumable, "discord gateway invalid session (op 9)");
                if !resumable {
                    *session = Session::default();
                }
                return Ok(());
            }
            0 => {
                let t = v["t"].as_str().unwrap_or_default().to_owned();
                if t == "READY" {
                    session.id = v["d"]["session_id"].as_str().map(str::to_owned);
                    session.resume_url = v["d"]["resume_gateway_url"].as_str().map(str::to_owned);
                    live = true;
                } else if t == "RESUMED" {
                    live = true;
                }
                on_dispatch(t, v["d"].clone()).await.map_err(GatewayError::Sink)?;
            }
            _ => {}
        }
    }
}

fn identify(token: &str, build: u64) -> Value {
    json!({
        "op": 2,
        "d": {
            "token": token,
            "capabilities": CAPABILITIES,
            "properties": crate::rest::super_properties(build),
            "presence": {"status": "unknown", "since": 0, "activities": [], "afk": false},
            "compress": false,
            "client_state": {"guild_versions": {}},
        }
    })
}

/// The resume URL comes bare; keep the query (version, encoding, compression) of the original.
fn with_query(resume: &str, original: &str) -> String {
    let query = original.split_once('?').map(|(_, q)| q).unwrap_or("");
    let base = resume.trim_end_matches('/');
    if query.is_empty() { base.to_owned() } else { format!("{base}/?{query}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    fn deflate(z: &mut Compress, s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() + 64);
        z.compress_vec(s.as_bytes(), &mut out, FlushCompress::Sync).unwrap();
        out
    }

    #[test]
    fn inflates_a_zlib_stream_across_frames_and_messages() {
        let mut z = Compress::new(Compression::default(), true);
        let mut inf = Inflater::default();
        let a = deflate(&mut z, r#"{"op":10,"d":{"heartbeat_interval":41250}}"#);
        let (x, y) = a.split_at(a.len() / 2);
        assert_eq!(inf.push(x).unwrap(), None);
        assert_eq!(inf.push(y).unwrap().unwrap(), r#"{"op":10,"d":{"heartbeat_interval":41250}}"#);
        let big = format!(r#"{{"t":"READY","d":"{}"}}"#, "x".repeat(200_000));
        let b = deflate(&mut z, &big);
        assert_eq!(inf.push(&b).unwrap().unwrap(), big);
    }

    #[test]
    fn resume_url_keeps_the_query() {
        assert_eq!(
            with_query("wss://gateway-us-east1-b.discord.gg", GATEWAY),
            "wss://gateway-us-east1-b.discord.gg/?encoding=json&v=9&compress=zlib-stream"
        );
    }
}
