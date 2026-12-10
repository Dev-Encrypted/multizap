//! Posting in channels (newsletters) we own or administer.
//!
//! A channel takes posts only from its owner and its admins; the server
//! refuses anyone else. The list of followed channels read after connecting
//! names our role in each (WhatsApp Web's `viewer_metadata.role`). It is filed
//! as `chats.channel_admin` and read through `Chat::can_publish`, by the
//! composer and by the send boundary alike, so the two cannot disagree.
//!
//! MultiZap posts text there and nothing else: the post goes out through the
//! ordinary text path, which whatsapp-rust sends to a channel in plain text
//! (channels are not end-to-end encrypted), without a quote, mentions or a
//! disappearing timer. A channel answers with the server's ack, never with
//! receipts, so a post stays at one tick; a refusing ack fails it.

use super::*;
use whatsapp_rust::features::{NewsletterMetadata, NewsletterRole};

/// Whether a role lets us post: a channel's owner and its admins may.
fn posts(role: Option<&NewsletterRole>) -> bool {
    matches!(role, Some(NewsletterRole::Owner | NewsletterRole::Admin))
}

/// Each listed channel and whether we may post in it.
pub(super) fn roles_of(list: &[NewsletterMetadata]) -> Vec<(ChatId, bool)> {
    list.iter()
        .map(|channel| (channel.jid.to_string(), posts(channel.role.as_ref())))
        .collect()
}

impl Worker {
    /// Files our role in each followed channel from the list numbered
    /// `generation`. A channel the list leaves out is no longer followed, and
    /// no longer takes our posts either. Channels without a chat stay out.
    pub(super) fn channel_roles_listed(&mut self, generation: u64, roles: Vec<(ChatId, bool)>) {
        if generation != self.channel_list_generation {
            return;
        }
        let mut changed = Vec::new();
        for (chat, admin) in &roles {
            match self.archive.set_channel_admin(chat, *admin) {
                Ok(true) => changed.push(chat.clone()),
                Ok(false) => {}
                Err(error) => log::warn!("could not store a channel role: {error}"),
            }
        }
        let listed: HashSet<&str> = roles.iter().map(|(chat, _)| chat.as_str()).collect();
        for chat in self.archive.channel_admins().unwrap_or_default() {
            if !listed.contains(chat.as_str())
                && self
                    .archive
                    .set_channel_admin(&chat, false)
                    .unwrap_or(false)
            {
                changed.push(chat);
            }
        }
        for chat in changed {
            self.emit_chat(&chat);
        }
    }

    /// Refuses an edit or a deletion for everyone in a channel. Those take
    /// the channel's own protocol, which MultiZap does not speak, and the
    /// window offers neither there. Returns whether `command` was refused.
    pub(super) fn refuse_beyond_channel_text(&self, command: &Command) -> bool {
        let (Command::EditText { chat, id, .. } | Command::Revoke { chat, id }) = command else {
            return false;
        };
        if !chat.ends_with("@newsletter") {
            return false;
        }
        self.emit(Event::Error(
            crate::i18n::gettext(self.locale, "This conversation is read-only in MultiZap")
                .into_owned(),
        ));
        // Whatever the window already changed goes back to the stored row.
        self.emit_message(chat, id);
        true
    }

    /// The server refused one of our channel posts: we no longer run the
    /// channel, or it would not take the post. The send itself completed, so
    /// this ack is the only word of it.
    pub(super) fn channel_post_refused(&mut self, chat: &str, id: &str) {
        self.awaiting_ack.remove(id);
        if let Err(error) = self
            .archive
            .set_status(chat, id, Delivery::Failed, crate::util::now())
        {
            log::warn!("could not mark a refused channel post: {error}");
        }
        self.emit_message(chat, id);
        self.emit_chat(chat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::features::{NewsletterState, NewsletterVerification};

    const CHANNEL: &str = "120363000000000001@newsletter";
    const FOLLOWED: &str = "120363000000000002@newsletter";

    fn listed(jid: &str, role: Option<NewsletterRole>) -> NewsletterMetadata {
        NewsletterMetadata::builder()
            .jid(jid.parse().unwrap())
            .name("Fixture".into())
            .subscriber_count(0)
            .verification(NewsletterVerification::Unverified)
            .state(NewsletterState::Active)
            .maybe_role(role)
            .build()
    }

    /// A worker with two channels on file: one we run, one we follow.
    fn with_channels() -> (Worker, std::sync::mpsc::Receiver<Event>) {
        let (worker, events, _, _) = super::super::receipt_tests::worker();
        for id in [CHANNEL, FOLLOWED] {
            worker.archive.ensure_chat(id, "Fixture").unwrap();
        }
        worker.archive.set_channel_admin(CHANNEL, true).unwrap();
        (worker, events)
    }

    fn admin(worker: &Worker, id: &str) -> bool {
        worker.archive.chat(id).unwrap().unwrap().channel_admin
    }

    #[test]
    fn only_owners_and_admins_post() {
        assert!(posts(Some(&NewsletterRole::Owner)));
        assert!(posts(Some(&NewsletterRole::Admin)));
        assert!(!posts(Some(&NewsletterRole::Subscriber)));
        assert!(!posts(Some(&NewsletterRole::Guest)));
        assert!(!posts(None), "an unsaid role posts nothing");
        assert_eq!(
            roles_of(&[
                listed(CHANNEL, Some(NewsletterRole::Owner)),
                listed(FOLLOWED, Some(NewsletterRole::Subscriber)),
            ]),
            vec![(CHANNEL.to_owned(), true), (FOLLOWED.to_owned(), false)]
        );
    }

    #[tokio::test]
    async fn the_listed_role_is_filed_with_the_channel() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        for id in [CHANNEL, FOLLOWED] {
            worker.archive.ensure_chat(id, "Fixture").unwrap();
        }
        let generation = worker.channel_list_generation;
        worker
            .handle_command(Command::ChannelRoles {
                generation,
                roles: roles_of(&[
                    listed(CHANNEL, Some(NewsletterRole::Admin)),
                    listed(FOLLOWED, Some(NewsletterRole::Subscriber)),
                    listed("120363000000000009@newsletter", Some(NewsletterRole::Owner)),
                ]),
            })
            .await;
        assert!(admin(&worker, CHANNEL));
        assert!(!admin(&worker, FOLLOWED));
        assert!(
            worker
                .archive
                .chat("120363000000000009@newsletter")
                .unwrap()
                .is_none(),
            "a channel without a chat is not filed"
        );
        let updated: Vec<_> = events
            .try_iter()
            .filter_map(|event| match event {
                Event::ChatUpdated(chat) => Some(chat.id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(updated, vec![CHANNEL.to_owned()], "only a change is told");

        // An earlier connection's list changes nothing.
        worker
            .handle_command(Command::ChannelRoles {
                generation: generation.wrapping_sub(1),
                roles: vec![(CHANNEL.into(), false)],
            })
            .await;
        assert!(admin(&worker, CHANNEL));

        // Demoted, or no longer followed: either way it takes no more posts.
        worker
            .handle_command(Command::ChannelRoles {
                generation,
                roles: vec![(FOLLOWED.into(), false)],
            })
            .await;
        assert!(!admin(&worker, CHANNEL), "a channel left out of the list");
    }

    #[tokio::test]
    async fn a_followed_channel_refuses_text_and_one_we_run_takes_it() {
        let (mut worker, events) = with_channels();
        let text = |chat: &str| Command::SendText {
            chat: chat.into(),
            text: "Fixture".into(),
            quoting: None,
            mentions: Vec::new(),
            preview: None,
        };
        worker.handle_command(text(FOLLOWED)).await;
        assert!(
            matches!(events.try_recv().unwrap(), Event::Error(_)),
            "a followed channel is read-only"
        );
        worker.handle_command(text(CHANNEL)).await;
        // Past the permission check, the text only waits for a connection.
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::SendRefused {
                reason: Refusal::Offline,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn a_channel_we_run_takes_plain_text_only() {
        let (mut worker, events) = with_channels();
        let refused = [
            Command::SendText {
                chat: CHANNEL.into(),
                text: "Fixture".into(),
                quoting: Some(crate::model::ReplyTarget {
                    id: "earlier".into(),
                    chat: None,
                }),
                mentions: Vec::new(),
                preview: None,
            },
            Command::SendText {
                chat: CHANNEL.into(),
                text: "@1".into(),
                quoting: None,
                mentions: vec!["1@s.whatsapp.net".into()],
                preview: None,
            },
            Command::SendLocation {
                chat: CHANNEL.into(),
                latitude: 0.0,
                longitude: 0.0,
                quoting: None,
            },
            Command::EditText {
                chat: CHANNEL.into(),
                id: "post".into(),
                text: "Edited".into(),
                mentions: Vec::new(),
            },
            Command::Revoke {
                chat: CHANNEL.into(),
                id: "post".into(),
            },
        ];
        for command in refused {
            let shown = format!("{command:?}");
            worker.handle_command(command).await;
            assert!(
                matches!(events.try_recv(), Ok(Event::Error(_))),
                "refused: {shown}"
            );
            while events.try_recv().is_ok() {}
        }
    }

    /// The post is filed and sent as plain text to the channel's own id, with
    /// nothing a chat would add, and the server's copy of it, should one come
    /// back, joins the same bubble instead of adding one.
    #[tokio::test]
    async fn a_post_goes_out_as_plain_text_and_its_echo_joins_it() {
        let (mut worker, _events) = with_channels();
        // A timer on file must not reach the post.
        worker.archive.set_ephemeral(CHANNEL, 86_400, 1).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = whatsapp_rust::store::SqliteStore::open(
            &directory.path().join("fixture.db").to_string_lossy(),
        )
        .await
        .unwrap();
        // Build only: never run or spawn this bot, so the fixture stays offline.
        let bot = Bot::builder().with_backend(store).build().await.unwrap();
        let jid: Jid = CHANNEL.parse().unwrap();
        worker.dispatch_text(
            bot.client(),
            DispatchedText {
                chat: CHANNEL.into(),
                jid: jid.clone(),
                text: "A post @all".into(),
                context: None,
                shown: None,
                mentions: Vec::new(),
                preview: None,
            },
        );
        let rows = worker.archive.messages(CHANNEL, None, 10).unwrap();
        assert_eq!(rows.len(), 1);
        let post = rows[0].clone();
        assert!(post.from_me);
        assert_eq!(post.status, Delivery::Pending);
        assert!(post.mentions.is_empty(), "nobody is notified");
        let raw = worker.archive.raw(CHANNEL, &post.id).unwrap().unwrap();
        let sent = wa::Message::decode_from_slice(&raw).unwrap();
        assert_eq!(sent.conversation.as_deref(), Some("A post @all"));
        assert!(
            !sent.extended_text_message.is_set(),
            "no quote, mention or timer context: {sent:?}"
        );

        let receive = |id: &str| {
            let mut copy = wa::Message::default();
            copy.conversation = Some("A post @all".into());
            let info = MessageInfo {
                id: id.into(),
                source: MessageSource {
                    chat: jid.clone(),
                    sender: jid.clone(),
                    ..Default::default()
                },
                timestamp: whatsapp_rust::wacore::time::from_secs(post.timestamp).unwrap(),
                ..Default::default()
            };
            let inbound = wa_events::InboundMessage::builder()
                .message(Arc::new(copy))
                .info(Arc::new(info))
                .build();
            Arc::new(wa_events::Event::Messages(
                wa_events::MessageBatch::builder()
                    .messages(vec![inbound].into())
                    .origin(wa_events::BatchOrigin::Live)
                    .build(),
            ))
        };
        worker.handle_wa_event(receive(&post.id)).await;
        let rows = worker.archive.messages(CHANNEL, None, 10).unwrap();
        assert_eq!(rows.len(), 1, "one bubble: {rows:?}");
        assert!(rows[0].from_me, "still our post");
        assert_eq!(worker.archive.chat(CHANNEL).unwrap().unwrap().unread, 0);
        // The same path files a post of another id as a post of its own, so
        // the echo above was filed, not dropped.
        worker.handle_wa_event(receive("another")).await;
        assert_eq!(worker.archive.messages(CHANNEL, None, 10).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_refused_post_fails_and_an_accepted_one_stays_sent() {
        let (mut worker, _events) = with_channels();
        let own = |id: &str| Message {
            id: id.into(),
            chat: CHANNEL.into(),
            sender: worker.me(),
            sender_name: None,
            from_me: true,
            timestamp: 200,
            content: Content::text("Fixture"),
            status: Delivery::Pending,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        let (accepted, refused) = (own("accepted"), own("refused"));
        worker.store_message(accepted, None, None);
        worker.store_message(refused, None, None);
        let ack = |id: &str, error: Option<&str>| {
            wa_events::ServerAck::builder()
                .id(id.to_owned())
                .class("message".to_owned())
                .timestamp(whatsapp_rust::wacore::time::from_secs(150).unwrap())
                .maybe_error(error.map(str::to_owned))
                .build()
        };
        let status = |worker: &Worker, id: &str| {
            worker.archive.message(CHANNEL, id).unwrap().unwrap().status
        };
        for id in ["accepted", "refused"] {
            worker
                .handle_command(Command::Sent {
                    chat: CHANNEL.into(),
                    id: id.into(),
                    error: None,
                })
                .await;
            assert_eq!(status(&worker, id), Delivery::Sent);
        }
        worker.server_ack(&ack("accepted", None));
        worker.server_ack(&ack("refused", Some("403")));
        assert_eq!(status(&worker, "accepted"), Delivery::Sent);
        assert_eq!(
            worker
                .archive
                .message(CHANNEL, "accepted")
                .unwrap()
                .unwrap()
                .timestamp,
            150,
            "placed at the server's time"
        );
        assert_eq!(status(&worker, "refused"), Delivery::Failed);
        // A completion reported late does not undo the refusal.
        worker
            .handle_command(Command::Sent {
                chat: CHANNEL.into(),
                id: "refused".into(),
                error: None,
            })
            .await;
        assert_eq!(status(&worker, "refused"), Delivery::Failed);
    }
}
