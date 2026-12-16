//! What AI assistants read through `multizap mcp`: the access log, and the
//! search they run, limited to the chats the person shared.
//!
//! The log records which tool ran, when, for which client and chat, and how
//! it ended, never what was read, searched for or drafted. It lives in the
//! encrypted archive because it names chats, and goes with the account.

use std::time::Instant;

use rusqlite::Connection;

use super::{Archive, Result, SEARCHED_TEXT, params, search_pattern};
use crate::model::Message;

/// A message's `quoted` column as an assistant may read it: a quote from
/// another chat (a private reply to a group's message) only while that chat
/// is filed and not locked, decided in the query that reads the message, so
/// a lock filed after the app allowed the read keeps the quote back too.
/// The app still decides whether that chat is shared (`mcp_quote_shared`).
/// A quote that is not valid JSON is never read anyway.
pub(super) const SHARED_QUOTE: &str = "CASE
    WHEN quoted IS NULL OR NOT json_valid(quoted) THEN NULL
    WHEN json_extract(quoted, '$.chat') IS NULL THEN quoted
    WHEN json_extract(quoted, '$.chat') = chat THEN quoted
    WHEN EXISTS (SELECT 1 FROM chats WHERE id = json_extract(quoted, '$.chat') AND locked = 0)
        THEN quoted
END";

/// The most ids [`Archive::message_ids_at`] reads for one second of one
/// chat. A cursor's message is matched by computing each id's reference, so
/// a second crowded past any real chat's must not make that unbounded; a
/// cursor past it is unknown, and the assistant reads again without it.
const IDS_AT_MOST: i64 = 1_000;

/// An assistant's search's deadline, set on the worker's connection for as
/// long as this lives: dropping it takes the deadline off again, whether
/// the search ended, failed or panicked, so it never stops a later query.
/// The window's search of the chat list stops the same way once the window
/// no longer wants it (`Archive::search_messages_unless`).
pub(super) struct Deadline<'a>(&'a mut Connection);

impl<'a> Deadline<'a> {
    fn set(connection: &'a mut Connection, deadline: Instant) -> Result<Self> {
        Self::when(connection, move || Instant::now() >= deadline)
    }

    /// Stops whatever runs on `connection` meanwhile once `stop` says so.
    pub(super) fn when(
        connection: &'a mut Connection,
        stop: impl FnMut() -> bool + Send + 'static,
    ) -> Result<Self> {
        connection.progress_handler(SEARCH_STEPS, Some(stop))?;
        Ok(Self(connection))
    }
}

impl std::ops::Deref for Deadline<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.0
    }
}

impl Drop for Deadline<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.progress_handler(0, None::<fn() -> bool>) {
            log::warn!("could not take an assistant's search deadline off the archive: {error}");
        }
    }
}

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

    /// Whether an assistant may read `chat` as the archive has it: filed and
    /// not locked.
    pub fn chat_shareable(&self, chat: &str) -> Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1 AND locked = 0)",
            params![chat],
            |row| row.get(0),
        )
    }

    /// The ids of `chat`'s messages sent at Unix second `timestamp`, where a
    /// page's cursor looks for the message it names: none unless the chat is
    /// filed and not locked, and at most `IDS_AT_MOST`, in the page's own
    /// order.
    pub fn message_ids_at(&self, chat: &str, timestamp: i64) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT id FROM messages
             WHERE chat = ?1 AND timestamp = ?2
             AND EXISTS (SELECT 1 FROM chats WHERE id = ?1 AND locked = 0)
             ORDER BY COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
             LIMIT ?3",
        )?;
        let rows = statement.query_map(params![chat, timestamp, IDS_AT_MOST], |row| row.get(0))?;
        rows.collect()
    }

    /// Searches only `chats`, as the global search does otherwise, inside an
    /// optional Unix-second range (`from` inclusive, `until` exclusive),
    /// newest first. The chats go into the query, so the limit counts only
    /// hits an assistant may see; a chat locked or not filed is left out
    /// even if listed, and a quote comes along as `SHARED_QUOTE` allows.
    /// A row matches only where the text the assistant reads holds the
    /// needle too (`mcp::search::read_text`), never only inside a number it
    /// does not read, and only such rows count towards the limit.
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
        let found = {
            let connection = Deadline::set(&mut self.connection, deadline)?;
            search_shared(&connection, chats, needle, from, until, limit)
        };
        match found {
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                Ok(None)
            }
            found => found.map(Some),
        }
    }
}

fn search_shared(
    connection: &Connection,
    chats: &[String],
    needle: &str,
    from: Option<i64>,
    until: Option<i64>,
    limit: usize,
) -> Result<Vec<Message>> {
    let (from, until) = (from.unwrap_or(i64::MIN), until.unwrap_or(i64::MAX));
    let sql = shared_search_sql(connection, chats, from, until)?;
    let chats = serde_json::to_string(chats).expect("chat ids serialize");
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        params![chats, from, until, search_pattern(needle), limit as i64],
        super::searched_message,
    )?;
    rows.collect()
}

/// The query [`search_shared`] runs for `chats` between `from` and
/// `until`: `?1` the chats as a JSON list, `?2` and `?3` the range, `?4`
/// the pattern and `?5` the limit.
///
/// One chat is read newest first through its `(chat, timestamp)` index,
/// which stops once the limit is met. Several are read through the index
/// while their rows in the range are few ([`through_index`]), else in one
/// pass over the table (`+chat` keeps SQLite off the index). The rows found
/// and their order are the same either way.
fn shared_search_sql(
    connection: &Connection,
    chats: &[String],
    from: i64,
    until: i64,
) -> Result<String> {
    let reach = if chats.len() == 1 {
        "chat = json_extract(?1, '$[0]')"
    } else if through_index(connection, chats, from, until)? {
        "chat IN (SELECT value FROM json_each(?1))"
    } else {
        "+chat IN (SELECT value FROM json_each(?1))"
    };
    let columns = shared_search_columns();
    // Both texts must match: the archive's own, so a hit is one its search
    // would find, and the one the assistant reads, so the `LIMIT`, which
    // keeps SQLite's sort to the rows kept, counts only hits it may see.
    Ok(format!(
        "SELECT {columns}
         FROM messages
         WHERE {reach}
         AND EXISTS (SELECT 1 FROM chats WHERE id = messages.chat AND locked = 0)
         AND timestamp >= ?2 AND timestamp < ?3
         AND json_valid(content)
         AND json_extract(content, '$.kind') != 'disappearing_timer'
         AND {SEARCHED_TEXT} LIKE ?4 ESCAPE '\\'
         AND {READ_TEXT}(content) LIKE ?4 ESCAPE '\\'
         ORDER BY timestamp DESC, COALESCE(history_order, 9223372036854775807) DESC, rowid DESC
         LIMIT ?5"
    ))
}

/// How many pages read in order cost about what one row looked up through
/// the `(chat, timestamp)` index does on the encrypted archive. Rows of
/// different chats share pages, so a search through the index reads and
/// decrypts a page again for each row of the chats it holds, while one pass
/// over the table reads each page once. `search_bench` measured about 3.5
/// on 100,000 messages in 40 chats; four leans towards the pass, whose cost
/// is bounded whatever the chats.
const PAGES_PER_LOOKUP: i64 = 4;

/// Whether `chats` have fewer rows between `from` and `until` than the
/// archive has pages over [`PAGES_PER_LOOKUP`], so reading them through the
/// index costs less than a pass over the table. The count reads the index
/// alone and stops at that threshold.
fn through_index(connection: &Connection, chats: &[String], from: i64, until: i64) -> Result<bool> {
    let pages: i64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let threshold = pages / PAGES_PER_LOOKUP;
    let rows: i64 = connection.query_row(
        "SELECT count(*) FROM (
             SELECT 1 FROM messages
             WHERE chat IN (SELECT value FROM json_each(?1))
             AND timestamp >= ?2 AND timestamp < ?3
             LIMIT ?4
         )",
        params![
            serde_json::to_string(chats).expect("chat ids serialize"),
            from,
            until,
            threshold
        ],
        |row| row.get(0),
    )?;
    Ok(rows < threshold)
}

/// `SEARCH_COLUMNS` with the quote read through `SHARED_QUOTE`, in the same
/// order, which `searched_message` reads them in. A test holds the two
/// lists together.
fn shared_search_columns() -> String {
    format!(
        "chat, id, sender, sender_name, from_me, timestamp, content, status, \
         {SHARED_QUOTE} AS quoted, reactions, edited, thumbnail, mentions, forwarded, \
         delivered_at, read_at, history_order"
    )
}

/// The SQL function that gives a message's content as an assistant reads
/// it, folded for searching (`mcp::search::read_text`).
const READ_TEXT: &str = "mcp_read_text";

/// Lets the archive's SQL call `READ_TEXT`. Content that does not read as
/// a message's matches nothing.
pub(super) fn register_read_text(connection: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    connection.create_scalar_function(
        READ_TEXT,
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let content = context
                .get_raw(0)
                .as_str_or_null()
                .map_err(|error| rusqlite::Error::UserFunctionError(error.into()))?;
            Ok(content
                .and_then(|content| serde_json::from_str::<crate::model::Content>(content).ok())
                .map(|content| crate::mcp::search::read_text(&content))
                .unwrap_or_default())
        },
    )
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

    /// A cursor looks for its message only in a chat filed and not locked,
    /// so one into a chat locked or gone meanwhile finds nothing, as one
    /// into a chat that never was.
    #[test]
    fn a_cursor_finds_nothing_in_a_locked_or_unfiled_chat() {
        let archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        for n in 0..3 {
            let row = message(SHARED, &format!("same-{n}"), 100, false);
            archive.insert_message(&row, None).unwrap();
        }
        let unfiled = message(OTHER, "unfiled", 100, false);
        archive.insert_message(&unfiled, None).unwrap();
        archive
            .connection
            .execute("DELETE FROM chats WHERE id = ?1", params![OTHER])
            .unwrap();
        assert!(archive.chat_shareable(SHARED).unwrap());
        assert_eq!(archive.message_ids_at(SHARED, 100).unwrap().len(), 3);
        assert!(!archive.chat_shareable(OTHER).unwrap());
        assert!(archive.message_ids_at(OTHER, 100).unwrap().is_empty());
        assert!(!archive.chat_shareable(LOCKED).unwrap(), "never filed");

        archive.set_locked(SHARED, true).unwrap();
        assert!(!archive.chat_shareable(SHARED).unwrap());
        assert!(archive.message_ids_at(SHARED, 100).unwrap().is_empty());
    }

    /// One second crowded with messages costs a cursor at most
    /// `IDS_AT_MOST` ids to look through.
    #[test]
    fn a_crowded_second_reads_at_most_its_cap_of_ids() {
        let archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        archive.begin_batch().unwrap();
        for n in 0..IDS_AT_MOST + 5 {
            let row = message(SHARED, &format!("crowd-{n}"), 100, false);
            archive.insert_message(&row, None).unwrap();
        }
        archive.end_batch().unwrap();
        let ids = archive.message_ids_at(SHARED, 100).unwrap();
        assert_eq!(ids.len() as i64, IDS_AT_MOST);
        assert_eq!(
            ids[0],
            format!("crowd-{}", IDS_AT_MOST + 4),
            "the page's order"
        );
    }

    /// A quote from another chat (a private reply to a group's message)
    /// comes along with a page or a hit only while that chat is filed and
    /// not locked, decided in the query that reads the message, so a lock
    /// filed after the app allowed the read keeps it back too. A quote of
    /// the same chat always comes along.
    #[test]
    fn a_quote_from_a_locked_or_unfiled_chat_stays_in_the_archive() {
        const GROUP: &str = "120363000000000001@g.us";
        let mut archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        archive.ensure_chat(GROUP, "Fixture group").unwrap();
        for (n, (id, source)) in [
            ("own", None),
            ("same", Some(SHARED)),
            ("group", Some(GROUP)),
            ("unfiled", Some("120363000000000009@g.us")),
        ]
        .into_iter()
        .enumerate()
        {
            let mut row = message(SHARED, id, 100 + n as i64, false);
            row.content = Content::text("about the plan");
            row.quoted = Some(crate::model::Quoted {
                chat: source.map(Into::into),
                id: "q1".into(),
                sender: OTHER.into(),
                sender_name: None,
                summary: "the plan".into(),
                labelled: None,
                mentions: Vec::new(),
            });
            archive.insert_message(&row, None).unwrap();
        }
        let quoting = |messages: Vec<Message>| {
            let mut ids: Vec<String> = messages
                .into_iter()
                .filter(|row| row.quoted.is_some())
                .map(|row| row.id)
                .collect();
            ids.sort();
            ids
        };
        let found = |archive: &mut Archive| {
            let shared = vec![SHARED.to_owned()];
            archive
                .search_shared_messages(&shared, "plan", None, None, 10, later())
                .unwrap()
                .unwrap()
        };
        let page = archive.shared_messages(SHARED, None, 10).unwrap();
        assert_eq!(quoting(page), ["group", "own", "same"]);
        assert_eq!(quoting(found(&mut archive)), ["group", "own", "same"]);

        archive.set_locked(GROUP, true).unwrap();
        let page = archive.shared_messages(SHARED, None, 10).unwrap();
        assert_eq!(page.len(), 4, "the messages themselves still come");
        assert_eq!(quoting(page), ["own", "same"]);
        assert_eq!(quoting(found(&mut archive)), ["own", "same"]);
        // The window's own page is not an assistant's and keeps them all.
        let window = archive.messages(SHARED, None, 10).unwrap();
        assert_eq!(quoting(window).len(), 4);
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

    /// A message whose chat is not filed is no hit, even with the chat
    /// listed: the search reads only chats filed and not locked.
    #[test]
    fn a_shared_search_leaves_out_a_chat_not_filed() {
        let mut archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        for (chat, id) in [(SHARED, "filed"), (OTHER, "orphan")] {
            let mut row = message(chat, id, 100, false);
            row.content = Content::text("Reunião amanhã");
            archive.insert_message(&row, None).unwrap();
        }
        archive
            .connection
            .execute("DELETE FROM chats WHERE id = ?1", params![OTHER])
            .unwrap();
        let listed = vec![SHARED.to_owned(), OTHER.to_owned()];
        let hits = archive
            .search_shared_messages(&listed, "reuniao", None, None, 50, later())
            .unwrap()
            .unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>(),
            ["filed"]
        );
    }

    /// An assistant reads a mention as the person's name, never the number
    /// stored behind it, so the mention's digits find nothing; the limit
    /// fills with hits the assistant can see, a number someone typed
    /// included.
    #[test]
    fn a_mention_s_digits_are_no_hit_and_the_limit_fills_with_others() {
        let mut archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        for (id, at) in [("typed-1", 100), ("typed-2", 110)] {
            let mut row = message(SHARED, id, at, false);
            row.content = Content::text("ligue para 5511988887777");
            archive.insert_message(&row, None).unwrap();
        }
        let mut mention = message(SHARED, "mention", 120, false);
        mention.content = Content::text("fala com @5511988887777 amanhã");
        mention.mentions = vec![crate::model::MentionRef {
            user: "5511988887777".into(),
            id: "5511988887777@s.whatsapp.net".into(),
        }];
        archive.insert_message(&mention, None).unwrap();
        let shared = vec![SHARED.to_owned()];
        let search = |archive: &mut Archive, needle: &str, limit| {
            archive
                .search_shared_messages(&shared, needle, None, None, limit, later())
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|hit| hit.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            search(&mut archive, "88887777", 2),
            ["typed-2", "typed-1"],
            "the newer mention is passed over, and the limit still fills"
        );
        assert!(search(&mut archive, "@5511988887777", 5).is_empty());
        assert_eq!(search(&mut archive, "amanha", 5), ["mention"]);
    }

    /// Rows that match only a number the assistant does not read never
    /// reach the query's `LIMIT`, however many and however new: the hit
    /// behind them still comes, and the limit counts it alone.
    #[test]
    fn numbers_an_assistant_does_not_read_take_no_place_in_the_limit() {
        let mut archive = Archive::in_memory().unwrap();
        archive.ensure_chat(SHARED, "Fixture").unwrap();
        let mut typed = message(SHARED, "typed", 100, false);
        typed.content = Content::text("ligue para 5511988887777");
        archive.insert_message(&typed, None).unwrap();
        for n in 0..20 {
            let mut row = message(SHARED, &format!("mention-{n}"), 200 + n, false);
            row.content = Content::text("fala com @5511988887777");
            archive.insert_message(&row, None).unwrap();
            let mut card = message(SHARED, &format!("card-{n}"), 300 + n, false);
            card.content = Content::Contact {
                display_name: "+55 11 98888-7777".into(),
                vcard: String::new(),
            };
            archive.insert_message(&card, None).unwrap();
        }
        let shared = vec![SHARED.to_owned()];
        let hits = archive
            .search_shared_messages(&shared, "98888", None, None, 2, later())
            .unwrap()
            .unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>(),
            ["typed"]
        );
    }

    /// The plan [`search_shared`] runs for `chats`, as `EXPLAIN QUERY PLAN`
    /// gives it, one step after another.
    fn search_plan(
        archive: &Archive,
        chats: &[String],
        from: Option<i64>,
        until: Option<i64>,
    ) -> String {
        let (from, until) = (from.unwrap_or(i64::MIN), until.unwrap_or(i64::MAX));
        let sql = shared_search_sql(&archive.connection, chats, from, until).unwrap();
        let listed = serde_json::to_string(chats).unwrap();
        let mut statement = archive
            .connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        statement
            .query_map(params![listed, from, until, "%x%", 10], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// One chat is read newest first through its index, which stops once
    /// the limit is met; a few chats are read through the index too; most of
    /// the archive in one pass over the table, since through the index each
    /// page would be read and decrypted again for every row it holds of the
    /// chats (`search_bench`: 3.5 times longer for 40 chats).
    #[test]
    fn a_search_reads_few_chats_through_the_index_and_many_in_one_pass() {
        use crate::archive::search_bench::{fill, synthetic_chat};
        let archive = Archive::in_memory().unwrap();
        fill(&archive, 0, 4_000, 40);
        let chats = |indexes: &[usize]| -> Vec<String> {
            indexes.iter().map(|&index| synthetic_chat(index)).collect()
        };
        let one = search_plan(&archive, &chats(&[1]), None, None);
        assert!(one.contains("USING INDEX messages_by_time"), "{one}");
        assert!(!one.contains("TEMP B-TREE FOR ORDER BY"), "{one}");
        let few = search_plan(&archive, &chats(&[1, 2, 3]), None, None);
        assert!(few.contains("USING INDEX messages_by_time"), "{few}");
        let every = chats(&(0..40).collect::<Vec<_>>());
        let all = search_plan(&archive, &every, None, None);
        assert!(all.contains("SCAN messages"), "{all}");
        assert!(!all.contains("messages_by_time"), "{all}");
        // A hundred messages of every chat are few rows: the index again.
        let day = search_plan(
            &archive,
            &every,
            Some(1_700_000_000),
            Some(1_700_000_000 + 7 * 100),
        );
        assert!(day.contains("USING INDEX messages_by_time"), "{day}");
    }

    /// The assistant's search reads the same columns as the archive's, in
    /// the same order, with only the quote read through `SHARED_QUOTE`.
    #[test]
    fn the_shared_columns_are_the_search_columns_with_the_quote_kept_back() {
        let columns = shared_search_columns();
        assert!(columns.contains(SHARED_QUOTE));
        assert_eq!(
            columns.replace(&format!("{SHARED_QUOTE} AS quoted"), "quoted"),
            crate::archive::SEARCH_COLUMNS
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

    /// The deadline comes off the connection however a search ends, a
    /// panic midway included, so it never stops a later query.
    #[test]
    fn a_search_deadline_comes_off_even_after_a_panic() {
        let mut archive = Archive::in_memory().unwrap();
        let passed = Instant::now();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _deadline = Deadline::set(&mut archive.connection, passed).unwrap();
            panic!("a search that panics midway");
        }));
        assert!(panicked.is_err());
        let counted: i64 = archive
            .connection
            .query_row(
                "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 100000)
                 SELECT count(*) FROM n",
                [],
                |row| row.get(0),
            )
            .expect("no deadline left behind to stop it");
        assert_eq!(counted, 100_000);
    }
}
