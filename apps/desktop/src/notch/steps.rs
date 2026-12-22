//! A coding agent's work, as the pane draws it: the things it did in a line each, and the code
//! it changed.

use rune::{El, col, row, spacer, text};

use super::look::{BLACK, BODY, CODE, META, faint, green, muted, red, soft};
use super::said::{Change, Step};

/// One thing it did, and when.
pub fn step(key: String, step: &Step, when: &str) -> El {
    let ink = if step.failed { red() } else { muted() };
    let detail = step.detail.lines().next().unwrap_or_default().to_owned();
    row()
        .key(key)
        .w_full()
        .py(5.0)
        .gap(8.0)
        .center_y()
        .child(text(step.verb.to_string()).font(BODY).color(ink))
        .child(text(detail).font(CODE).color(soft()).shrink().truncate())
        .child(spacer())
        .child(text(if step.failed { "failed" } else { when }.to_owned()).font(META).color(if step.failed { red() } else { faint() }))
}

/// The lines an edit changed, under the file's name.
pub fn diff(key: String, step: &Step) -> El {
    let file = text(step.detail.to_string()).font(CODE).color(faint()).truncate();
    let block = col().key(key).w_full().my(6.0).py(10.0).px(14.0).radius(12.0).fill(BLACK).child(file);
    step.diff.iter().fold(block, |block, change| {
        let (sign, line, ink) = match change {
            Change::Kept(line) => (" ", line, muted()),
            Change::Added(line) => ("+", line, green()),
            Change::Removed(line) => ("-", line, red()),
        };
        block.child(text(format!("{sign} {line}")).font(CODE).color(ink).truncate())
    })
}
