//! Discord messages drawn from their markup: styled text, quotes, code, lists, headings,
//! mentions, custom emoji, spoilers, links, and embed cards. Parsing is in `crate::discord_md`.

use rune::tok::TextStyle;
use rune::{El, Link, Span, Tx, col, el, rich, row, text};

use super::theme::{Theme, ty};
use crate::State;
use crate::discord_md::{self as md, Block, Run};
use crate::model::{Card, Msg};

const H1: TextStyle = TextStyle::new(22.0, 650.0).lh(30.0);
const H2: TextStyle = TextStyle::new(18.0, 650.0).lh(26.0);
const H3: TextStyle = TextStyle::new(16.0, 600.0).lh(24.0);
const JUMBO: TextStyle = TextStyle::new(40.0, 400.0).lh(48.0);

/// What a block of text needs to know to draw.
struct Ctx<'a> {
    t: &'a Theme,
    /// Message id, for spoiler reveal.
    id: &'a str,
    revealed: bool,
}

/// The body of one Discord message: every block, top to bottom.
pub fn body(m: &Msg, s_revealed: bool, t: &Theme) -> El {
    let cx = Ctx { t, id: &m.id, revealed: s_revealed };
    let blocks = md::parse(&m.text);
    let mut c = col().gap(6.0).shrink().min_w(0.0);
    if md::jumbo(&blocks) {
        let Block::Para(runs) = &blocks[0] else { unreachable!() };
        let words: String = runs.iter().map(|r| r.text.as_str()).collect();
        return c.child(text(words).font(JUMBO).color(t.ink).selectable(true));
    }
    for (i, b) in blocks.iter().enumerate() {
        c = c.child(block(b, &cx, ty::MSG).key(format!("b{i}")));
    }
    c
}

fn block(b: &Block, cx: &Ctx, base: TextStyle) -> El {
    let t = cx.t;
    match b {
        Block::Para(runs) => line(runs, cx, base, t.ink),
        Block::Heading(level, runs) => {
            let f = match level {
                1 => H1,
                2 => H2,
                _ => H3,
            };
            el().w_full().pt(if *level == 1 { 6.0 } else { 2.0 }).child(line(runs, cx, f, t.ink))
        }
        Block::Sub(runs) => line(runs, cx, ty::META, t.ink3),
        Block::Quote(inner) => {
            let mut c = col().grow(1.0).shrink().min_w(0.0).gap(4.0);
            for (i, b) in inner.iter().enumerate() {
                c = c.child(block(b, cx, base).key(format!("q{i}")));
            }
            row().w_full()
                .gap(12.0)
                .child(el().w(3.0).self_stretch().radius(1.5).fill(t.line2))
                .child(c)
        }
        Block::Code { lang, text: code } => {
            let mut c = col()
                .w_full()
                .max_w(640.0)
                .radius(8.0)
                .fill(t.hov)
                .border(0.5, t.line)
                .px(12.0)
                .py(10.0)
                .gap(4.0);
            if !lang.is_empty() {
                c = c.child(text(lang.clone()).font(ty::META_500).color(t.ink3));
            }
            c.child(text(code.clone()).font(ty::CODE).color(t.ink).wrap().selectable(true))
        }
        Block::List { ordered, start, items } => {
            let mut c = col().w_full().gap(2.0);
            for (i, item) in items.iter().enumerate() {
                let mark = if *ordered { format!("{}.", start + i as u32) } else { "•".into() };
                c = c.child(
                    row().key(format!("li{i}"))
                        .w_full()
                        .gap(8.0)
                        .child(el().w(if *ordered { 20.0 } else { 12.0 }).child(text(mark).font(base).color(t.ink3)))
                        .child(line(item, cx, base, t.ink).grow(1.0).shrink()),
                );
            }
            c
        }
    }
}

/// One stretch of styled runs as wrapping rich text, with its links pressable.
fn line(runs: &[Run], cx: &Ctx, font: TextStyle, color: rune::Color) -> El {
    let t = cx.t;
    let mut content = String::new();
    let mut spans = Vec::new();
    let mut links = Vec::new();
    for r in runs {
        let start = content.len();
        if r.has(md::STRIKE) && !r.has(md::CODE) {
            for ch in r.text.chars() {
                content.push(ch);
                if !ch.is_whitespace() {
                    content.push('\u{0336}');
                }
            }
        } else {
            content.push_str(&r.text);
        }
        let end = content.len();
        let mut sp = Span::new(start, end);
        if r.has(md::BOLD) {
            sp = sp.weight(600.0);
        }
        if r.has(md::ITALIC) {
            sp = sp.italic();
        }
        if r.has(md::UNDER) {
            sp = sp.underline(color);
        }
        if r.has(md::STRIKE) {
            // Rune has no strike-through: each letter carries a combining long stroke, muted.
            sp = sp.color(t.ink3);
        }
        if r.has(md::CODE) {
            sp = sp.mono().size(font.size - 1.5).bg(t.rise, 3.0);
        }
        if r.has(md::MENTION) {
            sp = sp.weight(500.0).color(t.sig).bg(t.sig.alpha(t.tint), 2.0);
        }
        if r.has(md::TIME) {
            sp = sp.bg(t.rise, 2.0);
        }
        if r.has(md::EMOJI) {
            sp = sp.color(t.ink2).weight(500.0);
        }
        if r.has(md::LINK) {
            sp = sp.color(t.sig).underline(t.sig.alpha(0.35));
            if let Some(url) = &r.url {
                links.push(Link::new(start..end, url.clone()));
            }
        }
        if r.has(md::SPOILER) {
            if cx.revealed {
                sp = sp.bg(t.rise, 2.0);
            } else {
                sp = sp.color(t.ink3.alpha(0.0)).bg(t.ink3, 2.0);
                links.push(Link::new(start..end, format!("spoiler:{}", cx.id)));
            }
        }
        spans.push(sp);
    }
    let mut e = rich(content, spans).font(font).color(color).wrap().shrink().min_w(0.0).selectable(true);
    let any = !links.is_empty();
    for l in links {
        e = e.link(l);
    }
    if any {
        e = e.on_link(|s: &mut State, id: &str, tx: &mut Tx| {
            if let Some(m) = id.strip_prefix("spoiler:") {
                s.spoilers.insert(m.to_owned());
            } else {
                let _ = tx.open_url(id);
            }
        });
    }
    e
}

/// A link preview or bot card: a coloured edge, the site, the title as a link, the text, fields.
pub fn card(c: &Card, key: String, t: &Theme) -> El {
    let edge = c.color.filter(|c| *c != 0).and_then(|c| rune::hex(&format!("#{c:06x}"))).unwrap_or(t.line2);
    let cx = Ctx { t, id: "", revealed: true };
    let mut inner = col().w_full().min_w(0.0).gap(4.0).px(12.0).py(10.0);
    if !c.site.is_empty() {
        inner = inner.child(text(c.site.clone()).font(ty::META_500).color(t.ink3).truncate());
    }
    if !c.title.is_empty() {
        let mut title = text(c.title.clone()).font(ty::UI_600).color(if c.url.is_empty() { t.ink } else { t.sig }).wrap();
        if !c.url.is_empty() {
            let url = c.url.clone();
            title = title.role("link").cursor(rune::Cursor::Pointer).on_press(move |_: &mut State, tx: &mut Tx| {
                let _ = tx.open_url(&url);
            });
        }
        inner = inner.child(title);
    }
    if !c.description.is_empty() {
        for (i, b) in md::parse(&c.description).iter().enumerate() {
            inner = inner.child(block(b, &cx, ty::SM).key(format!("d{i}")));
        }
    }
    if !c.fields.is_empty() {
        let mut f = col().gap(6.0).pt(2.0);
        for (i, (name, value)) in c.fields.iter().enumerate() {
            f = f.child(
                col().key(format!("f{i}"))
                    .gap(0.0)
                    .child(text(name.clone()).font(ty::META_600).color(t.ink2))
                    .child(line(&md::inline(value), &cx, ty::SM, t.ink)),
            );
        }
        inner = inner.child(f);
    }
    if c.image {
        inner = inner.child(
            el().w(240.0)
                .h(136.0)
                .mt(4.0)
                .radius(6.0)
                .fill(t.rise)
                .role("img")
                .label(if c.title.is_empty() { "Preview" } else { c.title.as_str() }),
        );
    }
    row().key(key)
        .w_full()
        .max_w(520.0)
        .my(2.0)
        .radius(8.0)
        .fill(t.hov)
        .border_sides([0.0, 0.0, 0.0, 3.0], edge)
        .child(inner)
}
