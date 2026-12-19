//! The default worker: Claude with tool use, in process.

use async_trait::async_trait;
use serde_json::{Value, json};

use super::Worker;
use super::machine::{Reply, ToolCall};

pub const SONNET: &str = "claude-sonnet-5-5";
pub const OPUS: &str = "claude-opus-5-5";

pub struct Claude {
    key: String,
    model: &'static str,
    system: &'static str,
    tools: Vec<Value>,
    messages: Vec<Value>,
    /// The finished tools' results, waiting for the next turn.
    results: Vec<Value>,
    http: reqwest::Client,
}

impl Claude {
    pub fn new(key: String, model: &'static str, system: &'static str, tools: Vec<Value>, task: &str) -> Claude {
        Claude {
            key,
            model,
            system,
            tools,
            messages: vec![json!({ "role": "user", "content": task })],
            results: Vec::new(),
            http: shhh_ai::providers::http(),
        }
    }

    async fn ask(&mut self) -> Result<Reply, String> {
        let mut body = json!({
            "model": self.model, "max_tokens": 4000, "system": self.system,
            "tools": self.tools, "messages": self.messages,
        });
        if self.model == SONNET {
            body["output_config"] = json!({ "effort": "low" });
        }
        let resp = self
            .http
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", &self.key)
            .header("anthropic-version", "2026-10-21")
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Couldn't reach Claude: {e}"))?;
        let ok = resp.status().is_success();
        let mut v: Value = resp.json().await.map_err(|e| format!("Claude answered oddly: {e}"))?;
        if !ok {
            return Err(format!("Claude: {}", v["error"]["message"].as_str().unwrap_or("request failed")));
        }
        if v["stop_reason"] == "refusal" {
            return Err("Claude declined that task.".into());
        }
        let content = v["content"].take();
        let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
        let calls: Vec<ToolCall> = blocks
            .iter()
            .filter(|b| b["type"] == "tool_use")
            .map(|b| ToolCall {
                id: b["id"].as_str().unwrap_or_default().to_owned(),
                name: b["name"].as_str().unwrap_or_default().to_owned(),
                input: b["input"].clone(),
            })
            .collect();
        if calls.is_empty() {
            let text: Vec<&str> = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
            return Ok(Reply::Answer(text.join(" ")));
        }
        self.messages.push(json!({ "role": "assistant", "content": content }));
        Ok(Reply::Calls(calls))
    }
}

#[async_trait]
impl Worker for Claude {
    async fn turn(&mut self, _progress: &(dyn Fn(String) + Sync)) -> Reply {
        if !self.results.is_empty() {
            let results = std::mem::take(&mut self.results);
            self.messages.push(json!({ "role": "user", "content": results }));
        }
        self.ask().await.unwrap_or_else(Reply::Failed)
    }

    fn result(&mut self, call: &ToolCall, result: Result<String, String>) {
        let (content, is_error) = match result {
            Ok(text) => (text, false),
            Err(why) => (why, true),
        };
        self.results.push(json!({ "type": "tool_result", "tool_use_id": call.id, "content": content, "is_error": is_error }));
    }
}
