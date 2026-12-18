//! An email body as structure, so the window can set it like a page instead of a wall of text:
//! paragraphs, headings, lists, block quotes, simple tables, call-to-action buttons and images,
//! with bold, italic, code and links inside a paragraph. Quoted history ("On Tue, Ada wrote:"
//! and what follows) and the sender's signature are kept apart so they can be folded and muted.
//!
//! HTML goes through a small forgiving tree builder (mail HTML is rarely well formed), then a
//! walk that keeps what a person reads. Layout tables flatten into paragraphs; tables that hold
//! data (a receipt's lines) stay tables. Plain text is read for the same structure: `>` quotes,
//! `-- ` signatures, bullet and numbered lines, bare links.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};

use crate::html::{decode_entities, hidden_pairs, invisible};

/// A mail body, ready to set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub body: Vec<Block>,
    /// The sender's signature, shown muted under the body.
    pub signature: Vec<Block>,
    /// Earlier mail this one quotes, folded away by default.
    pub quoted: Vec<Block>,
}

impl Doc {
    pub fn is_empty(&self) -> bool {
        self.body.is_empty() && self.signature.is_empty() && self.quoted.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Inline),
    /// Level 1 to 3 (h4–h6 read as 3).
    Heading(u8, Inline),
    /// A list item: nesting depth from 0, its marker ("•", "1."), its text. An empty marker
    /// continues the item above (a second paragraph inside one `<li>`).
    Item { depth: u8, marker: String, body: Inline },
    Quote(Vec<Block>),
    /// Rows of cells; `header` when the first row names the columns.
    Table { rows: Vec<Vec<Inline>>, header: bool },
    /// A call-to-action link drawn as a button ("Track package"). Its text carries the link.
    Button(Inline),
    /// An image Shhh doesn't load, shown by what it says.
    Image { alt: String },
    /// Fine print: footers, addresses, unsubscribe lines. Set small and muted.
    Fine(Inline),
    Rule,
    Pre(String),
}

/// A run of text with marks over byte ranges of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub marks: Vec<Mark>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub start: usize,
    pub end: usize,
    pub kind: MarkKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkKind {
    Bold,
    Italic,
    Code,
    Link(String),
}

impl Inline {
    pub fn plain(s: &str) -> Inline {
        Inline { text: s.to_owned(), marks: Vec::new() }
    }
    /// The link this run leads to, when it carries one.
    pub fn link(&self) -> Option<&str> {
        self.marks.iter().find_map(|m| match &m.kind {
            MarkKind::Link(u) => Some(u.as_str()),
            _ => None,
        })
    }
}

// ── HTML ────────────────────────────────────────────────────────────────────────────────────

/// The structure of an HTML body.
pub fn from_html(html: &str) -> Doc {
    let root = parse(html);
    let mut w = Walker::default();
    w.kids(&root);
    w.flush();
    w.finish()
}

#[derive(Debug)]
enum Node {
    Text(String),
    El(ElNode),
}

#[derive(Debug, Default)]
struct ElNode {
    name: String,
    attrs: Vec<(String, String)>,
    kids: Vec<Node>,
}

impl ElNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    fn has_class(&self, f: impl Fn(&str) -> bool) -> bool {
        self.attr("class").is_some_and(|c| c.split_whitespace().any(|c| f(&c.to_ascii_lowercase())))
    }
    fn style(&self) -> String {
        self.attr("style").unwrap_or("").to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect()
    }
    fn text_len(&self) -> usize {
        self.kids
            .iter()
            .map(|k| match k {
                Node::Text(t) => t.trim().len(),
                Node::El(e) => e.text_len(),
            })
            .sum()
    }
    fn any(&self, f: &dyn Fn(&ElNode) -> bool) -> bool {
        self.kids.iter().any(|k| matches!(k, Node::El(e) if f(e) || e.any(f)))
    }
}

const DROP: &[&str] = &[
    "head", "style", "script", "title", "template", "noscript", "svg", "picture", "video", "audio", "iframe", "object", "map",
    "button", "input", "select", "textarea", "meta", "link",
];
const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr", "param"];
/// Starting one of these ends an open `<p>`.
const CLOSES_P: &[&str] = &[
    "p", "div", "ul", "ol", "dl", "table", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "hr", "section", "article",
    "header", "footer", "center", "address", "figure",
];

fn parse(html: &str) -> ElNode {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tok = Tokenizer::new(Builder::default(), Default::default());
    let _ = tok.feed(&input);
    tok.end();
    let mut b = tok.sink.0.borrow_mut();
    while b.stack.len() > 1 {
        b.pop();
    }
    std::mem::take(&mut b.stack[0])
}

#[derive(Default)]
struct Builder(RefCell<Tree>);

struct Tree {
    stack: Vec<ElNode>,
}

impl Default for Tree {
    fn default() -> Self {
        Tree { stack: vec![ElNode::default()] }
    }
}

impl Tree {
    fn pop(&mut self) {
        if self.stack.len() > 1 {
            let n = self.stack.pop().unwrap();
            self.stack.last_mut().unwrap().kids.push(Node::El(n));
        }
    }
    fn open(&self, name: &str) -> bool {
        self.stack.iter().skip(1).any(|e| e.name == name)
    }
    /// Closes up to and including the innermost `name`, unless one of `fence` is nearer.
    fn close_to(&mut self, name: &str, fence: &[&str]) {
        let Some(i) = self.stack.iter().rposition(|e| e.name == name || fence.contains(&e.name.as_str())) else { return };
        if i == 0 || self.stack[i].name != name {
            return;
        }
        while self.stack.len() > i {
            self.pop();
        }
    }
    fn start(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name = str::to_ascii_lowercase(&tag.name);
        if matches!(name.as_str(), "html" | "body") {
            if name == "body" {
                self.close_to("head", &[]);
            }
            return TokenSinkResult::Continue;
        }
        if CLOSES_P.contains(&name.as_str()) && self.stack.last().is_some_and(|e| e.name == "p") {
            self.pop();
        }
        match name.as_str() {
            "li" => self.close_to("li", &["ul", "ol"]),
            "tr" => {
                self.close_to("td", &["table", "tr"]);
                self.close_to("th", &["table", "tr"]);
                self.close_to("tr", &["table"]);
            }
            "td" | "th" => {
                self.close_to("td", &["tr", "table"]);
                self.close_to("th", &["tr", "table"]);
            }
            _ => {}
        }
        let attrs = tag.attrs.iter().map(|a| (str::to_ascii_lowercase(&a.name.local), a.value.to_string())).collect();
        let node = ElNode { name: name.clone(), attrs, kids: Vec::new() };
        if VOID.contains(&name.as_str()) || tag.self_closing {
            self.stack.last_mut().unwrap().kids.push(Node::El(node));
        } else {
            self.stack.push(node);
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
        if name == "br" {
            // `</br>` is read as `<br>` by browsers.
            self.stack.last_mut().unwrap().kids.push(Node::El(ElNode { name, ..ElNode::default() }));
            return;
        }
        if self.open(&name) {
            while self.stack.last().is_some_and(|e| e.name != name) {
                self.pop();
            }
            self.pop();
        }
    }
    fn text(&mut self, s: &str) {
        let top = self.stack.last_mut().unwrap();
        if let Some(Node::Text(t)) = top.kids.last_mut() {
            t.push_str(s);
        } else {
            top.kids.push(Node::Text(s.to_owned()));
        }
    }
}

impl TokenSink for Builder {
    type Handle = ();
    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut t = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => match tag.kind {
                TagKind::StartTag => return t.start(&tag),
                TagKind::EndTag => t.end(&tag),
            },
            // Text inside raw elements is kept in the tree and dropped by the walk.
            Token::CharacterTokens(s) => t.text(&s),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Zone {
    #[default]
    Body,
    Signature,
    Quoted,
}

#[derive(Default)]
struct Walker {
    body: Vec<Block>,
    signature: Vec<Block>,
    quoted: Vec<Block>,
    zone: Zone,
    /// Block quotes being filled, innermost last.
    boxes: Vec<Vec<Block>>,
    cur: Inline,
    /// A space is owed before the next word.
    space: bool,
    /// Marks still open: where they started in `cur`.
    open: Vec<(usize, MarkKind)>,
    /// Open lists: ordered, and the next number.
    lists: Vec<(bool, u32)>,
    marker: Option<String>,
    pre: usize,
    /// Inside a table cell: block edges become line breaks.
    cell: usize,
    /// Inside a link.
    linked: usize,
    /// Inside text the sender set small (12 px or less).
    small: usize,
}

impl Walker {
    fn finish(self) -> Doc {
        let mut d = Doc { body: self.body, signature: self.signature, quoted: self.quoted };
        // Everything was a signature or a quote (a one-line reply above a long thread still has
        // a body): lift the signature back so the message isn't blank.
        if d.body.is_empty() && !d.signature.is_empty() {
            d.body = std::mem::take(&mut d.signature);
        }
        d
    }

    fn kids(&mut self, e: &ElNode) {
        for k in &e.kids {
            match k {
                Node::Text(t) => self.text(t),
                Node::El(el) => self.el(el),
            }
        }
    }

    fn el(&mut self, e: &ElNode) {
        let small = small_font(e);
        self.small += usize::from(small);
        self.el_kind(e);
        self.small -= usize::from(small);
    }

    fn el_kind(&mut self, e: &ElNode) {
        let name = e.name.as_str();
        if DROP.contains(&name) || hidden_el(e) {
            return;
        }
        if self.zone != Zone::Quoted && self.cell == 0 && quote_start(e) {
            self.flush();
            self.zone = Zone::Quoted;
            self.el(e);
            self.flush();
            return;
        }
        if self.zone == Zone::Body && self.cell == 0 && signature(e) {
            self.flush();
            self.zone = Zone::Signature;
            self.kids(e);
            self.flush();
            if self.zone == Zone::Signature {
                self.zone = Zone::Body;
            }
            return;
        }
        match name {
            "br" => self.br(),
            "hr" => {
                self.flush();
                if self.cell == 0 {
                    self.emit(Block::Rule);
                }
            }
            "img" => self.img(e),
            "b" | "strong" => self.marked(e, MarkKind::Bold),
            "i" | "em" | "cite" | "var" => self.marked(e, MarkKind::Italic),
            "code" | "tt" | "kbd" | "samp" => self.marked(e, MarkKind::Code),
            "a" => self.a(e),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = (name.as_bytes()[1] - b'0').min(3);
                self.flush();
                self.kids(e);
                if self.cell > 0 {
                    self.line();
                } else {
                    self.flush_as(|i| Block::Heading(level, i));
                }
            }
            "p" => {
                self.flush();
                self.styled(e);
                self.flush();
            }
            "ul" | "ol" | "dl" if self.cell == 0 => {
                self.flush();
                let start = e.attr("start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
                self.lists.push((name == "ol", start));
                self.kids(e);
                self.flush();
                self.lists.pop();
            }
            "li" | "dt" | "dd" if self.cell == 0 && !self.lists.is_empty() => {
                self.flush();
                let (ordered, n) = self.lists.last_mut().unwrap();
                self.marker = Some(if name != "li" {
                    String::new()
                } else if *ordered {
                    *n += 1;
                    format!("{}.", *n - 1)
                } else {
                    ["•", "◦", "▪"][(self.lists.len() - 1).min(2)].to_owned()
                });
                if name == "dt" {
                    self.marked(e, MarkKind::Bold);
                } else {
                    self.kids(e);
                }
                self.flush();
                self.marker = None;
            }
            "blockquote" if self.cell == 0 => {
                self.flush();
                self.boxes.push(Vec::new());
                self.kids(e);
                self.flush();
                let inner = self.boxes.pop().unwrap_or_default();
                if !inner.is_empty() {
                    self.emit(Block::Quote(inner));
                }
            }
            "pre" if self.cell == 0 => {
                self.flush();
                self.pre += 1;
                self.kids(e);
                self.pre -= 1;
                let text = std::mem::take(&mut self.cur).text;
                self.open.iter_mut().for_each(|o| o.0 = 0);
                let text = text.trim_matches('\n').to_owned();
                if !text.trim().is_empty() {
                    self.emit(Block::Pre(text));
                }
            }
            "table" => self.table(e),
            "tr" => {
                if self.cell > 0 {
                    self.line();
                    self.kids(e);
                    self.line();
                } else {
                    self.flush();
                    self.kids(e);
                    self.flush();
                }
            }
            "td" | "th" => {
                self.space = true;
                self.styled(e);
                self.space = true;
            }
            "div" | "section" | "article" | "header" | "footer" | "nav" | "center" | "address" | "form" | "figure"
            | "figcaption" | "caption" | "main" | "aside" | "ul" | "ol" | "dl" | "li" | "dt" | "dd" | "blockquote" | "pre" => {
                self.line();
                self.styled(e);
                self.line();
            }
            _ => self.styled(e),
        }
    }

    /// Children, bold or italic when the element's style says so.
    fn styled(&mut self, e: &ElNode) {
        let s = e.style();
        let bold = ["font-weight:bold", "font-weight:700", "font-weight:800", "font-weight:900", "font-weight:600"]
            .iter()
            .any(|k| s.contains(k));
        let italic = s.contains("font-style:italic");
        let mut opened = 0;
        if bold && !self.has(&MarkKind::Bold) {
            self.open.push((self.cur.text.len(), MarkKind::Bold));
            opened += 1;
        }
        if italic && !self.has(&MarkKind::Italic) {
            self.open.push((self.cur.text.len(), MarkKind::Italic));
            opened += 1;
        }
        self.kids(e);
        for _ in 0..opened {
            self.close_mark();
        }
    }

    fn has(&self, k: &MarkKind) -> bool {
        self.open.iter().any(|(_, o)| std::mem::discriminant(o) == std::mem::discriminant(k))
    }

    fn marked(&mut self, e: &ElNode, kind: MarkKind) {
        if self.has(&kind) || self.pre > 0 {
            return self.kids(e);
        }
        self.open.push((self.cur.text.len(), kind));
        self.kids(e);
        self.close_mark();
    }

    fn close_mark(&mut self) {
        let Some((start, kind)) = self.open.pop() else { return };
        self.push_mark(start, self.cur.text.len(), kind);
    }

    fn push_mark(&mut self, mut start: usize, end: usize, kind: MarkKind) {
        let t = &self.cur.text;
        while start < end && t[start..].starts_with(char::is_whitespace) {
            start += t[start..].chars().next().map_or(1, char::len_utf8);
        }
        let end = start + t[start..end].trim_end().len();
        if end > start {
            self.cur.marks.push(Mark { start, end, kind });
        }
    }

    fn a(&mut self, e: &ElNode) {
        let href = e.attr("href").map(str::trim).filter(|h| {
            let l = h.to_ascii_lowercase();
            l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:")
        });
        let Some(href) = href else { return self.styled(e) };
        if self.linked > 0 {
            return self.styled(e);
        }
        if self.cell == 0 && button(e) {
            // A call to action: its own block.
            let before = std::mem::take(&mut self.cur);
            let open = std::mem::take(&mut self.open);
            let space = std::mem::replace(&mut self.space, false);
            self.linked += 1;
            self.kids(e);
            self.linked -= 1;
            let mut label = std::mem::replace(&mut self.cur, before);
            self.open = open;
            self.space = space;
            let text = label.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() && text.chars().count() <= 48 {
                self.flush();
                label = Inline { marks: vec![Mark { start: 0, end: text.len(), kind: MarkKind::Link(href.to_owned()) }], text };
                self.emit(Block::Button(label));
                return;
            }
            // Too long for a button: read it as a link after all.
        }
        let start = self.cur.text.len();
        self.linked += 1;
        self.styled(e);
        self.linked -= 1;
        let end = self.cur.text.len();
        if end > start {
            self.push_mark(start, end, MarkKind::Link(href.to_owned()));
        }
    }

    fn img(&mut self, e: &ElNode) {
        if self.linked > 0 || self.cell > 0 {
            return;
        }
        let tiny = |a: &str| e.attr(a).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok()).is_some_and(|v| v <= 4.0);
        if tiny("width") || tiny("height") {
            return;
        }
        let alt = e.attr("alt").map(|a| decode_entities(a).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let lower = alt.to_ascii_lowercase();
        let junk = ["logo", "icon", "spacer", "pixel", "facebook", "twitter", "instagram", "linkedin", "youtube", "tiktok", "image", "photo", "banner"];
        if alt.chars().count() < 4 || junk.iter().any(|j| lower == *j || lower.ends_with(&format!(" {j}")) || lower.starts_with(&format!("{j} "))) {
            return;
        }
        self.flush();
        self.emit(Block::Image { alt });
    }

    fn table(&mut self, e: &ElNode) {
        if self.cell == 0
            && let Some((rows, header)) = data_table(e)
        {
            self.flush();
            let mut out = Vec::new();
            for row in rows {
                let mut cells = Vec::new();
                for c in row {
                    self.cell += 1;
                    self.kids(c);
                    self.cell -= 1;
                    let i = self.take_inline();
                    cells.push(i.unwrap_or_default());
                }
                if cells.iter().any(|c| !c.text.is_empty()) {
                    out.push(cells);
                }
            }
            // Columns empty in every row go.
            let width = out.iter().map(Vec::len).max().unwrap_or(0);
            let keep: Vec<bool> = (0..width).map(|i| out.iter().any(|r| r.get(i).is_some_and(|c| !c.text.is_empty()))).collect();
            for r in &mut out {
                let mut i = 0;
                r.retain(|_| {
                    let k = keep.get(i).copied().unwrap_or(true);
                    i += 1;
                    k
                });
            }
            if out.len() >= 2 {
                self.emit(Block::Table { rows: out, header });
            } else {
                for r in out {
                    for c in r {
                        self.emit(Block::Para(c));
                    }
                }
            }
            return;
        }
        if self.cell > 0 {
            self.line();
            self.kids(e);
            self.line();
        } else {
            self.flush();
            self.kids(e);
            self.flush();
        }
    }

    // ── text ──

    fn text(&mut self, s: &str) {
        let s = if s.contains('&') { decode_entities(s) } else { s.to_owned() };
        if self.pre > 0 {
            let clean: String = s.chars().filter(|c| !invisible(*c)).collect();
            self.cur.text.push_str(&clean);
            return;
        }
        let words: Vec<&str> = s.split(char::is_whitespace).collect();
        for (i, w) in words.iter().enumerate() {
            if i > 0 {
                self.space = true;
            }
            let w: String = w.chars().filter(|c| !invisible(*c)).collect();
            if w.is_empty() {
                continue;
            }
            self.word(&w);
        }
    }

    fn word(&mut self, w: &str) {
        if self.space && !self.cur.text.is_empty() && !self.cur.text.ends_with('\n') {
            self.cur.text.push(' ');
        }
        self.space = false;
        if let Some((shown, url)) = bare_url(w) {
            let start = self.cur.text.len();
            self.cur.text.push_str(&shown);
            if self.linked == 0 {
                let end = self.cur.text.len();
                self.cur.marks.push(Mark { start, end, kind: MarkKind::Link(url) });
            }
            return;
        }
        self.cur.text.push_str(w);
    }

    /// A line break inside the paragraph; a second in a row ends the paragraph.
    fn br(&mut self) {
        if self.pre > 0 {
            self.cur.text.push('\n');
            return;
        }
        if self.cur.text.trim().is_empty() {
            return;
        }
        if self.cur.text.ends_with('\n') && self.cell == 0 {
            self.flush();
        } else {
            self.cur.text.push('\n');
            self.space = false;
        }
    }

    fn line(&mut self) {
        if self.pre > 0 {
            return;
        }
        if !self.cur.text.trim().is_empty() && !self.cur.text.ends_with('\n') {
            self.cur.text.push('\n');
        }
        self.space = false;
    }

    /// Ends the paragraph being written.
    fn flush(&mut self) {
        if self.cell > 0 {
            return self.line();
        }
        let item = (!self.lists.is_empty()).then(|| (self.lists.len() as u8 - 1, self.marker.take().unwrap_or_default()));
        match item {
            Some((depth, marker)) => self.flush_as(move |body| Block::Item { depth, marker, body }),
            None if self.small > 0 => self.flush_as(Block::Fine),
            None => self.flush_as(Block::Para),
        }
    }

    fn flush_as(&mut self, f: impl FnOnce(Inline) -> Block) {
        if let Some(i) = self.take_inline() {
            let b = f(i);
            self.emit(b);
        }
    }

    /// The paragraph so far, trimmed, with open marks carried over to the next one.
    fn take_inline(&mut self) -> Option<Inline> {
        let len = self.cur.text.len();
        let open: Vec<(usize, MarkKind)> = self.open.clone();
        for (start, kind) in open {
            self.push_mark(start, len, kind);
        }
        for o in &mut self.open {
            o.0 = 0;
        }
        self.space = false;
        let cur = std::mem::take(&mut self.cur);
        trim(cur)
    }

    fn emit(&mut self, b: Block) {
        if let Some(bx) = self.boxes.last_mut() {
            bx.push(b);
            return;
        }
        let b = match b {
            Block::Para(i) if i.text.len() < 400 && i.text.to_ascii_lowercase().contains("unsubscribe") => Block::Fine(i),
            b => b,
        };
        if self.zone == Zone::Body
            && let Block::Para(i) = &b
        {
            if attribution(&i.text) {
                self.zone = Zone::Quoted;
            } else if i.text.starts_with("Sent from my ") && i.text.len() < 60 {
                self.signature.push(b);
                return;
            }
        }
        match self.zone {
            Zone::Body => self.body.push(b),
            Zone::Signature => self.signature.push(b),
            Zone::Quoted => self.quoted.push(b),
        }
    }
}

/// `inline` without leading or trailing whitespace, with each line trimmed; marks follow.
fn trim(i: Inline) -> Option<Inline> {
    // Rebuild char by char, mapping old byte offsets to new.
    let mut text = String::with_capacity(i.text.len());
    let mut map = vec![0usize; i.text.len() + 1];
    let lines: Vec<&str> = i.text.split('\n').collect();
    let mut at = 0;
    for (n, line) in lines.iter().enumerate() {
        let lead = line.len() - line.trim_start().len();
        let body = line.trim();
        for k in 0..=line.len() {
            map[at + k] = text.len() + k.saturating_sub(lead).min(body.len());
        }
        if body.is_empty() {
        } else {
            if !text.is_empty() {
                text.push('\n');
                for k in 0..=line.len() {
                    map[at + k] = text.len() + k.saturating_sub(lead).min(body.len());
                }
            }
            text.push_str(body);
        }
        at += line.len();
        if n + 1 < lines.len() {
            map[at] = text.len();
            at += 1;
        }
    }
    if text.is_empty() {
        return None;
    }
    let marks = i
        .marks
        .into_iter()
        .filter_map(|m| {
            let (s, e) = (map[m.start.min(map.len() - 1)], map[m.end.min(map.len() - 1)]);
            let e = e.min(text.len());
            (e > s && text.is_char_boundary(s) && text.is_char_boundary(e)).then_some(Mark { start: s, end: e, kind: m.kind })
        })
        .collect();
    Some(Inline { text, marks })
}

fn hidden_el(e: &ElNode) -> bool {
    hidden_pairs(e.attrs.iter().map(|(n, v)| (n.as_str(), v.as_str())))
}

/// Text the sender set at 12 px or less: footers and fine print.
fn small_font(e: &ElNode) -> bool {
    let s = e.style();
    let Some(at) = s.find("font-size:") else { return false };
    let v = &s[at + 10..];
    let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let unit = &v[num.len()..];
    num.parse::<f32>().is_ok_and(|n| n > 1.0 && ((unit.starts_with("px") && n <= 12.0) || (unit.starts_with("pt") && n <= 9.0)))
}

/// Where a mail client starts the quoted history.
fn quote_start(e: &ElNode) -> bool {
    e.has_class(|c| {
        matches!(
            c,
            "gmail_quote" | "gmail_quote_container" | "yahoo_quoted" | "moz-cite-prefix" | "protonmail_quote" | "outlookmessageheader"
        )
    }) || e.attr("id").is_some_and(|i| {
        matches!(i.to_ascii_lowercase().as_str(), "divrplyfwdmsg" | "appendonsend" | "mail-editor-reference-message-container")
    }) || (e.name == "blockquote" && e.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("cite")))
}

fn signature(e: &ElNode) -> bool {
    e.has_class(|c| matches!(c, "gmail_signature" | "signature" | "moz-signature"))
        || e.attr("data-smartmail").is_some_and(|v| v == "gmail_signature")
        || e.attr("id").is_some_and(|i| i.eq_ignore_ascii_case("signature"))
}

/// "On Tue, Dec 16, 2026 at 3:12 PM Ada <ada@x> wrote:" and the Outlook divider.
fn attribution(t: &str) -> bool {
    let t = t.trim();
    let one = t.replace('\n', " ");
    (one.len() < 300 && one.starts_with("On ") && one.ends_with("wrote:"))
        || (one.len() < 300 && one.starts_with("Le ") && one.ends_with("a écrit :"))
        || one.starts_with("-----Original Message-----")
        || (one.starts_with("From:") && one.contains("Sent:") && one.contains("Subject:"))
}

/// A link styled as a button: a filled or padded box, or named one.
fn button(e: &ElNode) -> bool {
    let s = e.style();
    let named = e.has_class(|c| c.contains("button") || c.contains("btn") || c.contains("cta"));
    let boxed = (s.contains("background") && !s.contains("background:none") && !s.contains("background-color:transparent"))
        || (s.contains("padding") && (s.contains("border") || s.contains("display:inline-block") || s.contains("display:block")));
    (named || boxed || e.attr("role") == Some("button")) && e.text_len() > 0 && !e.any(&|k| k.name == "table")
}

/// A table that holds data rather than lays out the page: no tables inside, at least two rows,
/// two to four short cells a row. Returns its rows' cells and whether the first row heads it.
fn data_table(e: &ElNode) -> Option<(Vec<Vec<&ElNode>>, bool)> {
    if e.any(&|k| k.name == "table") {
        return None;
    }
    let mut rows: Vec<&ElNode> = Vec::new();
    collect(e, "tr", &mut rows);
    let mut out = Vec::new();
    let mut wide = 0;
    let mut total = 0;
    let mut header = false;
    for (i, r) in rows.iter().enumerate() {
        let cells: Vec<&ElNode> = r
            .kids
            .iter()
            .filter_map(|k| match k {
                Node::El(c) if (c.name == "td" || c.name == "th") && !hidden_el(c) => Some(c),
                _ => None,
            })
            .collect();
        let full: Vec<usize> = cells.iter().map(|c| c.text_len()).collect();
        if full.iter().all(|&n| n == 0) {
            continue;
        }
        if cells.len() > 5 || full.iter().any(|&n| n > 90) {
            return None;
        }
        let blocks = |c: &&ElNode| c.any(&|k| matches!(k.name.as_str(), "ul" | "ol" | "blockquote" | "h1" | "h2" | "img"));
        if cells.iter().any(blocks) {
            return None;
        }
        if full.iter().filter(|&&n| n > 0).count() >= 2 {
            wide += 1;
        }
        if i == 0 && cells.iter().all(|c| c.name == "th") {
            header = true;
        }
        total += full.iter().sum::<usize>();
        out.push(cells);
    }
    (out.len() >= 2 && wide * 2 >= out.len() && total < 3000).then_some((out, header))
}

fn collect<'a>(e: &'a ElNode, name: &str, out: &mut Vec<&'a ElNode>) {
    for k in &e.kids {
        if let Node::El(c) = k {
            if c.name == name {
                out.push(c);
            } else if c.name != "table" {
                collect(c, name, out);
            }
        }
    }
}

/// A bare URL word: what to show (its site, or the address of a mailto) and where it leads.
fn bare_url(w: &str) -> Option<(String, String)> {
    let core = w.trim_matches(|c| matches!(c, '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\'' | ',' | '.' | ';'));
    let lower = core.to_ascii_lowercase();
    let url = if lower.starts_with("http://") || lower.starts_with("https://") {
        core.to_owned()
    } else if lower.starts_with("www.") && core.len() > 5 {
        format!("https://{core}")
    } else {
        return None;
    };
    let rest = url.split_once("//").map_or(url.as_str(), |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        return None;
    }
    let path = &rest[rest.find(['/', '?', '#']).unwrap_or(rest.len())..];
    let shown = if path.len() <= 1 {
        host.to_owned()
    } else if path.len() <= 24 && !path.contains('?') {
        format!("{host}{}", path.trim_end_matches('/'))
    } else {
        host.to_owned()
    };
    Some((shown, url))
}

// ── Plain text ──────────────────────────────────────────────────────────────────────────────

/// The structure of a plain-text body.
pub fn from_plain(text: &str) -> Doc {
    let text = decode_entities(text);
    let mut w = Walker::default();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut quote: Vec<String> = Vec::new();
    let flush_quote = |w: &mut Walker, q: &mut Vec<String>| {
        if q.is_empty() {
            return;
        }
        w.flush();
        let inner = from_plain(&q.join("\n"));
        q.clear();
        let mut blocks = inner.body;
        blocks.extend(inner.signature);
        blocks.extend(inner.quoted);
        if !blocks.is_empty() {
            // Quoted lines read as the earlier mail when nothing written comes after them.
            w.emit(Block::Quote(blocks));
        }
    };
    while i < lines.len() {
        let raw = lines[i].trim_end();
        i += 1;
        let t = raw.trim();
        if let Some(q) = t.strip_prefix('>') {
            quote.push(q.strip_prefix(' ').unwrap_or(q).to_owned());
            continue;
        }
        flush_quote(&mut w, &mut quote);
        if raw == "-- " || t == "--" || t == "—" {
            w.flush();
            if w.zone == Zone::Body {
                w.zone = Zone::Signature;
            }
            continue;
        }
        if t.is_empty() {
            w.flush();
            continue;
        }
        if t.len() >= 3 && t.chars().all(|c| matches!(c, '-' | '_' | '=' | '*' | '~')) {
            w.flush();
            w.emit(Block::Rule);
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if let Some((marker, rest)) = list_marker(t) {
            w.flush();
            w.lists.clear();
            for _ in 0..=(indent / 2).min(3) {
                w.lists.push((false, 1));
            }
            w.marker = Some(marker);
            plain_words(&mut w, rest);
            // Following lines indented under the item continue it.
            while i < lines.len() {
                let next = lines[i];
                let nt = next.trim();
                if nt.is_empty() || list_marker(nt).is_some() || nt.starts_with('>') || next.len() - next.trim_start().len() <= indent {
                    break;
                }
                w.line();
                plain_words(&mut w, nt);
                i += 1;
            }
            w.flush();
            w.lists.clear();
            continue;
        }
        if !w.cur.text.is_empty() {
            w.line();
        }
        plain_words(&mut w, t);
    }
    flush_quote(&mut w, &mut quote);
    w.flush();
    w.finish()
}

fn list_marker(t: &str) -> Option<(String, &str)> {
    for b in ["- ", "* ", "• ", "· ", "– "] {
        if let Some(rest) = t.strip_prefix(b)
            && !rest.trim().is_empty()
        {
            return Some(("•".into(), rest));
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") "))
            && !r.trim().is_empty()
        {
            return Some((format!("{}.", &t[..digits]), r));
        }
    }
    None
}

/// One line of plain text: `[image: …]` and lone brackets go, `*bold*` and `_italic_` mark.
fn plain_words(w: &mut Walker, line: &str) {
    let mut line = line.to_owned();
    while let Some(a) = line.find("[image:") {
        match line[a..].find(']') {
            Some(b) => line.replace_range(a..a + b + 1, ""),
            None => line.truncate(a),
        }
    }
    for word in line.split_whitespace() {
        if matches!(word, "(" | ")" | "<" | ">" | "[" | "]") {
            continue;
        }
        let (mut word, mut close) = (word, None);
        for (c, kind) in [('*', MarkKind::Bold), ('_', MarkKind::Italic)] {
            if word.len() > 1 && word.starts_with(c) && !w.has(&kind) {
                w.space_then_open(kind.clone());
                word = &word[1..];
            }
            let tail = word.trim_end_matches([',', '.', ':', ';', '!', '?']);
            if tail.len() > 1 && tail.ends_with(c) && w.has(&kind) {
                close = Some((tail.len() - 1, word.len()));
            }
        }
        match close {
            Some((cut, len)) => {
                let (body, rest) = (&word[..cut], &word[cut + 1..len]);
                w.word(body);
                w.close_mark();
                w.cur.text.push_str(rest);
            }
            None => {
                let shown = word;
                w.space = w.space || !w.cur.text.is_empty() && !w.cur.text.ends_with(['\n', ' ']);
                w.word(shown);
            }
        }
        w.space = true;
    }
}

impl Walker {
    fn space_then_open(&mut self, kind: MarkKind) {
        if self.space && !self.cur.text.is_empty() && !self.cur.text.ends_with('\n') {
            self.cur.text.push(' ');
        }
        self.space = false;
        self.open.push((self.cur.text.len(), kind));
    }
}

/// The text of blocks, for tests and copying.
pub fn plain(blocks: &[Block]) -> String {
    let mut out = Vec::new();
    for b in blocks {
        out.push(match b {
            Block::Para(i) | Block::Heading(_, i) | Block::Button(i) | Block::Fine(i) => i.text.clone(),
            Block::Item { marker, body, .. } => format!("{marker} {}", body.text).trim().to_owned(),
            Block::Quote(q) => plain(q).lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"),
            Block::Table { rows, .. } => rows.iter().map(|r| r.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join(" | ")).collect::<Vec<_>>().join("\n"),
            Block::Image { alt } => format!("[{alt}]"),
            Block::Rule => "---".into(),
            Block::Pre(p) => p.clone(),
        });
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structure_survives() {
        let d = from_html(
            "<h1>Big news</h1><p>Hello <b>Zack</b>, see <a href=\"https://x.example/a\">the menu</a>.</p>\
             <ul><li>One</li><li>Two<ul><li>Two-a</li></ul></li></ul>\
             <table><tr><td>Subtotal</td><td>$40.00</td></tr><tr><td>Tax</td><td>$2.60</td></tr></table>\
             <a href=\"https://x.example/t\" style=\"background:#000;padding:12px\">Track package</a>\
             <div class=\"gmail_signature\">Priya<br>Raman Studio</div>\
             <div class=\"gmail_quote\">On Tue, Bob wrote:<blockquote>old</blockquote></div>",
        );
        assert_eq!(
            plain(&d.body),
            "Big news\n\nHello Zack, see the menu.\n\n• One\n\n• Two\n\n◦ Two-a\n\nSubtotal | $40.00\nTax | $2.60\n\nTrack package"
        );
        assert_eq!(plain(&d.signature), "Priya\nRaman Studio");
        assert!(plain(&d.quoted).contains("old"));
        let Block::Para(p) = &d.body[1] else { panic!() };
        assert_eq!(&p.text[p.marks[0].start..p.marks[0].end], "Zack");
        assert_eq!(&p.text[p.marks[1].start..p.marks[1].end], "the menu");
    }

    #[test]
    fn plain_reads_lists_quotes_and_signatures() {
        let d = from_plain("Hi,\n\nTwo things:\n- the *cabin* is booked\n- see https://example.com/cabins/21\n\nOn Tue, Ada wrote:\n> hello\n\n-- \nPriya");
        assert_eq!(plain(&d.body), "Hi,\n\nTwo things:\n\n• the cabin is booked\n\n• see example.com/cabins/21");
        assert!(!d.quoted.is_empty());
    }
}
