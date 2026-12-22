//! Model workers through [rig](https://rig.rs): Claude, Gemini or OpenAI on an API key, with
//! Shhh's tools as rig tools. rig's agent runtime runs the tool loop (its sans-I/O
//! `AgentRun` state machine, with no turn cap: stop_work ends a run).

use std::sync::Arc;

use rig_agent::prelude::*;
use rig_core::DynModel;
use rig_core::operation::Completion;
use rig_core::providers::{anthropic, gemini, openai};
use rig_core::tool::{DynamicTool, ToolExecutionError, ToolOutput};
use rig_core::message::ToolName;
use serde_json::Value;
use shhh_ai::Provider;
use shhh_sync::EngineHandle;

use super::{BRIEF, Progress, describe};
use crate::ops::Ops;

/// Turns one task gets: as many as it needs. The user stops a run with stop_work.
const MAX_TURNS: usize = usize::MAX;
/// The most of one tool's answer a model is shown: about a long context window's worth, so
/// whole threads come through and only a result no model could take is cut.
const RESULT_CAP: usize = 1024 * 1024;

/// Which model runs the task: the one the user named, else the provider's default (its
/// strongest when `hard`).
pub struct Pick<'a> {
    pub hard: bool,
    pub model: Option<&'a str>,
}

/// Does `task` with `provider`'s model and returns what it answered.
pub async fn run(
    engine: EngineHandle,
    provider: Provider,
    key: String,
    pick: Pick<'_>,
    confirmed: bool,
    task: &str,
    progress: Progress,
) -> Result<String, String> {
    let mut builder = AgentBuilder::new(model(provider, key, pick)).preamble(BRIEF).default_max_turns(MAX_TURNS);
    for (name, description, parameters) in crate::mcp::voice_tools() {
        builder = builder.dynamic_tool(tool(&engine, name, description, parameters, confirmed, &progress)?);
    }
    let agent = builder.build();
    let response = agent.prompt(task).await.map_err(|e| format!("{}: {e}", provider.name()))?;
    Ok(response.output())
}

/// The model for `provider`: the one named, else Sonnet (Opus when `hard`), Gemini Flash, or GPT.
fn model(provider: Provider, key: String, pick: Pick<'_>) -> DynModel<Completion> {
    match provider {
        Provider::Claude => {
            let default = if pick.hard { anthropic::CLAUDE_OPUS_5_5 } else { anthropic::CLAUDE_SONNET_5_5 };
            anthropic::Anthropic::new(key).completion(pick.model.unwrap_or(default)).into()
        }
        Provider::Gemini => gemini::Gemini::new(key).completion(pick.model.unwrap_or(gemini::completion::GEMINI_3_8_FLASH)).into(),
        Provider::OpenAi => openai::OpenAI::new(key).completion(pick.model.unwrap_or(openai::GPT_5_6)).into(),
    }
}

/// One of Shhh's tools as a rig tool: it reports itself for Shhh's own item, holds sends (and
/// reactions, edits, deletes, unlocks) the user hasn't confirmed, and caps what it hands back.
fn tool(
    engine: &EngineHandle,
    name: String,
    description: String,
    parameters: Value,
    confirmed: bool,
    progress: &Progress,
) -> Result<DynamicTool, String> {
    let tool_name = ToolName::new(name.clone()).map_err(|e| e.to_string())?;
    let (engine, progress, name) = (engine.clone(), progress.clone(), Arc::<str>::from(name));
    Ok(DynamicTool::new(tool_name, description, parameters, move |args: Value| {
        let (engine, progress, name) = (engine.clone(), progress.clone(), name.clone());
        Box::pin(async move {
            progress(describe(&name));
            if !confirmed && crate::mcp::reaches_out(&name, &args) {
                return Err(ToolExecutionError::refused(
                    "Not sent: the user hasn't confirmed. Answer with the draft and who it goes to instead.",
                ));
            }
            match crate::mcp::call_tool(Ops::new(engine), &name, &args).await {
                Ok(v) => Ok(ToolOutput::text(capped(v.to_string()))),
                Err(why) => Err(ToolExecutionError::other(why)),
            }
        })
    }))
}

fn capped(mut text: String) -> String {
    if text.len() > RESULT_CAP {
        let mut cut = RESULT_CAP;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str(" …(cut)");
    }
    text
}
