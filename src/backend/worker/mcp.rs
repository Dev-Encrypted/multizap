//! The archive reads behind `multizap mcp` (docs/specs/mcp.md).
//!
//! The app decides which chats an assistant may see and asks only for
//! those; this side reads the archive and nothing else. It never calls the
//! client: no receipt, no presence, no group metadata, no history request
//! and no download, so reading through an assistant leaves no trace on
//! WhatsApp. While the chat locks are still being confirmed it answers
//! `NotReady`, as the interface's own pages wait.

use super::*;
use std::sync::mpsc::Sender;

use crate::archive::mcp_access::{Access, LOG_SHOWN};
use crate::backend::{McpAnswer, McpQuery};

/// The longest an assistant's search may hold the account's worker, which
/// answers the account's commands and events meanwhile. A search past it is
/// stopped and answers `TimedOut`.
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(10);

impl Worker {
    pub(super) fn mcp_query(&mut self, query: McpQuery, reply: &Sender<McpAnswer>) {
        // The app may have stopped waiting; then nobody takes the answer.
        if reply.send(self.mcp_answer(query)).is_ok() {
            self.waker.wake();
        }
    }

    fn mcp_answer(&mut self, query: McpQuery) -> McpAnswer {
        // A query the app stopped waiting for while it queued behind other
        // commands is not run: nobody would read its answer.
        let deadline = match &query {
            McpQuery::Page { deadline, .. } | McpQuery::Search { deadline, .. } => *deadline,
        };
        if std::time::Instant::now() >= deadline {
            return McpAnswer::TimedOut;
        }
        if !self.privacy_ready {
            return McpAnswer::NotReady;
        }
        match query {
            McpQuery::Page {
                chat,
                before,
                limit,
                ..
            } => {
                // A chat locked, or not filed, answers as one that does not
                // exist, with a cursor or without. The worker alone writes
                // the archive, so nothing lands between this and the read.
                match self.archive.chat_shareable(&chat) {
                    Ok(true) => {}
                    Ok(false) => return McpAnswer::NoChat,
                    Err(error) => {
                        log::warn!("could not find a chat for an assistant: {error}");
                        return McpAnswer::Failed;
                    }
                }
                let before = match before {
                    None => None,
                    Some(before) => {
                        let ids = match self.archive.message_ids_at(&chat, before.timestamp) {
                            Ok(ids) => ids,
                            Err(error) => {
                                log::warn!("could not find a page's end for an assistant: {error}");
                                return McpAnswer::Failed;
                            }
                        };
                        match before.find(&chat, ids) {
                            Some(id) => Some((before.timestamp, id)),
                            None => return McpAnswer::UnknownCursor,
                        }
                    }
                };
                self.mcp_page(&chat, before, limit)
            }
            McpQuery::Search {
                chats,
                needle,
                from,
                until,
                limit,
                deadline,
            } => match self.archive.search_shared_messages(
                &chats,
                &needle,
                from,
                until,
                limit + 1,
                deadline.min(std::time::Instant::now() + SEARCH_TIME),
            ) {
                Ok(Some(mut messages)) => {
                    let truncated = messages.len() > limit;
                    messages.truncate(limit);
                    for message in &mut messages {
                        self.polish(message);
                    }
                    McpAnswer::Hits {
                        messages,
                        truncated,
                    }
                }
                Ok(None) => {
                    log::info!("an assistant's search ran out of time and was stopped");
                    McpAnswer::TimedOut
                }
                Err(error) => {
                    log::warn!("could not search for an assistant: {error}");
                    McpAnswer::Failed
                }
            },
        }
    }

    fn mcp_page(&self, chat: &str, before: Option<(i64, String)>, limit: usize) -> McpAnswer {
        match self.archive.shared_messages(
            chat,
            before.as_ref().map(|(time, id)| (*time, id.as_str())),
            limit + 1,
        ) {
            Ok(mut messages) => {
                let complete = messages.len() <= limit;
                if !complete {
                    messages.remove(0);
                }
                for message in &mut messages {
                    self.polish(message);
                }
                McpAnswer::Page { messages, complete }
            }
            Err(error) => {
                log::warn!("could not read a page for an assistant: {error}");
                McpAnswer::Failed
            }
        }
    }

    pub(super) fn mcp_log_access(&self, access: &Access) {
        if let Err(error) = self.archive.log_access(access) {
            log::warn!("could not file an assistant's access: {error}");
        }
    }

    pub(super) fn mcp_read_log(&self, clear: bool, reply: &Sender<Vec<Access>>) {
        if clear && let Err(error) = self.archive.clear_access_log() {
            log::warn!("could not clear the assistants' access log: {error}");
        }
        let now = crate::util::now();
        let log = self
            .archive
            .access_log(LOG_SHOWN, now)
            .unwrap_or_else(|error| {
                log::warn!("could not read the assistants' access log: {error}");
                Vec::new()
            });
        if reply.send(log).is_ok() {
            self.waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::message;
    use crate::backend::McpBefore;

    const CHAT: &str = "5511900000001@s.whatsapp.net";

    fn filed(worker: &Worker, count: i64) {
        worker.archive.ensure_chat(CHAT, "Fixture").unwrap();
        for n in 0..count {
            let mut row = message(CHAT, &format!("m{n}"), 1_000 + n, n % 2 == 0);
            row.content = crate::model::Content::text(format!("hello {n}"));
            worker.archive.insert_message(&row, None).unwrap();
        }
    }

    fn ask(worker: &mut Worker, query: McpQuery) -> McpAnswer {
        let (reply, answer) = std::sync::mpsc::channel();
        worker.mcp_query(query, &reply);
        answer.try_recv().expect("an answer")
    }

    fn refs() -> crate::mcp::policy::ChatRefs {
        crate::mcp::policy::ChatRefs::new(&"ab".repeat(32)).unwrap()
    }

    /// A page's end at `message`, as an assistant's cursor names it.
    fn before(message: &Message) -> McpBefore {
        McpBefore {
            timestamp: message.timestamp,
            message: refs().message("1", &message.chat, &message.id),
            refs: refs(),
            account: "1".into(),
        }
    }

    /// A deadline no test reaches.
    fn later() -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_secs(600)
    }

    fn ids(messages: &[Message]) -> Vec<&str> {
        messages.iter().map(|message| message.id.as_str()).collect()
    }

    #[test]
    fn a_page_reads_the_archive_only_and_pages_back() {
        let (mut worker, events, mut inbox, _wa) = receipt_tests::worker();
        filed(&worker, 5);
        let McpAnswer::Page { messages, complete } = ask(
            &mut worker,
            McpQuery::Page {
                chat: CHAT.into(),
                before: None,
                limit: 3,
                deadline: later(),
            },
        ) else {
            panic!("a page");
        };
        assert!(!complete);
        assert_eq!(
            ids(&messages),
            ["m2", "m3", "m4"],
            "the newest, oldest first"
        );
        let McpAnswer::Page { messages, complete } = ask(
            &mut worker,
            McpQuery::Page {
                chat: CHAT.into(),
                before: Some(before(&messages[0])),
                limit: 3,
                deadline: later(),
            },
        ) else {
            panic!("a page");
        };
        assert!(complete);
        assert_eq!(ids(&messages), ["m0", "m1"]);
        // A cursor naming no message of that time is refused, never read
        // as some other place.
        let mut stale = before(&messages[0]);
        stale.message = refs().message("1", CHAT, "gone");
        assert_eq!(
            ask(
                &mut worker,
                McpQuery::Page {
                    chat: CHAT.into(),
                    before: Some(stale),
                    limit: 3,
                    deadline: later(),
                },
            ),
            McpAnswer::UnknownCursor
        );
        // Reading queued nothing more and told the window nothing: no
        // history request for the phone, as the interface's own page of a
        // short chat would, and no event that could mark the chat read.
        assert!(
            inbox.try_recv().is_err(),
            "an assistant's read asks for nothing more"
        );
        assert!(events.try_recv().is_err(), "nor tells the window anything");
    }

    /// A chat locked after the app allowed the read, or not filed at all,
    /// answers as a chat that does not exist, a cursor into it included,
    /// rather than as an unknown cursor or an empty page.
    #[test]
    fn a_locked_or_unfiled_chat_answers_as_none_cursor_or_not() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        filed(&worker, 5);
        let page = |before| McpQuery::Page {
            chat: CHAT.into(),
            before,
            limit: 3,
            deadline: later(),
        };
        let McpAnswer::Page { messages, .. } = ask(&mut worker, page(None)) else {
            panic!("a page");
        };
        let cursor = before(&messages[0]);
        worker.archive.set_locked(CHAT, true).unwrap();
        assert_eq!(ask(&mut worker, page(Some(cursor))), McpAnswer::NoChat);
        assert_eq!(ask(&mut worker, page(None)), McpAnswer::NoChat);
        let unfiled = McpQuery::Page {
            chat: "5511900000009@s.whatsapp.net".into(),
            before: None,
            limit: 3,
            deadline: later(),
        };
        assert_eq!(ask(&mut worker, unfiled), McpAnswer::NoChat);
    }

    /// A query whose deadline passed while it waited behind other commands
    /// is not run: the app no longer waits for its answer.
    #[test]
    fn a_query_past_its_deadline_is_not_run() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        filed(&worker, 3);
        let passed = std::time::Instant::now();
        let page = McpQuery::Page {
            chat: CHAT.into(),
            before: None,
            limit: 3,
            deadline: passed,
        };
        assert_eq!(ask(&mut worker, page), McpAnswer::TimedOut);
        // Not even a search that needs no reading at all.
        let search = McpQuery::Search {
            chats: Vec::new(),
            needle: "hello".into(),
            from: None,
            until: None,
            limit: 3,
            deadline: passed,
        };
        assert_eq!(ask(&mut worker, search), McpAnswer::TimedOut);
    }

    /// Cards named by a number read as "Contact" to an assistant, so their
    /// digits find nothing: not a hit, and no word that there were more.
    #[test]
    fn cards_named_by_a_number_tell_nothing_through_truncated() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        worker.archive.ensure_chat(CHAT, "Fixture").unwrap();
        for n in 0..3 {
            let mut card = message(CHAT, &format!("card-{n}"), 1_000 + n, false);
            card.content = crate::model::Content::Contact {
                display_name: "+55 11 98888-7777".into(),
                vcard: String::new(),
            };
            worker.archive.insert_message(&card, None).unwrap();
        }
        assert_eq!(
            ask(
                &mut worker,
                McpQuery::Search {
                    chats: vec![CHAT.into()],
                    needle: "98888".into(),
                    from: None,
                    until: None,
                    limit: 1,
                    deadline: later(),
                },
            ),
            McpAnswer::Hits {
                messages: Vec::new(),
                truncated: false
            }
        );
    }

    #[test]
    fn a_search_counts_only_the_chats_it_was_given() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        filed(&worker, 4);
        let McpAnswer::Hits {
            messages,
            truncated,
        } = ask(
            &mut worker,
            McpQuery::Search {
                chats: vec![CHAT.into()],
                needle: "HELLO".into(),
                from: None,
                until: None,
                limit: 3,
                deadline: later(),
            },
        )
        else {
            panic!("hits");
        };
        assert!(truncated);
        assert_eq!(ids(&messages), ["m3", "m2", "m1"]);
        assert_eq!(
            ask(
                &mut worker,
                McpQuery::Search {
                    chats: vec!["5511900000009@s.whatsapp.net".into()],
                    needle: "hello".into(),
                    from: None,
                    until: None,
                    limit: 3,
                    deadline: later(),
                },
            ),
            McpAnswer::Hits {
                messages: Vec::new(),
                truncated: false
            }
        );
    }

    #[test]
    fn nothing_is_read_while_the_locks_are_unconfirmed() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        filed(&worker, 2);
        worker.privacy_ready = false;
        assert_eq!(
            ask(
                &mut worker,
                McpQuery::Page {
                    chat: CHAT.into(),
                    before: None,
                    limit: 10,
                    deadline: later(),
                },
            ),
            McpAnswer::NotReady
        );
    }

    /// A search the app no longer waits for is stopped and answers
    /// `TimedOut`; the worker then answers the next query as before.
    #[test]
    fn a_search_out_of_time_stops_and_the_next_query_is_answered() {
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        filed(&worker, 300);
        let search = |deadline| McpQuery::Search {
            chats: vec![CHAT.into()],
            needle: "hello".into(),
            from: None,
            until: None,
            limit: 100,
            deadline,
        };
        assert_eq!(
            ask(&mut worker, search(std::time::Instant::now())),
            McpAnswer::TimedOut
        );
        let McpAnswer::Hits {
            messages,
            truncated,
        } = ask(&mut worker, search(later()))
        else {
            panic!("hits");
        };
        assert_eq!((messages.len(), truncated), (100, true));
        let McpAnswer::Page { messages, .. } = ask(
            &mut worker,
            McpQuery::Page {
                chat: CHAT.into(),
                before: None,
                limit: 3,
                deadline: later(),
            },
        ) else {
            panic!("a page");
        };
        assert_eq!(ids(&messages), ["m297", "m298", "m299"]);
    }

    #[test]
    fn the_access_log_files_lists_and_clears() {
        let (worker, _events, _inbox, _wa) = receipt_tests::worker();
        worker.mcp_log_access(&Access {
            at: 2_000_000_000,
            client: "Test".into(),
            tool: "read_messages".into(),
            chat: Some(CHAT.into()),
            outcome: "ok".into(),
            items: 5,
        });
        let (reply, log) = std::sync::mpsc::channel();
        worker.mcp_read_log(false, &reply);
        assert_eq!(log.try_recv().unwrap().len(), 1);
        worker.mcp_read_log(true, &reply);
        assert!(log.try_recv().unwrap().is_empty());
    }
}
