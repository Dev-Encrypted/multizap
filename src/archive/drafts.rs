//! Per-chat composer drafts, so unsent text survives a restart.
//!
//! Drafts hold text the user typed and did not send, so they live in the
//! encrypted archive next to the messages they belong to and are dropped with
//! the chat. A draft an assistant wrote through `multizap mcp` carries a mark
//! (`assistant`, added by `MIGRATIONS`) while its text stays as written, so
//! its link is not previewed before the person has looked at it.

use super::{Archive, Result, params};

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS drafts (
    chat TEXT PRIMARY KEY,
    text TEXT NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0
);
";

/// One stored draft, read with its mark so the two never part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub chat: String,
    pub text: String,
    /// Still exactly as an assistant wrote it.
    pub assistant: bool,
}

impl Archive {
    /// Every stored draft with its mark, so the composer can restore them
    /// at startup.
    pub fn drafts(&self) -> Result<Vec<Draft>> {
        let mut statement = self
            .connection
            .prepare("SELECT chat, text, assistant <> 0 FROM drafts")?;
        let rows = statement.query_map([], |row| {
            Ok(Draft {
                chat: row.get(0)?,
                text: row.get(1)?,
                assistant: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Stores a draft for a chat. An empty or blank text clears the row
    /// instead, because a blank composer is not a draft. An assistant's mark
    /// stays only while the text is the same.
    pub fn set_draft(&self, chat: &str, text: &str, at: i64) -> Result<()> {
        if text.trim().is_empty() {
            return self.clear_draft(chat);
        }
        self.connection.execute(
            "INSERT INTO drafts (chat, text, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(chat) DO UPDATE SET
                text = excluded.text,
                updated_at = excluded.updated_at,
                assistant = CASE WHEN drafts.text = excluded.text
                    THEN drafts.assistant ELSE 0 END",
            params![chat, text, at],
        )?;
        Ok(())
    }

    /// Stores a draft an assistant wrote, text and mark in one statement:
    /// stored apart, a draft could rest in the archive without its mark and
    /// pass for the person's. An empty or blank text clears the row, as in
    /// [`Archive::set_draft`].
    pub fn set_assistant_draft(&self, chat: &str, text: &str, at: i64) -> Result<()> {
        if text.trim().is_empty() {
            return self.clear_draft(chat);
        }
        self.connection.execute(
            "INSERT INTO drafts (chat, text, updated_at, assistant) VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(chat) DO UPDATE SET
                text = excluded.text,
                updated_at = excluded.updated_at,
                assistant = 1",
            params![chat, text, at],
        )?;
        Ok(())
    }

    /// Takes the assistant's mark off the chat's draft: the person has looked
    /// at it.
    pub fn unmark_assistant_draft(&self, chat: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE drafts SET assistant = 0 WHERE chat = ?1",
            params![chat],
        )?;
        Ok(())
    }

    /// Drops the draft for a chat, for example once its text is sent.
    pub fn clear_draft(&self, chat: &str) -> Result<()> {
        self.connection
            .execute("DELETE FROM drafts WHERE chat = ?1", params![chat])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored drafts as chat and text, in chat order.
    fn texts(archive: &Archive) -> Vec<(String, String)> {
        let mut drafts: Vec<_> = archive
            .drafts()
            .unwrap()
            .into_iter()
            .map(|draft| (draft.chat, draft.text))
            .collect();
        drafts.sort();
        drafts
    }

    /// The drafts still marked as an assistant's, as chat and text.
    fn marked(archive: &Archive) -> Vec<(String, String)> {
        archive
            .drafts()
            .unwrap()
            .into_iter()
            .filter(|draft| draft.assistant)
            .map(|draft| (draft.chat, draft.text))
            .collect()
    }

    #[test]
    fn drafts_round_trip_survive_a_restart_and_clear() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.db");
        let key = [17; 32];
        {
            let archive = Archive::open_with_key(&path, &key).unwrap();
            archive.ensure_chat("1@s.whatsapp.net", "A").unwrap();
            archive.ensure_chat("2@s.whatsapp.net", "B").unwrap();
            archive.set_draft("1@s.whatsapp.net", "unsent", 10).unwrap();
            archive.set_draft("2@s.whatsapp.net", "other", 11).unwrap();
            // The same chat keeps one row, whatever the text.
            archive
                .set_draft("1@s.whatsapp.net", "unsent again", 12)
                .unwrap();
        }
        let archive = Archive::open_with_key(&path, &key).unwrap();
        assert_eq!(
            texts(&archive),
            vec![
                ("1@s.whatsapp.net".to_owned(), "unsent again".to_owned()),
                ("2@s.whatsapp.net".to_owned(), "other".to_owned()),
            ]
        );

        // A blank composer is not a draft.
        archive.set_draft("1@s.whatsapp.net", "   ", 13).unwrap();
        assert_eq!(
            texts(&archive),
            vec![("2@s.whatsapp.net".to_owned(), "other".to_owned())]
        );

        // Sending the text, or dropping the chat, drops the draft.
        archive.clear_draft("2@s.whatsapp.net").unwrap();
        assert!(archive.drafts().unwrap().is_empty());
        archive.set_draft("2@s.whatsapp.net", "again", 14).unwrap();
        archive.clear_chat("2@s.whatsapp.net").unwrap();
        assert!(archive.drafts().unwrap().is_empty());
    }

    /// An assistant's draft keeps its mark across a restart while its text
    /// stays as written, and loses it once the text changes or the person
    /// has looked at it.
    #[test]
    fn an_assistant_s_mark_lasts_while_the_text_does() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.db");
        let key = [23; 32];
        let chat = "1@s.whatsapp.net";
        let written = "Read https://example.com/fixture";
        {
            let archive = Archive::open_with_key(&path, &key).unwrap();
            archive.ensure_chat(chat, "A").unwrap();
            archive.set_assistant_draft(chat, written, 10).unwrap();
        }
        let archive = Archive::open_with_key(&path, &key).unwrap();
        let marked_now = vec![(chat.to_owned(), written.to_owned())];
        assert_eq!(marked(&archive), marked_now);
        // Stored again unchanged, as leaving the chat stores it.
        archive.set_draft(chat, written, 11).unwrap();
        assert_eq!(marked(&archive), marked_now);
        archive.unmark_assistant_draft(chat).unwrap();
        assert!(marked(&archive).is_empty());
        archive.set_assistant_draft(chat, written, 12).unwrap();
        archive.set_draft(chat, "Read it later", 13).unwrap();
        assert!(marked(&archive).is_empty(), "edited, it is the person's");
        archive
            .set_assistant_draft(chat, "Read it later", 14)
            .unwrap();
        archive.clear_draft(chat).unwrap();
        archive.set_draft(chat, "Read it later", 15).unwrap();
        assert!(marked(&archive).is_empty(), "a new draft starts unmarked");
        // A blank one is no draft, marked or not.
        archive.set_assistant_draft(chat, "  ", 16).unwrap();
        assert!(archive.drafts().unwrap().is_empty());
    }

    /// An assistant's draft goes in with its mark in one write, over the
    /// person's draft too: no read ever finds its text unmarked.
    #[test]
    fn an_assistant_s_draft_is_stored_with_its_mark() {
        let root = tempfile::tempdir().unwrap();
        let archive = Archive::open_with_key(&root.path().join("fixture.db"), &[31; 32]).unwrap();
        let chat = "1@s.whatsapp.net";
        let written = "Read https://example.com/fixture";
        archive.ensure_chat(chat, "A").unwrap();
        archive.set_assistant_draft(chat, written, 10).unwrap();
        assert_eq!(
            archive.drafts().unwrap(),
            [Draft {
                chat: chat.to_owned(),
                text: written.to_owned(),
                assistant: true,
            }]
        );
        archive.set_draft(chat, "typed by the person", 11).unwrap();
        archive.set_assistant_draft(chat, written, 12).unwrap();
        assert_eq!(marked(&archive), [(chat.to_owned(), written.to_owned())]);
        assert_eq!(texts(&archive), marked(&archive));
    }

    /// An archive made before the mark existed gains the column, its drafts
    /// unmarked.
    #[test]
    fn an_older_archive_gains_the_mark() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.db");
        let key = [29; 32];
        let chat = "1@s.whatsapp.net";
        {
            let archive = Archive::open_with_key(&path, &key).unwrap();
            archive.ensure_chat(chat, "A").unwrap();
            archive.set_draft(chat, "typed before", 10).unwrap();
            archive
                .connection
                .execute_batch("ALTER TABLE drafts DROP COLUMN assistant")
                .unwrap();
            let columns: Vec<String> = archive
                .connection
                .prepare("PRAGMA table_info(drafts)")
                .unwrap()
                .query_map([], |row| row.get(1))
                .unwrap()
                .collect::<Result<_>>()
                .unwrap();
            assert!(!columns.iter().any(|column| column == "assistant"));
        }
        let archive = Archive::open_with_key(&path, &key).unwrap();
        assert_eq!(
            texts(&archive),
            [(chat.to_owned(), "typed before".to_owned())]
        );
        assert!(marked(&archive).is_empty());
        archive.set_assistant_draft(chat, "written", 11).unwrap();
        assert_eq!(marked(&archive).len(), 1);
    }
}
