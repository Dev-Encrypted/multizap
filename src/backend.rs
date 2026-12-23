//! Channel bridge between the UI and asynchronous runtime.
//!
//! A dedicated tokio runtime owns the WhatsApp connection, archive, and media
//! work. Commands and events cross channels, and events wake the UI.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::model::{
    Chat, ChatActivity, ChatId, Contact, Content, Gif, GifError, GifPage, Message, PollDraft,
    StatusUpdate, StickerPack, StorageStats,
};
use crate::paths::AccountDirs;

pub(crate) mod picture_edit;

// Re-exported so the picker can detect pasted Signal pack links.
mod read_sync;
pub(crate) mod sticker_import;
mod sticker_maker;
pub(crate) mod sticker_store;
mod worker;
pub use worker::{PINNED_CHATS, PLUS_PINNED_CHATS, host_owned_presence};
#[cfg(test)]
pub(crate) use worker::{catch_up_window_events, status_view_window_events};

/// Result of a deletion request, without protocol errors crossing the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRemovalOutcome {
    Accepted,
    /// The library cannot establish whether the write was accepted.
    Uncertain,
}

/// Phone-link state.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkStatus {
    Starting,
    /// Waiting for QR scanning or pairing-code acceptance.
    Unlinked {
        qr: Option<String>,
        pair_code: Option<String>,
        pairing_phone: Option<String>,
    },
    Connecting,
    Connected,
    /// Connection dropped and automatic reconnection is active.
    Disconnected {
        reason: String,
    },
    /// Device unlinked by the phone.
    LoggedOut,
    Failed(String),
}

impl LinkStatus {
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    /// Stable, non-sensitive description suitable for the desktop log.
    pub(crate) fn log_label(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Unlinked { .. } => "unlinked",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Disconnected { .. } => "disconnected",
            Self::LoggedOut => "logged out",
            Self::Failed(_) => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LinkStatus;

    /// The GIF service's key and the proxy setting, which can hold a user
    /// name and password, never show in a command's or an action's `{:?}`:
    /// a log line or a failed assertion would carry them.
    #[test]
    fn commands_and_actions_never_show_the_gif_key_or_the_proxy() {
        use crate::model::{Action, Secret};
        let proxy = || Secret("socks5://ana:hunter2@10.0.0.1:1080".to_owned());
        let shown = [
            format!("{:?}", super::Command::SetProxy(proxy())),
            format!("{:?}", Action::SetProxy(proxy())),
            format!(
                "{:?}",
                super::Command::SearchGifs {
                    query: "cats".to_owned(),
                    key: Secret("giphy-test-key".to_owned()),
                    offset: 24,
                    request: 3,
                }
            ),
        ];
        for text in &shown {
            for secret in ["ana", "hunter2", "10.0.0.1", "giphy-test-key"] {
                assert!(!text.contains(secret), "{text} shows {secret}");
            }
            assert!(text.contains("<redacted>"), "{text}");
        }
        assert!(
            shown[2].contains("cats") && shown[2].contains("24"),
            "the rest is shown"
        );
        assert_eq!(
            format!("{:?}", Action::SetProxy(Secret::default())),
            "SetProxy(\"\")",
            "an empty setting, which follows the environment, says so"
        );
    }

    /// Quitting stops waiting for a runtime still busy at the deadline,
    /// and waits for one that ends in time.
    #[test]
    fn quitting_waits_for_the_runtime_only_until_the_deadline() {
        use std::time::{Duration, Instant};
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (mut busy, _) = super::Backend::detached();
        busy.thread = Some(std::thread::spawn(move || {
            let _ = held.recv();
        }));
        assert!(!busy.wait_for_shutdown(Instant::now() + Duration::from_millis(50)));
        release.send(()).unwrap();

        let (mut done, _) = super::Backend::detached();
        done.thread = Some(std::thread::spawn(|| {}));
        assert!(done.wait_for_shutdown(Instant::now() + Duration::from_secs(60)));
        let (mut never_started, _) = super::Backend::detached();
        assert!(never_started.wait_for_shutdown(Instant::now()));
    }

    /// A worker that ends without being asked to is reported once, after
    /// whatever it sent; one asked to stop is not.
    #[test]
    fn a_worker_that_ends_unasked_is_reported_once() {
        let (mut died, events) = super::Backend::detached();
        let thread = std::thread::spawn(move || {
            let _ = events.send(super::Event::AccountRemoved);
        });
        while !thread.is_finished() {
            std::thread::yield_now();
        }
        died.thread = Some(thread);
        let first = died.poll();
        assert!(matches!(
            first.as_slice(),
            [super::Event::AccountRemoved, super::Event::Stopped]
        ));
        assert!(died.is_gone());
        assert!(died.poll().is_empty(), "reported once");

        let (mut stopped, _) = super::Backend::detached();
        stopped.request_shutdown();
        stopped.thread = Some(std::thread::spawn(|| {}));
        while !stopped.thread.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        assert!(stopped.poll().is_empty());
        assert!(!stopped.is_gone());

        // A detached backend has no worker to lose.
        let (mut detached, _) = super::Backend::detached();
        assert!(detached.poll().is_empty());
    }

    #[test]
    fn backend_waits_for_window_acknowledgement_before_touching_storage() {
        let directory = tempfile::tempdir().unwrap();
        let dirs = crate::paths::AppDirs::under(directory.path());
        let mut backend = super::Backend::spawn(
            dirs.as_account(),
            crate::i18n::Locale::default(),
            super::Waker::default(),
        );
        assert!(!dirs.session_db().exists());
        assert!(!dirs.archive_db().exists());
        // Closing before a first frame must cancel startup without connecting
        // or hanging while joining the waiting worker.
        backend.shutdown();
        assert!(!dirs.session_db().exists());
        assert!(!dirs.archive_db().exists());
    }

    #[test]
    fn link_logs_redact_pairing_credentials() {
        let qr = "qr-payload-that-links-an-account";
        let code = "12345678";
        let phone = "573001234567";
        let status = LinkStatus::Unlinked {
            qr: Some(qr.into()),
            pair_code: Some(code.into()),
            pairing_phone: Some(phone.into()),
        };

        // The previous Debug formatting leaked every field into multizap.log.
        let previous = format!("link: {status:?}");
        assert!(previous.contains(qr));
        assert!(previous.contains(code));
        assert!(previous.contains(phone));

        let current = format!("link: {}", status.log_label());
        assert_eq!(current, "link: unlinked");
        assert!(!current.contains(qr));
        assert!(!current.contains(code));
        assert!(!current.contains(phone));
    }
}

/// Oldest loaded message timestamp and id used as a page boundary.
pub type PageKey = (i64, String);

#[derive(Clone, Debug)]
pub struct CreatedPoll {
    pub id: String,
    pub secret: Vec<u8>,
    pub creator: String,
    pub recipients: Vec<String>,
}

/// An attachment's place in its chat's line of sends.
#[derive(Debug)]
pub struct SendTurn {
    /// Resolved once the attachment has gone out or failed, so the next one
    /// may follow it.
    pub done: tokio::sync::oneshot::Sender<()>,
    /// Settles this attachment's send against the reader's cancel.
    pub gate: crate::model::UploadGate,
}

/// The window's word that it no longer wants a search of the chat list it
/// asked for: the text changed, so the scan stops inside SQLite rather than
/// holding the account's worker, and the search typed after it, for seconds
/// over a long history.
#[derive(Clone, Debug, Default)]
pub struct SearchTicket(Arc<std::sync::atomic::AtomicBool>);

impl SearchTicket {
    /// Stops the search, or keeps it from starting.
    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub enum Command {
    /// A command that counts as a send going out until it has been applied
    /// ([`Sending`]): one the window asked for, from the moment it did, and
    /// the answer to one.
    UnderWay {
        command: Box<Command>,
        under_way: SendUnderWay,
    },
    FetchBlocklist,
    SetBlocked {
        chat: ChatId,
        blocked: bool,
    },
    /// Internal replies from the library, bound to the requesting session.
    BlocklistFetched {
        generation: u64,
        result: Result<Vec<ChatId>, ()>,
    },
    BlockedSet {
        generation: u64,
        chat: ChatId,
        blocked: bool,
        result: Result<(), ()>,
    },
    RefreshPoll {
        chat: ChatId,
        message: String,
    },
    PollHistoryFailed {
        chat: ChatId,
        message: String,
        requested: std::time::Instant,
    },
    CreatePoll {
        chat: ChatId,
        draft: PollDraft,
    },
    PollCreated {
        chat: ChatId,
        draft: PollDraft,
        result: Result<CreatedPoll, String>,
    },
    VotePoll {
        chat: ChatId,
        message: String,
        choices: Vec<usize>,
    },
    PollVoted {
        chat: ChatId,
        message: String,
        choices: Vec<usize>,
        at: i64,
        result: Result<String, String>,
    },
    PollDecoded {
        vote: crate::archive::PollVote,
        choices: Option<Vec<usize>>,
    },
    SendText {
        chat: ChatId,
        text: String,
        quoting: Option<crate::model::ReplyTarget>,
        mentions: Vec<String>,
        /// A preview built here for the first link in `text`.
        preview: Option<crate::model::ComposedPreview>,
    },
    /// Reads the page behind a link in the composer; answered by
    /// [`Event::LinkPreview`]. A newer request replaces an unfinished one.
    FetchLinkPreview {
        url: String,
    },
    SendLocation {
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Sends contact cards in one message.
    SendContacts {
        chat: ChatId,
        contacts: Vec<crate::contact_card::ContactCard>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    ReplyInteractive {
        chat: ChatId,
        message: String,
        button: usize,
        choice: Option<usize>,
    },
    /// Forwards archived messages to each chat in `to_chats`, oldest first.
    /// The whole batch is refused when it names more chats than
    /// [`forward_limit`](crate::model::forward_limit) allows for these messages.
    Forward {
        from_chat: ChatId,
        messages: Vec<String>,
        to_chats: Vec<ChatId>,
    },
    /// Sends a message of ours that reads "Not sent" again, under its own
    /// id, by the person's click.
    RetrySend {
        chat: ChatId,
        id: String,
    },
    /// Asks how many chats these messages may be forwarded to at once,
    /// answered with [`Event::ForwardLimit`].
    ForwardLimit {
        from_chat: ChatId,
        messages: Vec<String>,
    },
    /// Updates our typing state in a chat.
    Composing {
        chat: ChatId,
        composing: bool,
    },
    SetChatExportAllowed(bool),
    ExportChat {
        request: u64,
        chat: ChatId,
        include_media: bool,
        /// Where the Save as dialog opens: the last folder saved to.
        folder: Option<PathBuf>,
    },
    CancelChatExport,
    ChatExportTarget {
        request: u64,
        include_media: bool,
        target: Option<PathBuf>,
    },
    ChatExportProgress {
        request: u64,
        counts: crate::archive::chat_export::Counts,
    },
    ChatExportFinished {
        request: u64,
        result: Result<Option<(PathBuf, crate::archive::chat_export::Counts)>, String>,
    },
    /// Stores the open chat's unsent text, so it survives a restart.
    /// `unlinks` is `Account::unlinks` when it was written: the worker drops
    /// one from a link that has since ended, as it does an `AssistantDraft`.
    SaveDraft {
        chat: ChatId,
        text: String,
        unlinks: u64,
    },
    /// Stores the chat's draft as an assistant wrote it: the text and its
    /// mark go in together, so the archive never holds the text without the
    /// mark and its link waits for the person, after a restart too.
    /// `unlinks` is `Account::unlinks` when it was written: the worker drops
    /// one from a link that has since ended (`Worker::same_link`). `reply`,
    /// when there is one, hears how it went, waking the window.
    AssistantDraft {
        chat: ChatId,
        text: String,
        unlinks: u64,
        reply: Option<std::sync::mpsc::Sender<DraftStored>>,
    },
    /// The person looked at the chat's draft: its mark as an assistant's goes.
    DraftReviewed {
        chat: ChatId,
    },
    /// Marks a visible chat read and optionally sends receipts.
    MarkRead {
        chat: ChatId,
        receipts: bool,
    },
    /// Marks a chat with nothing pending as unread, here and on the phone.
    MarkUnread(ChatId),
    /// Follows one of our group messages' receipts while "Message info" is
    /// open, or stops following with `None`.
    WatchReceipts(Option<(ChatId, String)>),
    /// Result of a private read-state update to the other linked devices.
    ReadSyncFinished {
        chat: ChatId,
        through: i64,
        success: bool,
    },
    /// Result of an unread mark sent to the other linked devices, keyed by
    /// when the mark was made.
    UnreadSyncFinished {
        chat: ChatId,
        marked_at: i64,
        success: bool,
    },
    /// Loads archived chat messages before an optional boundary.
    LoadChat {
        chat: ChatId,
        before: Option<PageKey>,
    },
    /// Asks for one chat's active pins, for the line under its header.
    LoadPins(ChatId),
    /// Requests messages before the archive's earliest message. `explicit`
    /// marks a request the reader made by scrolling to the top: only those
    /// report a phone that did not answer, since automatic requests (short
    /// or empty chats) are often legitimately left unanswered.
    FetchOlder {
        chat: ChatId,
        explicit: bool,
    },
    /// Requests phone history immediately before an archived message to repair
    /// gaps or ordering inside an already loaded conversation.
    ReloadHistory {
        chat: ChatId,
        message: String,
    },
    /// Whether the background may fetch older history, and the chat the reader
    /// has open, so it is asked for its older messages first.
    SetHistoryPrefetch {
        on: bool,
        focused: Option<ChatId>,
    },
    /// A page of the chat's photos and playable videos, answered by
    /// `Event::ChatMedia`. `None` asks for the newest page; `around` centres it
    /// on one message, so a viewer opened on a photo older than the newest
    /// page still has an album to step through. Any view that lists a chat's
    /// photos and clips (the viewer's album, a chat's media panel) asks this
    /// way and tells its answer apart by `chat` and `around`.
    LoadChatMedia {
        chat: ChatId,
        around: Option<String>,
    },
    Download {
        /// Asked for by the reader: no size limit, a deadline that grows
        /// with the file.
        manual: bool,
        card: Option<usize>,
        chat: ChatId,
        message: String,
    },
    /// Downloads a motion photo's clip.
    DownloadMotion {
        chat: ChatId,
        message: String,
    },
    /// Requests a profile picture; `full` selects the info-dialog size.
    /// `force` asks WhatsApp even when the cached copy is still fresh.
    FetchAvatar {
        id: String,
        full: bool,
        force: bool,
    },
    /// Loads archived messages from `id` through the current page.
    LoadUntil {
        chat: ChatId,
        id: String,
        before: PageKey,
    },
    /// Searches visible archived message text, unless the window cancels
    /// `ticket` first.
    SearchMessages {
        query: String,
        ticket: SearchTicket,
    },
    /// Searches one chat, optionally inside a Unix-second day range.
    SearchChatMessages {
        chat: ChatId,
        query: String,
        from: Option<i64>,
        until: Option<i64>,
    },
    /// Stars or unstars one archived message.
    SetStar {
        chat: ChatId,
        message: String,
        starred: bool,
    },
    /// Asks for the starred messages.
    LoadStarred,
    /// Result of a star or unstar request.
    Starred {
        chat: ChatId,
        message: String,
        starred: bool,
        /// Which attempt this answer belongs to. A later click or a phone
        /// update wins, and this answer is ignored.
        generation: u64,
        /// The account that asked. A request that outlives its account must
        /// not write the next one, whose generations start over.
        session: u64,
        result: Result<(), String>,
    },
    /// Lists one chat's pictures, videos, documents and links for the info
    /// panel. `request` comes back with the answer, so a late answer to an
    /// earlier request is told apart from the one being waited for.
    ListChatShared {
        chat: ChatId,
        request: u64,
    },
    /// Creates an archive chat before its first message is sent.
    EnsureChat {
        chat: ChatId,
        name: String,
    },
    /// Internal: the id a phone-history request went out under, which the
    /// phone's answer names. `serial` is the worker's number for the request.
    OlderSent {
        chat: ChatId,
        serial: u64,
        request: String,
    },
    /// Internal result for a failed phone-history request.
    OlderFailed {
        chat: ChatId,
        serial: u64,
        error: String,
    },
    /// Internal group-metadata failure.
    GroupInfoFailed {
        chat: ChatId,
        request_generation: u64,
        /// Whether the server refusal is permanent.
        permanent: bool,
    },
    EditText {
        chat: ChatId,
        id: String,
        text: String,
        mentions: Vec<String>,
    },
    /// Internal: the id an edit sent from here went out under.
    EditSent {
        chat: ChatId,
        id: String,
        edit: String,
        session: u64,
    },
    /// Internal: WhatsApp's answer to an edit sent from here. The archive
    /// takes the new text only once WhatsApp accepts it.
    EditSettled {
        chat: ChatId,
        id: String,
        /// Orders edits sent from here, so a late answer to an older one
        /// cannot replace a newer one.
        generation: u64,
        accepted: Result<(crate::model::Content, Vec<crate::model::MentionRef>), String>,
    },
    Revoke {
        chat: ChatId,
        id: String,
    },
    /// Internal: WhatsApp accepted our revoke of `id`, so its cached `files`
    /// and original protobuf may go.
    RevokeAccepted {
        chat: ChatId,
        id: String,
        files: Vec<std::path::PathBuf>,
    },
    /// Internal: WhatsApp refused our revoke of `id`; `restore` is the
    /// content (and edited flag) it showed before.
    RevokeFailed {
        chat: ChatId,
        id: String,
        restore: Option<(crate::model::Content, bool)>,
        error: String,
    },
    DeleteLocal {
        chat: ChatId,
        id: String,
    },
    /// Completion of the account's deletion sync, before removing our copy.
    MessageDeletedForMe {
        generation: u64,
        chat: ChatId,
        id: String,
        outcome: MessageRemovalOutcome,
    },
    /// Selects files with the desktop picker for the composer. `documents`
    /// stages them to go as documents, pictures included. `unlinks` is the
    /// interface's `Account::unlinks` as it opened, and comes back with the
    /// files: a picker left open across an unlink stages nothing in the next
    /// link.
    PickFiles {
        chat: ChatId,
        documents: bool,
        unlinks: u64,
    },
    /// Sends files with the caption on the first.
    SendFiles {
        chat: ChatId,
        paths: Vec<PathBuf>,
        /// Sends every file as a document with its original bytes, instead
        /// of turning pictures, videos and audio into media messages.
        documents: bool,
        /// Sends the one supported photo as a WhatsApp view-once message.
        view_once: bool,
        caption: Option<String>,
        mentions: Vec<String>,
        /// The message the first file replies to.
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Sends a clipboard image as straight-alpha RGBA.
    SendImage {
        chat: ChatId,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        /// Sends this pasted picture as a WhatsApp view-once message.
        view_once: bool,
        caption: Option<String>,
        mentions: Vec<String>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Syncs chat mute state. `Some(0)` is indefinite and `None` unmutes.
    SetMuted(ChatId, Option<i64>),
    /// Locks or unlocks a chat (the locked folder).
    SetLocked(ChatId, bool),
    /// Creates a label; the worker owns the clock for its id.
    CreateLabel {
        name: String,
        color_hex: String,
    },
    /// Renames and recolours a label.
    UpdateLabel {
        id: String,
        name: String,
        color_hex: String,
    },
    /// Deletes a label and takes it off every chat.
    DeleteLabel(String),
    /// Replaces the labels of one chat.
    SetChatLabels {
        chat: ChatId,
        labels: Vec<String>,
    },
    /// Normalizes, encodes, and sends mono 48 kHz push-to-talk audio.
    SendVoice {
        chat: ChatId,
        samples: Vec<f32>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Places a 1:1 call, or starts a call in a group for a group chat, offering video from the
    /// first frame when asked.
    ///
    /// `generation` is the one the window already drew the call under, and `cancel` is set when
    /// the reader hangs up before the offer has gone out, so the peer is never rung for it.
    StartCall {
        chat: ChatId,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// Joins a call link by its token, with video for a video call's link. `generation` and
    /// `cancel` are what [`Command::StartCall`] carries.
    JoinCallLink {
        token: String,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    },
    /// Creates a call link for a video call or a voice call, answered by
    /// `Event::CallLinkCreated`.
    CreateCallLink {
        video: bool,
    },
    /// Answers the ringing incoming call with the real `<accept>`.
    ///
    /// `generation` is the call the window showed. The worker ignores the command when it holds
    /// another call: the one shown may have ended, and another begun ringing, before the worker
    /// read the command, and that one must not be picked up for it.
    AnswerCall {
        generation: u64,
    },
    /// Declines the ringing incoming call with the real `<reject>`, for the call `generation`
    /// names, as [`Command::AnswerCall`] does.
    DeclineCall {
        generation: u64,
    },
    /// Ends the call `generation` names, as [`Command::AnswerCall`] does.
    HangupCall {
        generation: u64,
    },
    /// Mutes or unmutes the current call's microphone through the engine.
    SetCallMuted(bool),
    /// Silences the call's speaker here, or lets it play again; the peer is not told.
    SetCallSpeakerMuted(bool),
    /// Turns the current call's camera on or off.
    SetCallCamera(bool),
    /// Rebinds the current call's microphone; `None` is the system default.
    SetCallMicrophone(Option<String>),
    /// Rebinds the current call's speaker; `None` is the system default.
    SetCallSpeaker(Option<String>),
    /// Switches the current call's camera node.
    SetCallCameraDevice(Option<String>),
    /// Lists the microphones, speakers and cameras the call screen offers.
    RefreshCallDevices,
    /// Reads the account's call entries for the Calls page.
    LoadCallLog,
    /// Reads the account's status updates for the Updates page.
    LoadStatuses,
    /// Posts a text status, painted on `background` (0xAARRGGBB). `attempt`
    /// comes back with the answer.
    SendStatusText {
        attempt: u64,
        text: String,
        background: u32,
    },
    /// Posts a picture status, `path` pointing at the picture; `caption` rides
    /// along with it.
    SendStatusImage {
        attempt: u64,
        path: PathBuf,
        caption: Option<String>,
    },
    /// Picks a picture for a status post with the desktop picker; `token`
    /// comes back with the answer, so a late pick cannot fill a newer draft.
    PickStatusImage {
        token: u64,
    },
    /// Marks one status viewed here and, when `receipts`, tells WhatsApp.
    MarkStatusViewed {
        id: String,
        sender: String,
        receipts: bool,
    },
    /// Downloads a status's picture or video from the post's stored
    /// protobuf: a video once the viewer shows it, either one again after a
    /// failure.
    FetchStatusMedia {
        id: String,
    },
    /// Sends `text` to the poster of status `id` in their own chat, quoting
    /// the status as the phone does. A refusal comes back as
    /// [`Event::StatusReplyRefused`].
    ReplyToStatus {
        id: String,
        text: String,
    },
    /// Internal: a status we posted went out, under `session`.
    StatusPosted {
        session: u64,
        attempt: u64,
        id: String,
        content: Content,
        background: Option<u32>,
    },
    /// Internal: a status picture or video finished downloading, or failed,
    /// under `session`.
    StatusDownloaded {
        session: u64,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal: posting a status failed, under `session`.
    StatusFailed {
        session: u64,
        attempt: u64,
        error: String,
    },
    /// Sends a played receipt for a voice message.
    MarkPlayed {
        chat: ChatId,
        message: String,
        sender: String,
        receipts: bool,
    },
    /// Sends a WebP sticker.
    SendSticker {
        chat: ChatId,
        path: PathBuf,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Saves a sticker file.
    SaveSticker {
        path: PathBuf,
    },
    /// Internal: the phone received one favorite change, or refused it.
    FavoritePushed {
        hash: String,
        updated_at: i64,
        result: Result<Vec<u8>, String>,
    },
    /// Internal: every queued favorite change was sent.
    FavoritesPushed,
    /// Internal: the one-time replay of the phone's favorites finished.
    FavoritesRecovered {
        complete: bool,
    },
    /// Internal: the one-time replay of the phone's contacts, for the first
    /// names saved before MultiZap kept them, finished.
    FirstNamesRecovered {
        complete: bool,
    },
    /// Internal: the names of bot chats, from their profiles; `failed` when
    /// the query failed and should be asked again on the next connection.
    BotNames {
        generation: u64,
        names: Vec<(String, String)>,
        failed: bool,
    },
    /// Internal: the one-time replay of the phone's stars, for those made
    /// before MultiZap followed them, finished.
    StarsRecovered {
        complete: bool,
    },
    /// Internal: a favorite from the phone finished downloading.
    FavoriteFetched {
        hash: String,
        result: Result<PathBuf, String>,
    },
    /// Takes a sticker out of Recent here and on the phone.
    RemoveRecentSticker {
        path: PathBuf,
    },
    /// Removes a saved sticker.
    ForgetSticker {
        path: PathBuf,
    },
    /// Imports a pack from a signal.art link.
    ImportStickerUrl {
        url: String,
    },
    /// Selects and imports a .wastickers or zip archive.
    PickStickerArchive,
    /// Asks for an audio file to use as a notification sound.
    PickNotificationSound {
        mention: bool,
    },
    /// Stores a chat's own notification sound.
    SetChatSound {
        chat: ChatId,
        sound: Option<crate::settings::NotificationSound>,
    },
    /// Asks for an audio file for one chat's notifications.
    PickChatSound(ChatId),
    /// Stores a chat's own voice message speed.
    SetChatVoiceSpeed {
        chat: ChatId,
        speed: Option<f32>,
    },
    /// Changes a chat's disappearing-message timer; `0` turns it off.
    SetDisappearingTimer {
        chat: ChatId,
        seconds: u32,
    },
    /// Internal: a disappearing-timer change went out. `Ok` carries the sent
    /// message's id and setting time, whose server ack decides whether the
    /// timer is written. `session` identifies the account this completion
    /// belongs to.
    TimerSet {
        chat: ChatId,
        session: u64,
        seconds: u32,
        result: Result<(String, i64), String>,
    },
    /// Asks for a folder for new downloads.
    PickDownloadFolder,
    /// Asks for a wallpaper image and copies it into the state directory.
    PickWallpaperImage,
    /// Deletes the copied wallpaper image.
    RemoveWallpaperImage,
    /// Asks for a font file and copies it into `folder`, MultiZap's own for
    /// every account.
    PickFontFile {
        folder: std::path::PathBuf,
    },
    /// Changes our display name and About text; `None` keeps the current one.
    SetProfile {
        name: Option<String>,
        about: Option<String>,
    },
    /// Asks for a picture and makes it our profile picture.
    PickProfilePicture,
    /// Internal: a picked picture, cropped and encoded as JPEG.
    SetProfilePicture(Vec<u8>),
    /// Renames a group on WhatsApp, for everyone in it.
    SetGroupName {
        chat: ChatId,
        name: String,
    },
    /// Changes a group's description on WhatsApp; empty removes it.
    SetGroupDescription {
        chat: ChatId,
        description: String,
    },
    /// Asks for a picture and makes it the group's photo.
    PickGroupPicture(ChatId),
    /// Sets the group's photo to a JPEG, or removes it with `None`.
    SetGroupPicture {
        chat: ChatId,
        jpeg: Option<Vec<u8>>,
    },
    /// Asks for a picture for a group being created, and answers with
    /// `Event::NewGroupPicture`: cropped and encoded as a group photo is.
    PickNewGroupPicture,
    /// Creates a group with us as its admin, answered by `Event::GroupCreated`.
    /// `members` are canonical chat ids; `picture` a staged JPEG from
    /// `PickNewGroupPicture`, set once the group exists.
    CreateGroup {
        request: u64,
        subject: String,
        members: Vec<ChatId>,
        picture: Option<std::path::PathBuf>,
    },
    /// Internal: WhatsApp answered `CreateGroup`.
    GroupCreated {
        request: u64,
        result: Result<CreatedGroup, crate::new_group::CreateFailure>,
        picture: Option<std::path::PathBuf>,
    },
    /// Asks for a group's invite link, answered by `Event::GroupInviteLink`;
    /// `reset` revokes the old link first, for admins.
    GroupInviteLink {
        chat: ChatId,
        reset: bool,
    },
    /// Adds people to a group, answered by `Event::GroupMembersAdded`.
    /// `members` are canonical chat ids.
    AddGroupMembers {
        chat: ChatId,
        members: Vec<ChatId>,
    },
    /// Changes one of a group's permissions, for its admins: `members`
    /// true lets every member (for approval, turns it on).
    SetGroupPermission {
        chat: ChatId,
        permission: crate::group_admin::Permission,
        members: bool,
    },
    /// Makes a member an admin, dismisses one, or removes them.
    ChangeGroupMember {
        chat: ChatId,
        member: ChatId,
        change: crate::group_admin::MemberChange,
    },
    /// Internal: WhatsApp answered one of the group management commands.
    GroupManaged {
        chat: ChatId,
        answer: GroupAnswer,
    },
    /// Internal: WhatsApp answered a change to a group's name, photo or
    /// timer. `session` is the account session the change was sent under; a
    /// completion from a departed session is discarded.
    GroupEdited {
        chat: ChatId,
        edit: GroupEdit,
        session: u64,
        result: Result<(), String>,
    },
    /// Internal: the server accepted a profile change.
    ProfileSaved {
        name: Option<String>,
        about: Option<String>,
        picture: bool,
    },
    /// Where new downloads go; `None` is the cache.
    SetDownloadFolder(Option<std::path::PathBuf>),
    /// The microphone, speaker and camera picked in Settings, for the calls this account makes
    /// and answers from now on. A call already up keeps the devices it has.
    SetPreferredDevices(crate::settings::DevicePreferences),
    /// Whether archived chats stay archived when a new message arrives or is
    /// sent; when not, a new message unarchives the chat here.
    SetKeepChatsArchived(bool),
    /// The machine woke up from sleep: a link open across it can still look
    /// established while nothing arrives, so reconnect it now.
    Resumed,
    /// Asks where to save a copy of an attachment, then copies it there.
    SaveAttachmentAs {
        source: std::path::PathBuf,
        name: String,
        /// Where the dialog opens: the last folder saved to.
        folder: Option<PathBuf>,
    },
    /// The reader tried to open this message's attachment and its file is
    /// gone: finds it again or lets it download again.
    AttachmentMissing {
        chat: ChatId,
        message: String,
        card: Option<usize>,
        path: PathBuf,
    },
    /// Opens the log, or shows it in its folder, off the interface thread;
    /// only a failure reports back.
    OpenLog(PathBuf),
    /// Shows a downloaded attachment in its folder off the interface thread.
    ShowFileInFolder {
        chat: ChatId,
        message: String,
        path: PathBuf,
    },
    /// Asks for one folder, then saves every named attachment into it.
    SaveAttachments {
        files: Vec<(std::path::PathBuf, String)>,
        /// Where the dialog opens: the last folder saved to.
        folder: Option<PathBuf>,
    },
    /// Reads and decodes an image file off the UI thread for clipboard writing.
    PrepareClipboardImage(PathBuf),
    /// Deletes an imported pack directory.
    DeleteStickerPack {
        dir: PathBuf,
    },
    /// Internal pack-import result. An empty error means the picker was canceled.
    StickerPackImported {
        result: Result<String, String>,
    },
    /// Downloads a sticker pack shared in a chat so it can be viewed.
    ViewStickerPack {
        chat: ChatId,
        message: String,
    },
    /// Internal: a shared sticker pack finished downloading.
    StickerPackViewed {
        result: Result<(StickerPack, String), String>,
    },
    /// Copies a viewed pack into the packs here.
    AddStickerPack {
        dir: PathBuf,
        name: String,
    },
    /// Sends a pack as a WhatsApp sticker pack message.
    SendStickerPack {
        chat: ChatId,
        dir: PathBuf,
    },
    /// Chooses a picture to make a sticker from.
    PickStickerPicture,
    /// Internal: the chosen picture, its size, and whether it has see-through
    /// pixels; or an empty error when the choice was cancelled.
    StickerPicturePicked {
        result: Result<(PathBuf, u32, u32, bool), String>,
    },
    /// Makes a sticker from a picture, then adds it to favorites or, with a
    /// chat, sends it there.
    MakeSticker {
        source: PathBuf,
        crop: crate::model::StickerCrop,
        transparent: bool,
        emojis: Vec<String>,
        chat: Option<ChatId>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Internal: a made sticker, and where it goes.
    StickerMade {
        result: Result<PathBuf, String>,
        chat: Option<ChatId>,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Builds a bounded pasted-picture preview away from the UI thread.
    PreparePicturePreview {
        target: crate::app::AttachmentId,
        width: usize,
        height: usize,
        rgba: Arc<Vec<u8>>,
    },
    /// Internal: the bounded preview produced by a blocking worker.
    PicturePreviewReady {
        target: crate::app::AttachmentId,
        image: Option<egui::ColorImage>,
    },
    /// Reads a staged video's frame, size, length and how it will go.
    PrepareVideoPreview {
        target: crate::app::AttachmentId,
        path: PathBuf,
    },
    /// Internal: what a blocking worker found of a staged video.
    VideoPreviewReady {
        target: crate::app::AttachmentId,
        preview: Option<Box<crate::outgoing_video::Preview>>,
    },
    /// Reads a staged picture's size, so the cropper can open on it.
    InspectPicture {
        target: crate::app::AttachmentId,
        path: PathBuf,
    },
    /// Internal: the inspected picture's size, or why it could not be read.
    PictureInspected {
        target: crate::app::AttachmentId,
        result: Result<(u32, u32), String>,
    },
    /// Turns and crops a staged picture, writing the result beside the media
    /// cache so it can be sent in place of the original.
    ApplyPictureEdit {
        target: crate::app::AttachmentId,
        source: crate::model::PictureSource,
        width: u32,
        height: u32,
        crop: crate::model::PictureCrop,
        turns: u8,
    },
    /// Internal: the edited picture, ready to replace the staged attachment.
    PictureEdited {
        target: crate::app::AttachmentId,
        result: Result<PathBuf, String>,
    },
    /// Creates an empty local sticker pack under the given name.
    CreateStickerPack {
        name: String,
    },
    /// Files a sticker into a local pack by its content, or takes it out.
    /// The sticker's own file stays where it is.
    SetStickerPack {
        pack: PathBuf,
        sticker: PathBuf,
        member: bool,
    },
    /// Saves a name through contact sync. `first_name` is the short display
    /// name; `to_phone` also adds it to the phone's address book.
    SaveContact {
        id: String,
        full_name: String,
        first_name: Option<String>,
        to_phone: bool,
    },
    /// Internal contact-save result.
    ContactSaved {
        generation: u64,
        id: String,
        name: String,
        first_name: Option<String>,
        error: Option<String>,
    },
    /// Checks a number, optionally saves it, and opens its chat.
    NewContact {
        request: u64,
        phone: String,
        full_name: Option<String>,
        first_name: Option<String>,
        to_phone: bool,
    },
    /// Internal number-lookup result.
    ContactChecked {
        generation: u64,
        request: u64,
        phone: String,
        full_name: Option<String>,
        first_name: Option<String>,
        to_phone: bool,
        /// The number WhatsApp has the account under, which can differ from `phone`; `None`
        /// when the number is not on WhatsApp.
        registered: Result<Option<String>, String>,
    },
    /// Downloads and sends a GIF as a short looping video.
    SendGif {
        chat: ChatId,
        gif: Gif,
        quoting: Option<crate::model::ReplyTarget>,
    },
    /// Searches GIPHY or lists trending results for an empty query.
    SearchGifs {
        query: String,
        key: crate::model::Secret,
        offset: usize,
        request: u64,
    },
    /// Downloads one GIF result's animated preview when its tile shows.
    FetchGifAnimation {
        id: String,
        url: String,
        extension: String,
    },
    /// Loads recent and saved stickers for the picker.
    RecentStickers,
    React {
        chat: ChatId,
        message: String,
        emoji: String,
    },
    /// Internal: how sending reaction `generation` to `message` went.
    ReactionSent {
        chat: ChatId,
        message: String,
        generation: u64,
        emoji: String,
        error: Option<String>,
    },
    SetArchived(ChatId, bool),
    Archived {
        chat: ChatId,
        archived: bool,
        at: i64,
        request: u64,
        result: Result<(), ()>,
    },
    /// Leaves a group or channel. `archive` also hides the chat in Archived.
    LeaveGroup {
        chat: ChatId,
        archive: bool,
    },
    /// The phone's answer to a `LeaveGroup`, from the task that asked it,
    /// under the account session that asked.
    GroupLeft {
        chat: ChatId,
        session: u64,
        result: Result<(), String>,
    },
    /// Deletes a chat on the phone, then here once the phone agreed.
    DeleteChat(ChatId),
    /// Whether the phone deleted a chat requested through `DeleteChat`.
    ChatDeleted {
        chat: ChatId,
        deleted: bool,
        through: i64,
    },
    /// Clears a chat's messages on the phone, then here once the phone
    /// agreed. The chat itself stays.
    ClearChat(ChatId),
    /// Whether the phone cleared a chat requested through `ClearChat`.
    ChatCleared {
        chat: ChatId,
        cleared: bool,
        through: i64,
    },
    SetPinned(ChatId, bool),
    /// Pins or unpins one message for everyone in the chat.
    SetMessagePinned {
        chat: ChatId,
        message: String,
        pinned: bool,
    },
    /// Result of a pin or unpin request.
    MessagePinned {
        chat: ChatId,
        message: String,
        pinned: bool,
        /// When the click was made. An older answer cannot overwrite a newer one.
        at: i64,
        /// Which attempt this answer belongs to.
        generation: u64,
        /// The link the request was sent on: an answer that outlives a
        /// logout must not write the next account's archive.
        session: u64,
        expires_at: i64,
        result: Result<(), String>,
    },
    /// Marks a chat as a favorite, or removes the mark, here and on the phone.
    SetFavorite(ChatId, bool),
    /// The phone answered a favorites list sent at `at` holding the queued
    /// changes up to `through`.
    FavoritesSent {
        through: i64,
        at: i64,
        success: bool,
    },
    PairWithPhone(String),
    /// Unlinks the device remotely and locally.
    Unlink,
    /// Unlinks this account and deletes its local folders.
    RemoveAccount,
    Reconnect,
    /// Starts a fresh WhatsApp client over the same device store, for a link
    /// the library ended for good (a spent QR-only pairing) and that a
    /// reconnect therefore cannot revive.
    Relink,
    /// The interface applied this account's unlink and counted it in
    /// `Account::unlinks`. Commands reach the worker in the order they were
    /// sent, so every [`Event::SendRefused`] for a command queued before this
    /// one carries the old count, and the interface restores nothing from it
    /// into the next link.
    Unlinked,
    /// Use this proxy setting and reconnect. Empty follows the environment.
    SetProxy(crate::model::Secret),
    /// The language of the worker's own words to the person: file dialog
    /// titles and failure texts. A worker starts in it; this follows a change.
    SetLocale(crate::i18n::Locale),
    /// Sets aside an unreadable archive and the linked session, then starts
    /// over with a new archive and a new link.
    StartOverArchive,
    /// Whether the person is looking at MultiZap. While they are not, the
    /// linked phone keeps receiving push notifications.
    SetOnline(bool),
    Shutdown,
    /// Internal send result.
    Sent {
        chat: ChatId,
        id: String,
        error: Option<String>,
    },
    /// Internal attachment-download result, under `session`.
    Downloaded {
        session: u64,
        card: Option<usize>,
        chat: ChatId,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal motion-clip download result.
    MotionDownloaded {
        chat: ChatId,
        id: String,
        result: Result<PathBuf, String>,
    },
    /// Internal recent-sticker download result.
    StickerFetched {
        hash: String,
        result: Result<PathBuf, String>,
    },
    /// Internal profile-picture result, under `session`.
    AvatarFetched {
        session: u64,
        id: String,
        full: bool,
        path: Option<PathBuf>,
    },
    /// Internal retryable profile-picture failure, under `session`.
    AvatarFailed {
        session: u64,
        id: String,
        full: bool,
        force: bool,
        /// The failed attempt's number, which the retry counts.
        attempt: u32,
    },
    /// Internal account about-text result.
    MeInfo {
        about: Option<String>,
    },
    /// Internal GIPHY result.
    GifResults {
        query: String,
        offset: usize,
        request: u64,
        results: Result<GifPage, GifError>,
    },
    /// Internal GIF animated-preview result.
    GifAnimated {
        id: String,
        path: Option<PathBuf>,
    },
    /// Measures this account's media cache for Settings, answered by
    /// `Event::StorageStats` with the same `token`.
    LoadStorageStats {
        token: u64,
    },
    /// Deletes the files in this account's media cache, never the archive,
    /// so attachments download again when viewed. Answered like
    /// `LoadStorageStats`, with `cleared` set.
    ClearMediaCache {
        token: u64,
    },
    /// Internal: a measurement made off the runtime, after a clear when
    /// `cleared`.
    StorageMeasured {
        stats: Option<StorageStats>,
        token: u64,
        cleared: bool,
    },
    /// Internal file-picker result.
    Picked {
        chat: ChatId,
        paths: Vec<PathBuf>,
        documents: bool,
        unlinks: u64,
    },
    /// Internal uploaded attachment ready for archiving and sending.
    Outbound {
        chat: ChatId,
        row: Box<Message>,
        raw: Vec<u8>,
        /// Its place in the chat's line, for an attachment that waits for the
        /// one staged before it.
        turn: Option<SendTurn>,
        /// The linked session it was asked for in: after a sign-out it is
        /// dropped, never archived or sent from the account linked next.
        generation: u64,
        /// What goes back to the window should it not go out after all.
        returned: Returned,
    },
    /// Internal: an attachment's upload (or its encoding, or reading its
    /// file) failed, so it goes back to the window with `error`, already in
    /// the reader's language.
    UploadFailed {
        chat: ChatId,
        returned: Returned,
        error: String,
    },
    /// Phone numbers a group's metadata named, as (privacy id, number).
    LearnNumbers(Vec<(String, String)>),
    /// Internal send audience. The sender waits for it to be archived.
    GroupRecipients {
        chat: ChatId,
        id: String,
        recipients: Vec<String>,
        lids: Vec<(String, String)>,
        stored: tokio::sync::mpsc::UnboundedSender<bool>,
    },
    /// Internal group metadata result.
    GroupInfo {
        chat: ChatId,
        /// Metadata request operation that produced this reply.
        request_generation: u64,
        name: Option<String>,
        description: String,
        /// Description notice generation when this metadata was requested.
        description_generation: u64,
        participants: Vec<String>,
        read_only: bool,
        ephemeral_expiration: Option<u32>,
        ephemeral_setting_timestamp: Option<i64>,
        /// The chat's leave generation when this metadata was asked for. A
        /// snapshot older than a confirmed leave cannot undo it.
        leave_generation: u64,
        /// Whether only admins may edit the group's name and photo.
        info_locked: bool,
        /// Whether we are an admin of the group.
        admin: bool,
        /// The chat's rename generation when this metadata was asked for. A
        /// snapshot older than a rename made here cannot restore the old name.
        subject_generation: u64,
        /// The group's permissions and admins.
        settings: crate::model::GroupSettings,
        /// The chat's management generation when this metadata was asked
        /// for. A snapshot older than a permission or member change made here
        /// cannot undo it.
        settings_generation: u64,
    },
    /// Refreshes WhatsApp Communities and their linked subgroups from WhatsApp.
    RefreshCommunities,
    /// Internal community hierarchy metadata learned from `fetch_metadata`.
    GroupCommunityMeta {
        chat: ChatId,
        request_generation: u64,
        parent_group_jid: Option<ChatId>,
        is_parent_group: bool,
        is_default_sub_group: bool,
    },
    /// Internal result of refreshing participating communities and their subgroups.
    CommunitiesLoaded {
        session: u64,
        generation: u64,
        /// Each participating community paired with whether its subgroup list
        /// was fetched successfully (`false` preserves cached subgroups).
        communities: Vec<(crate::model::CommunityInfo, bool)>,
    },
    /// Internal failure when participating communities could not be refreshed.
    CommunitiesRefreshFailed {
        session: u64,
        generation: u64,
        error: String,
    },
    /// Joins a subgroup inside a community.
    JoinCommunitySubgroup {
        community: ChatId,
        subgroup: ChatId,
    },
    /// Creates a community with us as its admin and links `groups` (chat ids
    /// of groups we run) to it, answered by `Event::CommunityCreated`.
    CreateCommunity {
        request: u64,
        name: String,
        description: Option<String>,
        groups: Vec<ChatId>,
    },
    /// Internal: WhatsApp answered `CreateCommunity`, for the account
    /// session that asked.
    CommunityCreated {
        session: u64,
        request: u64,
        result: Result<CreatedCommunity, crate::new_community::Failure>,
    },
    /// Internal result of joining a community subgroup.
    JoinSubgroupResult {
        session: u64,
        community: ChatId,
        subgroup: ChatId,
        result: Result<(), String>,
    },
    /// Internal pairing-code result.
    PairCode {
        result: Result<String, String>,
    },
    /// Internal account read-receipt setting.
    ReceiptsPrivacy {
        disabled: bool,
    },
    /// Full account privacy snapshot, or a failed fetch.
    AccountPrivacy {
        values: Vec<(crate::privacy::PrivacyKind, crate::privacy::PrivacyChoice)>,
        failed: bool,
    },
    /// Asks the phone for the account privacy snapshot again.
    FetchAccountPrivacy,
    /// Writes one account privacy category on the phone.
    SetAccountPrivacy {
        kind: crate::privacy::PrivacyKind,
        choice: crate::privacy::PrivacyChoice,
    },
    /// A confirmed SET for one category.
    AccountPrivacySaved {
        kind: crate::privacy::PrivacyKind,
    },
    /// A failed SET; the interface restores the last snapshot.
    AccountPrivacyFailed {
        kind: crate::privacy::PrivacyKind,
    },
    /// Internal: followed channels and whether each is muted on the server,
    /// from the query numbered `generation`.
    ChannelMutes {
        generation: u64,
        mutes: Vec<(String, bool)>,
    },
    /// Internal: every followed channel and the name the server gives it
    /// (blank when it has none), from the query numbered `generation`.
    ChannelNames {
        generation: u64,
        names: Vec<(String, String)>,
    },
    /// Internal: every followed channel and whether we own or administer it,
    /// from the query numbered `generation`.
    ChannelRoles {
        generation: u64,
        roles: Vec<(ChatId, bool)>,
    },
    /// Internal: whether we may post in one channel, read from its metadata
    /// for the account session `session`; `None` when it could not be read.
    ChannelRole {
        session: u64,
        chat: ChatId,
        admin: Option<bool>,
    },
    /// Internal: the pictures of followed channels, or `None` when the list
    /// could not be read, from the query numbered `generation`. An unlink
    /// moves the generation on, so a list read for the account that left is
    /// never filed for the next.
    ChannelPictures {
        generation: u64,
        list: Option<Vec<(ChatId, ChannelPicture)>>,
    },
    /// Looks up the group behind an invite code without joining.
    PreviewInvite(String),
    /// Joins the group behind an invite code.
    JoinInvite(String),
    /// Internal result of joining through an invite.
    InviteJoined {
        code: String,
        result: Result<(ChatId, bool), String>,
    },
    /// Ask GitHub whether a newer release exists.
    CheckForUpdates,
    InspectUpdate,
    DownloadUpdate {
        release: crate::updates::Release,
        source: crate::updates::Source,
    },
    InstallUpdate {
        prepared: Box<crate::updates::Prepared>,
        arguments: Vec<String>,
    },
    /// Reads the archive for an AI assistant (`multizap mcp`) and hands the
    /// answer to `reply`, waking the window. Only the archive: nothing goes
    /// to WhatsApp, not even a receipt.
    McpQuery {
        query: McpQuery,
        reply: std::sync::mpsc::Sender<McpAnswer>,
    },
    /// Files one tool call in the account's access log. `unlinks` is
    /// `Account::unlinks` when the call was made: one from a link that has
    /// since ended is dropped, since unlinking cleared that link's log.
    McpLogAccess {
        access: crate::archive::mcp_access::Access,
        unlinks: u64,
    },
    /// Hands the newest entries of the access log to the sender, after
    /// emptying the log first when `clear` is set.
    McpReadLog {
        clear: bool,
        reply: std::sync::mpsc::Sender<Vec<crate::archive::mcp_access::Access>>,
    },
}

/// What an AI assistant asked the archive for. The app has already checked
/// that the person shares the chats named here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpQuery {
    /// Up to `limit` messages of `chat` before `before`, or its newest. Not
    /// read at all once `deadline`, when the app stops waiting, has passed.
    Page {
        chat: ChatId,
        before: Option<McpBefore>,
        limit: usize,
        deadline: Instant,
    },
    /// Up to `limit` hits for `needle` in `chats`, inside the Unix-second
    /// range `from` (inclusive) to `until` (exclusive), counting only rows
    /// that match the text an assistant reads too (`mcp::search::read_text`):
    /// never inside a mention's number or a card named by a number. The
    /// search stops at `deadline`, when the app stops waiting for it, or
    /// after the worker's own `SEARCH_TIME`, whichever comes first, and
    /// answers `TimedOut`; one whose deadline passed before it started is
    /// not run.
    Search {
        chats: Vec<ChatId>,
        needle: String,
        from: Option<i64>,
        until: Option<i64>,
        limit: usize,
        deadline: Instant,
    },
}

/// Where a page for an assistant ends: the message after it, by its time
/// and the reference assistants know it by, which the worker matches
/// against the messages of that time with `refs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpBefore {
    pub timestamp: i64,
    pub message: String,
    pub refs: crate::mcp::policy::ChatRefs,
    pub account: String,
}

impl McpBefore {
    /// The id of the message among `ids`, all of `chat` and its time, that
    /// this names. The archive reads at most `IDS_AT_MOST` of them, as each
    /// costs a reference to compute.
    pub fn find(&self, chat: &str, ids: impl IntoIterator<Item = String>) -> Option<String> {
        ids.into_iter().find(|id| {
            crate::mcp::policy::same(
                self.refs.message(&self.account, chat, id).as_bytes(),
                self.message.as_bytes(),
            )
        })
    }
}

/// The archive's answer to an [`McpQuery`].
#[derive(Clone, Debug, PartialEq)]
pub enum McpAnswer {
    /// A page, oldest first; `complete` when nothing older is archived.
    Page {
        messages: Vec<Message>,
        complete: bool,
    },
    /// Hits, newest first; `truncated` when there were more than asked for.
    Hits {
        messages: Vec<Message>,
        truncated: bool,
    },
    /// MultiZap is still confirming which chats are locked.
    NotReady,
    /// The page's `before` names no message the chat still has.
    UnknownCursor,
    /// The page's chat is not filed, or is locked, in the archive: it
    /// answers as a chat that does not exist.
    NoChat,
    /// The archive could not be read.
    Failed,
    /// The search ran out of time and was stopped.
    TimedOut,
}

/// The worker's word on a [`Command::AssistantDraft`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftStored {
    /// The text and its mark are in the archive.
    Stored,
    /// The archive refused the write, which left it as it was.
    Failed,
    /// It was stamped with a link that has since ended, and was dropped
    /// unwritten.
    OtherLink,
}

#[derive(Debug)]
pub enum Event {
    Blocklist {
        state: crate::blocking::Blocklist,
        error: Option<crate::blocking::Failure>,
    },
    /// Apply a privacy-id mapping together with its chat locks and blocklist.
    BlocklistMapped {
        from: ChatId,
        to: ChatId,
        chats: Vec<Chat>,
        state: crate::blocking::Blocklist,
    },
    /// The phone's "Disable link previews", sent at start and on every change.
    LinkPreviewsDisabled(bool),
    /// What the page at `url` says about itself, or `None` when it said nothing.
    LinkPreview {
        url: String,
        preview: Option<crate::model::ComposedPreview>,
    },
    InteractiveReplyState {
        chat: ChatId,
        message: String,
        pending: bool,
    },
    PollCreated {
        chat: ChatId,
        error: Option<String>,
    },
    /// How many chats these messages may be forwarded to at once: one when
    /// any of them was forwarded many times, as on WhatsApp.
    ForwardLimit {
        from_chat: ChatId,
        messages: Vec<String>,
        limit: usize,
    },
    PollVoted {
        chat: ChatId,
        message: String,
        error: Option<String>,
    },
    Link(LinkStatus),
    /// Linked account identity.
    Me {
        id: String,
        /// Our privacy id (`@lid`), when known.
        lid: Option<String>,
        name: Option<String>,
        about: Option<String>,
    },
    /// Full chat list, newest first.
    Chats(Vec<Chat>),
    /// Every label in creation order. Chats carry the labels they wear.
    Labels(Vec<crate::model::Label>),
    /// Participating WhatsApp Communities and their linked subgroups.
    Communities(Vec<crate::model::CommunityInfo>),
    /// Failed attempt to refresh participating WhatsApp Communities.
    CommunitiesRefreshFailed(String),
    /// The communities were just read from WhatsApp itself and filed, after
    /// everything this account asked of it before: unlike `Communities`,
    /// which also comes from the archive, this answers whether a community
    /// whose creation went unanswered was made.
    CommunitiesRefreshed,
    /// `Command::CreateCommunity` finished: the community is filed and can
    /// be selected, and the communities are being read again.
    CommunityCreated {
        request: u64,
        result: Result<crate::new_community::Created, crate::new_community::Failure>,
    },
    /// Outcome of joining a community subgroup.
    SubgroupJoined {
        community: ChatId,
        subgroup: ChatId,
        error: Option<String>,
    },
    /// Unsent text stored for each chat, sent once at startup.
    Drafts(Vec<(ChatId, String)>),
    /// The stored drafts an assistant wrote that nobody has touched since,
    /// with their text, sent just before `Drafts`.
    AssistantDrafts(Vec<(ChatId, String)>),
    /// The starred messages of one chat, for the mark in the conversation.
    Stars {
        chat: ChatId,
        ids: Vec<String>,
    },
    /// A star that changed in the archive: one the server accepted for a
    /// click here (`local`), or one made on the phone or another device.
    StarChanged {
        chat: ChatId,
        message: String,
        starred: bool,
        local: bool,
    },
    /// The starred messages, newest star first.
    StarredList(Vec<crate::archive::Starred>),
    /// Messages in one chat matching a search, newest first, echoing the
    /// query and range asked for so a stale answer can be told apart.
    ChatHits {
        chat: ChatId,
        query: String,
        from: Option<i64>,
        until: Option<i64>,
        messages: Vec<Message>,
        /// Whether the archive held more matches than `messages` carries, so
        /// the pane can say so instead of dropping them silently.
        truncated: bool,
    },
    /// One chat's media, documents and links, newest first, for the info
    /// panel, or why they could not be listed.
    ChatShared {
        request: u64,
        result: Result<crate::model::ChatMedia, String>,
    },
    /// What the info panel lists for a chat changed in the archive: a
    /// picture, a video, a document or a linked text was filed, imported,
    /// edited, revoked or deleted, or the chat was cleared.
    ChatSharedChanged(ChatId),
    /// A page of a chat's photos and playable videos, oldest first, answering
    /// `Command::LoadChatMedia` with the `around` it was asked with.
    ChatMedia {
        chat: ChatId,
        around: Option<String>,
        items: Vec<crate::model::MediaItem>,
    },
    ChatUpdated(Box<Chat>),
    /// Active pins of one chat, for the line under its header.
    Pins {
        chat: ChatId,
        items: Vec<crate::archive::Pinned>,
    },
    /// A pin the server accepted, or refused, for one message.
    PinChanged {
        chat: ChatId,
        message: String,
        pinned: bool,
    },
    /// Chat messages in ascending order. `older` prepends them; `complete`
    /// means the archive has no earlier rows.
    Messages {
        chat: ChatId,
        messages: Vec<Message>,
        older: bool,
        complete: bool,
    },
    /// History toward a message (`Command::LoadUntil`) that could not be
    /// read, and why. It ends the chat's wait for older history as an empty
    /// older page does, and is one event so that the replied-message jump
    /// waiting on it says this error alone, never "not found" before it.
    HistoryUnavailable {
        chat: ChatId,
        error: String,
    },
    MessageUpdated(Box<Message>),
    ChatExportProgress {
        request: u64,
        counts: crate::archive::chat_export::Counts,
    },
    ChatExportFinished {
        request: u64,
        result: Result<Option<(PathBuf, crate::archive::chat_export::Counts)>, String>,
    },
    /// The account's media cache as measured, `None` when it could not be
    /// read. `cleared` says the cache was just emptied, so files the
    /// interface still points into it are gone.
    StorageStats {
        stats: Option<StorageStats>,
        token: u64,
        cleared: bool,
    },
    /// Files selected for the composer, to go as documents when `documents`,
    /// under the `unlinks` their `Command::PickFiles` carried.
    Picked {
        chat: ChatId,
        paths: Vec<PathBuf>,
        documents: bool,
        unlinks: u64,
    },
    /// Live incoming message, for desktop notification when `notify` and
    /// for ending its sender's typing state either way.
    Incoming {
        chat: ChatId,
        message: Box<Message>,
        /// Whether it should raise a notification: unread, and not replayed
        /// during history sync.
        notify: bool,
    },
    Contacts(Vec<Contact>),
    /// Message search results with their query, newest first.
    SearchHits {
        query: String,
        messages: Vec<Message>,
    },
    Typing {
        chat: ChatId,
        sender: String,
        activity: Option<ChatActivity>,
    },
    Presence {
        id: String,
        online: bool,
        last_seen: Option<i64>,
    },
    Avatar {
        id: String,
        full: bool,
        path: Option<PathBuf>,
    },
    MessageDeleted {
        chat: ChatId,
        id: String,
    },
    /// A chat was deleted here or on a linked device.
    ChatRemoved {
        chat: ChatId,
    },
    /// A chat's messages were cleared while the chat itself stays.
    ChatCleared {
        chat: ChatId,
        through: i64,
    },
    /// GIF search results or failure.
    Gifs {
        query: String,
        offset: usize,
        request: u64,
        results: Result<GifPage, GifError>,
    },
    /// A GIF result's animated preview finished downloading.
    GifAnimated {
        id: String,
        path: Option<PathBuf>,
    },
    /// A picture chosen for the sticker maker: its file, size, and whether it
    /// has see-through pixels.
    StickerPicture {
        path: PathBuf,
        width: u32,
        height: u32,
        transparent: bool,
    },
    /// Bounded preview pixels; only the UI uploads the texture.
    PicturePreviewReady {
        target: crate::app::AttachmentId,
        image: Option<egui::ColorImage>,
    },
    /// What a staged video shows and how it will go; `None` for one that
    /// could not be read.
    VideoPreviewReady {
        target: crate::app::AttachmentId,
        preview: Option<Box<crate::outgoing_video::Preview>>,
    },
    /// A staged picture's size, so the cropper can open on it.
    PictureInspected {
        target: crate::app::AttachmentId,
        result: Result<(u32, u32), String>,
    },
    /// An edited picture, ready to replace the staged attachment, or why it
    /// could not be written.
    PictureEdited {
        target: crate::app::AttachmentId,
        result: Result<PathBuf, String>,
    },
    /// A shared sticker pack, ready to view, with its publisher; or why it
    /// could not be opened.
    StickerPackPreview(Result<(StickerPack, String), String>),
    /// Favorite stickers, packs, recent stickers, and stickers others sent,
    /// for the picker, with the emojis each sticker is tagged with.
    Stickers {
        favorites: Vec<PathBuf>,
        packs: Vec<StickerPack>,
        recent: Vec<PathBuf>,
        received: Vec<PathBuf>,
        emojis: std::collections::HashMap<PathBuf, Vec<String>>,
    },
    Media {
        card: Option<usize>,
        chat: ChatId,
        message: String,
        result: Result<PathBuf, String>,
    },
    /// How far an attachment download has got, for its ring.
    DownloadProgress {
        chat: ChatId,
        message: String,
        percent: u8,
    },
    /// How far a file being sent has gone out, for the strip above the
    /// composer, and roughly how many seconds the rest takes. The first one,
    /// at 0, comes before it is prepared.
    UploadProgress {
        id: u64,
        gate: crate::model::UploadGate,
        chat: ChatId,
        name: String,
        percent: u8,
        seconds_left: Option<u32>,
    },
    /// The upload with this id is over, sent or not.
    UploadEnded {
        id: u64,
    },
    /// A motion photo's clip finished downloading, or failed.
    Motion {
        chat: ChatId,
        message: String,
        result: Result<PathBuf, String>,
    },
    /// Link-time history sync state.
    Syncing(bool),
    /// Reported history-sync percentage.
    SyncProgress(u32),
    /// Phone-history result. `more` indicates whether another request may help.
    /// `silent` marks a background page the reader did not ask for, which must
    /// not count against the phone's answers.
    OlderFetched {
        chat: ChatId,
        more: bool,
        silent: bool,
    },
    /// Whether account privacy disables direct-chat read receipts.
    ReceiptsPrivacy {
        disabled: bool,
    },
    /// Account privacy snapshot from the phone, or a failed fetch.
    AccountPrivacy {
        values: Vec<(crate::privacy::PrivacyKind, crate::privacy::PrivacyChoice)>,
        failed: bool,
    },
    /// A confirmed SET for one category.
    AccountPrivacySaved {
        kind: crate::privacy::PrivacyKind,
    },
    /// A failed SET.
    AccountPrivacyFailed {
        kind: crate::privacy::PrivacyKind,
    },
    /// How many chats this account may pin: more with WhatsApp Plus.
    PinLimit(usize),
    /// The followed message's receipts, sent when following starts and
    /// whenever one arrives.
    Receipts(crate::model::MessageReceipts),
    /// An audio file chosen for one chat's notifications.
    ChatSoundPicked {
        chat: ChatId,
        path: std::path::PathBuf,
    },
    /// A folder chosen for new downloads.
    DownloadFolderPicked(std::path::PathBuf),
    /// The folder a Save as dialog ended in, for the next one to open in.
    SaveFolderUsed(std::path::PathBuf),
    /// The copy of a chosen wallpaper image, or why it could not be used.
    WallpaperImagePicked(Result<std::path::PathBuf, String>),
    /// The face of a chosen font file's copy, or why it could not be used.
    FontFilePicked(Result<crate::settings::LocalFace, String>),
    /// An audio file chosen as a notification sound.
    NotificationSoundPicked {
        mention: bool,
        path: std::path::PathBuf,
    },
    /// The group behind an invite link.
    InvitePreview {
        code: String,
        result: Result<crate::model::InviteInfo, String>,
    },
    /// Joining through an invite finished; `pending` means admins must
    /// approve first.
    InviteJoined {
        code: String,
        result: Result<(ChatId, bool), String>,
    },
    /// A picture picked for a group being created, staged as a JPEG.
    NewGroupPicture(Result<std::path::PathBuf, String>),
    /// A group's invite link, or why it could not be had.
    GroupInviteLink {
        chat: ChatId,
        reset: bool,
        result: Result<crate::group_admin::InviteLink, crate::group_admin::Failure>,
    },
    /// The call link `Command::CreateCallLink` asked for, or why there is none.
    CallLinkCreated {
        video: bool,
        result: Result<crate::calls::CallLink, crate::calls::CallLinkFailure>,
    },
    /// `Command::AddGroupMembers` finished.
    GroupMembersAdded {
        chat: ChatId,
        result: Result<crate::group_admin::Added, crate::group_admin::Failure>,
    },
    /// `Command::SetGroupPermission` finished; on success the chat is
    /// already updated.
    GroupPermissionSaved {
        chat: ChatId,
        permission: crate::group_admin::Permission,
        result: Result<(), crate::group_admin::Failure>,
    },
    /// `Command::ChangeGroupMember` finished.
    GroupMemberChanged {
        chat: ChatId,
        member: ChatId,
        change: crate::group_admin::MemberChange,
        result: Result<(), crate::group_admin::Failure>,
    },
    /// `Command::CreateGroup` finished: the group is filed and can open.
    GroupCreated {
        request: u64,
        result: Result<crate::new_group::Created, crate::new_group::CreateFailure>,
    },
    /// Number lookup failed without opening a chat.
    ContactFailed {
        request: u64,
        error: String,
    },
    /// Number lookup succeeded and its chat can open.
    ContactReady {
        request: u64,
        id: String,
        name: Option<String>,
    },
    /// The current call changed state. The UI renders this and nothing else.
    Call(Box<crate::calls::CallUpdate>),
    /// A group call MultiZap cannot join while [`crate::calls::GROUP_CALLS_ENABLED`] is off:
    /// ringing (`phase` is `Incoming`), so the window says who is calling and to answer on the
    /// phone, or over, so that word is taken back. It never takes the call screen.
    PhoneOnlyCall(Box<crate::calls::CallUpdate>),
    /// The devices the call screen can offer.
    CallDevices(Box<crate::calls::DeviceList>),
    /// The account's call entries, newest first, for the Calls page.
    CallLog(Vec<Message>),
    /// The account's status updates, newest first, for the Updates page.
    Statuses(Vec<StatusUpdate>),
    /// Our status post `attempt` went out: its draft can go.
    StatusPosted {
        attempt: u64,
    },
    /// Posting a status failed; the draft stays to retry.
    StatusFailed {
        attempt: u64,
        error: String,
    },
    /// A reply to status `id` was not sent, so `text` can go back in the
    /// viewer's field.
    StatusReplyRefused {
        id: String,
        text: String,
        reason: Refusal,
    },
    /// The picture picked for a status post, under the pick that asked, or
    /// none when the picker closed.
    StatusImagePicked {
        token: u64,
        path: Option<PathBuf>,
    },
    /// A new picture for the call screen: our own preview, or the peer's. Each notice hands over
    /// the newest picture of its stream when read, never a queue of them (see
    /// [`crate::calls::FrameSlot`]).
    CallVideo {
        local: Option<crate::calls::FrameNotice>,
        remote: Option<crate::calls::FrameNotice>,
        /// Whose picture `remote` is on a group call, by chat id; `None` for the peer of a
        /// one-to-one call.
        from: Option<String>,
    },
    /// Informational toast message.
    Info(String),
    /// A decoded image ready to be written to the clipboard on the interface thread.
    ClipboardImage(Result<crate::model::DecodedImage, String>),
    /// A newer release than this build exists.
    UpdateAvailable {
        version: String,
        url: String,
    },
    UpdateSupport(Result<crate::updates::Installation, String>),
    UpdateProgress {
        received: u64,
        total: u64,
    },
    UpdateDownloaded(Result<Box<crate::updates::Prepared>, String>),
    UpdateInstalling(Result<(), String>),
    /// A send was refused before anything left this computer. It returns
    /// what was being sent so the user loses neither text nor a recording.
    /// `unlinks` counts the [`Command::Unlinked`] the worker had read when it
    /// refused: one from before the account's last unlink restores nothing.
    SendRefused {
        chat: ChatId,
        quoting: Option<crate::model::ReplyTarget>,
        unsent: Unsent,
        reason: Refusal,
        unlinks: u64,
    },
    /// The account folders were deleted after RemoveAccount.
    AccountRemoved,
    /// The worker ended without being asked to (its start was called off,
    /// or it failed): nothing will answer this account's commands until
    /// MultiZap starts again. Made by [`Backend::poll`], never sent.
    Stopped,
    ArchiveFailed {
        archived: bool,
        failure: ArchiveFailure,
    },
    Error(String),
    /// A change to a group's name or photo went to WhatsApp (`saving`), or
    /// WhatsApp answered it.
    GroupSaving {
        chat: ChatId,
        saving: bool,
    },
    /// A disappearing-timer change went to WhatsApp (`saving`), or WhatsApp
    /// answered it, for a direct chat or a group. The chat keeps its current
    /// timer until the answer.
    TimerSaving {
        chat: ChatId,
        saving: bool,
    },
}

/// A change to a group's info, as sent to WhatsApp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupEdit {
    /// The new subject.
    Name(String),
    /// The new description, empty when removed.
    Description(String),
    /// A new photo, or none.
    Picture { removed: bool },
    /// The new disappearing-message duration in seconds; zero turns it off.
    Timer(u32),
}

/// WhatsApp's answer to a group management command, read on the runtime and
/// filed by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupAnswer {
    Link {
        reset: bool,
        result: Result<crate::group_admin::InviteLink, crate::group_admin::Failure>,
    },
    Added(Result<Vec<MemberAnswer>, crate::group_admin::Failure>),
    Permission {
        permission: crate::group_admin::Permission,
        members: bool,
        result: Result<(), crate::group_admin::Failure>,
    },
    Member {
        member: ChatId,
        change: crate::group_admin::MemberChange,
        result: Result<Vec<MemberAnswer>, crate::group_admin::Failure>,
    },
}

/// What WhatsApp said about one person in a member change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberAnswer {
    /// The person's canonical chat id.
    pub id: ChatId,
    /// WhatsApp's error code for them, such as "403"; `None` when accepted.
    pub error: Option<String>,
}

/// A group WhatsApp created for `Command::CreateGroup`, read on the runtime
/// and filed by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedGroup {
    /// The group's canonical chat id.
    pub chat: ChatId,
    pub subject: String,
    /// The members under canonical chat ids, ourselves included.
    pub participants: Vec<String>,
    /// Whether we are an admin, as the creator is.
    pub admin: bool,
    pub info_locked: bool,
    pub read_only: bool,
    /// Its permissions and admins.
    pub settings: crate::model::GroupSettings,
    /// When WhatsApp made it, in Unix seconds.
    pub created_at: i64,
    /// The people picked whom WhatsApp did not add. Empty when the members
    /// could not be confirmed.
    pub unadded: Vec<ChatId>,
}

/// A community WhatsApp created for `Command::CreateCommunity`, read on the
/// runtime and filed by the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedCommunity {
    /// The community's chat id.
    pub community: ChatId,
    pub name: String,
    /// The description it was made with, unless WhatsApp refused it.
    pub description: Option<String>,
    /// The groups picked that joined it.
    pub linked: Vec<ChatId>,
    /// The groups picked that did not.
    pub unlinked: Vec<ChatId>,
    /// Whether the description, set after the community exists, failed.
    pub description_failed: bool,
}

/// Where a channel's picture lives on WhatsApp's media servers, as the
/// channel's metadata names it. Channels have no profile picture a contact
/// lookup would find.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelPicture {
    /// The full-size picture's direct path.
    pub full: Option<String>,
    /// The small preview's direct path.
    pub preview: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFailure {
    Offline,
    Read,
    Sync,
    Write,
}

/// Why the worker refused a send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Blocked,
    /// There is no WhatsApp connection.
    Offline,
    /// The message being replied to cannot be quoted, because its row or its
    /// original protobuf is missing, unreadable, or deleted (a view-once
    /// message is quoted from its row, without one). Sending anyway
    /// would deliver the reply without its quote.
    QuoteUnavailable,
    /// View-once sends must be one photo, not a document or batch.
    UnsupportedViewOnce,
    /// It was taken on but could not go out: its upload failed, its chat
    /// stopped taking messages meanwhile, or this computer could not keep
    /// it. The text says why, in the reader's language.
    Failed(String),
}

impl Command {
    /// Whether this is the answer to a send, still counted as going out.
    #[cfg(test)]
    pub(crate) fn answers_a_send(&self) -> bool {
        matches!(self, Self::UnderWay { command, .. } if matches!(**command, Self::Sent { .. }))
    }

    /// Whether the person asked with it for a message to go out.
    fn sends(&self) -> bool {
        matches!(
            self,
            Self::SendText { .. }
                | Self::SendLocation { .. }
                | Self::SendContacts { .. }
                | Self::SendVoice { .. }
                | Self::SendFiles { .. }
                | Self::SendImage { .. }
                | Self::SendSticker { .. }
                | Self::SendStickerPack { .. }
                | Self::SendGif { .. }
                | Self::ReplyInteractive { .. }
                | Self::Forward { .. }
                | Self::RetrySend { .. }
        )
    }
}

/// The reading of a staged attachment that `command` asks for, which an
/// offline demo does without a worker.
#[cfg(any(test, feature = "demo"))]
fn demo_preview(command: &Command) -> Option<Box<dyn FnOnce() -> Event + Send>> {
    match command {
        Command::PreparePicturePreview {
            target,
            width,
            height,
            rgba,
        } => {
            let (target, width, height, rgba) = (*target, *width, *height, Arc::clone(rgba));
            Some(Box::new(move || Event::PicturePreviewReady {
                target,
                image: picture_edit::preview(width, height, &rgba),
            }))
        }
        Command::PrepareVideoPreview { target, path } => {
            let (target, path) = (*target, path.clone());
            Some(Box::new(move || Event::VideoPreviewReady {
                target,
                preview: crate::outgoing_video::preview(&path).map(Box::new),
            }))
        }
        _ => None,
    }
}

/// Counts what an account's worker is sending, from when it takes a message
/// on until WhatsApp answers, so quitting can say what would be cut short.
#[derive(Clone, Debug, Default)]
pub struct Sending(Arc<std::sync::atomic::AtomicUsize>);

/// One send under way, for as long as it is held.
#[derive(Debug)]
pub struct SendUnderWay(Sending);

impl Sending {
    pub fn start(&self) -> SendUnderWay {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        SendUnderWay(self.clone())
    }

    /// Whether anything is going out. What a send announced before it ended
    /// is seen by whoever sees it ended, hence the ordering.
    pub fn busy(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) > 0
    }
}

impl Drop for SendUnderWay {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, std::sync::atomic::Ordering::Release);
    }
}

/// What an attachment gives back should it not go out once its upload has
/// begun: the content as it was asked to go, its reply, and the worker's count
/// of [`Command::Unlinked`] when it was asked, so that, as for any refusal,
/// one from before an unlink restores nothing into the next link.
#[derive(Debug)]
pub struct Returned {
    pub quoting: Option<crate::model::ReplyTarget>,
    pub unsent: Unsent,
    pub unlinks: u64,
    /// The attachment counts as going out while this is held.
    pub under_way: SendUnderWay,
}

/// The content of a refused send.
#[derive(Clone, Debug, PartialEq)]
pub enum Unsent {
    /// Composer text in wire form, with `@user` mention tokens.
    Text(String),
    /// The spot a location was to send, so the dialog can come back with it.
    Location {
        latitude: f64,
        longitude: f64,
    },
    /// The people picked, so the dialog can come back with them.
    Contacts(Vec<crate::contact_card::ContactCard>),
    Voice(Vec<f32>),
    Files {
        paths: Vec<PathBuf>,
        documents: bool,
        view_once: bool,
        caption: Option<String>,
    },
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        view_once: bool,
        caption: Option<String>,
    },
    Sticker,
    Gif,
}

/// Cross-thread window wake handle: repaints whichever window exists.
pub use fastframe_shell::Waker;

/// UI handle to the backend runtime.
pub struct Backend {
    startup: Option<tokio::sync::oneshot::Sender<()>>,
    commands: mpsc::UnboundedSender<Command>,
    events: std::sync::mpsc::Receiver<Event>,
    thread: Option<std::thread::JoinHandle<()>>,
    offline: bool,
    /// Whether the worker was asked to stop. One that ends otherwise has
    /// stopped working, and the window says so ([`Event::Stopped`]).
    stopping: bool,
    /// Whether [`Event::Stopped`] was handed to the window.
    gone: bool,
    /// Whether the window shows this account, which the worker reads to
    /// tell what must wake the window at once.
    shown: Arc<std::sync::atomic::AtomicBool>,
    /// What the worker is sending now.
    sending: Sending,
    /// Whether it was sending when its events were last read.
    was_sending: bool,
    #[cfg(any(test, feature = "demo"))]
    demo_commands: Option<std::sync::Mutex<Vec<Command>>>,
    #[cfg(any(test, feature = "demo"))]
    demo_events: Option<std::sync::mpsc::Sender<Event>>,
    #[cfg(any(test, feature = "demo"))]
    demo_waker: Waker,
}

impl Backend {
    /// `locale` is the interface's language from the first moment: the worker
    /// opens the archive and links before it reads its first command, and it
    /// may have to say why that failed.
    pub fn spawn(dirs: AccountDirs, locale: crate::i18n::Locale, waker: Waker) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("multizap-runtime")
            .enable_all()
            .build()
            .expect("unable to start the async runtime");
        let worker_commands = command_tx.clone();
        let shown = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let worker_shown = Arc::clone(&shown);
        let sending = Sending::default();
        let worker_sending = sending.clone();
        let (startup, started) = tokio::sync::oneshot::channel();
        // Whatever ends the worker, the window looks once more: one that
        // ended unasked says so (`Backend::poll`).
        let ended = waker.clone();
        let thread = std::thread::Builder::new()
            .name("multizap-backend".to_string())
            .spawn(move || {
                runtime.block_on(async move {
                    if started.await.is_ok() {
                        worker::run(
                            dirs,
                            locale,
                            event_tx,
                            worker_commands,
                            command_rx,
                            waker,
                            worker_shown,
                            worker_sending,
                        )
                        .await;
                    }
                });
                runtime.shutdown_timeout(Duration::from_secs(3));
                ended.wake();
            })
            .expect("unable to start the backend thread");

        Self {
            startup: Some(startup),
            commands: command_tx,
            events: event_rx,
            thread: Some(thread),
            offline: false,
            stopping: false,
            gone: false,
            shown,
            sending,
            was_sending: false,
            #[cfg(any(test, feature = "demo"))]
            demo_commands: None,
            #[cfg(any(test, feature = "demo"))]
            demo_events: None,
            #[cfg(any(test, feature = "demo"))]
            demo_waker: Waker::default(),
        }
    }

    /// Creates a disconnected backend and event sender for demos and tests.
    pub fn detached() -> (Self, std::sync::mpsc::Sender<Event>) {
        let (command_tx, _command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        (
            Self {
                startup: None,
                commands: command_tx,
                events: event_rx,
                thread: None,
                offline: true,
                stopping: false,
                gone: false,
                shown: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                sending: Sending::default(),
                was_sending: false,
                #[cfg(any(test, feature = "demo"))]
                demo_commands: None,
                #[cfg(any(test, feature = "demo"))]
                demo_events: Some(event_tx.clone()),
                #[cfg(any(test, feature = "demo"))]
                demo_waker: Waker::default(),
            },
            event_tx,
        )
    }

    /// A detached backend whose startup permit the test can watch.
    #[cfg(test)]
    pub(crate) fn detached_with_startup() -> (Self, tokio::sync::oneshot::Receiver<()>) {
        let (mut backend, _) = Self::detached();
        let (startup, started) = tokio::sync::oneshot::channel();
        backend.startup = Some(startup);
        (backend, started)
    }

    /// Records commands without a runtime or network connection.
    #[cfg(test)]
    pub(crate) fn recording() -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (backend, inbox, _) = Self::recording_with_events();
        (backend, inbox)
    }

    /// Records commands and lets a test deliver events.
    #[cfg(test)]
    pub(crate) fn recording_with_events() -> (
        Self,
        mpsc::UnboundedReceiver<Command>,
        std::sync::mpsc::Sender<Event>,
    ) {
        let (mut backend, events) = Self::detached();
        let (commands, inbox) = mpsc::unbounded_channel();
        backend.commands = commands;
        backend.offline = false;
        (backend, inbox, events)
    }

    /// Disables commands except shutdown.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// Tells the worker whether one of the window's panes shows this
    /// account. Off screen, what only refreshes its lists wakes the window
    /// half a second later, gathered with what follows, instead of at once.
    pub fn set_on_screen(&self, shown: bool) {
        self.shown
            .store(shown, std::sync::atomic::Ordering::Relaxed);
    }

    /// The count of what this account's worker is sending.
    pub fn sending(&self) -> &Sending {
        &self.sending
    }

    /// Whether anything is going out, as far as the events read so far tell:
    /// a send that ended since may have given its content back, or failed,
    /// in an event the window has yet to read.
    pub fn is_sending(&self) -> bool {
        self.was_sending || self.sending.busy()
    }

    /// `command` as the worker gets it: a send counts from here, so one
    /// still in the worker's queue is not missed.
    fn counted(&self, command: Command) -> Command {
        if self.thread.is_some() && command.sends() {
            Command::UnderWay {
                command: Box::new(command),
                under_way: self.sending.start(),
            }
        } else {
            command
        }
    }

    /// What [`Self::set_on_screen`] last said.
    #[cfg(test)]
    pub(crate) fn on_screen(&self) -> bool {
        self.shown.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Queues `command` as [`Backend::send`] does, saying whether the
    /// worker's queue took it: false while offline or once the worker is
    /// gone, when nothing will ever read it.
    pub fn queue(&self, command: Command) -> bool {
        if self.offline {
            self.send(command);
            return false;
        }
        self.commands.send(self.counted(command)).is_ok()
    }

    /// Queue runtime work, or handle local preview work in an offline demo.
    pub fn send(&self, command: Command) {
        if self.offline && !matches!(command, Command::Shutdown) {
            #[cfg(any(test, feature = "demo"))]
            if let Some(events) = &self.demo_events
                && let Some(preview) = demo_preview(&command)
            {
                let events = events.clone();
                let waker = self.demo_waker.clone();
                // Offline demos use the same command/event boundary, without a WhatsApp runtime.
                std::thread::Builder::new()
                    .name("demo-preview".into())
                    .spawn(move || {
                        let _ = events.send(preview());
                        waker.wake();
                    })
                    .ok();
                return;
            }
            #[cfg(any(test, feature = "demo"))]
            if let Some(commands) = &self.demo_commands {
                commands
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(command);
            }
            return;
        }
        let _ = self.commands.send(self.counted(command));
    }

    /// Wake an offline demo when its local preview worker finishes.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn attach_demo_window(&self, ctx: &egui::Context) {
        self.demo_waker.attach(ctx);
    }

    /// Captures real UI commands for an offline demo's local responder.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn record_demo_commands(&mut self) {
        assert!(self.offline && self.thread.is_none());
        self.demo_commands = Some(Default::default());
    }

    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn take_demo_commands(&self) -> Vec<Command> {
        self.demo_commands
            .as_ref()
            .map_or_else(Vec::new, |commands| {
                std::mem::take(&mut *commands.lock().unwrap_or_else(|p| p.into_inner()))
            })
    }

    /// Delivers `event` to the window as the worker would, for an offline
    /// demo playing the other side of a call.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn deliver_demo_event(&self, event: Event) {
        if let Some(events) = &self.demo_events {
            let _ = events.send(event);
            self.demo_waker.wake();
        }
    }

    /// The worker's events since the last call. Once a worker that was not
    /// asked to stop has ended (its start called off because an update could
    /// not be confirmed, or a failure), [`Event::Stopped`] follows them, once.
    pub fn poll(&mut self) -> Vec<Event> {
        // Before the events: see `is_sending`.
        self.was_sending = self.sending.busy();
        let mut events: Vec<Event> = self.events.try_iter().collect();
        if !self.gone
            && !self.stopping
            && self
                .thread
                .as_ref()
                .is_some_and(|thread| thread.is_finished())
        {
            // Whatever it sent before it ended comes first.
            events.extend(self.events.try_iter());
            events.push(Event::Stopped);
            self.gone = true;
        }
        events
    }

    /// Whether the worker ended without being asked to, so nothing answers
    /// this account's commands any more.
    pub fn is_gone(&self) -> bool {
        self.gone
    }

    /// Start database migrations only after the first window frame has been
    /// acknowledged by the update helper. Dropping this permit cancels startup.
    pub fn take_startup(&mut self) -> Option<tokio::sync::oneshot::Sender<()>> {
        self.startup.take()
    }

    /// Asks the runtime to stop, without waiting for it.
    pub fn request_shutdown(&mut self) {
        self.stopping = true;
        self.startup.take();
        self.send(Command::Shutdown);
    }

    /// Stops the runtime and waits for it, however long that takes, as
    /// removing an account must before deleting its files.
    pub fn shutdown(&mut self) {
        self.request_shutdown();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Waits for a runtime asked to stop until `deadline`, and leaves it to
    /// end with the process after that. Quitting must not hang on archive
    /// work: the window is gone, and the tray's Show did nothing for as long
    /// as the first sync took (#839). The archive is SQLite, so writes cut
    /// short roll back. False when the runtime was still running.
    pub fn wait_for_shutdown(&mut self, deadline: Instant) -> bool {
        let Some(thread) = self.thread.take() else {
            return true;
        };
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                log::warn!("the backend was still busy when MultiZap quit");
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = thread.join();
        true
    }
}
