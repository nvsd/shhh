//! What an agent wrote, as it meant it to look: paragraphs, lists, code and links you can press.

use rune::{El, Link, Span, Tx, col, el, rich, row, text};
use rune::tok::TextStyle;

use super::Notch;
use super::look::{BLACK, CODE, STRONG, blue, faint, soft};
use crate::discord_md::{self as md, Block, Run};

/// `words` in blocks, set in `font`.
pub fn prose(words: &str, font: TextStyle, ink: rune::Color) -> El {
    let blocks = md::parse(words);
    blocks.iter().fold(col().w_full().gap(9.0), |out, b| out.child(block(b, font, ink)))
}

fn block(b: &Block, font: TextStyle, ink: rune::Color) -> El {
    match b {
        Block::Para(runs) => runs_in(runs, font, ink),
        Block::Heading(_, runs) => runs_in(runs, STRONG, ink),
        Block::Sub(runs) => runs_in(runs, font, faint()),
        Block::Quote(blocks) => {
            let inside = blocks.iter().fold(col().grow(1.0).shrink().gap(6.0), |out, b| out.child(block(b, font, soft())));
            row().w_full().gap(12.0).child(el().w(2.0).h_full().radius(1.0).fill(faint())).child(inside)
        }
        Block::Code { text: code, .. } => {
            col().w_full().px(14.0).py(10.0).radius(10.0).fill(BLACK).child(text(code.clone()).font(CODE).color(soft()).selectable(true).wrap())
        }
        Block::List { ordered, start, items } => items.iter().enumerate().fold(col().w_full().gap(5.0), |list, (i, item)| {
            let lead = if *ordered { format!("{}.", *start as usize + i) } else { "•".to_owned() };
            list.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(text(lead).font(font).color(faint()).min_w(12.0))
                    .child(col().grow(1.0).shrink().child(runs_in(item, font, ink))),
            )
        }),
    }
}

fn runs_in(runs: &[Run], font: TextStyle, ink: rune::Color) -> El {
    let mut all = String::new();
    let (mut spans, mut links) = (Vec::new(), Vec::new());
    for r in runs {
        let from = all.len();
        all.push_str(&r.text);
        let mut span = Span::new(from, all.len());
        if r.has(md::BOLD) {
            span = span.bold();
        }
        if r.has(md::ITALIC) {
            span = span.italic();
        }
        if r.has(md::CODE) {
            span = span.mono();
        }
        if let Some(url) = r.url.as_ref().filter(|_| r.has(md::LINK)) {
            span = span.color(blue());
            links.push(Link::new(from..all.len(), url.clone()));
        }
        if span != Span::new(from, all.len()) {
            spans.push(span);
        }
    }
    let words = rich(all, spans).font(font).color(ink).selectable(true).wrap();
    links.into_iter().fold(words, El::link).on_link(|_: &mut Notch, url: &str, tx: &mut Tx| open(url, tx))
}

/// `words` without the lines that are only a link to an artifact, for a page that shows those
/// links itself.
pub fn without_links(words: &str) -> String {
    let only_link = |l: &&str| {
        let l = l.trim();
        l.starts_with('[') && l.ends_with(')') && l.matches("](").count() == 1 && made(l).iter().any(|m| m.what == Kind::Artifact)
    };
    words.lines().filter(|l| !only_link(l)).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// Open a page in the person's browser.
pub fn open(url: &str, tx: &mut Tx) {
    if let Err(e) = tx.open_url(url) {
        crate::problems::report(format!("Couldn't open {url}: {e:?}"));
    }
}

/// Something a thread made that has a page of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub what: Kind,
    pub name: Box<str>,
    pub url: Box<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PullRequest,
    Artifact,
}

/// The pull requests and artifacts `words` link to.
pub fn made(words: &str) -> Vec<Made> {
    fn of(runs: &[Run], out: &mut Vec<Made>) {
        for r in runs {
            let Some(url) = r.url.as_deref() else { continue };
            // A bare link names itself badly.
            let named = !r.text.starts_with("http");
            let pull = url.strip_prefix("https://github.com/").and_then(|p| p.split_once("/pull/")).map(|(_, n)| {
                n.chars().take_while(char::is_ascii_digit).collect::<String>()
            });
            let artifact = ["https://claude.ai/artifact/", "https://claude.ai/public/artifacts/"].iter().any(|a| url.starts_with(a));
            let (what, name) = match pull {
                Some(n) if !n.is_empty() => (Kind::PullRequest, format!("#{n}")),
                _ if artifact => (Kind::Artifact, if named { r.text.clone() } else { "Artifact".into() }),
                _ => continue,
            };
            if out.iter().all(|m| *m.url != *url) {
                out.push(Made { what, name: name.into(), url: url.into() });
            }
        }
    }
    fn walk(blocks: &[Block], out: &mut Vec<Made>) {
        for b in blocks {
            match b {
                Block::Para(r) | Block::Heading(_, r) | Block::Sub(r) => of(r, out),
                Block::Quote(b) => walk(b, out),
                Block::List { items, .. } => items.iter().for_each(|r| of(r, out)),
                Block::Code { .. } => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&md::parse(words), &mut out);
    out
}
