//! Model workers through [rig](https://rig.rs): Claude, Gemini or OpenAI on an API key, with
//! Shhh's tools as rig tools. rig's agent runtime runs the tool loop (its sans-I/O
//! `AgentRun` state machine, capped at [`MAX_TURNS`]).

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

/// The most model turns one task gets.
const MAX_TURNS: usize = 12;
/// The most of one tool's answer a model is shown.
const RESULT_CAP: usize = 24 * 1024;

/// Does `task` with `provider`'s model and returns what it answered.
pub async fn run(
    engine: EngineHandle,
    provider: Provider,
    key: String,
    hard: bool,
    confirmed: bool,
    task: &str,
    progress: Progress,
) -> Result<String, String> {
    let mut builder = AgentBuilder::new(model(provider, key, hard)).preamble(BRIEF).default_max_turns(MAX_TURNS);
    for (name, description, parameters) in crate::mcp::voice_tools() {
        builder = builder.dynamic_tool(tool(&engine, name, description, parameters, confirmed, &progress)?);
    }
    let agent = builder.build();
    let response = agent.prompt(task).await.map_err(|e| format!("{}: {e}", provider.name()))?;
    Ok(response.output())
}

/// The model for `provider`: Sonnet (Opus when `hard`), Gemini Flash, or GPT.
fn model(provider: Provider, key: String, hard: bool) -> DynModel<Completion> {
    match provider {
        Provider::Claude => {
            let name = if hard { anthropic::CLAUDE_OPUS_5_5 } else { anthropic::CLAUDE_SONNET_5_5 };
            anthropic::Anthropic::new(key).completion(name).into()
        }
        Provider::Gemini => gemini::Gemini::new(key).completion(gemini::completion::GEMINI_3_8_FLASH).into(),
        Provider::OpenAi => openai::OpenAI::new(key).completion(openai::GPT_5_6).into(),
    }
}

/// One of Shhh's tools as a rig tool: it reports itself for the drawer, holds sends the user
/// hasn't confirmed, and caps what it hands back.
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
            if &*name == "send_message" && !confirmed {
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
