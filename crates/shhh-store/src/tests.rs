use super::*;
use shhh_core::mock::connector::thread_events;

fn acct() -> AccountId {
    AccountId::new(Channel::Email, "ada@gmail.com")
}

fn env(event: Event) -> Envelope {
    Envelope {
        account: acct(),
        event,
    }
}

fn msg(thread: &str, id: &str, at: u64, text: &str, from_me: bool) -> Event {
    Event::Message(MessageUpsert {
        remote_id: id.into(),
        thread: thread.into(),
        sender: (!from_me).then(|| "bob@x.com".into()),
        sender_name: if from_me { String::new() } else { "Bob".into() },
        from_me,
        sent_at: at,
        parts: vec![Part::text(text)],
        ..Default::default()
    })
}

fn store_with_account() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.upsert_account(&Account {
        id: acct(),
        channel: Channel::Email,
        label: "personal".into(),
        handle: "ada@gmail.com".into(),
        state: AccountState::Live,
    })
    .unwrap();
    s
}

#[test]
fn migrates_to_latest() {
    let s = Store::open_in_memory().unwrap();
    assert_eq!(s.schema_version().unwrap(), schema::MIGRATIONS.len() as i64);
}

#[test]
fn messages_create_threads_count_unread_and_dedupe() {
    let mut s = store_with_account();
    let batch = vec![
        env(msg("t1", "m1", 100, "lunch on friday?", false)),
        env(msg("t1", "m2", 200, "or saturday", false)),
        env(msg("t1", "m2", 200, "or saturday", false)), // replayed
    ];
    let ch = s.apply(&batch).unwrap();
    assert_eq!(ch.fresh.len(), 2);
    let t = s.thread(&ThreadId("email:ada@gmail.com/t1".into())).unwrap().unwrap();
    assert_eq!(t.unread, 2);
    assert_eq!(t.preview, "or saturday");
    assert_eq!(t.title, "Bob");
    assert_eq!(t.kind, ThreadKind::EmailThread);
    assert_eq!(s.messages(&t.id, None, 10).unwrap().len(), 2);

    // Reading clears it and gives the connector what it needs.
    let (remote, newest) = s.mark_read(&t.id).unwrap().unwrap();
    assert_eq!((remote.as_str(), newest.as_str()), ("t1", "m2"));
    assert_eq!(s.thread(&t.id).unwrap().unwrap().unread, 0);

    // Something older than the read point doesn't count as unread.
    s.apply(&[env(msg("t1", "m0", 50, "earlier", false))]).unwrap();
    assert_eq!(s.thread(&t.id).unwrap().unwrap().unread, 0);
    assert_eq!(s.thread(&t.id).unwrap().unwrap().preview, "or saturday");
}

#[test]
fn search_finds_words_and_prefixes() {
    let mut s = store_with_account();
    s.apply(&[
        env(msg("t1", "m1", 100, "The invoice for March is attached", false)),
        env(msg("t2", "m2", 200, "see you at the café", false)),
    ])
    .unwrap();
    let hits = s.search("invo", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("[invoice]"), "{}", hits[0].snippet);
    assert_eq!(s.search("cafe", 10).unwrap().len(), 1, "diacritics fold");
    assert!(s.search("\"); DROP", 10).unwrap().is_empty());
    let found = s
        .inbox(&InboxQuery {
            text: "march".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(found.len(), 1);
}

#[test]
fn outbox_round_trip_and_echo_dedupe() {
    let mut s = store_with_account();
    s.apply(&[env(msg("t1", "m1", 100, "hi", false))]).unwrap();
    let t = ThreadId("email:ada@gmail.com/t1".into());

    let (local, pending) = s.enqueue_send(&t, "hello back", None).unwrap();
    let m = s.message(&pending).unwrap().unwrap();
    assert_eq!(m.status, MessageStatus::Pending);
    let items = s.take_outbox(10).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].remote_thread, "t1");
    assert!(s.take_outbox(10).unwrap().is_empty(), "in flight isn't handed out twice");

    // The network echoes our message (with our nonce) before the send call returns.
    let mut echo = MessageUpsert {
        remote_id: "real-1".into(),
        thread: "t1".into(),
        from_me: true,
        sent_at: 300,
        parts: vec![Part::text("hello back")],
        local_id: Some(local.clone()),
        ..Default::default()
    };
    s.apply(&[env(Event::Message(echo.clone()))]).unwrap();
    s.mark_sent(&local, Some("real-1"), 300).unwrap();
    let msgs = s.messages(&t, None, 10).unwrap();
    assert_eq!(msgs.len(), 2, "{msgs:#?}");
    assert_eq!(msgs[1].remote_id, "real-1");
    assert_eq!(msgs[1].status, MessageStatus::Sent);

    // Replaying the echo changes nothing.
    echo.local_id = None;
    s.apply(&[env(Event::Message(echo))]).unwrap();
    assert_eq!(s.messages(&t, None, 10).unwrap().len(), 2);
}

#[test]
fn failed_sends_wait_for_retry() {
    let mut s = store_with_account();
    s.apply(&[env(msg("t1", "m1", 100, "hi", false))]).unwrap();
    let t = ThreadId("email:ada@gmail.com/t1".into());
    let (local, id) = s.enqueue_send(&t, "x", None).unwrap();
    s.take_outbox(10).unwrap();
    s.mark_send_failed(&local, "offline", false).unwrap();
    assert_eq!(
        s.message(&id).unwrap().unwrap().status,
        MessageStatus::Failed("offline".into())
    );
    assert!(s.take_outbox(10).unwrap().is_empty());
    s.retry_send(&local).unwrap();
    assert_eq!(s.take_outbox(10).unwrap().len(), 1);
}

#[test]
fn read_receipts_and_edits() {
    let mut s = store_with_account();
    s.apply(&[
        env(msg("t1", "m1", 100, "mine", true)),
        env(msg("t1", "m2", 200, "typo", false)),
    ])
    .unwrap();
    s.apply(&[env(Event::Read {
        thread: "t1".into(),
        up_to: Some("m1".into()),
        by_me: false,
    })])
    .unwrap();
    let t = ThreadId("email:ada@gmail.com/t1".into());
    let msgs = s.messages(&t, None, 10).unwrap();
    assert_eq!(msgs[0].status, MessageStatus::Read);

    let mut edited = match msg("t1", "m2", 200, "fixed", false) {
        Event::Message(m) => m,
        _ => unreachable!(),
    };
    edited.edited_at = Some(250);
    s.apply(&[env(Event::Message(edited))]).unwrap();
    let msgs = s.messages(&t, None, 10).unwrap();
    assert_eq!(msgs[1].text, "fixed");
    assert_eq!(s.search("fixed", 5).unwrap().len(), 1);
    assert!(s.search("typo", 5).unwrap().is_empty());

    // Read on another device.
    s.apply(&[env(Event::Read {
        thread: "t1".into(),
        up_to: None,
        by_me: true,
    })])
    .unwrap();
    assert_eq!(s.thread(&t).unwrap().unwrap().unread, 0);
}

#[test]
fn sample_data_round_trips_to_the_ui_shape() {
    let now = 1_800_000_000;
    let mut s = Store::open_in_memory().unwrap();
    let mut batch = Vec::new();
    for t in shhh_core::mock::sample_threads(now) {
        for e in thread_events(&t) {
            batch.push(Envelope {
                account: AccountId::new(t.channel, "sample"),
                event: e,
            });
        }
    }
    s.apply(&batch).unwrap();
    let threads = s.core_threads(100, 50).unwrap();
    let samples = shhh_core::mock::sample_threads(now);
    assert_eq!(threads.len(), samples.len());
    let pinned_first = threads.iter().take_while(|t| t.pinned).count();
    assert_eq!(pinned_first, samples.iter().filter(|t| t.pinned).count());
    for t in &threads {
        let orig = samples
            .iter()
            .find(|o| t.id.as_str().ends_with(&format!("/{}", o.id.as_str())))
            .unwrap();
        assert_eq!(t.channel, orig.channel);
        assert_eq!(t.messages.len(), orig.messages.len());
        assert_eq!(t.unread, orig.unread);
    }
}

#[test]
fn removing_an_account_removes_its_data() {
    let mut s = store_with_account();
    s.apply(&[env(msg("t1", "m1", 100, "hi", false))]).unwrap();
    s.remove_account(&acct()).unwrap();
    assert!(s.inbox(&InboxQuery::default()).unwrap().is_empty());
    assert!(s.search("hi", 5).unwrap().is_empty());
}

#[test]
fn encrypted_file_needs_its_key() {
    let dir = std::env::temp_dir().join(format!("shhh-store-test-{}", shhh_core::local_id()));
    let path = dir.join("shhh.db");
    {
        let s = Store::open(&path, Some(b"0123456789abcdef0123456789abcdef")).unwrap();
        s.upsert_account(&Account {
            id: acct(),
            channel: Channel::Email,
            label: "l".into(),
            handle: "h".into(),
            state: AccountState::Offline,
        })
        .unwrap();
        let h = s.put_blob(b"hello").unwrap();
        assert!(s.blob_path(&h).is_some());
    }
    let reopened = Store::open(&path, Some(b"0123456789abcdef0123456789abcdef")).unwrap();
    assert_eq!(reopened.accounts().unwrap().len(), 1);
    if cfg!(feature = "sqlcipher") {
        assert!(matches!(
            Store::open(&path, Some(b"wrong-key-wrong-key-wrong-key-xx")),
            Err(StoreError::BadKey)
        ));
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"), "file is encrypted");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn archive_hides_from_inbox_until_something_new_arrives() {
    let mut s = store_with_account();
    s.apply(&[env(msg("t1", "m1", 100, "hi", false))]).unwrap();
    let id = ThreadId("email:ada@gmail.com/t1".into());
    s.mark_read(&id).unwrap();
    s.set_archived(&id, true).unwrap();
    let inbox = InboxQuery { archived: Some(false), limit: 10, ..Default::default() };
    assert!(s.inbox(&inbox).unwrap().is_empty());
    let archived = InboxQuery { archived: Some(true), limit: 10, ..Default::default() };
    assert_eq!(s.inbox(&archived).unwrap().len(), 1);

    s.mark_unread(&id).unwrap();
    assert_eq!(s.thread(&id).unwrap().unwrap().unread, 1);
    s.set_muted(&id, true).unwrap();
    assert!(s.thread(&id).unwrap().unwrap().muted);
    s.set_muted(&id, false).unwrap();

    s.apply(&[env(msg("t1", "m2", 200, "you there?", false))]).unwrap();
    assert!(!s.thread(&id).unwrap().unwrap().triage.archived(), "a new message brings it back");
}

#[test]
fn bitemporal_people_stitching_and_draft_spans() {
    let mut s = Store::open_in_memory().unwrap();
    let email_acct = AccountId("email:me@example.com".into());
    let fi_acct = AccountId("fi:+15120000000".into());
    for (id, ch) in [(&email_acct, Channel::Email), (&fi_acct, Channel::GoogleFi)] {
        s.upsert_account(&Account {
            id: id.clone(),
            channel: ch,
            label: ch.name().into(),
            handle: id.who().into(),
            state: AccountState::Live,
        })
        .unwrap();
    }

    s.apply(&[
        Envelope {
            account: email_acct.clone(),
            event: Event::Thread(ThreadUpsert {
                remote_id: "t-email".into(),
                kind: ThreadKind::Direct,
                title: Some("Sarah".into()),
                subtitle: Some("sarah@example.com".into()),
                participants: vec![Participant {
                    remote_id: "sarah@example.com".into(),
                    name: "Sarah Chen".into(),
                    handle: Some("sarah@example.com".into()),
                    is_me: false,
                }],
                unread: Some(1),
                pinned: None,
                muted: None,
                last_activity: Some(100),
                channel_hint: Some(Channel::Email),
                project: None,
            }),
        },
        Envelope {
            account: fi_acct.clone(),
            event: Event::Thread(ThreadUpsert {
                remote_id: "t-fi".into(),
                kind: ThreadKind::Direct,
                title: Some("Sarah".into()),
                subtitle: Some("+1 512-555-0199".into()),
                participants: vec![Participant {
                    remote_id: "5125550199".into(),
                    name: "Sarah Chen".into(),
                    handle: Some("sarah@example.com".into()),
                    is_me: false,
                }],
                unread: Some(1),
                pinned: None,
                muted: None,
                last_activity: Some(200),
                channel_hint: Some(Channel::GoogleFi),
                project: None,
            }),
        },
    ])
    .unwrap();

    let linked = s.stitch_people().unwrap();
    assert_eq!(linked, 2);

    let people = s.people_summary().unwrap();
    assert_eq!(people.len(), 1);
    let (pid, name, handles, _) = &people[0];
    assert_eq!(name, "Sarah Chen");
    assert_eq!(handles.len(), 2);

    // Bitemporal fact update: old fact invalidated, only newest remains active
    s.upsert_person_fact(*pid, "dinner_time", "7pm", 1000, Some(1)).unwrap();
    s.upsert_person_fact(*pid, "dinner_time", "8:30pm", 2000, Some(2)).unwrap();
    let active = s.active_person_facts(*pid).unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].0, "dinner_time");
    assert_eq!(active[0].1, "8:30pm");

    // Draft provenance spans round-trip
    let tid = ThreadId("email:me@example.com/t-email".into());
    s.set_draft_spans(&tid, "See you at 8:30pm!", true, Some(r#"[{"origin":"ai_draft","text":"See you at "}]"#))
        .unwrap();
    let (body, ai, spans) = s.draft_spans(&tid).unwrap().unwrap();
    assert_eq!(body, "See you at 8:30pm!");
    assert!(ai);
    assert!(spans.unwrap().contains("ai_draft"));
}
