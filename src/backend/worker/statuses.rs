//! The worker side of the account status ("story") updates.
//!
//! Incoming posts are filed in the archive `statuses` table, with their own
//! protobuf so their media can be downloaded again. Pictures download into
//! the media cache on arrival, like any attachment; a video once the viewer
//! shows its post. Outgoing posts go through the
//! protocol library status API, to the audience the phone's privacy setting
//! names, and never to a wider one.

use super::*;

use crate::model::{STATUS_LIFE_SECS, StatusUpdate};

/// Why a status has nobody to go to.
#[derive(Debug, PartialEq, Eq)]
enum NoAudience {
    /// The audience resolves to nobody, or its mode is unknown.
    Nobody,
    /// The deny list names a privacy id whose number this account does not
    /// know, so the saved contact it is cannot be left out.
    Unmatched,
}

/// What a status post downloads: its picture or its video.
enum StatusMedia {
    Image(wa::message::ImageMessage),
    Video(wa::message::VideoMessage),
}

impl StatusMedia {
    /// The post's picture or video, if it has one. A round video (PTV) is a
    /// video too, as the worker classifies it.
    fn of(base: &wa::Message) -> Option<Self> {
        if let Some(image) = base.image_message.as_option() {
            Some(Self::Image(image.clone()))
        } else {
            base.video_message
                .as_option()
                .or(base.ptv_message.as_option())
                .map(|video| Self::Video(video.clone()))
        }
    }

    fn downloadable(&self) -> &dyn Downloadable {
        match self {
            Self::Image(image) => image,
            Self::Video(video) => video,
        }
    }

    fn mime(&self) -> String {
        match self {
            Self::Image(image) => image.mimetype.clone(),
            Self::Video(video) => video.mimetype.clone(),
        }
        .unwrap_or_default()
    }

    /// A picture downloads on its own, under the automatic limit; a video
    /// only once the person opens the post, like a clip clicked in a chat.
    fn limit(&self) -> u64 {
        match self {
            Self::Image(_) => ATTACHMENT_DOWNLOAD_LIMIT,
            Self::Video(_) => u64::MAX,
        }
    }
}

/// The people a status goes to for one known audience mode: a restricted
/// audience that names no member is never widened to everyone. `canonical`
/// names a person as this account files them, so a privacy id and a phone
/// number compare equal.
fn status_audience(
    mode: wa::sync_action_value::status_privacy_action::StatusDistributionMode,
    saved: &[Jid],
    allowed: &[Jid],
    selected: &[Jid],
    canonical: impl Fn(&Jid) -> String,
) -> Result<Vec<Jid>, NoAudience> {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let mut recipients = match mode {
        Mode::CONTACTS => saved.to_vec(),
        Mode::ALLOW_LIST => allowed.to_vec(),
        Mode::DENY_LIST => {
            if allowed
                .iter()
                .any(|jid| jid.is_lid() && canonical(jid).ends_with("@lid"))
            {
                return Err(NoAudience::Unmatched);
            }
            let excluded: Vec<String> = allowed.iter().map(&canonical).collect();
            saved
                .iter()
                .filter(|jid| !excluded.contains(&canonical(jid)))
                .cloned()
                .collect()
        }
        Mode::CLOSE_FRIENDS | Mode::CUSTOM_LIST => selected.to_vec(),
        _ => return Err(NoAudience::Nobody),
    };
    recipients.sort_by_key(|jid| canonical(jid));
    recipients.dedup_by(|left, right| canonical(left) == canonical(right));
    if recipients.is_empty() {
        Err(NoAudience::Nobody)
    } else {
        Ok(recipients)
    }
}

impl Worker {
    /// Whether `stored` is the post of `sender` (ours with `from_me`).
    fn posted_by(&self, stored: &StatusUpdate, sender: &str, from_me: bool) -> bool {
        if stored.from_me || from_me {
            return stored.from_me && from_me;
        }
        self.same_person(&stored.sender, sender)
    }

    /// Reads the live statuses from the archive and hands them to the
    /// Updates page. Statuses older than their 24 hours are forgotten first.
    pub(super) fn emit_statuses(&mut self) {
        let before = crate::util::now() - STATUS_LIFE_SECS;
        if let Err(error) = self.archive.prune_statuses(before) {
            log::warn!("could not prune old statuses: {error}");
        }
        let statuses = self.archive.statuses().unwrap_or_default();
        self.emit(Event::Statuses(statuses));
    }

    /// Files one incoming (or phone-sent) status post.
    pub(super) fn ingest_status(&mut self, message: &Arc<wa::Message>, info: &MessageInfo) {
        let sender = if info.source.is_from_me {
            self.me()
        } else {
            self.canonical(&info.source.sender)
        };
        let from_me = info.source.is_from_me || self.is_me(&sender);
        let base = message.get_base_message();
        // A revoke takes the post back; a reaction is not part of the feed.
        if let Some(protocol) = base.protocol_message.as_option() {
            if protocol.r#type == Some(wa::message::protocol_message::Type::REVOKE)
                && let Some(target) = protocol.key.as_option().and_then(|key| key.id.clone())
            {
                // Only the poster takes a post back: the id alone names it.
                match self.archive.status(&target) {
                    Ok(Some(stored)) if self.posted_by(&stored, &sender, from_me) => {
                        let _ = self.archive.remove_status(&target);
                        self.emit_statuses();
                    }
                    Ok(Some(_)) => {
                        log::warn!(
                            "a status revoke from someone other than its poster was ignored"
                        );
                    }
                    Ok(None) => {}
                    Err(error) => log::warn!("could not read a status to revoke: {error}"),
                }
            }
            return;
        }
        if base.reaction_message.is_set() || base.enc_reaction_message.is_set() {
            return;
        }
        let background = base
            .extended_text_message
            .as_option()
            .and_then(|text| text.background_argb);
        let Some(content) = classify(message) else {
            return;
        };
        // The feed shows text, pictures and clips; anything else WhatsApp
        // adds later is kept as its user-facing description.
        let content = match content {
            Content::Text { text, .. } => Content::Text {
                text,
                preview: None,
            },
            other => other,
        };
        // The picture already in the archive stays, however this copy came.
        // A post filed under this id by someone else is theirs, and keeps
        // what they posted.
        let already_downloaded = match self.archive.status(&info.id) {
            Ok(Some(stored)) if !self.posted_by(&stored, &sender, from_me) => {
                log::warn!("a status reusing another poster's id was ignored");
                return;
            }
            Ok(stored) => stored
                .and_then(|stored| stored.content.media().and_then(|media| media.path.clone()))
                .is_some(),
            Err(error) => {
                log::warn!("could not read a status update: {error}");
                return;
            }
        };
        let sender_name = (!info.push_name.is_empty())
            .then(|| info.push_name.to_string())
            .or_else(|| self.name_for(&sender));
        let status = StatusUpdate {
            id: info.id.to_string(),
            sender: sender.clone(),
            sender_name,
            timestamp: info.timestamp.as_secs(),
            from_me,
            content,
            background,
            viewed: from_me,
            download_failed: false,
            viewers: Vec::new(),
        };
        if let Err(error) = self.archive.put_status(&status) {
            log::warn!("could not store a status update: {error}");
            return;
        }
        if let Err(error) = self
            .archive
            .set_status_raw(&status.id, &message.encode_to_vec())
        {
            log::warn!("could not store a status update's raw message: {error}");
        }
        // A status picture downloads like any attachment, into the cache. A
        // video waits until the viewer reaches it: clips are larger, and most
        // are never opened.
        if !already_downloaded && let Some(image) = base.image_message.as_option() {
            self.download_status_media(
                &status.id,
                &sender,
                StatusMedia::Image(image.clone()),
                false,
            );
        }
        self.emit_statuses();
    }

    /// Downloads a status picture or video into the media cache, once at a
    /// time per status. `clicked` when the viewer asked for it (a video it
    /// reached, Try again), which goes ahead of pictures fetched on arrival.
    fn download_status_media(&mut self, id: &str, sender: &str, media: StatusMedia, clicked: bool) {
        if !self.status_downloads.insert(id.to_owned()) {
            if clicked {
                self.turns.hurry(&turns::Wanted::Status(id.to_owned()));
            }
            return;
        }
        let Some(client) = self.client.clone() else {
            // Offline: the viewer offers Try again, as for a failed download.
            self.status_downloads.remove(id);
            let _ = self.archive.set_status_download_failed(id, true);
            self.emit_statuses();
            return;
        };
        let dir = self.dirs.media_cache_dir();
        let commands = self.commands.clone();
        let id = id.to_owned();
        let sender = sender.to_owned();
        let session = self.account_session;
        let turn = self
            .turns
            .download(turns::Wanted::Status(id.clone()), clicked);
        tokio::spawn(async move {
            // Its own deadline starts once it has a turn, which an account
            // that signs out meanwhile never gives (`Turns::let_go`).
            let Some(turn) = turn.await else {
                return;
            };
            let path = media_path(&dir, &sender, &id, &media.mime(), None);
            let result = with_attachment_deadline(
                attachment_deadline(media.downloadable().file_length()),
                download_attachment(&client, media.downloadable(), &dir, &path, media.limit()),
            )
            .await;
            if turns::account_left(&turn) {
                // The sign-out emptied the cache this went to.
                if let Ok(path) = &result {
                    let _ = tokio::fs::remove_file(path).await;
                }
                return;
            }
            let _ = commands.send(Command::StatusDownloaded {
                session,
                id,
                result,
            });
        });
    }

    /// Downloads a status's picture or video from the post's stored
    /// protobuf: a video once the viewer shows it, and either one again after
    /// a failed download or one the media cache has lost.
    pub(super) fn fetch_status_media(&mut self, id: String) {
        let Some(status) = self.archive.status(&id).ok().flatten() else {
            return;
        };
        let media = self
            .archive
            .status_raw(&id)
            .ok()
            .flatten()
            .and_then(|raw| wa::Message::decode_from_slice(&raw).ok())
            .and_then(|message| StatusMedia::of(message.get_base_message()));
        let Some(media) = media else {
            // A post whose media cannot be read now offers Try again rather
            // than waiting on a download that never started.
            let _ = self.archive.set_status_download_failed(&id, true);
            self.emit_statuses();
            return;
        };
        let sender = status.sender.clone();
        self.download_status_media(&id, &sender, media, true);
    }

    /// Files a downloaded status picture or video, or records that it failed.
    pub(super) fn status_downloaded(&mut self, id: String, result: Result<PathBuf, String>) {
        self.status_downloads.remove(&id);
        self.turns.settled(&turns::Wanted::Status(id.clone()));
        match result {
            Ok(path) => {
                // A file the archive does not name is not downloaded: the viewer
                // would wait on it forever, so it offers Try again instead.
                let filed = self.archive.set_status_media_path(&id, &path).is_ok();
                let _ = self.archive.set_status_download_failed(&id, !filed);
            }
            Err(error) => {
                log::debug!("status media not downloaded: {error}");
                let _ = self.archive.set_status_download_failed(&id, true);
            }
        }
        self.emit_statuses();
    }

    /// The saved contacts a status goes to, from the phone's audience
    /// setting, and the privacy setting that names that audience. A
    /// restricted audience that resolves to nobody is an error, never a
    /// reason to send to everyone.
    fn status_recipients(
        &self,
        client: &Client,
    ) -> Result<(Vec<Jid>, whatsapp_rust::StatusPrivacySetting), String> {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        use whatsapp_rust::StatusPrivacySetting;
        let locale = self.locale;
        let unsynced = || {
            crate::i18n::gettext(
                locale,
                "Your status audience has not reached this device yet",
            )
            .into_owned()
        };
        let none =
            || crate::i18n::gettext(locale, "No contacts to share the status with").into_owned();
        let Some(audience) = client.status().audience() else {
            return Err(unsynced());
        };
        // An unknown mode is not permission to use everyone.
        let Some(mode) = audience.mode.and_then(|mode| mode.as_known()) else {
            return Err(unsynced());
        };
        let user = |id: &str| {
            id.parse::<Jid>()
                .ok()
                .filter(|jid| jid.is_pn() || jid.is_lid())
        };
        let listed = |ids: &[String]| ids.iter().filter_map(|id| user(id)).collect::<Vec<_>>();
        let saved: Vec<Jid> = self
            .contacts
            .values()
            .filter(|contact| contact.saved)
            .filter_map(|contact| user(&contact.id))
            .collect();
        let selected = |lists: &[wa::sync_action_value::status_privacy_action::CustomList]| {
            lists
                .iter()
                .filter(|list| list.is_selected == Some(true))
                .flat_map(|list| listed(&list.user_jid))
                .collect::<Vec<_>>()
        };
        let recipients = status_audience(
            mode,
            &saved,
            &listed(&audience.user_jid),
            &selected(&audience.custom_lists),
            |jid| self.canonical(jid),
        )
        .map_err(|reason| match reason {
            NoAudience::Nobody => none(),
            // A person the phone excludes by privacy id could still receive
            // the post, so it waits until their number is known.
            NoAudience::Unmatched => crate::i18n::gettext(
                locale,
                "Your status audience names someone this device does not know yet",
            )
            .into_owned(),
        })?;
        let privacy = match mode {
            Mode::CONTACTS => StatusPrivacySetting::Contacts,
            Mode::DENY_LIST => StatusPrivacySetting::DenyList,
            _ => StatusPrivacySetting::AllowList,
        };
        Ok((recipients, privacy))
    }

    /// The client and audience for a post, or the post's failure told to
    /// the window.
    fn status_send_target(
        &mut self,
        attempt: u64,
    ) -> Option<(Arc<Client>, Vec<Jid>, whatsapp_rust::StatusPrivacySetting)> {
        let target = match self.client.clone() {
            Some(client) => self
                .status_recipients(&client)
                .map(|(recipients, privacy)| (client, recipients, privacy)),
            None => {
                Err(crate::i18n::gettext(self.locale, "Not connected to WhatsApp").into_owned())
            }
        };
        match target {
            Ok(target) => Some(target),
            Err(error) => {
                self.emit(Event::StatusFailed { attempt, error });
                None
            }
        }
    }

    pub(super) fn send_status_text(&mut self, attempt: u64, text: String, background: u32) {
        let Some((client, recipients, privacy)) = self.status_send_target(attempt) else {
            return;
        };
        let options = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy);
        let session = self.account_session;
        let commands = self.commands.clone();
        let text_for_file = text.clone();
        tokio::spawn(async move {
            let result = client
                .status()
                .send_text(
                    &text,
                    background,
                    wa::message::extended_text_message::FontType::SYSTEM,
                    &recipients,
                    options,
                )
                .await;
            let command = match result {
                Ok(sent) => Command::StatusPosted {
                    session,
                    attempt,
                    id: sent.message_id.to_string(),
                    content: Content::Text {
                        text: text_for_file,
                        preview: None,
                    },
                    background: Some(background),
                },
                Err(error) => Command::StatusFailed {
                    session,
                    attempt,
                    error: error.to_string(),
                },
            };
            let _ = commands.send(command);
        });
    }

    pub(super) fn send_status_image(
        &mut self,
        attempt: u64,
        path: PathBuf,
        caption: Option<String>,
    ) {
        let Some((client, recipients, privacy)) = self.status_send_target(attempt) else {
            return;
        };
        let options = whatsapp_rust::StatusSendOptions::default().with_privacy(privacy);
        let session = self.account_session;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let send = async {
                let data = tokio::fs::read(&path)
                    .await
                    .map_err(|error| error.to_string())?;
                let picture = image::load_from_memory(&data).map_err(|error| error.to_string())?;
                let thumbnail = encode_jpeg(&picture.thumbnail(320, 320), 70)?;
                // The wire declares image/jpeg, so the upload is a JPEG
                // whatever the picked file was.
                let jpeg = encode_jpeg(&picture, 90)?;
                let (width, height) = (picture.width(), picture.height());
                let upload = client
                    .upload(jpeg, MediaType::Image, UploadOptions::default())
                    .await
                    .map_err(|error| error.to_string())?;
                let sent = client
                    .status()
                    .send_image(upload, thumbnail, caption.as_deref(), &recipients, options)
                    .await
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>((sent, width, height))
            }
            .await;
            let command = match send {
                Ok((sent, width, height)) => {
                    let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                    Command::StatusPosted {
                        session,
                        attempt,
                        id: sent.message_id.to_string(),
                        content: Content::Image {
                            caption,
                            media: Media {
                                mime: "image/jpeg".to_owned(),
                                size,
                                width: Some(width),
                                height: Some(height),
                                album: None,
                                path: Some(path),
                                state: Default::default(),
                            },
                            motion: None,
                        },
                        background: None,
                    }
                }
                Err(error) => Command::StatusFailed {
                    session,
                    attempt,
                    error,
                },
            };
            let _ = commands.send(command);
        });
    }

    /// Files a status we posted, so it shows among our own updates.
    pub(super) fn status_posted(
        &mut self,
        attempt: u64,
        id: String,
        content: Content,
        background: Option<u32>,
    ) {
        let status = StatusUpdate {
            id,
            sender: self.me(),
            sender_name: self.me_name.clone(),
            timestamp: crate::util::now(),
            from_me: true,
            content,
            background,
            viewed: true,
            download_failed: false,
            viewers: Vec::new(),
        };
        if let Err(error) = self.archive.put_status(&status) {
            log::warn!("could not store our status update: {error}");
        }
        self.emit(Event::StatusPosted { attempt });
        self.emit_statuses();
    }

    /// Marks one status viewed here and, when read receipts are on and the
    /// account privacy allows them, tells WhatsApp so its poster sees it.
    pub(super) fn mark_status_viewed(&mut self, id: String, sender: String, receipts: bool) {
        let _ = self.archive.mark_status_viewed(&id);
        if let (Some(client), Ok(jid)) = (self.client.clone(), sender.parse::<Jid>()) {
            let commands = self.commands.clone();
            tokio::spawn(async move {
                let status = Jid::status_broadcast();
                if !receipts || !receipts_allowed(&client, &status, &commands).await {
                    return;
                }
                let ids = [id.as_str()];
                if let Err(error) = client.mark_as_read(&status, Some(&jid), &ids).await {
                    log::debug!("status read receipt not sent: {error}");
                }
            });
        }
        self.emit_statuses();
    }

    /// Files who viewed one of our posts, from their read receipt on
    /// `status@broadcast` (a play receipt for a voice status). The receipt
    /// names the viewer as its sender, by privacy id or number, and the
    /// post's author as its recipient when it carries one.
    pub(super) fn status_viewed(&mut self, receipt: &wa_events::Receipt) {
        let source = &receipt.source;
        // Ours to keep only when the post is ours and the viewer is not us.
        if source.is_from_me
            || source
                .recipient
                .as_ref()
                .is_some_and(|author| !self.is_me(&self.canonical(author)))
        {
            return;
        }
        // Without a participant the receipt names the feed, not a person.
        if !(source.sender.is_pn() || source.sender.is_lid()) {
            return;
        }
        let viewer = self.canonical(&source.sender);
        if self.is_me(&viewer) {
            return;
        }
        let at = receipt.timestamp.as_secs();
        let mut changed = false;
        for id in &receipt.message_ids {
            match self.archive.add_status_view(id, &viewer, at) {
                Ok(added) => changed |= added,
                Err(error) => log::warn!("could not file a status view: {error}"),
            }
        }
        if changed {
            self.emit_statuses();
        }
    }

    /// Replies to someone's status in their own chat, quoting the post as
    /// the phone does: the quote names `status@broadcast` as its chat and the
    /// poster as its sender. A status of ours, one gone from the archive, a
    /// blocked poster or no connection refuses the reply, so its text can go
    /// back to the viewer; a reply never goes out without its quote.
    pub(super) fn reply_to_status(&mut self, id: String, text: String) {
        let refuse = |worker: &Self, id: String, text: String, reason: Refusal| {
            worker.emit(Event::StatusReplyRefused { id, text, reason });
        };
        let (chat, context, shown) = match self.status_quote(&id) {
            Ok(quote) => quote,
            Err(reason) => return refuse(self, id, text, reason),
        };
        if self.blocklist.contains(&chat) {
            return refuse(self, id, text, Refusal::Blocked);
        }
        let (Some(client), Some(jid)) = (self.connected_client(), Self::jid_of(&chat)) else {
            return refuse(self, id, text, Refusal::Offline);
        };
        let dispatched = DispatchedText {
            chat,
            jid,
            text,
            context: Some(context),
            shown: Some(shown),
            mentions: Vec::new(),
            preview: None,
        };
        if let Err(text) = self.dispatch_text(client, dispatched) {
            let reason = self.not_stored();
            refuse(self, id, text, reason);
        }
    }

    /// The chat a reply to status `id` goes to, with the quote it carries
    /// and the copy of it the reply's bubble shows.
    fn status_quote(&self, id: &str) -> Result<(ChatId, wa::ContextInfo, Quoted), Refusal> {
        const UNAVAILABLE: Refusal = Refusal::QuoteUnavailable;
        let status = self
            .archive
            .status(id)
            .map_err(|_| UNAVAILABLE)?
            .filter(|status| !status.from_me)
            .ok_or(UNAVAILABLE)?;
        let raw = self
            .archive
            .status_raw(id)
            .map_err(|_| UNAVAILABLE)?
            .ok_or(UNAVAILABLE)?;
        let original = wa::Message::decode_from_slice(&raw).map_err(|_| UNAVAILABLE)?;
        let chat = self.canonical_str(&status.sender);
        let sender = Self::jid_of(&status.sender).ok_or(UNAVAILABLE)?;
        let destination = Self::jid_of(&chat).ok_or(UNAVAILABLE)?;
        let feed = Jid::status_broadcast();
        let mut context = whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info(
            status.id.clone(),
            &sender,
            &feed,
            &destination,
            &original,
        );
        silence_everyone(&mut context);
        let shown = Quoted {
            labelled: Some(status.content.labelled()),
            chat: Some(feed.to_string()),
            mentions: Vec::new(),
            sender_name: status
                .sender_name
                .clone()
                .or_else(|| self.name_for(&status.sender)),
            summary: status.content.summary(),
            id: status.id,
            sender: status.sender,
        };
        Ok((chat, context, shown))
    }

    /// Picks a picture for a status post with the desktop picker.
    pub(super) fn pick_status_image(&self, token: u64) {
        let events = self.events.clone();
        let waker = self.waker.clone();
        let locale = self.locale;
        tokio::task::spawn_blocking(move || {
            let path = rfd::FileDialog::new()
                .set_title(crate::i18n::gettext(
                    locale,
                    "Choose a picture for your status",
                ))
                .add_filter(
                    crate::i18n::gettext(locale, "Images"),
                    &["jpg", "jpeg", "png", "webp", "gif"],
                )
                .pick_file();
            let _ = events.send(Event::StatusImagePicked { token, path });
            waker.wake();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A post's picture downloads under the automatic limit and its video
    /// as one the person asked for; a text post has nothing to download.
    #[test]
    fn a_status_downloads_its_picture_or_video() {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        let mut picture = wa::Message::default();
        picture.image_message = MessageField::some(image);
        let media = StatusMedia::of(&picture).expect("a picture");
        assert_eq!(media.mime(), "image/jpeg");
        assert_eq!(media.limit(), ATTACHMENT_DOWNLOAD_LIMIT);

        let mut clip = wa::message::VideoMessage::default();
        clip.mimetype = Some("video/mp4".into());
        let mut video = wa::Message::default();
        video.video_message = MessageField::some(clip);
        let media = StatusMedia::of(&video).expect("a video");
        assert_eq!(media.mime(), "video/mp4");
        assert_eq!(media.limit(), u64::MAX);

        // A round video is classified as a video, so it downloads as one.
        let mut round = wa::message::VideoMessage::default();
        round.mimetype = Some("video/mp4".into());
        let mut note = wa::Message::default();
        note.ptv_message = MessageField::some(round);
        let media = StatusMedia::of(&note).expect("a round video");
        assert!(matches!(media, StatusMedia::Video(_)));

        assert!(StatusMedia::of(&wa::Message::default()).is_none());
    }

    /// A post whose stored protobuf cannot be read offers Try again, instead
    /// of leaving the viewer on a download that never started.
    #[test]
    fn a_status_whose_media_cannot_be_read_offers_try_again() {
        let (mut worker, events, _commands, _wa) = super::super::receipt_tests::worker();
        let status = StatusUpdate {
            id: "status-video".into(),
            sender: "1@s.whatsapp.net".into(),
            sender_name: None,
            timestamp: crate::util::now(),
            from_me: false,
            content: crate::model::Content::Video {
                caption: None,
                media: crate::model::Media {
                    mime: "video/mp4".into(),
                    size: 10,
                    width: None,
                    height: None,
                    album: None,
                    path: None,
                    state: Default::default(),
                },
                seconds: Some(4),
                gif: false,
                note: false,
            },
            background: None,
            viewed: false,
            download_failed: false,
            viewers: Vec::new(),
        };
        // Filed without its protobuf, so there is nothing to download from.
        worker.archive.put_status(&status).expect("stored");
        worker.fetch_status_media("status-video".into());
        let stored = worker
            .archive
            .status("status-video")
            .expect("read")
            .expect("there");
        assert!(stored.download_failed, "the viewer offers Try again");
        let told = events.try_iter().any(|event| {
            matches!(&event, Event::Statuses(statuses)
                if statuses.iter().any(|status| status.id == "status-video" && status.download_failed))
        });
        assert!(told, "the window hears it");
        assert!(worker.status_downloads.is_empty(), "nothing is in flight");
    }

    fn jid(id: &str) -> Jid {
        id.parse().expect("a jid")
    }

    const POSTER: &str = super::super::receipt_tests::PEER;

    /// Files a status from `sender` with its raw protobuf, as delivery does.
    fn file_status(worker: &Worker, id: &str, sender: &str, from_me: bool) {
        let status = StatusUpdate {
            id: id.into(),
            sender: sender.into(),
            sender_name: Some("Poster fixture".into()),
            timestamp: crate::util::now(),
            from_me,
            content: Content::text("Status fixture"),
            background: None,
            viewed: false,
            download_failed: false,
            viewers: Vec::new(),
        };
        worker.archive.put_status(&status).unwrap();
        worker
            .archive
            .set_status_raw(id, &wa::Message::text("Status fixture").encode_to_vec())
            .unwrap();
    }

    /// A receipt on the status feed for post `mine`, as whatsapp-rust hands
    /// it over: the viewer as its sender, with their number when the sender
    /// is a privacy id, and the post's author when the stanza named one.
    fn feed_receipt(
        sender: &str,
        alt: Option<&str>,
        author: Option<&str>,
        kind: ReceiptType,
        at: i64,
    ) -> wa_events::Receipt {
        wa_events::Receipt::builder()
            .message_ids(vec!["mine".into()])
            .source(MessageSource {
                chat: Jid::status_broadcast(),
                sender: jid(sender),
                sender_alt: alt.map(jid),
                recipient: author.map(jid),
                is_from_me: matches!(kind, ReceiptType::ReadSelf | ReceiptType::PlayedSelf),
                ..Default::default()
            })
            .timestamp(whatsapp_rust::wacore::time::from_secs(at).unwrap())
            .r#type(kind)
            .offline(false)
            .build()
    }

    /// Someone's read receipt on the feed files them under our post, by
    /// their number once their privacy id's is known, and the window hears
    /// of it; our own devices' reads, a receipt for someone else's post and
    /// one naming nobody file nothing.
    #[test]
    fn a_view_of_our_post_is_filed_under_the_viewer() {
        const ME: &str = "15550001111@s.whatsapp.net";
        const ADA: &str = "15550000001@s.whatsapp.net";
        const BOB: &str = "15550000002@s.whatsapp.net";
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.me_pn = Some(ME.into());
        worker.me_lid = Some("1001@lid".into());
        file_status(&worker, "mine", ME, true);
        let now = crate::util::now();
        // Ada reads it under her privacy id, which the receipt maps.
        worker.on_receipt(&feed_receipt(
            "42@lid",
            Some(ADA),
            None,
            ReceiptType::Read,
            now - 300,
        ));
        let told = events.try_iter().any(|event| {
            matches!(&event, Event::Statuses(statuses)
                if statuses.iter().any(|status| status.id == "mine" && status.viewers.len() == 1))
        });
        assert!(told, "the window hears of the view");
        // Bob plays it, naming us as its author.
        worker.on_receipt(&feed_receipt(
            BOB,
            None,
            Some("1001@lid"),
            ReceiptType::Played,
            now - 200,
        ));
        // None of these is a view of ours by someone else.
        for receipt in [
            feed_receipt("1001:2@lid", None, None, ReceiptType::ReadSelf, now - 100),
            feed_receipt(ME, None, None, ReceiptType::Read, now - 100),
            feed_receipt(
                "15550000003@s.whatsapp.net",
                None,
                Some(BOB),
                ReceiptType::Read,
                now - 100,
            ),
            feed_receipt("status@broadcast", None, None, ReceiptType::Read, now - 100),
            feed_receipt(
                "15550000004@s.whatsapp.net",
                None,
                None,
                ReceiptType::Delivered,
                now - 100,
            ),
        ] {
            worker.on_receipt(&receipt);
        }
        let viewers = worker.archive.status("mine").unwrap().unwrap().viewers;
        assert_eq!(
            viewers,
            [
                crate::model::StatusViewer {
                    id: BOB.into(),
                    at: now - 200
                },
                crate::model::StatusViewer {
                    id: ADA.into(),
                    at: now - 300
                },
            ]
        );
    }

    fn refusal(events: &std::sync::mpsc::Receiver<Event>) -> Option<(String, String, Refusal)> {
        events.try_iter().find_map(|event| match event {
            Event::StatusReplyRefused { id, text, reason } => Some((id, text, reason)),
            _ => None,
        })
    }

    /// A reply goes to the poster's own chat and quotes the post as the
    /// phone does: from the status feed, by the poster, with its body.
    #[test]
    fn a_status_reply_quotes_the_post_from_the_feed() {
        let (worker, _, _, _) = super::super::receipt_tests::worker();
        file_status(&worker, "post", POSTER, false);
        let (chat, context, shown) = worker.status_quote("post").unwrap();
        assert_eq!(chat, POSTER);
        assert_eq!(context.remote_jid.as_deref(), Some("status@broadcast"));
        assert_eq!(context.participant.as_deref(), Some(POSTER));
        assert_eq!(context.stanza_id.as_deref(), Some("post"));
        assert_eq!(
            context.quoted_message.as_option().unwrap().text_content(),
            Some("Status fixture")
        );
        assert_eq!(shown.chat.as_deref(), Some("status@broadcast"));
        assert_eq!(shown.sender, POSTER);
        assert_eq!(shown.summary, "Status fixture");
        // The quote reads back as the same status from the reply itself.
        let mut reply = wa::Message::text("Reply");
        attach_quote(&mut reply, Some((context, shown))).unwrap();
        let read = worker.quoted_of(&reply).unwrap();
        assert_eq!(read.chat.as_deref(), Some("status@broadcast"));
        assert_eq!(read.id, "post");
    }

    /// A reply that cannot carry its quote, or cannot go out, comes back
    /// with its text rather than leaving without the quote or vanishing.
    #[test]
    fn a_status_reply_that_cannot_go_comes_back_with_its_text() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        file_status(&worker, "mine", POSTER, true);
        file_status(&worker, "theirs", POSTER, false);
        for (id, reason) in [
            // Our own post, and one no longer in the archive.
            ("mine", Refusal::QuoteUnavailable),
            ("gone", Refusal::QuoteUnavailable),
            // A fine post, but the test worker has no connection.
            ("theirs", Refusal::Offline),
        ] {
            worker.reply_to_status(id.into(), "Hello".into());
            assert_eq!(
                refusal(&events),
                Some((id.to_owned(), "Hello".to_owned(), reason)),
                "{id}"
            );
        }
        // A blocked poster is refused before the connection is asked.
        worker.blocklist.ids = Some([POSTER.to_owned()].into());
        worker.reply_to_status("theirs".into(), "Hello".into());
        assert_eq!(
            refusal(&events),
            Some(("theirs".to_owned(), "Hello".to_owned(), Refusal::Blocked))
        );
        // Nothing was filed in the poster's chat.
        assert!(
            worker
                .archive
                .messages(POSTER, None, 10)
                .map(|page| page.is_empty())
                .unwrap_or(true)
        );
    }

    #[test]
    fn a_restricted_audience_never_widens_to_everyone() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [
            jid("15550000001@s.whatsapp.net"),
            jid("15550000002@s.whatsapp.net"),
        ];
        let same = |jid: &Jid| jid.user.to_string();
        // A restricted list that selects nobody is nobody, not everyone.
        for mode in [Mode::CLOSE_FRIENDS, Mode::CUSTOM_LIST] {
            assert_eq!(
                status_audience(mode, &saved, &[], &[], same),
                Err(NoAudience::Nobody)
            );
        }
        // An allow list with no entry is nobody either.
        assert_eq!(
            status_audience(Mode::ALLOW_LIST, &saved, &[], &[], same),
            Err(NoAudience::Nobody)
        );
        // Contacts with nothing saved is nobody.
        assert_eq!(
            status_audience(Mode::CONTACTS, &[], &[], &[], same),
            Err(NoAudience::Nobody)
        );
        // A selected list keeps exactly its members.
        let selected = [jid("15550000003@s.whatsapp.net")];
        assert_eq!(
            status_audience(Mode::CUSTOM_LIST, &saved, &[], &selected, same).unwrap(),
            selected
        );
    }

    #[test]
    fn a_deny_list_excludes_by_canonical_identity() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [
            jid("15550000001@s.whatsapp.net"),
            jid("15550000002@s.whatsapp.net"),
        ];
        // The excluded entry is the privacy id of the second saved contact.
        let excluded = [jid("42@lid")];
        let canonical = |jid: &Jid| match jid.user.as_str() {
            "42" => "15550000002".to_owned(),
            user => user.to_owned(),
        };
        let recipients =
            status_audience(Mode::DENY_LIST, &saved, &excluded, &[], canonical).unwrap();
        assert_eq!(recipients, [jid("15550000001@s.whatsapp.net")]);
    }

    /// A deny list naming a privacy id with no known number refuses the
    /// post: the saved contact it is could otherwise receive it.
    #[test]
    fn a_deny_list_with_an_unknown_privacy_id_refuses() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let saved = [jid("15550000002@s.whatsapp.net")];
        let excluded = [jid("42@lid")];
        let unmapped = |jid: &Jid| jid.to_string();
        assert_eq!(
            status_audience(Mode::DENY_LIST, &saved, &excluded, &[], unmapped),
            Err(NoAudience::Unmatched)
        );
    }
}
