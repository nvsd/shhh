//! Icons: Lucide outlines (16 px for actions, 12 px inside text lines) and the channel marks.
//!
//! Paths come straight from the design canvas's `Icon` and `Channel` components, so the app and
//! the canvas draw the same shapes. Channel marks for Google Messages, Google Fi, Discord, Gmail,
//! Claude, OpenAI, Gemini and Antigravity are their real logos. No sparkles anywhere: Zack's rule.

use rune::Icon;
use shhh_core::Channel;

/// Every action glyph the design uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Ai,
    Alert,
    Archive,
    Attach,
    Audio,
    Back,
    Call,
    Check,
    Chevron,
    /// Points right: a folded group that opens.
    Fold,
    Copy,
    Dot,
    Down,
    Enter,
    File,
    Hold,
    Image,
    Inbox,
    Missed,
    More,
    Mute,
    Open,
    Pin,
    Play,
    Plus,
    React,
    Reply,
    Retry,
    Search,
    Send,
    Stop,
    Trash,
    Undo,
    Unread,
    Video,
    X,
}

macro_rules! lucide {
    ($s16:ident, $s12:ident, $id:literal, $d:literal) => {
        static $s16: Icon = Icon {
            name: concat!("shhh-", $id, "-16"),
            view: 24.0,
            body: concat!(
                r#"<path d=""#, $d,
                r#"" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
        static $s12: Icon = Icon {
            name: concat!("shhh-", $id, "-12"),
            view: 24.0,
            body: concat!(
                r#"<path d=""#, $d,
                r#"" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

lucide!(G16_AI, G12_AI, "ai", "M12 8V4H8M8 8h8a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM2 14h2M20 14h2M15 13v2M9 13v2");
lucide!(G16_ALERT, G12_ALERT, "alert", "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0zM12 8L12 12M12 16L12.01 16");
lucide!(G16_ARCHIVE, G12_ARCHIVE, "archive", "M3 3h18a1 1 0 0 1 1 1v3a1 1 0 0 1 -1 1h-18a1 1 0 0 1 -1 -1v-3a1 1 0 0 1 1 -1zM4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4");
lucide!(G16_ATTACH, G12_ATTACH, "attach", "M16 6l-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551");
lucide!(G16_BACK, G12_BACK, "back", "M15 18l-6-6 6-6");
lucide!(G16_CALL, G12_CALL, "call", "M13.832 16.568a1 1 0 0 0 1.213-.303l.355-.465A2 2 0 0 1 17 15h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2A18 18 0 0 1 2 4a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v3a2 2 0 0 1-.8 1.6l-.468.351a1 1 0 0 0-.292 1.233 14 14 0 0 0 6.392 6.384");
lucide!(G16_CHECK, G12_CHECK, "check", "M20 6 9 17l-5-5");
lucide!(G16_CHEVRON, G12_CHEVRON, "chevron", "M6 9l6 6 6-6");
lucide!(G16_FOLD, G12_FOLD, "fold", "M9 18l6-6-6-6");
lucide!(G16_COPY, G12_COPY, "copy", "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2");
lucide!(G16_DOT, G12_DOT, "dot", "M11 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0zM2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0z");
lucide!(G16_DOWN, G12_DOWN, "down", "M12 5v14M19 12l-7 7-7-7");
lucide!(G16_ENTER, G12_ENTER, "enter", "M20 4v7a4 4 0 0 1-4 4H4M9 10l-5 5 5 5");
lucide!(G16_FILE, G12_FILE, "file", "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2zM14 2v5a1 1 0 0 0 1 1h5");
lucide!(G16_HOLD, G12_HOLD, "hold", "M9 5v14M15 5v14");
lucide!(G16_IMAGE, G12_IMAGE, "image", "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0zM21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21");
lucide!(G16_INBOX, G12_INBOX, "inbox", "M22 12 16 12 14 15 10 15 8 12 2 12M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11");
lucide!(G16_MISSED, G12_MISSED, "missed", "M16 2l6 6M22 2l-6 6M13.832 16.568a1 1 0 0 0 1.213-.303l.355-.465A2 2 0 0 1 17 15h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2A18 18 0 0 1 2 4a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v3a2 2 0 0 1-.8 1.6l-.468.351a1 1 0 0 0-.292 1.233 14 14 0 0 0 6.392 6.384");
lucide!(G16_MORE, G12_MORE, "more", "M11 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0zM18 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0zM4 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0z");
lucide!(G16_MUTE, G12_MUTE, "mute", "M10.268 21a2 2 0 0 0 3.464 0M17 17H4a1 1 0 0 1-.74-1.673C4.59 13.956 6 12.499 6 8a6 6 0 0 1 .258-1.742M2 2l20 20M8.668 3.01A6 6 0 0 1 18 8c0 2.687.77 4.653 1.707 6.05");
lucide!(G16_OPEN, G12_OPEN, "open", "M7 7h10v10M7 17 17 7");
lucide!(G16_PIN, G12_PIN, "pin", "M12 17v5M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z");
lucide!(G16_PLAY, G12_PLAY, "play", "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z");
lucide!(G16_PLUS, G12_PLUS, "plus", "M5 12h14M12 5v14");
lucide!(G16_REACT, G12_REACT, "react", "M13.267 2.08a10 10 0 1 0 8.653 8.653M15 10V9M16 5h6M16.472 15a6 6 0 0 1-8.943 0M19 2v6M9 10V9");
lucide!(G16_REPLY, G12_REPLY, "reply", "M20 18v-2a4 4 0 0 0-4-4H4M9 17l-5-5 5-5");
lucide!(G16_RETRY, G12_RETRY, "retry", "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5");
lucide!(G16_SEARCH, G12_SEARCH, "search", "M21 21l-4.34-4.34M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0z");
lucide!(G16_SEND, G12_SEND, "send", "M5 12l7-7 7 7M12 19V5");
lucide!(G16_STOP, G12_STOP, "stop", "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2z");
lucide!(G16_TRASH, G12_TRASH, "trash", "M10 11v6M14 11v6M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2");
lucide!(G16_UNDO, G12_UNDO, "undo", "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5 5.5 5.5 0 0 1-5.5 5.5H11");
lucide!(G16_UNREAD, G12_UNREAD, "unread", "M22 7l-8.991 5.727a2 2 0 0 1-2.009 0L2 7M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2z");
lucide!(G16_AUDIO, G12_AUDIO, "audio", "M11 5 6 9H2v6h4l5 4V5zM15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14");
lucide!(G16_VIDEO, G12_VIDEO, "video", "M16 13l5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z");
lucide!(G16_X, G12_X, "x", "M18 6 6 18M6 6l12 12");

impl Glyph {
    /// The outline at 16 px (true) or 12 px (false), which differ only in stroke weight.
    pub fn icon(self, large: bool) -> &'static Icon {
        match (self, large) {
            (Glyph::Ai, true) => &G16_AI,
            (Glyph::Ai, false) => &G12_AI,
            (Glyph::Alert, true) => &G16_ALERT,
            (Glyph::Alert, false) => &G12_ALERT,
            (Glyph::Archive, true) => &G16_ARCHIVE,
            (Glyph::Archive, false) => &G12_ARCHIVE,
            (Glyph::Attach, true) => &G16_ATTACH,
            (Glyph::Attach, false) => &G12_ATTACH,
            (Glyph::Audio, true) => &G16_AUDIO,
            (Glyph::Audio, false) => &G12_AUDIO,
            (Glyph::Back, true) => &G16_BACK,
            (Glyph::Back, false) => &G12_BACK,
            (Glyph::Call, true) => &G16_CALL,
            (Glyph::Call, false) => &G12_CALL,
            (Glyph::Check, true) => &G16_CHECK,
            (Glyph::Check, false) => &G12_CHECK,
            (Glyph::Chevron, true) => &G16_CHEVRON,
            (Glyph::Fold, true) => &G16_FOLD,
            (Glyph::Fold, false) => &G12_FOLD,
            (Glyph::Chevron, false) => &G12_CHEVRON,
            (Glyph::Copy, true) => &G16_COPY,
            (Glyph::Copy, false) => &G12_COPY,
            (Glyph::Dot, true) => &G16_DOT,
            (Glyph::Dot, false) => &G12_DOT,
            (Glyph::Down, true) => &G16_DOWN,
            (Glyph::Down, false) => &G12_DOWN,
            (Glyph::Enter, true) => &G16_ENTER,
            (Glyph::Enter, false) => &G12_ENTER,
            (Glyph::File, true) => &G16_FILE,
            (Glyph::File, false) => &G12_FILE,
            (Glyph::Hold, true) => &G16_HOLD,
            (Glyph::Hold, false) => &G12_HOLD,
            (Glyph::Image, true) => &G16_IMAGE,
            (Glyph::Image, false) => &G12_IMAGE,
            (Glyph::Inbox, true) => &G16_INBOX,
            (Glyph::Inbox, false) => &G12_INBOX,
            (Glyph::Missed, true) => &G16_MISSED,
            (Glyph::Missed, false) => &G12_MISSED,
            (Glyph::More, true) => &G16_MORE,
            (Glyph::More, false) => &G12_MORE,
            (Glyph::Mute, true) => &G16_MUTE,
            (Glyph::Mute, false) => &G12_MUTE,
            (Glyph::Open, true) => &G16_OPEN,
            (Glyph::Open, false) => &G12_OPEN,
            (Glyph::Pin, true) => &G16_PIN,
            (Glyph::Pin, false) => &G12_PIN,
            (Glyph::Play, true) => &G16_PLAY,
            (Glyph::Play, false) => &G12_PLAY,
            (Glyph::Plus, true) => &G16_PLUS,
            (Glyph::Plus, false) => &G12_PLUS,
            (Glyph::React, true) => &G16_REACT,
            (Glyph::React, false) => &G12_REACT,
            (Glyph::Reply, true) => &G16_REPLY,
            (Glyph::Reply, false) => &G12_REPLY,
            (Glyph::Retry, true) => &G16_RETRY,
            (Glyph::Retry, false) => &G12_RETRY,
            (Glyph::Search, true) => &G16_SEARCH,
            (Glyph::Search, false) => &G12_SEARCH,
            (Glyph::Send, true) => &G16_SEND,
            (Glyph::Send, false) => &G12_SEND,
            (Glyph::Stop, true) => &G16_STOP,
            (Glyph::Stop, false) => &G12_STOP,
            (Glyph::Trash, true) => &G16_TRASH,
            (Glyph::Trash, false) => &G12_TRASH,
            (Glyph::Undo, true) => &G16_UNDO,
            (Glyph::Undo, false) => &G12_UNDO,
            (Glyph::Unread, true) => &G16_UNREAD,
            (Glyph::Unread, false) => &G12_UNREAD,
            (Glyph::Video, true) => &G16_VIDEO,
            (Glyph::Video, false) => &G12_VIDEO,
            (Glyph::X, true) => &G16_X,
            (Glyph::X, false) => &G12_X,
        }
    }
}

macro_rules! mark {
    ($name:ident, $id:literal, $d:literal, $tf:literal) => {
        static $name: Icon = Icon {
            name: concat!("shhh-mark-", $id),
            view: 24.0,
            body: concat!(r#"<path d=""#, $d, r#"" fill="currentColor" transform=""#, $tf, r#""/>"#),
        };
    };
}

// Monochrome marks (used when Tone::Muted or Tone::Tone tints the icon to ink/ink3).
mark!(M_SMS_MONO, "sms-mono", "M12 0A12 12 0 0 0 0 12a12 12 0 0 0 12 12 12 12 0 0 0 12-12A12 12 0 0 0 12 0zM4.911 7.089h11.456a2.197 2.197 0 0 1 2.165 2.19v5.863a2.213 2.213 0 0 1-2.177 2.178H8.04c-1.174 0-2.04-.99-2.04-2.178v-4.639L4.503 7.905c-.31-.42-.05-.816.408-.816zm3.415 2.19c-.347 0-.68.21-.68.544 0 .334.333.544.68.544h7.905c.346 0 .68-.21.68-.544 0-.334-.334-.545-.68-.545zm0 2.177c-.347 0-.68.21-.68.544 0 .334.333.544.68.544h7.905c.346 0 .68-.21.68-.544 0-.334-.334-.544-.68-.544zm-.013 2.19c-.346 0-.68.21-.68.544 0 .334.334.544.68.544h5.728c.347 0 .68-.21.68-.544 0-.334-.333-.545-.68-.545z", "translate(1 1) scale(0.9167)");
static M_FI_MONO: Icon = Icon {
    name: "shhh-mark-fi-mono",
    view: 24.0,
    body: r#"<g fill="currentColor" transform="translate(-7.596 -7.596) scale(0.2613)"><path d="M84 32.9H49.5c-6.7 0-12.2 5.5-12.2 12.2s5.5 12.2 12.2 12.2H84z"/><circle cx="100.5" cy="45.1" r="12.2"/><path d="M69.5 63.9h-20c-6.7 0-12.2 5.5-12.2 12.2v28.8c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2V88.3h7.8c6.7 0 12.2-5.5 12.2-12.2s-5.4-12.2-12.2-12.2z"/><path d="M112.7 76.1c0-6.7-5.5-12.2-12.2-12.2s-12.2 5.5-12.2 12.2v28.8c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2z"/></g>"#,
};
mark!(M_DC, "dc", "M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z", "scale(1)");
mark!(M_MAIL_MONO, "mail-mono", "M24 5.457v13.909c0 .904-.732 1.636-1.636 1.636h-3.819V11.73L12 16.64l-6.545-4.91v9.273H1.636A1.636 1.636 0 0 1 0 19.366V5.457c0-2.023 2.309-3.178 3.927-1.964L5.455 4.64 12 9.548l6.545-4.91 1.528-1.145C21.69 2.28 24 3.434 24 5.457z", "scale(1)");
mark!(M_CLAUDE, "claude", "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z", "scale(1)");
mark!(M_OPENAI, "openai", "M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z", "scale(1)");
mark!(M_GEMINI_MONO, "gemini-mono", "M11.04 19.32Q12 21.51 12 24q0-2.49.93-4.68.96-2.19 2.58-3.81t3.81-2.55Q21.51 12 24 12q-2.49 0-4.68-.93a12.3 12.3 0 0 1-3.81-2.58 12.3 12.3 0 0 1-2.58-3.81Q12 2.49 12 0q0 2.49-.96 4.68-.93 2.19-2.55 3.81a12.3 12.3 0 0 1-3.81 2.58Q2.49 12 0 12q2.49 0 4.68.96 2.19.93 3.81 2.55t2.55 3.81", "scale(1)");
mark!(M_ANTIGRAVITY_MONO, "antigravity-mono", "M19.94 20.59c1.09.82 2.73.27 1.23-1.23C16.67 15 17.62 3 12.03 3S7.39 15 2.89 19.36c-1.64 1.64.14 2.05 1.23 1.23c4.23-2.86 3.95-7.91 7.91-7.91s3.68 5.05 7.91 7.91", "scale(1)");

// Official full-color brand kit marks (used for Tone::Color).
static M_SMS_COLOR: Icon = Icon {
    name: "shhh-mark-sms-color",
    view: 24.0,
    body: r##"<g transform="scale(0.046875)"><path d="M156.4 329.1C69.9 329.1 0 255.4 0 164.6S69.9 0 156.4 0h162.7c86.4 0 156.4 73.8 156.4 164.6s-69.9 164.6-156.4 164.6z" fill="#86a9ff"/><path d="M261.8 395.6V496c0 8.7-7 16-15.5 16-4.1 0-8.1-1.7-10.9-4.7L83 350.2c-29.9-30.5-46.4-72.3-46.4-115.6 0-89.1 69.9-161.4 156.4-161.4h162.7c86.4 0 156.4 72.4 156.4 161.4S442.1 396 355.6 396h-93.8z" fill="#578cff"/><path d="M155.6 329.1h163.1c86.6 0 156.7-75.5 156.7-168.4 0-11-1.1-21.6-2.8-32.2-28.5-34.1-70.1-55.4-116.2-55.4H193.3c-86.6 0-156.7 75.5-156.7 168.4 0 11 1.1 21.6 2.8 31.9 28.5 34.1 70.1 55.7 116.2 55.7" fill="#0057cc"/></g>"##,
};
static M_FI_COLOR: Icon = Icon {
    name: "shhh-mark-fi-color",
    view: 24.0,
    body: r##"<g transform="translate(-7.596 -7.596) scale(0.2613)"><path d="M100.5 32.9h-51c-6.7 0-12.2 5.5-12.2 12.2s5.5 12.2 12.2 12.2h51z" fill="#4caf50"/><circle cx="100.5" cy="45.1" r="12.2" fill="#2e7d32"/><path d="M69.5 63.9h-20v24.4h19.9c6.7 0 12.2-5.5 12.2-12.2s-5.4-12.2-12.1-12.2" fill="#fbc02d"/><path d="M37.3 104.9c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2V76.1H37.3z" fill="#e53935"/><path d="M49.5 63.9c-6.7 0-12.2 5.5-12.2 12.2s5.5 12.2 12.2 12.2h12.2V76.1c0-6.7-5.5-12.2-12.2-12.2" fill="#fa7b17"/><path d="M112.7 76.1c0-6.7-5.5-12.2-12.2-12.2s-12.2 5.5-12.2 12.2v28.8c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2z" fill="#1e88e5"/></g>"##,
};
static M_MAIL_COLOR: Icon = Icon {
    name: "shhh-mark-mail-color",
    view: 24.0,
    body: r##"<g transform="scale(0.046875)"><path d="M34.9 448h81.5V250.2L0 163v250.2C0 432.5 15.7 448 34.9 448" fill="#4285f4"/><path d="M395.6 448h81.5c19.3 0 34.9-15.7 34.9-34.9V163l-116.4 87.3" fill="#34a853"/><path d="M395.6 99v151.3L512 163v-46.5c0-43.2-49.3-67.8-83.8-41.9" fill="#fbbc04"/><path d="M116.4 250.2V99L256 203.7 395.6 99v151.3L256 355" fill="#ea4335"/><path d="M0 116.4V163l116.4 87.3V99L83.8 74.5C49.2 48.6 0 73.2 0 116.4" fill="#c5221f"/></g>"##,
};
static M_GEMINI_COLOR: Icon = Icon {
    name: "shhh-mark-gemini-color",
    view: 24.0,
    body: r##"<defs><linearGradient id="g-gem" x1="2" y1="20" x2="22" y2="4" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#00b95c"/><stop offset="0.33" stop-color="#fbbc04"/><stop offset="0.65" stop-color="#fc413d"/><stop offset="1" stop-color="#3186ff"/></linearGradient></defs><path d="M11.04 19.32Q12 21.51 12 24q0-2.49.93-4.68.96-2.19 2.58-3.81t3.81-2.55Q21.51 12 24 12q-2.49 0-4.68-.93a12.3 12.3 0 0 1-3.81-2.58 12.3 12.3 0 0 1-2.58-3.81Q12 2.49 12 0q0 2.49-.96 4.68-.93 2.19-2.55 3.81a12.3 12.3 0 0 1-3.81 2.58Q2.49 12 0 12q2.49 0 4.68.96 2.19.93 3.81 2.55t2.55 3.81" fill="url(#g-gem)"/>"##,
};
static M_ANTIGRAVITY_COLOR: Icon = Icon {
    name: "shhh-mark-antigravity-color",
    view: 24.0,
    body: r##"<defs><linearGradient id="g-agy" x1="4" y1="20" x2="18" y2="3" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#3186ff"/><stop offset="0.4" stop-color="#3186ff"/><stop offset="0.65" stop-color="#00b95c"/><stop offset="0.82" stop-color="#fbbc04"/><stop offset="1" stop-color="#fc413d"/></linearGradient></defs><path d="M19.94 20.59c1.09.82 2.73.27 1.23-1.23C16.67 15 17.62 3 12.03 3S7.39 15 2.89 19.36c-1.64 1.64.14 2.05 1.23 1.23c4.23-2.86 3.95-7.91 7.91-7.91s3.68 5.05 7.91 7.91" fill="url(#g-agy)"/>"##,
};

/// Where a conversation comes from, as the person knows it: the channel, and for AI threads the
/// provider behind it (Claude, ChatGPT and Codex, Gemini, Antigravity). Every list row and header shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Brand {
    Messages,
    Fi,
    Discord,
    Gmail,
    Claude,
    OpenAi,
    Gemini,
    Antigravity,
    /// An AI provider Shhh has no logo for.
    Ai,
    Other,
}

impl Brand {
    /// The brand for a thread of `account` on `channel`. AI accounts are `ai:<provider>`
    /// (`ai:claude`, `ai:claude-code`, `ai:claude-projects`, `ai:openai`, `ai:codex`,
    /// `ai:chatgpt-web`, `ai:gemini`, `ai:gemini-ultra`, `ai:antigravity`).
    pub fn of(channel: Channel, account: &str) -> Brand {
        match channel {
            Channel::Ai => {
                let who = account.split_once(':').map(|(_, w)| w).unwrap_or(account).to_lowercase();
                if who.contains("claude") || who.contains("anthropic") {
                    Brand::Claude
                } else if who.contains("codex") || who.contains("openai") || who.contains("chatgpt") || who.contains("gpt") {
                    Brand::OpenAi
                } else if who.contains("antigravity") {
                    Brand::Antigravity
                } else if who.contains("gemini") || who.contains("google") {
                    Brand::Gemini
                } else {
                    Brand::Ai
                }
            }
            c => c.into(),
        }
    }

    /// The name screen readers hear.
    pub fn name(self) -> &'static str {
        match self {
            Brand::Messages => "Google Messages",
            Brand::Fi => "Google Fi",
            Brand::Discord => "Discord",
            Brand::Gmail => "Gmail",
            Brand::Claude => "Claude",
            Brand::OpenAi => "OpenAI",
            Brand::Gemini => "Gemini",
            Brand::Antigravity => "Antigravity",
            Brand::Ai => "AI",
            Brand::Other => "Other",
        }
    }

    /// The official full-color brand mark (or single-color mark tinted by `Theme::brand`).
    pub fn mark(self) -> &'static Icon {
        match self {
            Brand::Messages => &M_SMS_COLOR,
            Brand::Fi => &M_FI_COLOR,
            Brand::Discord => &M_DC,
            Brand::Gmail => &M_MAIL_COLOR,
            Brand::Claude => &M_CLAUDE,
            Brand::OpenAi => &M_OPENAI,
            Brand::Gemini => &M_GEMINI_COLOR,
            Brand::Antigravity => &M_ANTIGRAVITY_COLOR,
            Brand::Ai | Brand::Other => &G16_AI,
        }
    }

    /// The monochrome mark, tinted by the caller for muted/tonal surfaces.
    pub fn mark_mono(self) -> &'static Icon {
        match self {
            Brand::Messages => &M_SMS_MONO,
            Brand::Fi => &M_FI_MONO,
            Brand::Discord => &M_DC,
            Brand::Gmail => &M_MAIL_MONO,
            Brand::Claude => &M_CLAUDE,
            Brand::OpenAi => &M_OPENAI,
            Brand::Gemini => &M_GEMINI_MONO,
            Brand::Antigravity => &M_ANTIGRAVITY_MONO,
            Brand::Ai | Brand::Other => &G16_AI,
        }
    }
}

impl From<Channel> for Brand {
    fn from(c: Channel) -> Brand {
        match c {
            Channel::GoogleMessages => Brand::Messages,
            Channel::GoogleFi => Brand::Fi,
            Channel::Discord => Brand::Discord,
            Channel::Email => Brand::Gmail,
            Channel::Ai => Brand::Ai,
            Channel::Other => Brand::Other,
        }
    }
}

#[cfg(test)]
mod brand_tests {
    use super::*;

    #[test]
    fn ai_threads_carry_their_provider() {
        assert_eq!(Brand::of(Channel::Ai, "ai:claude-code"), Brand::Claude);
        assert_eq!(Brand::of(Channel::Ai, "ai:claude-projects"), Brand::Claude);
        assert_eq!(Brand::of(Channel::Ai, "ai:codex"), Brand::OpenAi);
        assert_eq!(Brand::of(Channel::Ai, "ai:chatgpt-web"), Brand::OpenAi);
        assert_eq!(Brand::of(Channel::Ai, "ai:gemini-ultra"), Brand::Gemini);
        assert_eq!(Brand::of(Channel::Email, "email:a@b.c"), Brand::Gmail);
    }
}
