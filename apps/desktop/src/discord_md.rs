//! Discord's message markup, parsed into blocks of styled runs. Rune-free: `ui::discord` draws it.
//!
//! Covers what people actually type: **bold**, *italic*, __underline__, ~~strike~~, ||spoilers||,
//! `code`, fenced code blocks, > quotes and >>> quotes, # headings, -# subtext, lists, masked
//! and bare links, mentions (`<@id|Name>` as shhh-discord stores them, `<@id>`, roles, channels,
//! @everyone), custom emoji `<:name:id>` and timestamps `<t:unix:fmt>`.

use chrono::{Local, TimeZone};

pub const BOLD: u16 = 1;
pub const ITALIC: u16 = 1 << 1;
pub const UNDER: u16 = 1 << 2;
pub const STRIKE: u16 = 1 << 3;
pub const CODE: u16 = 1 << 4;
pub const SPOILER: u16 = 1 << 5;
pub const MENTION: u16 = 1 << 6;
pub const LINK: u16 = 1 << 7;
pub const EMOJI: u16 = 1 << 8;
pub const TIME: u16 = 1 << 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: u16,
    /// A link's target.
    pub url: Option<String>,
}

impl Run {
    pub fn has(&self, s: u16) -> bool {
        self.style & s != 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Para(Vec<Run>),
    Heading(u8, Vec<Run>),
    /// `-# small grey text`.
    Sub(Vec<Run>),
    Quote(Vec<Block>),
    Code { lang: String, text: String },
    List { ordered: bool, start: u32, items: Vec<Vec<Run>> },
}

/// A message's blocks.
pub fn parse(src: &str) -> Vec<Block> {
    let src = src.replace("\r\n", "\n");
    let mut out = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut quote: Vec<&str> = Vec::new();
    let mut list: Option<(bool, u32, Vec<Vec<Run>>)> = None;
    let mut rest = src.as_str();

    fn flush(out: &mut Vec<Block>, para: &mut Vec<&str>, quote: &mut Vec<&str>, list: &mut Option<(bool, u32, Vec<Vec<Run>>)>) {
        if !para.is_empty() {
            let text = para.join("\n");
            let runs = inline(text.trim_matches('\n'));
            if !runs.is_empty() {
                out.push(Block::Para(runs));
            }
            para.clear();
        }
        if !quote.is_empty() {
            out.push(Block::Quote(parse(&quote.join("\n"))));
            quote.clear();
        }
        if let Some((ordered, start, items)) = list.take() {
            out.push(Block::List { ordered, start, items });
        }
    }

    while !rest.is_empty() {
        // A fenced block can start anywhere on a line and spans lines.
        if let Some(body) = rest.strip_prefix("```")
            && let Some(end) = body.find("```")
        {
            flush(&mut out, &mut para, &mut quote, &mut list);
            let inner = &body[..end];
            let (lang, code) = match inner.split_once('\n') {
                Some((l, c)) if !l.is_empty() && !l.contains(char::is_whitespace) && l.len() <= 20 => (l.to_owned(), c),
                _ => (String::new(), inner),
            };
            out.push(Block::Code { lang, text: code.trim_matches('\n').to_owned() });
            rest = &body[end + 3..];
            rest = rest.strip_prefix('\n').unwrap_or(rest);
            continue;
        }
        let (line, next) = match rest.find('\n') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, ""),
        };
        // A fence opening later in this line: the text before it is ordinary.
        if let Some(i) = line.find("```")
            && i > 0
            && rest[i + 3..].contains("```")
        {
            flush(&mut out, &mut para, &mut quote, &mut list);
            para.push(&rest[..i]);
            flush(&mut out, &mut para, &mut quote, &mut list);
            rest = &rest[i..];
            continue;
        }
        rest = next;

        if let Some(all) = line.strip_prefix(">>> ") {
            flush(&mut out, &mut para, &mut quote, &mut list);
            let body = if next.is_empty() { all.to_owned() } else { format!("{all}\n{next}") };
            out.push(Block::Quote(parse(&body)));
            break;
        }
        if let Some(q) = line.strip_prefix("> ").or_else(|| (line == ">").then_some("")) {
            if !para.is_empty() || list.is_some() {
                flush(&mut out, &mut para, &mut quote, &mut list);
            }
            quote.push(q);
            continue;
        }
        if !quote.is_empty() {
            flush(&mut out, &mut para, &mut quote, &mut list);
        }
        let heading = [("### ", 3u8), ("## ", 2), ("# ", 1)].into_iter().find_map(|(p, l)| line.strip_prefix(p).map(|h| (l, h)));
        if let Some((level, h)) = heading {
            flush(&mut out, &mut para, &mut quote, &mut list);
            out.push(Block::Heading(level, inline(h)));
            continue;
        }
        if let Some(s) = line.strip_prefix("-# ") {
            flush(&mut out, &mut para, &mut quote, &mut list);
            out.push(Block::Sub(inline(s)));
            continue;
        }
        let trimmed = line.trim_start();
        let bullet = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "));
        let numbered = trimmed.split_once(". ").and_then(|(n, t)| {
            (n.len() <= 3 && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| (n.parse::<u32>().unwrap_or(1), t))
        });
        if bullet.is_some() || numbered.is_some() {
            let (ordered, start, item) = match (bullet, numbered) {
                (Some(b), _) => (false, 1, b),
                (None, Some((n, t))) => (true, n, t),
                _ => unreachable!(),
            };
            if !para.is_empty() || list.as_ref().is_some_and(|l| l.0 != ordered) {
                flush(&mut out, &mut para, &mut quote, &mut list);
            }
            let indent = line.len() - trimmed.len();
            let runs = inline(item);
            let runs = if indent > 0 {
                let mut r = vec![Run { text: "  ".repeat(indent.min(6) / 2 + 1), style: 0, url: None }];
                r.extend(runs);
                r
            } else {
                runs
            };
            list.get_or_insert((ordered, start, Vec::new())).2.push(runs);
            continue;
        }
        if list.is_some() {
            flush(&mut out, &mut para, &mut quote, &mut list);
        }
        para.push(line);
    }
    flush(&mut out, &mut para, &mut quote, &mut list);
    out
}

/// Styled runs of one stretch of inline text.
pub fn inline(s: &str) -> Vec<Run> {
    let mut out = Vec::new();
    walk(s, 0, &mut out);
    out
}

fn push(out: &mut Vec<Run>, text: &str, style: u16, url: Option<String>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.style == style
        && last.url == url
        && style & (MENTION | EMOJI | TIME) == 0
    {
        last.text.push_str(text);
        return;
    }
    out.push(Run { text: text.to_owned(), style, url });
}

/// Where `delim` closes in `s`, for an opener just before `s`: not at the very start, and for
/// `*`/`_` not right after whitespace.
fn closing(s: &str, delim: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = s[from..].find(delim).map(|i| i + from) {
        let single = delim.len() == 1;
        let doubled = single && s[i + 1..].starts_with(delim);
        let after_space = s[..i].ends_with(char::is_whitespace);
        if i > 0 && !(single && (doubled || after_space)) {
            // A single `_` closes only at a word's end.
            if delim == "_" && s[i + 1..].chars().next().is_some_and(char::is_alphanumeric) {
                from = i + 1;
                continue;
            }
            return Some(i);
        }
        from = i + if doubled { 2 } else { 1 };
    }
    None
}

/// Emits the runs a matched inline span produces.
type PushRuns = Box<dyn FnOnce(&mut Vec<Run>)>;

fn walk(s: &str, style: u16, out: &mut Vec<Run>) {
    let mut i = 0;
    let mut plain = 0;
    let bytes = s.as_bytes();
    while i < s.len() {
        if !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let rest = &s[i..];
        let prev = s[..i].chars().next_back();
        let mut matched: Option<(usize, PushRuns)> = None;

        if rest.starts_with('\\')
            && let Some(c) = rest[1..].chars().next()
            && c.is_ascii_punctuation()
        {
            push(out, &s[plain..i], style, None);
            push(out, &rest[1..1 + c.len_utf8()], style, None);
            i += 1 + c.len_utf8();
            plain = i;
            continue;
        }

        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|b| *b == b'`').count().min(2);
            let fence = &rest[..ticks];
            if let Some(end) = rest[ticks..].find(fence).filter(|e| *e > 0) {
                let code = rest[ticks..ticks + end].trim_matches(' ').to_owned();
                matched = Some((ticks + end + ticks, Box::new(move |o: &mut Vec<Run>| push(o, &code, style | CODE, None))));
            }
        }
        for (delim, flag) in [("||", SPOILER), ("**", BOLD), ("__", UNDER), ("~~", STRIKE), ("*", ITALIC), ("_", ITALIC)] {
            if matched.is_some() || !rest.starts_with(delim) {
                continue;
            }
            if delim == "_" && prev.is_some_and(char::is_alphanumeric) {
                continue;
            }
            let body = &rest[delim.len()..];
            if delim.len() == 1 && body.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some(end) = closing(body, delim) {
                let inner = body[..end].to_owned();
                matched = Some((delim.len() * 2 + end, Box::new(move |o: &mut Vec<Run>| walk(&inner, style | flag, o))));
            }
        }
        if matched.is_none() && rest.starts_with('<') {
            matched = angle(rest, style);
        }
        if matched.is_none()
            && rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
        {
            let label = rest[1..close].to_owned();
            let url = rest[close + 2..close + 2 + end].trim_matches(['<', '>']).to_owned();
            if (url.starts_with("https://") || url.starts_with("http://")) && !label.is_empty() && !label.contains('\n') {
                matched = Some((close + 3 + end, Box::new(move |o: &mut Vec<Run>| {
                    let at = o.len();
                    walk(&label, style | LINK, o);
                    for r in &mut o[at..] {
                        r.url = Some(url.clone());
                    }
                })));
            }
        }
        if matched.is_none()
            && (rest.starts_with("https://") || rest.starts_with("http://"))
            && !prev.is_some_and(char::is_alphanumeric)
        {
            let mut end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            while end > 8 && rest[..end].ends_with(['.', ',', ')', '!', '?', ':', ';', '"', '\'']) {
                end -= 1;
            }
            let url = rest[..end].to_owned();
            matched = Some((end, Box::new(move |o: &mut Vec<Run>| push(o, &url.clone(), style | LINK, Some(url)))));
        }
        if matched.is_none() {
            for word in ["@everyone", "@here"] {
                if rest.starts_with(word) && !prev.is_some_and(char::is_alphanumeric) {
                    matched = Some((word.len(), Box::new(move |o: &mut Vec<Run>| push(o, word, style | MENTION, None))));
                    break;
                }
            }
        }

        match matched {
            Some((len, emit)) => {
                push(out, &s[plain..i], style, None);
                emit(out);
                i += len;
                plain = i;
            }
            None => i += utf8_len(bytes[i]),
        }
    }
    push(out, &s[plain..], style, None);
}

fn utf8_len(b: u8) -> usize {
    match b {
        0..0x80 => 1,
        0xC0..0xE0 => 2,
        0xE0..0xF0 => 3,
        _ => 4,
    }
}

type Emit = Box<dyn FnOnce(&mut Vec<Run>)>;

/// `<@…>`, `<#…>`, `<:emoji:id>`, `<t:…>` and `<https://…>`.
fn angle(rest: &str, style: u16) -> Option<(usize, Emit)> {
    let end = rest.find('>')?;
    let inner = &rest[1..end];
    if inner.is_empty() || inner.contains('\n') {
        return None;
    }
    let len = end + 1;
    let run = |text: String, flag: u16, url: Option<String>| -> Option<(usize, Emit)> {
        Some((len, Box::new(move |o: &mut Vec<Run>| push(o, &text, style | flag, url))))
    };
    if inner.starts_with("https://") || inner.starts_with("http://") {
        return run(inner.to_owned(), LINK, Some(inner.to_owned()));
    }
    if let Some(role) = inner.strip_prefix("@&") {
        let name = role.split_once('|').map(|(_, n)| n).unwrap_or("role");
        return run(format!("@{name}"), MENTION, None);
    }
    if let Some(user) = inner.strip_prefix('@') {
        let user = user.strip_prefix('!').unwrap_or(user);
        let (id, name) = user.split_once('|').unwrap_or((user, ""));
        if !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = if name.is_empty() { "someone" } else { name };
        return run(format!("@{name}"), MENTION, None);
    }
    if let Some(ch) = inner.strip_prefix('#') {
        let (id, name) = ch.split_once('|').unwrap_or((ch, ""));
        if !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let name = if name.is_empty() { "channel" } else { name };
        return run(format!("#{name}"), MENTION, None);
    }
    let emoji = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':'));
    if let Some(e) = emoji
        && let Some((name, id)) = e.split_once(':')
        && !name.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
    {
        return run(format!(":{name}:"), EMOJI, Some(format!("https://cdn.discordapp.com/emojis/{id}.webp")));
    }
    if let Some(t) = inner.strip_prefix("t:") {
        let (ts, fmt) = t.split_once(':').unwrap_or((t, "f"));
        let ts: i64 = ts.parse().ok()?;
        return run(timestamp(ts, fmt), TIME, None);
    }
    None
}

/// `<t:…:fmt>` as Discord shows it, in local time.
pub fn timestamp(ts: i64, fmt: &str) -> String {
    let Some(at) = Local.timestamp_opt(ts, 0).single() else { return ts.to_string() };
    match fmt {
        "t" => at.format("%-I:%M %p").to_string(),
        "T" => at.format("%-I:%M:%S %p").to_string(),
        "d" => at.format("%-m/%-d/%Y").to_string(),
        "D" => at.format("%B %-d, %Y").to_string(),
        "F" => at.format("%A, %B %-d, %Y %-I:%M %p").to_string(),
        "R" => {
            let now = Local::now().timestamp();
            let d = ts - now;
            let a = d.unsigned_abs();
            let (n, unit) = match a {
                0..60 => (a, "second"),
                60..3_600 => (a / 60, "minute"),
                3_600..86_400 => (a / 3_600, "hour"),
                86_400..2_592_000 => (a / 86_400, "day"),
                2_592_000..31_536_000 => (a / 2_592_000, "month"),
                _ => (a / 31_536_000, "year"),
            };
            let s = if n == 1 { "" } else { "s" };
            if d >= 0 { format!("in {n} {unit}{s}") } else { format!("{n} {unit}{s} ago") }
        }
        _ => at.format("%B %-d, %Y %-I:%M %p").to_string(),
    }
}

/// The text a person would read, markup gone: for previews and quotes.
pub fn plain(src: &str) -> String {
    let mut out = String::new();
    for b in parse(src) {
        if !out.is_empty() {
            out.push(' ');
        }
        plain_block(&b, &mut out);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plain_block(b: &Block, out: &mut String) {
    let runs = |rs: &[Run], out: &mut String| {
        for r in rs {
            if r.has(SPOILER) {
                out.push_str("▒▒▒");
            } else {
                out.push_str(&r.text);
            }
        }
    };
    match b {
        Block::Para(r) | Block::Heading(_, r) | Block::Sub(r) => runs(r, out),
        Block::Quote(bs) => {
            for b in bs {
                plain_block(b, out);
                out.push(' ');
            }
        }
        Block::Code { text, .. } => out.push_str(text),
        Block::List { items, .. } => {
            for i in items {
                runs(i, out);
                out.push(' ');
            }
        }
    }
}

/// A message that is only emoji (up to 30), which Discord draws large.
pub fn jumbo(blocks: &[Block]) -> bool {
    let [Block::Para(runs)] = blocks else { return false };
    let mut n = 0;
    for r in runs {
        if r.has(EMOJI) {
            n += 1;
        } else if r.style == 0 {
            for c in r.text.chars() {
                if c.is_whitespace() || c == '\u{fe0f}' || c == '\u{200d}' || ('\u{1f3fb}'..='\u{1f3ff}').contains(&c) {
                    continue;
                }
                if is_emoji(c) {
                    n += 1;
                } else {
                    return false;
                }
            }
        } else {
            return false;
        }
    }
    (1..=30).contains(&n)
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2190..=0x21FF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x231A..=0x23FF | 0x25AA..=0x25FE)
}
