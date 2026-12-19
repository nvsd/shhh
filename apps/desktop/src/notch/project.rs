//! A Claude Project opened up in the agents drawer: its coordinator's conversation on the left,
//! where the composer talks, and its threads on the right, grouped the way Claude's own
//! Overview groups them (waiting on you, working, idle). Clicking a thread opens it.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, spacer, text};

use super::detail::{BODY_H, HEAD, Panel};
use super::view::{BODY, INK, META, TITLE, accent, hover, ink2, ink3, well};
use super::{AgentKind, Notch, OPEN_W, Project, ThreadState};

/// The coordinator's column.
const COORD_W: f32 = 250.0;
/// One thread's row.
const THREAD_ROW: f32 = 40.0;
/// A group's label.
const LABEL: f32 = 22.0;

pub fn view(s: &Notch) -> El {
    let Some(Panel::Project { index, key, title, coordinator, lines }) = s.open_panel() else { return el().key("project") };
    let project = match s.agents.get(*index).map(|a| &a.kind) {
        Some(AgentKind::Project(p)) if p.key == *key => Some(p.as_ref()),
        _ => None,
    };
    let head = row()
        .key("project-head")
        .w_full()
        .h(HEAD)
        .gap(10.0)
        .center_y()
        .child(back())
        .child(match super::view::logo(crate::ui::icons::Brand::of(shhh_core::Channel::Ai, "ai:claude-projects")) {
            Some(l) => l.size(24.0, 24.0),
            None => el(),
        })
        .child(text(title.clone()).font(TITLE).color(INK).truncate().shrink())
        .child(text("Claude project").font(META).color(ink3()))
        .child(spacer())
        .child(text("esc to go back").font(META).color(ink3()));
    let left = if coordinator.is_some() {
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
    let right = match project {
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

fn back() -> El {
    row()
        .key("project-back")
        .role("button")
        .label("Back to Agents")
        .h(24.0)
        .px(8.0)
        .radius(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(text("‹ Agents").font(META).color(ink2()))
        .on_press(|s: &mut Notch, tx: &mut Tx| {
            s.back_out(tx);
            tx.focus("input", false);
        })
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
        for (i, t) in p.threads.iter().enumerate().filter(|(_, t)| t.state == state) {
            let dot = el().size(8.0, 8.0).radius(4.0).fill(match state {
                ThreadState::WaitingOnYou => rune::oklch(0.78, 0.15, 60.0),
                ThreadState::Working => accent(),
                ThreadState::Idle => ink3(),
            });
            let dot = if state == ThreadState::Working { dot.looping(rune::LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)) } else { dot };
            list = list.child(
                row()
                    .key(format!("project-thread-{i}"))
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
                    .child(text(t.title.clone()).font(BODY).color(INK).truncate().shrink())
                    .child(spacer())
                    .child(text(t.age.clone()).font(META).color(ink3()))
                    .on_press(move |s: &mut Notch, tx: &mut Tx| s.open_project_thread(i, tx)),
            );
        }
    }
    list
}
