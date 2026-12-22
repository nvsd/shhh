//! The sample inbox the design canvas uses, for headless renders, tests and `--demo`. A real
//! run never shows it.

use shhh_core::{AccountId, AccountState, Channel, MessageStatus, ThreadId, ThreadKind};

use crate::model::{AccountView, Card, Convo, File, Msg, MsgKind};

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
            triage: shhh_store::Triage::Untouched,
            last_activity: now.saturating_sub(self.ago),
            preview: self.preview.into(),
            preview_from_me: false,
            preview_who: self.preview_who.into(),
            subject: self.subject.into(),
            draft: self.draft.map(str::to_owned),
            failed: false,
            private: false,
            prepared: None,
            agent: self.agent,
            claude_project: None,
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
    let mut v = raw_messages(remote, now);
    // Mail is set from its structure, as the live window does.
    if matches!(remote, "priya" | "northwind" | "digest") {
        for m in &mut v {
            let doc = match (remote, m.id.as_str()) {
                ("northwind", _) => shhh_gmail::doc::from_html(NORTHWIND_HTML),
                ("digest", _) => shhh_gmail::doc::from_html(DIGEST_HTML),
                ("priya", "p2") => shhh_gmail::doc::from_html(PRIYA_HTML),
                _ => shhh_gmail::doc::from_plain(&m.text),
            };
            m.doc = Some(std::sync::Arc::new(doc));
            if !m.from_me {
                m.addr = Some(format!("{}@{}.example", m.sender.split(' ').next().unwrap_or("hi").to_lowercase(), if remote == "priya" { "work" } else { remote }));
            }
        }
    }
    v
}

const PRIYA_HTML: &str = r#"<div dir="ltr"><div>I can do the <b>14th</b> or the <b>21st</b>. The cabin is free both weekends, but the 21st is forty dollars cheaper a night and the road should be clear by then.</div><div><br></div><div>What I still need from each of you:</div><ul><li>Leo: whether you can drive up Friday night</li><li>Ana: the <i>final</i> headcount, kids included</li><li>Zack: a yes on the <a href="https://cabins.example/listing/21">21st listing</a></li></ul><div>If we take the 21st I will book tonight. I have attached the two listings so you can compare.</div><div><br></div><div class="gmail_signature">Priya Raman<br>Raman Studio · Design lead</div><div class="gmail_quote"><div class="gmail_attr">On Mon, Dec 14, 2026 at 9:02 AM Leo Marsh &lt;leo@work.example&gt; wrote:</div><blockquote class="gmail_quote">Any weekend in January works for me. Prefer one with snow.</blockquote></div></div>"#;

const NORTHWIND_HTML: &str = r#"<html><head><title>Invoice</title><style>.x{}</style></head><body><div class="preheader" style="display:none">Invoice #2041 is ready&#847; &#847; &#847;</div><table width="100%"><tr><td align="center"><table width="600"><tr><td><a href="https://northwind.example"><img src="https://northwind.example/logo.png" alt="Northwind Studio logo" width="120"></a></td></tr><tr><td><h1>Invoice #2041</h1><p>Hi Zack,</p><p>Attached is the invoice for November. Payment is due within <strong>30 days</strong>, by January 16.</p><table><tr><th>Item</th><th>Amount</th></tr><tr><td>Brand refresh, phase 2</td><td>$3,200.00</td></tr><tr><td>Illustration, 6 spots</td><td>$1,140.00</td></tr><tr><td>Tax</td><td>$0.00</td></tr><tr><td><b>Total due</b></td><td><b>$4,340.00</b></td></tr></table><p><a href="https://pay.northwind.example/i/2041" style="background:#111;color:#fff;padding:12px 20px;border-radius:6px">Pay invoice</a></p><p>Questions? Reply to this email or write to billing@northwind.example.</p><p>Thanks,<br>Northwind Studio</p></td></tr><tr><td style="font-size:12px;color:#888">Northwind Studio · 1614 E 6th St · <a href="https://northwind.example/u">Unsubscribe</a></td></tr></table></td></tr></table><img src="https://t.example/p.gif" width="1" height="1"></body></html>"#;

const DIGEST_HTML: &str = r#"<html><body><div style="display:none">Five reads for your weekend</div><table><tr><td><h1>Five reads for your weekend</h1><p>Hand-picked, as always. Grab a coffee.</p><h2>1. The comeback of the paper map</h2><p>Why hikers are printing again, and what GPS still gets wrong. <em>8 min read.</em></p><h2>2. Inside a type foundry</h2><p>A week with the people who draw the letters you are reading right now. Includes a <a href="https://digest.example/r/2">tour of the punch room</a>.</p><h2>3. Small software</h2><blockquote>Software that does one thing for a few people can be the best software there is.</blockquote><p>An essay on tools made for one household.</p><h2>4. Bread, slowly</h2><ol><li>Mix flour and water, rest an hour</li><li>Add salt and starter</li><li>Fold four times, two hours apart</li></ol><h2>5. The night sky in December</h2><p>Geminids peak on the 14th; look north-east after ten.</p><p><a class="button" href="https://digest.example/all">Read all five</a></p><hr><p style="font-size:11px">You get this because you signed up at digest.example. <a href="https://digest.example/unsub">Unsubscribe</a>.</p></td></tr></table></body></html>"#;

fn raw_messages(remote: &str, now: u64) -> Vec<Msg> {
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
                    "Here is a plan that **shares ingredients** across nights, so one shop covers the week.\n\n## The week\n\n| Night | Dinner | Time |\n|---|---|---|\n| Monday | Chickpea curry with spinach and rice | 30 min |\n| Tuesday | Lemon and white bean pasta | 20 min |\n| Wednesday | Sheet-pan halloumi with peppers | 35 min |\n| Thursday | Black bean tacos, quick-pickled onion | 25 min |\n\n### Shopping list\n\n- 2 cans chickpeas, 1 can black beans\n- 1 bag spinach, 3 peppers, 1 red onion\n- Halloumi, lemons, *fresh* coriander\n\n> Friday is a use-it-up night: fried rice with whatever is left. Recipes are on [BBC Good Food](https://www.bbcgoodfood.com).",
                );
                a.ai = true;
                a
            },
        ],
        "cc-build" => {
            let tool = |id: &str, at: u64, verb: &str, detail: &str, out: &str| {
                let body = if out.is_empty() {
                    format!("{}{verb}\t{detail}", shhh_ai::agents::TOOL_MARK)
                } else {
                    format!("{}{verb}\t{detail}\n{out}", shhh_ai::agents::TOOL_MARK)
                };
                let mut t = m(id, "Claude Code", false, at, &body);
                t.ai = true;
                t.kind = MsgKind::Tool;
                t
            };
            let ai = |id: &str, at: u64, text: &str| {
                let mut a = m(id, "Claude Code", false, at, text);
                a.ai = true;
                a
            };
            vec![
                m("b0", "You", true, ago(9 * MIN), "the release build fails on macOS, can you fix it?"),
                ai("b1", ago(8 * MIN), "I'll reproduce it first."),
                tool("b2", ago(8 * MIN), "Read", "crates/shhh-web/build.rs", ""),
                tool("b3", ago(8 * MIN), "Ran", "cargo build --release -p shhh-web", "   Compiling shhh-web v0.1.0\nerror: linking with `cc` failed: exit status: 1\n  = note: ld: framework not found WebKit\n          clang: error: linker command failed with exit code 1\n\nerror: could not compile `shhh-web` (bin \"shhh-web\") due to 1 previous error"),
                tool("b4", ago(7 * MIN), "Searched", "WebKit", "crates/shhh-web/build.rs:14\ncrates/shhh-web/src/mac.rs:3"),
                ai("b5", ago(6 * MIN), "The linker can't find **WebKit** because `build.rs` only links it when `TARGET` is exactly `aarch64-apple-darwin`. I'll link it for every Apple target:\n\n```rust\nlet target = std::env::var(\"TARGET\").unwrap();\nif target.contains(\"apple\") {\n    // WebKit backs the sign-in window on macOS.\n    println!(\"cargo:rustc-link-lib=framework=WebKit\");\n}\n```"),
                tool("b6", ago(5 * MIN), "Edited", "crates/shhh-web/build.rs", ""),
                tool("b7", ago(2 * MIN), "Ran", "cargo build --release", &(1..=40).map(|i| format!("   Compiling crate-{i} v0.{i}.0")).collect::<Vec<_>>().join("\n")),
                ai("b8", ago(MIN), "Fixed. The release build passes on macOS now:\n\n1. `build.rs` links WebKit for every Apple target\n2. The sign-in window builds on Intel Macs too\n\nPushed to `main`."),
            ]
        }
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
        "help" => {
            let mut fix = m(
                "h1",
                "lee",
                false,
                ago(30 * MIN),
                "clear the cache and restart:\n```sh\nrm -rf ~/.cache/fontconfig\nfc-cache -f\n```\n-# works on Fedora and Arch",
            );
            fix.reactions = vec![("👍".into(), 3, true)];
            let mut mine = m("h2", "You", true, ago(25 * MIN), "and check the app isn’t pinned to an **old** `fc-cache` <:thinkies:1234567890>");
            mine.quote = Some("lee: clear the cache and restart: rm -rf ~/.cache/fontconfig".into());
            let mut link = m("h4", "lee", false, ago(14 * MIN), "upstream issue for it: https://github.com/anomalyco/rune/issues/412");
            link.cards = vec![Card {
                url: "https://github.com/anomalyco/rune/issues/412".into(),
                title: "Font cache goes stale after a system update · Issue #412".into(),
                description: "Text renders with **fallback glyphs** until the cache is rebuilt. Repro steps and a workaround inside.".into(),
                site: "GitHub".into(),
                color: Some(0x1f2328),
                ..Card::default()
            }];
            let mut thanks = m("h3", "mika", false, ago(12 * MIN), "that was it, thanks both! <@2|lee> you're a ~~legend~~ *wizard*");
            thanks.quote = Some("lee: upstream issue for it".into());
            vec![
                m("h0", "mika", false, ago(40 * MIN), "has anyone hit the __font cache__ bug on Linux? text goes *blurry* after updates"),
                m("h0b", "mika", false, ago(40 * MIN - 20), "> Rune 0.4, Wayland, fractional scaling\n> same on X11"),
                fix,
                mine,
                link,
                thanks,
                m("h5", "mika", false, ago(12 * MIN - 15), "🎉🔥"),
                m("h6", "mika", false, ago(11 * MIN), "spoiler for friday: ||we're shipping the new renderer|| <t:1797800400:R>"),
            ]
        }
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
