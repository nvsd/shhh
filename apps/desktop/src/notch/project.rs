//! A Claude Project opened up from the feed: its coordinator's conversation on the left,
//! where the composer talks, and its threads on the right, grouped the way Claude's own
//! Overview groups them (waiting on you, working, idle). Clicking a thread opens it.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, spacer, text};

use crate::ui::icons::Brand;
use super::detail::{BODY_H, Page};
use super::view::{BODY, INK, META, accent, hover, ink2, ink3, well};
use super::{Notch, OPEN_W, Project, Said, ThreadState};

/// The coordinator's column.
const COORD_W: f32 = 250.0;
/// One thread's row.
const THREAD_ROW: f32 = 40.0;
/// A group's label.
const LABEL: f32 = 22.0;

pub(super) fn view(s: &Notch, page: &Page, key: &str, coordinator: bool, lines: &[Said]) -> El {
    let brand = Brand::of(shhh_core::Channel::Ai, "ai:claude-projects");
    let head = super::detail::head(s, page, brand, "Claude project");
    let left = if coordinator {
        let said = if lines.is_empty() {
            col().w_full().h(BODY_H - LABEL).child(text("Loading the conversation…").font(BODY).color(ink3()))
        } else {
            super::detail::bubbles_in("project-lines", lines, COORD_W, BODY_H - LABEL)
        };
        col().key("project-coordinator").w(COORD_W).h(BODY_H).child(label("Coordinator")).child(said)
    } else {
        col()
            .key("project-coordinator")
            .w(COORD_W)
            .h(BODY_H)
            .gap(8.0)
            .child(label("Coordinator"))
            .child(
                text("To talk to this project's coordinator here, type / and pick Connect Claude Projects. Its threads on this Mac are on the right.")
                    .font(BODY)
                    .color(ink2())
                    .wrap(),
            )
    };
    let divider = el().w(1.0).h(BODY_H).fill(well());
    let right = match s.project(key) {
        Some(p) => threads(p),
        None => col().w_full().child(text("This project has no threads on this Mac.").font(BODY).color(ink3())),
    };
    col()
        .key("project")
        .w_full()
        .pb(8.0)
        .child(head)
        .child(row().key("project-body").w_full().h(BODY_H).gap(12.0).child(left).child(divider).child(right))
}

fn label(says: &str) -> El {
    row().h(LABEL).px(4.0).center_y().child(text(says.to_uppercase()).font(META).color(ink3()))
}

/// The project's threads, grouped by state; idle ones last.
fn threads(p: &Project) -> El {
    let mut list = col().key("project-threads").w(OPEN_W - COORD_W - 60.0).h(BODY_H).scroll(ScrollSpec::default());
    if p.threads.is_empty() {
        return list.child(label("Threads")).child(text("No threads on this Mac yet.").font(BODY).color(ink3()));
    }
    for state in ThreadState::ALL {
        let n = p.count(state);
        if n == 0 {
            continue;
        }
        list = list.child(label(&format!("{} · {n}", state.label())));
        for t in p.threads.iter().filter(|t| t.state == state) {
            let dot = el().size(8.0, 8.0).radius(4.0).fill(match state {
                ThreadState::WaitingOnYou => rune::oklch(0.78, 0.15, 60.0),
                ThreadState::Working => accent(),
                ThreadState::Idle => ink3(),
            });
            let dot = if state == ThreadState::Working { dot.looping(rune::LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)) } else { dot };
            let id = t.thread.clone();
            list = list.child(
                row()
                    .key(format!("project-thread-{}", id.0.replace('/', "|")))
                    .role("button")
                    .label(format!("Open {}", t.title))
                    .w_full()
                    .h(THREAD_ROW)
                    .px(8.0)
                    .gap(10.0)
                    .center_y()
                    .radius(12.0)
                    .cursor(Cursor::Pointer)
                    .hover_fill(hover())
                    .child(dot)
                    .child(text(t.title.clone()).font(BODY).color(if t.unread { INK } else { ink2() }).truncate().shrink())
                    .child(spacer())
                    .child(text(t.age.clone()).font(META).color(ink3()))
                    .on_press(move |s: &mut Notch, tx: &mut Tx| s.open_project_thread(&id, tx)),
            );
        }
    }
    list
}
