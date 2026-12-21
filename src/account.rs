//! One linked WhatsApp number inside the process.
//!
//! The window's [`crate::app::App`] owns a list of these. Views draw the
//! active account through `App`'s `Deref`. Each account has its own backend
//! thread, archive, and folders.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::app::{
    AttachmentDraft, AttachmentId, ComposerMention, ComposerPreview, Conversation, InfoExpanded,
    InfoFocus, JumpHighlight, PendingFollow, RefusedSend, ReplacedText, Staged, Sweep,
    UnreadDivider,
};
use crate::backend::{Backend, LinkStatus, Waker};
use crate::image_preview::PreviewState;
use crate::model::{
    AccountId, Chat, ChatActivity, ChatFilter, ChatId, ChatMedia, Contact, Dialog, Gif, GifError,
    InfoPanel, Label, MediaState, Message, Page, PickerTab, PollDraft, Scroll, StatusUpdate,
    StickerPack, StickerShelf,
};
use crate::nav::History;
use crate::paths::{AccountDirs, AppDirs};
use crate::settings::AccountSettings;

/// How old a remembered chat picture may be before opening the chat asks
/// WhatsApp for it again. A picture changed on the phone then shows without
/// waiting out the worker's day-long cache.
pub(crate) const AVATAR_REVALIDATE: Duration = Duration::from_secs(15 * 60);

/// Refused voice messages, per chat in the order they were sent. Two
/// recordings sent to one chat before the first refusal came back are both
/// kept: the chat offers the oldest, to send again or discard, and the next
/// one after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct UnsentVoice(HashMap<ChatId, VecDeque<Vec<f32>>>);

impl UnsentVoice {
    /// Keeps a refused recording behind any its chat already holds.
    pub(crate) fn push(&mut self, chat: ChatId, samples: Vec<f32>) {
        self.0.entry(chat).or_default().push_back(samples);
    }

    /// The recording its chat offers now, the oldest refused.
    pub(crate) fn first(&self, chat: &str) -> Option<&[f32]> {
        self.0.get(chat)?.front().map(Vec::as_slice)
    }

    /// Takes the recording its chat offers, to send again or discard.
    pub(crate) fn take_first(&mut self, chat: &str) -> Option<Vec<f32>> {
        let waiting = self.0.get_mut(chat)?;
        let samples = waiting.pop_front();
        if waiting.is_empty() {
            self.0.remove(chat);
        }
        samples
    }

    pub(crate) fn contains_key(&self, chat: &str) -> bool {
        self.0.contains_key(chat)
    }

    /// Forgets every recording a chat holds, for a chat that is gone.
    pub(crate) fn remove(&mut self, chat: &str) {
        self.0.remove(chat);
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One WhatsApp account's runtime state.
pub struct Account {
    pub id: AccountId,
    pub dirs: AccountDirs,
    pub settings: AccountSettings,
    pub(crate) settings_dirty: bool,
    pub backend: Backend,
    pub link: LinkStatus,
    pub syncing: bool,
    pub sync_percent: Option<u32>,
    pub me: Option<String>,
    pub me_lid: Option<String>,
    pub me_name: Option<String>,
    pub me_about: Option<String>,
    /// The phone's "Disable link previews", for this account.
    pub link_previews_disabled: bool,
    pub chats: ChatList,
    pub contacts: HashMap<String, Contact>,
    pub conversations: HashMap<ChatId, Conversation>,
    pub open_chat: Option<ChatId>,
    /// The background-history state last sent to this account's worker: the
    /// switch and the chat on screen.
    pub(crate) prefetch_sent: Option<(bool, Option<ChatId>)>,
    pub scroll_chat_into_view: Option<ChatId>,
    pub drafts: HashMap<ChatId, String>,
    /// Whether the open chat had a draft when opened. Keep its list priority
    /// stable while the reader types, clears, or sends that draft.
    pub(crate) open_draft_priority: bool,
    /// This account's media cache as last measured, for Settings. `None`
    /// until a measurement succeeds, so a failed one shows no numbers
    /// rather than zeroes.
    pub storage_stats: Option<crate::model::StorageStats>,
    /// The measurement being waited for; an older answer is dropped.
    pub storage_token: u64,
    /// Whether the media cache is being emptied.
    pub storage_clearing: bool,
    pub chat_export: Option<(u64, crate::archive::chat_export::Counts)>,
    pub(crate) chat_export_sequence: u64,
    pub(crate) chat_export_allowed_sent: Option<bool>,
    pub(crate) attachment_drafts: HashMap<ChatId, AttachmentDraft>,
    pub(crate) draft_mentions: HashMap<ChatId, Vec<ComposerMention>>,
    pub search: String,
    pub search_selected: Option<ChatId>,
    pub search_hits: Vec<Message>,
    /// When the text last typed into the chat list's search is scanned for.
    /// Waiting out the typing makes a word cost one scan, not one per letter.
    pub search_due: Option<Instant>,
    /// The scan of the archive last asked for the chat list's search, which
    /// the window cancels once its text changes.
    pub search_ticket: Option<crate::backend::SearchTicket>,
    /// The text the archive last answered the chat list's search for, until
    /// a new scan is asked: until then, no message found is not no results.
    pub search_answered: Option<String>,
    /// Normalized forms of the names and previews the chat list's search
    /// compares, keyed by the text they came from. Normalizing ICU text costs
    /// microseconds, and repeating it for every chat on every frame made the
    /// whole window slow for as long as the search was open.
    pub search_keys: RefCell<HashMap<String, String>>,
    pub typing: HashMap<ChatId, Vec<(String, ChatActivity, Instant)>>,
    pub presence: HashMap<String, crate::app::Presence>,
    pub account_receipts_off: bool,
    pub(crate) avatars: HashMap<String, Option<PathBuf>>,
    pub(crate) avatar_requests: HashSet<String>,
    pub(crate) avatars_full: HashMap<String, Option<PathBuf>>,
    pub(crate) avatar_full_requests: HashSet<String>,
    /// When each picture was last revalidated, by id and size, so opening a
    /// chat again within `AVATAR_REVALIDATE` does not ask WhatsApp again.
    pub(crate) avatar_revalidations: HashMap<(String, bool), Instant>,
    pub(crate) played_told: HashSet<String>,
    /// How far each downloading attachment has got, by chat and message, as
    /// the worker last said.
    pub download_progress: HashMap<ChatId, HashMap<String, u8>>,
    /// Files going out, oldest first, for the strip above the composer.
    pub uploads: Vec<crate::model::Upload>,
    pub stickers: Vec<PathBuf>,
    pub stickers_received: Vec<PathBuf>,
    pub stickers_saved: Vec<PathBuf>,
    pub sticker_packs: Vec<StickerPack>,
    pub stickers_pending: bool,
    pub sticker_import_pending: bool,
    pub sticker_link: String,
    pub poll_draft: PollDraft,
    /// What the location dialog has to read, cleared when it opens.
    pub location_draft: String,
    pub poll_creating: bool,
    pub poll_voting: HashSet<(ChatId, String)>,
    pub contact_edit: Option<(String, String)>,
    pub new_contact_phone: String,
    pub new_contact_name: String,
    pub new_contact_last: String,
    pub new_contact_pending: bool,
    pub(crate) new_contact_sequence: u64,
    pub(crate) new_contact_request: Option<u64>,
    pub(crate) new_contact_dialog_request: Option<u64>,
    /// The group being put together in the New chat dialog, if any.
    pub new_group: Option<crate::new_group::Draft>,
    pub(crate) new_group_sequence: u64,
    /// The `CreateGroup` the window waits for; an earlier one's answer files
    /// its group and opens nothing.
    pub(crate) new_group_request: Option<u64>,
    pub pair_phone: String,
    pub show_archived: bool,
    pub chat_filter: ChatFilter,
    /// The chip the Calls page's history shows.
    pub call_filter: crate::model::CallFilter,
    pub labels: Vec<Label>,
    /// Starred messages, newest star first, and whether the left panel lists
    /// them instead of the chats.
    pub starred: Vec<crate::archive::Starred>,
    pub show_starred: bool,
    /// Ids of the starred messages of each chat, for the mark in the
    /// conversation. Filled when a chat opens and on every confirmed star.
    pub stars: HashMap<ChatId, HashSet<String>>,
    /// Ids of each chat's pinned messages, for its menu and its bubble mark.
    pub pins: HashMap<ChatId, HashSet<String>>,
    /// Active pins of each chat, for the line under its header.
    pub chat_pins: HashMap<ChatId, Vec<crate::archive::Pinned>>,
    /// A starred row asked to reply: the quote starts once the message it
    /// points at is loaded, because the composer drops a quote whose message
    /// has not arrived yet.
    pub reply_when_loaded: Option<(ChatId, String)>,
    pub account_privacy: crate::privacy::Snapshot,
    pub blocklist: crate::blocking::Blocklist,
    pub interactive_sending: HashSet<(ChatId, String)>,
    pub group_saving: HashSet<ChatId>,
    /// Chats whose disappearing-timer change is on its way to WhatsApp. The
    /// control stays disabled and the old timer stays visible until it lands.
    pub timer_saving: HashSet<ChatId>,
    pub(crate) reported_online: Option<bool>,
    /// Chats this account may pin; WhatsApp Plus raises it once known.
    pub pin_limit: usize,
    /// The call entries the Calls page lists, newest first, once read.
    pub call_log: Vec<Message>,
    pub call_log_loaded: bool,
    /// The call history row last picked on the Calls page, whose chat shows
    /// beside the list: its chat and its first call.
    pub picked_call: Option<(ChatId, String)>,
    /// Whether the new-call list covers the call history.
    pub new_call: bool,
    /// What the Calls list's search field holds.
    pub calls_search: String,
    /// What the new-call list's search field holds.
    pub new_call_search: String,
    /// The status updates the Updates page lists, newest first, once read.
    pub statuses: Vec<StatusUpdate>,
    pub statuses_loaded: bool,
    /// The poster whose statuses the viewer shows, and where in them it is.
    pub status_viewer: Option<ChatId>,
    pub status_index: usize,
    /// The video statuses already asked for when the viewer reached them,
    /// so a post drawn every frame asks once.
    pub status_videos_asked: std::collections::HashSet<String>,
    /// Whether the composer for a new status is open, with its text,
    /// background, and picked picture and caption.
    pub status_composing: bool,
    pub status_text: String,
    pub status_background: u32,
    pub status_image: Option<PathBuf>,
    pub status_caption: String,
    /// The post in flight, by its attempt number, with the draft it carries:
    /// kept until its answer, so a failed post leaves the draft to retry and
    /// a late answer to an older attempt changes nothing.
    pub status_posting: Option<(u64, StatusDraft)>,
    /// The last post attempt's number.
    pub status_attempt: u64,
    /// The picture pick asking now: only its answer fills the draft.
    pub status_pick_token: u64,
    /// What the viewer's reply field under someone else's post holds.
    pub status_reply: String,
    /// Whether the viewer lists who viewed our own post, until it moves to
    /// another poster.
    pub status_viewers_open: bool,
    /// The status a quote asked the viewer to show, kept until the list it
    /// is looked for in has been read.
    pub status_wanted: Option<String>,
    /// Participating WhatsApp Communities and their linked subgroups.
    pub communities: Vec<crate::model::CommunityInfo>,
    /// Whether a community refresh is currently in flight.
    pub communities_loading: bool,
    /// The community currently selected in the Communities tab.
    pub selected_community: Option<ChatId>,
    /// Search text in the Communities tab.
    pub communities_search: String,
    /// Subgroups whose join request is currently in flight.
    pub joining_subgroups: HashSet<ChatId>,
    /// The community being put together in the New community dialog.
    pub new_community: Option<crate::new_community::Draft>,
    pub(crate) new_community_sequence: u64,
    /// The `CreateCommunity` the window waits for; an earlier one's answer
    /// files its community and selects nothing.
    pub(crate) new_community_request: Option<u64>,
    /// Whether a `CreateCommunity` went unanswered (`Failure::Unanswered`),
    /// so WhatsApp may have made that community: until the communities are
    /// read from WhatsApp again (`Event::CommunitiesRefreshed`), Create is
    /// held back, whichever dialog asks, so it is not made twice.
    pub(crate) community_unconfirmed: bool,
    // View state of the pane that shows this account: the composer, popups,
    // selection, scrolling and dialogs. Two accounts can be on screen at once,
    // so each keeps its own.
    pub(crate) composer: String,
    pub(crate) composer_mentions: Vec<ComposerMention>,
    /// What assistants' texts took from the composer (the mentions picked
    /// in it, a link's text), newest last, for undoing to bring back with
    /// their text (`App::restore_replaced`).
    pub(crate) replaced: Vec<ReplacedText>,
    /// The link preview above the composer.
    pub(crate) composer_preview: Option<ComposerPreview>,
    /// egui time of the last composer change, while its pause runs.
    pub(crate) preview_typed_at: Option<f64>,
    /// The account, chat and composer text the preview watch saw last, to
    /// tell when it changes.
    pub(crate) preview_seen: Option<(AccountId, Option<ChatId>, String)>,
    /// Whether attachments were staged when the watch last saw a change, so
    /// staging or removing them makes it look again.
    pub(crate) preview_staged: bool,
    /// The text an assistant wrote into each chat's composer or draft, by
    /// chat. While the text there is still exactly this, no link in it is
    /// previewed, since a preview fetches the page: the person has not looked
    /// at it yet. Editing the text or clicking the composer ends that. Until
    /// then only a gesture begun after the composer drew it sends it
    /// (`ui::send_gate`).
    pub(crate) assistant_drafts: HashMap<ChatId, String>,
    /// Byte offset of the `:` starting the active emoji query.
    pub(crate) emoji_start: Option<usize>,
    /// Keyboard-highlighted emoji in suggestions or the full picker.
    pub(crate) emoji_selected: usize,
    /// Byte offset of the `@` starting the active mention query.
    pub(crate) mention_start: Option<usize>,
    /// Keyboard-highlighted member in the mention suggestions.
    pub(crate) mention_selected: usize,
    /// Private quotes kept with their direct chat while switching conversations.
    /// Deletion tombstones prevent refused private sends from reviving a replacement chat.
    /// Account baseline, advanced on unlink without reusing an old destination lifetime.
    /// Reply target in the open chat.
    pub(crate) reply_to: Option<crate::model::ReplyTarget>,
    /// Voice messages the worker refused or could not send, each kept so it
    /// can be sent again from its chat or discarded. Their chats are this
    /// account's.
    pub(crate) unsent_voice: UnsentVoice,
    /// Sends the worker refused that wait, in order, for their chat's
    /// composer to be empty (`App::restore_refused`). Their chats are this
    /// account's.
    pub(crate) refused_sends: HashMap<ChatId, VecDeque<RefusedSend>>,
    /// How many times this account was unlinked in this run. Each unlink
    /// sends the worker `Command::Unlinked`, and every refusal hands back the
    /// count as of its command, so a send queued before an unlink restores
    /// nothing into the next link.
    pub(crate) unlinks: u64,
    /// Outgoing message being edited.
    pub(crate) editing: Option<String>,
    pub(crate) composing: bool,
    pub(crate) last_keystroke: Option<Instant>,
    /// The search pane beside the open chat: its query, day filter and the
    /// matches it lists.
    pub(crate) chat_search_open: bool,
    pub(crate) chat_search: String,
    /// Matches in the open chat, newest first.
    pub(crate) chat_search_hits: Vec<Message>,
    /// Whether the archive held more matches than the pane lists.
    pub(crate) chat_search_truncated: bool,
    /// Whether an answer for the current query and day is still due.
    pub(crate) chat_search_pending: bool,
    /// The result the arrow keys have reached, if any.
    pub(crate) chat_search_selected: Option<usize>,
    /// Local day the in-chat search is limited to, if any.
    pub(crate) chat_search_day: Option<jiff::civil::Date>,
    /// Month the day filter shows.
    pub(crate) chat_search_month: jiff::civil::Date,
    pub(crate) chat_search_calendar: bool,
    /// Whether the pane's field should take focus.
    pub(crate) focus_chat_search: bool,
    /// The info panel beside the conversation, when open.
    pub(crate) info: Option<InfoPanel>,
    /// The listing of the panel's chat, once the worker has answered.
    pub(crate) info_media: Option<ChatMedia>,
    /// Whether a listing is on its way from the worker.
    pub(crate) info_media_pending: bool,
    /// Whether the chat changed while a listing was on its way, so it is
    /// asked for again once that one is in.
    pub(crate) info_media_stale: bool,
    /// The thumbnails the panel has registered with egui, freed when it
    /// closes or a listing drops them, rather than when they fall out of
    /// the resident window.
    pub(crate) info_textures: HashSet<String>,
    /// The texture name of each listed picture, in the listing's order.
    pub(crate) info_uris: Vec<String>,
    /// Texture names a new listing or another chat's left out, freed on
    /// the panel's next frame though the panel stays open.
    pub(crate) info_released: Vec<String>,
    /// The request the panel is waiting for; an earlier one's answer is
    /// ignored.
    pub(crate) info_media_request: u64,
    /// Whether the worker could not make the listing asked for last.
    pub(crate) info_media_failed: bool,
    /// The shown group's members in display order, sorted once per change
    /// rather than every frame.
    pub(crate) info_members: Option<(ChatId, Vec<(String, String)>)>,
    /// What the Members page's search holds. It starts empty each time the
    /// page opens.
    pub(crate) info_member_search: String,
    /// The overview's sections opened in full for the chat shown, until the
    /// panel shows another chat or closes.
    pub(crate) info_expanded: InfoExpanded,
    /// The shown group's invite link, asked for when its row is drawn and
    /// dropped with the panel: it is a secret, never kept longer.
    pub(crate) info_invite: Option<(ChatId, crate::group_admin::LinkState)>,
    /// The panel control that takes the keyboard on the next frame.
    pub(crate) info_focus: Option<InfoFocus>,
    /// Whether the locked-chats folder is open.
    pub(crate) locked_folder: bool,
    /// The verifier authenticated for this window session, never the code.
    pub(crate) chat_lock_session: Option<String>,
    pub(crate) chat_lock_entry: String,
    pub(crate) chat_lock_confirm: String,
    pub(crate) chat_lock_error: bool,
    pub(crate) new_chat_search: String,
    /// Last answer from the slow code verifier, keyed by what was checked.
    pub(crate) chat_lock_check: std::cell::RefCell<Option<(String, Option<String>, bool)>>,
    /// Receipts of the message whose "Message info" is open.
    pub(crate) message_receipts: Option<crate::model::MessageReceipts>,
    /// The group message the backend is following receipts for.
    pub(crate) receipts_watch: Option<(ChatId, String)>,
    /// The group invite link being previewed or joined.
    pub(crate) invite: Option<crate::model::GroupInvite>,
    /// Where the unread messages began when the open chat was opened.
    pub(crate) unread_divider: Option<UnreadDivider>,
    /// Messages selected in a chat, in the chat's order.
    pub(crate) selection: Option<(ChatId, Vec<String>)>,
    /// The message a Shift-click range starts from.
    pub(crate) selection_anchor: Option<String>,
    /// Messages being swept with the mouse held down, if any.
    pub(crate) sweep: Option<Sweep>,
    /// Open emoji, GIF, or sticker picker tab.
    pub(crate) picker: Option<PickerTab>,
    /// Picker anchor at the composer button.
    pub(crate) picker_anchor: Option<egui::Rect>,
    pub(crate) picker_search: String,
    /// Recent emoji as they stood when the emoji picker opened. The row keeps
    /// that order while the picker is open, so the same emoji can be sent
    /// again from where it was; it catches up the next time it opens (#294).
    pub(crate) picker_recent: Option<Vec<String>>,
    /// Whether the newly opened picker should focus search.
    pub(crate) picker_focus: bool,
    /// Message the full emoji reaction picker is targeting.
    pub(crate) reaction_target: Option<(ChatId, String)>,
    /// Control that opened the reaction picker.
    pub(crate) reaction_anchor: Option<egui::Rect>,
    /// The reaction picker came from a message's context menu, which stays
    /// open beside it.
    pub(crate) reaction_beside_menu: bool,
    /// One-shot: open this message's context menu, by chat and message id,
    /// when its bubble is next drawn. Set by the message list's keys that
    /// open it, and by demo pages; the menu then stays open until it is
    /// closed. A chat or page change drops a request not yet drawn.
    pub(crate) open_message_menu: Option<(ChatId, String)>,
    /// The reaction picker came from the message list's E: closing it
    /// returns focus to the list.
    pub(crate) reaction_from_list: bool,
    /// Demo/test: keep this chat row's context menu open.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_chat_menu: Option<ChatId>,
    /// Demo/test: keep the open chat's header menu open.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_header_menu: Option<ChatId>,
    /// Demo/test: keep this group member's menu open in the info panel.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_member_menu: Option<ChatId>,
    /// Demo/test: keep the info panel's disappearing-timer menu open.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_timer_menu: Option<ChatId>,
    /// Demo/test: keep the selection bar's delete menu open.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_selection_delete_menu: bool,
    /// Emoji-grid header to scroll into view.
    pub(crate) emoji_jump: Option<&'static str>,
    /// Attachments pending in the composer.
    pub(crate) pending: Vec<Staged>,
    /// Whether the single staged photo will be sent as view-once media.
    pub(crate) pending_view_once: bool,
    /// The next identity to give a staged attachment.
    pub(crate) next_pending_id: AttachmentId,
    /// Whether the composer plus menu is open or closing.
    pub(crate) composer_tools_open: bool,
    /// The replied message the keys asked to go to while it was not loaded:
    /// the list moves to it once history brings it, and stays put until then.
    pub(crate) pending_follow: Option<PendingFollow>,
    /// Image currently shown in the native preview.
    pub(crate) image_preview: Option<PreviewState>,
    /// Sticker currently shown large.
    pub(crate) sticker_view: Option<crate::image_preview::StickerPreview>,
    /// Photos and playable videos of the open chat, oldest first, as the viewer
    /// album lists them. Loaded when the viewer opens.
    pub(crate) viewer_media: Vec<crate::model::MediaItem>,
    /// Chat whose album `viewer_media` belongs to, so a late answer for another
    /// chat is dropped instead of shown.
    pub(crate) viewer_media_chat: Option<ChatId>,
    /// What each viewer item's download is doing, keyed by message id. The
    /// album reaches messages the transcript has not paged in, so their
    /// progress and their failure have nowhere else to live.
    pub(crate) viewer_media_state: HashMap<String, MediaState>,
    pub(crate) gif_query: String,
    pub(crate) gif_results: Vec<Gif>,
    pub(crate) gif_next_offset: Option<usize>,
    pub(crate) gif_request: u64,
    /// GIF ids whose animated preview was requested for the current results.
    pub(crate) gif_requested: HashSet<String>,
    /// Whether a GIF search is active.
    pub(crate) gif_pending: bool,
    pub(crate) gif_error: Option<GifError>,
    /// The list the sticker tab shows.
    pub(crate) sticker_shelf: StickerShelf,
    /// Text in the sticker search field.
    pub(crate) sticker_search: String,
    /// Emojis each listed sticker is tagged with.
    pub(crate) sticker_emojis: std::collections::HashMap<PathBuf, Vec<String>>,
    /// Text in the "New pack" field.
    pub(crate) sticker_pack_name: String,
    /// The picture being made into a sticker.
    pub(crate) sticker_draft: Option<crate::model::StickerDraft>,
    /// The staged picture being cropped, while the cropper is open.
    pub(crate) picture_edit: Option<crate::model::PictureEdit>,
    /// The staged picture whose size was asked for, and whose cropper that
    /// answer may still open. A size that arrives for anything else has been
    /// overtaken by a cancellation or by another picture, and opening the
    /// cropper on it would take the window off whoever has it now.
    pub(crate) picture_inspecting: Option<AttachmentId>,
    /// Whether the cropper asked for follows focus: asked for from the keys
    /// or with a screen reader, as `ui::overlay::followed` says at the time
    /// of asking. A file opens the cropper only once its size is read, in a
    /// later frame that no longer knows how it was asked for.
    pub(crate) picture_edit_followed: Option<bool>,
    /// Where the picture being written came from, by the attachment it will
    /// replace, so two edits in flight cannot swap their origins.
    pub(crate) picture_applying:
        std::collections::HashMap<AttachmentId, crate::model::PictureOrigin>,
    /// Where each cropped staged picture came from, by the attachment it
    /// replaced. Cropping it again starts from that original, and two pictures
    /// that happen to be written to the same file keep their own answer.
    pub(crate) picture_origins:
        std::collections::HashMap<AttachmentId, crate::model::PictureOrigin>,
    /// The pixels of a pasted picture being cropped again, keyed by the buffer
    /// they came from. Cropping a pasted picture leaves a file where the strip
    /// had the pixels, so the cropper has to draw from the buffer itself.
    pub(crate) picture_texture: Option<(usize, egui::TextureHandle)>,
    /// A pack shared in a chat, being viewed: the pack and its publisher.
    pub(crate) sticker_preview: Option<(StickerPack, String)>,
    /// Whether the viewed pack is still downloading.
    pub(crate) sticker_preview_pending: bool,
    /// A pack just created here, selected once the backend lists it.
    pub(crate) sticker_pack_created: Option<String>,
    /// The page on screen. Public, as `App::page` was before the move into
    /// `Account`: the macOS menu test reads it from outside the crate.
    pub page: Page,
    pub(crate) dialog: Option<Dialog>,
    /// Places visited in this window, for the mouse's back and forward
    /// buttons. Cleared when the account on screen changes.
    pub(crate) nav_history: History,
    /// Chat filter in the forwarding destination dialog.
    pub(crate) forward_search: String,
    /// The chats that dialog lists for that search, kept between frames.
    pub(crate) forward_choices: Option<crate::ui::dialogs::ForwardChoices>,
    /// What the chat list's search results list for the text typed, kept
    /// between frames until the search or the account changes.
    pub(crate) search_choices: Option<crate::ui::chats::SearchChoices>,
    /// Recipients chosen in the forwarding dialog, all chats of the account
    /// on screen, in the order they were picked.
    pub(crate) forward_recipients: Vec<ChatId>,
    /// Whether the forwarding dialog shows its recipients for confirmation.
    pub(crate) forward_reviewing: bool,
    /// How many recipients the forwarding dialog's messages may have.
    pub(crate) forward_limit: usize,
    /// The group name being typed in the group info dialog.
    pub(crate) group_name_edit: Option<String>,
    /// The group description being typed in the info panel.
    pub(crate) group_description_edit: Option<String>,
    /// The new-contact dialog's "Save to phone" box.
    pub(crate) new_contact_to_phone: bool,
    pub(crate) sidebar_visible: bool,
    /// Demo/test: keep this starred row's context menu open.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) open_list_menu: Option<(ChatId, String)>,
    /// Name typed in the label manager.
    pub(crate) label_name: String,
    /// Colour the manager will use for the next label.
    pub(crate) label_color: String,
    /// Label being renamed, with the name being typed.
    pub(crate) label_editing: Option<(String, String)>,
    /// Label the chat list shows; `None` shows every chat.
    pub(crate) label_filter: Option<String>,
    /// Chats opened from the Unread list, kept there until the filter changes.
    pub(crate) unread_kept: HashSet<ChatId>,
    /// Invalidates editor history when a composer closes and reopens before
    /// another frame, including a new session reusing the same account id.
    pub(crate) composer_undo_epoch: u64,
    /// Text a link put in the composer, with the chat it belongs to. Text the
    /// reader never changed is not their draft, so a chat they leave does not
    /// store it in place of the one they wrote.
    pub(crate) prefilled: Option<(ChatId, String)>,
    /// Whether to scroll the conversation to its newest message.
    pub(crate) scroll_to_bottom: bool,
    /// One-shot: an explicit jump (Ctrl+End, or the return-to-bottom button)
    /// must reach the bottom even while a message bubble retains keyboard
    /// focus, unlike `scroll_to_bottom` set for other reasons (opening a
    /// chat, sending a message), which still defers to that focus so it is
    /// not pulled out from under a keyboard-navigating reader.
    pub(crate) scroll_to_bottom_forced: bool,
    /// A pending page-relative scroll for the open chat, consumed by its
    /// message list on the next frame.
    pub(crate) scroll_page: Option<Scroll>,
    /// Whether the conversation was at the bottom last frame.
    pub(crate) at_bottom: bool,
    /// Message id to scroll into view.
    pub(crate) scroll_anchor: Option<String>,
    /// A message reached from a quote or a search result, which flashes
    /// once it is in view so the eye finds it.
    pub(crate) jump_highlight: Option<JumpHighlight>,
    /// The current message of each chat's message list, by id: where the
    /// arrows move from and what a screen reader reads. A chat without one
    /// starts on its newest message.
    pub(crate) message_cursor: HashMap<ChatId, String>,
    /// The newest message the keys took the list's cursor to, with its chat,
    /// at the true bottom. While the cursor stays on it, the list holds the
    /// view at the bottom as the return-to-bottom button does, so messages
    /// arriving after it are followed.
    pub(crate) cursor_followed: Option<(ChatId, String)>,
    /// One-shot: scroll the open chat's current message into view.
    pub(crate) reveal_cursor: bool,
    /// Whether the open chat's message list had keyboard focus in the last
    /// frame drawn. Actions cannot see egui focus, so the list records it.
    pub(crate) messages_focused: bool,
    /// One-shot: give the open chat's message list keyboard focus when it is
    /// next drawn.
    pub(crate) focus_messages: bool,
    /// A read-only chat's message list asked for focus in a pass that drew
    /// it hidden: the chat it was for, which a later visible pass of that
    /// chat honours, and no other chat.
    pub(crate) list_focus_deferred: Option<ChatId>,
    pub(crate) focus_composer: bool,
    pub(crate) focus_search: bool,
}

/// A status draft as the composer holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusDraft {
    pub text: String,
    pub background: u32,
    pub image: Option<PathBuf>,
    pub caption: String,
}

/// An account's chats in the list's order, with an index by id beside them.
///
/// Looking a chat up by id walked the whole list, and the window does it for
/// every member of a group without a name and every call it lists, on every
/// frame. The list stays the one source: any change made through `DerefMut`
/// (a push, a sort, a loop over `&mut`) drops the index, which the next
/// lookup builds again, so the two never disagree. [`Self::by_id_mut`] and
/// [`Self::upsert_by_activity`] change chats without dropping it, since they
/// keep every chat's id and place, or move the index with them.
#[derive(Default)]
pub struct ChatList {
    chats: Vec<Chat>,
    index: RefCell<Option<HashMap<ChatId, usize>>>,
}

impl ChatList {
    /// Where the chat `id` sits in the list. With several rows of one id,
    /// which the list never holds on purpose, an index just built names the
    /// first, as a search would.
    pub fn position(&self, id: &str) -> Option<usize> {
        let mut index = self.index.borrow_mut();
        let index = index.get_or_insert_with(|| {
            let mut index = HashMap::with_capacity(self.chats.len());
            for (at, chat) in self.chats.iter().enumerate().rev() {
                index.insert(chat.id.clone(), at);
            }
            index
        });
        index.get(id).copied()
    }

    /// The chat `id`, if the list holds it.
    pub fn by_id(&self, id: &str) -> Option<&Chat> {
        self.position(id).map(|at| &self.chats[at])
    }

    /// The chat `id`, to change in place. Its id must stay as it is: the
    /// index is kept.
    pub fn by_id_mut(&mut self, id: &str) -> Option<&mut Chat> {
        let at = self.position(id)?;
        Some(&mut self.chats[at])
    }

    /// Files `chat` in place of the one with its id, or adds it, and moves it
    /// where the list's newest-first order puts it
    /// ([`crate::app::settle_by_activity`]), keeping the index.
    pub fn upsert_by_activity(&mut self, chat: Chat) {
        let at = match self.position(&chat.id) {
            Some(at) => {
                self.chats[at] = chat;
                at
            }
            None => {
                let at = self.chats.len();
                if let Some(index) = self.index.get_mut() {
                    index.insert(chat.id.clone(), at);
                }
                self.chats.push(chat);
                at
            }
        };
        match crate::app::settle_by_activity(&mut self.chats, at) {
            Some(moved) => {
                // Each moved row's entry is updated where it is: a new entry
                // per row (a copy of its id) cost more than the search the
                // index replaces whenever a chat rose past many others.
                if let Some(index) = self.index.get_mut() {
                    for at in moved {
                        if let Some(slot) = index.get_mut(self.chats[at].id.as_str()) {
                            *slot = at;
                        }
                    }
                }
            }
            None => *self.index.get_mut() = None,
        }
    }
}

impl std::ops::Deref for ChatList {
    type Target = Vec<Chat>;

    fn deref(&self) -> &Vec<Chat> {
        &self.chats
    }
}

impl std::ops::DerefMut for ChatList {
    fn deref_mut(&mut self) -> &mut Vec<Chat> {
        *self.index.get_mut() = None;
        &mut self.chats
    }
}

impl Clone for ChatList {
    fn clone(&self) -> Self {
        self.chats.clone().into()
    }
}

impl std::fmt::Debug for ChatList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.chats.fmt(f)
    }
}

impl PartialEq for ChatList {
    fn eq(&self, other: &Self) -> bool {
        self.chats == other.chats
    }
}

impl PartialEq<Vec<Chat>> for ChatList {
    fn eq(&self, other: &Vec<Chat>) -> bool {
        self.chats == *other
    }
}

impl From<Vec<Chat>> for ChatList {
    fn from(chats: Vec<Chat>) -> Self {
        Self {
            chats,
            index: RefCell::new(None),
        }
    }
}

impl FromIterator<Chat> for ChatList {
    fn from_iter<I: IntoIterator<Item = Chat>>(chats: I) -> Self {
        Vec::from_iter(chats).into()
    }
}

impl<'a> IntoIterator for &'a ChatList {
    type Item = &'a Chat;
    type IntoIter = std::slice::Iter<'a, Chat>;

    fn into_iter(self) -> Self::IntoIter {
        self.chats.iter()
    }
}

impl<'a> IntoIterator for &'a mut ChatList {
    type Item = &'a mut Chat;
    type IntoIter = std::slice::IterMut<'a, Chat>;

    fn into_iter(self) -> Self::IntoIter {
        std::ops::DerefMut::deref_mut(self).iter_mut()
    }
}

impl Account {
    /// Whether Create in the New community dialog waits: a community is on
    /// its way to WhatsApp (even from a dialog since closed), or one went
    /// unanswered and the communities have not been read again since.
    pub fn community_held(&self) -> bool {
        self.new_community_request.is_some() || self.community_unconfirmed
    }

    /// The composer's status draft as it is now.
    pub fn status_draft(&self) -> StatusDraft {
        StatusDraft {
            text: self.status_text.clone(),
            background: self.status_background,
            image: self.status_image.clone(),
            caption: self.status_caption.clone(),
        }
    }

    /// Forgets the status composer's draft once its post is answered.
    pub fn clear_status_draft(&mut self) {
        self.status_text.clear();
        self.status_image = None;
        self.status_caption.clear();
    }

    /// Creates isolated chat, draft and backend state for one linked account.
    pub fn new(
        id: AccountId,
        dirs: AccountDirs,
        settings: AccountSettings,
        backend: Backend,
    ) -> Self {
        let open_chat = settings.last_chat.clone();
        let chat_filter = match settings
            .list_filter
            .as_deref()
            .and_then(crate::model::ListFilter::parse)
        {
            Some(crate::model::ListFilter::Chip(chip)) => chip,
            _ => ChatFilter::All,
        };
        let call_filter = crate::model::CallFilter::parse(settings.call_filter.as_deref());
        Self {
            id,
            dirs,
            settings,
            settings_dirty: false,
            backend,
            link: LinkStatus::Starting,
            syncing: false,
            sync_percent: None,
            me: None,
            me_lid: None,
            me_name: None,
            me_about: None,
            link_previews_disabled: false,
            chats: ChatList::default(),
            contacts: HashMap::new(),
            conversations: HashMap::new(),
            open_chat,
            prefetch_sent: None,
            scroll_chat_into_view: None,
            drafts: HashMap::new(),
            open_draft_priority: false,
            storage_stats: None,
            storage_token: 0,
            storage_clearing: false,
            chat_export: None,
            chat_export_sequence: 0,
            chat_export_allowed_sent: None,
            draft_mentions: HashMap::new(),
            attachment_drafts: HashMap::new(),
            search: String::new(),
            search_selected: None,
            search_hits: Vec::new(),
            search_due: None,
            search_ticket: None,
            search_answered: None,
            search_keys: RefCell::new(HashMap::new()),
            typing: HashMap::new(),
            presence: HashMap::new(),
            account_receipts_off: false,
            avatars: HashMap::new(),
            avatar_requests: HashSet::new(),
            avatars_full: HashMap::new(),
            avatar_full_requests: HashSet::new(),
            avatar_revalidations: HashMap::new(),
            played_told: HashSet::new(),
            download_progress: HashMap::new(),
            uploads: Vec::new(),
            stickers: Vec::new(),
            stickers_received: Vec::new(),
            stickers_saved: Vec::new(),
            sticker_packs: Vec::new(),
            stickers_pending: false,
            sticker_import_pending: false,
            sticker_link: String::new(),
            poll_draft: Default::default(),
            location_draft: String::new(),
            poll_creating: false,
            poll_voting: HashSet::new(),
            contact_edit: None,
            new_contact_phone: String::new(),
            new_contact_name: String::new(),
            new_contact_last: String::new(),
            new_contact_pending: false,
            new_contact_sequence: 0,
            new_contact_request: None,
            new_contact_dialog_request: None,
            new_group: None,
            new_group_sequence: 0,
            new_group_request: None,
            pair_phone: String::new(),
            show_archived: false,
            chat_filter,
            call_filter,
            labels: Vec::new(),
            starred: Vec::new(),
            show_starred: false,
            stars: HashMap::new(),
            pins: HashMap::new(),
            chat_pins: HashMap::new(),
            reply_when_loaded: None,
            account_privacy: crate::privacy::Snapshot::default(),
            blocklist: Default::default(),
            interactive_sending: HashSet::new(),
            group_saving: HashSet::new(),
            timer_saving: HashSet::new(),
            reported_online: None,
            pin_limit: crate::backend::PINNED_CHATS,
            call_log: Vec::new(),
            call_log_loaded: false,
            picked_call: None,
            new_call: false,
            calls_search: String::new(),
            new_call_search: String::new(),
            statuses: Vec::new(),
            statuses_loaded: false,
            status_viewer: None,
            status_index: 0,
            status_videos_asked: std::collections::HashSet::new(),
            status_composing: false,
            status_text: String::new(),
            status_background: crate::ui::updates::BACKGROUNDS[0],
            status_image: None,
            status_caption: String::new(),
            status_posting: None,
            status_attempt: 0,
            status_pick_token: 0,
            status_reply: String::new(),
            status_viewers_open: false,
            status_wanted: None,
            communities: Vec::new(),
            communities_loading: false,
            selected_community: None,
            communities_search: String::new(),
            joining_subgroups: HashSet::new(),
            new_community: None,
            new_community_sequence: 0,
            new_community_request: None,
            community_unconfirmed: false,
            composer: String::new(),
            composer_mentions: Vec::new(),
            replaced: Vec::new(),
            composer_preview: None,
            preview_typed_at: None,
            preview_seen: None,
            preview_staged: false,
            assistant_drafts: HashMap::new(),
            emoji_start: None,
            emoji_selected: 0,
            mention_start: None,
            mention_selected: 0,
            reply_to: None,
            unsent_voice: UnsentVoice::default(),
            refused_sends: HashMap::new(),
            unlinks: 0,
            editing: None,
            composing: false,
            last_keystroke: None,
            chat_search_open: false,
            chat_search: String::new(),
            chat_search_hits: Vec::new(),
            chat_search_truncated: false,
            chat_search_pending: false,
            chat_search_selected: None,
            chat_search_day: None,
            chat_search_month: crate::util::today(),
            chat_search_calendar: false,
            focus_chat_search: false,
            info: None,
            info_media: None,
            info_media_pending: false,
            info_media_stale: false,
            info_textures: HashSet::new(),
            info_uris: Vec::new(),
            info_released: Vec::new(),
            info_media_request: 0,
            info_media_failed: false,
            info_members: None,
            info_member_search: String::new(),
            info_expanded: InfoExpanded::default(),
            info_invite: None,
            info_focus: None,
            locked_folder: false,
            chat_lock_session: None,
            chat_lock_entry: String::new(),
            chat_lock_confirm: String::new(),
            chat_lock_error: false,
            new_chat_search: String::new(),
            chat_lock_check: Default::default(),
            message_receipts: None,
            receipts_watch: None,
            invite: None,
            unread_divider: None,
            selection: None,
            selection_anchor: None,
            sweep: None,
            picker: None,
            picker_anchor: None,
            picker_search: String::new(),
            picker_recent: None,
            picker_focus: false,
            reaction_target: None,
            reaction_anchor: None,
            reaction_beside_menu: false,
            open_message_menu: None,
            reaction_from_list: false,
            #[cfg(any(test, feature = "demo"))]
            open_chat_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_header_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_member_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_timer_menu: None,
            #[cfg(any(test, feature = "demo"))]
            open_selection_delete_menu: false,
            emoji_jump: None,
            pending: Vec::new(),
            pending_view_once: false,
            next_pending_id: 0,
            composer_tools_open: false,
            pending_follow: None,
            image_preview: None,
            sticker_view: None,
            viewer_media: Vec::new(),
            viewer_media_chat: None,
            viewer_media_state: HashMap::new(),
            gif_query: String::new(),
            gif_results: Vec::new(),
            gif_next_offset: None,
            gif_request: 0,
            gif_requested: HashSet::new(),
            gif_pending: false,
            gif_error: None,
            sticker_shelf: StickerShelf::default(),
            sticker_search: String::new(),
            sticker_emojis: std::collections::HashMap::new(),
            sticker_pack_name: String::new(),
            sticker_draft: None,
            sticker_pack_created: None,
            picture_edit: None,
            picture_inspecting: None,
            picture_edit_followed: None,
            picture_applying: Default::default(),
            picture_origins: Default::default(),
            picture_texture: None,
            sticker_preview: None,
            sticker_preview_pending: false,
            page: Page::Chats,
            dialog: None,
            nav_history: History::default(),
            forward_search: String::new(),
            forward_choices: None,
            search_choices: None,
            forward_recipients: Vec::new(),
            forward_reviewing: false,
            forward_limit: crate::model::FORWARD_LIMIT,
            group_name_edit: None,
            group_description_edit: None,
            new_contact_to_phone: true,
            sidebar_visible: true,
            #[cfg(any(test, feature = "demo"))]
            open_list_menu: None,
            label_name: String::new(),
            label_color: crate::archive::DEFAULT_COLOR.to_owned(),
            label_editing: None,
            label_filter: None,
            unread_kept: HashSet::new(),
            composer_undo_epoch: 0,
            prefilled: None,
            scroll_to_bottom: true,
            scroll_to_bottom_forced: false,
            scroll_page: None,
            at_bottom: true,
            scroll_anchor: None,
            jump_highlight: None,
            message_cursor: HashMap::new(),
            cursor_followed: None,
            reveal_cursor: false,
            messages_focused: false,
            focus_messages: false,
            list_focus_deferred: None,
            focus_composer: false,
            focus_search: false,
        }
    }

    /// Opens a live account from disk, migrating older global fields onto account 1.
    pub fn spawn(
        app_dirs: &AppDirs,
        id: AccountId,
        legacy: &crate::settings::Settings,
        waker: &Waker,
    ) -> std::io::Result<Self> {
        let dirs = app_dirs.account(&id);
        dirs.ensure()?;
        let path = dirs.settings_file();
        let mut settings = if path.exists() {
            AccountSettings::load(&path)
        } else if id.as_str() == "1" {
            // Only `App::new` spawns account 1 (an added account is numbered
            // 2 or higher), before the window's thread is marked, so this
            // write may wait for the disk and still fail the start.
            let migrated = AccountSettings::from_legacy(legacy);
            migrated.save(&path)?;
            migrated
        } else {
            AccountSettings::default()
        };
        resolve_wallpaper_path(&dirs, &mut settings);
        // The worker's own words start in the interface's language, read the
        // same way the window reads it: no command can reach it that early.
        let locale = crate::i18n::resolve(legacy.interface_language);
        let backend = Backend::spawn(dirs.clone(), locale, waker.clone());
        Ok(Self::new(id, dirs, settings, backend))
    }

    pub fn detached(
        app_dirs: &AppDirs,
        id: AccountId,
        settings: AccountSettings,
    ) -> std::io::Result<(Self, std::sync::mpsc::Sender<crate::backend::Event>)> {
        let dirs = app_dirs.account(&id);
        dirs.ensure()?;
        let (backend, events) = Backend::detached();
        Ok((Self::new(id, dirs, settings, backend), events))
    }

    /// Whether the device has linked data, including while offline.
    pub fn is_linked(&self) -> bool {
        matches!(
            self.link,
            LinkStatus::Connected | LinkStatus::Connecting | LinkStatus::Disconnected { .. }
        ) || (!self.chats.is_empty() && !matches!(self.link, LinkStatus::LoggedOut))
    }

    /// The taskbar count: unarchived, unmuted, unlocked chats that look
    /// unread. WhatsApp counts chats here, not the messages inside them.
    pub fn unread_chat_count(&self) -> u32 {
        let now = crate::util::now();
        let chats = self
            .chats
            .iter()
            .filter(|chat| {
                !chat.archived && !chat.locked && !chat.muted(now) && chat.looks_unread()
            })
            .count();
        u32::try_from(chats).unwrap_or(u32::MAX)
    }

    /// The name the window gives this account: the one given it on this
    /// computer, else [`Self::profile_label`].
    pub fn display_label(&self, locale: crate::i18n::Locale) -> String {
        match self.nickname() {
            Some(nickname) => nickname.to_owned(),
            None => self.profile_label(locale),
        }
    }

    /// The name given this account on this computer, if any.
    pub fn nickname(&self) -> Option<&str> {
        self.settings
            .nickname
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// Names the account on this computer only; an empty name goes back to
    /// the profile's. Returns whether that changed anything.
    pub fn set_nickname(&mut self, name: &str) -> bool {
        let name = name.trim();
        let nickname = (!name.is_empty()).then(|| name.to_owned());
        if self.settings.nickname == nickname {
            return false;
        }
        self.settings.nickname = nickname;
        self.mark_settings_dirty();
        true
    }

    /// The account's own name: the profile name, else the number, else
    /// "Account" and its number here.
    pub fn profile_label(&self, locale: crate::i18n::Locale) -> String {
        if let Some(name) = self
            .me_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            return name.trim().to_owned();
        }
        if let Some(phone) = self.phone() {
            return phone;
        }
        crate::i18n::gettext(locale, "Account {id}").replace("{id}", self.id.as_str())
    }

    /// Returns or requests a cached profile picture from this account.
    pub fn avatar(&mut self, id: &str) -> Option<PathBuf> {
        if let Some(known) = self.avatars.get(id) {
            return known.clone();
        }
        if self.avatar_requests.insert(id.to_owned()) {
            self.backend.send(crate::backend::Command::FetchAvatar {
                id: id.to_owned(),
                full: false,
                force: false,
            });
        }
        None
    }

    /// Asks WhatsApp for a chat's picture again when the remembered copy is
    /// old, so a picture changed on the phone shows without waiting out the
    /// cache. A forced lookup shows the cached picture first, and opening the
    /// chat again within `AVATAR_REVALIDATE` does not ask again (#1062).
    pub fn revalidate_avatar(&mut self, id: &str, full: bool, now: Instant) {
        let remembered = if full {
            &self.avatars_full
        } else {
            &self.avatars
        };
        let age = remembered
            .get(id)
            .and_then(Option::as_ref)
            .and_then(|path| path.metadata().ok())
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.elapsed().ok());
        if age.is_some_and(|age| age < AVATAR_REVALIDATE) {
            return;
        }
        if self
            .avatar_revalidations
            .get(&(id.to_owned(), full))
            .is_some_and(|last| now.duration_since(*last) < AVATAR_REVALIDATE)
        {
            return;
        }
        self.avatar_revalidations.insert((id.to_owned(), full), now);
        let requests = if full {
            &mut self.avatar_full_requests
        } else {
            &mut self.avatar_requests
        };
        requests.insert(id.to_owned());
        self.backend.send(crate::backend::Command::FetchAvatar {
            id: id.to_owned(),
            full,
            force: true,
        });
    }

    /// Our phone number, formatted, once WhatsApp has told us.
    pub fn phone(&self) -> Option<String> {
        let me = self.me.as_deref()?;
        crate::model::phone_of(me).map(crate::util::phone)
    }

    pub fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
    }

    /// Hands the account's settings to the app's file writer.
    pub fn save_settings(&mut self, files: &fastframe_file::Writer) {
        self.settings_dirty = false;
        if let Err(error) = self.settings.save_to(files, &self.dirs.settings_file()) {
            log::warn!("could not save account settings: {error}");
        }
    }
}

fn resolve_wallpaper_path(dirs: &AccountDirs, settings: &mut AccountSettings) {
    if settings
        .wallpaper_image
        .as_ref()
        .is_some_and(|path| path.exists())
    {
        return;
    }
    for extension in ["jpg", "png", "webp", "gif"] {
        let path = dirs.wallpaper_file(extension);
        if path.exists() {
            settings.wallpaper_image = Some(path);
            return;
        }
    }
    if settings
        .wallpaper_image
        .as_ref()
        .is_some_and(|path| !path.exists())
    {
        settings.wallpaper_image = None;
    }
}

/// Deletes a removed account's folders, then its archive key (`key`, its
/// keyring identity), once its worker has stopped. A removal that failed is
/// tried again until it succeeds, so each step takes what an earlier attempt
/// already deleted as done. Tests never reach the keyring.
pub(crate) fn delete_files(dirs: &AccountDirs, key: Option<&str>) -> std::io::Result<()> {
    let deleted = |path: &std::path::Path| match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    let state = deleted(&dirs.state);
    let cache = deleted(&dirs.cache);
    // The key outlives the archive only by mistake: forget it once the
    // archive is gone, never before.
    let forgotten = match key {
        Some(identity) if !dirs.archive_db().exists() && cfg!(not(test)) => {
            crate::archive::forget_archive_key(identity).map_err(std::io::Error::other)
        }
        _ => Ok(()),
    };
    state.and(cache).and(forgotten)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deleting a removed account's files takes what an earlier attempt
    /// already deleted as done, so a removal cut short can run again.
    #[test]
    fn deleting_an_accounts_files_again_finishes_what_was_left() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AppDirs::under(root.path()).account(&AccountId::parse("3").unwrap());
        dirs.ensure().unwrap();
        std::fs::write(dirs.archive_db(), b"archive").unwrap();
        std::fs::write(dirs.cache.join("picture.jpg"), b"picture").unwrap();
        // An earlier attempt got as far as the session and archive.
        std::fs::remove_dir_all(&dirs.state).unwrap();
        delete_files(&dirs, Some("archive-00")).unwrap();
        assert!(!dirs.state.exists() && !dirs.cache.exists());
        delete_files(&dirs, Some("archive-00")).unwrap();
    }

    fn account(root: &std::path::Path) -> Account {
        Account::detached(
            &AppDirs::under(root),
            AccountId::parse("2").unwrap(),
            AccountSettings::default(),
        )
        .unwrap()
        .0
    }

    /// A name given here wins over the profile's wherever the window names
    /// the account; clearing it, or giving only spaces, brings the profile
    /// name back.
    #[test]
    fn a_nickname_names_the_account_until_it_is_cleared() {
        let root = tempfile::tempdir().unwrap();
        let mut account = account(root.path());
        let locale = crate::i18n::Locale::default();
        assert_eq!(account.display_label(locale), "Account 2");
        account.me = Some("15550002222@s.whatsapp.net".into());
        account.me_name = Some("Carmine".into());
        assert_eq!(account.display_label(locale), "Carmine");
        assert_eq!(account.nickname(), None);

        assert!(account.set_nickname("  Studio  "));
        assert!(account.settings_dirty, "the name is saved with the account");
        assert_eq!(account.settings.nickname.as_deref(), Some("Studio"));
        assert_eq!(account.display_label(locale), "Studio");
        assert_eq!(account.profile_label(locale), "Carmine");

        account.settings_dirty = false;
        assert!(
            !account.set_nickname("Studio"),
            "the same name changes nothing"
        );
        assert!(!account.settings_dirty);

        assert!(account.set_nickname("   "));
        assert_eq!(account.settings.nickname, None);
        assert_eq!(account.display_label(locale), "Carmine");
    }

    /// The name lives in the account's own settings file, and comes back
    /// with it; a file written before there was one reads as no name.
    #[test]
    fn a_nickname_persists_with_the_account_settings() {
        let root = tempfile::tempdir().unwrap();
        let mut account = account(root.path());
        account.set_nickname("Support");
        let path = account.dirs.settings_file();
        account.settings.save(&path).unwrap();
        let loaded = AccountSettings::load(&path);
        assert_eq!(loaded.nickname.as_deref(), Some("Support"));

        std::fs::write(&path, r#"{"notifications": false}"#).unwrap();
        let older = AccountSettings::load(&path);
        assert_eq!(older.nickname, None);
        assert!(!older.notifications);
    }

    /// The index by id answers as a search of the list would after every
    /// kind of change: a chat filed and moved by its activity, one changed in
    /// place, and anything done to the list itself (achado M-23).
    #[test]
    fn the_chat_index_follows_every_change_to_the_list() {
        fn chat(id: &str, activity: i64) -> Chat {
            let mut chat = Chat::new(id.into(), id.into());
            chat.last_activity = activity;
            chat
        }
        fn agrees(list: &ChatList) {
            for (at, chat) in list.iter().enumerate() {
                let first = list.iter().position(|known| known.id == chat.id);
                assert_eq!(list.position(&chat.id), first, "{} at {at}", chat.id);
            }
            assert_eq!(list.by_id("missing"), None);
        }
        let mut list: ChatList = (0..50).map(|n| chat(&format!("{n}"), 1000 - n)).collect();
        agrees(&list);
        // Moved to the top, to the bottom, and added.
        list.upsert_by_activity(chat("30", 2000));
        assert_eq!(list[0].id, "30");
        agrees(&list);
        list.upsert_by_activity(chat("0", 1));
        assert_eq!(list.last().unwrap().id, "0");
        agrees(&list);
        list.upsert_by_activity(chat("new", 975));
        agrees(&list);
        assert_eq!(list.len(), 51);
        // Changed in place, then through the list itself.
        list.by_id_mut("7").unwrap().unread = 3;
        assert_eq!(list.by_id("7").unwrap().unread, 3);
        list.retain(|chat| chat.id != "7");
        agrees(&list);
        list.push(chat("pushed", 0));
        list.swap(0, 1);
        agrees(&list);
        for chat in &mut list {
            chat.last_activity = -chat.last_activity;
        }
        list.reverse();
        agrees(&list);
        // Out of order elsewhere, filing sorts the whole list.
        list.upsert_by_activity(chat("10", 5000));
        assert!(list.is_sorted_by_key(|chat| std::cmp::Reverse(chat.last_activity)));
        agrees(&list);
        let copy = list.clone();
        assert_eq!(copy, list);
        agrees(&copy);
    }
}
