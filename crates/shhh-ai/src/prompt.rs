//! What a prompt to a coding agent says, and where it came from: the person's own words inside
//! the markup a harness wraps them in, and the Claude Project that sent it, if one did.

/// Who started a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    /// The person, in a terminal or an app.
    #[default]
    Own,
    /// A Claude Project ran one of its threads here through Remote Control, so the session
    /// shows under its project. Carries the project's `chan_…` id when the transcript names it.
    Project(Option<Box<str>>),
}

/// Where a session's threads are grouped when its project can't be told.
pub const UNKNOWN_PROJECT: &str = "claude-projects";

impl Origin {
    /// The project key the session's thread carries.
    pub fn project_key(&self) -> Option<&str> {
        match self {
            Origin::Own => None,
            Origin::Project(id) => Some(id.as_deref().unwrap_or(UNKNOWN_PROJECT)),
        }
    }
}

/// The project a prompt came from, when Claude Projects sent it: a wake names it as
/// `<project id="chan_…">`, an older hand-off starts "Local session (from a project …)".
pub(crate) fn project_origin(raw: &str) -> Option<Origin> {
    const TAG: &str = "<project id=\"";
    let mut rest = raw;
    while let Some(i) = rest.find(TAG) {
        let after = &rest[i + TAG.len()..];
        let id = &after[..after.find('"').unwrap_or(after.len())];
        // A real id, not an example in instructions (`chan_…`).
        if id.len() >= 20 && id.starts_with("chan_") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Some(Origin::Project(Some(id.into())));
        }
        rest = after;
    }
    raw.trim_start().starts_with("Local session (from a project").then_some(Origin::Project(None))
}

/// The project name in a raw transcript line: `Project: "Shhh" (id: …` in a system prompt,
/// with its quotes escaped as the JSON line holds them.
pub(crate) fn project_name_in(line: &str) -> Option<Box<str>> {
    const KEY: &str = "Project: \\\"";
    let i = line.find(KEY)?;
    let after = &line[i + KEY.len()..];
    let name = &after[..after.find("\\\"")?];
    (!name.is_empty() && name.len() <= 120 && after[name.len()..].starts_with("\\\" (id: ")).then(|| name.into())
}

/// What a person actually said in a prompt that arrived wrapped in markup. Sessions started by
/// another program (a wake with `<message …>` inside, a relay with `<note>`) carry the words in
/// those elements; anything else wrapped in tags is reduced to its text. Plain prompts come back
/// unchanged.
pub fn spoken(text: &str) -> String {
    let decoded = unwrap_harness(&decode_entities(text));
    let text = decoded.trim();
    if !text.starts_with('<') {
        return text.to_owned();
    }
    let mut said: Vec<String> = Vec::new();
    for tag in ["message", "cited", "note"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut rest = text;
        while let Some(i) = rest.find(&open) {
            let after = &rest[i + open.len()..];
            // `<messages>` or `<notes>` are other elements.
            if !after.starts_with(['>', ' ', '\n', '\t']) {
                rest = after;
                continue;
            }
            let Some(gt) = after.find('>') else { break };
            let body = &after[gt + 1..];
            let Some(end) = body.find(&close) else { break };
            // The harness's own lines can lead the words inside the element too.
            let t = unwrap_harness(&strip_tags(&body[..end]));
            if !t.is_empty() {
                said.push(t);
            }
            rest = &body[end + close.len()..];
        }
        if !said.is_empty() {
            break;
        }
    }
    if said.is_empty() {
        // A wake or a note from the harness that nobody spoke in.
        let silent = ["<wake", "<system-note", "<coordinator-relay"].iter().any(|t| text.starts_with(t));
        if silent { String::new() } else { strip_tags(text) }
    } else {
        said.join("\n\n")
    }
}

/// HTML entities decoded, also when encoded more than once (`&amp;amp;#34;`).
pub(crate) fn decode_entities(text: &str) -> String {
    let mut s = text.to_owned();
    for _ in 0..4 {
        if !s.contains('&') {
            break;
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(i) = rest.find('&') {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            let end = tail[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '#').map(|e| e + 1);
            let decoded = end.filter(|e| tail[*e..].starts_with(';')).and_then(|e| {
                let name = &tail[1..e];
                let c = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => name.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse().ok(),
                    })
                    .and_then(char::from_u32),
                };
                c.map(|c| (c, e + 1))
            });
            match decoded {
                Some((c, len)) => {
                    out.push(c);
                    rest = &tail[len..];
                }
                None => {
                    out.push('&');
                    rest = &tail[1..];
                }
            }
        }
        out.push_str(rest);
        if out == s {
            break;
        }
        s = out;
    }
    s
}

/// A prompt without the lines a harness put in front of what the person asked:
/// `[Local: work on my computer in "/Users/…"]`, `Local session (from a project …)`.
fn unwrap_harness(text: &str) -> String {
    let mut rest = text.trim_start();
    loop {
        if rest.starts_with("[Local:") {
            match rest.find(']') {
                Some(e) => rest = rest[e + 1..].trim_start(),
                None => return String::new(),
            }
        } else if rest.starts_with("Local session (from a project") {
            rest = match rest.find('\n') {
                Some(e) => rest[e + 1..].trim_start(),
                None => "",
            };
        } else {
            return rest.to_owned();
        }
    }
}

/// Text with every `<…>` tag and `<system-reminder>` block removed and common entities decoded.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("<system-reminder>") {
            match tail.find("</system-reminder>") {
                Some(e) => rest = &tail[e + "</system-reminder>".len()..],
                None => rest = "",
            }
            continue;
        }
        match tail.find('>') {
            Some(e) => {
                out.push(' ');
                rest = &tail[e + 1..];
            }
            None => {
                out.push_str(tail);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    let out = out
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    lines.join("\n").split("\n\n\n").collect::<Vec<_>>().join("\n\n").trim().to_owned()
}

/// Text the agent or its harness put in the user's turn, not something the person typed.
pub(crate) fn is_injected(text: &str) -> bool {
    const TAGS: [&str; 12] = [
        "This session is being continued from a previous conversation",
        "The summarized conversation",
        "Summary of the conversation so far",
        "<command-",
        "<local-command",
        "<system-reminder>",
        "<environment_context>",
        "<user_instructions>",
        "<user-prompt-submit-hook>",
        "<bash-",
        "Caveat: The messages below",
        "[Request interrupted",
    ];
    TAGS.iter().any(|t| text.starts_with(t))
}
