//! What AI assistants read through `multizap mcp`: the access log, and the
//! search they run, limited to the chats the person shared.
//!
//! The log records which tool ran, when, for which client and chat, and how
//! it ended, never what was read, searched for or drafted. It lives in the
//! encrypted archive because it names chats, and goes with the account.

use std::time::Instant;

use super::{Archive, Result, SEARCH_COLUMNS, SEARCHED_TEXT, params, search_pattern};
use crate::model::Message;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS mcp_access (
    at INTEGER NOT NULL,
    client TEXT NOT NULL,
    tool TEXT NOT NULL,
    chat TEXT,
    outcome TEXT NOT NULL,
    items INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS mcp_access_at ON mcp_access (at);
";

/// How long the log keeps an entry, in seconds.
pub const ACCESS_KEPT: i64 = 30 * 24 * 60 * 60;
/// The most entries the log keeps per account.
pub const ACCESS_ROWS: i64 = 5_000;

/// How many of the newest rows the settings page shows.
pub const LOG_SHOWN: usize = 200;

/// How many SQLite virtual machine steps an assistant's search runs between
/// looks at its deadline: often enough to stop within a few milliseconds of
/// it, seldom enough to cost nothing measurable.
const SEARCH_STEPS: std::ffi::c_int = 1_000;

/// One tool call, as the log keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// Unix seconds.
    pub at: i64,
    /// The MCP client, as it named itself.
    pub client: String,
    /// The tool's name.
    pub tool: String,
    /// The chat it was about, by canonical id, if one.
    pub chat: Option<String>,
    /// `ok`, or the error's code.
    pub outcome: String,
    /// Messages or chats it returned.
    pub items: u32,
}

impl Archive {
    /// Files one tool call and lets go of entries past [`ACCESS_KEPT`] and
    /// [`ACCESS_ROWS`].
    pub fn log_access(&self, access: &Access) -> Result<()> {
        self.connection.execute(
            "INSERT INTO mcp_access (at, client, tool, chat, outcome, items)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                access.at,
                access.client,
                access.tool,
                access.chat,
                access.outcome,
                access.items
            ],
        )?;
        self.connection.execute(
            "DELETE FROM mcp_access WHERE at < ?1
             OR rowid NOT IN (SELECT rowid FROM mcp_access ORDER BY at DESC, rowid DESC LIMIT ?2)",
            params![access.at - ACCESS_KEPT, ACCESS_ROWS],
        )?;
        Ok(())
    }

    /// The newest `limit` entries still inside [`ACCESS_KEPT`] at Unix
    /// second `now`, newest first; older ones are let go first, so the
    /// period holds even for an account that logs nothing new.
    pub fn access_log(&self, limit: usize, now: i64) -> Result<Vec<Access>> {
        self.connection.execute(
            "DELETE FROM mcp_access WHERE at < ?1",
            params![now - ACCESS_KEPT],
        )?;
        let mut statement = self.connection.prepare(
            "SELECT at, client, tool, chat, outcome, items FROM mcp_access
             ORDER BY at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = statement.query_map(params![limit as i64], |row| {
            Ok(Access {
                at: row.get(0)?,
                client: row.get(1)?,
                tool: row.get(2)?,
                chat: row.get(3)?,
                outcome: row.get(4)?,
                items: row.get(5)?,
            })
        })?;
        rows.collect()
    }

    pub fn clear_access_log(&self) -> Result<()> {
        self.connection.execute("DELETE FROM mcp_access", [])?;
        Ok(())
    }

    /// A page of `chat` for an assistant, as [`Archive::messages`] reads it,
    /// but empty unless the chat is filed and not locked. The query itself
    /// decides, so a lock filed after the app allowed the read still keeps
    /// the chat's messages back.
    pub fn shared_messages(
        &self,
        chat: &str,
        before: Option<(i64, &str)>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        self.page(chat, before, limit, true)
    }

    /// The ids of `chat`'s messages sent at Unix second `timestamp`, where a
    /// page's cursor looks for the message it names.
    pub fn message_ids_at(&self, chat: &str, timestamp: i64) -> Result<Vec<String>> {
        let mut statement = self
            .connection
            .prepare("SELECT id FROM messages WHERE chat = ?1 AND timestamp = ?2")?;
        let rows = statement.query_map(params![chat, timestamp], |row| row.get(0))?;
        rows.collect()
    }

    /// Searches only `chats`, as the global search does otherwise, inside an
    /// optional Unix-second range (`from` inclusive, `until` exclusive),
    /// newest first. The chats go into the query, so the limit counts only
    /// hits an assistant may see; a locked chat is left out even if listed.
    ///
    /// SQLite stops the search once `deadline` passes, so it never holds the
    /// account's worker past it; that answers `None`. Stopping a read leaves
    /// the connection, and any batch open on it, as they were.
    pub fn search_shared_messages(
        &mut self,
        chats: &[String],
        needle: &str,
        from: Option<i64>,
        until: Option<i64>,
        limit: usize,
        deadline: Instant,
    ) -> Result<Option<Vec<Message>>> {
        if chats.is_empty() {
            return Ok(Some(Vec::new()));
        }
        self.connection
            .progress_handler(SEARCH_STEPS, Some(move || Instant::now() >= deadline))?;
        let found = self.search_shared(chats, needle, from, until, limit);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        match found {
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                Ok(None)
            }
            found => found.map(Some),
        }
    }

    fn search_shared(
        &self,
        chats: &[String],
        needle: &str,
        from: Option<i64>,
        until: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let sql = format!(
            "SELECT {SEARCH_COLUMNS}
             FROM messages
             WHERE chat IN (SELECT value FROM json_each(?1))
             AND chat NOT IN (SELECT id FROM chats WHERE locked = 1)
             AND timestamp >= ?2 AND timestamp < ?3
             AND json_valid(content)
             AND json_extract(content, '$.kind') != 'disappearing_timer'
             AND {SEARCHED_TEXT} LIKE ?4 ESCAPE '\\'
             ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
             LIMIT ?5"
        );
        let chats = serde_json::to_string(chats).expect("chat ids serialize");
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                chats,
                from.unwrap_or(i64::MIN),
                until.unwrap_or(i64::MAX),
                search_pattern(needle),
                limit as i64
            ],
            super::searched_message,
        )?;
        rows.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::message;
    use crate::model::Content;

    const SHARED: &str = "5511900000001@s.whatsapp.net";
    const OTHER: &str = "5511900000002@s.whatsapp.net";
    const LOCKED: &str = "5511900000003@s.whatsapp.net";

    /// A deadline no test reaches.
    fn later() -> Instant {
        Instant::now() + std::time::Duration::from_secs(600)
    }

    fn entry(at: i64, tool: &str) -> Access {
        Access {
            at,
            client: "Test client".into(),
            tool: tool.into(),
            chat: Some(SHARED.into()),
            outcome: "ok".into(),
            items: 3,
        }
    }

    #[test]
    fn the_log_keeps_thirty_days_newest_first_and_clears() {
        let archive = Archive::in_memory().unwrap();
        let now = 2_000_000_000;
        archive
            .log_access(&entry(now - ACCESS_KEPT - 1, "old"))
            .unwrap();
        archive
            .log_access(&entry(now - 10, "read_messages"))
            .unwrap();
        archive.log_access(&entry(now, "write_draft")).unwrap();
        let log = archive.access_log(10, now).unwrap();
        assert_eq!(
            log.iter()
                .map(|access| access.tool.as_str())
                .collect::<Vec<_>>(),
            ["write_draft", "read_messages"]
        );
        assert_eq!(log[0], entry(now, "write_draft"));
        assert_eq!(archive.access_log(1, now).unwrap().len(), 1);
        // The period holds on reading too, with nothing new logged.
        assert_eq!(
            archive.access_log(10, now + ACCESS_KEPT).unwrap(),
            [entry(now, "write_draft")]
        );
        archive.clear_access_log().unwrap();
        assert!(archive.access_log(10, now).unwrap().is_empty());

        // Unlinking clears the archive, the log with it.
        archive.log_access(&entry(now, "list_chats")).unwrap();
        archive.clear().unwrap();
        assert!(archive.access_log(10, now).unwrap().is_empty());
    }

    #[test]
    fn the_log_keeps_at_most_its_row_limit() {
        let archive = Archive::in_memory().unwrap();
        for at in 0..ACCESS_ROWS + 5 {
            archive
                .log_access(&entry(1_000 + at, "list_chats"))
                .unwrap();
        }
        let log = archive
            .access_log(ACCESS_ROWS as usize + 10, ACCESS_ROWS + 5)
            .unwrap();
        assert_eq!(log.len() as i64, ACCESS_ROWS);
        assert_eq!(log[0].at, 1_000 + ACCESS_ROWS + 4, "the newest stays");
    }

    #[test]
    fn the_log_has_no_column_for_content() {
        let archive = Archive::in_memory().unwrap();
        let columns: Vec<String> = archive
            .connection
            .prepare("PRAGMA table_info(mcp_access)")
            .unwrap()
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(
            columns,
            ["at", "client", "tool", "chat", "outcome", "items"]
        );
    }

    /// A page for an assistant is read only while the chat is filed and
    /// unlocked, decided in the query: a lock that lands after the app
    /// allowed the read keeps every message back, as does a chat not filed.
    #[test]
    fn a_shared_page_reads_nothing_of_a_locked_or_unfiled_chat() {
        let archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        for n in 0..3 {
            let row = message(SHARED, &format!("page-{n}"), 100 + n, false);
            archive.insert_message(&row, None).unwrap();
        }
        let unfiled = message(OTHER, "unfiled", 100, false);
        archive.insert_message(&unfiled, None).unwrap();
        archive
            .connection
            .execute("DELETE FROM chats WHERE id = ?1", params![OTHER])
            .unwrap();
        assert_eq!(archive.shared_messages(SHARED, None, 10).unwrap().len(), 3);
        assert_eq!(
            archive
                .shared_messages(SHARED, Some((102, "page-2")), 10)
                .unwrap()
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["page-0", "page-1"],
            "the cursor pages back as the window's page does"
        );
        assert!(archive.shared_messages(OTHER, None, 10).unwrap().is_empty());
        assert_eq!(archive.messages(OTHER, None, 10).unwrap().len(), 1);

        archive.set_locked(SHARED, true).unwrap();
        assert!(
            archive
                .shared_messages(SHARED, None, 10)
                .unwrap()
                .is_empty()
        );
        // The window's own page is not an assistant's and still reads it.
        assert_eq!(archive.messages(SHARED, None, 10).unwrap().len(), 3);
    }

    #[test]
    fn a_shared_search_sees_only_the_shared_unlocked_chats() {
        let mut archive = Archive::in_memory().unwrap();
        for chat in [SHARED, OTHER, LOCKED] {
            archive.ensure_chat(chat, "Fixture").unwrap();
        }
        archive.set_locked(LOCKED, true).unwrap();
        let mut timestamp = 100;
        for chat in [SHARED, OTHER, LOCKED] {
            for n in 0..3 {
                let mut row = message(chat, &format!("{chat}-{n}"), timestamp, false);
                row.content = Content::text(format!("Reunião número {n}"));
                archive.insert_message(&row, None).unwrap();
                timestamp += 10;
            }
        }
        let shared = vec![SHARED.to_owned(), LOCKED.to_owned()];
        let hits = archive
            .search_shared_messages(&shared, "reuniao", None, None, 50, later())
            .unwrap()
            .unwrap();
        assert_eq!(hits.len(), 3, "only the shared chat, never the locked one");
        assert!(hits.iter().all(|hit| hit.chat == SHARED));
        assert!(
            hits.windows(2)
                .all(|pair| pair[0].timestamp >= pair[1].timestamp),
            "newest first"
        );

        // The limit counts only what may be seen.
        let both = vec![SHARED.to_owned(), OTHER.to_owned()];
        let hits = archive
            .search_shared_messages(&both, "reuniao", None, None, 4, later())
            .unwrap()
            .unwrap();
        assert_eq!(hits.len(), 4);
        assert!(
            hits.iter()
                .all(|hit| hit.chat == OTHER || hit.chat == SHARED)
        );

        // A day range bounds it, from inclusive and until exclusive.
        let hits = archive
            .search_shared_messages(&both, "reuniao", Some(110), Some(140), 50, later())
            .unwrap()
            .unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.timestamp).collect::<Vec<_>>(),
            [130, 120, 110]
        );

        assert!(
            archive
                .search_shared_messages(&[], "reuniao", None, None, 50, later())
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }

    /// A search past its deadline is stopped inside SQLite and answers
    /// `None`. The connection carries on as before: the next search finds
    /// what it should, and a batch open around the stopped search keeps
    /// its writes and commits them.
    #[test]
    fn a_search_past_its_deadline_stops_and_the_archive_carries_on() {
        let mut archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        archive.begin_batch().unwrap();
        // Enough rows that the search runs many times `SEARCH_STEPS`
        // steps, so it is stopped mid-way, not before or after.
        for n in 0..300 {
            let mut row = message(SHARED, &format!("slow-{n}"), 100 + n, false);
            row.content = Content::text(format!("Reunião número {n}"));
            archive.insert_message(&row, None).unwrap();
        }
        let shared = vec![SHARED.to_owned()];
        let passed = Instant::now();
        assert_eq!(
            archive
                .search_shared_messages(&shared, "reuniao", None, None, 500, passed)
                .unwrap(),
            None,
            "stopped, not an error and not a partial answer"
        );
        archive.ensure_chat(OTHER, "Written after").unwrap();
        archive.end_batch().unwrap();
        assert_eq!(archive.count_messages_for_test().unwrap(), 300);
        assert!(archive.chat(OTHER).unwrap().is_some());
        let hits = archive
            .search_shared_messages(&shared, "reuniao", None, None, 500, later())
            .unwrap()
            .expect("in time");
        assert_eq!(hits.len(), 300, "the deadline went with the search");
        assert_eq!(archive.shared_messages(SHARED, None, 10).unwrap().len(), 10);
    }
}
