//! Turning an HTML mail body into the plain prose Shhh shows.
//!
//! Marketing and receipt mail is laid out with nested tables, hidden preheaders, image links and
//! tracking pixels. Read naively that becomes "link soup": every cell, logo and URL on its own
//! line. This walks the parsed DOM instead and keeps only what a person would read: visible text,
//! link labels without their URLs, cells of one row on one line, paragraphs separated by one
//! blank line.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};

/// Visible prose of an HTML body.
pub fn html_to_text(html: &str) -> String {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tok = Tokenizer::new(Sink::default(), Default::default());
    let _ = tok.feed(&input);
    tok.end();
    let out = std::mem::take(&mut tok.sink.0.borrow_mut().w.out);
    tidy(&out)
}

/// Tidies plain text from any source: decodes entities that were left encoded (or encoded twice),
/// drops invisible padding characters, trims lines and keeps at most one blank line in a row.
pub fn tidy(text: &str) -> String {
    let text = decode_entities(text);
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = clean_line(line);
        if line.is_empty() && out.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// Whether a plain-text part was machine-made from the HTML one (a label, then its URL, line
/// after line). Such parts read worse than our own rendering of the HTML.
pub fn looks_generated(plain: &str) -> bool {
    let lines: Vec<&str> = plain.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let urls = lines.iter().filter(|l| is_bare_url(l)).count();
    let entities = plain.contains("&amp;") || plain.contains("&#") || plain.contains("&nbsp;");
    (urls >= 3 && urls * 4 >= lines.len()) || entities || plain.contains("</")
}

fn is_bare_url(l: &str) -> bool {
    let l = l.trim_matches(|c| c == '<' || c == '>' || c == '(' || c == ')' || c == '[' || c == ']');
    (l.starts_with("http://") || l.starts_with("https://")) && !l.contains(' ')
}

#[derive(Default)]
struct Writer {
    out: String,
    /// A space is owed before the next word.
    space: bool,
}

impl Writer {
    fn word(&mut self, s: &str) {
        for (i, w) in s.split(char::is_whitespace).enumerate() {
            if i > 0 {
                self.space = true;
            }
            if w.is_empty() {
                continue;
            }
            if self.space && !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push(' ');
            }
            self.space = false;
            self.out.push_str(w);
        }
        if s.ends_with(char::is_whitespace) {
            self.space = true;
        }
    }
    fn gap(&mut self) {
        self.space = true;
    }
    /// Ends the line, at most `n` newlines in a row.
    fn breaks(&mut self, n: usize) {
        self.space = false;
        if self.out.is_empty() {
            return;
        }
        let have = self.out.len() - self.out.trim_end_matches('\n').len();
        for _ in have..n {
            self.out.push('\n');
        }
    }
}

const SKIP: &[&str] = &[
    "head", "style", "script", "title", "template", "noscript", "img", "svg", "picture", "video",
    "audio", "iframe", "object", "map", "button", "input", "select", "textarea", "meta", "link",
];
const LINE: &[&str] = &[
    "div", "tr", "li", "dt", "dd", "section", "article", "header", "footer", "nav", "center",
    "address", "form", "figure", "figcaption", "caption", "ul", "ol", "dl", "main", "aside",
];
const PARA: &[&str] = &["p", "h1", "h2", "h3", "h4", "h5", "h6", "table", "blockquote", "pre", "hr"];

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr", "param",
];

#[derive(Default)]
struct Sink(RefCell<State>);

#[derive(Default)]
struct State {
    w: Writer,
    /// Open elements: name, and whether its content is hidden.
    open: Vec<(String, bool)>,
}

impl State {
    fn hiding(&self) -> bool {
        self.open.iter().any(|(_, h)| *h)
    }
    fn start(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name = str::to_ascii_lowercase(&tag.name);
        if name == "body" {
            // A <head> left open ends here.
            self.open.retain(|(n, _)| n != "head");
        }
        let void = VOID.contains(&name.as_str()) || tag.self_closing;
        let hide = SKIP.contains(&name.as_str()) || hidden(&tag.attrs);
        if !void {
            self.open.push((name.clone(), hide));
        }
        if !self.hiding() && !(void && hide) {
            self.edge(&name);
        }
        match name.as_str() {
            "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => TokenSinkResult::RawData(RawKind::Rawtext),
            "script" => TokenSinkResult::RawData(RawKind::ScriptData),
            "title" | "textarea" => TokenSinkResult::RawData(RawKind::Rcdata),
            _ => TokenSinkResult::Continue,
        }
    }
    fn end(&mut self, tag: &Tag) {
        let name = str::to_ascii_lowercase(&tag.name);
        if let Some(i) = self.open.iter().rposition(|(n, _)| *n == name) {
            self.open.truncate(i);
        }
        if !self.hiding() {
            self.edge(&name);
        }
    }
    /// The break or gap an element puts before or after its content.
    fn edge(&mut self, name: &str) {
        match name {
            "br" => {
                let have = self.w.out.len() - self.w.out.trim_end_matches('\n').len();
                self.w.breaks((have + 1).min(2));
            }
            "hr" => self.w.breaks(2),
            "td" | "th" => self.w.gap(),
            t if PARA.contains(&t) => self.w.breaks(2),
            t if LINE.contains(&t) => self.w.breaks(1),
            _ => {}
        }
    }
}

impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut st = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => match tag.kind {
                TagKind::StartTag => return st.start(&tag),
                TagKind::EndTag => st.end(&tag),
            },
            Token::CharacterTokens(t) if !st.hiding() => st.w.word(&t),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

/// Content the sender hid from people: preheaders, Outlook-only blocks, zero-size text.
fn hidden(attrs: &[html5ever::Attribute]) -> bool {
    hidden_pairs(attrs.iter().map(|a| (a.name.local.as_ref(), a.value.as_ref())))
}

/// [`hidden`] over plain (name, value) pairs.
pub(crate) fn hidden_pairs<'a>(mut attrs: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    attrs.any(|(name, value)| match name {
        "hidden" => true,
        "aria-hidden" => value.trim().eq_ignore_ascii_case("true"),
        // The usual names for preheaders and the copy of a block shown only on phones.
        "class" => value.split_whitespace().any(|c| {
            matches!(c.to_ascii_lowercase().as_str(), "preheader" | "desktop_hide" | "desktop-hide" | "hide-desktop" | "show-mobile" | "mobile-only")
        }),
        "style" => {
            // font-size:0 and friends are left alone: layouts set them on cells to close gaps
            // between columns, and the columns set their own size again.
            let s: String = value.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
            let decls: Vec<&str> = s.split(';').map(|d| d.trim_end_matches("!important")).collect();
            let has = |d: &str| decls.contains(&d);
            has("display:none")
                || has("visibility:hidden")
                || has("mso-hide:all")
                || has("opacity:0")
                || (has("overflow:hidden") && (has("max-height:0") || has("max-height:0px")))
        }
        _ => false,
    })
}

/// Characters senders use as invisible padding after a preheader.
pub(crate) fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{034F}' | '\u{00AD}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
    )
}

fn clean_line(line: &str) -> String {
    let mut s = String::with_capacity(line.len());
    let mut space = false;
    for c in line.chars() {
        if invisible(c) {
            continue;
        }
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !s.is_empty() {
            s.push(' ');
        }
        space = false;
        s.push(c);
    }
    s
}

/// Decodes HTML character references, repeatedly, so "&amp;amp;#8202;" also comes out right.
pub fn decode_entities(s: &str) -> String {
    let mut cur = s.to_owned();
    for _ in 0..4 {
        if !cur.contains('&') {
            break;
        }
        let next = decode_once(&cur);
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

fn decode_once(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..].find(';').map(|e| e + 1).filter(|&e| e <= 12);
        let decoded = end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e)));
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        let v = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        return char::from_u32(v);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "hairsp" => '\u{200a}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        "shy" => '\u{ad}',
        "ndash" => '–',
        "mdash" => '—',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "hellip" => '…',
        "bull" => '•',
        "middot" => '·',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "euro" => '€',
        "pound" => '£',
        "cent" => '¢',
        "yen" => '¥',
        "deg" => '°',
        "times" => '×',
        "rarr" => '→',
        "larr" => '←',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_tables_read_as_prose() {
        let html = r#"<html><head><title>x</title><style>td{}</style></head><body>
            <div style="display:none;max-height:0">Preheader&#847; &#847; &#847;</div>
            <table><tr><td><a href="https://a.example/orders"><img alt="amazon.com" src="x"></a></td>
            <td><a href="https://a.example/o">Your Orders</a></td><td><a href="https://a.example/b">Buy Again</a></td></tr></table>
            <table><tr><td><p>Zack, thanks for your order!</p></td></tr>
            <tr><td>Grand Total:</td><td><b>42.60</b> USD</td></tr></table>
            <img src="https://t.example/pixel.gif" width="1" height="1">
            <p>Tom&amp;amp;#8202;Jerry&nbsp;&rarr; done</p></body></html>"#;
        assert_eq!(
            html_to_text(html),
            "Your Orders Buy Again\n\nZack, thanks for your order!\n\nGrand Total: 42.60 USD\n\nTom Jerry → done"
        );
    }

    #[test]
    fn spacers_preheaders_and_zero_size_cells() {
        let html = "<body><div class=\"preheader\" style=\"display:none\">Download the app.</div>\
            <table><tr><td style=\"font-size:0px\"><div style=\"font-size:16px\">We\u{2019}re closing out the year.<br><br><strong>HOW TO ENTER</strong><br>Download our app.</div></td></tr></table>\
            <div class=\"spacer_block\" style=\"height:30px;font-size:1px\">&#8202;</div>\
            <table class=\"desktop_hide\"><tr><td>Phone copy</td></tr></table>\
            <p>Order # \u{202b}113-0990089\u{202c}</p>\
            <p>1614 E 6th St&nbsp;<br><a href=\"https://x.example/u\">Unsubscribe</a>&nbsp;</p></body>";
        assert_eq!(
            html_to_text(html),
            "We\u{2019}re closing out the year.\n\nHOW TO ENTER\nDownload our app.\n\nOrder # 113-0990089\n\n1614 E 6th St\nUnsubscribe"
        );
    }

    #[test]
    fn entities_left_encoded_are_decoded() {
        assert_eq!(tidy("Fish &amp;amp;#8202;&amp; chips\u{034F} \u{034F}"), "Fish & chips");
        assert_eq!(decode_entities("a &unknown; & b &#x41;"), "a &unknown; & b A");
    }

    #[test]
    fn generated_plain_parts_are_spotted() {
        let soup = "Your Orders\n\nhttps://a.example/o\n\nBuy Again\n\nhttps://a.example/b\n\nTotal\n\nhttps://a.example/t\n";
        assert!(looks_generated(soup));
        assert!(!looks_generated("Hi Ada,\n\nSee https://example.com for the menu.\n\nBob"));
    }
}
