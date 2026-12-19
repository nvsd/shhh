//! Sample data standing in for real connectors, so the UI can be built and tested before any
//! account is linked. Every name, number and address here is made up.

use crate::{Channel, Message, Source, SourceError, Thread, ThreadId};

const MIN: u64 = 60;
const HOUR: u64 = 60 * MIN;
const DAY: u64 = 24 * HOUR;

/// One in-memory source per channel, with sample threads timed relative to `now`.
pub fn sources(now: u64) -> Vec<Box<dyn Source>> {
    let mut by_channel: Vec<(Channel, Vec<Thread>)> = Vec::new();
    for thread in sample_threads(now) {
        match by_channel.iter_mut().find(|(c, _)| *c == thread.channel) {
            Some((_, list)) => list.push(thread),
            None => by_channel.push((thread.channel, vec![thread])),
        }
    }
    by_channel
        .into_iter()
        .map(|(channel, threads)| {
            Box::new(MockSource {
                channel,
                threads,
                next_id: 0,
            }) as Box<dyn Source>
        })
        .collect()
}

pub struct MockSource {
    channel: Channel,
    threads: Vec<Thread>,
    next_id: u64,
}

impl Source for MockSource {
    fn channel(&self) -> Channel {
        self.channel
    }

    fn threads(&mut self) -> Result<Vec<Thread>, SourceError> {
        Ok(self.threads.clone())
    }

    fn send(&mut self, thread: &ThreadId, body: &str, now: u64) -> Result<Message, SourceError> {
        self.next_id += 1;
        let message = Message {
            id: format!("{}-sent-{}", thread.as_str(), self.next_id),
            author: "You".into(),
            from_me: true,
            body: body.to_owned(),
            sent_at: now,
        };
        if let Some(t) = self.threads.iter_mut().find(|t| &t.id == thread) {
            t.messages.push(message.clone());
        }
        Ok(message)
    }
}

struct Builder {
    now: u64,
    thread: Thread,
}

fn thread(now: u64, id: &str, channel: Channel, title: &str, subtitle: &str) -> Builder {
    Builder {
        now,
        thread: Thread {
            id: ThreadId(id.into()),
            channel,
            title: title.into(),
            subtitle: subtitle.into(),
            messages: Vec::new(),
            unread: 0,
            pinned: false,
        },
    }
}

impl Builder {
    /// A message from someone else, `ago` seconds before now.
    fn them(mut self, author: &str, ago: u64, body: &str) -> Self {
        self.push(author, false, ago, body);
        self
    }

    fn me(mut self, ago: u64, body: &str) -> Self {
        self.push("You", true, ago, body);
        self
    }

    fn push(&mut self, author: &str, from_me: bool, ago: u64, body: &str) {
        let n = self.thread.messages.len();
        self.thread.messages.push(Message {
            id: format!("{}-{n}", self.thread.id.as_str()),
            author: author.into(),
            from_me,
            body: body.into(),
            sent_at: self.now.saturating_sub(ago),
        });
    }

    fn unread(mut self, n: u32) -> Self {
        self.thread.unread = n;
        self
    }

    fn pinned(mut self) -> Self {
        self.thread.pinned = true;
        self
    }

    fn done(self) -> Thread {
        self.thread
    }
}

pub fn sample_threads(now: u64) -> Vec<Thread> {
    use Channel::*;
    vec![
        thread(now, "gm-jordan", GoogleMessages, "Jordan Ellis", "(555) 013-2290")
            .them("Jordan", 2 * HOUR, "are we still doing dinner thursday?")
            .me(2 * HOUR - 4 * MIN, "yes! 7 at the usual place?")
            .them("Jordan", 40 * MIN, "perfect. I'll grab a table")
            .them("Jordan", 3 * MIN, "also bring the board game you mentioned 🎲")
            .unread(2)
            .pinned()
            .done(),
        thread(now, "gm-family", GoogleMessages, "Family", "Mom, Dad, Riley")
            .them("Mom", DAY + 3 * HOUR, "Who's bringing dessert on Sunday?")
            .them("Riley", DAY + 2 * HOUR, "not it")
            .me(DAY + HOUR, "I'll make the lemon bars")
            .them("Dad", 5 * HOUR, "Lemon bars it is. Drive safe this weekend")
            .done(),
        thread(now, "fi-pharmacy", GoogleFi, "Corner Pharmacy", "(555) 014-7781")
            .them("Corner Pharmacy", 6 * HOUR, "Your prescription is ready for pickup. Reply STOP to opt out.")
            .unread(1)
            .done(),
        thread(now, "fi-sam", GoogleFi, "Sam Okafor", "(555) 016-4402")
            .them("Sam", 3 * DAY, "Voicemail (0:42): Hey, call me back when you get a sec about the move")
            .me(3 * DAY - HOUR, "Sorry missed you, free after 6")
            .them("Sam", 2 * DAY, "No worries, Saturday works. Truck is booked for 9am")
            .done(),
        thread(now, "dc-rust", Discord, "#help", "Rustaceans · server")
            .them("ferris_fan", 50 * MIN, "anyone know why my wgpu surface goes black after resize?")
            .them("kai", 45 * MIN, "you need to reconfigure the surface with the new size")
            .me(30 * MIN, "also check you're not holding on to the old texture view")
            .them("ferris_fan", 12 * MIN, "that was it, thanks both!")
            .unread(1)
            .done(),
        thread(now, "dc-alex", Discord, "alexw", "Direct message")
            .them("alexw", 4 * HOUR, "raid tonight at 9?")
            .me(4 * HOUR - 10 * MIN, "I'm in")
            .them("alexw", 3 * HOUR, "sick, sending invites")
            .done(),
        thread(now, "em-invoice", Email, "Invoice #2041 from Northwind Studio", "billing@northwind.example")
            .them(
                "Northwind Studio",
                HOUR + 20 * MIN,
                "Hi there,\n\nAttached is invoice #2041 for November. Payment is due within 30 days.\n\nThanks,\nNorthwind billing",
            )
            .unread(1)
            .done(),
        thread(now, "em-trip", Email, "Re: Trip planning", "Priya Shah, Leo Martin")
            .them("Priya Shah", 2 * DAY, "I found two cabins near the lake. Links below, both sleep six.")
            .them("Leo Martin", DAY + 6 * HOUR, "The second one has a hot tub. Just saying.")
            .me(DAY, "Second one gets my vote. I can put down the deposit.")
            .done(),
        thread(now, "ai-claude", Ai, "Meal plan for the week", "Claude")
            .me(5 * HOUR, "Plan five weeknight dinners, vegetarian, under 30 minutes each.")
            .them(
                "Claude",
                5 * HOUR - MIN,
                "Here's a plan:\n1. Chickpea curry with spinach\n2. Black bean tacos\n3. Pesto pasta with peas\n4. Halloumi grain bowls\n5. Veggie fried rice\n\nWant a shopping list?",
            )
            .done(),
        thread(now, "ai-summary", Ai, "Inbox summary", "Shhh assistant")
            .them(
                "Shhh assistant",
                20 * MIN,
                "While you were away: Jordan confirmed dinner Thursday, Northwind sent invoice #2041, and the pharmacy has a prescription ready.",
            )
            .unread(1)
            .done(),
    ]
}

/// Sample data through the real pipeline: one account per channel (`{channel}:sample`), each
/// emitting the sample threads as events and echoing sends back as sent messages.
pub mod connector {
    use std::sync::Arc;

    use async_trait::async_trait;

    use crate::connector::{Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
    use crate::event::{Event, MessageUpsert, ThreadUpsert};
    use crate::model::{AccountId, AccountState, MessageStatus, Part, Participant, ThreadKind};
    use crate::{Channel, Thread};

    pub struct MockConnector {
        channel: Channel,
        threads: Vec<Thread>,
        sink: EventSink,
    }

    impl MockConnector {
        pub fn new(channel: Channel, now: u64, init: ConnectorInit) -> Self {
            let threads = super::sample_threads(now)
                .into_iter()
                .filter(|t| t.channel == channel)
                .collect();
            MockConnector {
                channel,
                threads,
                sink: init.sink,
            }
        }

        /// Account ids of the sample accounts, one per channel that has sample threads.
        pub fn accounts(now: u64) -> Vec<(AccountId, Channel)> {
            let mut out: Vec<(AccountId, Channel)> = Vec::new();
            for t in super::sample_threads(now) {
                if !out.iter().any(|(_, c)| *c == t.channel) {
                    out.push((AccountId::new(t.channel, "sample"), t.channel));
                }
            }
            out
        }
    }

    pub fn thread_events(t: &Thread) -> Vec<Event> {
        let kind = match t.channel {
            Channel::Email => ThreadKind::EmailThread,
            Channel::Ai => ThreadKind::AiChat,
            _ if t.subtitle.starts_with('#') || t.subtitle.contains(" · #") => ThreadKind::Channel,
            _ => ThreadKind::Direct,
        };
        let mut authors: Vec<String> = Vec::new();
        for m in &t.messages {
            if !m.from_me && !authors.contains(&m.author) {
                authors.push(m.author.clone());
            }
        }
        let mut events = vec![Event::Thread(ThreadUpsert {
            remote_id: t.id.0.clone(),
            kind,
            title: Some(t.title.clone()),
            subtitle: Some(t.subtitle.clone()),
            participants: authors
                .iter()
                .map(|a| Participant {
                    remote_id: a.clone(),
                    name: a.clone(),
                    handle: None,
                    is_me: false,
                })
                .collect(),
            unread: Some(t.unread),
            pinned: Some(t.pinned),
            muted: None,
            last_activity: Some(t.last_activity()),
            channel_hint: None,
            project: None,
        })];
        for m in &t.messages {
            events.push(Event::Message(MessageUpsert {
                remote_id: m.id.clone(),
                thread: t.id.0.clone(),
                sender: (!m.from_me).then(|| m.author.clone()),
                sender_name: m.author.clone(),
                from_me: m.from_me,
                sent_at: m.sent_at,
                parts: vec![Part::text(m.body.clone())],
                status: MessageStatus::Sent,
                ai: t.channel == Channel::Ai && !m.from_me,
                historical: true,
                ..Default::default()
            }));
        }
        events
    }

    #[async_trait]
    impl Connector for MockConnector {
        fn channel(&self) -> Channel {
            self.channel
        }

        async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
            self.sink.emit(Event::Account { state: AccountState::Live }).await?;
            for t in &self.threads {
                for e in thread_events(t) {
                    self.sink.emit(e).await?;
                }
            }
            std::future::pending::<()>().await;
            Ok(())
        }

        async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
            let now = crate::now_unix();
            Ok(SendReceipt { thread: None,
                remote_id: Some(format!("{}-sent-{}", out.thread, out.local_id)),
                sent_at: now,
            })
        }
    }
}
