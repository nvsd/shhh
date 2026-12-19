//! Tool parameter schemas in the shape Gemini accepts.
//!
//! Plugin tools (MCP servers above all) describe their arguments in full JSON Schema, with
//! `$schema`, `$ref`, `additionalProperties`, `const`, type lists and so on. Gemini's
//! `parameters` takes only its OpenAPI subset
//! (<https://ai.google.dev/api/caching#Schema>) and rejects the whole session over one unknown
//! key, so every schema goes through [`gemini`] on its way out.

use serde_json::{Map, Value};

/// How deep `$ref`s and nesting are followed before the rest is left unconstrained.
const MAX_DEPTH: u8 = 12;

/// The parameters to send for one function, or `None` when it takes no arguments (Gemini
/// refuses an object schema without properties at the top).
pub fn gemini(params: &Value) -> Option<Value> {
    let defs = params
        .get("$defs")
        .or_else(|| params.get("definitions"))
        .and_then(Value::as_object);
    let out = clean(params, defs, 0)?;
    let empty = out
        .get("properties")
        .and_then(Value::as_object)
        .is_none_or(Map::is_empty);
    if out.get("type").and_then(Value::as_str) == Some("object") && empty {
        return None;
    }
    Some(out)
}

fn clean(schema: &Value, defs: Option<&Map<String, Value>>, depth: u8) -> Option<Value> {
    let src = schema.as_object()?;
    if depth > MAX_DEPTH {
        return None;
    }
    if let Some(target) = src.get("$ref").and_then(Value::as_str) {
        let name = target.rsplit('/').next().unwrap_or(target);
        let mut resolved = clean(defs?.get(name)?, defs, depth + 1)?;
        if let (Some(d), Some(obj)) = (src.get("description"), resolved.as_object_mut()) {
            obj.insert("description".to_owned(), d.clone());
        }
        return Some(resolved);
    }
    let mut out = Map::new();
    let mut nullable = src.get("nullable").and_then(Value::as_bool) == Some(true);
    match src.get("type") {
        Some(Value::String(t)) if t == "null" => nullable = true,
        Some(Value::String(t)) => {
            out.insert("type".to_owned(), Value::String(t.clone()));
        }
        Some(Value::Array(types)) => {
            let names = || types.iter().filter_map(Value::as_str);
            nullable |= names().any(|t| t == "null");
            // Only one real type can be said here; the first wins.
            if let Some(t) = names().find(|t| *t != "null") {
                out.insert("type".to_owned(), Value::String(t.to_owned()));
            }
        }
        _ => {}
    }
    for key in ["title", "description", "pattern", "default", "example"] {
        if let Some(v) = src.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    for key in [
        "minItems", "maxItems", "minLength", "maxLength", "minProperties", "maxProperties",
        "minimum", "maximum",
    ] {
        if let Some(v) = src.get(key).filter(|v| v.is_number()) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(f) = src.get("format").and_then(Value::as_str)
        && matches!(f, "enum" | "date-time" | "int32" | "int64" | "float" | "double")
    {
        out.insert("format".to_owned(), Value::String(f.to_owned()));
    }
    // Gemini's enums are strings only.
    let values = src
        .get("enum")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| src.get("const").map(|c| vec![c.clone()]));
    if let Some(values) = values {
        let strings: Option<Vec<Value>> = values
            .into_iter()
            .filter(|v| !v.is_null())
            .map(|v| v.is_string().then_some(v))
            .collect();
        if let Some(strings) = strings.filter(|s| !s.is_empty()) {
            out.entry("type").or_insert_with(|| Value::String("string".to_owned()));
            out.insert("enum".to_owned(), Value::Array(strings));
        }
    }
    if let Some(props) = src.get("properties").and_then(Value::as_object) {
        let props: Map<String, Value> = props
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), clean(v, defs, depth + 1)?)))
            .collect();
        if let Some(required) = src.get("required").and_then(Value::as_array) {
            let required: Vec<Value> = required
                .iter()
                .filter(|r| r.as_str().is_some_and(|r| props.contains_key(r)))
                .cloned()
                .collect();
            if !required.is_empty() {
                out.insert("required".to_owned(), Value::Array(required));
            }
        }
        out.entry("type").or_insert_with(|| Value::String("object".to_owned()));
        if !props.is_empty() {
            out.insert("properties".to_owned(), Value::Object(props));
        }
    }
    if let Some(items) = src.get("items") {
        // A tuple's item list: its first entry stands for them all.
        let first = items.as_array().and_then(|a| a.first()).unwrap_or(items);
        if let Some(items) = clean(first, defs, depth + 1) {
            out.insert("items".to_owned(), items);
        }
    }
    if out.get("type").and_then(Value::as_str) == Some("array") && !out.contains_key("items") {
        out.insert("items".to_owned(), serde_json::json!({ "type": "string" }));
    }
    let choices = src
        .get("anyOf")
        .or_else(|| src.get("oneOf"))
        .and_then(Value::as_array);
    if let Some(choices) = choices {
        let mut kept = Vec::new();
        for choice in choices {
            if choice.get("type").and_then(Value::as_str) == Some("null") {
                nullable = true;
            } else if let Some(c) = clean(choice, defs, depth + 1) {
                kept.push(c);
            }
        }
        match kept.len() {
            0 => {}
            1 => {
                if let Some(Value::Object(only)) = kept.pop() {
                    for (k, v) in only {
                        out.entry(k).or_insert(v);
                    }
                }
            }
            _ => {
                out.insert("anyOf".to_owned(), Value::Array(kept));
            }
        }
    } else if let Some(Value::Array(all)) = src.get("allOf")
        && let Some(Value::Object(first)) = all.first().and_then(|s| clean(s, defs, depth + 1))
    {
        for (k, v) in first {
            out.entry(k).or_insert(v);
        }
    }
    if nullable {
        out.insert("nullable".to_owned(), Value::Bool(true));
    }
    Some(Value::Object(out))
}
