//! How the live voice model reaches Shhh's tools without a flat list of a hundred of them.
//!
//! A live session's tools are fixed when it starts, and a long list slows the model and blurs
//! its choices, so they come in two tiers (category routing, like a tool search):
//! - A few core tools for the commonest spoken asks (finding someone, reading, sending), declared
//!   directly so they take one call.
//! - Everything else by category: [`FIND`] lists a category's tools (or those matching some
//!   words) with their arguments, and [`USE`] runs one by name. Every tool stays reachable; new
//!   plugins appear in their category with no change here.
//!
//! Tools that reach other people take `confirmed` (checked in [`crate::talk::tool`]).

use serde_json::{Map, Value, json};

/// Lists the tools in a category.
pub const FIND: &str = "find_tools";
/// Runs any of Shhh's tools by name.
pub const USE: &str = "use_tool";
/// The argument a tool that reaches other people takes once the user said yes.
pub const CONFIRMED: &str = "confirmed";

/// Declared to the voice model directly: the commonest spoken asks, one call each.
const CORE: [&str; 6] = ["people", "search", "inbox", "read_thread", "send_message", "status"];

/// The categories, as (name, what's in it) for [`FIND`]'s description.
const CATEGORIES: [(&str, &str); 6] = [
    ("messages", "every account's texts, email and Discord: each network's own tools for reading, searching, sending, replying, forwarding, drafts, attachments, reactions, edits, deletes, read state, archive, mute, pin, labels, and waiting for new messages"),
    ("home", "Google Home: devices, controlling them, routines"),
    ("browser", "Shhh Browser: open a site, read and drive the page"),
    ("ai", "the user's AI accounts: ask about their messages, draft a reply, summarise, chat"),
    ("accounts", "adding, checking and removing accounts, diagnostics and logs"),
    ("plugins", "tools from the user's plugins (plugin__tool)"),
];

/// Which category tool `name` is in.
fn category(name: &str) -> &'static str {
    if let Some((plugin, _)) = name.split_once("__") {
        return match plugin {
            "google_messages" | "gmail" | "discord" => "messages",
            _ => "plugins",
        };
    }
    match name {
        n if n.starts_with("home_") || n == "google_home_sign_in" => "home",
        n if n.starts_with("browser_") => "browser",
        n if n.starts_with("ai_") => "ai",
        "status" | "doctor" | "logs" | "sign_in_start" | "sign_in_next" | "remove_account" | "sandbox_say" => "accounts",
        _ => "messages",
    }
}

/// Whether tool `name` can reach other people or open a lock with some arguments.
pub fn reaches_out(name: &str) -> bool {
    crate::mcp::reaches_out(name, &json!({ "action": "unlock", "delete_data": true }))
}

/// Gives a tool that reaches other people its [`CONFIRMED`] argument.
fn with_confirmed(name: &str, mut parameters: Value) -> Value {
    if reaches_out(name)
        && let Some(props) = parameters.get_mut("properties").and_then(Value::as_object_mut)
    {
        props.insert(CONFIRMED.into(), json!({ "type": "boolean", "description": "True only once the user heard it read back and said yes." }));
    }
    parameters
}

/// What the voice model is given at the start of a conversation: the core tools, [`FIND`] and
/// [`USE`], as (name, description, parameters).
pub fn declarations() -> Vec<(String, String, Value)> {
    let mut out: Vec<(String, String, Value)> = crate::mcp::voice_tools()
        .filter(|(name, ..)| CORE.contains(&name.as_str()))
        .map(|(name, description, parameters)| {
            let parameters = with_confirmed(&name, parameters);
            (name, description, parameters)
        })
        .collect();
    let mut cats = String::new();
    for (name, what) in CATEGORIES {
        cats.push_str(name);
        cats.push_str(": ");
        cats.push_str(what);
        cats.push_str(". ");
    }
    let names: Vec<&str> = CATEGORIES.iter().map(|(n, _)| *n).collect();
    out.push((
        FIND.into(),
        format!(
            "Lists Shhh's other tools with what each does and its arguments, for {USE}. Look here before \
             saying something can't be done. Categories: {cats}Give words to narrow it (such as \"react\" \
             or \"thermostat\")."
        ),
        json!({
            "type": "object",
            "properties": {
                "category": { "type": "string", "enum": names },
                "words": { "type": "string", "description": "Only tools whose name or description has these words." },
            },
        }),
    ));
    out.push((
        USE.into(),
        format!("Runs one of Shhh's tools by its name from {FIND}, with its arguments."),
        json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "arguments": { "type": "string", "description": "The tool's arguments as a JSON object, such as {\"thread\": \"...\"}." },
                CONFIRMED: { "type": "boolean", "description": "True only once the user heard it read back and said yes, for tools that reach other people." },
            },
            "required": ["name"],
        }),
    ));
    out
}

/// [`FIND`]: the tools in a category, or matching some words, with their arguments.
pub fn find(args: &Value) -> Value {
    let wanted = args["category"].as_str().filter(|c| !c.is_empty());
    let words: Vec<String> = args["words"].as_str().unwrap_or_default().split_whitespace().map(str::to_lowercase).collect();
    let tools: Vec<Value> = crate::mcp::voice_tools()
        .filter(|(name, ..)| wanted.is_none_or(|c| category(name) == c))
        .filter(|(name, description, _)| {
            let text = format!("{name} {description}").to_lowercase();
            words.is_empty() || words.iter().any(|w| text.contains(w.as_str()))
        })
        .map(|(name, description, parameters)| {
            let parameters = with_confirmed(&name, parameters);
            json!({ "name": name, "does": description, "arguments": parameters["properties"], "required": parameters["required"] })
        })
        .collect();
    if tools.is_empty() {
        return json!({ "tools": [], "note": "Nothing matched; try another category or fewer words." });
    }
    json!({ "tools": tools })
}

/// [`USE`]: the tool's name and its arguments, with `confirmed` carried into them.
pub fn unwrap_use(args: &Value) -> Result<(String, Value), String> {
    let name = args["name"].as_str().filter(|n| !n.is_empty()).ok_or("Give the tool's name from find_tools.")?;
    let mut inner = match &args["arguments"] {
        Value::String(s) if !s.trim().is_empty() => {
            serde_json::from_str::<Value>(s).map_err(|e| format!("arguments isn't a JSON object: {e}"))?
        }
        Value::Object(o) => Value::Object(o.clone()),
        _ => Value::Object(Map::new()),
    };
    let Some(obj) = inner.as_object_mut() else { return Err("arguments must be a JSON object.".into()) };
    if args[CONFIRMED] == true {
        obj.insert(CONFIRMED.into(), Value::Bool(true));
    }
    Ok((name.to_owned(), inner))
}
