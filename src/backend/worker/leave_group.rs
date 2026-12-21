//! Leaving a group or channel: the phone is asked on a task of its own, and
//! its answer comes back as `Command::GroupLeft`.

use super::*;

impl Worker {
    /// Tells the phone we are leaving, then keeps the local history.
    ///
    /// A group goes through the group API and a channel through the newsletter
    /// API. Leaving does not delete anything here: the chat stays with its
    /// messages, and only stops accepting new ones.
    ///
    /// The request runs on a task of its own and its answer comes back as
    /// `Command::GroupLeft`: the library waits up to 75 seconds for the
    /// phone, and the account's other commands, its events and its link
    /// watch must not wait with it.
    pub(super) fn leave_group(&mut self, chat: ChatId, archive: bool) {
        let channel = chat.ends_with("@newsletter");
        if !channel && ChatKind::from_id(&chat) != ChatKind::Group {
            return;
        }
        // Asked again before the phone answered: one request is enough, and
        // the answer archives if either asked for it.
        if let Some(archiving) = self.leaving.get_mut(&chat) {
            *archiving |= archive;
            return;
        }
        // Leaving is a phone action. Without a connection nothing is changed
        // here, so a later reconnect does not leave a chat that still counts
        // us as a member.
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(if channel {
                crate::i18n::gettext(self.locale, "Could not leave the channel.").into_owned()
            } else {
                crate::i18n::gettext(self.locale, "Could not leave the group.").into_owned()
            }));
            self.emit_chat(&chat);
            return;
        };
        self.leaving.insert(chat.clone(), archive);
        let session = self.account_session;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let result = if channel {
                client
                    .newsletter()
                    .leave(&jid)
                    .await
                    .map_err(|error| error.to_string())
            } else {
                client
                    .groups()
                    .leave(jid)
                    .await
                    .map_err(|error| error.to_string())
            };
            let _ = commands.send(Command::GroupLeft {
                chat,
                session,
                result,
            });
        });
    }

    /// Applies the phone's answer to [`Worker::leave_group`]. An answer for an
    /// account that unlinked since is dropped: its archive is gone, and the
    /// next account's must not take it.
    pub(super) fn group_left(&mut self, chat: ChatId, session: u64, result: Result<(), String>) {
        if session != self.account_session {
            return;
        }
        let Some(archive) = self.leaving.remove(&chat) else {
            return;
        };
        let channel = chat.ends_with("@newsletter");
        if let Err(error) = result {
            if channel {
                log::warn!("could not leave channel: {error}");
            } else {
                log::warn!("could not leave group: {error}");
            }
            self.emit(Event::Error(if channel {
                crate::i18n::gettext(self.locale, "Could not leave the channel.").into_owned()
            } else {
                crate::i18n::gettext(self.locale, "Could not leave the group.").into_owned()
            }));
            // The chat goes back to what the archive says, which rolls back
            // the optimistic mark the interface made when the menu was used.
            self.emit_chat(&chat);
            return;
        }
        self.finish_leave(&chat, archive);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leaving is answered by a task of its own (`Command::GroupLeft`), so
    /// commands sent after it may run first. One choosing the archive state
    /// meanwhile wins over the archiving the leave asked for, as it did when
    /// the leave was waited for before it ran; the leave itself still lands.
    #[tokio::test]
    async fn an_archive_choice_made_while_leaving_wins_over_the_leave() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let group = "123-777@g.us";
        worker.archive.ensure_chat(group, "Weekend plans").unwrap();
        worker
            .archive
            .set_group_info(
                group,
                None,
                &[super::super::receipt_tests::PEER.to_owned()],
                false,
            )
            .unwrap();
        // What `leave_group` records once the request is on its way.
        worker.leaving.insert(group.to_owned(), true);
        worker
            .handle_command(Command::SetArchived(group.to_owned(), false))
            .await;
        let _: Vec<_> = events.try_iter().collect();
        let session = worker.account_session;
        worker
            .handle_command(Command::GroupLeft {
                chat: group.to_owned(),
                session,
                result: Ok(()),
            })
            .await;
        let chat = worker.archive.chat(group).unwrap().unwrap();
        assert!(
            chat.left && chat.read_only,
            "the leave the phone accepted lands"
        );
        assert!(worker.leaving.is_empty());
        assert!(
            !events
                .try_iter()
                .any(|event| matches!(event, Event::ArchiveFailed { archived: true, .. })),
            "the chat was not archived over the person's later choice"
        );
    }

    /// A leave answered after the account unlinked belongs to the account
    /// that went away: the next one's archive does not take it.
    #[tokio::test]
    async fn a_leave_answered_after_an_unlink_is_dropped() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let group = "123-778@g.us";
        worker.archive.ensure_chat(group, "Weekend plans").unwrap();
        worker.leaving.insert(group.to_owned(), false);
        let asked = worker.account_session;
        worker.account_session = worker.account_session.wrapping_add(1);
        worker
            .handle_command(Command::GroupLeft {
                chat: group.to_owned(),
                session: asked,
                result: Ok(()),
            })
            .await;
        assert!(!worker.archive.chat(group).unwrap().unwrap().left);
    }

    /// Asking to leave again before the phone answered sends nothing more,
    /// and the one answer archives if either request asked for it.
    #[tokio::test]
    async fn a_second_leave_waits_for_the_first_answer() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let group = "123-779@g.us";
        worker.leaving.insert(group.to_owned(), false);
        worker
            .handle_command(Command::LeaveGroup {
                chat: group.to_owned(),
                archive: true,
            })
            .await;
        assert_eq!(worker.leaving.get(group), Some(&true));
        assert_eq!(worker.leaving.len(), 1);
    }
}
