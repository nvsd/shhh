//! Everything `@` can find: the places an account has that aren't conversations yet (Discord
//! servers and channels), and the people in every conversation.

use rusqlite::{Transaction, params};
use shhh_core::event::{Place, PlaceKind};
use shhh_core::model::{AccountId, ThreadKind};
use shhh_core::{Channel, ThreadId};

use crate::{Changes, Result, Store, ensure_account};

/// The most people [`Store::directory`] hands out, newest conversation first.
const PEOPLE_CAP: u32 = 2_000;
/// The most places it hands out.
const PLACES_CAP: u32 = 20_000;

/// A server or channel on an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceRow {
    pub account: AccountId,
    pub remote_id: Box<str>,
    pub parent: Option<Box<str>>,
    pub kind: PlaceKind,
    pub name: Box<str>,
}

/// Someone you've talked with, and the conversation to reach them in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub account: AccountId,
    pub channel: Channel,
    pub name: Box<str>,
    /// Email address, phone number or `@username`.
    pub handle: Option<Box<str>>,
    /// Their newest conversation with you.
    pub thread: ThreadId,
    /// Whether that conversation is just the two of you.
    pub direct: bool,
    /// Its title, to say where a shared conversation is.
    pub thread_title: Box<str>,
}

/// What `@` searches, from the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directory {
    pub places: Vec<PlaceRow>,
    pub contacts: Vec<Contact>,
}

pub(crate) fn replace_places(tx: &Transaction<'_>, account: &AccountId, places: &[Place], ch: &mut Changes) -> Result<()> {
    ensure_account(tx, account)?;
    tx.execute("DELETE FROM places WHERE account_id = ?1", params![account.0])?;
    let mut insert = tx.prepare(
        "INSERT OR REPLACE INTO places (account_id, remote_id, parent, kind, name, position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for p in places {
        insert.execute(params![account.0, p.remote_id, p.parent, p.kind.as_str(), p.name, p.position])?;
    }
    ch.accounts.insert(account.clone());
    Ok(())
}

impl Store {
    /// Every place and person `@` can go to. People come one per (channel, handle or name),
    /// with their newest conversation, preferring one that is just the two of you.
    pub fn directory(&self) -> Result<Directory> {
        let mut stmt = self.conn.prepare(
            "SELECT account_id, remote_id, parent, kind, name FROM places
             ORDER BY account_id, parent IS NOT NULL, kind = 'voice', position, name LIMIT ?1",
        )?;
        let places = stmt
            .query_map(params![PLACES_CAP], |r| {
                Ok(PlaceRow {
                    account: AccountId(r.get(0)?),
                    remote_id: r.get::<_, String>(1)?.into(),
                    parent: r.get::<_, Option<String>>(2)?.map(Into::into),
                    kind: PlaceKind::parse(&r.get::<_, String>(3)?),
                    name: r.get::<_, String>(4)?.into(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = self.conn.prepare(
            "SELECT t.account_id, t.channel, p.name, p.handle, t.id, t.kind, t.title,
                    (SELECT count(*) FROM participants o WHERE o.thread_id = t.id AND o.is_me = 0)
             FROM participants p JOIN threads t ON t.id = p.thread_id
             WHERE p.is_me = 0 AND (p.name != '' OR p.handle IS NOT NULL)
             ORDER BY t.last_activity DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![PEOPLE_CAP * 4], |r| {
            let kind: String = r.get(5)?;
            let others: i64 = r.get(7)?;
            Ok(Contact {
                account: AccountId(r.get(0)?),
                channel: Channel::from_key(&r.get::<_, String>(1)?).unwrap_or(Channel::Other),
                name: r.get::<_, String>(2)?.into(),
                handle: r.get::<_, Option<String>>(3)?.filter(|h| !h.is_empty()).map(Into::into),
                thread: ThreadId(r.get(4)?),
                direct: ThreadKind::from_key(&kind) == ThreadKind::Direct || others == 1,
                thread_title: r.get::<_, String>(6)?.into(),
            })
        })?;
        let mut contacts: Vec<Contact> = Vec::new();
        let mut seen: rustc_hash::FxHashMap<(&'static str, Box<str>), usize> = rustc_hash::FxHashMap::default();
        for row in rows {
            let c = row?;
            let key = (c.channel.key(), c.handle.clone().unwrap_or_else(|| c.name.to_lowercase().into()));
            match seen.get(&key) {
                // Newest first: keep the first, unless a later one is just the two of you.
                Some(&i) => {
                    if c.direct && !contacts[i].direct {
                        contacts[i] = c;
                    }
                }
                None if contacts.len() < PEOPLE_CAP as usize => {
                    seen.insert(key, contacts.len());
                    contacts.push(c);
                }
                None => {}
            }
        }
        Ok(Directory { places, contacts })
    }
}
