//! Who viewed our own status posts, kept beside them in the archive.
//!
//! WhatsApp tells a post's author who viewed it with a read receipt on
//! `status@broadcast` that names the viewer. Each person's first view of a
//! post is filed here for the post's 24 hours: deleting the post from
//! `statuses` (its time is up, it was revoked, the archive was cleared)
//! deletes its views with it. A view can arrive before its post, since the
//! receipts drained on reconnecting are handled before the messages they
//! name, so a view whose post is not filed yet waits for it, for 24 hours at
//! most.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use super::{Archive, Result};
use crate::model::{StatusUpdate, StatusViewer};

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS status_views (
    status TEXT NOT NULL,
    viewer TEXT NOT NULL,
    viewed_at INTEGER NOT NULL,
    PRIMARY KEY (status, viewer)
);
-- Learning a privacy id's number looks its views up by the viewer.
CREATE INDEX IF NOT EXISTS status_views_by_viewer ON status_views (viewer);
CREATE TRIGGER IF NOT EXISTS delete_status_views AFTER DELETE ON statuses BEGIN
    DELETE FROM status_views WHERE status = OLD.id;
END;
";

impl Archive {
    /// Files `viewer`'s view of status `status` at `at` (Unix seconds).
    /// Only a person's first view counts: a later receipt (a play after the
    /// read, or the same receipt again) never moves it. Returns whether the
    /// list of views changed.
    pub fn add_status_view(&self, status: &str, viewer: &str, at: i64) -> Result<bool> {
        let changed = self.connection.execute(
            "INSERT INTO status_views (status, viewer, viewed_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(status, viewer) DO UPDATE SET viewed_at = excluded.viewed_at
             WHERE excluded.viewed_at < status_views.viewed_at",
            params![status, viewer, at],
        )?;
        Ok(changed > 0)
    }

    /// Whether anyone filed under `viewer` has viewed one of our posts.
    pub fn has_status_views_from(&self, viewer: &str) -> Result<bool> {
        self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM status_views WHERE viewer = ?1)",
            params![viewer],
            |row| row.get(0),
        )
    }

    /// Gives each of our own posts in `statuses` its views, newest first.
    /// Someone else's post keeps none, whatever a stray receipt filed.
    pub(super) fn attach_status_views(&self, statuses: &mut [StatusUpdate]) -> Result<()> {
        if !statuses.iter().any(|status| status.from_me) {
            return Ok(());
        }
        let mut views: HashMap<String, Vec<StatusViewer>> = HashMap::new();
        let mut statement = self.connection.prepare(
            "SELECT v.status, v.viewer, v.viewed_at FROM status_views v
             JOIN statuses s ON s.id = v.status AND s.from_me = 1
             ORDER BY v.viewed_at DESC, v.rowid DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                StatusViewer {
                    id: row.get(1)?,
                    at: row.get(2)?,
                },
            ))
        })?;
        for row in rows {
            let (status, viewer) = row?;
            views.entry(status).or_default().push(viewer);
        }
        for status in statuses.iter_mut().filter(|status| status.from_me) {
            status.viewers = views.remove(&status.id).unwrap_or_default();
        }
        Ok(())
    }

    /// Forgets views whose post never arrived, once they are older than
    /// `before` (Unix seconds); a post's own views go with the post.
    pub(super) fn prune_status_views(&self, before: i64) -> Result<()> {
        self.connection.execute(
            "DELETE FROM status_views WHERE viewed_at < ?1
             AND NOT EXISTS (SELECT 1 FROM statuses s WHERE s.id = status_views.status)",
            params![before],
        )?;
        Ok(())
    }
}

/// Moves the views filed under a privacy id to the phone number it turned
/// out to be, keeping each post's earliest view by that person.
pub(super) fn move_viewer(connection: &Connection, lid: &str, phone: &str) -> Result<()> {
    connection.execute(
        "INSERT INTO status_views (status, viewer, viewed_at)
         SELECT status, ?2, viewed_at FROM status_views WHERE viewer = ?1
         ON CONFLICT(status, viewer) DO UPDATE SET
            viewed_at = MIN(status_views.viewed_at, excluded.viewed_at)",
        params![lid, phone],
    )?;
    connection.execute("DELETE FROM status_views WHERE viewer = ?1", params![lid])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Content;

    fn status(id: &str, sender: &str, from_me: bool, timestamp: i64) -> StatusUpdate {
        StatusUpdate {
            id: id.into(),
            sender: sender.into(),
            sender_name: None,
            timestamp,
            from_me,
            content: Content::text("Status fixture"),
            background: None,
            viewed: from_me,
            download_failed: false,
            viewers: Vec::new(),
        }
    }

    const ME: &str = "15550000000@s.whatsapp.net";
    const ADA: &str = "15550000001@s.whatsapp.net";
    const BOB: &str = "15550000002@s.whatsapp.net";

    /// Our post lists each viewer once, newest first, at their first view;
    /// someone else's post lists nobody.
    #[test]
    fn our_post_lists_each_viewer_once_newest_first() {
        let archive = Archive::in_memory().unwrap();
        let now = crate::util::now();
        archive
            .put_status(&status("mine", ME, true, now - 600))
            .unwrap();
        archive
            .put_status(&status("theirs", ADA, false, now - 600))
            .unwrap();
        assert!(archive.add_status_view("mine", ADA, now - 300).unwrap());
        assert!(archive.add_status_view("mine", BOB, now - 200).unwrap());
        // A play after the read, or the read again, keeps the first view.
        assert!(!archive.add_status_view("mine", ADA, now - 100).unwrap());
        assert!(!archive.add_status_view("mine", ADA, now - 300).unwrap());
        // An earlier time, from a receipt that arrived late, replaces it.
        assert!(archive.add_status_view("mine", ADA, now - 400).unwrap());
        archive.add_status_view("theirs", BOB, now - 100).unwrap();
        let statuses = archive.statuses().unwrap();
        let mine = statuses.iter().find(|status| status.id == "mine").unwrap();
        assert_eq!(
            mine.viewers,
            [
                StatusViewer {
                    id: BOB.into(),
                    at: now - 200
                },
                StatusViewer {
                    id: ADA.into(),
                    at: now - 400
                },
            ]
        );
        let theirs = statuses
            .iter()
            .find(|status| status.id == "theirs")
            .unwrap();
        assert!(theirs.viewers.is_empty());
        // One post read alone carries its views too.
        assert_eq!(archive.status("mine").unwrap().unwrap().viewers.len(), 2);
    }

    /// A view that arrives before its post waits for it; the views leave
    /// with the post, and a view whose post never came leaves after 24
    /// hours.
    #[test]
    fn views_live_and_die_with_their_post() {
        let archive = Archive::in_memory().unwrap();
        let now = crate::util::now();
        archive.add_status_view("early", ADA, now - 60).unwrap();
        archive.add_status_view("never", BOB, now - 60).unwrap();
        archive
            .put_status(&status("early", ME, true, now - 120))
            .unwrap();
        assert_eq!(archive.status("early").unwrap().unwrap().viewers.len(), 1);
        // A revoked post takes its views along.
        archive.remove_status("early").unwrap();
        archive
            .put_status(&status("early", ME, true, now - 120))
            .unwrap();
        assert!(archive.status("early").unwrap().unwrap().viewers.is_empty());
        // A post past its 24 hours takes its views along too.
        archive.add_status_view("early", ADA, now - 60).unwrap();
        archive.prune_statuses(now - 100).unwrap();
        assert!(!archive.has_status_views_from(ADA).unwrap());
        // A view whose post never arrived is kept for its own 24 hours.
        assert!(archive.has_status_views_from(BOB).unwrap());
        archive.prune_statuses(now - 30).unwrap();
        assert!(!archive.has_status_views_from(BOB).unwrap());
    }

    /// A view filed under a privacy id moves to the number once it is known,
    /// merged with the same person's view filed under the number.
    #[test]
    fn learning_a_number_moves_its_views() {
        let archive = Archive::in_memory().unwrap();
        let now = crate::util::now();
        archive
            .put_status(&status("one", ME, true, now - 600))
            .unwrap();
        archive
            .put_status(&status("two", ME, true, now - 500))
            .unwrap();
        archive.add_status_view("one", "42@lid", now - 300).unwrap();
        archive.add_status_view("two", "42@lid", now - 200).unwrap();
        archive.add_status_view("two", ADA, now - 250).unwrap();
        archive.put_lid("42", "15550000001").unwrap();
        assert!(!archive.has_status_views_from("42@lid").unwrap());
        let statuses = archive.statuses().unwrap();
        let viewers = |id: &str| {
            statuses
                .iter()
                .find(|status| status.id == id)
                .unwrap()
                .viewers
                .clone()
        };
        assert_eq!(
            viewers("one"),
            [StatusViewer {
                id: ADA.into(),
                at: now - 300
            }]
        );
        assert_eq!(
            viewers("two"),
            [StatusViewer {
                id: ADA.into(),
                at: now - 250
            }]
        );
    }

    /// Unlinking forgets the views with the rest of the archive.
    #[test]
    fn clearing_the_archive_forgets_views() {
        let archive = Archive::in_memory().unwrap();
        let now = crate::util::now();
        archive.add_status_view("orphan", ADA, now).unwrap();
        archive.clear().unwrap();
        assert!(!archive.has_status_views_from(ADA).unwrap());
    }
}
