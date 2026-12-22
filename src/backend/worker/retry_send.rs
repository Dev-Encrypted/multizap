//! Sending again, by the person's click, a message of ours that did not go
//! out. Nothing here runs on its own.

use super::*;

impl Worker {
    /// Sends a message that reads "Not sent" again as it was stored, under
    /// its own id: if WhatsApp did get it the first time (MultiZap quit, or
    /// the link dropped, before the answer), whoever has it sees no second
    /// copy. A click that comes late, on a message already going out again
    /// or known to have arrived, changes nothing.
    pub(super) fn retry_send(&mut self, chat: ChatId, id: String) {
        let row = match self.archive.message(&chat, &id) {
            Ok(Some(row)) if row.can_retry() => row,
            Ok(_) => return,
            Err(error) => {
                log::warn!("could not read a message to send again: {error}");
                self.emit(Event::Error(self.not_stored_text()));
                return;
            }
        };
        let (Some(client), Some(jid)) = (self.connected_client(), Self::jid_of(&chat)) else {
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "Not connected to WhatsApp").into_owned(),
            ));
            return;
        };
        let writable = if matches!(row.content, Content::Text { .. }) {
            self.text_writable(&chat)
        } else {
            self.destination_writable(&chat)
        };
        if !writable {
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "This conversation is read-only in MultiZap")
                    .into_owned(),
            ));
            return;
        }
        let stored = match self.archive.raw(&chat, &id) {
            Ok(raw) => raw,
            Err(error) => {
                // It may be there all the same, for a later click.
                log::warn!("could not read a message to send again: {error}");
                self.emit(Event::Error(self.not_stored_text()));
                return;
            }
        };
        let Some(mut message) = stored.and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
        else {
            self.emit(Event::Error(
                crate::i18n::gettext(
                    self.locale,
                    "This message can no longer be sent again. Write it again instead.",
                )
                .into_owned(),
            ));
            return;
        };
        let timer = if chat.ends_with("@newsletter") {
            None
        } else {
            self.ephemeral_expiration(&chat)
        };
        let expiration = retime(&mut message, timer);
        let raw = attachment_archive_raw(&message);
        match self
            .archive
            .retry_unsent(&chat, &id, &raw, crate::util::now())
        {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                log::warn!("could not mark a message as going out again: {error}");
                self.emit(Event::Error(self.not_stored_text()));
                return;
            }
        }
        self.awaiting_ack
            .insert(id.clone(), AwaitingAck::Message(chat.clone()));
        self.emit_message(&chat, &id);
        self.emit_chat(&chat);
        tokio::spawn(send_outgoing(
            client,
            self.commands.clone(),
            self.sending.start(),
            chat,
            jid,
            id,
            message,
            expiration,
            None,
        ));
    }
}

/// Gives a stored message the disappearing timer its chat has now, which may
/// have changed, or gone, since the message was written.
fn retime(message: &mut wa::Message, timer: Option<u32>) -> Option<u32> {
    if timer.is_none_or(|timer| timer == 0)
        && let Some(mut context) = context_of(message).cloned()
        && context.expiration.is_some()
    {
        context.expiration = None;
        context.ephemeral_setting_timestamp = None;
        message.set_context_info(context);
    }
    apply_ephemeral_expiration(message, timer)
}

#[cfg(test)]
mod tests {
    use super::super::receipt_tests::{PEER, own_message, worker};
    use super::*;

    const ID: &str = "3EB0AAAAAAAAAAAAAAAAAA";

    fn failed(id: &str) -> Message {
        Message {
            status: Delivery::Failed,
            ..own_message(id, 100)
        }
    }

    fn status(worker: &Worker, id: &str) -> Delivery {
        worker.archive.message(PEER, id).unwrap().unwrap().status
    }

    fn errors(events: &std::sync::mpsc::Receiver<Event>) -> usize {
        events
            .try_iter()
            .filter(|event| matches!(event, Event::Error(_)))
            .count()
    }

    /// Without a connection the message stays "Not sent" and the person is
    /// told, so the same click works once the link is back.
    #[tokio::test]
    async fn retrying_offline_says_so_and_leaves_the_message_unsent() {
        let (mut worker, events, _inbox, _wa) = worker();
        worker.privacy_ready = true;
        worker.archive.ensure_chat(PEER, "Fixture").unwrap();
        let raw = wa::Message::text("hi").encode_to_vec();
        worker
            .archive
            .insert_message(&failed(ID), Some(&raw))
            .unwrap();
        let _ = errors(&events);
        worker
            .handle_command(Command::RetrySend {
                chat: PEER.into(),
                id: ID.into(),
            })
            .await;
        assert_eq!(errors(&events), 1);
        assert_eq!(status(&worker, ID), Delivery::Failed);
        assert!(worker.awaiting_ack.is_empty());
        assert!(!worker.sending.busy());
    }

    /// The answer to a send counts it as going out until the message says how
    /// it ended, so a quit that waits for it never misses a failure.
    #[tokio::test]
    async fn a_failed_send_is_told_before_it_stops_counting() {
        let (mut worker, events, _inbox, _wa) = worker();
        worker.archive.ensure_chat(PEER, "Fixture").unwrap();
        let row = Message {
            status: Delivery::Pending,
            ..own_message(ID, 100)
        };
        worker.archive.insert_message(&row, None).unwrap();
        let _ = errors(&events);
        let under_way = worker.sending.start();
        assert!(worker.sending.busy());
        worker
            .handle_command(Command::UnderWay {
                command: Box::new(Command::Sent {
                    chat: PEER.into(),
                    id: ID.into(),
                    error: Some("socket closed".into()),
                }),
                under_way,
            })
            .await;
        assert!(!worker.sending.busy());
        assert_eq!(status(&worker, ID), Delivery::Failed);
        assert_eq!(errors(&events), 1);
    }

    /// A late or repeated click, and a message the phone failed to send, are
    /// left alone without a word.
    #[tokio::test]
    async fn only_a_message_not_sent_from_here_is_retried() {
        let (mut worker, events, _inbox, _wa) = worker();
        worker.privacy_ready = true;
        worker.archive.ensure_chat(PEER, "Fixture").unwrap();
        for (id, status) in [
            ("3EB0000000000000000001", Delivery::Pending),
            ("3EB0000000000000000002", Delivery::Sent),
            ("3EB0000000000000000003", Delivery::Read),
            ("3A00000000000000000004", Delivery::Failed),
        ] {
            let row = Message {
                status,
                ..own_message(id, 100)
            };
            worker.archive.insert_message(&row, None).unwrap();
            let _ = errors(&events);
            worker.retry_send(PEER.into(), id.into());
            assert_eq!(errors(&events), 0, "{id}");
            assert_eq!(self::status(&worker, id), status, "{id}");
        }
        worker.retry_send(PEER.into(), "3EB0FFFFFFFFFFFFFFFFFF".into());
        assert_eq!(errors(&events), 0, "a message not stored here");
    }

    /// The timer is the chat's own now: a new one replaces the old, and one
    /// turned off leaves nothing behind.
    #[test]
    fn a_retried_message_takes_the_timer_its_chat_has_now() {
        let mut message = outgoing_text("hi".into(), None, &[]);
        assert_eq!(retime(&mut message, Some(86_400)), Some(86_400));
        assert_eq!(context_of(&message).unwrap().expiration, Some(86_400));
        assert_eq!(retime(&mut message, Some(604_800)), Some(604_800));
        assert_eq!(context_of(&message).unwrap().expiration, Some(604_800));
        assert_eq!(retime(&mut message, None), None);
        assert_eq!(
            context_of(&message).and_then(|context| context.expiration),
            None
        );
    }
}
