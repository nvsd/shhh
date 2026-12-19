//! Discord JSON into Shhh's events.

use std::collections::HashMap;

use serde_json::Value;
use shhh_core::event::{MessageUpsert, Place, PlaceKind, ThreadUpsert};
use shhh_core::model::{MessageStatus, Part, Participant, Reaction, ThreadKind};

/// Discord's epoch, in milliseconds.
const EPOCH_MS: u64 = 1_420_070_400_000;

pub fn snowflake(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}

/// Unix seconds a snowflake was made at.
pub fn snowflake_time(id: &str) -> u64 {
    ((snowflake(id) >> 22) + EPOCH_MS) / 1000
}

/// `2026-12-16T22:26:00.123000+00:00` to Unix seconds.
pub fn iso_time(s: &str) -> Option<u64> {
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let hms: Vec<i64> = time.get(..8)?.split(':').filter_map(|p| p.parse().ok()).collect();
    if hms.len() != 3 {
        return None;
    }
    let tail = &time[8..];
    let offset = tail
        .find(['+', '-'])
        .map(|i| {
            let sign = if tail[i..].starts_with('-') { -1 } else { 1 };
            let mut p = tail[i + 1..].split(':').map(|x| x.parse::<i64>().unwrap_or(0));
            sign * (p.next().unwrap_or(0) * 3600 + p.next().unwrap_or(0) * 60)
        })
        .unwrap_or(0);
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2] - offset;
    u64::try_from(secs).ok()
}

/// What we know about users, from READY's `users` list and every message author.
#[derive(Default)]
pub struct Users {
    pub me: String,
    names: HashMap<String, (String, String)>,
}

impl Users {
    pub fn learn(&mut self, u: &Value) {
        let Some(id) = u["id"].as_str() else { return };
        let username = u["username"].as_str().unwrap_or_default().to_owned();
        let known = self.names.get(id);
        let username = if username.is_empty() { known.map(|k| k.1.clone()).unwrap_or_default() } else { username };
        // Partial user objects leave global_name out; keep what we knew then.
        let display = match u.get("global_name") {
            Some(Value::String(g)) if !g.is_empty() => g.clone(),
            None => known.map(|k| k.0.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| username.clone()),
            _ => username.clone(),
        };
        self.names.insert(id.to_owned(), (display, username));
    }

    pub fn display(&self, id: &str) -> String {
        self.names.get(id).map(|n| n.0.clone()).unwrap_or_default()
    }

    pub fn username(&self, id: &str) -> Option<String> {
        self.names.get(id).map(|n| n.1.clone()).filter(|s| !s.is_empty())
    }
}

/// A server, from READY's `guilds` (name under `properties` with newer capabilities) or
/// `/users/@me/guilds`.
pub fn server_place(g: &Value) -> Option<Place> {
    let id = g["id"].as_str()?;
    let name = g["properties"]["name"].as_str().or(g["name"].as_str()).filter(|n| !n.is_empty())?;
    Some(Place { remote_id: id.to_owned(), parent: None, kind: PlaceKind::Server, name: name.to_owned(), position: 0 })
}

/// A server's text or voice channel; `None` for categories, forums and threads.
pub fn channel_place(c: &Value, server: &str) -> Option<Place> {
    let kind = match c["type"].as_u64()? {
        0 | 5 => PlaceKind::Text,
        2 | 13 => PlaceKind::Voice,
        _ => return None,
    };
    Some(Place {
        remote_id: c["id"].as_str()?.to_owned(),
        parent: Some(server.to_owned()),
        kind,
        name: c["name"].as_str().unwrap_or_default().to_owned(),
        position: c["position"].as_i64().unwrap_or(0),
    })
}

/// Is this a DM or group DM (the only threads Shhh follows on Discord)?
pub fn is_private(c: &Value) -> bool {
    matches!(c["type"].as_u64(), Some(1) | Some(3))
}

/// A DM or group DM. READY lists recipients by id (`recipient_ids`) when the client asks for
/// deduplicated users; channel events carry `recipients` objects.
pub fn to_thread(c: &Value, users: &mut Users) -> ThreadUpsert {
    for r in c["recipients"].as_array().into_iter().flatten() {
        users.learn(r);
    }
    let mut ids: Vec<String> = c["recipient_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if ids.is_empty() {
        ids = c["recipients"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
    }
    let group = c["type"].as_u64() == Some(3);
    let mut people: Vec<Participant> = ids
        .iter()
        .map(|id| Participant {
            remote_id: id.clone(),
            name: users.display(id),
            handle: users.username(id).map(|u| format!("@{u}")),
            is_me: false,
        })
        .collect();
    if !users.me.is_empty() {
        people.push(Participant {
            remote_id: users.me.clone(),
            name: users.display(&users.me),
            handle: users.username(&users.me).map(|u| format!("@{u}")),
            is_me: true,
        });
    }
    let others: Vec<&Participant> = people.iter().filter(|p| !p.is_me).collect();
    let title = c["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let names: Vec<&str> = others.iter().map(|p| p.name.as_str()).filter(|n| !n.is_empty()).collect();
            (!names.is_empty()).then(|| names.join(", "))
        });
    let subtitle = if group {
        format!("{} people", others.len() + 1)
    } else {
        others.first().and_then(|p| p.handle.clone()).unwrap_or_default()
    };
    let last = c["last_message_id"].as_str().map(snowflake_time);
    ThreadUpsert {
        remote_id: c["id"].as_str().unwrap_or_default().into(),
        kind: if group { ThreadKind::Group } else { ThreadKind::Direct },
        title,
        subtitle: Some(subtitle),
        participants: people,
        last_activity: last.or_else(|| c["id"].as_str().map(snowflake_time)),
        ..Default::default()
    }
}

/// `<@id>` and `<@!id>` become `<@id|Name>`, so the window can show a name without the user list.
pub fn name_mentions(content: &str, users: &Users) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(i) = rest.find("<@") {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 2..];
        let body = tail.strip_prefix('!').unwrap_or(tail);
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && body[digits..].starts_with('>') {
            let id = &body[..digits];
            let name = users.display(id);
            let name = if name.is_empty() { users.username(id).unwrap_or_default() } else { name };
            if name.is_empty() {
                out.push_str(&format!("<@{id}>"));
            } else {
                out.push_str(&format!("<@{id}|{}>", name.replace(['>', '|'], "")));
            }
            rest = &body[digits + 1..];
        } else {
            out.push_str("<@");
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// A link preview or bot card. Gif and image previews of a link in the text keep only the picture.
fn to_embed(e: &Value) -> Option<Part> {
    let s = |v: &Value| v.as_str().unwrap_or_default().trim().to_owned();
    let image = !e["image"].is_null() || !e["thumbnail"].is_null() || !e["video"].is_null();
    let site = [s(&e["provider"]["name"]), s(&e["author"]["name"])].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
    let fields: Vec<(String, String)> = e["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| (s(&f["name"]), s(&f["value"])))
        .filter(|(n, v)| !n.is_empty() || !v.is_empty())
        .collect();
    let title = s(&e["title"]);
    let description = s(&e["description"]);
    let footer = s(&e["footer"]["text"]);
    let description = match (description.is_empty(), footer.is_empty()) {
        (_, true) => description,
        (true, false) => format!("-# {footer}"),
        (false, false) => format!("{description}\n-# {footer}"),
    };
    if title.is_empty() && description.is_empty() && site.is_empty() && fields.is_empty() && !image {
        return None;
    }
    Some(Part::Embed {
        url: s(&e["url"]),
        title,
        description,
        site,
        color: e["color"].as_u64().map(|c| c as u32),
        fields,
        image,
    })
}

pub fn to_message(m: &Value, users: &mut Users, historical: bool) -> MessageUpsert {
    users.learn(&m["author"]);
    let author = m["author"]["id"].as_str().unwrap_or_default().to_owned();
    let from_me = !users.me.is_empty() && author == users.me;
    let id = m["id"].as_str().unwrap_or_default().to_owned();
    let mut parts = Vec::new();
    for u in m["mentions"].as_array().into_iter().flatten() {
        users.learn(u);
    }
    let content = name_mentions(m["content"].as_str().unwrap_or_default(), users);
    if !content.is_empty() {
        parts.push(Part::text(content));
    } else if let Some(sticker) = m["sticker_items"][0]["name"].as_str() {
        parts.push(Part::text(format!("[{sticker}]")));
    }
    for a in m["attachments"].as_array().into_iter().flatten() {
        parts.push(Part::Attachment {
            remote: a["url"].as_str().unwrap_or_default().into(),
            name: a["filename"].as_str().unwrap_or("file").into(),
            mime: a["content_type"].as_str().unwrap_or("application/octet-stream").into(),
            size: a["size"].as_u64().unwrap_or(0),
            sha256: None,
        });
    }
    for e in m["embeds"].as_array().into_iter().flatten() {
        if let Some(p) = to_embed(e) {
            parts.push(p);
        }
    }
    let reactions = m["reactions"].as_array().map(|rs| {
        rs.iter()
            .map(|r| Reaction {
                emoji: r["emoji"]["name"].as_str().unwrap_or("?").into(),
                // Discord gives counts, not who; "me" marks ours.
                by: if r["me"].as_bool().unwrap_or(false) { vec![users.me.clone()] } else { Vec::new() },
            })
            .collect()
    });
    let nonce = match &m["nonce"] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    MessageUpsert {
        remote_id: id.clone(),
        thread: m["channel_id"].as_str().unwrap_or_default().into(),
        sender: (!from_me).then(|| author.clone()),
        sender_name: if from_me { String::new() } else { users.display(&author) },
        from_me,
        sent_at: m["timestamp"].as_str().and_then(iso_time).unwrap_or_else(|| snowflake_time(&id)),
        parts,
        status: MessageStatus::Sent,
        edited_at: m["edited_timestamp"].as_str().and_then(iso_time),
        reply_to: m["message_reference"]["message_id"].as_str().map(str::to_owned),
        reactions,
        local_id: if from_me { nonce.filter(|n| n.chars().all(|c| c.is_ascii_digit())) } else { None },
        historical,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times() {
        assert_eq!(iso_time("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(iso_time("2026-12-16T22:26:00.123000+00:00"), Some(1_797_459_960));
        assert_eq!(iso_time("2026-12-16T23:26:00+01:00"), Some(1_797_459_960));
        // 175928847299117063 is Discord's documented example: 2016-04-30 11:18:25.796 UTC.
        assert_eq!(snowflake_time("175928847299117063"), 1_462_015_105);
    }

    #[test]
    fn dm_and_message() {
        let mut users = Users { me: "1".into(), ..Default::default() };
        users.learn(&json!({"id": "1", "username": "me", "global_name": "Me"}));
        users.learn(&json!({"id": "2", "username": "ada", "global_name": "Ada L"}));
        let t = to_thread(&json!({"id": "100", "type": 1, "recipient_ids": ["2"], "last_message_id": "175928847299117063"}), &mut users);
        assert_eq!(t.title.as_deref(), Some("Ada L"));
        assert_eq!(t.subtitle.as_deref(), Some("@ada"));
        assert_eq!(t.participants.len(), 2);
        assert_eq!(t.kind, ThreadKind::Direct);

        let m = to_message(
            &json!({"id": "5", "channel_id": "100", "author": {"id": "1", "username": "me"},
                    "content": "hi", "timestamp": "2026-12-16T22:26:00+00:00", "nonce": "777",
                    "attachments": [{"url": "https://cdn/x.png", "filename": "x.png", "content_type": "image/png", "size": 3}]}),
            &mut users,
            false,
        );
        assert!(m.from_me);
        assert_eq!(m.local_id.as_deref(), Some("777"));
        assert_eq!(m.parts.len(), 2);
        let m2 = to_message(&json!({"id": "6", "channel_id": "100", "author": {"id": "2", "username": "ada"}, "content": "yo", "nonce": "9"}), &mut users, true);
        assert!(!m2.from_me && m2.local_id.is_none() && m2.historical);
        assert_eq!(m2.sender_name, "Ada L");
    }
}
