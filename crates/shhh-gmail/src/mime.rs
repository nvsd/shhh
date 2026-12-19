//! Turning Gmail API messages into Shhh events, and replies into RFC 822.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use serde::Deserialize;
use shhh_core::event::{MessageUpsert, ThreadUpsert};
use shhh_core::model::{MessageStatus, Part, Participant, ThreadKind};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailMessage {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub history_id: Option<String>,
    /// Milliseconds since the epoch, as a string.
    #[serde(default)]
    pub internal_date: Option<String>,
    #[serde(default)]
    pub payload: Option<Payload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Payload {
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub headers: Vec<Header>,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub parts: Vec<Payload>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub data: Option<String>,
    #[serde(default)]
    pub attachment_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GmailThread {
    pub id: String,
    #[serde(default)]
    pub messages: Vec<GmailMessage>,
}

impl GmailMessage {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.payload.as_ref()?.headers.iter().find_map(|h| {
            h.name.eq_ignore_ascii_case(name).then_some(h.value.as_str())
        })
    }

    pub fn sent_at(&self) -> u64 {
        self.internal_date
            .as_deref()
            .and_then(|d| d.parse::<u64>().ok())
            .map_or(0, |ms| ms / 1000)
    }

    pub fn unread(&self) -> bool {
        self.label_ids.iter().any(|l| l == "UNREAD")
    }

    pub fn is_sent(&self) -> bool {
        self.label_ids.iter().any(|l| l == "SENT")
    }

    /// Gmail filed it as spam, or it is in the trash.
    pub fn is_spam_or_trash(&self) -> bool {
        self.label_ids.iter().any(|l| l == "SPAM" || l == "TRASH")
    }
}

/// `"Ada Lovelace" <ada@example.com>` → (name, address). Bare addresses keep the address as
/// the name.
pub fn parse_address(raw: &str) -> (String, String) {
    let raw = raw.trim();
    if let (Some(lt), Some(gt)) = (raw.rfind('<'), raw.rfind('>'))
        && lt < gt {
            let addr = raw[lt + 1..gt].trim().to_lowercase();
            let name = raw[..lt].trim().trim_matches('"').trim().to_owned();
            let name = if name.is_empty() { addr.clone() } else { name };
            return (name, addr);
        }
    let addr = raw.trim_matches(|c| c == '<' || c == '>').to_lowercase();
    (addr.clone(), addr)
}

/// Splits an address list on commas that are outside quotes and angle brackets.
pub fn parse_address_list(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let (mut depth, mut quoted, mut start) = (0i32, false, 0usize);
    for (i, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '<' if !quoted => depth += 1,
            '>' if !quoted => depth -= 1,
            ',' if !quoted && depth <= 0 => {
                let piece = raw[start..i].trim();
                if !piece.is_empty() {
                    out.push(parse_address(piece));
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let piece = raw[start..].trim();
    if !piece.is_empty() {
        out.push(parse_address(piece));
    }
    out
}

/// "Re: Fwd: RE: Lunch" → "Lunch".
pub fn clean_subject(s: &str) -> String {
    let mut s = s.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        let cut = ["re:", "fwd:", "fw:", "aw:", "sv:"]
            .iter()
            .find(|p| lower.starts_with(*p))
            .map(|p| p.len());
        match cut {
            Some(n) => s = s[n..].trim_start(),
            None => break,
        }
    }
    if s.is_empty() { "(no subject)".into() } else { s.to_owned() }
}

fn decode_b64(data: &str) -> Option<Vec<u8>> {
    URL_SAFE
        .decode(data)
        .or_else(|_| URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')))
        .ok()
}

/// Bodies and attachments of a message, walking the MIME tree.
fn walk(p: &Payload, text: &mut Vec<String>, html: &mut Vec<String>, files: &mut Vec<Part>, msg_id: &str) {
    let mime = p.mime_type.to_ascii_lowercase();
    let is_attachment = !p.filename.is_empty() || p.body.attachment_id.is_some() && !mime.starts_with("multipart/");
    if is_attachment && !(mime.starts_with("text/") && p.filename.is_empty()) {
        files.push(Part::Attachment {
            remote: format!(
                "gmail:{msg_id}:{}",
                p.body.attachment_id.as_deref().unwrap_or_default()
            ),
            name: if p.filename.is_empty() { "attachment".into() } else { p.filename.clone() },
            mime: p.mime_type.clone(),
            size: p.body.size,
            sha256: None,
        });
        return;
    }
    if (mime == "text/plain" || mime == "text/html")
        && let Some(bytes) = p.body.data.as_deref().and_then(decode_b64) {
            let s = String::from_utf8_lossy(&bytes).into_owned();
            if mime == "text/plain" { text.push(s) } else { html.push(s) }
        }
    if mime == "multipart/alternative" {
        // Prefer the richest alternative for HTML but keep the plain one for text.
        for c in &p.parts {
            walk(c, text, html, files, msg_id);
        }
        return;
    }
    for c in &p.parts {
        walk(c, text, html, files, msg_id);
    }
}

pub use crate::html::html_to_text;

/// Drops quoted history ("On Tue, Ada wrote:" and `>` lines) so a reply reads like a chat
/// message. The full text stays in the HTML part.
pub fn strip_quoted(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('>') {
            continue;
        }
        if (t.starts_with("On ") && t.ends_with("wrote:")) || t == "-----Original Message-----" {
            break;
        }
        out.push(line);
    }
    let s = out.join("\n");
    let s = s.trim();
    if s.is_empty() { text.trim().to_owned() } else { s.to_owned() }
}

/// One Gmail message as a Shhh message. `me` is the account's address.
pub fn to_message(m: &GmailMessage, me: &str) -> MessageUpsert {
    let (mut text, mut html, mut files) = (Vec::new(), Vec::new(), Vec::new());
    if let Some(p) = &m.payload {
        walk(p, &mut text, &mut html, &mut files, &m.id);
    }
    let from = m.header("From").map(parse_address).unwrap_or_default();
    let from_me = m.is_sent() || from.1.eq_ignore_ascii_case(me);
    // The plain part, unless it was machine-made from the HTML (link soup); then our own
    // rendering of the HTML reads better.
    let plain = text.join("\n");
    let body = if !plain.trim().is_empty() && (html.is_empty() || !crate::html::looks_generated(&plain)) {
        crate::html::tidy(&plain)
    } else if !html.is_empty() {
        html_to_text(&html.join("\n"))
    } else {
        crate::html::tidy(&m.snippet)
    };
    let mut parts = vec![Part::text(strip_quoted(&body))];
    if let Some(h) = html.first() {
        parts.push(Part::Html {
            // Class, id and style stay: the reader needs them to find quoted history,
            // signatures, buttons and content the sender hid.
            html: ammonia::Builder::default()
                .add_generic_attributes(["class", "id", "style"])
                .add_tag_attributes("blockquote", ["type"])
                .add_clean_content_tags(["title"])
                .link_rel(Some("noopener noreferrer"))
                .clean(h)
                .to_string(),
        });
    }
    parts.extend(files);
    let local_id = m
        .header("Message-ID")
        .and_then(|v| v.trim().trim_matches(|c| c == '<' || c == '>').strip_suffix("@shhh.app"))
        .filter(|id| id.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_owned);
    MessageUpsert {
        remote_id: m.id.clone(),
        thread: m.thread_id.clone(),
        sender: (!from_me).then(|| from.1.clone()),
        sender_name: if from_me { String::new() } else { from.0 },
        from_me,
        sent_at: m.sent_at(),
        parts,
        status: MessageStatus::Sent,
        local_id,
        // Read mail is history; unread mail counts and can notify.
        historical: !m.unread(),
        ..Default::default()
    }
}

/// The thread row for a Gmail thread: subject, who it's with, unread count.
pub fn to_thread(t: &GmailThread, me: &str) -> ThreadUpsert {
    let first = t.messages.first();
    let subject = first
        .and_then(|m| m.header("Subject"))
        .map(clean_subject)
        .unwrap_or_else(|| "(no subject)".into());
    let mut people: Vec<Participant> = Vec::new();
    for m in &t.messages {
        for h in ["From", "To", "Cc"] {
            for (name, addr) in m.header(h).map(parse_address_list).unwrap_or_default() {
                if addr.is_empty() {
                    continue;
                }
                let is_me = addr.eq_ignore_ascii_case(me);
                match people.iter_mut().find(|p| p.remote_id == addr) {
                    Some(p) if p.name == p.remote_id && name != addr => p.name = name,
                    Some(_) => {}
                    None => people.push(Participant {
                        remote_id: addr.clone(),
                        name,
                        handle: Some(addr),
                        is_me,
                    }),
                }
            }
        }
    }
    let others: Vec<&Participant> = people.iter().filter(|p| !p.is_me).collect();
    let subtitle = match others.as_slice() {
        [] => me.to_owned(),
        [one] => one.remote_id.clone(),
        [one, rest @ ..] => format!("{} +{}", one.remote_id, rest.len()),
    };
    ThreadUpsert {
        remote_id: t.id.clone(),
        kind: ThreadKind::EmailThread,
        title: Some(subject),
        subtitle: Some(subtitle),
        participants: people,
        unread: Some(t.messages.iter().filter(|m| m.unread()).count() as u32),
        last_activity: t.messages.iter().map(GmailMessage::sent_at).max(),
        ..Default::default()
    }
}

fn encode_header(s: &str) -> String {
    if s.is_ascii() {
        s.to_owned()
    } else {
        format!("=?UTF-8?B?{}?=", STANDARD.encode(s))
    }
}

/// Who a reply-all goes to, given the last message in the thread.
pub fn reply_recipients(last: &GmailMessage, me: &str) -> (Vec<String>, Vec<String>) {
    let from = last.header("Reply-To").or(last.header("From")).map(parse_address_list).unwrap_or_default();
    let to = last.header("To").map(parse_address_list).unwrap_or_default();
    let cc = last.header("Cc").map(parse_address_list).unwrap_or_default();
    let not_me = |a: &(String, String)| !a.1.eq_ignore_ascii_case(me) && !a.1.is_empty();
    let mut primary: Vec<String> = Vec::new();
    let mut copy: Vec<String> = Vec::new();
    if last.header("From").map(parse_address).is_some_and(|f| f.1.eq_ignore_ascii_case(me)) {
        // Replying to my own last message: same recipients as before.
        primary.extend(to.iter().filter(|a| not_me(a)).map(|a| a.1.clone()));
    } else {
        primary.extend(from.iter().filter(|a| not_me(a)).map(|a| a.1.clone()));
        copy.extend(to.iter().filter(|a| not_me(a)).map(|a| a.1.clone()));
    }
    copy.extend(cc.iter().filter(|a| not_me(a)).map(|a| a.1.clone()));
    primary.dedup();
    copy.retain(|a| !primary.contains(a));
    copy.dedup();
    (primary, copy)
}

/// A new email's subject: its first line, cut at a word near 72 characters.
pub fn first_line_subject(body: &str) -> String {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if line.chars().count() <= 72 {
        return line.to_owned();
    }
    let cut: String = line.chars().take(72).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > 40 => &cut[..i],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ']))
}

/// A new email's recipients, split by the `cc:` and `bcc:` marks a tool call puts on them.
fn split_copies(all: &[String]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut to, mut cc, mut bcc) = (Vec::new(), Vec::new(), Vec::new());
    for r in all {
        if let Some(a) = r.strip_prefix("cc:") {
            cc.push(a.to_owned());
        } else if let Some(a) = r.strip_prefix("bcc:") {
            bcc.push(a.to_owned());
        } else {
            to.push(r.clone());
        }
    }
    (to, cc, bcc)
}

/// Whether a title is only a list of addresses (`a@x.com, cc:b@y.com`).
fn is_address_list(title: &str) -> bool {
    title.split(',').all(|part| part.contains('@') && !part.trim().contains(' '))
}

/// A plain-text reply as RFC 822, base64url-encoded for `messages.send`.
pub fn build_reply(
    me: &str,
    my_name: &str,
    last: Option<&GmailMessage>,
    fallback_to: &[String],
    subject: &str,
    body: &str,
    local_id: &str,
) -> String {
    build_reply_with_attachments(me, my_name, last, fallback_to, subject, body, local_id, &[])
}

/// An RFC 822 reply with optional file attachments (`multipart/mixed`), base64url-encoded.
#[allow(clippy::too_many_arguments)]
pub fn build_reply_with_attachments(
    me: &str,
    my_name: &str,
    last: Option<&GmailMessage>,
    fallback_to: &[String],
    subject: &str,
    body: &str,
    local_id: &str,
    attachments: &[(String, String, Vec<u8>)],
) -> String {
    let (to, cc, bcc) = match last {
        Some(m) => {
            let (to, cc) = reply_recipients(m, me);
            (to, cc, Vec::new())
        }
        None => split_copies(fallback_to),
    };
    // A first email's title is its subject, unless it's only the people it goes to (the title
    // a new conversation gets when nobody gave it one).
    let own_subject = last.is_none() && !subject.is_empty() && !is_address_list(subject);
    let subject = match last.and_then(|m| m.header("Subject")).or((!subject.is_empty() && last.is_some()).then_some(subject)) {
        _ if own_subject => subject.to_owned(),
        Some(s) if s.to_ascii_lowercase().starts_with("re:") => s.to_owned(),
        Some(s) => format!("Re: {s}"),
        // A first email: its first line is the subject (or first attachment's name).
        None => {
            let s = first_line_subject(body);
            if s.is_empty() {
                attachments.first().map(|a| a.0.clone()).unwrap_or_else(|| "(no subject)".into())
            } else {
                s
            }
        }
    };
    let mut h = String::new();
    let from = if my_name.is_empty() || my_name == me {
        me.to_owned()
    } else {
        format!("{} <{me}>", encode_header(my_name))
    };
    h.push_str(&format!("From: {from}\r\n"));
    h.push_str(&format!("To: {}\r\n", to.join(", ")));
    if !cc.is_empty() {
        h.push_str(&format!("Cc: {}\r\n", cc.join(", ")));
    }
    // Gmail takes Bcc from the message and strips it before sending.
    if !bcc.is_empty() {
        h.push_str(&format!("Bcc: {}\r\n", bcc.join(", ")));
    }
    h.push_str(&format!("Subject: {}\r\n", encode_header(&subject)));
    h.push_str(&format!("Message-ID: <{local_id}@shhh.app>\r\n"));
    if let Some(parent) = last.and_then(|m| m.header("Message-ID")) {
        let refs = last
            .and_then(|m| m.header("References"))
            .map(|r| format!("{r} {parent}"))
            .unwrap_or_else(|| parent.to_owned());
        h.push_str(&format!("In-Reply-To: {parent}\r\nReferences: {refs}\r\n"));
    }
    let wrap_b64 = |raw: &[u8]| -> String {
        let encoded = STANDARD.encode(raw);
        let mut out = String::with_capacity(encoded.len() + encoded.len() / 38 + 4);
        for chunk in encoded.as_bytes().chunks(76) {
            out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            out.push_str("\r\n");
        }
        out
    };
    let body_norm = body.replace("\r\n", "\n").replace('\n', "\r\n");
    if attachments.is_empty() {
        h.push_str("MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n");
        h.push_str(&wrap_b64(body_norm.as_bytes()));
    } else {
        let boundary = format!("shhh-mixed-{local_id}");
        h.push_str(&format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
        ));
        h.push_str(&format!(
            "--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
        ));
        h.push_str(&wrap_b64(body_norm.as_bytes()));
        for (name, mime, bytes) in attachments {
            let safe_name = name.replace(['"', '\r', '\n'], "_");
            let safe_mime = if mime.is_empty() { "application/octet-stream" } else { mime.as_str() };
            h.push_str(&format!(
                "--{boundary}\r\nContent-Type: {safe_mime}; name=\"{safe_name}\"\r\nContent-Disposition: attachment; filename=\"{safe_name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n"
            ));
            h.push_str(&wrap_b64(bytes));
        }
        h.push_str(&format!("--{boundary}--\r\n"));
    }
    URL_SAFE.encode(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        URL_SAFE.encode(s)
    }

    fn sample() -> GmailMessage {
        serde_json::from_value(serde_json::json!({
            "id": "m1",
            "threadId": "t1",
            "labelIds": ["INBOX", "UNREAD"],
            "internalDate": "1700000000000",
            "payload": {
                "mimeType": "multipart/mixed",
                "headers": [
                    {"name": "From", "value": "\"Bob B.\" <Bob@Example.com>"},
                    {"name": "To", "value": "ada@gmail.com, \"Smith, Carol\" <carol@x.org>"},
                    {"name": "Subject", "value": "Re: Fwd: Dinner"},
                    {"name": "Message-ID", "value": "<abc@mail.example.com>"}
                ],
                "parts": [
                    {"mimeType": "multipart/alternative", "parts": [
                        {"mimeType": "text/plain", "body": {"data": b64("Sounds good!\n\nOn Tue, Ada wrote:\n> dinner?")}},
                        {"mimeType": "text/html", "body": {"data": b64("<p>Sounds <b>good</b>!</p><script>x()</script>")}}
                    ]},
                    {"mimeType": "application/pdf", "filename": "menu.pdf", "body": {"attachmentId": "att1", "size": 1234}}
                ]
            }
        }))
        .unwrap()
    }

    #[test]
    fn parses_a_message() {
        let m = to_message(&sample(), "ada@gmail.com");
        assert!(!m.from_me);
        assert_eq!(m.sender.as_deref(), Some("bob@example.com"));
        assert_eq!(m.sender_name, "Bob B.");
        assert_eq!(m.sent_at, 1_700_000_000);
        assert!(!m.historical, "unread mail counts");
        assert_eq!(m.parts[0], Part::text("Sounds good!"));
        match &m.parts[1] {
            Part::Html { html } => assert!(!html.contains("script") && html.contains("<b>good</b>")),
            p => panic!("{p:?}"),
        }
        assert!(matches!(&m.parts[2], Part::Attachment { name, size: 1234, .. } if name == "menu.pdf"));
    }

    #[test]
    fn threads_and_reply_all() {
        let t = GmailThread {
            id: "t1".into(),
            messages: vec![sample()],
        };
        let th = to_thread(&t, "ada@gmail.com");
        assert_eq!(th.title.as_deref(), Some("Dinner"));
        assert_eq!(th.unread, Some(1));
        assert_eq!(th.participants.len(), 3);
        assert!(th.participants.iter().any(|p| p.is_me));
        assert_eq!(th.subtitle.as_deref(), Some("bob@example.com +1"));

        let (to, cc) = reply_recipients(&sample(), "ada@gmail.com");
        assert_eq!(to, vec!["bob@example.com"]);
        assert_eq!(cc, vec!["carol@x.org"]);

        let raw = build_reply("ada@gmail.com", "Ada", Some(&sample()), &[], "", "Yes ✓", "123");
        let text = String::from_utf8(URL_SAFE.decode(raw).unwrap()).unwrap();
        assert!(text.contains("Subject: Re: Fwd: Dinner\r\n"));
        assert!(text.contains("In-Reply-To: <abc@mail.example.com>"));
        assert!(text.contains("Message-ID: <123@shhh.app>"));
        assert!(text.contains("Cc: carol@x.org"));
    }

    #[test]
    fn echo_of_our_send_carries_the_local_id() {
        let mut m = sample();
        m.payload.as_mut().unwrap().headers.push(Header {
            name: "Message-Id".into(),
            value: "<987654321@shhh.app>".into(),
        });
        m.payload.as_mut().unwrap().headers.retain(|h| h.name != "Message-ID");
        assert_eq!(to_message(&m, "ada@gmail.com").local_id.as_deref(), Some("987654321"));
    }

    #[test]
    fn a_first_email_takes_its_subject_from_the_first_line() {
        let raw = build_reply("ada@gmail.com", "Ada", None, &["bob@x.org".into()], "", "\nLunch Friday?\nNoon works.", "77");
        let text = String::from_utf8(URL_SAFE.decode(raw).unwrap()).unwrap();
        assert!(text.contains("To: bob@x.org\r\n"));
        assert!(text.contains("Subject: Lunch Friday?\r\n"));
        assert!(!text.contains("In-Reply-To"));
        let long = "word ".repeat(30);
        let s = first_line_subject(&long);
        assert!(s.ends_with('…') && s.chars().count() <= 73, "{s}");
    }

    #[test]
    fn link_soup_plain_part_gives_way_to_html() {
        let b64 = |s: &str| URL_SAFE.encode(s);
        let part = |mime: &str, body: &str| Payload {
            mime_type: mime.into(),
            body: Body { data: Some(b64(body)), ..Body::default() },
            ..Payload::default()
        };
        let mut m = sample();
        let p = m.payload.as_mut().unwrap();
        p.mime_type = "multipart/alternative".into();
        p.body = Body::default();
        p.parts = vec![
            part("text/plain", "Your Orders\n\nhttps://a.example/o\n\nBuy Again\n\nhttps://a.example/b\n\ntransactional-holiday-shop\n\nhttps://a.example/h\n"),
            part("text/html", "<table><tr><td><a href=\"https://a.example/o\">Your Orders</a></td><td><a href=\"https://a.example/b\">Buy Again</a></td></tr></table><p>Thanks for your order!</p>"),
        ];
        let up = to_message(&m, "ada@gmail.com");
        assert_eq!(shhh_core::model::plain_text(&up.parts[..1]), "Your Orders Buy Again\n\nThanks for your order!");
    }

    #[test]
    fn html_fallback_and_subjects() {
        assert_eq!(html_to_text("<style>a{}</style><p>Hi&nbsp;there</p><br>Bye"), "Hi there\n\nBye");
        assert_eq!(clean_subject("RE: re: Fw: x"), "x");
        assert_eq!(clean_subject("  "), "(no subject)");
    }
}
