//! The feed, down the left of the open island: one timeline of everything that came in, newest
//! first. What needs the person takes two lines, so it can be read without opening it; the rest
//! take one.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, text};

use super::item::{Item, ItemId, Kind};
use super::look::{MEDIUM, META, INK, ROW, ROW_WHO, dot, faint, hover, mark, muted, pink, raised, soft, working_dot};
use super::Notch;
use crate::live::Reads;

/// The list's width.
pub const WIDTH: f32 = 376.0;

pub fn view(s: &Notch) -> El {
    let entries = s.timeline();
    let list = col().key("feed").role("list").label("Feed").w(WIDTH).h_full().gap(2.0).scroll(ScrollSpec::default());
    if entries.is_empty() {
        return list.child(col().px(14.0).py(14.0).child(text("Nothing has come in yet. Messages and coding agents show up here.").font(ROW).color(muted()).wrap()));
    }
    entries.into_iter().filter_map(|e| s.item_at(e)).fold(list, |list, it| list.child(line(&it, s.marked.as_ref() == Some(&it.id))))
}

fn line(it: &Item, selected: bool) -> El {
    let id = it.id.clone();
    let shhh = matches!(it.kind, Kind::Shhh | Kind::Ask(_));
    let led = match (it.needs, it.busy) {
        (true, _) => dot(pink()),
        (false, true) => working_dot(),
        (false, false) => el().size(7.0, 7.0),
    };
    let lead = row().h(18.0).gap(9.0).center_y().child(led).child(mark(it.brand, shhh));
    let time = text(it.time.clone()).font(META).color(faint());
    let button = row()
        .key(id.row_key())
        .role("button")
        .label(format!("{}: {}", it.who, it.line))
        .w_full()
        .pl(9.0)
        .pr(12.0)
        .gap(9.0)
        .radius(10.0)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Notch, tx: &mut Tx| s.press_row(&id, tx));
    let button = if selected { button.fill(raised()) } else { button.hover_fill(hover()) };
    if it.needs {
        let words = col()
            .grow(1.0)
            .shrink()
            .gap(1.0)
            .child(text(it.who.clone()).font(ROW_WHO).color(soft()).truncate())
            .child(text(it.line.clone()).font(MEDIUM).color(INK).truncate());
        return button.py(8.0).child(lead).child(words).child(time);
    }
    let words = row()
        .grow(1.0)
        .shrink()
        .h(18.0)
        .gap(8.0)
        .child(text(it.who.clone()).font(ROW_WHO).color(soft()).max_w(170.0).truncate())
        .child(text(it.line.clone()).font(ROW).color(muted()).grow(1.0).shrink().truncate());
    button.py(6.0).child(lead).child(words).child(time)
}

impl Notch {
    fn press_row(&mut self, id: &ItemId, tx: &mut Tx) {
        self.select(Some(id.clone()), Reads::Now, tx);
        self.focus(tx);
    }
}
