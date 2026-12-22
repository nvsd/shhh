//! What coding agents did, a tool call at a time: the message body one is kept as, the word for
//! it, and the code it changed.

use serde_json::Value;

/// Starts the output of a call that edited a file, before the changed lines.
const DIFF: &str = "Changes:\n";

/// The changed lines a call's output holds, each led by `+`, `-` or a space.
pub fn diff(output: &str) -> Option<&str> {
    output.strip_prefix(DIFF)
}

/// What a Claude Code edit changes, as a call's output. Empty for other tools.
pub(crate) fn claude_diff(input: &Value) -> String {
    let mut out = String::new();
    let edits = input["edits"].as_array().map_or(std::slice::from_ref(input), Vec::as_slice);
    for e in edits {
        if let (Some(old), Some(new)) = (e["old_string"].as_str(), e["new_string"].as_str()) {
            changed(old, new, &mut out);
        }
    }
    if let (true, Some(new)) = (input["file_path"].is_string(), input["content"].as_str()) {
        changed("", new, &mut out);
    }
    if out.is_empty() { out } else { format!("{DIFF}{out}") }
}

/// What a Codex patch changes, as a call's output. Empty for other tools.
pub(crate) fn codex_diff(input: &Value) -> String {
    let patch = input.as_str().or(input["input"].as_str()).unwrap_or_default();
    if !patch.trim_start().starts_with("*** Begin Patch") {
        return String::new();
    }
    let lines = patch.lines().filter(|l| l.starts_with(['+', '-', ' ']));
    lines.fold(DIFF.to_owned(), |mut out, l| {
        out.push_str(l);
        out.push('\n');
        out
    })
}

/// The lines that differ between `old` and `new`: what they share at the start and the end is
/// left out, but for one line either side.
fn changed(old: &str, new: &str, out: &mut String) {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let most = old.len().min(new.len()) - head;
    let tail = old.iter().rev().zip(new.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    let mut line = |mark: char, text: &str| {
        out.push(mark);
        out.push_str(text);
        out.push('\n');
    };
    if let Some(before) = head.checked_sub(1) {
        line(' ', old[before]);
    }
    old[head..old.len() - tail].iter().for_each(|l| line('-', l));
    new[head..new.len() - tail].iter().for_each(|l| line('+', l));
    if tail > 0 {
        line(' ', new[new.len() - tail]);
    }
}

/// Marks a message body as one tool call of a coding agent, which the window draws as a compact
/// row: `TOOL_MARK verb TAB detail`, then the tool's output on the lines after. A verb ending in
/// `!` failed. The preview of such a message reads "Ran cargo build".
pub const TOOL_MARK: char = shhh_core::model::TOOL_MARK;

/// One tool call, read back from a message body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolCall<'a> {
    /// "Ran", "Read", "Edited", "Searched", or the tool's own name.
    pub verb: &'a str,
    /// The command, file or pattern.
    pub detail: &'a str,
    pub output: &'a str,
    pub failed: bool,
}

/// The tool call a message body holds, if it is one.
pub fn tool_call(body: &str) -> Option<ToolCall<'_>> {
    let rest = body.strip_prefix(TOOL_MARK)?;
    let (head, output) = rest.split_once('\n').unwrap_or((rest, ""));
    let (verb, detail) = head.split_once('\t').unwrap_or((head, ""));
    let failed = verb.ends_with('!');
    Some(ToolCall { verb: verb.trim_end_matches('!'), detail, output, failed })
}

/// Longest tool output kept: its head and tail.
const TOOL_HEAD: usize = 6000;
const TOOL_TAIL: usize = 2000;

pub(crate) fn tool_body(verb: &str, detail: &str, output: &str) -> String {
    let detail: String = detail.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
    let output = output.trim_end();
    let output = if output.len() > TOOL_HEAD + TOOL_TAIL {
        let head = output.char_indices().take_while(|(i, _)| *i < TOOL_HEAD).last().map_or(0, |(i, c)| i + c.len_utf8());
        let mut tail = output.len() - TOOL_TAIL;
        while !output.is_char_boundary(tail) {
            tail += 1;
        }
        let cut = output[head..tail].lines().count();
        format!("{}\n… {cut} more lines …\n{}", &output[..head], &output[tail..])
    } else {
        output.to_owned()
    };
    if output.is_empty() { format!("{TOOL_MARK}{verb}\t{detail}") } else { format!("{TOOL_MARK}{verb}\t{detail}\n{output}") }
}

/// A path as the session sees it: relative to its folder when inside it.
fn short_path(p: &str, cwd: Option<&str>) -> String {
    if let Some(c) = cwd
        && let Some(rest) = p.strip_prefix(c)
        && let Some(rest) = rest.strip_prefix('/')
    {
        return rest.to_owned();
    }
    p.to_owned()
}

/// What a Claude Code tool call did, in a word, and on what.
pub(crate) fn claude_tool(name: &str, input: &Value, cwd: Option<&str>) -> (String, String) {
    let s = |k: &str| input[k].as_str().unwrap_or_default().to_owned();
    let path = |k: &str| short_path(input[k].as_str().unwrap_or_default(), cwd);
    let name = name.rsplit("__").next().unwrap_or(name);
    match name {
        "Bash" | "BashOutput" => ("Ran".into(), s("command")),
        "Read" => ("Read".into(), path("file_path")),
        "Edit" | "MultiEdit" | "NotebookEdit" => ("Edited".into(), if input["file_path"].is_string() { path("file_path") } else { path("notebook_path") }),
        "Write" => ("Wrote".into(), path("file_path")),
        "Grep" => ("Searched".into(), s("pattern")),
        "Glob" => ("Listed".into(), s("pattern")),
        "LS" => ("Listed".into(), path("path")),
        "WebFetch" => ("Fetched".into(), s("url")),
        "WebSearch" => ("Searched the web".into(), s("query")),
        "Task" | "Agent" => ("Started an agent".into(), s("description")),
        "TodoWrite" => ("Updated the plan".into(), String::new()),
        "Skill" => ("Used skill".into(), s("skill")),
        _ => {
            let first = input.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.replace('_', " "), first.to_owned())
        }
    }
}

/// What an Antigravity tool call did, in a word, and on what.
pub(crate) fn antigravity_tool(name: &str, args: &Value, cwd: Option<&str>) -> (String, String) {
    let s = |k: &str| {
        args[k]
            .as_str()
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .to_owned()
    };
    let path = |k: &str| short_path(&s(k), cwd);
    match name {
        "run_command" => ("Ran".into(), s("CommandLine")),
        "read_file" => ("Read".into(), path("Path")),
        "edit_file" => ("Edited".into(), path("Path")),
        "write_file" => ("Wrote".into(), path("Path")),
        "search_web" => ("Searched the web".into(), s("query")),
        "invoke_subagent" => ("Started an agent".into(), s("Role")),
        "update_focus" | "update_steps" => ("Updated status".into(), s("focus")),
        _ => {
            let first = args.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.replace('_', " "), first.trim_matches('"').to_owned())
        }
    }
}

/// What a Codex tool call did, in a word, and on what.
pub(crate) fn codex_tool(name: &str, input: &Value, cwd: Option<&str>) -> (String, String) {
    let command = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                let parts: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                // ["bash", "-lc", "the command"] is the command itself.
                match parts.as_slice() {
                    [sh, flag, cmd] if sh.ends_with("sh") && flag.starts_with('-') => (*cmd).to_owned(),
                    _ => parts.join(" "),
                }
            }
            _ => String::new(),
        }
    };
    match name {
        "shell" | "exec" | "exec_command" | "shell_command" | "local_shell" | "container.exec" => {
            let c = [&input["command"], &input["cmd"], input].into_iter().find(|v| !v.is_null()).map(command).unwrap_or_default();
            ("Ran".into(), c)
        }
        "apply_patch" => {
            let patch = input.as_str().map(str::to_owned).unwrap_or_else(|| command(&input["input"]));
            let files: Vec<String> = patch
                .lines()
                .filter_map(|l| ["*** Update File: ", "*** Add File: ", "*** Delete File: "].iter().find_map(|p| l.strip_prefix(p)))
                .map(|f| short_path(f.trim(), cwd))
                .collect();
            ("Edited".into(), files.join(", "))
        }
        "read_file" | "view_image" => ("Read".into(), short_path(input["path"].as_str().unwrap_or_default(), cwd)),
        "update_plan" => ("Updated the plan".into(), String::new()),
        "web_search" => ("Searched the web".into(), input["query"].as_str().unwrap_or_default().to_owned()),
        _ => {
            let first = input.as_object().and_then(|o| o.values().find_map(|v| v.as_str())).unwrap_or_default();
            (name.rsplit('.').next().unwrap_or(name).replace('_', " "), first.to_owned())
        }
    }
}
