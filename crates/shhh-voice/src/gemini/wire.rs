//! The Gemini Live API's JSON messages
//! (<https://ai.google.dev/gemini-api/docs/live-api/get-started-websocket>).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use crate::engine::{LiveEvent, LiveSetup};

/// The first message: model, voice, instructions, tools, and transcripts both ways.
pub fn setup(model: &str, setup: &LiveSetup) -> Value {
    let mut generation = json!({ "responseModalities": ["AUDIO"] });
    if let Some(voice) = &setup.voice {
        generation["speechConfig"] =
            json!({ "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice } } });
    }
    let mut body = json!({
        "model": model,
        "generationConfig": generation,
        "inputAudioTranscription": {},
        "outputAudioTranscription": {},
        // On laptop speakers a trace of the reply can still reach the microphone after echo
        // cancellation; at the default (high) sensitivity Gemini takes it for the user talking
        // over it and stops. Low still hears a real interruption.
        "realtimeInputConfig": {
            "automaticActivityDetection": { "startOfSpeechSensitivity": "START_SENSITIVITY_LOW" }
        },
    });
    if !setup.instructions.is_empty() {
        body["systemInstruction"] = json!({ "parts": [{ "text": setup.instructions }] });
    }
    if !setup.functions.is_empty() {
        let decls: Vec<Value> = setup
            .functions
            .iter()
            .map(|f| {
                let mut decl = json!({ "name": f.name, "description": f.description });
                if let Some(params) = super::schema::gemini(&f.parameters) {
                    decl["parameters"] = params;
                }
                decl
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": decls }]);
    }
    json!({ "setup": body })
}

/// Some of the user's voice: mono 16-bit little-endian PCM at 16 kHz.
pub fn audio(pcm: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(pcm.len() * 2);
    for s in pcm {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    let data = B64.encode(bytes);
    // Built by hand: this goes out every ~50 ms while the user talks.
    let mut msg = String::with_capacity(data.len() + 80);
    msg.push_str(r#"{"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":""#);
    msg.push_str(&data);
    msg.push_str(r#""}}}"#);
    msg
}

/// Something the user typed.
pub fn text(text: &str) -> Value {
    json!({ "realtimeInput": { "text": text } })
}

/// The answer to one function call.
pub fn tool_result(id: &str, name: &str, result: Value) -> Value {
    let response = if result.is_object() {
        result
    } else {
        json!({ "result": result })
    };
    json!({ "toolResponse": { "functionResponses": [{ "id": id, "name": name, "response": response }] } })
}

/// Reads one server message into the events it carries, in order.
pub fn read(text: &str, out: &mut Vec<LiveEvent>) {
    let Ok(msg) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if msg.get("setupComplete").is_some() {
        out.push(LiveEvent::Ready);
    }
    if let Some(content) = msg.get("serverContent") {
        if let Some(t) = content
            .pointer("/inputTranscription/text")
            .and_then(Value::as_str)
        {
            out.push(LiveEvent::UserText(t.to_owned()));
        }
        if content.get("interrupted").and_then(Value::as_bool) == Some(true) {
            out.push(LiveEvent::Interrupted);
        }
        let parts = content
            .pointer("/modelTurn/parts")
            .and_then(Value::as_array);
        for part in parts.into_iter().flatten() {
            if let Some(data) = part.pointer("/inlineData/data").and_then(Value::as_str)
                && let Ok(bytes) = B64.decode(data)
            {
                let pcm = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
                out.push(LiveEvent::Audio(pcm));
            }
        }
        if let Some(t) = content
            .pointer("/outputTranscription/text")
            .and_then(Value::as_str)
        {
            out.push(LiveEvent::AssistantText(t.to_owned()));
        }
        if content.get("turnComplete").and_then(Value::as_bool) == Some(true) {
            out.push(LiveEvent::TurnComplete);
        }
    }
    let calls = msg
        .pointer("/toolCall/functionCalls")
        .and_then(Value::as_array);
    for call in calls.into_iter().flatten() {
        let (Some(id), Some(name)) = (call["id"].as_str(), call["name"].as_str()) else {
            continue;
        };
        out.push(LiveEvent::ToolCall {
            id: id.to_owned(),
            name: name.to_owned(),
            args: call.get("args").cloned().unwrap_or(Value::Null),
        });
    }
    if let Some(ids) = msg
        .pointer("/toolCallCancellation/ids")
        .and_then(Value::as_array)
    {
        let ids = ids
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        out.push(LiveEvent::ToolCallsCancelled(ids));
    }
}
