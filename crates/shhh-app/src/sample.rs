//! The sample inbox the design canvas uses, for headless renders, tests and `--demo`. A real
//! run never shows it.

use shhh_core::{AccountId, AccountState, Channel, MessageStatus, ThreadId, ThreadKind};

use crate::model::{AccountView, Convo, File, Msg, MsgKind};

const MIN: u64 = 60;
const HOUR: u64 = 3_600;
const DAY: u64 = 86_400;

fn account(channel: Channel, who: &str) -> AccountId {
    AccountId::new(channel, who)
}

pub fn accounts() -> Vec<AccountView> {
    let a = |channel, who: &str, label: &str, handle: &str| AccountView {
        id: account(channel, who),
        channel,
        label: label.to_owned(),
        handle: handle.to_owned(),
        state: AccountState::Live,
        loading: false,
    };
    vec![
        a(Channel::GoogleMessages, "5550100", "Google Messages", "(555) 010-0100"),
        a(Channel::GoogleFi, "5550100", "Google Fi", "(555) 010-0100"),
        a(Channel::Discord, "zack", "Discord", "zack"),
        a(Channel::Email, "zack@home.example", "home", "zack@home.example"),
        a(Channel::Email, "zack@work.example", "work", "zack@work.example"),
        a(Channel::Ai, "claude", "AI", "Claude"),
        a(Channel::Ai, "claude-code", "Claude Code", "sessions on this computer"),
    ]
}

struct C<'a> {
    id: &'a str,
    channel: Channel,
    who: &'a str,
    kind: ThreadKind,
    title: &'a str,
    subtitle: &'a str,
    preview: &'a str,
    preview_who: &'a str,
    subject: &'a str,
    ago: u64,
    unread: u32,
    pinned: bool,
    muted: bool,
    draft: Option<&'a str>,
    agent: Option<crate::model::Activity>,
}

impl Default for C<'_> {
    fn default() -> Self {
        C {
            id: "",
            channel: Channel::GoogleMessages,
            who: "5550100",
            kind: ThreadKind::Direct,
            title: "",
            subtitle: "",
            preview: "",
            preview_who: "",
            subject: "",
            ago: 0,
            unread: 0,
            pinned: false,
            muted: false,
            draft: None,
            agent: None,
        }
    }
}

impl C<'_> {
    fn build(self, now: u64) -> Convo {
        let acc = account(self.channel, self.who);
        Convo {
            id: ThreadId::scoped(&acc, self.id),
            account: acc,
            channel: self.channel,
            kind: self.kind,
            title: self.title.into(),
            subtitle: self.subtitle.into(),
            unread: self.unread,
            pinned: self.pinned,
            muted: self.muted,
            archived: false,
            last_activity: now.saturating_sub(self.ago),
            preview: self.preview.into(),
            preview_from_me: false,
            preview_who: self.preview_who.into(),
            subject: self.subject.into(),
            draft: self.draft.map(str::to_owned),
            failed: false,
            private: false,
            agent: self.agent,
        }
    }
}

pub fn convos(now: u64) -> Vec<Convo> {
    use Channel::*;
    let work = "zack@work.example";
    let home = "zack@home.example";
    vec![
        C { id: "jordan", title: "Jordan Ellis", subtitle: "(555) 013-2290", preview: "also bring the board game you mentioned", ago: 3 * MIN, pinned: true, ..C::default() },
        C { id: "help", channel: Discord, who: "zack", kind: ThreadKind::Channel, title: "#help", subtitle: "Rune · #help", preview_who: "mika", preview: "that was it, thanks both!", ago: 12 * MIN, unread: 1, ..C::default() },
        C { id: "summary", channel: Ai, who: "claude", kind: ThreadKind::AiChat, title: "Inbox summary", preview: "While you were away: Jordan confirmed dinner", ago: 20 * MIN, unread: 1, ..C::default() },
        C { id: "cc-scope", channel: Ai, who: "claude-code", kind: ThreadKind::AiChat, title: "Keep coding sessions out of the Inbox", subtitle: "shhh · main · waiting on you", preview: "Done. Agents now live under AI and only come to the Inbox when they need you.", ago: 30 * MIN, unread: 1, agent: Some(crate::model::Activity::Waiting), ..C::default() },
        C { id: "cc-build", channel: Ai, who: "claude-code", kind: ThreadKind::AiChat, title: "Fix the release build on macOS", subtitle: "shhh · main · working", preview: "Running cargo build --release", ago: MIN, unread: 2, agent: Some(crate::model::Activity::Working), ..C::default() },
        C { id: "cc-old", channel: Ai, who: "claude-code", kind: ThreadKind::AiChat, title: "Tidy the store migrations", subtitle: "shhh · store · idle", preview: "All three migrations pass on a fresh database.", ago: 2 * DAY, agent: Some(crate::model::Activity::Idle), ..C::default() },
        C { id: "northwind", channel: Email, who: work, kind: ThreadKind::EmailThread, title: "Northwind Studio", subtitle: "Northwind Studio", subject: "Invoice #2041", preview: "Hi there, attached is the invoice for November", ago: HOUR, unread: 1, ..C::default() },
        C { id: "alexw", channel: Discord, who: "zack", title: "alexw", subtitle: "Direct message", preview: "sick, sending invites", ago: 3 * HOUR, ..C::default() },
        C { id: "meal", channel: Ai, who: "claude", kind: ThreadKind::AiChat, title: "Meal plan for the week", preview: "Here is a plan. Monday: chickpea curry with", ago: 4 * HOUR, ..C::default() },
        C { id: "family", kind: ThreadKind::Group, title: "Family", subtitle: "Mom, Dad, Riley and you", preview_who: "Mom", preview: "Lemon bars it is. Drive safe this weekend", ago: 5 * HOUR, ..C::default() },
        C { id: "pharmacy", channel: GoogleFi, title: "Corner Pharmacy", subtitle: "(555) 018-4410", preview: "Voicemail · Your prescription is ready", ago: 6 * HOUR, unread: 1, ..C::default() },
        C { id: "priya", channel: Email, who: work, kind: ThreadKind::EmailThread, title: "Priya Raman", subtitle: "Priya Raman, Leo Marsh, Ana Ortiz", subject: "Trip planning", preview: "I can do the 14th or the 21st", ago: DAY + 2 * HOUR, ..C::default() },
        C { id: "sam", title: "Sam Okafor", subtitle: "(555) 016-3307", preview: "sounds good, I will send the", ago: DAY + 5 * HOUR, draft: Some("sounds good, I will send the"), ..C::default() },
        C { id: "crit", channel: Discord, who: "zack", kind: ThreadKind::Channel, title: "#design-crit", subtitle: "Rune · #design-crit", preview_who: "lee", preview: "new mocks are in the thread", ago: 2 * DAY, unread: 6, muted: true, ..C::default() },
        C { id: "digest", channel: Email, who: home, kind: ThreadKind::EmailThread, title: "Weekly Digest", subtitle: "Weekly Digest", subject: "Five reads for your weekend", preview: "", ago: 3 * DAY, muted: true, ..C::default() },
        C { id: "dana", channel: GoogleFi, title: "Dana Whitfield", subtitle: "(555) 014-7781", preview: "Missed call", ago: 6 * DAY, ..C::default() },
    ]
    .into_iter()
    .map(|c| c.build(now))
    .collect()
}

fn m(id: &str, sender: &str, mine: bool, at: u64, text: &str) -> Msg {
    Msg::text(id, sender, mine, at, text)
}

/// The messages of a sample conversation, by its remote id.
pub fn messages(remote: &str, now: u64) -> Vec<Msg> {
    let ago = |s: u64| now.saturating_sub(s);
    match remote {
        "jordan" => {
            let mut read = m("j5", "You", true, ago(HOUR + 46 * MIN), "yes! 7 at the usual place?");
            read.status = MessageStatus::Read;
            vec![
                m("j0", "Jordan Ellis", false, ago(DAY + 2 * HOUR), "did you see the forecast for saturday?"),
                m("j1", "Jordan Ellis", false, ago(DAY + 2 * HOUR - 30), "might need a plan b for the hike"),
                m("j2", "You", true, ago(DAY + HOUR + 50 * MIN), "saw it. museum instead?"),
                m("j3", "You", true, ago(DAY + HOUR + 49 * MIN), "the print show closes this month"),
                m("j3b", "Jordan Ellis", false, ago(DAY + HOUR + 40 * MIN), "yes, and lunch after"),
                m("j4", "Jordan Ellis", false, ago(2 * HOUR + 3 * MIN), "are we still doing dinner thursday?"),
                read,
                m("j6", "Jordan Ellis", false, ago(40 * MIN), "perfect. I’ll grab a table"),
                m("j7", "Jordan Ellis", false, ago(3 * MIN), "also bring the board game you mentioned"),
                m("j8", "Jordan Ellis", false, ago(3 * MIN - 20), "the one with the tiny trains"),
            ]
        }
        "family" => {
            let mut riley = m("f1", "Riley", false, ago(5 * HOUR + 15 * MIN), "not me, I did it last time");
            riley.quote = Some("Mom: who is bringing dessert on Sunday?".into());
            riley.files = vec![File::new("IMG_2041.jpg", 1_800_000, true)];
            let mut bars = m("f2", "You", true, ago(5 * HOUR + 8 * MIN), "I can do lemon bars");
            bars.status = MessageStatus::Delivered;
            bars.reactions = vec![("👍".into(), 2, true)];
            let mut drive = m("f3", "Mom", false, ago(5 * HOUR), "Lemon bars it is. Drive safe this weekend");
            drive.reactions = vec![("❤️".into(), 1, false)];
            let mut failed = m("f4", "You", true, ago(4 * HOUR), "leaving around 9, see you by noon");
            failed.status = MessageStatus::Failed("Your phone is offline.".into());
            failed.local_id = Some("local-f4".into());
            vec![
                m("f0", "Mom", false, ago(5 * HOUR + 18 * MIN), "who is bringing dessert on Sunday?"),
                riley,
                bars,
                drive,
                failed,
            ]
        }
        "priya" => vec![
            m("p0", "You", true, ago(3 * DAY), "Looping in Leo and Ana. Can we settle dates this week?"),
            m("p1", "Leo Marsh", false, ago(3 * DAY - HOUR), "Either weekend works for me, slight lean to the later one."),
            {
                let mut p = m(
                    "p2",
                    "Priya Raman",
                    false,
                    ago(DAY + 2 * HOUR),
                    "I can do the 14th or the 21st. The cabin is free both weekends, but the 21st is forty dollars cheaper a night and the road should be clear by then.\n\nIf we take the 21st I will book tonight. I have attached the two listings so you can compare.",
                );
                p.files = vec![File::new("cabin-14th.pdf", 212_000, false), File::new("cabin-21st.pdf", 198_000, false)];
                p
            },
        ],
        "northwind" => vec![{
            let mut n = m(
                "n0",
                "Northwind Studio",
                false,
                ago(HOUR),
                "Hi there,\n\nAttached is the invoice for November. Payment is due within 30 days.\n\nThanks,\nNorthwind Studio",
            );
            n.files = vec![File::new("invoice-2041.pdf", 88_000, false)];
            n
        }],
        "meal" => vec![
            m("a0", "You", true, ago(4 * HOUR + 2 * MIN), "plan five vegetarian dinners for this week, under 40 minutes each"),
            {
                let mut a = m(
                    "a1",
                    "AI",
                    false,
                    ago(4 * HOUR),
                    "Here is a plan that shares ingredients across nights, so one shop covers the week.\n\nMonday: chickpea curry with spinach and rice, 30 min\nTuesday: lemon and white bean pasta, 20 min\nWednesday: sheet-pan halloumi with peppers, 35 min\nThursday: black bean tacos with quick-pickled onion, 25 min\nFriday is a use-it-up night: fried rice with whatever is left of the peppers and spinach.",
                );
                a.ai = true;
                a
            },
        ],
        "summary" => vec![{
            let mut a = m(
                "s0",
                "AI",
                false,
                ago(20 * MIN),
                "While you were away: Jordan confirmed dinner Thursday at 7 and asked you to bring the train game. Mika’s font cache question in #help is solved. Northwind sent invoice #2041, due in 30 days.",
            );
            a.ai = true;
            a
        }],
        "help" => vec![
            m("h0", "mika", false, ago(40 * MIN), "has anyone hit the font cache bug on Linux?"),
            m("h1", "lee", false, ago(30 * MIN), "clear ~/.cache/fontconfig and restart"),
            m("h2", "You", true, ago(25 * MIN), "and check the app isn’t pinned to an old fc-cache"),
            m("h3", "mika", false, ago(12 * MIN), "that was it, thanks both!"),
        ],
        "alexw" => vec![
            m("x0", "You", true, ago(3 * HOUR + 10 * MIN), "game night friday?"),
            m("x1", "alexw", false, ago(3 * HOUR), "sick, sending invites"),
        ],
        "pharmacy" => vec![{
            let mut v = m(
                "v0",
                "Corner Pharmacy",
                false,
                ago(6 * HOUR),
                "Hi, this is Corner Pharmacy. Your prescription is ready for pickup any time before six.",
            );
            v.kind = MsgKind::Voicemail("0:24".into());
            v
        }],
        "dana" => vec![{
            let mut c = m("d0", "Dana Whitfield", false, ago(6 * DAY), "Missed call");
            c.kind = MsgKind::MissedCall;
            c
        }],
        "sam" => vec![m("o0", "Sam Okafor", false, ago(DAY + 5 * HOUR), "can you send me the photos from the cabin?")],
        "crit" => vec![m("c0", "lee", false, ago(2 * DAY), "new mocks are in the thread")],
        "digest" => vec![m("g0", "Weekly Digest", false, ago(3 * DAY), "Five reads for your weekend.")],
        _ => Vec::new(),
    }
}

fn remote(id: &ThreadId) -> &str {
    id.as_str().rsplit('/').next().unwrap_or("")
}

/// What "Ask AI" says about a sample conversation.
pub fn summary(id: &ThreadId) -> String {
    match remote(id) {
        "jordan" => "Dinner is on for 7 at Jordan's. They asked you to bring the board game you mentioned. Nothing else is waiting on you.",
        "family" => "Mom is making lemon bars for the weekend and asked everyone to drive safe. Your photo of the garden didn't send.",
        "priya" => "Priya wants to pick a date for the trip: the 14th or the 21st. Leo prefers the 21st. She attached the itinerary and the budget.",
        _ => "A short back and forth with nothing waiting on you.",
    }
    .to_owned()
}

/// What ⌘J writes into a sample conversation's composer.
pub fn ai_draft(id: &ThreadId) -> String {
    match remote(id) {
        "priya" => "The 21st works best for me. I'll book the cabin once Ana confirms.",
        "family" => "Can't wait. I'll bring the lemon bars' plates back too.",
        _ => "Sounds great, see you at 7. I'll bring the game.",
    }
    .to_owned()
}

/// What "Catch up" says over the sample inbox.
pub fn catch_up() -> &'static str {
    "Jordan confirmed dinner at 7. Northwind sent invoice #2041. Mika's question in #help is solved. Your prescription is ready at Corner Pharmacy."
}
