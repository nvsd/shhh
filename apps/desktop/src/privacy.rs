//! Keeps private conversations away from every AI that reaches Shhh through its tools: the
//! voice model, delegated workers and agents on `shhh-cli mcp`. A tool call that names one is
//! refused, and lists come back without them. (Shhh's own AI actions refuse them in
//! `shhh_ai::layer`.)

use std::collections::HashSet;

use serde_json::Value;
use shhh_sync::EngineHandle;

/// The private conversations' ids.
pub struct Private(HashSet<Box<str>>);

impl Private {
    pub async fn load(engine: &EngineHandle) -> Result<Private, String> {
        let ids = engine.query(|s| s.private_threads()).await.map_err(|e| e.to_string())?;
        Ok(Private(ids.into_iter().map(|t| t.0.into()).collect()))
    }

    /// Why a call with these arguments can't run, when they name a private conversation.
    pub fn refuse(&self, args: &Value) -> Result<(), String> {
        if !self.0.is_empty() && self.names(args) {
            return Err("That conversation is private: the user keeps it away from every AI. They can write in it themselves.".into());
        }
        Ok(())
    }

    /// Whether `v` holds a private conversation's id, or one of its messages', anywhere.
    fn names(&self, v: &Value) -> bool {
        match v {
            Value::String(s) => self.0.contains(s.as_str()),
            Value::Array(all) => all.iter().any(|v| self.names(v)),
            Value::Object(map) => map.values().any(|v| self.names(v)),
            _ => false,
        }
    }

    /// Takes private conversations, and what was said in them, out of an answer.
    pub fn strip(&self, answer: &mut Value) {
        if self.0.is_empty() {
            return;
        }
        match answer {
            Value::Array(all) => {
                all.retain(|v| !self.owned(v));
                all.iter_mut().for_each(|v| self.strip(v));
            }
            Value::Object(map) => map.values_mut().for_each(|v| self.strip(v)),
            _ => {}
        }
    }

    /// Whether `v` is an entry about a private conversation: its id, or an object with that id
    /// in one of its own fields.
    fn owned(&self, v: &Value) -> bool {
        match v {
            Value::String(s) => self.0.contains(s.as_str()),
            Value::Object(map) => map.values().any(|v| v.as_str().is_some_and(|s| self.0.contains(s))),
            _ => false,
        }
    }
}
