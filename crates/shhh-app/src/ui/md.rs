//! Rich text for what AI writes: Markdown (headings, lists, tables, quotes, links) with
//! syntax-coloured code in JetBrains Mono, all in Seven Years' tokens.
use rune::El;
use rune::tok::TextStyle;
use rune_kit_core::syntax::SyntaxTheme;
use rune_kit_core::{Kit, Markdown, MarkdownStyle};

use super::theme::{Theme, ty};
use crate::State;

/// Rune's kit with Shhh's surfaces and inks, so everything derived from it (syntax colours,
/// table rules) follows the theme.
fn kit(t: &Theme) -> Kit {
    let mut k = Kit::neutral(t.dark);
    let c = &mut k.c;
    c.text_base = t.ink;
    c.text_muted = t.ink2;
    c.text_faint = t.ink3;
    c.text_accent = t.sig;
    c.layer_01 = t.hov;
    c.layer_02 = t.rise;
    c.layer_03 = t.line2;
    c.border_muted = t.line;
    c.border_base = t.line2;
    c.border_strong = t.line2;
    c.hover = t.hov;
    c.pressed = t.rise;
    k.ty.body = ty::MSG;
    k.ty.mono = ty::CODE;
    k
}

pub fn style(t: &Theme) -> MarkdownStyle {
    let k = kit(t);
    let head = |size: f32, lh: f32| TextStyle::new(size, 600.0).lh(lh);
    MarkdownStyle::from_kit(&k)
        .syntax_theme(SyntaxTheme::from_kit(&k))
        .text(t.ink)
        .muted(t.ink2)
        .body_font(ty::MSG)
        .heading_font(1, head(20.0, 28.0))
        .heading_font(2, head(17.0, 24.0))
        .heading_font(3, head(15.0, 24.0))
        .heading_color(t.ink)
        .heading_margin(1, 20.0, 8.0)
        .heading_margin(2, 16.0, 6.0)
        .heading_margin(3, 12.0, 4.0)
        .paragraph_margin(0.0, 12.0)
        .strong_weight(600.0)
        .link(t.sig)
        .link_underline(t.sig.alpha(0.35))
        .inline_code_bg(t.rise)
        .inline_code_text(t.ink)
        .inline_code_font(0.87, 400.0)
        .code_block(t.hov, t.line)
        .code_block_font(ty::CODE)
        .code_block_text(t.ink)
        .code_block_radius(8.0)
        .code_block_padding(14.0, 12.0)
        .code_margin(4.0, 14.0)
        .quote(t.line2, 2.0, 12.0, t.ink2)
        .rule(t.line)
        .list(22.0, 4.0)
        .table(t.line, t.hov)
        .table_font(ty::SM)
        .table_tabular_figures(false)
        .table_cell_padding(12.0, 8.0)
        .table_radius(8.0)
}

/// An AI answer as rich text. Links open in the browser.
pub fn markdown(src: &str, key: String, t: &Theme) -> El {
    Markdown::new(src)
        .key(key)
        .on_link_tx(|_: &mut State, url: &str, tx: &mut rune::Tx| {
            let _ = tx.open_url(url);
        })
        .render(&style(t))
}
