//! Icons: Lucide outlines (16 px for actions, 12 px inside text lines) and the channel marks.
//!
//! Paths come straight from the design canvas's `Icon` and `Channel` components, so the app and
//! the canvas draw the same shapes. Channel marks for Google Messages, Discord and Gmail are from
//! Simple Icons (CC0); Google Fi and AI use stand-in glyphs.

use rune::Icon;
use shhh_core::Channel;

/// Every action glyph the design uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Ai,
    Alert,
    Archive,
    Attach,
    Back,
    Call,
    Check,
    Chevron,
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
    X,
}

macro_rules! lucide {
    ($s16:ident, $s12:ident, $id:literal, $d:literal) => {
        static $s16: Icon = Icon {
            name: concat!("shhh-", $id, "-16"),
            view: 24.0,
            body: concat!(
                r#"<path d=""#, $d,
                r#"" fill="none" stroke="currentColor" stroke-width="2.25" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
        static $s12: Icon = Icon {
            name: concat!("shhh-", $id, "-12"),
            view: 24.0,
            body: concat!(
                r#"<path d=""#, $d,
                r#"" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

lucide!(G16_AI, G12_AI, "ai", "M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z");
lucide!(G16_ALERT, G12_ALERT, "alert", "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0zM12 8L12 12M12 16L12.01 16");
lucide!(G16_ARCHIVE, G12_ARCHIVE, "archive", "M3 3h18a1 1 0 0 1 1 1v3a1 1 0 0 1 -1 1h-18a1 1 0 0 1 -1 -1v-3a1 1 0 0 1 1 -1zM4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4");
lucide!(G16_ATTACH, G12_ATTACH, "attach", "M16 6l-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551");
lucide!(G16_BACK, G12_BACK, "back", "M15 18l-6-6 6-6");
lucide!(G16_CALL, G12_CALL, "call", "M13.832 16.568a1 1 0 0 0 1.213-.303l.355-.465A2 2 0 0 1 17 15h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2A18 18 0 0 1 2 4a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v3a2 2 0 0 1-.8 1.6l-.468.351a1 1 0 0 0-.292 1.233 14 14 0 0 0 6.392 6.384");
lucide!(G16_CHECK, G12_CHECK, "check", "M20 6 9 17l-5-5");
lucide!(G16_CHEVRON, G12_CHEVRON, "chevron", "M6 9l6 6 6-6");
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
            (Glyph::Back, true) => &G16_BACK,
            (Glyph::Back, false) => &G12_BACK,
            (Glyph::Call, true) => &G16_CALL,
            (Glyph::Call, false) => &G12_CALL,
            (Glyph::Check, true) => &G16_CHECK,
            (Glyph::Check, false) => &G12_CHECK,
            (Glyph::Chevron, true) => &G16_CHEVRON,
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

mark!(M_SMS, "sms", "M12 0A12 12 0 0 0 0 12a12 12 0 0 0 12 12 12 12 0 0 0 12-12A12 12 0 0 0 12 0zM4.911 7.089h11.456a2.197 2.197 0 0 1 2.165 2.19v5.863a2.213 2.213 0 0 1-2.177 2.178H8.04c-1.174 0-2.04-.99-2.04-2.178v-4.639L4.503 7.905c-.31-.42-.05-.816.408-.816zm3.415 2.19c-.347 0-.68.21-.68.544 0 .334.333.544.68.544h7.905c.346 0 .68-.21.68-.544 0-.334-.334-.545-.68-.545zm0 2.177c-.347 0-.68.21-.68.544 0 .334.333.544.68.544h7.905c.346 0 .68-.21.68-.544 0-.334-.334-.544-.68-.544zm-.013 2.19c-.346 0-.68.21-.68.544 0 .334.334.544.68.544h5.728c.347 0 .68-.21.68-.544 0-.334-.333-.545-.68-.545z", "translate(1 1) scale(0.9167)");
mark!(M_FI, "fi", "M13.832 16.568a1 1 0 0 0 1.213-.303l.355-.465A2 2 0 0 1 17 15h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2A18 18 0 0 1 2 4a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v3a2 2 0 0 1-.8 1.6l-.468.351a1 1 0 0 0-.292 1.233 14 14 0 0 0 6.392 6.384", "translate(1.5 1.5) scale(0.875)");
mark!(M_DC, "dc", "M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z", "scale(1)");
mark!(M_MAIL, "mail", "M24 5.457v13.909c0 .904-.732 1.636-1.636 1.636h-3.819V11.73L12 16.64l-6.545-4.91v9.273H1.636A1.636 1.636 0 0 1 0 19.366V5.457c0-2.023 2.309-3.178 3.927-1.964L5.455 4.64 12 9.548l6.545-4.91 1.528-1.145C21.69 2.28 24 3.434 24 5.457z", "scale(1)");
mark!(M_AI, "ai", "M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z", "scale(1)");

/// The mark for a channel, drawn in its colour by the caller.
pub fn mark(c: Channel) -> &'static Icon {
    match c {
        Channel::GoogleMessages => &M_SMS,
        Channel::GoogleFi => &M_FI,
        Channel::Discord => &M_DC,
        Channel::Email => &M_MAIL,
        Channel::Ai | Channel::Other => &M_AI,
    }
}
