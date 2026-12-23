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
//! receipts, so a post stays at one tick; a refusing ack fails it, says so,
//! and asks the channel's metadata for our role again, since a refusal
//! usually means we no longer run it.
//!
//! A channel's chat row can be filed after the list came (a first link, or a
//! channel made or followed on the phone since), and a new row starts as not
//! ours to post in. The worker keeps the last list's roles and files the
//! role with the row (`channel_row_created`); a channel the list did not
//! name is asked for on its own.

use super::*;
use whatsapp_rust::features::{NewsletterMetadata, NewsletterRole};

/// How many channels' roles one account reads from their metadata at once.
/// A first link can file dozens of channel rows the list did not name.
pub(super) const CHANNEL_ROLE_TURNS: usize = 2;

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
    /// no longer takes our posts either. A channel without a chat is not
    /// filed; its role waits for the row (`channel_row_created`).
    pub(super) fn channel_roles_listed(&mut self, generation: u64, roles: Vec<(ChatId, bool)>) {
        if generation != self.channel_list_generation {
            return;
        }
        self.listed_channel_roles = Some(roles.iter().cloned().collect());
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

    /// A channel's chat was just filed: it takes the role the last list
    /// named for it. A channel that list did not name, followed or made since,
    /// is asked for. Before any list has come there is nothing to ask: the
    /// list files the role once it comes.
    pub(super) fn channel_row_created(&mut self, chat: &str) {
        if !chat.ends_with("@newsletter") {
            return;
        }
        let Some(listed) = &self.listed_channel_roles else {
            return;
        };
        match listed.get(chat) {
            Some(&admin) => {
                if let Err(error) = self.archive.set_channel_admin(chat, admin) {
                    log::warn!("could not store a channel role: {error}");
                }
            }
            None => self.ask_channel_role(chat),
        }
    }

    /// Reads our role in one channel from its metadata, answered by
    /// `Command::ChannelRole`. Without a link there is nothing to ask; the
    /// next connection's list files it. A channel already being read is not
    /// asked again, and reads take `CHANNEL_ROLE_TURNS` turns at a time.
    pub(super) fn ask_channel_role(&mut self, chat: &str) {
        let (Some(client), Some(jid)) = (self.client.clone(), Self::jid_of(chat)) else {
            return;
        };
        if !self.channel_role_turn(chat) {
            return;
        }
        let commands = self.commands.clone();
        let session = self.account_session;
        let turns = Arc::clone(&self.channel_role_turns);
        let chat = chat.to_owned();
        tokio::spawn(async move {
            let Ok(_turn) = turns.acquire_owned().await else {
                return;
            };
            let admin = match client.newsletter().get_metadata(&jid).await {
                Ok(metadata) => Some(posts(metadata.role.as_ref())),
                Err(error) => {
                    log::debug!("channel role not read: {error}");
                    None
                }
            };
            let _ = commands.send(Command::ChannelRole {
                session,
                chat,
                admin,
            });
        });
    }

    /// Whether `chat`'s role may be asked for now: not while a read of it is
    /// already on its way in this account session.
    fn channel_role_turn(&mut self, chat: &str) -> bool {
        self.channel_roles_asked.insert(chat.to_owned())
    }

    /// Files our role in one channel, read from its metadata (`None` when it
    /// could not be read), and keeps it with the list's for a row filed later.
    pub(super) fn channel_role_read(&mut self, session: u64, chat: &str, admin: Option<bool>) {
        // An answer for an account since unlinked is not this one's.
        if session != self.account_session {
            return;
        }
        self.channel_roles_asked.remove(chat);
        let Some(admin) = admin else {
            return;
        };
        if let Some(listed) = self.listed_channel_roles.as_mut() {
            listed.insert(chat.to_owned(), admin);
        }
        match self.archive.set_channel_admin(chat, admin) {
            Ok(true) => self.emit_chat(chat),
            Ok(false) => {}
            Err(error) => log::warn!("could not store a channel role: {error}"),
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
    /// this ack is the only word of it: the post fails, the window says so,
    /// and our role is read again, so a channel we no longer run stops
    /// offering the composer.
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
        self.emit(Event::Error(
            crate::i18n::gettext(self.locale, "The channel did not accept your post.").into_owned(),
        ));
        self.ask_channel_role(chat);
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

    /// A channel's chat filed after the list came, by a message or by the
    /// window opening it, takes the role the list named, and one the list
    /// did not name takes the role its metadata answered.
    #[tokio::test]
    async fn a_channel_filed_after_the_list_takes_its_listed_role() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        const LATER: &str = "120363000000000003@newsletter";
        // A row filed before any list comes waits for the list.
        worker.ensure_chat(LATER, None);
        assert!(!admin(&worker, LATER));
        let generation = worker.channel_list_generation;
        worker
            .handle_command(Command::ChannelRoles {
                generation,
                roles: roles_of(&[
                    listed(CHANNEL, Some(NewsletterRole::Owner)),
                    listed(FOLLOWED, Some(NewsletterRole::Subscriber)),
                ]),
            })
            .await;
        assert!(worker.archive.chat(CHANNEL).unwrap().is_none());
        // A message files the channel we run.
        worker.ensure_chat(CHANNEL, None);
        assert!(
            admin(&worker, CHANNEL),
            "the listed role, without reconnecting"
        );
        // The window opens the one we follow.
        worker
            .handle_command(Command::EnsureChat {
                chat: FOLLOWED.into(),
                name: "Fixture".into(),
            })
            .await;
        assert!(!admin(&worker, FOLLOWED));

        // A channel made on the phone since the list: its metadata answers,
        // for this account only, and a row filed later takes it.
        const MADE: &str = "120363000000000004@newsletter";
        worker
            .handle_command(Command::ChannelRole {
                session: worker.account_session.wrapping_add(1),
                chat: MADE.into(),
                admin: Some(true),
            })
            .await;
        worker.ensure_chat(MADE, None);
        assert!(!admin(&worker, MADE), "another session's answer");
        while events.try_recv().is_ok() {}
        worker
            .handle_command(Command::ChannelRole {
                session: worker.account_session,
                chat: MADE.into(),
                admin: Some(true),
            })
            .await;
        assert!(admin(&worker, MADE));
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::ChatUpdated(chat) if chat.id == MADE)),
            "the window hears of it"
        );
        const FOLLOWED_SINCE: &str = "120363000000000005@newsletter";
        worker
            .handle_command(Command::ChannelRole {
                session: worker.account_session,
                chat: FOLLOWED_SINCE.into(),
                admin: Some(true),
            })
            .await;
        worker.ensure_chat(FOLLOWED_SINCE, None);
        assert!(admin(&worker, FOLLOWED_SINCE), "kept for a row filed later");

        // Unlinked: the next account's channels wait for its own list.
        worker.on_logged_out().await;
        worker.ensure_chat(CHANNEL, None);
        assert!(!admin(&worker, CHANNEL), "not the previous account's role");
    }

    /// A channel whose role is already being read is not asked again until
    /// its answer comes, whatever it was; an unlink forgets the reads of the
    /// account that left, and their late answers free nothing of the next's.
    #[tokio::test]
    async fn a_channel_role_is_read_once_at_a_time() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        assert!(worker.channel_role_turn(CHANNEL));
        assert!(!worker.channel_role_turn(CHANNEL), "already on its way");
        assert!(worker.channel_role_turn(FOLLOWED), "another channel");
        worker
            .handle_command(Command::ChannelRole {
                session: worker.account_session,
                chat: CHANNEL.into(),
                admin: None,
            })
            .await;
        assert!(worker.channel_role_turn(CHANNEL), "a failed read frees it");

        let before = worker.account_session;
        worker.on_logged_out().await;
        assert!(
            worker.channel_role_turn(CHANNEL),
            "the next account asks anew"
        );
        worker
            .handle_command(Command::ChannelRole {
                session: before,
                chat: CHANNEL.into(),
                admin: Some(true),
            })
            .await;
        assert!(
            !worker.channel_role_turn(CHANNEL),
            "the old account's answer is not this read's"
        );
        assert_eq!(
            worker.channel_role_turns.available_permits(),
            CHANNEL_ROLE_TURNS
        );
    }

    /// A list the account read before it was unlinked answers after it: the
    /// next account on the slot takes none of its roles, names, mutes or
    /// pictures, and no remembered roles for rows filed later.
    #[tokio::test]
    async fn a_list_read_before_an_unlink_files_nothing_for_the_next_account() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let before = worker.channel_list_generation;
        worker.on_logged_out().await;
        worker.ensure_chat(CHANNEL, None);
        worker
            .handle_command(Command::ChannelRoles {
                generation: before,
                roles: vec![(CHANNEL.into(), true)],
            })
            .await;
        assert!(!admin(&worker, CHANNEL), "the old account's role");
        assert!(worker.listed_channel_roles.is_none());
        worker
            .handle_command(Command::ChannelNames {
                generation: before,
                names: vec![(CHANNEL.into(), "Old account's channel".into())],
            })
            .await;
        assert_ne!(
            worker.archive.chat(CHANNEL).unwrap().unwrap().name,
            "Old account's channel"
        );
        worker
            .handle_command(Command::ChannelMutes {
                generation: before,
                mutes: vec![(CHANNEL.into(), true)],
            })
            .await;
        assert!(
            !worker
                .archive
                .chat(CHANNEL)
                .unwrap()
                .unwrap()
                .muted(crate::util::now())
        );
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
            Command::SendContacts {
                chat: CHANNEL.into(),
                contacts: Vec::new(),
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
        worker
            .dispatch_text(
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
            )
            .expect("the archive keeps the post");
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
        let (mut worker, events) = with_channels();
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
        assert!(
            events.try_iter().any(|event| matches!(
                &event,
                Event::Error(said) if said == "The channel did not accept your post."
            )),
            "the window says so"
        );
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
