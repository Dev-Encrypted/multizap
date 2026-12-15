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

    /// `message` as an assistant's answer is built from it: without the
    /// stored preview and the delivery times, which `mcp_message` never
    /// reads.
    fn as_answered(mut message: Message) -> Message {
        message.thumbnail = None;
        message.delivered_at = None;
        message.read_at = None;
        message
    }

    /// What an assistant reads of a message is what the window reads of it,
    /// as `as_answered` keeps it, with a quote from another chat only while
    /// that chat is filed and not locked. On a varied archive (photos and
    /// videos with stored previews, documents, replies from the same chat
    /// and from others, mentions, edits, cards, messages deleted for
    /// everyone, reactions, accents), every search and page answers the
    /// messages the window's own reads give, in their order, with the same
    /// `truncated` and `complete`.
    #[test]
    fn an_assistant_reads_what_the_window_reads() {
        use crate::archive::search_bench::{fill, synthetic_chat, synthetic_message};
        const CHATS: usize = 40;
        const MESSAGES: usize = 2_000;
        let (mut worker, _events, _inbox, _wa) = receipt_tests::worker();
        fill(&worker.archive, 0, MESSAGES, CHATS);
        // Chat 1 quotes chat 5, locked, and chat 3 quotes chat 7, whose
        // messages stay with no chat filed for them.
        worker.archive.set_locked(&synthetic_chat(5), true).unwrap();
        worker.archive.execute_for_tests(&format!(
            "DELETE FROM chats WHERE id = '{}'",
            synthetic_chat(7)
        ));
        let (gone, _) = synthetic_message(41, CHATS);
        assert!(worker.archive.delete_message(&gone.chat, &gone.id).unwrap());
        for n in [81, 82, 121] {
            let (row, _) = synthetic_message(n, CHATS);
            for (who, emoji) in [("1202666000001@s.whatsapp.net", "👍"), ("me", "❤️")] {
                worker
                    .archive
                    .set_reaction(&row.chat, &row.id, who, who == "me", emoji)
                    .unwrap();
            }
        }
        let filed = |worker: &Worker, chat: &str| -> bool {
            worker
                .archive
                .chat(chat)
                .unwrap()
                .is_some_and(|chat| !chat.locked)
        };
        // The window's copy of a message, as the assistant's answer has it.
        let expected = |worker: &Worker, chat: &str, id: &str| {
            let mut row = worker.archive.message(chat, id).unwrap().unwrap();
            if row
                .quoted
                .as_ref()
                .and_then(|quoted| quoted.chat.as_deref())
                .is_some_and(|source| source != chat && !filed(worker, source))
            {
                row.quoted = None;
            }
            worker.polish(&mut row);
            as_answered(row)
        };
        let mut kept_back = 0;
        let mut previews = 0;

        // Searches of one chat, of three, of eight (the locked and the
        // unfiled among them) and of all forty, which the archive reads
        // through the index or in one pass over the table as their rows
        // decide, with the window's search of each chat as the reference.
        // Chat 2 quotes chat 6, which is filed and not locked: whether it is
        // shared is the app's to decide, so the quote comes.
        let day = (7 * MESSAGES / 3) as i64;
        for shared in [
            vec![1],
            vec![1, 2, 3],
            (0..8).collect(),
            (0..CHATS).collect(),
        ] {
            let shared: Vec<String> = shared.into_iter().map(synthetic_chat).collect::<Vec<_>>();
            for needle in [
                "mensagem",
                "REUNIAO",
                "xilofone",
                "orcamento",
                "sábado",
                "98888",
                "@5511",
                "citada",
            ] {
                for limit in [1, 7, 50, 1_000] {
                    for (from, until) in [
                        (None, None),
                        (Some(1_700_000_000 + day), Some(1_700_000_000 + 2 * day)),
                    ] {
                        let McpAnswer::Hits {
                            messages,
                            truncated,
                        } = ask(
                            &mut worker,
                            McpQuery::Search {
                                chats: shared.clone(),
                                needle: needle.into(),
                                from,
                                until,
                                limit,
                                deadline: later(),
                            },
                        )
                        else {
                            panic!("hits");
                        };
                        let key = crate::mcp::search::key(needle);
                        let mut window: Vec<Message> = shared
                            .iter()
                            .filter(|chat| filed(&worker, chat))
                            .flat_map(|chat| {
                                worker
                                    .archive
                                    .search_chat_messages(chat, needle, from, until, 100_000)
                                    .unwrap()
                            })
                            .filter(|row| {
                                crate::mcp::search::read_text(&row.content).contains(&key)
                            })
                            .collect();
                        // Every synthetic message has a second of its own.
                        window.sort_by_key(|row| std::cmp::Reverse(row.timestamp));
                        assert_eq!(truncated, window.len() > limit, "{needle} {limit} {from:?}");
                        window.truncate(limit);
                        assert_eq!(ids(&messages), ids(&window), "{needle} {limit} {from:?}");
                        for message in messages {
                            let reference = expected(&worker, &message.chat, &message.id);
                            let stored = worker
                                .archive
                                .message(&message.chat, &message.id)
                                .unwrap()
                                .unwrap();
                            kept_back +=
                                usize::from(reference.quoted.is_none() && stored.quoted.is_some());
                            previews += usize::from(stored.thumbnail.is_some());
                            assert_eq!(as_answered(message), reference);
                        }
                    }
                }
            }
        }

        // Pages: the first eight chats, the locked and the unfiled among
        // them, paged back to their start with the assistant's cursor,
        // beside the window's own pages.
        for chat in (0..8).map(synthetic_chat) {
            let chat = &chat;
            let page = |before| McpQuery::Page {
                chat: chat.clone(),
                before,
                limit: 30,
                deadline: later(),
            };
            if !filed(&worker, chat) {
                assert_eq!(ask(&mut worker, page(None)), McpAnswer::NoChat);
                continue;
            }
            let mut cursor: Option<Message> = None;
            loop {
                let McpAnswer::Page { messages, complete } =
                    ask(&mut worker, page(cursor.as_ref().map(before)))
                else {
                    panic!("a page");
                };
                let mut window = worker
                    .archive
                    .messages(
                        chat,
                        cursor.as_ref().map(|row| (row.timestamp, row.id.as_str())),
                        31,
                    )
                    .unwrap();
                assert_eq!(complete, window.len() <= 30);
                if !complete {
                    window.remove(0);
                }
                assert_eq!(ids(&messages), ids(&window));
                for message in &messages {
                    let reference = expected(&worker, chat, &message.id);
                    assert_eq!(as_answered(message.clone()), reference);
                }
                if complete {
                    break;
                }
                cursor = messages.into_iter().next();
            }
        }
        assert!(kept_back > 0, "the sample holds quotes kept back");
        assert!(previews > 0, "the sample's hits hold stored previews");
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
