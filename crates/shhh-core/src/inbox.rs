use crate::{Channel, Message, Source, SourceError, Thread, ThreadId};

/// Which threads the sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Channel(Channel),
}

/// Every thread from every connected [`Source`], merged.
#[derive(Default)]
pub struct Inbox {
    sources: Vec<Box<dyn Source>>,
    threads: Vec<Thread>,
}

impl Inbox {
    pub fn new(sources: Vec<Box<dyn Source>>) -> Self {
        let mut inbox = Inbox {
            sources,
            threads: Vec::new(),
        };
        inbox.refresh();
        inbox
    }

    /// Re-pulls threads from every source. A source that fails keeps no threads; the others
    /// still load.
    pub fn refresh(&mut self) -> Vec<(Channel, SourceError)> {
        let mut errors = Vec::new();
        self.threads.clear();
        for source in &mut self.sources {
            match source.threads() {
                Ok(threads) => self.threads.extend(threads),
                Err(e) => errors.push((source.channel(), e)),
            }
        }
        self.sort();
        errors
    }

    fn sort(&mut self) {
        self.threads.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.last_activity().cmp(&a.last_activity()))
                .then(a.id.cmp(&b.id))
        });
    }

    pub fn threads(&self) -> &[Thread] {
        &self.threads
    }

    pub fn thread(&self, id: &ThreadId) -> Option<&Thread> {
        self.threads.iter().find(|t| &t.id == id)
    }

    /// Threads matching `filter` and the free-text `query` (title, subtitle, or any message).
    pub fn visible(&self, filter: Filter, query: &str) -> Vec<&Thread> {
        let query = query.trim().to_lowercase();
        self.threads
            .iter()
            .filter(|t| match filter {
                Filter::All => true,
                Filter::Unread => t.unread > 0,
                Filter::Channel(c) => t.channel == c,
            })
            .filter(|t| {
                query.is_empty()
                    || t.title.to_lowercase().contains(&query)
                    || t.subtitle.to_lowercase().contains(&query)
                    || t.messages
                        .iter()
                        .any(|m| m.body.to_lowercase().contains(&query))
            })
            .collect()
    }

    /// Unread thread count for a filter chip.
    pub fn unread_count(&self, filter: Filter) -> u32 {
        self.threads
            .iter()
            .filter(|t| match filter {
                Filter::All | Filter::Unread => true,
                Filter::Channel(c) => t.channel == c,
            })
            .filter(|t| t.unread > 0)
            .count() as u32
    }

    /// Channels that have at least one thread, in [`Channel::ALL`] order.
    pub fn channels(&self) -> Vec<Channel> {
        Channel::ALL
            .into_iter()
            .filter(|c| self.threads.iter().any(|t| t.channel == *c))
            .collect()
    }

    pub fn mark_read(&mut self, id: &ThreadId) {
        if let Some(t) = self.threads.iter_mut().find(|t| &t.id == id) {
            t.unread = 0;
        }
    }

    /// Sends through the thread's own source and appends the result to the thread.
    pub fn send(&mut self, id: &ThreadId, body: &str, now: u64) -> Result<(), SourceError> {
        let body = body.trim();
        if body.is_empty() {
            return Ok(());
        }
        let channel = self
            .thread(id)
            .ok_or_else(|| SourceError::Other("no such thread".into()))?
            .channel;
        let source = self
            .sources
            .iter_mut()
            .find(|s| s.channel() == channel)
            .ok_or(SourceError::NotConnected)?;
        let message: Message = source.send(id, body, now)?;
        if let Some(t) = self.threads.iter_mut().find(|t| &t.id == id) {
            t.messages.push(message);
        }
        self.sort();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;

    fn inbox() -> Inbox {
        Inbox::new(mock::sources(1_000_000))
    }

    #[test]
    fn merges_every_channel_newest_first_with_pins_on_top() {
        let inbox = inbox();
        assert_eq!(
            inbox.channels(),
            vec![
                Channel::GoogleMessages,
                Channel::GoogleFi,
                Channel::Discord,
                Channel::Email,
                Channel::Ai,
            ]
        );
        let threads = inbox.threads();
        let pinned = threads.iter().take_while(|t| t.pinned).count();
        assert!(pinned > 0);
        for pair in threads[pinned..].windows(2) {
            assert!(pair[0].last_activity() >= pair[1].last_activity());
        }
    }

    #[test]
    fn filters_by_channel_unread_and_query() {
        let inbox = inbox();
        assert!(
            inbox
                .visible(Filter::Channel(Channel::Discord), "")
                .iter()
                .all(|t| t.channel == Channel::Discord)
        );
        assert!(
            inbox
                .visible(Filter::Unread, "")
                .iter()
                .all(|t| t.unread > 0)
        );
        let hits = inbox.visible(Filter::All, "INVOICE");
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|t| {
            t.title.to_lowercase().contains("invoice")
                || t.messages
                    .iter()
                    .any(|m| m.body.to_lowercase().contains("invoice"))
        }));
    }

    #[test]
    fn sending_routes_to_the_threads_source_and_bumps_it_to_the_top() {
        let mut inbox = inbox();
        let oldest = inbox
            .threads()
            .iter()
            .rev()
            .find(|t| !t.pinned)
            .unwrap()
            .id
            .clone();
        inbox.send(&oldest, "  on my way  ", 2_000_000).unwrap();
        let t = inbox.thread(&oldest).unwrap();
        assert_eq!(t.last().unwrap().body, "on my way");
        assert!(t.last().unwrap().from_me);
        let first_unpinned = inbox.threads().iter().find(|t| !t.pinned).unwrap();
        assert_eq!(first_unpinned.id, oldest);
    }

    #[test]
    fn mark_read_clears_unread() {
        let mut inbox = inbox();
        let id = inbox.visible(Filter::Unread, "")[0].id.clone();
        inbox.mark_read(&id);
        assert_eq!(inbox.thread(&id).unwrap().unread, 0);
    }
}
