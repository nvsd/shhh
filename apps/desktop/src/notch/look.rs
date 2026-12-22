//! What the open island is drawn with: its type, its colours and the small parts that show up
//! everywhere. The greys carry a little of the blue that marks work going on, so nothing in it
//! is a dead neutral; pink is for what needs the person, and nothing else.

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, LoopSpec, el, icon, oklch, oklcha, row, text};

use crate::ui::icons::Brand;

pub const HEADLINE: TextStyle = TextStyle::new(30.0, 600.0).lh(36.0);
pub const TITLE: TextStyle = TextStyle::new(20.0, 700.0).lh(26.0);
/// What an agent has to say, when it's short enough to read at a glance.
pub const SAY: TextStyle = TextStyle::new(20.0, 500.0).lh(27.0);
pub const TEXT: TextStyle = TextStyle::new(15.0, 400.0).lh(21.0);
pub const STRONG: TextStyle = TextStyle::new(15.0, 600.0).lh(21.0);
pub const INPUT: TextStyle = TextStyle::new(15.0, 500.0).lh(22.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
pub const MEDIUM: TextStyle = TextStyle::new(14.0, 500.0).lh(20.0);
pub const LABEL: TextStyle = TextStyle::new(14.0, 600.0).lh(20.0);
pub const ROW: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
pub const ROW_WHO: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
pub const META: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0).features("'tnum' 1");
pub const CODE: TextStyle = TextStyle::new(13.0, 400.0).lh(20.0).mono();

/// The island is black in light and dark mode alike: it has to match the camera housing.
pub const BLACK: Color = Color::BLACK;
pub const INK: Color = Color::WHITE;

fn grey(l: f32) -> Color {
    oklch(l, 0.007, 258.0)
}
/// Text that isn't the point, still easy to read.
pub fn soft() -> Color {
    grey(0.86)
}
pub fn muted() -> Color {
    grey(0.76)
}
/// Times, and other small print.
pub fn faint() -> Color {
    grey(0.7)
}
/// Behind the selected item.
pub fn pane() -> Color {
    grey(0.2)
}
/// Raised off the pane: the bar, the selected row, an answer to pick.
pub fn raised() -> Color {
    grey(0.27)
}
/// Someone else's message.
pub fn theirs() -> Color {
    grey(0.29)
}
/// The person's own.
pub fn mine() -> Color {
    grey(0.86)
}
/// A part of something that hasn't happened yet.
pub fn rest() -> Color {
    grey(0.42)
}
pub fn dark() -> Color {
    grey(0.14)
}
pub fn paper() -> Color {
    grey(0.99)
}
pub fn hover() -> Color {
    oklcha(0.97, 0.003, 258.0, 0.06)
}
fn cap() -> Color {
    oklcha(0.97, 0.003, 258.0, 0.12)
}
/// It needs you.
pub fn pink() -> Color {
    oklch(0.72, 0.2, 356.0)
}
/// Something is working.
pub fn blue() -> Color {
    oklch(0.68, 0.16, 258.0)
}
pub fn green() -> Color {
    oklch(0.8, 0.12, 149.0)
}
pub fn red() -> Color {
    oklch(0.72, 0.17, 25.0)
}

// ── Parts ───────────────────────────────────────────────────────────────────────────────────

/// A key, as its cap.
pub fn key_cap(says: &str) -> El {
    cap_on(says, cap(), soft())
}

fn cap_on(says: &str, fill: Color, ink: Color) -> El {
    row().h(20.0).min_w(22.0).px(6.0).radius(5.0).center().fill(fill).child(text(says.to_owned()).font(META).color(ink))
}

/// The one light button, with the key that presses it.
pub fn paper_button(key: &'static str, label: &str, cap: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .h(36.0)
        .pl(14.0)
        .pr(8.0)
        .gap(10.0)
        .center_y()
        .radius(10.0)
        .fill(paper())
        .hover_fill(mine())
        .cursor(Cursor::Pointer)
        .child(text(label.to_owned()).font(LABEL).color(dark()))
        .child(cap_on(cap, oklcha(0.14, 0.007, 258.0, 0.1), dark()))
}

/// A quiet button: a word, after its key when it has one.
pub fn hint(key: &'static str, cap: &str, label: &str, ink: Color) -> El {
    let button = row().key(key).role("button").label(label.to_owned()).h(26.0).px(6.0).gap(6.0).center_y().radius(7.0).hover_fill(hover()).cursor(Cursor::Pointer);
    let button = if cap.is_empty() { button } else { button.child(key_cap(cap)) };
    button.child(text(label.to_owned()).font(META).color(ink))
}

pub fn dot(color: Color) -> El {
    el().size(7.0, 7.0).radius(3.5).fill(color)
}

/// Work going on, breathing slowly.
pub fn working_dot() -> El {
    dot(blue()).looping(LoopSpec::opacity(1.6, 0.0, 0.45, 1.0))
}

/// A service's logo in an 18-point box, so words line up whatever the mark. Shhh has its own;
/// services without a logo keep the space empty.
pub fn mark(brand: Brand, shhh: bool) -> El {
    let slot = el().size(18.0, 18.0).center();
    match brand {
        _ if shhh => slot.child(icon(&I_WAVE, 16.0).color(pink())),
        Brand::Ai | Brand::Other => slot,
        brand => slot.child(icon(brand.mark(), 16.0)),
    }
}

macro_rules! stroke_icon {
    ($name:ident, $id:literal, $d:literal) => {
        pub static $name: rune::Icon = rune::Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $d,
                r#"" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

stroke_icon!(I_CHECK, "notch-check", "M5 12.5l4.5 4.5L19 7.5");
stroke_icon!(I_ARROW, "notch-arrow", "M7 17L17 7M9 7h8v8");
stroke_icon!(I_DOC, "notch-doc", "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6");
stroke_icon!(
    I_PULL,
    "notch-pull",
    "M6 8.5a2.5 2.5 0 1 0 0 -5a2.5 2.5 0 0 0 0 5zM6 8.5v12M18 20.5a2.5 2.5 0 1 0 0 -5a2.5 2.5 0 0 0 0 5zM18 15.5v-6a3 3 0 0 0 -3 -3h-3"
);
stroke_icon!(I_WAVE, "notch-wave", "M4 10v4M8 7v10M12 4v16M16 7v10M20 10v4");
stroke_icon!(
    I_MIC,
    "notch-mic",
    "M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1 -6 0v-6a3 3 0 0 1 3 -3zM5 11a7 7 0 0 0 14 0M12 18v3"
);
