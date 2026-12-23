//! The app's side of the read-and-draft MCP server (`docs/specs/mcp.md`).
//!
//! `multizap mcp` relays an AI client's tool calls here over the private
//! channel ([`crate::mcp::channel`]), and this side decides everything: the
//! app lock, which accounts, chats and capabilities the person shared, and
//! what each answer holds. Answers come from what the window already holds
//! (the chat list, drafts, names) or from the account's archive, which its
//! worker reads through [`Command::McpQuery`]. Nothing here sends a receipt,
//! marks a chat read or reaches WhatsApp: a draft goes into the chat's
//! composer, or its stored draft, for the person to send.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::archive::mcp_access::Access;
use crate::backend::{Command, DraftStored, LinkStatus, McpAnswer, McpBefore, McpQuery};
use crate::mcp::channel::{Caller, Channel, Incoming};
use crate::mcp::policy::{self, CARD_WITHOUT_NAME, Capability, ChatRefs, card_name, is_number};
use crate::mcp::protocol::{
    AccountOut, AccountsOut, CHAT_DEFAULT, CHAT_LIMIT, Call, ChatDetailOut, ChatKindOut, ChatOut,
    ChatsOut, DRAFT_MAX, DeliveryOut, DraftOut, ErrorCode, GetChatArgs, HIT_DEFAULT, HIT_LIMIT,
    HitOut, LastMessageOut, LinkState, ListChatsArgs, MemberOut, MessageKind, MessageOut,
    MessagesOut, Outcome, PAGE_DEFAULT, PAGE_LIMIT, PollOptionOut, QUERY_MAX, QUERY_MIN, QuotedOut,
    REPLY_BUDGET, ReactionOut, ReadMessagesArgs, Reply, SearchMessagesArgs, SearchOut, SenderOut,
    ToolError, WriteDraftArgs,
};
use crate::model::{
    AccountId, Chat, ChatId, ChatKind, Content, Delivery, LastMessage, McpAction, Message, Page,
};

use super::App;

/// How long a call waits for an account's archive. Short of the relay's own
/// wait, so the client hears why rather than a bare timeout.
const ARCHIVE_WAIT: Duration = Duration::from_secs(25);

/// How long quitting waits for the worker to say how storing a draft went:
/// one it refused is taken back while the worker can still store what the
/// chat held before.
pub(super) const QUIT_DRAFT_WAIT: Duration = Duration::from_secs(2);

/// The most calls a frame answers. The rest wait, in order, for the frames
/// after, so a client asking a lot never holds up the window's drawing.
const CALLS_PER_FRAME: usize = 4;

/// The most characters of a message's text or caption, a poll's question
/// or a quote's summary an assistant reads: WhatsApp's own limit on a
/// message. Longer text is cut and says so (`clipped`).
const TEXT_MAX: usize = 65_536;
/// The most characters of a file's name, a place or a poll option.
const DETAIL_MAX: usize = 1_024;
/// The most characters of a person's or a chat's name.
const NAME_MAX: usize = 256;
/// The most characters of a chat's last message as `list_chats` gives it, a
/// line as the chat list shows one: with its name and its sender's at their
/// limits too, [`CHAT_LIMIT`] chats always fit in a reply (`REPLY_BUDGET`).
const SUMMARY_MAX: usize = 1_024;
/// The most characters of a reaction's emoji.
const EMOJI_MAX: usize = 32;
/// The most poll options, and distinct reactions, one message shows.
const OPTIONS_MAX: usize = 64;
const REACTIONS_MAX: usize = 64;

/// What the app keeps for the server.
#[derive(Default)]
pub(crate) struct Server {
    /// Open while there is a token.
    channel: Option<Channel>,
    /// The token whose channel could not open, so it is not tried every
    /// frame; the next token tries again.
    failed: Option<String>,
    /// Calls waiting for an archive.
    pending: Vec<Pending>,
    /// The token just made, which the settings page shows once.
    pub(crate) fresh_token: Option<FreshToken>,
    /// The access log the settings page shows, and whose account's it is.
    pub(crate) log: Option<(AccountId, Vec<Access>)>,
    log_wait: Option<(AccountId, mpsc::Receiver<Vec<Access>>)>,
    /// A call was logged for the account whose log is shown.
    pub(crate) log_stale: bool,
    /// What the page's list of chats to share is filtered by.
    pub(crate) chat_filter: String,
    /// What an offline demo's archive would have logged.
    #[cfg(any(test, feature = "demo"))]
    demo_log: std::collections::HashMap<AccountId, Vec<Access>>,
    /// The connection a demo shows in place of the channel's.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) demo_status: Option<crate::mcp::channel::Status>,
}

impl Server {
    /// Who is connected, and when a connection was last refused.
    pub(crate) fn status(&self) -> Option<crate::mcp::channel::Status> {
        #[cfg(any(test, feature = "demo"))]
        if let Some(status) = &self.demo_status {
            return Some(status.clone());
        }
        self.channel.as_ref().map(Channel::status)
    }

    /// Whether the log shown is `account`'s, current, and no fresher one is
    /// on its way.
    pub(crate) fn log_wanted(&self, account: &AccountId) -> bool {
        let shown = self.log.as_ref().is_some_and(|(id, _)| id == account);
        let coming = self.log_wait.as_ref().is_some_and(|(id, _)| id == account);
        !coming && (!shown || self.log_stale)
    }

    /// The rows of `account`'s log the page shows at Unix second `now`:
    /// none past [`ACCESS_KEPT`](crate::archive::mcp_access::ACCESS_KEPT),
    /// the period the archive keeps, as a page left open for days is read
    /// again only when a call is logged.
    pub(crate) fn log_shown(&self, account: &AccountId, now: i64) -> Vec<&Access> {
        let oldest = now - crate::archive::mcp_access::ACCESS_KEPT;
        self.log
            .iter()
            .filter(|(id, _)| id == account)
            .flat_map(|(_, rows)| rows.iter().filter(|row| row.at >= oldest))
            .collect()
    }
}

/// A token just made: shown once, kept nowhere else, never logged.
pub(crate) struct FreshToken(pub(crate) String);

impl std::fmt::Debug for FreshToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FreshToken(..)")
    }
}

/// A call waiting for an archive.
struct Pending {
    connection: u64,
    /// Says when the connection closed, which drops the call unanswered.
    caller: Caller,
    /// Its channel or its token is gone: nobody hears the answer, which a
    /// draft still waits for (`App::drop_mcp_calls`).
    unheard: bool,
    id: u64,
    client: String,
    deadline: Instant,
    work: Work,
}

enum Work {
    Page {
        account: AccountId,
        /// The account's unlink count when it was asked: an answer for an
        /// earlier link never reaches the next one.
        unlinks: u64,
        chat: ChatId,
        waiting: mpsc::Receiver<McpAnswer>,
    },
    Search {
        limit: usize,
        /// What was searched for, which each hit must show
        /// (`mcp::search::shows`).
        needle: String,
        /// The chat named, which the log carries.
        chat: Option<ChatId>,
        accounts: Vec<Searched>,
    },
    /// A draft already in the chat, until the worker says it stored it.
    Draft(Box<DraftWritten>),
}

/// A draft written into a chat's composer or stored draft, whose storing
/// the account's worker has yet to confirm.
struct DraftWritten {
    account: AccountId,
    /// The account's unlink count when it was written.
    unlinks: u64,
    chat: ChatId,
    /// The text as the assistant wrote it.
    text: String,
    /// What the chat held before, which a draft the archive refused gives
    /// back.
    before: DraftBefore,
    out: DraftOut,
    waiting: mpsc::Receiver<DraftStored>,
    /// The toast that announced it, if one did: taken back with the draft,
    /// leaving those of other drafts from the same client.
    notice: Option<u64>,
}

/// What a chat's composer, or its stored draft, held before an assistant's
/// draft took its place.
#[derive(Default)]
struct DraftBefore {
    text: String,
    mentions: Vec<super::ComposerMention>,
    /// An earlier assistant's text there, while it was still untouched.
    assistant: Option<String>,
    /// The link's text the open composer held, while it was one.
    prefilled: Option<(ChatId, String)>,
    /// Behind a link's text, the draft the chat had stored, and its
    /// mentions: leaving the chat stores the assistant's text over it.
    stored: Option<(String, Vec<super::ComposerMention>)>,
}

/// One account a search asked.
struct Searched {
    account: AccountId,
    unlinks: u64,
    waiting: mpsc::Receiver<McpAnswer>,
    /// The chats it was asked about, whose answer says whether there were
    /// more hits among all of them.
    chats: Vec<ChatId>,
    answer: Option<Answered>,
}

/// How many hits a search asks each account's archive for: twice the limit,
/// so hits the app turns down on delivery (a chat no longer shared, a match
/// the text handed over does not show) leave the limit still filled. The
/// worker reads one more to say whether there were more.
fn hits_asked(limit: usize) -> usize {
    limit.saturating_mul(2)
}

enum Answered {
    Archive(McpAnswer),
    TimedOut,
}

/// The page `read_messages` asks the archive for.
struct PageAsked {
    chat: ChatId,
    before: Option<McpBefore>,
    limit: usize,
}

/// A call answered now, or left waiting for an archive.
enum Step {
    Done(Outcome),
    Wait(Work),
}

fn error(code: ErrorCode, message: impl Into<String>) -> ToolError {
    ToolError::new(code, message)
}

fn locked() -> ToolError {
    error(
        ErrorCode::Locked,
        "MultiZap is locked. Ask the person to unlock it.",
    )
}

fn account_not_found() -> ToolError {
    error(
        ErrorCode::AccountNotFound,
        "No account with that id shares its chats with assistants. Call list_accounts.",
    )
}

fn not_ready() -> ToolError {
    error(
        ErrorCode::NotReady,
        "This account is not linked, or MultiZap is still opening it. Try again shortly.",
    )
}

fn not_found() -> ToolError {
    error(
        ErrorCode::NotFound,
        "No chat with that id is shared with assistants. Call list_chats.",
    )
}

fn invalid(message: impl Into<String>) -> ToolError {
    error(ErrorCode::InvalidParams, message)
}

fn internal() -> ToolError {
    error(
        ErrorCode::Internal,
        "MultiZap could not read its archive. Try again.",
    )
}

fn timed_out() -> ToolError {
    error(
        ErrorCode::Timeout,
        "MultiZap's archive did not answer in time. Try again.",
    )
}

/// The worker stopped a search that ran past its time.
fn search_too_long() -> ToolError {
    error(
        ErrorCode::Timeout,
        "The search took too long and was stopped. Narrow it with chat, from or until, or a longer query.",
    )
}

/// The worker said the archive did not store the draft, or there was no
/// worker to ask.
fn draft_not_saved() -> ToolError {
    error(
        ErrorCode::DraftNotSaved,
        "MultiZap could not store the draft, so it is not in the chat, unless the person had \
         already changed it there. Tell the person, and try again later.",
    )
}

/// The worker did not say in time whether it stored the draft.
fn draft_outcome_unknown() -> ToolError {
    error(
        ErrorCode::DraftOutcomeUnknown,
        "MultiZap did not confirm in time that it stored the draft: it may be in the chat or \
         not. Call get_chat to see the chat's draft before writing again.",
    )
}

fn capability_off(capability: Capability) -> ToolError {
    let what = match capability {
        Capability::Read => "reading messages",
        // Searching needs reading too, as a search hands back messages.
        Capability::Search => "searching and reading messages",
        Capability::Draft => "writing drafts",
    };
    error(
        ErrorCode::CapabilityOff,
        format!("The person has not allowed {what} in this account."),
    )
}

/// The log's word for an outcome: "ok", or the error's code.
fn outcome_name(outcome: &Result<u32, ErrorCode>) -> String {
    match outcome {
        Ok(_) => "ok".to_owned(),
        Err(code) => serde_json::to_value(code)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default(),
    }
}

/// `value`, or `default` when left out, refused outside 1 to `max`.
fn bounded(value: Option<u32>, default: u32, max: u32, name: &str) -> Result<usize, ToolError> {
    match value.unwrap_or(default) {
        value @ 1.. if value <= max => Ok(value as usize),
        _ => Err(invalid(format!("{name} must be 1 to {max}."))),
    }
}

/// A day the search starts or ends on, as Unix seconds: its start, or the
/// next day's start for `until`.
fn day(text: Option<&str>, name: &str, end: bool) -> Result<Option<i64>, ToolError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let date = text
        .trim()
        .parse::<jiff::civil::Date>()
        .map_err(|_| invalid(format!("{name} must be a day, as YYYY-MM-DD.")))?;
    let (start, next) = crate::util::day_bounds(date)
        .ok_or_else(|| invalid(format!("{name} is not a day MultiZap can use.")))?;
    Ok(Some(if end { next } else { start }))
}

/// Where `chat` stands in `list_chats` before ties are broken, as the chat
/// list orders it: pinned chats first, the last pinned first; then the
/// newest activity.
fn list_rank(chat: &Chat) -> (std::cmp::Reverse<bool>, std::cmp::Reverse<i64>) {
    let at = if chat.pinned {
        chat.pinned_at
    } else {
        chat.last_activity
    };
    (std::cmp::Reverse(chat.pinned), std::cmp::Reverse(at))
}

fn kind_of(chat: &Chat) -> ChatKindOut {
    match chat.kind {
        ChatKind::Direct => ChatKindOut::Direct,
        ChatKind::Group => ChatKindOut::Group,
        ChatKind::Broadcast => ChatKindOut::Channel,
    }
}

fn link_state(link: &LinkStatus) -> LinkState {
    match link {
        LinkStatus::Connected => LinkState::Connected,
        LinkStatus::Starting | LinkStatus::Connecting => LinkState::Connecting,
        LinkStatus::Disconnected { .. } | LinkStatus::Failed(_) => LinkState::Disconnected,
        LinkStatus::Unlinked { .. } => LinkState::Unlinked,
        LinkStatus::LoggedOut => LinkState::LoggedOut,
    }
}

fn stamp(unix_seconds: i64) -> String {
    crate::util::rfc3339(unix_seconds).unwrap_or_default()
}

/// Messages newest first, as the archive's order breaks ties.
fn newest_first(a: &Message, b: &Message) -> std::cmp::Ordering {
    (b.timestamp, b.history_order.unwrap_or(i64::MAX))
        .cmp(&(a.timestamp, a.history_order.unwrap_or(i64::MAX)))
}

/// How many bytes `value` takes in the reply.
fn size(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

/// `text` cut to its first `max` characters, saying how much was left out,
/// so that one message always fits in a reply (`REPLY_BUDGET`).
fn clipped(text: String, max: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(max) else {
        return text;
    };
    let left_out = text[end..].chars().count();
    let mut cut = text;
    cut.truncate(end);
    cut.push_str(&format!(" [cut by MultiZap: {left_out} more characters]"));
    cut
}

impl App {
    /// Runs the server for this frame: keeps the channel in step with the
    /// settings, answers the calls that came in, up to [`CALLS_PER_FRAME`],
    /// and finishes those whose archive answered or ran out of time.
    pub(super) fn serve_mcp(&mut self, ctx: &egui::Context) {
        self.settle_mcp_channel();
        if self.page != Page::Assistants {
            // Shown once: leaving the page forgets it.
            self.mcp.fresh_token = None;
        }
        // The channel keeps the rest, in order, and wakes the window for
        // them; it also drops what a connection that closed left behind.
        let incoming = self
            .mcp
            .channel
            .as_ref()
            .map(|channel| channel.take_at_most(CALLS_PER_FRAME))
            .unwrap_or_default();
        for call in incoming {
            self.take_mcp_call(ctx, call);
        }
        let now = Instant::now();
        self.finish_mcp_calls(now);
        // An archive that never answers wakes nothing: the call gives up by
        // its deadline whether or not anything else asks for a frame.
        if let Some(due) = self.mcp_deadline() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
        self.poll_mcp_log();
    }

    /// When the next waiting call gives up on its archive.
    pub(super) fn mcp_deadline(&self) -> Option<Instant> {
        self.mcp.pending.iter().map(|call| call.deadline).min()
    }

    /// Closes the channel, and with it every connection and its files.
    pub(super) fn stop_mcp(&mut self) {
        self.drop_mcp_calls();
        self.mcp.channel = None;
    }

    /// Quitting: sees the drafts still waiting for their worker through for
    /// at most `QUIT_DRAFT_WAIT`, after `stop_mcp` let every other call go.
    /// One the archive refuses is taken back, and what the chat held goes to
    /// the archive before the worker stops; one not confirmed by then stays
    /// as written, as one not confirmed in time does.
    pub(super) fn settle_mcp_drafts(&mut self) {
        let until = Instant::now() + QUIT_DRAFT_WAIT;
        loop {
            self.finish_mcp_calls(Instant::now());
            if self.mcp.pending.is_empty() || Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Drops the calls waiting for an archive, unanswered, as their channel
    /// or token goes. A draft already in a chat is seen through without an
    /// answer: one the archive refuses must still be taken back.
    fn drop_mcp_calls(&mut self) {
        self.mcp.pending.retain_mut(|call| {
            call.unheard = true;
            matches!(call.work, Work::Draft(_))
        });
    }

    /// The active account was unlinked: what was shared with assistants was
    /// the person's choice for that link alone. The next number linked here
    /// starts with nothing shared until the person allows it again, and the
    /// access log shown goes with the archive, which unlinking cleared.
    /// Calls still waiting end on their own, under the new unlink count.
    pub(super) fn forget_mcp_sharing(&mut self) {
        let account = self.account().id.clone();
        if self.account().settings.mcp != crate::mcp::policy::McpAccess::default() {
            self.account_mut().settings.mcp = crate::mcp::policy::McpAccess::default();
            self.account_mut().mark_settings_dirty();
        }
        if self
            .mcp
            .log
            .as_ref()
            .is_some_and(|(shown, _)| shown == &account)
        {
            self.mcp.log = None;
            self.mcp.log_stale = false;
        }
        if self
            .mcp
            .log_wait
            .as_ref()
            .is_some_and(|(asked, _)| asked == &account)
        {
            self.mcp.log_wait = None;
        }
        #[cfg(any(test, feature = "demo"))]
        self.mcp.demo_log.remove(&account);
    }

    /// Opens the channel while there is a token and closes it when there is
    /// none. While no account shares its chats it turns clients away, and
    /// the last account turned off closes those connected; their calls still
    /// here are dropped as their connections close (`Caller`).
    fn settle_mcp_channel(&mut self) {
        let Some(verifier) = self.settings.mcp_token_hash.clone() else {
            // Dropping the channel closes it, and it says so in the log.
            self.mcp.channel = None;
            self.drop_mcp_calls();
            return;
        };
        let enabled = self
            .accounts
            .iter()
            .any(|account| account.settings.mcp.enabled);
        if let Some(channel) = &self.mcp.channel {
            channel.set_enabled(enabled);
            return;
        }
        if self.mcp.failed.as_deref() == Some(verifier.as_str()) {
            return;
        }
        let waker = self.waker.clone();
        match Channel::start(&self.dirs.runtime, verifier.clone(), enabled, move || {
            waker.wake();
        }) {
            Ok(channel) => {
                self.mcp.channel = Some(channel);
                self.mcp.failed = None;
            }
            Err(error) => {
                log::warn!("assistants: could not open the channel: {error}");
                self.mcp.failed = Some(verifier);
            }
        }
    }

    fn take_mcp_call(&mut self, ctx: &egui::Context, incoming: Incoming) {
        let Incoming {
            connection,
            client,
            request,
            caller,
        } = incoming;
        // Its connection closed since it was taken: nobody would read the
        // answer, so the archive is not asked and no draft is written.
        if caller.gone() {
            return;
        }
        match self.answer_mcp(ctx, &client, request.call) {
            Step::Done(outcome) => self.reply_mcp(connection, request.id, outcome),
            Step::Wait(work) => self.mcp.pending.push(Pending {
                connection,
                caller,
                unheard: false,
                id: request.id,
                client,
                deadline: Instant::now() + ARCHIVE_WAIT,
                work,
            }),
        }
    }

    fn reply_mcp(&self, connection: u64, id: u64, outcome: Outcome) {
        if let Some(channel) = &self.mcp.channel {
            channel.reply(connection, &Reply { id, outcome });
        }
    }

    /// Answers one call, or starts the archive read it waits for.
    fn answer_mcp(&mut self, ctx: &egui::Context, client: &str, call: Call) -> Step {
        // Whoever sits at a locked MultiZap cannot read it, and an assistant
        // running there is no exception.
        if self.app_lock.is_locked() {
            return Step::Done(Outcome::Error(locked()));
        }
        let answered = match call {
            Call::ListAccounts => Ok(self.mcp_list_accounts(client)),
            Call::ListChats(args) => self.mcp_list_chats(client, &args),
            Call::GetChat(args) => self.mcp_get_chat(client, &args),
            Call::ReadMessages(args) => self.mcp_read_messages(client, &args),
            Call::SearchMessages(args) => self.mcp_search(client, &args),
            Call::WriteDraft(args) => self.mcp_write_draft(ctx, client, args),
        };
        answered.unwrap_or_else(|error| Step::Done(Outcome::Error(error)))
    }

    /// The accounts whose chats are shared, in the window's order.
    fn mcp_shared(&self) -> Vec<usize> {
        self.accounts
            .iter()
            .enumerate()
            .filter(|(_, account)| account.settings.mcp.enabled)
            .map(|(index, _)| index)
            .collect()
    }

    /// Whether the account at `index` holds its composer: it stands in a
    /// pane, the window's or the one beside, drawn or not. An account in no
    /// pane parked its composer's text among its drafts when it left.
    fn composer_held(&self, index: usize) -> bool {
        index == self.active || self.beside_index() == Some(index)
    }

    /// The account a call names, or the only one shared: it must share its
    /// chats and be linked.
    fn mcp_account(&self, named: Option<&str>) -> Result<usize, ToolError> {
        let shared = self.mcp_shared();
        let index = match named {
            Some(id) => shared
                .into_iter()
                .find(|&index| self.accounts[index].id.0 == id)
                .ok_or_else(account_not_found)?,
            None => match shared.as_slice() {
                [only] => *only,
                [] => return Err(account_not_found()),
                _ => {
                    return Err(error(
                        ErrorCode::AccountRequired,
                        "More than one account shares its chats. Pass account, as \
                         list_accounts gives it.",
                    ));
                }
            },
        };
        if !self.accounts[index].is_linked() {
            return Err(not_ready());
        }
        Ok(index)
    }

    /// The key behind chat references, made the first time one is needed.
    fn mcp_refs(&mut self) -> ChatRefs {
        if let Some(refs) = self.settings.mcp_ref_key.as_deref().and_then(ChatRefs::new) {
            return refs;
        }
        let key = policy::new_secret();
        let refs = ChatRefs::new(&key).expect("a new key is long enough");
        self.settings.mcp_ref_key = Some(key);
        self.save_settings();
        refs
    }

    /// The shared chat of account `index` that `reference` names.
    fn mcp_chat(&self, index: usize, refs: &ChatRefs, reference: &str) -> Result<Chat, ToolError> {
        let account = &self.accounts[index];
        let coverage = account.settings.mcp.coverage();
        refs.find(
            &account.id.0,
            reference.trim(),
            account.chats.iter().filter(|chat| coverage.covers(chat)),
        )
        .cloned()
        .ok_or_else(not_found)
    }

    /// The account `account` as it stands now, if it still lets assistants
    /// use `capability` under the link `unlinks` counted: a call that waited
    /// for an archive is answered only under what holds when it is, so
    /// locking MultiZap, taking a choice back or unlinking meanwhile keeps
    /// the answer in.
    fn mcp_still(
        &self,
        account: &AccountId,
        unlinks: u64,
        capability: Capability,
    ) -> Result<usize, ToolError> {
        if self.app_lock.is_locked() {
            return Err(locked());
        }
        let index = self
            .accounts
            .iter()
            .position(|held| &held.id == account)
            .ok_or_else(account_not_found)?;
        let held = &self.accounts[index];
        if !held.settings.mcp.enabled || held.unlinks != unlinks {
            return Err(account_not_found());
        }
        if !held.is_linked() {
            return Err(not_ready());
        }
        if !held.settings.mcp.allows(capability) {
            return Err(capability_off(capability));
        }
        Ok(index)
    }

    /// Whether account `index` still shares `chat`: filed, chosen and not
    /// locked.
    fn mcp_still_covers(&self, index: usize, chat: &str) -> bool {
        let account = &self.accounts[index];
        account
            .chats
            .iter()
            .any(|held| held.id == chat && account.settings.mcp.covers(held))
    }

    /// Writes a row to account `index`'s access log: never what was read,
    /// searched or drafted.
    fn log_mcp(
        &mut self,
        index: usize,
        client: &str,
        tool: &str,
        chat: Option<&str>,
        outcome: Result<u32, ErrorCode>,
    ) {
        let access = Access {
            at: crate::util::now(),
            client: client.to_owned(),
            tool: tool.to_owned(),
            chat: chat.map(str::to_owned),
            outcome: outcome_name(&outcome),
            items: outcome.unwrap_or(0),
        };
        let account = &self.accounts[index];
        let id = account.id.clone();
        #[cfg(any(test, feature = "demo"))]
        if account.backend.is_offline() {
            let log = self.mcp.demo_log.entry(id.clone()).or_default();
            log.insert(0, access.clone());
            log.truncate(crate::archive::mcp_access::LOG_SHOWN);
        }
        account.backend.send(Command::McpLogAccess {
            access,
            unlinks: account.unlinks,
        });
        if self.mcp.log.as_ref().is_some_and(|(shown, _)| shown == &id) {
            self.mcp.log_stale = true;
        }
    }

    /// Logs a call that ends here and turns its answer into the reply.
    fn finish_mcp(
        &mut self,
        index: usize,
        client: &str,
        tool: &str,
        chat: Option<&str>,
        answer: Result<(serde_json::Value, u32), ToolError>,
    ) -> Result<Step, ToolError> {
        let outcome = answer.as_ref().map(|(_, items)| *items).map_err(|e| e.code);
        self.log_mcp(index, client, tool, chat, outcome);
        answer.map(|(value, _)| Step::Done(Outcome::Ok(value)))
    }

    /// Asks account `index`'s archive. An offline demo has no worker, so
    /// the sample in memory answers instead.
    fn mcp_archive(&mut self, index: usize, query: McpQuery) -> mpsc::Receiver<McpAnswer> {
        let (reply, waiting) = mpsc::channel();
        #[cfg(any(test, feature = "demo"))]
        if self.accounts[index].backend.is_offline() {
            let answer = self.run_as(index, |app| app.mcp_demo_answer(&query));
            let _ = reply.send(answer);
        }
        self.accounts[index]
            .backend
            .send(Command::McpQuery { query, reply });
        waiting
    }

    fn mcp_list_accounts(&mut self, client: &str) -> Step {
        let shared = self.mcp_shared();
        let accounts: Vec<AccountOut> = shared
            .iter()
            .map(|&index| {
                let account = &self.accounts[index];
                let access = &account.settings.mcp;
                AccountOut {
                    account: account.id.0.clone(),
                    name: mcp_account_name(account, self.locale),
                    status: link_state(&account.link),
                    unread_chats: mcp_unread_chats(account),
                    capabilities: access.capabilities(),
                    scope: access.scope(),
                }
            })
            .collect();
        let items = u32::try_from(accounts.len()).unwrap_or(u32::MAX);
        for &index in &shared {
            self.log_mcp(index, client, "list_accounts", None, Ok(items));
        }
        let value = serde_json::to_value(AccountsOut { accounts }).expect("accounts serialize");
        Step::Done(Outcome::Ok(value))
    }

    fn mcp_list_chats(&mut self, client: &str, args: &ListChatsArgs) -> Result<Step, ToolError> {
        let index = self.mcp_account(args.account.as_deref())?;
        let refs = self.mcp_refs();
        let answer = bounded(args.limit, CHAT_DEFAULT, CHAT_LIMIT, "limit").map(|limit| {
            let held = self.composer_held(index);
            self.run_as(index, |app| app.mcp_chats(&refs, args, limit, held))
        });
        self.finish_mcp(index, client, "list_chats", None, answer)
    }

    /// `list_chats` as the active account: pinned chats first, then the
    /// newest activity, as the chat list orders them.
    fn mcp_chats(
        &self,
        refs: &ChatRefs,
        args: &ListChatsArgs,
        limit: usize,
        held: bool,
    ) -> (serde_json::Value, u32) {
        let access = &self.account().settings.mcp;
        let account = &self.account().id.0;
        let needle = crate::util::search_key(args.query.as_deref().unwrap_or("").trim());
        let coverage = access.coverage();
        let mut chats: Vec<&Chat> = self
            .chats
            .iter()
            .filter(|chat| coverage.covers(chat))
            .filter(|chat| args.include_archived || !chat.archived)
            .filter(|chat| !args.unread_only || chat.looks_unread())
            .filter(|chat| {
                needle.is_empty() || self.name_matches(&self.mcp_chat_title(refs, chat), &needle)
            })
            .collect();
        chats.sort_unstable_by_key(|chat| list_rank(chat));
        let offset = args.offset.unwrap_or(0) as usize;
        let more = chats.len() > offset.saturating_add(limit);
        let end = offset.saturating_add(limit).min(chats.len());
        // Ties go by the opaque reference, never by the chat's id: the order
        // of the ids would tell an assistant how the numbers behind them
        // compare. Only the runs of equal rank that reach into the page need
        // their references: whatever ranks before them comes before the
        // page, and whatever ranks after them comes after it.
        let mut run: Vec<(&Chat, String)> = Vec::new();
        let mut skip = 0;
        if offset < end {
            let first = list_rank(chats[offset]);
            let last = list_rank(chats[end - 1]);
            let start = chats.partition_point(|chat| list_rank(chat) < first);
            let stop = chats.partition_point(|chat| list_rank(chat) <= last);
            run = chats[start..stop]
                .iter()
                .map(|&chat| (chat, refs.of(account, &chat.id)))
                .collect();
            run.sort_unstable_by(|(a, a_ref), (b, b_ref)| {
                list_rank(a)
                    .cmp(&list_rank(b))
                    .then_with(|| a_ref.cmp(b_ref))
            });
            skip = offset - start;
        }
        let now = crate::util::now();
        let read = access.allows(Capability::Read);
        let page: Vec<ChatOut> = run
            .into_iter()
            .skip(skip)
            .take(end.saturating_sub(offset))
            .map(|(chat, reference)| ChatOut {
                chat: reference,
                name: self.mcp_chat_title(refs, chat),
                kind: kind_of(chat),
                unread: chat.unread,
                marked_unread: chat.marked_unread,
                last_activity: (chat.last_activity > 0).then(|| stamp(chat.last_activity)),
                archived: chat.archived,
                pinned: chat.pinned,
                muted: chat.muted(now),
                has_draft: if held {
                    self.has_draft(&chat.id)
                } else {
                    self.parked_draft(&chat.id)
                },
                last_message: chat
                    .last
                    .as_ref()
                    .filter(|_| read)
                    .map(|last| self.mcp_last(refs, chat, last)),
            })
            .collect();
        let items = u32::try_from(page.len()).unwrap_or(u32::MAX);
        let out = ChatsOut {
            chats: page,
            next_offset: more.then(|| u32::try_from(offset + limit).unwrap_or(u32::MAX)),
        };
        (serde_json::to_value(out).expect("chats serialize"), items)
    }

    fn mcp_last(&self, refs: &ChatRefs, chat: &Chat, last: &LastMessage) -> LastMessageOut {
        LastMessageOut {
            from_me: last.from_me,
            sender: (chat.is_group() && !last.from_me)
                .then(|| self.mcp_person(refs, &last.sender, last.sender_name.as_deref())),
            summary: clipped(
                self.mcp_summary(refs, &last.summary, last.labelled),
                SUMMARY_MAX,
            ),
        }
    }

    fn mcp_get_chat(&mut self, client: &str, args: &GetChatArgs) -> Result<Step, ToolError> {
        let index = self.mcp_account(args.account.as_deref())?;
        let refs = self.mcp_refs();
        let found = self.mcp_chat(index, &refs, &args.chat);
        let chat_id = found.as_ref().ok().map(|chat| chat.id.clone());
        let answer = found.map(|chat| {
            let held = self.composer_held(index);
            let detail = self.run_as(index, |app| app.mcp_detail(&refs, &chat, held));
            (serde_json::to_value(detail).expect("a chat serializes"), 1)
        });
        self.finish_mcp(index, client, "get_chat", chat_id.as_deref(), answer)
    }

    /// `get_chat` as the active account.
    fn mcp_detail(&self, refs: &ChatRefs, chat: &Chat, held: bool) -> ChatDetailOut {
        let read = self.account().settings.mcp.allows(Capability::Read);
        let now = crate::util::now();
        let admins = chat
            .group_settings
            .as_ref()
            .map_or(&[][..], |settings| settings.admins.as_slice());
        let super_admins = chat
            .group_settings
            .as_ref()
            .map_or(&[][..], |settings| settings.super_admins.as_slice());
        let members = if read {
            chat.participants
                .iter()
                .map(|id| MemberOut {
                    name: self.mcp_person(refs, id, None),
                    admin: admins.contains(id) || super_admins.contains(id),
                    me: self.me.as_deref() == Some(id.as_str()),
                })
                .collect()
        } else {
            Vec::new()
        };
        ChatDetailOut {
            chat: refs.of(&self.account().id.0, &chat.id),
            name: self.mcp_chat_title(refs, chat),
            kind: kind_of(chat),
            unread: chat.unread,
            unread_mention: chat.unread_mention.is_some(),
            archived: chat.archived,
            muted: chat.muted(now),
            muted_until: chat.muted_until.filter(|&until| until > now).map(stamp),
            can_post: chat.can_write(),
            disappearing_seconds: chat.ephemeral_expiration.filter(|&seconds| seconds > 0),
            description: chat
                .group_description
                .clone()
                .filter(|text| read && !text.trim().is_empty())
                .map(|text| clipped(text, TEXT_MAX)),
            members,
            member_count: u32::try_from(chat.participants.len()).unwrap_or(u32::MAX),
            draft: read
                .then(|| self.mcp_draft_shown(refs, chat, held))
                .flatten(),
        }
    }

    /// The chat's unsent text as an assistant reads it, as the active
    /// account, with its mentions named as a message's are. A mention the
    /// composer completed holds the name the window offered, which for
    /// someone without one is their number: it is the app's writing, not the
    /// person's, so it goes as their label. A draft kept from an earlier run
    /// has lost which mentions it held, so a member still known by no name
    /// is found by the name the window offers them now. While a message is
    /// being edited, the composer holds its text with the `@` tokens the
    /// protocol carries, named by the edited message's own mentions; any
    /// token left over is named as [`Self::mcp_mention_tokens`] names it.
    fn mcp_draft_shown(&self, refs: &ChatRefs, chat: &Chat, held: bool) -> Option<String> {
        let open = held && self.open_chat.as_deref() == Some(chat.id.as_str());
        let text = self.draft_text(&chat.id, open)?;
        let picked = if open {
            self.composer_mentions.as_slice()
        } else {
            self.draft_mentions
                .get(&chat.id)
                .map_or(&[][..], Vec::as_slice)
        };
        let mut named: Vec<(String, String)> = picked
            .iter()
            .map(|mention| (mention.name.clone(), mention.id.clone()))
            .collect();
        if chat.is_group() {
            let members: Vec<(String, String)> = self
                .participant_list(chat)
                .into_iter()
                .filter(|(_, name)| self.mcp_nameless(name))
                .collect();
            let mut uses = std::collections::HashMap::new();
            for (_, name) in &members {
                *uses.entry(name.as_str()).or_insert(0) += 1;
            }
            // "Unknown" names several people: such a name stays as it is,
            // as it names no one in particular and carries no number.
            named.extend(
                members
                    .iter()
                    .filter(|(_, name)| uses[name.as_str()] == 1)
                    .map(|(id, name)| (name.clone(), id.clone())),
            );
        }
        let mut text = self.mcp_named_mentions(refs, &text, &named);
        if open && let Some(message) = self.mcp_editing() {
            text = crate::markup::name_mentions(&text, &self.mcp_mention_list(refs, message));
        }
        Some(clipped(self.mcp_mention_tokens(refs, &text), TEXT_MAX))
    }

    /// `text` with each `@name` among `named`, as the composer wrote it,
    /// naming its person as [`Self::mcp_mention_name`] names them: the
    /// longest name that ends where a word does, as the composer itself
    /// finds the mentions it completed when it sends.
    fn mcp_named_mentions(
        &self,
        refs: &ChatRefs,
        text: &str,
        named: &[(String, String)],
    ) -> String {
        if named.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('@') {
            out.push_str(&rest[..at]);
            out.push('@');
            let after = &rest[at + 1..];
            // The first of equally long names wins, so a mention the
            // composer completed comes before a member found by name.
            let found = named
                .iter()
                .rev()
                .filter(|(name, _)| !name.is_empty())
                .filter(|(name, _)| {
                    after.strip_prefix(name.as_str()).is_some_and(|tail| {
                        tail.chars()
                            .next()
                            .is_none_or(|character| !character.is_alphanumeric())
                    })
                })
                .max_by_key(|(name, _)| name.len());
            match found {
                Some((name, id)) => {
                    out.push_str(&self.mcp_mention_name(refs, id));
                    rest = &after[name.len()..];
                }
                None => rest = after,
            }
        }
        out.push_str(rest);
        out
    }

    /// The message the open chat's composer is editing, as the window found
    /// it to edit: in the conversation, else among the starred.
    fn mcp_editing(&self) -> Option<&Message> {
        let chat = self.open_chat.as_deref()?;
        let id = self.editing.as_deref()?;
        self.conversations
            .get(chat)
            .and_then(|conversation| conversation.message(id))
            .or_else(|| {
                self.starred
                    .iter()
                    .find(|entry| entry.message.chat == chat && entry.message.id == id)
                    .map(|entry| &entry.message)
            })
    }

    /// The chat's unsent text: the composer's while it is `open` there,
    /// else the stored draft.
    fn draft_text(&self, chat: &str, open: bool) -> Option<String> {
        let text = if open {
            self.composer.clone()
        } else {
            self.drafts.get(chat).cloned().unwrap_or_default()
        };
        (!text.trim().is_empty()).then_some(text)
    }

    fn mcp_read_messages(
        &mut self,
        client: &str,
        args: &ReadMessagesArgs,
    ) -> Result<Step, ToolError> {
        let index = self.mcp_account(args.account.as_deref())?;
        let refs = self.mcp_refs();
        let asked = self.mcp_page_asked(index, &refs, args);
        match asked {
            Err((chat, error)) => {
                self.log_mcp(
                    index,
                    client,
                    "read_messages",
                    chat.as_deref(),
                    Err(error.code),
                );
                Err(error)
            }
            Ok(PageAsked {
                chat,
                before,
                limit,
            }) => {
                let waiting = self.mcp_archive(
                    index,
                    McpQuery::Page {
                        chat: chat.clone(),
                        before,
                        limit,
                        deadline: Instant::now() + ARCHIVE_WAIT,
                    },
                );
                Ok(Step::Wait(Work::Page {
                    account: self.accounts[index].id.clone(),
                    unlinks: self.accounts[index].unlinks,
                    chat,
                    waiting,
                }))
            }
        }
    }

    /// What `read_messages` asks the archive for, once it is allowed; a
    /// refusal carries the chat once it is known, for the log.
    fn mcp_page_asked(
        &self,
        index: usize,
        refs: &ChatRefs,
        args: &ReadMessagesArgs,
    ) -> Result<PageAsked, (Option<ChatId>, ToolError)> {
        if !self.accounts[index].settings.mcp.allows(Capability::Read) {
            return Err((None, capability_off(Capability::Read)));
        }
        let chat = self
            .mcp_chat(index, refs, &args.chat)
            .map_err(|e| (None, e))?;
        let checked = bounded(args.limit, PAGE_DEFAULT, PAGE_LIMIT, "limit").and_then(|limit| {
            let before = match args.before.as_deref() {
                None => None,
                Some(cursor) => {
                    let (timestamp, message) = crate::mcp::protocol::parse_cursor(cursor)
                        .ok_or_else(|| {
                            invalid("before must be a next_before that read_messages gave.")
                        })?;
                    Some(McpBefore {
                        timestamp,
                        message,
                        refs: refs.clone(),
                        account: self.accounts[index].id.0.clone(),
                    })
                }
            };
            Ok((before, limit))
        });
        match checked {
            Ok((before, limit)) => Ok(PageAsked {
                chat: chat.id,
                before,
                limit,
            }),
            Err(error) => Err((Some(chat.id), error)),
        }
    }

    fn mcp_search(&mut self, client: &str, args: &SearchMessagesArgs) -> Result<Step, ToolError> {
        // Which accounts: the one named, or every shared account that
        // allows searching.
        let candidates: Vec<usize> = match args.account.as_deref() {
            Some(_) => vec![self.mcp_account(args.account.as_deref())?],
            None => {
                let shared = self.mcp_shared();
                if shared.is_empty() {
                    return Err(account_not_found());
                }
                let searching: Vec<usize> = shared
                    .into_iter()
                    .filter(|&index| self.accounts[index].settings.mcp.allows(Capability::Search))
                    .collect();
                if searching.is_empty() {
                    return Err(capability_off(Capability::Search));
                }
                // One not linked yet is searched as not ready, so the answer
                // says it is incomplete rather than that nothing matches.
                if !searching
                    .iter()
                    .any(|&index| self.accounts[index].is_linked())
                {
                    return Err(not_ready());
                }
                searching
            }
        };
        let refs = self.mcp_refs();
        let checked = (|| {
            let query = args.query.trim();
            let length = query.chars().count();
            if !(QUERY_MIN..=QUERY_MAX).contains(&length) {
                return Err(invalid(format!(
                    "query must be {QUERY_MIN} to {QUERY_MAX} characters."
                )));
            }
            let limit = bounded(args.limit, HIT_DEFAULT, HIT_LIMIT, "limit")?;
            let from = day(args.from.as_deref(), "from", false)?;
            let until = day(args.until.as_deref(), "until", true)?;
            if let (Some(from), Some(until)) = (from, until)
                && from >= until
            {
                return Err(invalid("from must not be after until."));
            }
            Ok((query.to_owned(), limit, from, until))
        })();
        let (needle, limit, from, until) = match checked {
            Ok(checked) => checked,
            Err(error) => {
                for &index in &candidates {
                    self.log_mcp(index, client, "search_messages", None, Err(error.code));
                }
                return Err(error);
            }
        };
        // The chat named picks its account: a reference is one account's.
        let mut asked: Vec<(usize, Vec<ChatId>)> = Vec::new();
        let mut chat_named = None;
        match args.chat.as_deref() {
            Some(reference) => {
                let found = candidates.iter().find_map(|&index| {
                    self.mcp_chat(index, &refs, reference)
                        .ok()
                        .map(|c| (index, c))
                });
                let Some((index, chat)) = found else {
                    if let [only] = candidates.as_slice() {
                        self.log_mcp(
                            *only,
                            client,
                            "search_messages",
                            None,
                            Err(ErrorCode::NotFound),
                        );
                    }
                    return Err(not_found());
                };
                if !self.accounts[index].settings.mcp.allows(Capability::Search) {
                    let error = capability_off(Capability::Search);
                    self.log_mcp(
                        index,
                        client,
                        "search_messages",
                        Some(&chat.id),
                        Err(error.code),
                    );
                    return Err(error);
                }
                chat_named = Some(chat.id.clone());
                asked.push((index, vec![chat.id]));
            }
            None => {
                for &index in &candidates {
                    let account = &self.accounts[index];
                    if !account.settings.mcp.allows(Capability::Search) {
                        let error = capability_off(Capability::Search);
                        self.log_mcp(index, client, "search_messages", None, Err(error.code));
                        return Err(error);
                    }
                    let coverage = account.settings.mcp.coverage();
                    let chats = account
                        .chats
                        .iter()
                        .filter(|chat| coverage.covers(chat))
                        .map(|chat| chat.id.clone())
                        .collect();
                    asked.push((index, chats));
                }
            }
        }
        // The worker stops searching when this call stops waiting for it.
        let deadline = Instant::now() + ARCHIVE_WAIT;
        let accounts = asked
            .into_iter()
            .map(|(index, chats)| {
                let account = self.accounts[index].id.clone();
                let unlinks = self.accounts[index].unlinks;
                if !self.accounts[index].is_linked() {
                    return Searched {
                        account,
                        unlinks,
                        waiting: mpsc::channel().1,
                        chats,
                        answer: Some(Answered::Archive(McpAnswer::NotReady)),
                    };
                }
                Searched {
                    account,
                    unlinks,
                    waiting: self.mcp_archive(
                        index,
                        McpQuery::Search {
                            chats: chats.clone(),
                            needle: needle.clone(),
                            from,
                            until,
                            limit: hits_asked(limit),
                            deadline,
                        },
                    ),
                    chats,
                    answer: None,
                }
            })
            .collect();
        Ok(Step::Wait(Work::Search {
            limit,
            needle,
            chat: chat_named,
            accounts,
        }))
    }

    fn mcp_write_draft(
        &mut self,
        ctx: &egui::Context,
        client: &str,
        args: WriteDraftArgs,
    ) -> Result<Step, ToolError> {
        let index = self.mcp_account(args.account.as_deref())?;
        let refs = self.mcp_refs();
        let found = if self.accounts[index].settings.mcp.allows(Capability::Draft) {
            self.mcp_chat(index, &refs, &args.chat)
        } else {
            Err(capability_off(Capability::Draft))
        };
        let chat = match found {
            Ok(chat) => chat,
            Err(error) => {
                self.log_mcp(index, client, "write_draft", None, Err(error.code));
                return Err(error);
            }
        };
        match self.mcp_draft(ctx, index, &chat, client, args) {
            Ok(written) => Ok(Step::Wait(Work::Draft(Box::new(written)))),
            Err(error) => {
                self.log_mcp(
                    index,
                    client,
                    "write_draft",
                    Some(&chat.id),
                    Err(error.code),
                );
                Err(error)
            }
        }
    }

    /// Writes the draft as `docs/specs/mcp.md` 4.6 says: into the composer
    /// while the chat is open in a pane, else into its stored draft, and to
    /// the archive either way, never sending anything. The call is answered
    /// once the worker says the archive holds it (`settle_draft`); a worker
    /// that cannot take it leaves the chat as it was.
    fn mcp_draft(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        chat: &Chat,
        client: &str,
        args: WriteDraftArgs,
    ) -> Result<DraftWritten, ToolError> {
        if args.text.trim().is_empty() {
            return Err(invalid("text must not be empty."));
        }
        if args.text.chars().count() > DRAFT_MAX {
            return Err(invalid(format!(
                "text must be at most {DRAFT_MAX} characters."
            )));
        }
        if !chat.can_write() {
            return Err(error(
                ErrorCode::CannotPost,
                "The person cannot post in this chat, so it takes no draft.",
            ));
        }
        let account = &self.accounts[index];
        // One draft at a time in a chat: the one before may still be taken
        // back, and it would take this one's text, or bring back its own.
        let saving = self.mcp.pending.iter().any(|call| {
            matches!(&call.work, Work::Draft(written)
                if written.account == account.id
                    && written.unlinks == account.unlinks
                    && written.chat == chat.id)
        });
        if saving {
            return Err(error(
                ErrorCode::ComposerBusy,
                "A draft written for this chat is still being saved. Try again shortly.",
            ));
        }
        let live = self.composer_held(index);
        let open = live && account.open_chat.as_deref() == Some(chat.id.as_str());
        let recording = self
            .recording_chat
            .as_ref()
            .is_some_and(|(id, recorded)| id == &account.id && recorded == &chat.id);
        let staged = if open {
            !account.pending.is_empty()
        } else {
            account
                .attachment_drafts
                .get(&chat.id)
                .is_some_and(|draft| !draft.pending.is_empty())
        };
        if recording || staged || (open && account.editing.is_some()) {
            return Err(error(
                ErrorCode::ComposerBusy,
                "The person is editing a message, recording a voice message or has \
                 attachments ready in this chat. Try again later.",
            ));
        }
        let existing = if open {
            account.composer.clone()
        } else {
            account.drafts.get(&chat.id).cloned().unwrap_or_default()
        };
        let replaced = !existing.trim().is_empty();
        if replaced && !args.replace {
            return Err(error(
                ErrorCode::DraftExists,
                "The chat already has a draft. Read it with get_chat and ask the person \
                 before replacing it, with replace set.",
            ));
        }
        let text = args.text;
        let undoable = !self.window_hidden;
        let before = DraftBefore {
            text: existing,
            mentions: if open {
                account.composer_mentions.clone()
            } else {
                account
                    .draft_mentions
                    .get(&chat.id)
                    .cloned()
                    .unwrap_or_default()
            },
            assistant: account.assistant_drafts.get(&chat.id).cloned(),
            prefilled: if open {
                account.prefilled.clone()
            } else {
                None
            },
            stored: (open && account.prefilled.is_some())
                .then(|| {
                    account.drafts.get(&chat.id).map(|text| {
                        let mentions = account.draft_mentions.get(&chat.id);
                        (text.clone(), mentions.cloned().unwrap_or_default())
                    })
                })
                .flatten(),
        };
        // The archive stores the text and its mark together, for this link
        // only. Asked before anything changes here: a worker that is gone
        // stores nothing, and then the chat stays as it was.
        let (reply, waiting) = mpsc::channel();
        #[cfg(any(test, feature = "demo"))]
        let demo = account.backend.is_offline();
        #[cfg(not(any(test, feature = "demo")))]
        let demo = false;
        if demo {
            // An offline demo has no worker, and stores nothing.
            let _ = reply.send(DraftStored::Stored);
        }
        let queued = account.backend.queue(Command::AssistantDraft {
            chat: chat.id.clone(),
            text: text.clone(),
            unlinks: account.unlinks,
            reply: Some(reply),
        });
        if !queued && !demo {
            return Err(draft_not_saved());
        }
        // An account in no pane is not `live`: its composer text was parked
        // among its drafts when it left its pane, so the draft goes there
        // and comes back into the composer when the account does.
        self.run_as(index, |app| {
            if open {
                app.put_in_composer(ctx, text.clone(), undoable);
            } else {
                app.draft_mentions.remove(&chat.id);
                app.drafts.insert(chat.id.clone(), text.clone());
            }
            // Nobody has looked at it yet: no link in it is previewed, here
            // or after a restart, until the person edits it or clicks the
            // composer.
            app.assistant_drafts.insert(chat.id.clone(), text.clone());
        });
        let notice = (open && undoable).then(|| {
            self.toast(
                crate::i18n::gettext(self.locale, "Draft written by {client}")
                    .replace("{client}", client),
            );
            self.toasts.last().map(|toast| toast.id)
        });
        Ok(DraftWritten {
            account: self.accounts[index].id.clone(),
            unlinks: self.accounts[index].unlinks,
            chat: chat.id.clone(),
            text,
            before,
            out: DraftOut {
                replaced,
                shown_in_composer: open,
            },
            waiting,
            notice: notice.flatten(),
        })
    }

    /// The answer to `write_draft` once the worker has said how storing the
    /// draft went, or `stored` is `None` as it did not say in time. A draft
    /// the archive refused is taken back where the chat still holds it as
    /// written; one whose fate is not known stays, as the archive may hold
    /// it. The answer goes out under what holds now, as a page's does.
    fn settle_draft(
        &mut self,
        written: &mut DraftWritten,
        stored: Option<DraftStored>,
        client: &str,
    ) -> Outcome {
        // The worker dropped it, as its link had ended, which the window
        // may not have heard yet: answered as any call its link outlived,
        // and not logged. Unlinking clears the chat's draft here too.
        if stored == Some(DraftStored::OtherLink) {
            return Outcome::Error(account_not_found());
        }
        let same_link = self
            .accounts
            .iter()
            .position(|held| held.id == written.account && held.unlinks == written.unlinks);
        if stored == Some(DraftStored::Failed)
            && let Some(index) = same_link
            && self.take_draft_back(index, written)
            && let Some(notice) = written.notice
        {
            // Its notice would announce a draft that is no longer there.
            self.toasts.retain(|toast| toast.id != notice);
        }
        let answer = self
            .mcp_still(&written.account, written.unlinks, Capability::Draft)
            .and_then(|index| {
                if self.mcp_still_covers(index, &written.chat) {
                    Ok(())
                } else {
                    Err(not_found())
                }
            })
            .and_then(|()| match stored {
                Some(DraftStored::Stored) => Ok(written.out),
                Some(DraftStored::Failed) => Err(draft_not_saved()),
                Some(DraftStored::OtherLink) => Err(account_not_found()),
                None => Err(draft_outcome_unknown()),
            });
        // Nor is one logged in an account whose link it outlived.
        if let Some(index) = same_link {
            let outcome = answer.as_ref().map(|_| 1).map_err(|e| e.code);
            let chat = written.chat.clone();
            self.log_mcp(index, client, "write_draft", Some(&chat), outcome);
        }
        match answer {
            Ok(out) => Outcome::Ok(serde_json::to_value(out).expect("a draft serializes")),
            Err(error) => Outcome::Error(error),
        }
    }

    /// Gives a chat back what it held before a draft the archive refused,
    /// while it still holds the draft exactly as written and nobody has
    /// looked at it: kept, it would be stored later without its mark, or
    /// lost at the next start. Text the person edited or clicked since is
    /// theirs and stays. The archive gets what the chat holds again, since
    /// leaving the chat meanwhile stores its draft. Says whether it did.
    fn take_draft_back(&mut self, index: usize, written: &mut DraftWritten) -> bool {
        let live = self.composer_held(index);
        let before = std::mem::take(&mut written.before);
        let (chat, text) = (written.chat.as_str(), written.text.as_str());
        self.run_as(index, |app| {
            let open = live && app.open_chat.as_deref() == Some(chat);
            let held = if open {
                Some(&app.composer)
            } else {
                app.drafts.get(chat)
            };
            // Editing a sent message puts its text in the composer, which
            // is then the message's, whatever it reads.
            let untouched = held.is_some_and(|held| held == text)
                && !(open && app.editing.is_some())
                && app
                    .assistant_drafts
                    .get(chat)
                    .is_some_and(|mark| mark == text);
            if !untouched {
                return false;
            }
            // A link's text the composer held, whether or not the chat is
            // still open: it is not a draft, and the chat's stored draft
            // stayed behind it.
            let prefill = before
                .prefilled
                .as_ref()
                .is_some_and(|(of, link)| of == chat && *link == before.text);
            let (stored, mentions) = if prefill {
                before.stored.unwrap_or_default()
            } else {
                (before.text.clone(), before.mentions.clone())
            };
            if open {
                app.composer = before.text;
                app.composer_mentions = before.mentions;
                app.prefilled = before.prefilled;
            } else if stored.trim().is_empty() {
                app.drafts.remove(chat);
                app.draft_mentions.remove(chat);
            } else {
                app.drafts.insert(chat.to_owned(), stored.clone());
                app.draft_mentions.insert(chat.to_owned(), mentions);
            }
            match &before.assistant {
                Some(mark) => app.assistant_drafts.insert(chat.to_owned(), mark.clone()),
                None => app.assistant_drafts.remove(chat),
            };
            // Behind a link's text in the open chat nothing was stored over
            // the chat's draft, which the archive still holds.
            if prefill && open {
                return true;
            }
            if before.assistant.as_ref() == Some(&stored) {
                app.backend.send(Command::AssistantDraft {
                    chat: chat.to_owned(),
                    text: stored,
                    unlinks: app.unlinks,
                    reply: None,
                });
            } else {
                app.store_draft(chat, &stored);
            }
            true
        })
    }

    /// Replaces the active account's composer text, without taking the
    /// keyboard or sending a typing notice. With the window open the change
    /// goes into the composer's undo history, so Ctrl+Z brings the earlier
    /// text back. Only a gesture begun after the composer has drawn the new
    /// text sends it (`ui::send_gate`): a key or click already on its way
    /// was meant for what it held before.
    pub(super) fn put_in_composer(&mut self, ctx: &egui::Context, text: String, undoable: bool) {
        if undoable {
            // The history belongs to this composer's owner (account, chat,
            // edit), which may have changed since it was last drawn: settle
            // that first, as drawing would, or drawing would then clear the
            // step added here.
            self.prepare_composer_undo(ctx);
            let id = crate::ui::pane_id("composer-text");
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            let end = |text: &str| {
                egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))
            };
            let before = state
                .cursor
                .char_range()
                .unwrap_or_else(|| end(&self.composer));
            let mut undo = state.undoer();
            undo.add_undo(&(before, self.composer.clone()));
            let after = end(&text);
            // Feeding the new state clears redos left by an earlier Undo.
            undo.feed_state(ctx.input(|input| input.time), &(after, text.clone()));
            state.set_undoer(undo);
            state.cursor.set_char_range(Some(after));
            egui::TextEdit::store_state(ctx, id, state);
            self.remember_replaced(&text);
        }
        self.composer = text;
        // What an assistant wrote counts as the person's draft, never as a
        // link's text, and carries no mentions of its own.
        self.prefilled = None;
        self.composer_mentions.clear();
        self.emoji_start = None;
        self.mention_start = None;
    }

    /// Finishes the calls whose archive answered, or whose time ran out, and
    /// drops those whose connection closed: they are neither answered nor
    /// logged, and none outlives its connection by more than a frame, so no
    /// more wait here than the open connections' places (`IN_FLIGHT` each).
    fn finish_mcp_calls(&mut self, now: Instant) {
        if self.mcp.pending.is_empty() {
            return;
        }
        for mut call in std::mem::take(&mut self.mcp.pending) {
            // A draft is already in its chat: it is seen through unheard,
            // as one the archive refuses must still be taken back.
            let heard = !call.unheard && !call.caller.gone();
            if !heard && !matches!(call.work, Work::Draft(_)) {
                continue;
            }
            let late = now >= call.deadline;
            match self.settle_mcp_work(&mut call.work, &call.client, late) {
                Some(outcome) if heard => self.reply_mcp(call.connection, call.id, outcome),
                Some(_) => {}
                None => self.mcp.pending.push(call),
            }
        }
    }

    /// The reply for `work`, once its archive has answered.
    fn settle_mcp_work(&mut self, work: &mut Work, client: &str, late: bool) -> Option<Outcome> {
        match work {
            Work::Page {
                account,
                unlinks,
                chat,
                waiting,
            } => {
                // What held when it was asked may not hold now: the answer
                // goes out only under what does, and a call no longer
                // allowed ends at once rather than when its archive answers.
                let allowed = self
                    .mcp_still(account, *unlinks, Capability::Read)
                    .and_then(|index| {
                        if self.mcp_still_covers(index, chat) {
                            Ok(index)
                        } else {
                            Err(not_found())
                        }
                    });
                let index = match allowed {
                    Ok(index) => index,
                    Err(error) => {
                        // A call asked under a link that has since ended is
                        // not logged: unlinking cleared that link's log, and
                        // the next link's must not name its chats.
                        if let Some(index) = self.accounts.iter().position(|a| &a.id == account)
                            && self.accounts[index].unlinks == *unlinks
                        {
                            let chat = chat.clone();
                            self.log_mcp(
                                index,
                                client,
                                "read_messages",
                                Some(&chat),
                                Err(error.code),
                            );
                        }
                        return Some(Outcome::Error(error));
                    }
                };
                let answer = match waiting.try_recv() {
                    Ok(answer) => Ok(answer),
                    Err(mpsc::TryRecvError::Empty) if !late => return None,
                    Err(mpsc::TryRecvError::Empty) => Err(timed_out()),
                    Err(mpsc::TryRecvError::Disconnected) => Err(internal()),
                };
                let chat = chat.clone();
                let refs = self.mcp_refs();
                let answer = answer.and_then(|answer| match answer {
                    McpAnswer::Page { messages, complete } => {
                        Ok(self.run_as(index, |app| app.mcp_page(&refs, messages, complete)))
                    }
                    McpAnswer::NotReady => Err(not_ready()),
                    McpAnswer::NoChat => Err(not_found()),
                    McpAnswer::UnknownCursor => Err(invalid(
                        "before names no message this chat still has. Read again without before.",
                    )),
                    McpAnswer::TimedOut => Err(timed_out()),
                    McpAnswer::Hits { .. } | McpAnswer::Failed => Err(internal()),
                });
                let outcome = answer.as_ref().map(|(_, items)| *items).map_err(|e| e.code);
                self.log_mcp(index, client, "read_messages", Some(&chat), outcome);
                Some(match answer {
                    Ok((value, _)) => Outcome::Ok(value),
                    Err(error) => Outcome::Error(error),
                })
            }
            Work::Search {
                limit,
                needle,
                chat,
                accounts,
            } => {
                if self.app_lock.is_locked() {
                    return Some(Outcome::Error(locked()));
                }
                for searched in accounts.iter_mut().filter(|s| s.answer.is_none()) {
                    searched.answer = match searched.waiting.try_recv() {
                        Ok(answer) => Some(Answered::Archive(answer)),
                        Err(mpsc::TryRecvError::Empty) if !late => None,
                        Err(mpsc::TryRecvError::Empty) => Some(Answered::TimedOut),
                        Err(mpsc::TryRecvError::Disconnected) => {
                            Some(Answered::Archive(McpAnswer::Failed))
                        }
                    };
                }
                if accounts.iter().any(|searched| searched.answer.is_none()) {
                    return None;
                }
                let (limit, chat) = (*limit, chat.clone());
                let searched = std::mem::take(accounts);
                Some(self.mcp_hits(client, limit, needle, chat.as_deref(), searched))
            }
            Work::Draft(written) => {
                let stored = match written.waiting.try_recv() {
                    Ok(stored) => Some(stored),
                    Err(mpsc::TryRecvError::Empty) if !late => return None,
                    // Out of time, or the worker went before it said: the
                    // archive may hold the draft or not.
                    Err(_) => None,
                };
                Some(self.settle_draft(written, stored, client))
            }
        }
    }

    /// `read_messages`' page as the active account: oldest first, cut short
    /// of the reply budget from the oldest end, with the cursor where it
    /// stopped. Every message fits the budget on its own (`clipped`), so a
    /// page holds at least one while the chat has any, and a cursor always
    /// moves back.
    fn mcp_page(
        &self,
        refs: &ChatRefs,
        messages: Vec<Message>,
        complete: bool,
    ) -> (serde_json::Value, u32) {
        let mut kept: Vec<MessageOut> = Vec::new();
        let mut used = 0;
        let mut cut = false;
        for message in messages.iter().rev() {
            let out = self.mcp_message(refs, message);
            used += size(&out);
            if used > REPLY_BUDGET {
                cut = true;
                break;
            }
            kept.push(out);
        }
        kept.reverse();
        let oldest = messages.len() - kept.len();
        let next_before = (cut || !complete)
            .then(|| messages.get(oldest))
            .flatten()
            .map(|message| {
                let reference = refs.message(&self.account().id.0, &message.chat, &message.id);
                crate::mcp::protocol::cursor(message.timestamp, &reference)
            });
        let items = u32::try_from(kept.len()).unwrap_or(u32::MAX);
        let out = MessagesOut {
            messages: kept,
            next_before,
            complete: complete && !cut,
        };
        (
            serde_json::to_value(out).expect("messages serialize"),
            items,
        )
    }

    /// `search_messages`' answer from every account it asked, newest first
    /// across them, logged in each. An account that still shares its chats
    /// and allows searching but did not answer in full (out of time, not
    /// ready, its archive unread) makes the answer `incomplete`, while the
    /// others' hits still go out. One that no longer shares them, or a chat
    /// that is no longer shared, just leaves the search's scope: nothing in
    /// the answer tells which. With no account answering, the call fails.
    fn mcp_hits(
        &mut self,
        client: &str,
        limit: usize,
        needle: &str,
        chat: Option<&str>,
        searched: Vec<Searched>,
    ) -> Outcome {
        let key = crate::mcp::search::key(needle);
        let refs = self.mcp_refs();
        let mut found: Vec<(usize, Message)> = Vec::new();
        let mut truncated = false;
        // The failure of an account still searched, which leaves the answer
        // incomplete, and of one that left the search's scope, which does
        // not: `not_ready` first, else the last one.
        let mut missed: Option<ToolError> = None;
        let mut left: Option<ToolError> = None;
        let mut answered = false;
        let mut results = Vec::new();
        for Searched {
            account,
            unlinks,
            chats: asked,
            answer,
            ..
        } in searched
        {
            let Some(index) = self.accounts.iter().position(|a| a.id == account) else {
                continue;
            };
            // Still shared, under the same link, for searching, whatever
            // its link is doing now: a failure here is a part of the scope
            // left unsearched.
            let access = &self.accounts[index].settings.mcp;
            let in_scope = access.enabled
                && self.accounts[index].unlinks == unlinks
                && access.allows(Capability::Search);
            // Each account's hits go out only under what it allows now, and
            // only from chats it still shares. A failure says whether it
            // leaves the scope still shared unsearched.
            let result: Result<(), (ToolError, bool)> = match (
                self.mcp_still(&account, unlinks, Capability::Search),
                answer,
            ) {
                (Err(error), _) => Err((error, in_scope)),
                // A chat named that is no longer shared answers as one that
                // never was, whatever its archive found.
                (Ok(_), Some(Answered::Archive(McpAnswer::Hits { .. })))
                    if chat.is_some_and(|named| !self.mcp_still_covers(index, named)) =>
                {
                    Err((not_found(), false))
                }
                (
                    Ok(_),
                    Some(Answered::Archive(McpAnswer::Hits {
                        messages,
                        truncated: more,
                    })),
                ) => {
                    answered = true;
                    let held = &self.accounts[index];
                    let coverage = held.settings.mcp.coverage();
                    let shared: std::collections::HashSet<ChatId> = held
                        .chats
                        .iter()
                        .filter(|held_chat| coverage.covers(held_chat))
                        .map(|held_chat| held_chat.id.clone())
                        .collect();
                    // The archive's word that there were more counts only
                    // while every chat it searched is still shared: the
                    // more may have been in one that is not.
                    truncated |= more && asked.iter().all(|searched| shared.contains(searched));
                    found.extend(
                        messages
                            .into_iter()
                            .filter(|message| shared.contains(&message.chat))
                            .map(|message| (index, message)),
                    );
                    Ok(())
                }
                (Ok(_), Some(Answered::Archive(McpAnswer::NotReady))) => Err((not_ready(), true)),
                (Ok(_), Some(Answered::Archive(McpAnswer::TimedOut))) => {
                    Err((search_too_long(), true))
                }
                (Ok(_), Some(Answered::TimedOut)) => Err((timed_out(), true)),
                (Ok(_), _) => Err((internal(), true)),
            };
            if let Err((error, still)) = &result {
                let kept = if *still { &mut missed } else { &mut left };
                if kept
                    .as_ref()
                    .is_none_or(|first| first.code != ErrorCode::NotReady)
                {
                    *kept = Some(error.clone());
                }
            }
            // Nor is a search logged in an account whose link it outlived.
            if self.accounts[index].unlinks == unlinks {
                results.push((index, result.map_err(|(error, _)| error.code)));
            }
        }
        found.sort_by(|(_, a), (_, b)| newest_first(a, b));
        let mut hits = Vec::new();
        let mut shown_from = Vec::new();
        let mut used = 0;
        for (index, message) in found {
            let hit = self.run_as(index, |app| HitOut {
                account: app.account().id.0.clone(),
                chat: refs.of(&app.account().id.0, &message.chat),
                chat_name: app.chat(&message.chat).map_or_else(
                    || app.mcp_person(&refs, &message.chat, None),
                    |c| app.mcp_chat_title(&refs, c),
                ),
                message: app.mcp_message(&refs, &message),
            });
            // A hit counts only where the text handed over shows what was
            // searched for, never in a mention's number, and only then
            // tells there were more than the limit.
            if !crate::mcp::search::shows(&hit.message, &key) {
                continue;
            }
            if hits.len() == limit {
                truncated = true;
                break;
            }
            used += size(&hit);
            if used > REPLY_BUDGET {
                truncated = true;
                break;
            }
            hits.push(hit);
            shown_from.push(index);
        }
        for (index, result) in results {
            let items = shown_from.iter().filter(|&&hit| hit == index).count();
            let outcome = result.map(|()| u32::try_from(items).unwrap_or(u32::MAX));
            self.log_mcp(index, client, "search_messages", chat, outcome);
        }
        if !answered {
            return Outcome::Error(missed.or(left).unwrap_or_else(internal));
        }
        let out = SearchOut {
            hits,
            truncated,
            incomplete: missed.is_some(),
        };
        Outcome::Ok(serde_json::to_value(out).expect("hits serialize"))
    }

    /// A message as an assistant reads it, named as the window names it.
    fn mcp_message(&self, refs: &ChatRefs, message: &Message) -> MessageOut {
        let account = &self.account().id.0;
        let mentions = self.mcp_mention_list(refs, message);
        let named = |text: &str| {
            clipped(
                self.mcp_mention_tokens(refs, &crate::markup::name_mentions(text, &mentions)),
                TEXT_MAX,
            )
        };
        let caption = |caption: &Option<String>| {
            caption
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .map(named)
        };
        let mut out = MessageOut {
            id: refs.message(account, &message.chat, &message.id),
            from_me: message.from_me,
            sender: SenderOut {
                name: if message.from_me {
                    crate::i18n::gettext(self.locale, "You").into_owned()
                } else {
                    self.mcp_person(refs, &message.sender, message.sender_name.as_deref())
                },
                me: message.from_me,
            },
            at: stamp(message.timestamp),
            kind: MessageKind::Other,
            text: None,
            file_name: None,
            duration_seconds: None,
            question: None,
            options: Vec::new(),
            place: None,
            // A quote from another chat (a private reply to a group's
            // message) comes along only if that chat is shared too: else
            // nothing of it, not even whose it was.
            quoted: message
                .quoted
                .as_ref()
                .filter(|quoted| self.mcp_quote_shared(message, quoted))
                .map(|quoted| QuotedOut {
                    id: refs.message(
                        account,
                        quoted.chat.as_deref().unwrap_or(&message.chat),
                        &quoted.id,
                    ),
                    sender: self.mcp_person(refs, &quoted.sender, quoted.sender_name.as_deref()),
                    summary: clipped(
                        self.mcp_summary(refs, &quoted.summary, quoted.labelled != Some(false)),
                        TEXT_MAX,
                    ),
                }),
            reactions: reactions(message),
            edited: message.edited,
            forwarded: message.forwarded,
            status: message.from_me.then(|| delivery(message.status)).flatten(),
        };
        match &message.content {
            Content::Text { text, .. } | Content::Interactive { text, .. } => {
                out.kind = MessageKind::Text;
                out.text = Some(named(text));
            }
            Content::Image { caption: text, .. } => {
                out.kind = MessageKind::Image;
                out.text = caption(text);
            }
            Content::Video {
                caption: text,
                seconds,
                ..
            } => {
                out.kind = MessageKind::Video;
                out.text = caption(text);
                out.duration_seconds = *seconds;
            }
            Content::Audio {
                seconds,
                voice_note,
                ..
            } => {
                out.kind = if *voice_note {
                    MessageKind::Voice
                } else {
                    MessageKind::Audio
                };
                out.duration_seconds = *seconds;
            }
            Content::Document {
                file_name,
                caption: text,
                ..
            } => {
                out.kind = MessageKind::Document;
                out.file_name = Some(file_name.clone())
                    .filter(|name| !name.is_empty())
                    .map(|name| clipped(name, DETAIL_MAX));
                out.text = caption(text);
            }
            Content::Sticker { .. } => out.kind = MessageKind::Sticker,
            Content::Location { name, address, .. } => {
                out.kind = MessageKind::Location;
                // The place, never where it is.
                out.place = name
                    .clone()
                    .or_else(|| address.clone())
                    .filter(|place| !place.trim().is_empty())
                    .map(|place| clipped(place, DETAIL_MAX));
            }
            Content::LiveLocation { .. } => out.kind = MessageKind::Location,
            Content::Contact { display_name, .. } => {
                // The card's name, never its number.
                out.kind = MessageKind::Contact;
                out.text = Some(clipped(card_name(display_name), TEXT_MAX));
            }
            Content::Poll {
                question,
                options,
                state,
            } => {
                out.kind = MessageKind::Poll;
                let mut question = clipped(question.clone(), TEXT_MAX);
                if options.len() > OPTIONS_MAX {
                    let left_out = options.len() - OPTIONS_MAX;
                    question.push_str(&format!(" [cut by MultiZap: {left_out} more options]"));
                }
                out.question = Some(question);
                out.options = options
                    .iter()
                    .take(OPTIONS_MAX)
                    .enumerate()
                    .map(|(at, option)| PollOptionOut {
                        option: clipped(option.clone(), DETAIL_MAX),
                        votes: state
                            .counts
                            .get(at)
                            .map_or(0, |&count| u32::try_from(count).unwrap_or(u32::MAX)),
                    })
                    .collect();
            }
            Content::Revoked => out.kind = MessageKind::Deleted,
            Content::DisappearingTimer { .. } => {
                out.kind = MessageKind::System;
                out.text = Some(clipped(message.summary(), TEXT_MAX));
            }
            Content::Call { duration, .. } => {
                out.kind = MessageKind::Call;
                out.text = Some(clipped(message.summary(), TEXT_MAX));
                out.duration_seconds =
                    (*duration > 0).then(|| u32::try_from(*duration).unwrap_or(u32::MAX));
            }
            Content::StickerPack { .. }
            | Content::Unsupported { .. }
            | Content::PhoneOnly { .. } => {
                out.text = Some(clipped(message.summary(), TEXT_MAX));
            }
        }
        out
    }

    /// A person as an assistant reads them, as the active account: the name
    /// the window shows, but never a phone number. Someone known by no name
    /// is an unnamed contact with a label of their own that stays the same,
    /// so two can be told apart without learning who either is.
    fn mcp_person(&self, refs: &ChatRefs, id: &str, hint: Option<&str>) -> String {
        if self.me.as_deref() == Some(id) {
            return crate::i18n::gettext(self.locale, "You").into_owned();
        }
        let name = self.person_name(id, hint);
        if self.mcp_nameless(&name) {
            return self.mcp_unnamed(refs, id);
        }
        clipped(name, NAME_MAX)
    }

    /// Whether `name`, as the window would show it, names nobody: a phone
    /// number, however written, or "Unknown".
    fn mcp_nameless(&self, name: &str) -> bool {
        is_number(name) || name == crate::i18n::gettext(self.locale, "Unknown")
    }

    fn mcp_unnamed(&self, refs: &ChatRefs, id: &str) -> String {
        crate::i18n::gettext(self.locale, "Unnamed contact {label}")
            .replace("{label}", &refs.person(&self.account().id.0, id))
    }

    /// A chat's title as an assistant reads it, as the active account: as
    /// the chat list writes it, but a group without a subject is "Group",
    /// never a list of its members, and a title that names nobody is an
    /// unnamed contact.
    fn mcp_chat_title(&self, refs: &ChatRefs, chat: &Chat) -> String {
        if chat.is_group()
            && (chat.name.trim().is_empty() || (chat.name == "Group" && !chat.group_subject_known))
        {
            return crate::i18n::gettext(self.locale, "Group").into_owned();
        }
        if self.me.as_deref() == Some(chat.id.as_str()) {
            // Our own chat is "Name (You)", and the name is checked before
            // the suffix goes on: with it, a profile name that is our
            // number would no longer read as one.
            return match self
                .me_name
                .as_deref()
                .filter(|name| !name.trim().is_empty() && !is_number(name))
            {
                Some(name) => clipped(
                    crate::i18n::gettext(self.locale, "{name} (You)").replace("{name}", name),
                    NAME_MAX,
                ),
                None => crate::i18n::gettext(self.locale, "You").into_owned(),
            };
        }
        let title = self.chat_title(chat);
        if !chat.is_group() && self.mcp_nameless(&title) {
            return self.mcp_unnamed(refs, &chat.id);
        }
        clipped(title, NAME_MAX)
    }

    /// A summary of a message, a chat's last one or a quote's, as an
    /// assistant reads it: mentions named as [`Self::mcp_mention_tokens`]
    /// names them, and a contact card's name as [`card_name`] gives it.
    /// `labelled` says the summary starts with a content label, as a card's
    /// "Contact: " does, rather than with a message's own text.
    fn mcp_summary(&self, refs: &ChatRefs, summary: &str, labelled: bool) -> String {
        if labelled
            && let Some(name) = summary.strip_prefix("Contact: ")
            && is_number(name)
        {
            return CARD_WITHOUT_NAME.to_owned();
        }
        self.mcp_mention_tokens(refs, summary)
    }

    /// `message`'s mentions, named for an assistant.
    fn mcp_mention_list(&self, refs: &ChatRefs, message: &Message) -> Vec<crate::markup::Mention> {
        message
            .mentions
            .iter()
            .map(|mention| crate::markup::Mention {
                user: mention.user.clone(),
                name: self.mcp_mention_name(refs, &mention.id),
            })
            .collect()
    }

    /// Who a mention names, for an assistant: as the window names them, our
    /// own profile name included, but never a number.
    fn mcp_mention_name(&self, refs: &ChatRefs, id: &str) -> String {
        if id == crate::mentions::ALL_ID {
            return crate::mentions::ALL_USER.to_owned();
        }
        if self.me.as_deref() == Some(id) {
            return self
                .me_name
                .clone()
                .filter(|name| !name.trim().is_empty() && !is_number(name))
                .unwrap_or_else(|| crate::i18n::gettext(self.locale, "You").into_owned());
        }
        self.mcp_person(refs, id, None)
    }

    /// `text` with every `@` and number, the way a mention reaches a preview
    /// or a message with no mention behind it, named as
    /// [`Self::mcp_mention_name`] names it.
    fn mcp_mention_tokens(&self, refs: &ChatRefs, text: &str) -> String {
        crate::mcp::search::mention_tokens(text, |digits| {
            self.mcp_mention_name(refs, &format!("{digits}@s.whatsapp.net"))
        })
    }

    /// Whether `quoted`, quoted in `message`, may reach an assistant along
    /// with it, as the active account: a quote of the same chat always, one
    /// from another chat only while that chat is shared and not locked.
    fn mcp_quote_shared(&self, message: &Message, quoted: &crate::model::Quoted) -> bool {
        match quoted.chat.as_deref() {
            None => true,
            Some(source) if source == message.chat => true,
            Some(source) => self
                .chat(source)
                .is_some_and(|chat| self.account().settings.mcp.covers(chat)),
        }
    }

    /// Answers an archive query from the sample in memory, for an offline
    /// demo, which has no worker: the same rules the worker follows.
    #[cfg(any(test, feature = "demo"))]
    fn mcp_demo_answer(&self, query: &McpQuery) -> McpAnswer {
        match query {
            McpQuery::Page {
                chat,
                before,
                limit,
                ..
            } => {
                let mut messages: Vec<Message> = self
                    .conversations
                    .get(chat)
                    .map(|conversation| conversation.messages.clone())
                    .unwrap_or_default();
                messages.sort_by(|a, b| newest_first(b, a));
                if let Some(before) = before {
                    let at_time = messages
                        .iter()
                        .filter(|message| message.timestamp == before.timestamp)
                        .map(|message| message.id.clone());
                    let Some(id) = before.find(chat, at_time) else {
                        return McpAnswer::UnknownCursor;
                    };
                    let end = messages
                        .iter()
                        .position(|message| message.id == id)
                        .expect("found among them");
                    messages.truncate(end);
                }
                let complete = messages.len() <= *limit;
                let start = messages.len().saturating_sub(*limit);
                McpAnswer::Page {
                    messages: messages.split_off(start),
                    complete,
                }
            }
            McpQuery::Search {
                chats,
                needle,
                from,
                until,
                limit,
                ..
            } => {
                let needle = crate::util::search_key(needle);
                let mut messages: Vec<Message> = chats
                    .iter()
                    .filter_map(|chat| self.conversations.get(chat))
                    .flat_map(|conversation| conversation.messages.iter())
                    .filter(|message| {
                        from.is_none_or(|from| message.timestamp >= from)
                            && until.is_none_or(|until| message.timestamp < until)
                            && crate::util::search_key(&message.summary()).contains(&needle)
                    })
                    .cloned()
                    .collect();
                messages.sort_by(newest_first);
                let truncated = messages.len() > *limit;
                messages.truncate(*limit);
                McpAnswer::Hits {
                    messages,
                    truncated,
                }
            }
        }
    }

    /// Applies what the AI assistants page asked.
    pub(super) fn apply_mcp(&mut self, action: McpAction) {
        match action {
            McpAction::NewToken => {
                let token = policy::new_token();
                let verifier = policy::verifier(&token);
                // The connections made with the old token close now.
                if let Some(channel) = &self.mcp.channel {
                    channel.set_verifier(verifier.clone());
                }
                self.drop_mcp_calls();
                self.settings.mcp_token_hash = Some(verifier);
                self.settings.mcp_token_created = Some(crate::util::now());
                self.mcp_refs();
                self.save_settings();
                self.mcp.fresh_token = Some(FreshToken(token));
                log::info!("assistants: new access token");
            }
            McpAction::RevokeToken => {
                self.settings.mcp_token_hash = None;
                self.settings.mcp_token_created = None;
                self.save_settings();
                self.mcp.fresh_token = None;
                self.stop_mcp();
                log::info!("assistants: access token revoked");
            }
            McpAction::ShareAll(all) => {
                self.account_mut().settings.mcp.all_chats = all;
                self.account_mut().mark_settings_dirty();
            }
            McpAction::Choose { chat, chosen } => {
                self.account_mut().settings.mcp.choose(&chat, chosen);
                self.account_mut().mark_settings_dirty();
            }
            McpAction::RefreshLog => {
                let account = self.account().id.clone();
                self.read_mcp_log(&account, false);
            }
            McpAction::ClearLog => {
                let account = self.account().id.clone();
                self.read_mcp_log(&account, true);
            }
        }
    }

    /// Asks account `account`'s archive for its access log, or clears it.
    fn read_mcp_log(&mut self, account: &AccountId, clear: bool) {
        let Some(index) = self.accounts.iter().position(|a| &a.id == account) else {
            return;
        };
        let (reply, waiting) = mpsc::channel();
        #[cfg(any(test, feature = "demo"))]
        if self.accounts[index].backend.is_offline() {
            let log = self.mcp.demo_log.entry(account.clone()).or_default();
            if clear {
                log.clear();
            }
            let _ = reply.send(log.clone());
        }
        self.accounts[index]
            .backend
            .send(Command::McpReadLog { clear, reply });
        self.mcp.log_wait = Some((account.clone(), waiting));
        self.mcp.log_stale = false;
    }

    fn poll_mcp_log(&mut self) {
        let Some((account, waiting)) = &self.mcp.log_wait else {
            return;
        };
        match waiting.try_recv() {
            Ok(rows) => {
                self.mcp.log = Some((account.clone(), rows));
                self.mcp.log_wait = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.mcp.log_wait = None,
        }
    }
}

/// Reactions by emoji, in the order they first came.
/// The account's name for an assistant: the name given it here, else its
/// profile name, else "Account" and its number here, never its phone
/// number.
fn mcp_account_name(account: &crate::account::Account, locale: crate::i18n::Locale) -> String {
    let named = |name: Option<&str>| {
        name.map(str::trim)
            .filter(|name| !name.is_empty() && !is_number(name))
            .map(|name| clipped(name.to_owned(), NAME_MAX))
    };
    named(account.nickname())
        .or_else(|| named(account.me_name.as_deref()))
        .unwrap_or_else(|| {
            crate::i18n::gettext(locale, "Account {id}").replace("{id}", account.id.as_str())
        })
}

/// The chats of `account` an assistant sees that look unread, archived ones
/// too: what `list_chats` lists with `unread_only`. Never the window's own
/// count (`Account::unread_chat_count`), which counts chats left unshared
/// and so would tell of them.
fn mcp_unread_chats(account: &crate::account::Account) -> u32 {
    let coverage = account.settings.mcp.coverage();
    let unread = account
        .chats
        .iter()
        .filter(|chat| coverage.covers(chat) && chat.looks_unread())
        .count();
    u32::try_from(unread).unwrap_or(u32::MAX)
}

/// A message's reactions, counted by emoji in the order first given; past
/// [`REACTIONS_MAX`] distinct ones the rest are left out.
fn reactions(message: &Message) -> Vec<ReactionOut> {
    let mut out: Vec<ReactionOut> = Vec::new();
    for reaction in &message.reactions {
        let emoji = clipped(reaction.emoji.clone(), EMOJI_MAX);
        if let Some(seen) = out.iter_mut().find(|seen| seen.emoji == emoji) {
            seen.count = seen.count.saturating_add(1);
        } else if out.len() < REACTIONS_MAX {
            out.push(ReactionOut { emoji, count: 1 });
        }
    }
    out
}

fn delivery(status: Delivery) -> Option<DeliveryOut> {
    Some(match status {
        Delivery::None => return None,
        Delivery::Pending => DeliveryOut::Pending,
        Delivery::Sent => DeliveryOut::Sent,
        Delivery::Delivered => DeliveryOut::Delivered,
        Delivery::Read | Delivery::Played => DeliveryOut::Read,
        Delivery::Failed => DeliveryOut::Failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Account;
    use crate::app::Conversation;
    use crate::mcp::policy::McpAccess;
    use crate::mcp::protocol::ListChatsArgs;
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    const ME: &str = "15550000001@s.whatsapp.net";
    const ANA: &str = "15550000002@s.whatsapp.net";
    const GROUP: &str = "120363000000000001@g.us";
    const SECRET: &str = "15550000003@s.whatsapp.net";
    const CLIENT: &str = "Test client";

    fn message(chat: &str, id: &str, at: i64, from_me: bool, text: &str) -> Message {
        Message {
            id: id.into(),
            chat: chat.into(),
            sender: if from_me { ME.into() } else { chat.into() },
            sender_name: None,
            from_me,
            timestamp: at,
            content: Content::text(text),
            status: if from_me {
                Delivery::Read
            } else {
                Delivery::None
            },
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            history_order: None,
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        }
    }

    fn conversation(messages: Vec<Message>) -> Conversation {
        Conversation {
            messages,
            complete: true,
            ..Conversation::default()
        }
    }

    /// One linked account sharing every chat: Ana with five messages, a
    /// group, and a locked chat.
    fn app(root: &std::path::Path) -> App {
        let (mut app, _) = App::headless(AppDirs::under(root), Settings::default());
        app.backend.record_demo_commands();
        app.link = LinkStatus::Connected;
        app.me = Some(ME.into());
        let mut ana = Chat::new(ANA.into(), "Ana".into());
        ana.unread = 2;
        ana.last_activity = 500;
        let mut group = Chat::new(GROUP.into(), "Family".into());
        group.last_activity = 900;
        group.participants = vec![ME.into(), ANA.into()];
        let mut secret = Chat::new(SECRET.into(), "Secret".into());
        secret.locked = true;
        secret.last_activity = 1_000;
        app.chats = vec![ana, group, secret].into();
        let messages = (1..=5)
            .map(|n| {
                message(
                    ANA,
                    &format!("m{n}"),
                    100 * n,
                    n % 2 == 0,
                    &format!("hello {n}"),
                )
            })
            .collect();
        app.conversations.insert(ANA.into(), conversation(messages));
        app.conversations.insert(
            SECRET.into(),
            conversation(vec![message(SECRET, "s1", 600, false, "hello secret")]),
        );
        app.account_mut().settings.mcp = McpAccess {
            enabled: true,
            all_chats: true,
            ..McpAccess::default()
        };
        app
    }

    /// Runs one call to its end, as the frame loop would.
    fn run(app: &mut App, call: Call) -> Outcome {
        let ctx = egui::Context::default();
        match app.answer_mcp(&ctx, CLIENT, call) {
            Step::Done(outcome) => outcome,
            Step::Wait(mut work) => app
                .settle_mcp_work(&mut work, CLIENT, false)
                .expect("the sample answers at once"),
        }
    }

    fn ok(outcome: Outcome) -> serde_json::Value {
        match outcome {
            Outcome::Ok(value) => value,
            Outcome::Error(error) => panic!("refused: {error:?}"),
        }
    }

    fn code(outcome: Outcome) -> ErrorCode {
        match outcome {
            Outcome::Error(error) => error.code,
            Outcome::Ok(value) => panic!("answered {value}"),
        }
    }

    /// Message `message` of `chat` as an assistant reads it.
    fn shown(app: &mut App, message: &Message) -> MessageOut {
        let refs = app.mcp_refs();
        app.mcp_message(&refs, message)
    }

    /// The references assistants know `ids` of `chat` by.
    fn mrefs(app: &mut App, chat: &str, ids: &[&str]) -> Vec<String> {
        let refs = app.mcp_refs();
        let account = app.account().id.0.clone();
        ids.iter()
            .map(|id| refs.message(&account, chat, id))
            .collect()
    }

    fn reference(app: &mut App, chat: &str) -> String {
        let refs = app.mcp_refs();
        refs.of(&app.account().id.0, chat)
    }

    fn get(chat: &str) -> Call {
        Call::GetChat(GetChatArgs {
            account: None,
            chat: chat.into(),
        })
    }

    fn read(chat: &str, before: Option<String>, limit: Option<u32>) -> Call {
        Call::ReadMessages(ReadMessagesArgs {
            account: None,
            chat: chat.into(),
            before,
            limit,
        })
    }

    fn search(query: &str) -> Call {
        Call::SearchMessages(SearchMessagesArgs {
            account: None,
            query: query.into(),
            chat: None,
            from: None,
            until: None,
            limit: None,
        })
    }

    fn draft(chat: &str, text: &str, replace: bool) -> Call {
        Call::WriteDraft(WriteDraftArgs {
            account: None,
            chat: chat.into(),
            text: text.into(),
            replace,
        })
    }

    fn ids(page: &serde_json::Value) -> Vec<String> {
        page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|message| message["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn reading_sends_nothing_to_whatsapp_and_marks_nothing_read() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let chats = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        let names: Vec<&str> = chats["chats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chat| chat["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["Family", "Ana"],
            "newest first, never the locked chat"
        );
        ok(run(&mut app, get(&ana)));
        assert_eq!(ids(&ok(run(&mut app, read(&ana, None, None)))).len(), 5);
        let hits = ok(run(&mut app, search("hello")));
        let hits = hits["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 5, "the locked chat is not searched");
        assert!(hits.iter().all(|hit| hit["chat"] == ana.as_str()));
        let newest = mrefs(&mut app, ANA, &["m5"]).remove(0);
        assert_eq!(hits[0]["message"]["id"], newest.as_str(), "newest first");
        for command in app.backend.take_demo_commands() {
            assert!(
                matches!(
                    command,
                    Command::McpQuery { .. } | Command::McpLogAccess { .. }
                ),
                "reading sent {command:?}"
            );
        }
        assert_eq!(app.chat(ANA).unwrap().unread, 2, "nothing was marked read");
        assert_eq!(app.open_chat, None, "and no chat was opened");
    }

    #[test]
    fn no_tool_reaches_whatsapp() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        ok(run(&mut app, Call::ListAccounts));
        ok(run(&mut app, draft(&ana, "See you at 8", false)));
        app.open_chat = Some(ANA.into());
        app.drafts.remove(ANA);
        ok(run(&mut app, draft(&ana, "See you at 9", false)));
        for command in app.backend.take_demo_commands() {
            assert!(
                matches!(
                    command,
                    Command::McpLogAccess { .. }
                        | Command::SaveDraft { .. }
                        | Command::AssistantDraft { .. }
                        | Command::McpQuery { .. }
                ),
                "a tool sent {command:?}"
            );
        }
    }

    #[test]
    fn the_lock_the_account_and_its_choices_come_first() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let secret = reference(&mut app, SECRET);
        app.app_lock.lock();
        assert_eq!(code(run(&mut app, Call::ListAccounts)), ErrorCode::Locked);
        app.app_lock.release();
        assert_eq!(code(run(&mut app, get(&secret))), ErrorCode::NotFound);
        // Only the chosen chats, and a locked chat even when chosen.
        let access = &mut app.account_mut().settings.mcp;
        access.all_chats = false;
        access.chats = vec![GROUP.into(), SECRET.into()];
        assert_eq!(code(run(&mut app, get(&ana))), ErrorCode::NotFound);
        assert_eq!(code(run(&mut app, get(&secret))), ErrorCode::NotFound);
        let chats = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        assert_eq!(chats["chats"].as_array().unwrap().len(), 1);
        // A capability turned off, and what stays without reading.
        app.account_mut().settings.mcp = McpAccess {
            enabled: true,
            all_chats: true,
            read: false,
            ..McpAccess::default()
        };
        assert_eq!(
            code(run(&mut app, read(&ana, None, None))),
            ErrorCode::CapabilityOff
        );
        app.drafts.insert(ANA.into(), "unsent".into());
        let chat = ok(run(&mut app, get(&ana)));
        assert!(chat.get("draft").is_none(), "{chat}");
        let chats = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        assert!(chats["chats"][0].get("last_message").is_none());
        // An account that does not share is not there at all.
        app.account_mut().settings.mcp.enabled = false;
        let accounts = ok(run(&mut app, Call::ListAccounts));
        assert_eq!(accounts["accounts"], serde_json::json!([]));
        assert_eq!(
            code(run(&mut app, Call::ListChats(ListChatsArgs::default()))),
            ErrorCode::AccountNotFound
        );
        app.account_mut().settings.mcp.enabled = true;
        app.link = LinkStatus::LoggedOut;
        assert_eq!(code(run(&mut app, get(&ana))), ErrorCode::NotReady);
    }

    #[test]
    fn pages_go_back_by_their_cursor() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let page = ok(run(&mut app, read(&ana, None, Some(2))));
        assert_eq!(
            ids(&page),
            mrefs(&mut app, ANA, &["m4", "m5"]),
            "the newest, oldest first"
        );
        assert_eq!(page["complete"], false);
        let before = page["next_before"].as_str().unwrap().to_owned();
        let page = ok(run(&mut app, read(&ana, Some(before), Some(2))));
        assert_eq!(ids(&page), mrefs(&mut app, ANA, &["m2", "m3"]));
        let before = page["next_before"].as_str().unwrap().to_owned();
        let page = ok(run(&mut app, read(&ana, Some(before), Some(2))));
        assert_eq!(ids(&page), mrefs(&mut app, ANA, &["m1"]));
        assert_eq!(page["complete"], true);
        assert!(page.get("next_before").is_none());
        assert_eq!(
            code(run(&mut app, read(&ana, Some("nonsense".into()), None))),
            ErrorCode::InvalidParams
        );
        assert_eq!(
            code(run(&mut app, read(&ana, None, Some(0)))),
            ErrorCode::InvalidParams
        );
        assert_eq!(
            code(run(&mut app, read(&ana, None, Some(201)))),
            ErrorCode::InvalidParams
        );
    }

    #[test]
    fn a_page_stops_short_of_the_reply_budget() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        // Each as long as a message's text may be, in characters JSON
        // writes at six bytes: five fit the budget, a sixth does not.
        let long = worst(TEXT_MAX);
        let messages: Vec<Message> = (1..=8)
            .map(|n| message(ANA, &format!("m{n}"), 100 * n, false, &long))
            .collect();
        let refs = app.mcp_refs();
        let (page, items) = app.mcp_page(&refs, messages, true);
        assert_eq!(items, 5);
        assert_eq!(
            ids(&page),
            mrefs(&mut app, ANA, &["m4", "m5", "m6", "m7", "m8"])
        );
        assert_eq!(
            page["complete"], false,
            "more is left, though the archive ended"
        );
        let before = page["next_before"].as_str().unwrap();
        assert_eq!(
            crate::mcp::protocol::parse_cursor(before),
            Some((400, mrefs(&mut app, ANA, &["m4"]).remove(0)))
        );
    }

    /// A frame answers at most `CALLS_PER_FRAME` calls, taken oldest first
    /// from the channel, which keeps the rest and wakes the window for
    /// them; the frames after answer them all.
    #[test]
    fn calls_past_a_frame_s_share_wait_for_the_next() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let token = crate::mcp::policy::new_token();
        app.settings.mcp_token_hash = Some(crate::mcp::policy::verifier(&token));
        app.account_mut().settings.mcp.enabled = true;
        let ctx = egui::Context::default();
        app.serve_mcp(&ctx);
        let client = crate::mcp::protocol::ClientInfo {
            name: CLIENT.into(),
            version: "1".into(),
        };
        let crate::mcp::channel::Session {
            mut requests,
            mut replies,
            ..
        } = crate::mcp::channel::Session::connect(&app.dirs.runtime, &token, client).unwrap();
        let total = CALLS_PER_FRAME + 3;
        for id in 1..=total as u64 {
            let request = crate::mcp::protocol::Request {
                id,
                call: Call::ListAccounts,
            };
            requests
                .send(&request, Instant::now() + Duration::from_secs(5))
                .unwrap();
        }
        let channel = app.mcp.channel.as_ref().unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while channel.queued() < total {
            assert!(Instant::now() < until, "the requests reached the channel");
            std::thread::sleep(Duration::from_millis(10));
        }
        let id = app.account().id.clone();
        let answered = |app: &App| app.mcp.demo_log.get(&id).map_or(0, Vec::len);
        app.serve_mcp(&ctx);
        assert_eq!(answered(&app), CALLS_PER_FRAME, "one frame's share");
        assert_eq!(
            app.mcp.channel.as_ref().unwrap().queued(),
            3,
            "the rest wait"
        );
        app.serve_mcp(&ctx);
        assert_eq!(answered(&app), total, "the next frame answers the rest");
        for _ in 0..total {
            assert!(matches!(
                replies.receive().unwrap().outcome,
                crate::mcp::protocol::Outcome::Ok(_)
            ));
        }
    }

    /// A call whose connection closed goes no further: one taken from the
    /// channel never asks the archive, and one already waiting for it is
    /// dropped, unanswered and unlogged, without waiting for the archive.
    /// Both used to go on, and a client that asked and left, again and
    /// again, piled work up for the account's worker.
    #[test]
    fn a_call_whose_connection_closed_reaches_no_archive() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let token = crate::mcp::policy::new_token();
        app.settings.mcp_token_hash = Some(crate::mcp::policy::verifier(&token));
        let ctx = egui::Context::default();
        app.serve_mcp(&ctx);
        let connect = |app: &App, id: u64| {
            let client = crate::mcp::protocol::ClientInfo {
                name: CLIENT.into(),
                version: "1".into(),
            };
            let mut session =
                crate::mcp::channel::Session::connect(&app.dirs.runtime, &token, client).unwrap();
            let request = crate::mcp::protocol::Request {
                id,
                call: read(&ana, None, None),
            };
            session
                .requests
                .send(&request, Instant::now() + Duration::from_secs(5))
                .unwrap();
            let channel = app.mcp.channel.as_ref().unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            while channel.queued() < 1 {
                assert!(Instant::now() < until, "the request reached the channel");
                std::thread::sleep(Duration::from_millis(10));
            }
            session
        };
        let gone = |app: &App| {
            let channel = app.mcp.channel.as_ref().unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            while !channel.status().clients.is_empty() {
                assert!(Instant::now() < until, "the connection closed");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // Kept, so the archive asked is still there and never answers.
        let queries = |commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
            std::iter::from_fn(|| commands.try_recv().ok())
                .filter(|command| {
                    matches!(
                        command,
                        Command::McpQuery { .. } | Command::McpLogAccess { .. }
                    )
                })
                .collect::<Vec<_>>()
        };

        // Taken, and its connection closes before the frame gets to it.
        let session = connect(&app, 1);
        let mut taken = app.mcp.channel.as_ref().unwrap().take();
        drop(session);
        gone(&app);
        app.take_mcp_call(&ctx, taken.remove(0));
        assert!(app.mcp.pending.is_empty());
        assert!(
            queries(&mut commands).is_empty(),
            "the archive was not asked"
        );

        // Waiting for its archive when its connection closes.
        let session = connect(&app, 2);
        app.serve_mcp(&ctx);
        assert_eq!(app.mcp.pending.len(), 1);
        let asked = queries(&mut commands);
        assert!(
            matches!(asked.as_slice(), [Command::McpQuery { .. }]),
            "the archive was asked"
        );
        drop(session);
        gone(&app);
        app.serve_mcp(&ctx);
        assert!(app.mcp.pending.is_empty(), "dropped without its archive");
        assert!(queries(&mut commands).is_empty(), "nothing was logged");
        drop(asked);
    }

    /// `chars` characters JSON writes at its longest, six bytes each.
    fn worst(chars: usize) -> String {
        "\u{1}".repeat(chars)
    }

    /// A message with every field an assistant reads as long as anyone could
    /// make it: its sender's name, its quote and a thousand reactions.
    fn worst_message(id: &str, at: i64, content: Content) -> Message {
        let mut message = message(ANA, id, at, false, "");
        message.content = content;
        message.sender_name = Some(worst(4 * NAME_MAX));
        message.quoted = Some(crate::model::Quoted {
            chat: None,
            id: "quoted".into(),
            sender: "15550000009@s.whatsapp.net".into(),
            sender_name: Some(worst(4 * NAME_MAX)),
            summary: worst(2 * TEXT_MAX),
            labelled: None,
            mentions: Vec::new(),
        });
        message.reactions = (0..1_000)
            .map(|n| crate::model::Reaction {
                sender: format!("1555{n:07}@s.whatsapp.net"),
                from_me: false,
                emoji: format!("{n}{}", worst(4 * EMOJI_MAX)),
            })
            .collect();
        message
    }

    /// However long what people wrote, one message fits a reply on its own:
    /// each field is cut to its limit, saying so. With every field at its
    /// limit at once, more than any one kind of message carries, it still
    /// fits, as a search hit with its chat's name too.
    #[test]
    fn one_message_always_fits_the_reply_budget() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let kinds = [
            Content::text(worst(2 * TEXT_MAX)),
            Content::Poll {
                question: worst(2 * TEXT_MAX),
                options: (0..1_000)
                    .map(|n| format!("{n}{}", worst(4 * DETAIL_MAX)))
                    .collect(),
                state: crate::model::PollState::default(),
            },
            Content::Location {
                latitude: 0.0,
                longitude: 0.0,
                name: Some(worst(4 * DETAIL_MAX)),
                address: None,
            },
            Content::Contact {
                display_name: worst(2 * TEXT_MAX),
                vcard: String::new(),
            },
        ];
        for content in kinds {
            let message = worst_message("w", 100, content);
            let out = shown(&mut app, &message);
            assert!(size(&out) <= REPLY_BUDGET, "{} bytes", size(&out));
            for text in [&out.text, &out.question, &out.place].into_iter().flatten() {
                assert!(text.contains("[cut by MultiZap: "), "the cut says so");
            }
            assert!(out.options.len() <= OPTIONS_MAX);
            assert_eq!(out.reactions.len(), REACTIONS_MAX);
            let refs = app.mcp_refs();
            let (page, items) = app.mcp_page(&refs, vec![message], true);
            assert_eq!(items, 1);
            assert_eq!(page["complete"], true);
        }

        let cut = |max: usize| clipped(worst(2 * max), max);
        let every_field = HitOut {
            account: app.account().id.0.clone(),
            chat: reference(&mut app, ANA),
            chat_name: cut(NAME_MAX),
            message: MessageOut {
                text: Some(cut(TEXT_MAX)),
                file_name: Some(cut(DETAIL_MAX)),
                duration_seconds: Some(u32::MAX),
                question: Some(cut(TEXT_MAX)),
                options: (0..OPTIONS_MAX)
                    .map(|_| PollOptionOut {
                        option: cut(DETAIL_MAX),
                        votes: u32::MAX,
                    })
                    .collect(),
                place: Some(cut(DETAIL_MAX)),
                quoted: Some(QuotedOut {
                    id: mrefs(&mut app, ANA, &["quoted"]).remove(0),
                    sender: cut(NAME_MAX),
                    summary: cut(TEXT_MAX),
                }),
                reactions: (0..REACTIONS_MAX)
                    .map(|_| ReactionOut {
                        emoji: cut(EMOJI_MAX),
                        count: u32::MAX,
                    })
                    .collect(),
                ..shown(&mut app, &worst_message("w", 100, Content::text("")))
            },
        };
        assert!(
            size(&every_field) <= REPLY_BUDGET,
            "{} bytes",
            size(&every_field)
        );
    }

    /// Paging back through messages each written longer than a whole reply
    /// never returns an empty page or a cursor that stays put: every page
    /// holds at least one message, stays inside the budget, and the reading
    /// reaches the start.
    #[test]
    fn long_messages_page_back_to_the_start() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let all: Vec<Message> = (1..=5)
            .map(|n| {
                worst_message(
                    &format!("m{n}"),
                    100 * n,
                    Content::text(worst(8 * TEXT_MAX)),
                )
            })
            .collect();
        let refs = app.mcp_refs();
        let mut left = all.clone();
        let mut seen = Vec::new();
        let mut pages = 0;
        loop {
            pages += 1;
            assert!(pages <= all.len(), "each page moves back");
            let (page, items) = app.mcp_page(&refs, left.clone(), true);
            assert!(items >= 1, "never an empty page");
            assert!(size(&page["messages"]) <= REPLY_BUDGET);
            let mut got = ids(&page);
            got.extend(seen);
            seen = got;
            if page["complete"] == true {
                break;
            }
            let (_, cursor) =
                crate::mcp::protocol::parse_cursor(page["next_before"].as_str().unwrap()).unwrap();
            let end = left
                .iter()
                .position(|message| refs.message(&app.account().id.0, ANA, &message.id) == cursor)
                .expect("the cursor names a message read");
            assert!(end < left.len(), "the cursor moved back");
            left.truncate(end);
        }
        assert_eq!(seen, mrefs(&mut app, ANA, &["m1", "m2", "m3", "m4", "m5"]));
    }

    /// A search's hits keep to the budget too, and the first always fits,
    /// however long the messages were written.
    #[test]
    fn a_long_hit_fits_the_reply_budget() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (_reply, waiting) = mpsc::channel();
        let messages = (1..=4)
            .map(|n| {
                worst_message(
                    &format!("h{n}"),
                    100 * n,
                    Content::text(worst(8 * TEXT_MAX)),
                )
            })
            .collect();
        let searched = vec![Searched {
            account: app.account().id.clone(),
            unlinks: app.account().unlinks,
            waiting,
            chats: vec![ANA.into()],
            answer: Some(Answered::Archive(McpAnswer::Hits {
                messages,
                truncated: false,
            })),
        }];
        let found = ok(app.mcp_hits(CLIENT, 25, &worst(2), None, searched));
        let hits = found["hits"].as_array().unwrap();
        assert!(!hits.is_empty());
        assert!(hits.len() < 4, "the budget cut it");
        assert_eq!(found["truncated"], true);
        assert!(size(&found["hits"]) <= REPLY_BUDGET);
    }

    /// A chat's last message is cut to a line's limit, saying so, and the
    /// most chats a list returns, each with its name, its last sender and
    /// that line as long as anyone could make them, fit in one reply.
    #[test]
    fn the_longest_list_of_chats_fits_the_reply_budget() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats = (0..CHAT_LIMIT)
            .map(|n| {
                let id = format!("1203630000{n:08}@g.us");
                let mut chat = Chat::new(id, format!("{n}{}", worst(4 * NAME_MAX)));
                chat.group_subject_known = true;
                chat.last_activity = i64::from(n) + 1;
                chat.unread = u32::MAX;
                chat.last = Some(LastMessage {
                    from_me: false,
                    sender: format!("1555{n:07}@s.whatsapp.net"),
                    sender_name: Some(worst(4 * NAME_MAX)),
                    summary: worst(64 * SUMMARY_MAX),
                    full: String::new(),
                    labelled: false,
                    status: Delivery::None,
                });
                chat
            })
            .collect();
        let args = ListChatsArgs {
            limit: Some(CHAT_LIMIT),
            ..ListChatsArgs::default()
        };
        let listed = ok(run(&mut app, Call::ListChats(args)));
        let chats = listed["chats"].as_array().unwrap();
        assert_eq!(chats.len(), CHAT_LIMIT as usize);
        for chat in chats {
            let summary = chat["last_message"]["summary"].as_str().unwrap();
            assert!(summary.contains("[cut by MultiZap: "), "the cut says so");
            assert!(summary.chars().count() < SUMMARY_MAX + 64);
        }
        assert!(size(&listed) <= REPLY_BUDGET, "{} bytes", size(&listed));
    }

    /// Chats as recent as each other go by their references, so the order
    /// says nothing of how the numbers in their ids compare.
    #[test]
    fn chats_as_recent_as_each_other_go_by_their_reference() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats = (1..=8)
            .map(|n| {
                let mut chat = Chat::new(format!("1555000100{n}@s.whatsapp.net"), format!("P{n}"));
                chat.last_activity = 700;
                chat
            })
            .collect();
        let listed = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        let order: Vec<String> = listed["chats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chat| chat["chat"].as_str().unwrap().to_owned())
            .collect();
        let mut by_reference = order.clone();
        by_reference.sort();
        assert_eq!(order.len(), 8);
        assert_eq!(order, by_reference);
    }

    #[test]
    fn messages_read_as_the_window_shows_them() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut poll = message(GROUP, "p1", 700, false, "");
        poll.sender = ANA.into();
        poll.content = Content::Poll {
            question: "Dinner?".into(),
            options: vec!["Pizza".into(), "Soup".into()],
            state: crate::model::PollState {
                counts: vec![2, 1],
                ..crate::model::PollState::default()
            },
        };
        poll.reactions = vec![
            crate::model::Reaction {
                sender: ANA.into(),
                from_me: false,
                emoji: "+".into(),
            },
            crate::model::Reaction {
                sender: ME.into(),
                from_me: true,
                emoji: "+".into(),
            },
        ];
        let mut place = message(GROUP, "l1", 800, true, "");
        place.content = Content::Location {
            latitude: 1.5,
            longitude: 2.5,
            name: Some("Harbour".into()),
            address: None,
        };
        let out = shown(&mut app, &poll);
        assert_eq!(out.kind, MessageKind::Poll);
        assert_eq!(out.question.as_deref(), Some("Dinner?"));
        assert_eq!(out.options[0].votes, 2);
        assert_eq!(
            out.reactions,
            [ReactionOut {
                emoji: "+".into(),
                count: 2
            }]
        );
        assert_eq!(out.status, None, "only our own messages carry a status");
        let out = shown(&mut app, &place);
        assert_eq!(out.kind, MessageKind::Location);
        assert_eq!(out.place.as_deref(), Some("Harbour"));
        assert!(out.sender.me);
        assert_eq!(out.status, Some(DeliveryOut::Read));
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("1.5"), "never where a place is: {text}");
        // Group members by name, never by number.
        let group = reference(&mut app, GROUP);
        let chat = ok(run(&mut app, get(&group)));
        assert_eq!(chat["member_count"], 2);
        assert!(!chat.to_string().contains("15550000002"), "{chat}");
    }

    #[test]
    fn a_draft_goes_into_the_open_chat_s_composer_and_undoes() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        app.open_chat = Some(ANA.into());
        app.composer = "Hi".into();
        let ctx = egui::Context::default();
        let Step::Done(outcome) = app.answer_mcp(&ctx, CLIENT, draft(&ana, "See you at 8", false))
        else {
            panic!("a draft is written at once");
        };
        assert_eq!(
            code(outcome),
            ErrorCode::DraftExists,
            "the person's text stays"
        );
        let out = answer_now(&mut app, &ctx, draft(&ana, "See you at 8", true));
        assert_eq!(
            out,
            serde_json::json!({"replaced": true, "shown_in_composer": true})
        );
        assert_eq!(app.composer, "See you at 8");
        assert!(!app.focus_composer, "the keyboard stays where it was");
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.message.contains(CLIENT))
        );
        let state = egui::TextEdit::load_state(&ctx, crate::ui::pane_id("composer-text")).unwrap();
        let mut undo = state.undoer();
        let current = (state.cursor.char_range().unwrap(), app.composer.clone());
        assert_eq!(
            undo.undo(&current).map(|(_, text)| text.as_str()),
            Some("Hi")
        );
        let commands = app.backend.take_demo_commands();
        assert!(commands.iter().any(|command| matches!(
            command,
            Command::AssistantDraft { chat, text, .. } if chat == ANA && text == "See you at 8"
        )));
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, Command::Composing { .. }))
        );
        // Busy while editing a sent message.
        app.editing = Some("m4".into());
        assert_eq!(
            code(run(&mut app, draft(&ana, "Later", true))),
            ErrorCode::ComposerBusy
        );
    }

    #[test]
    fn a_draft_for_a_closed_chat_is_stored_as_typed() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let out = ok(run(&mut app, draft(&ana, "See you at 8", false)));
        assert_eq!(
            out,
            serde_json::json!({"replaced": false, "shown_in_composer": false})
        );
        assert_eq!(
            app.drafts.get(ANA).map(String::as_str),
            Some("See you at 8")
        );
        assert!(app.composer.is_empty());
        let chat = ok(run(&mut app, get(&ana)));
        assert_eq!(chat["draft"], "See you at 8");
        assert_eq!(
            code(run(&mut app, draft(&ana, "Other", false))),
            ErrorCode::DraftExists
        );
        assert_eq!(
            code(run(&mut app, draft(&ana, "  ", true))),
            ErrorCode::InvalidParams
        );
        let long = "x".repeat(DRAFT_MAX + 1);
        assert_eq!(
            code(run(&mut app, draft(&ana, &long, true))),
            ErrorCode::InvalidParams
        );
        app.chats[0].read_only = true;
        assert_eq!(
            code(run(&mut app, draft(&ana, "Hi", true))),
            ErrorCode::CannotPost
        );
    }

    /// The composer field of the window's pane, or of the pane beside.
    fn composer_field(beside: bool) -> egui::Id {
        if beside {
            crate::ui::in_pane(crate::ui::BESIDE, || crate::ui::pane_id("composer-text"))
        } else {
            crate::ui::pane_id("composer-text")
        }
    }

    /// One frame of a window 1180 points wide at egui time `time`, with the
    /// keyboard in the composer of the pane `beside` names, as the person
    /// left it there.
    fn window_frame(
        app: &mut App,
        ctx: &egui::Context,
        time: f64,
        beside: bool,
        events: Vec<egui::Event>,
    ) {
        app.beside_focus = beside;
        ctx.memory_mut(|memory| memory.request_focus(composer_field(beside)));
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
    }

    fn pressed(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn enter() -> egui::Event {
        pressed(egui::Key::Enter, egui::Modifiers::NONE)
    }

    fn enter_up() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Enter pressed and let go, as a keystroke reaches egui. A press while
    /// the key is still down is a repeat to egui, whatever the event says.
    fn tap_enter() -> Vec<egui::Event> {
        vec![enter(), enter_up()]
    }

    fn released(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The primary button going down, or up, at `pos`.
    fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    /// The first frames of a window, from egui time 0, until its layout has
    /// settled and a button stays where the pointer will find it.
    fn settle(app: &mut App, ctx: &egui::Context, beside: bool) {
        for time in [0.0, 0.01, 0.02] {
            window_frame(app, ctx, time, beside, vec![]);
        }
    }

    /// The icon button last drawn with `tooltip`, and its centre.
    fn icon_button(ctx: &egui::Context, tooltip: &str) -> (egui::Id, egui::Pos2) {
        let id = crate::ui::focus::named_button(ctx, tooltip).expect("the button is drawn");
        let rect = ctx.read_response(id).expect("the button is drawn").rect;
        (id, rect.center())
    }

    /// One frame as `window_frame` draws it, with the keyboard on the
    /// control `focus` instead of the composer's field.
    fn focused_frame(
        app: &mut App,
        ctx: &egui::Context,
        time: f64,
        focus: egui::Id,
        events: Vec<egui::Event>,
    ) {
        ctx.memory_mut(|memory| memory.request_focus(focus));
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                ..Default::default()
            },
            |ui| app.frame_ui(ui),
        );
        output.textures_delta.clear();
    }

    fn undo_key() -> egui::Event {
        pressed(egui::Key::Z, egui::Modifiers::COMMAND)
    }

    /// The texts among `commands` that went to WhatsApp.
    fn sent_texts(commands: &[Command]) -> Vec<&str> {
        commands
            .iter()
            .filter_map(|command| match command {
                Command::SendText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The links among `commands` whose page was asked for.
    fn fetched(commands: &[Command]) -> Vec<&str> {
        commands
            .iter()
            .filter_map(|command| match command {
                Command::FetchLinkPreview { url } => Some(url.as_str()),
                _ => None,
            })
            .collect()
    }

    fn commands_of(receiver: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> Vec<Command> {
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    }

    /// Adds a second linked account, "2", sharing every chat and holding Ana
    /// and the group too; what it sends lands in the receiver returned.
    fn add_second_account(
        app: &mut App,
        root: &std::path::Path,
    ) -> tokio::sync::mpsc::UnboundedReceiver<Command> {
        let dirs = AppDirs::under(root);
        let mut second = Account::detached(
            &dirs,
            AccountId::parse("2").unwrap(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap()
        .0;
        let (backend, commands) = crate::backend::Backend::recording();
        second.backend = backend;
        second.link = LinkStatus::Connected;
        second.me = Some(ME.into());
        second.chats = vec![
            Chat::new(ANA.into(), "Ana".into()),
            Chat::new(GROUP.into(), "Family".into()),
        ]
        .into();
        second.settings.mcp = McpAccess {
            enabled: true,
            all_chats: true,
            ..McpAccess::default()
        };
        app.accounts.push(second);
        commands
    }

    /// A draft for `chat` of account `account`, by its reference there.
    fn draft_in(app: &mut App, account: &str, chat: &str, text: &str, replace: bool) -> Call {
        let refs = app.mcp_refs();
        Call::WriteDraft(WriteDraftArgs {
            account: Some(account.into()),
            chat: refs.of(account, chat),
            text: text.into(),
            replace,
        })
    }

    /// Answers `call` between two frames, as `background_frame` does before
    /// the interface draws: a draft is in its chat at once, and the sample
    /// account's offline worker stores it at once.
    fn answer_now(app: &mut App, ctx: &egui::Context, call: Call) -> serde_json::Value {
        match app.answer_mcp(ctx, CLIENT, call) {
            Step::Done(outcome) => ok(outcome),
            Step::Wait(mut work) => ok(app
                .settle_mcp_work(&mut work, CLIENT, false)
                .expect("the offline worker stores it at once")),
        }
    }

    /// [`answer_now`], with `worker` answering for the second account: it
    /// says it stored every draft that reached it, and hands back what did.
    fn answer_in(
        app: &mut App,
        ctx: &egui::Context,
        call: Call,
        worker: &mut tokio::sync::mpsc::UnboundedReceiver<Command>,
    ) -> (serde_json::Value, Vec<Command>) {
        let mut work = match app.answer_mcp(ctx, CLIENT, call) {
            Step::Done(outcome) => return (ok(outcome), commands_of(worker)),
            Step::Wait(work) => work,
        };
        let commands = commands_of(worker);
        for command in &commands {
            if let Command::AssistantDraft {
                reply: Some(reply), ..
            } = command
            {
                reply.send(DraftStored::Stored).unwrap();
            }
        }
        let outcome = app
            .settle_mcp_work(&mut work, CLIENT, false)
            .expect("the worker answered");
        (ok(outcome), commands)
    }

    /// An Enter already on its way when an assistant's draft replaced the
    /// composer's text answers the text the person saw: it sends nothing,
    /// neither the draft nor a refused voice message waiting in the chat,
    /// and the draft stays. Once the composer has shown it, Enter sends it.
    #[test]
    fn a_send_on_its_way_never_takes_an_assistant_s_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(ANA.into());
        app.composer = "Hi".into();
        app.unsent_voice.push(ANA.into(), vec![0.0; 800]);
        window_frame(&mut app, &ctx, 0.0, false, vec![]);
        let call = draft_in(&mut app, "1", ANA, "See you at 8", true);
        answer_now(&mut app, &ctx, call);
        app.backend.take_demo_commands();
        window_frame(&mut app, &ctx, 0.1, false, tap_enter());
        let commands = app.backend.take_demo_commands();
        assert!(sent_texts(&commands).is_empty(), "{commands:?}");
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, Command::SendVoice { .. })),
            "{commands:?}"
        );
        assert_eq!(app.composer, "See you at 8");
        assert!(
            !app.unsent_voice.is_empty(),
            "the voice message still waits"
        );
        window_frame(&mut app, &ctx, 0.2, false, tap_enter());
        let commands = app.backend.take_demo_commands();
        assert_eq!(sent_texts(&commands), ["See you at 8"]);
        assert!(app.composer.is_empty());
        assert!(!app.assistant_drafts.contains_key(ANA), "sent, it is gone");
    }

    /// A held Enter keeps repeating after the frame that first shows an
    /// assistant's draft, but every repeat comes from a press made before
    /// the draft appeared: none sends it while it is untouched, a fresh
    /// press does, and once the person has edited the text a repeat sends
    /// as it always did.
    #[test]
    fn a_held_enter_never_sends_an_assistant_s_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(ANA.into());
        // Enter goes down on an empty composer, and stays down.
        window_frame(&mut app, &ctx, 0.0, false, vec![enter()]);
        let call = draft_in(&mut app, "1", ANA, "See you at 8", true);
        answer_now(&mut app, &ctx, call);
        app.backend.take_demo_commands();
        for (frame, time) in [0.1, 0.2, 0.3].into_iter().enumerate() {
            window_frame(&mut app, &ctx, time, false, vec![enter()]);
            let commands = app.backend.take_demo_commands();
            assert!(
                sent_texts(&commands).is_empty(),
                "frame {frame}: {commands:?}"
            );
            assert_eq!(app.composer, "See you at 8", "no newline either");
        }
        window_frame(&mut app, &ctx, 0.4, false, tap_enter());
        assert!(
            sent_texts(&app.backend.take_demo_commands()).is_empty(),
            "let go"
        );
        window_frame(&mut app, &ctx, 0.5, false, vec![enter()]);
        assert_eq!(
            sent_texts(&app.backend.take_demo_commands()),
            ["See you at 8"],
            "a fresh press sends it"
        );
        // The person's own text: with the key still down, a repeat sends
        // it, as before.
        app.composer = "My own words".into();
        window_frame(&mut app, &ctx, 0.6, false, vec![enter()]);
        assert_eq!(
            sent_texts(&app.backend.take_demo_commands()),
            ["My own words"]
        );
    }

    /// The phone clearing the chat leaves the composer's text, and with it
    /// the mark on what an assistant wrote there: its link is not previewed
    /// and a held Enter does not send it. The archive, which the clear
    /// emptied, gets the text and the mark back together. Text the person
    /// has changed keeps no mark.
    #[test]
    fn clearing_the_chat_keeps_the_mark_while_the_composer_holds_the_text() {
        const TEXT: &str = "Menu at https://example.com/menu";
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(ANA.into());
        // Enter goes down on an empty composer, and stays down.
        window_frame(&mut app, &ctx, 0.0, false, vec![enter()]);
        let call = draft_in(&mut app, "1", ANA, TEXT, true);
        answer_now(&mut app, &ctx, call);
        window_frame(&mut app, &ctx, 0.1, false, vec![enter()]);
        app.backend.take_demo_commands();
        let cleared = || crate::backend::Event::ChatCleared {
            chat: ANA.into(),
            through: 1_000,
        };
        app.apply_backend_event(cleared(), true);
        assert_eq!(app.composer, TEXT, "the composer keeps its text");
        assert!(app.assistant_text_untouched(ANA), "and its mark");
        assert!(app.backend.take_demo_commands().iter().any(|command| matches!(
            command,
            Command::AssistantDraft { chat, text, unlinks: 0, .. } if chat == ANA && text == TEXT
        )));
        for time in [0.2, 0.3, 1.5, 3.0] {
            window_frame(&mut app, &ctx, time, false, vec![enter()]);
        }
        let commands = app.backend.take_demo_commands();
        assert!(sent_texts(&commands).is_empty(), "{commands:?}");
        assert!(fetched(&commands).is_empty(), "{commands:?}");
        assert_eq!(app.composer, TEXT);
        // Changed by the person, it is theirs, and a clear marks nothing.
        app.composer = "My own words".into();
        app.apply_backend_event(cleared(), true);
        assert!(!app.assistant_drafts.contains_key(ANA));
        assert!(
            !app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(command, Command::AssistantDraft { .. }))
        );
    }

    /// The same holds in the pane beside: its composer's Enter that arrived
    /// with the draft sends nothing from either account.
    #[test]
    fn a_send_on_its_way_in_the_pane_beside_never_takes_the_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut second = add_second_account(&mut app, root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(GROUP.into());
        app.apply(
            crate::model::Action::OpenBeside(AccountId::parse("2").unwrap()),
            &ctx,
        );
        app.as_beside(|app| {
            app.open_chat(ANA.into());
            app.composer = "Hi".into();
        });
        window_frame(&mut app, &ctx, 0.0, true, vec![]);
        assert!(app.beside_shown, "the pane is drawn");
        let call = draft_in(&mut app, "2", ANA, "See you at 8", true);
        let (out, _) = answer_in(&mut app, &ctx, call, &mut second);
        assert_eq!(out["shown_in_composer"], true);
        commands_of(&mut second);
        window_frame(&mut app, &ctx, 0.1, true, tap_enter());
        assert!(sent_texts(&commands_of(&mut second)).is_empty());
        assert!(sent_texts(&app.backend.take_demo_commands()).is_empty());
        assert_eq!(app.accounts[1].composer, "See you at 8");
        window_frame(&mut app, &ctx, 0.2, true, tap_enter());
        assert_eq!(sent_texts(&commands_of(&mut second)), ["See you at 8"]);
        assert!(sent_texts(&app.backend.take_demo_commands()).is_empty());
    }

    /// Enter or Space on the focused Send button clicks it, a held key on
    /// every repeat, past the field's own Enter: no press made before an
    /// assistant's draft was drawn sends it, a fresh press does, and the
    /// person's own text still goes on a repeat.
    #[test]
    fn a_key_held_on_the_send_button_never_sends_an_assistant_s_draft() {
        for key in [egui::Key::Enter, egui::Key::Space] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.open_chat(ANA.into());
            app.composer = "Hi".into();
            window_frame(&mut app, &ctx, 0.0, false, vec![]);
            let (send, _) = icon_button(&ctx, "Send");
            let call = draft_in(&mut app, "1", ANA, "See you at 8", true);
            answer_now(&mut app, &ctx, call);
            app.backend.take_demo_commands();
            let down = pressed(key, egui::Modifiers::NONE);
            // The key goes down as the draft arrives, and stays down.
            for time in [0.1, 0.2, 0.3] {
                focused_frame(&mut app, &ctx, time, send, vec![down.clone()]);
                let commands = app.backend.take_demo_commands();
                assert!(
                    sent_texts(&commands).is_empty(),
                    "{key:?} at {time}: {commands:?}"
                );
                assert_eq!(app.composer, "See you at 8", "{key:?} at {time}");
            }
            focused_frame(&mut app, &ctx, 0.4, send, vec![down.clone(), released(key)]);
            assert!(
                sent_texts(&app.backend.take_demo_commands()).is_empty(),
                "{key:?} let go"
            );
            focused_frame(&mut app, &ctx, 0.5, send, vec![down.clone()]);
            assert_eq!(
                sent_texts(&app.backend.take_demo_commands()),
                ["See you at 8"],
                "{key:?}: a fresh press sends it"
            );
            // The person's own text: with the key still down on the button,
            // a repeat sends it, as before.
            app.composer = "My own words".into();
            app.focus_composer = false;
            focused_frame(&mut app, &ctx, 0.6, send, vec![down]);
            assert_eq!(
                sent_texts(&app.backend.take_demo_commands()),
                ["My own words"],
                "{key:?}"
            );
        }
    }

    /// Files staged under an assistant's draft take it as their caption,
    /// and the review's own Send button sends both. A key held on it since
    /// before the chat came back with them sends nothing, a fresh press does.
    #[test]
    fn a_key_held_on_the_review_s_send_never_sends_an_assistant_s_caption() {
        const TEXT: &str = "See you at 8";
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(GROUP.into());
        let call = draft_in(&mut app, "1", ANA, TEXT, false);
        answer_now(&mut app, &ctx, call);
        app.open_chat(ANA.into());
        app.pending.push(crate::app::Staged {
            id: 1,
            item: crate::app::Pending::Document("notes.txt".into()),
            preview: None,
            video: None,
        });
        settle(&mut app, &ctx, false);
        // The composer's own Send gives way to the review's.
        let (send, _) = icon_button(&ctx, "Send");
        app.open_chat(GROUP.into());
        window_frame(&mut app, &ctx, 0.1, false, vec![]);
        app.open_chat(ANA.into());
        app.focus_composer = false;
        assert_eq!((app.composer.as_str(), app.pending.len()), (TEXT, 1));
        app.backend.take_demo_commands();
        let sent_files = |commands: &[Command]| {
            commands
                .iter()
                .filter_map(|command| match command {
                    Command::SendFiles { caption, .. } => Some(caption.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Enter goes down as the chat comes back, and stays down.
        for time in [0.2, 0.3, 0.4] {
            focused_frame(&mut app, &ctx, time, send, vec![enter()]);
            let commands = app.backend.take_demo_commands();
            assert!(sent_files(&commands).is_empty(), "at {time}: {commands:?}");
            assert_eq!((app.composer.as_str(), app.pending.len()), (TEXT, 1));
        }
        focused_frame(&mut app, &ctx, 0.5, send, tap_enter());
        assert!(sent_files(&app.backend.take_demo_commands()).is_empty());
        focused_frame(&mut app, &ctx, 0.6, send, vec![enter()]);
        assert_eq!(
            sent_files(&app.backend.take_demo_commands()),
            [Some(TEXT.to_owned())],
            "a fresh press sends the files and their caption"
        );
    }

    /// A click is decided when the button is let go: one pressed on Send
    /// before an assistant's draft replaced the text sends nothing when let
    /// go after, in either pane, and a click pressed afresh sends the draft.
    #[test]
    fn a_click_pressed_before_an_assistant_s_draft_never_sends_it() {
        for beside in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let mut second = add_second_account(&mut app, root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.open_chat(GROUP.into());
            let account = if beside {
                app.apply(
                    crate::model::Action::OpenBeside(AccountId::parse("2").unwrap()),
                    &ctx,
                );
                app.as_beside(|app| {
                    app.open_chat(ANA.into());
                    app.composer = "Hi".into();
                });
                "2"
            } else {
                app.open_chat(ANA.into());
                app.composer = "Hi".into();
                "1"
            };
            settle(&mut app, &ctx, beside);
            // The window's pane, beside the other, has nothing to send.
            let (_, send) = icon_button(&ctx, "Send");
            window_frame(&mut app, &ctx, 0.1, beside, pointer(send, true));
            let call = draft_in(&mut app, account, ANA, "See you at 8", true);
            answer_in(&mut app, &ctx, call, &mut second);
            app.backend.take_demo_commands();
            commands_of(&mut second);
            // The draft is drawn, and only then is the button let go.
            for time in [0.2, 0.3, 0.4] {
                let events = if time == 0.3 {
                    pointer(send, false)
                } else {
                    vec![]
                };
                window_frame(&mut app, &ctx, time, beside, events);
                assert!(
                    sent_texts(&app.backend.take_demo_commands()).is_empty(),
                    "beside {beside} at {time}"
                );
                assert!(
                    sent_texts(&commands_of(&mut second)).is_empty(),
                    "beside {beside} at {time}"
                );
            }
            let index = usize::from(beside);
            assert_eq!(app.accounts[index].composer, "See you at 8");
            // Later than a double click would be.
            window_frame(&mut app, &ctx, 1.0, beside, pointer(send, true));
            window_frame(&mut app, &ctx, 1.1, beside, pointer(send, false));
            let (window, pane) = (app.backend.take_demo_commands(), commands_of(&mut second));
            let (sent, other) = if beside {
                (pane, window)
            } else {
                (window, pane)
            };
            assert_eq!(sent_texts(&sent), ["See you at 8"], "beside {beside}");
            assert!(sent_texts(&other).is_empty(), "beside {beside}");
        }
    }

    /// A draft an assistant wrote for a chat not on screen comes back into
    /// a composer later: with its chat, with its account, in either pane, or
    /// from the archive after a restart. A key that arrives with it, or a
    /// click pressed before it, was meant for what the composer showed then
    /// and sends nothing; a fresh key sends it.
    #[test]
    fn an_assistant_s_draft_brought_back_never_leaves_by_an_old_gesture() {
        const TEXT: &str = "See you at 8";
        for case in [
            "chat",
            "account",
            "restart",
            "beside chat",
            "beside account",
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let mut second = add_second_account(&mut app, root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            let beside = case.starts_with("beside");
            app.open_chat(GROUP.into());
            // Where the draft will come back, and the button under the
            // pointer before it does.
            let tooltip = match case {
                "chat" | "account" => {
                    app.composer = "Hi".into();
                    if case == "account" {
                        app.accounts[1].open_chat = Some(ANA.into());
                    }
                    Some("Send")
                }
                "restart" => {
                    app.open_chat(ANA.into());
                    Some("Record a voice message")
                }
                "beside chat" => {
                    app.apply(
                        crate::model::Action::OpenBeside(AccountId::parse("2").unwrap()),
                        &ctx,
                    );
                    app.as_beside(|app| {
                        app.open_chat(GROUP.into());
                        app.composer = "Hi".into();
                    });
                    Some("Send")
                }
                _ => {
                    app.accounts[1].open_chat = Some(ANA.into());
                    None
                }
            };
            let account = if case == "chat" || case == "restart" {
                "1"
            } else {
                "2"
            };
            if case != "restart" {
                let call = draft_in(&mut app, account, ANA, TEXT, false);
                let (out, _) = answer_in(&mut app, &ctx, call, &mut second);
                assert_eq!(out["shown_in_composer"], false, "{case}");
            }
            settle(&mut app, &ctx, beside);
            let held = tooltip.map(|tooltip| icon_button(&ctx, tooltip).1);
            if let Some(pos) = held {
                window_frame(&mut app, &ctx, 0.1, beside, pointer(pos, true));
            }
            match case {
                "chat" => app.open_chat(ANA.into()),
                "account" => app.switch_account(&AccountId::parse("2").unwrap()),
                "restart" => {
                    app.apply_backend_event(
                        crate::backend::Event::AssistantDrafts(vec![(ANA.into(), TEXT.into())]),
                        true,
                    );
                    app.apply_backend_event(
                        crate::backend::Event::Drafts(vec![(ANA.into(), TEXT.into())]),
                        true,
                    );
                }
                "beside chat" => app
                    .as_beside(|app| app.open_chat(ANA.into()))
                    .expect("the pane beside is open"),
                _ => app.apply(
                    crate::model::Action::OpenBeside(AccountId::parse("2").unwrap()),
                    &ctx,
                ),
            }
            let index = usize::from(account == "2");
            assert_eq!(app.accounts[index].composer, TEXT, "{case}");
            app.accounts[0].backend.take_demo_commands();
            commands_of(&mut second);
            let mut events = held.map(|pos| pointer(pos, false)).unwrap_or_default();
            events.extend(tap_enter());
            window_frame(&mut app, &ctx, 0.2, beside, events);
            assert!(
                sent_texts(&app.accounts[0].backend.take_demo_commands()).is_empty(),
                "{case}"
            );
            assert!(sent_texts(&commands_of(&mut second)).is_empty(), "{case}");
            assert_eq!(app.accounts[index].composer, TEXT, "{case}");
            window_frame(&mut app, &ctx, 0.3, beside, tap_enter());
            let (first, other) = (
                app.accounts[0].backend.take_demo_commands(),
                commands_of(&mut second),
            );
            let (sent, other) = if index == 1 {
                (other, first)
            } else {
                (first, other)
            };
            assert_eq!(sent_texts(&sent), [TEXT], "{case}");
            assert!(sent_texts(&other).is_empty(), "{case}");
        }
    }

    /// A draft written while the window is away holds back only the first
    /// send of the window that shows it again, never every one after.
    #[test]
    fn a_draft_written_with_the_window_away_holds_back_one_frame_only() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.open_chat(ANA.into());
        window_frame(&mut app, &ctx, 0.0, false, vec![]);
        app.window_gone();
        let call = draft_in(&mut app, "1", ANA, "See you at 8", false);
        let out = answer_now(&mut app, &ctx, call);
        assert_eq!(out["shown_in_composer"], true);
        // A new window, with a context of its own.
        let ctx = egui::Context::default();
        app.attach(&ctx);
        app.backend.take_demo_commands();
        window_frame(&mut app, &ctx, 0.0, false, tap_enter());
        assert!(sent_texts(&app.backend.take_demo_commands()).is_empty());
        window_frame(&mut app, &ctx, 0.1, false, tap_enter());
        assert_eq!(
            sent_texts(&app.backend.take_demo_commands()),
            ["See you at 8"]
        );
    }

    /// Ctrl+Z after an assistant's draft brings the earlier text back even
    /// when the composer changed hands (another chat, another account, the
    /// pane beside's chat) since it was last drawn: the first drawing after
    /// the draft keeps its step.
    #[test]
    fn a_draft_after_a_switch_still_undoes_once_drawn() {
        for case in ["chat", "account", "beside"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let mut second = add_second_account(&mut app, root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.open_chat(GROUP.into());
            let beside = case == "beside";
            if beside {
                app.apply(
                    crate::model::Action::OpenBeside(AccountId::parse("2").unwrap()),
                    &ctx,
                );
                app.as_beside(|app| app.open_chat(GROUP.into()));
            } else if case == "account" {
                let second = &mut app.accounts[1];
                second.open_chat = Some(ANA.into());
                second.drafts.insert(ANA.into(), "Hi".into());
            }
            window_frame(&mut app, &ctx, 0.0, beside, vec![]);
            let account = match case {
                "chat" => {
                    app.drafts.insert(ANA.into(), "Hi".into());
                    app.open_chat(ANA.into());
                    "1"
                }
                "account" => {
                    app.switch_account(&AccountId::parse("2").unwrap());
                    "2"
                }
                _ => {
                    app.as_beside(|app| {
                        app.drafts.insert(ANA.into(), "Hi".into());
                        app.open_chat(ANA.into());
                    });
                    "2"
                }
            };
            let call = draft_in(&mut app, account, ANA, "See you at 8", true);
            let (out, _) = answer_in(&mut app, &ctx, call, &mut second);
            assert_eq!(out["shown_in_composer"], true, "{case}");
            let index = if account == "1" { 0 } else { 1 };
            assert_eq!(app.accounts[index].composer, "See you at 8", "{case}");
            window_frame(&mut app, &ctx, 0.1, beside, vec![]);
            window_frame(&mut app, &ctx, 0.2, beside, vec![undo_key()]);
            assert_eq!(app.accounts[index].composer, "Hi", "{case}");
        }
    }

    /// An account in no pane had its composer's text parked among its
    /// drafts: an assistant's draft goes there and to the archive, leaves
    /// the composer alone, counts the parked text as a draft to replace,
    /// and shows in the composer when the account comes back.
    #[test]
    fn a_draft_for_an_account_in_no_pane_goes_among_its_drafts() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut second = add_second_account(&mut app, root.path());
        let ctx = egui::Context::default();
        app.open_chat(GROUP.into());
        app.composer = "typed in the first".into();
        let account = &mut app.accounts[1];
        account.open_chat = Some(ANA.into());
        account.drafts.insert(ANA.into(), "Parked draft".into());
        assert!(app.beside.is_none() && !app.on_screen(1), "in no pane");
        let call = draft_in(&mut app, "2", ANA, "See you at 8", false);
        assert_eq!(
            code(match app.answer_mcp(&ctx, CLIENT, call) {
                Step::Done(outcome) => outcome,
                Step::Wait(_) => panic!("a draft is written at once"),
            }),
            ErrorCode::DraftExists,
            "the parked text is a draft"
        );
        let call = draft_in(&mut app, "2", ANA, "See you at 8", true);
        let (out, commands) = answer_in(&mut app, &ctx, call, &mut second);
        assert_eq!(
            out,
            serde_json::json!({"replaced": true, "shown_in_composer": false})
        );
        let account = &app.accounts[1];
        assert!(account.composer.is_empty(), "its composer is left alone");
        assert_eq!(
            account.drafts.get(ANA).map(String::as_str),
            Some("See you at 8")
        );
        assert_eq!(app.composer, "typed in the first");
        assert!(!app.assistant_text_untouched(GROUP));
        // Stored once, the text with its mark, and stamped with the link.
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, Command::SaveDraft { .. }))
        );
        assert!(commands.iter().any(|command| matches!(
            command,
            Command::AssistantDraft { chat, text, unlinks: 0, .. }
                if chat == ANA && text == "See you at 8"
        )));
        app.switch_account(&AccountId::parse("2").unwrap());
        assert_eq!(app.composer, "See you at 8");
    }

    /// No link an assistant wrote is previewed, which would fetch its page,
    /// before the person has looked: not in the open composer, not when the
    /// chat holding the draft opens, not after a restart. Editing the text
    /// or clicking the composer lets the preview come.
    #[test]
    fn an_assistant_s_link_waits_for_the_person() {
        const TEXT: &str = "Menu at https://example.com/menu";
        const URL: &str = "https://example.com/menu";
        // In the open composer, until it is clicked.
        {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.open_chat(ANA.into());
            window_frame(&mut app, &ctx, 0.0, false, vec![]);
            let call = draft_in(&mut app, "1", ANA, TEXT, false);
            answer_now(&mut app, &ctx, call);
            for time in [0.1, 1.0, 2.0] {
                window_frame(&mut app, &ctx, time, false, vec![]);
            }
            assert!(fetched(&app.backend.take_demo_commands()).is_empty());
            let field = ctx
                .read_response(composer_field(false))
                .expect("the composer is drawn")
                .rect
                .center();
            let button = |pressed| egui::Event::PointerButton {
                pos: field,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            window_frame(
                &mut app,
                &ctx,
                2.1,
                false,
                vec![egui::Event::PointerMoved(field), button(true)],
            );
            window_frame(&mut app, &ctx, 2.2, false, vec![button(false)]);
            window_frame(&mut app, &ctx, 3.0, false, vec![]);
            let commands = app.backend.take_demo_commands();
            assert_eq!(fetched(&commands), [URL], "clicked, it is previewed");
            assert!(commands.iter().any(|command| matches!(
                command,
                Command::DraftReviewed { chat } if chat == ANA
            )));
        }
        // Edited in the open composer.
        {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.open_chat(ANA.into());
            window_frame(&mut app, &ctx, 0.0, false, vec![]);
            let call = draft_in(&mut app, "1", ANA, TEXT, false);
            answer_now(&mut app, &ctx, call);
            window_frame(&mut app, &ctx, 1.0, false, vec![]);
            window_frame(
                &mut app,
                &ctx,
                1.1,
                false,
                vec![egui::Event::Text(" ok".into())],
            );
            assert_eq!(app.composer, format!("{TEXT} ok"));
            window_frame(&mut app, &ctx, 2.0, false, vec![]);
            assert_eq!(fetched(&app.backend.take_demo_commands()), [URL]);
        }
        // Written while the chat was closed, then opened.
        {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            let call = draft_in(&mut app, "1", ANA, TEXT, false);
            let out = answer_now(&mut app, &ctx, call);
            assert_eq!(out["shown_in_composer"], false);
            app.open_chat(ANA.into());
            assert_eq!(app.composer, TEXT);
            for time in [0.0, 1.0, 2.0] {
                window_frame(&mut app, &ctx, time, false, vec![]);
            }
            assert!(fetched(&app.backend.take_demo_commands()).is_empty());
        }
        // After a restart: the archive's marks come before its drafts.
        {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ctx = egui::Context::default();
            app.attach(&ctx);
            app.apply_backend_event(
                crate::backend::Event::AssistantDrafts(vec![(ANA.into(), TEXT.into())]),
                true,
            );
            app.apply_backend_event(
                crate::backend::Event::Drafts(vec![(ANA.into(), TEXT.into())]),
                true,
            );
            app.open_chat(ANA.into());
            assert_eq!(app.composer, TEXT);
            for time in [0.0, 1.0, 2.0] {
                window_frame(&mut app, &ctx, time, false, vec![]);
            }
            assert!(fetched(&app.backend.take_demo_commands()).is_empty());
            // Unlinking forgets the marks with the drafts.
            app.handle_link(LinkStatus::LoggedOut, true);
            assert!(app.assistant_drafts.is_empty());
        }
    }

    #[test]
    fn the_archive_answers_through_the_worker() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let ctx = egui::Context::default();
        let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, read(&ana, None, None)) else {
            panic!("a page waits for the archive");
        };
        let Some(Command::McpQuery { query, reply }) = commands.try_recv().ok() else {
            panic!("the worker was asked");
        };
        let McpQuery::Page {
            chat,
            before: None,
            limit,
            deadline,
        } = query
        else {
            panic!("a page");
        };
        assert_eq!((chat.as_str(), limit), (ANA, PAGE_DEFAULT as usize));
        assert!(deadline > Instant::now(), "the worker hears when to stop");
        assert!(
            app.settle_mcp_work(&mut work, CLIENT, false).is_none(),
            "still waiting"
        );
        reply
            .send(McpAnswer::Page {
                messages: vec![message(ANA, "w1", 10, false, "from the archive")],
                complete: true,
            })
            .unwrap();
        let page = ok(app.settle_mcp_work(&mut work, CLIENT, false).unwrap());
        assert_eq!(page["messages"][0]["text"], "from the archive");
        // One that never answers runs out of time; a gone worker fails.
        let Step::Wait(mut late) = app.answer_mcp(&ctx, CLIENT, read(&ana, None, None)) else {
            panic!("a page waits for the archive");
        };
        assert_eq!(
            code(app.settle_mcp_work(&mut late, CLIENT, true).unwrap()),
            ErrorCode::Timeout
        );
        let Step::Wait(mut gone) = app.answer_mcp(&ctx, CLIENT, search("hello")) else {
            panic!("a search waits for the archive");
        };
        while commands.try_recv().is_ok() {}
        assert_eq!(
            code(app.settle_mcp_work(&mut gone, CLIENT, false).unwrap()),
            ErrorCode::Internal
        );
    }

    /// An answer that waited for an archive goes out only under what holds
    /// when it does: locking MultiZap, turning reading off, taking the chat
    /// out of the chosen ones, the chat being locked or the account being
    /// unlinked meanwhile keeps the messages in, and ends the call at once.
    #[test]
    fn a_waiting_page_goes_out_only_under_what_holds_now() {
        type Change = fn(&mut App);
        let changes: [(&str, Change, ErrorCode); 5] = [
            (
                "the app locked",
                |app| app.app_lock.lock(),
                ErrorCode::Locked,
            ),
            (
                "reading off",
                |app| app.account_mut().settings.mcp.read = false,
                ErrorCode::CapabilityOff,
            ),
            (
                "the chat no longer chosen",
                |app| app.account_mut().settings.mcp.all_chats = false,
                ErrorCode::NotFound,
            ),
            (
                "the chat locked",
                |app| app.chats[0].locked = true,
                ErrorCode::NotFound,
            ),
            (
                "the account unlinked",
                |app| app.account_mut().unlinks += 1,
                ErrorCode::AccountNotFound,
            ),
        ];
        let ctx = egui::Context::default();
        for (what, change, expected) in changes {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let (backend, mut commands) = crate::backend::Backend::recording();
            app.account_mut().backend = backend;
            let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, read(&ana, None, None)) else {
                panic!("a page waits for the archive");
            };
            let Some(Command::McpQuery { reply, .. }) = commands.try_recv().ok() else {
                panic!("the worker was asked");
            };
            change(&mut app);
            assert_eq!(
                app.settle_mcp_work(&mut work, CLIENT, false).map(code),
                Some(expected),
                "{what}: ends without waiting for the archive"
            );
            let _ = reply.send(McpAnswer::Page {
                messages: vec![message(ANA, "w1", 10, false, "from the archive")],
                complete: true,
            });
        }
    }

    /// A call that waited past an unlink ends without a line in the access
    /// log: unlinking cleared that link's log, and the next link's must not
    /// name the old link's chats or client. A refusal for any other reason
    /// is logged as before.
    #[test]
    fn a_call_that_outlived_its_link_is_not_logged() {
        let ctx = egui::Context::default();
        let logs = |commands: Vec<Command>| -> Vec<u64> {
            commands
                .into_iter()
                .filter_map(|command| match command {
                    Command::McpLogAccess { unlinks, .. } => Some(unlinks),
                    _ => None,
                })
                .collect()
        };
        for searching in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let (backend, mut commands) = crate::backend::Backend::recording();
            app.account_mut().backend = backend;
            let call = if searching {
                search("hello")
            } else {
                read(&ana, None, None)
            };
            let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, call) else {
                panic!("the call waits for the archive");
            };
            // The archive's answer is lost with the logout.
            drop(commands_of(&mut commands));
            app.handle_link(LinkStatus::LoggedOut, true);
            let settled = app.settle_mcp_work(&mut work, CLIENT, false);
            assert!(
                matches!(settled, Some(Outcome::Error(_))),
                "searching {searching}: refused"
            );
            assert_eq!(
                logs(commands_of(&mut commands)),
                [] as [u64; 0],
                "searching {searching}: nothing logged"
            );
        }
        // Reading turned off meanwhile is still logged, under the same link.
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, read(&ana, None, None)) else {
            panic!("a page waits for the archive");
        };
        drop(commands_of(&mut commands));
        app.account_mut().settings.mcp.read = false;
        assert_eq!(
            app.settle_mcp_work(&mut work, CLIENT, false).map(code),
            Some(ErrorCode::CapabilityOff)
        );
        assert_eq!(logs(commands_of(&mut commands)), [0]);
    }

    /// A search's hits go out only from accounts that still let assistants
    /// search and chats they still share, and not at all once MultiZap
    /// locks.
    #[test]
    fn a_waiting_search_keeps_to_what_holds_now() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let ctx = egui::Context::default();
        let hits = || McpAnswer::Hits {
            messages: vec![
                message(ANA, "a1", 20, false, "hello there"),
                message(GROUP, "g1", 10, false, "hello all"),
            ],
            truncated: false,
        };
        let ask = |app: &mut App, commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>| {
            let Step::Wait(work) = app.answer_mcp(&ctx, CLIENT, search("hello")) else {
                panic!("a search waits for the archive");
            };
            // The log of the call before comes first.
            let reply = std::iter::from_fn(|| commands.try_recv().ok())
                .find_map(|command| match command {
                    Command::McpQuery { reply, .. } => Some(reply),
                    _ => None,
                })
                .expect("the worker was asked");
            (work, reply)
        };

        let (mut work, reply) = ask(&mut app, &mut commands);
        app.account_mut().settings.mcp.all_chats = false;
        let group = GROUP.to_owned();
        app.account_mut().settings.mcp.chats = vec![group];
        reply.send(hits()).unwrap();
        let found = ok(app.settle_mcp_work(&mut work, CLIENT, false).unwrap());
        let names: Vec<&str> = found["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["chat_name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Family"], "only the chat still shared");

        let (mut work, reply) = ask(&mut app, &mut commands);
        app.account_mut().settings.mcp.search = false;
        reply.send(hits()).unwrap();
        assert_eq!(
            code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
            ErrorCode::CapabilityOff
        );
        app.account_mut().settings.mcp.search = true;

        let (mut work, _reply) = ask(&mut app, &mut commands);
        app.app_lock.lock();
        assert_eq!(
            code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
            ErrorCode::Locked,
            "locking ends it before the archive answers"
        );
    }

    /// A search of one chat that stopped being shared before its archive
    /// answered says no more than a search of a chat that never was:
    /// `not_found`, and nothing of how many hits there were.
    #[test]
    fn a_named_search_of_a_chat_no_longer_shared_is_not_found() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let ctx = egui::Context::default();
        let call = Call::SearchMessages(SearchMessagesArgs {
            account: None,
            query: "hello".into(),
            chat: Some(ana),
            from: None,
            until: None,
            limit: Some(1),
        });
        let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, call) else {
            panic!("a search waits for the archive");
        };
        let reply = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::McpQuery { reply, .. } => Some(reply),
                _ => None,
            })
            .expect("the worker was asked");
        app.account_mut().settings.mcp.all_chats = false;
        reply
            .send(McpAnswer::Hits {
                messages: vec![
                    message(ANA, "a2", 20, false, "hello again"),
                    message(ANA, "a1", 10, false, "hello there"),
                ],
                truncated: true,
            })
            .unwrap();
        let outcome = app.settle_mcp_work(&mut work, CLIENT, false).unwrap();
        let Outcome::Error(error) = outcome else {
            panic!("answered {outcome:?}");
        };
        assert_eq!(error, not_found(), "as for a chat that never was");
    }

    /// A hit counts only where the text handed over shows what was searched
    /// for: a mention reads as the person's name, so its digits find
    /// nothing, and the limit fills with the other hits, which say there
    /// were more.
    #[test]
    fn a_hit_counts_only_where_the_text_handed_over_shows_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        let ctx = egui::Context::default();
        let call = Call::SearchMessages(SearchMessagesArgs {
            account: None,
            query: "0000002".into(),
            chat: None,
            from: None,
            until: None,
            limit: Some(1),
        });
        let Step::Wait(mut work) = app.answer_mcp(&ctx, CLIENT, call) else {
            panic!("a search waits for the archive");
        };
        let (limit, reply) = std::iter::from_fn(|| commands.try_recv().ok())
            .find_map(|command| match command {
                Command::McpQuery {
                    query: McpQuery::Search { limit, .. },
                    reply,
                } => Some((limit, reply)),
                _ => None,
            })
            .expect("the worker was asked");
        assert!(limit > 1, "more than the limit, for those turned down");
        let mut mention = message(GROUP, "g1", 30, false, "ask @15550000002 first");
        mention.mentions = vec![crate::model::MentionRef {
            user: "15550000002".into(),
            id: ANA.into(),
        }];
        reply
            .send(McpAnswer::Hits {
                messages: vec![
                    mention,
                    message(ANA, "a2", 20, false, "call 15550000002"),
                    message(ANA, "a1", 10, false, "or 15550000002"),
                ],
                truncated: false,
            })
            .unwrap();
        let found = ok(app.settle_mcp_work(&mut work, CLIENT, false).unwrap());
        let hits = found["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["message"]["text"], "call 15550000002");
        assert_eq!(found["truncated"], true, "a1 is left");
        assert!(!found.to_string().contains("ask @"), "{found}");
    }

    /// Unlinking turns sharing off for the account and forgets its chosen
    /// chats and the log shown: a number linked next shares nothing until
    /// the person allows it, and assistants hear the account is gone.
    #[test]
    fn unlinking_forgets_what_the_account_shared() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = ANA.to_owned();
        app.account_mut().settings.mcp.chats = vec![ana];
        let id = app.account().id.clone();
        app.mcp.log = Some((id.clone(), Vec::new()));
        assert!(matches!(run(&mut app, Call::ListAccounts), Outcome::Ok(_)));
        app.handle_link(LinkStatus::LoggedOut, true);
        assert_eq!(app.account().settings.mcp, McpAccess::default());
        assert!(!app.account().settings.mcp.enabled);
        assert!(app.mcp.log.is_none());
        assert!(!app.mcp.demo_log.contains_key(&id));
        // Linked again, the account still shares nothing.
        app.link = LinkStatus::Connected;
        let accounts = ok(run(&mut app, Call::ListAccounts));
        assert_eq!(accounts["accounts"].as_array().unwrap().len(), 0);
        assert_eq!(
            code(run(&mut app, Call::ListChats(ListChatsArgs::default()))),
            ErrorCode::AccountNotFound
        );
    }

    /// A process that ended before an unlink's settings reached the disk
    /// starts again with the old choice on file. Every new link begins
    /// waiting for a QR or pairing code, and there the choice goes back to
    /// nothing shared, saved so, before another number can link. What the
    /// person turns on while the codes come and go stands.
    #[test]
    fn an_account_waiting_to_link_shares_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        // The settings on file still share every chat.
        let path = app.account().dirs.settings_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::to_string(&app.account().settings).unwrap(),
        )
        .unwrap();
        app.account_mut().settings = crate::settings::AccountSettings::load(&path);
        assert!(app.account().settings.mcp.enabled);
        app.account_mut().settings_dirty = false;
        app.link = LinkStatus::Starting;
        let waiting = |qr: Option<&str>, pair_code: Option<&str>| LinkStatus::Unlinked {
            qr: qr.map(str::to_owned),
            pair_code: pair_code.map(str::to_owned),
            pairing_phone: None,
        };
        app.handle_link(waiting(Some("first"), None), true);
        assert_eq!(app.account().settings.mcp, McpAccess::default());
        assert!(app.account().settings_dirty);
        let index = app.active;
        app.accounts[index].save_settings(&app.files);
        assert!(app.files.flush(std::time::Duration::from_secs(10)));
        assert_eq!(
            crate::settings::AccountSettings::load(&path).mcp,
            McpAccess::default(),
            "saved so"
        );
        app.account_mut().settings.mcp.enabled = true;
        app.handle_link(waiting(Some("second"), None), true);
        app.handle_link(waiting(None, Some("ABCD-EFGH")), true);
        assert!(app.account().settings.mcp.enabled, "the person's choice");
    }

    /// The page shows no row of the access log past the 30 days the archive
    /// keeps, even while nothing logged since has had it read again.
    #[test]
    fn the_log_shown_keeps_to_the_period_kept() {
        let mut server = Server::default();
        let account = AccountId::parse("1").unwrap();
        let now = 10 * crate::archive::mcp_access::ACCESS_KEPT;
        let row = |at| Access {
            at,
            client: CLIENT.into(),
            tool: "list_chats".into(),
            chat: None,
            outcome: "ok".into(),
            items: 1,
        };
        let kept = now - crate::archive::mcp_access::ACCESS_KEPT;
        server.log = Some((account.clone(), vec![row(now), row(kept), row(kept - 1)]));
        let shown: Vec<i64> = server
            .log_shown(&account, now)
            .into_iter()
            .map(|row| row.at)
            .collect();
        assert_eq!(shown, [now, kept]);
        assert!(
            server
                .log_shown(&AccountId::parse("2").unwrap(), now)
                .is_empty(),
            "another account's log is not this one's"
        );
    }

    /// A private reply to a group's message carries that group's quote:
    /// it reaches an assistant only while the group is shared and unlocked,
    /// and otherwise nothing of it does, not its id nor whose it was.
    #[test]
    fn a_quote_from_a_chat_not_shared_stays_out() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let quoting = |source: &str| {
            let mut reply = message(ANA, "r1", 700, false, "about that");
            reply.quoted = Some(crate::model::Quoted {
                chat: Some(source.into()),
                id: "q1".into(),
                sender: ANA.into(),
                sender_name: None,
                summary: "the plan for Sunday".into(),
                labelled: None,
                mentions: Vec::new(),
            });
            reply
        };
        assert!(shown(&mut app, &quoting(GROUP)).quoted.is_some(), "shared");
        assert!(shown(&mut app, &quoting(SECRET)).quoted.is_none(), "locked");
        assert!(
            shown(&mut app, &quoting("120363000000009999@g.us"))
                .quoted
                .is_none(),
            "not filed"
        );
        let ana = ANA.to_owned();
        let access = &mut app.account_mut().settings.mcp;
        access.all_chats = false;
        access.chats = vec![ana];
        let out = shown(&mut app, &quoting(GROUP));
        assert!(out.quoted.is_none(), "not chosen");
        let text = serde_json::to_string(&out).unwrap();
        assert!(!text.contains("Sunday") && !text.contains("q1"), "{text}");
        // A quote of the same chat is that chat's own.
        let mut own = quoting(ANA);
        own.quoted.as_mut().unwrap().chat = None;
        assert!(shown(&mut app, &own).quoted.is_some());
    }

    /// Turning reading off keeps every message from assistants, a search's
    /// hits included: searching counts only while reading is allowed.
    #[test]
    fn searching_without_reading_returns_no_message() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.mcp.read = false;
        assert!(app.account().settings.mcp.search);
        assert_eq!(
            code(run(&mut app, search("hello"))),
            ErrorCode::CapabilityOff
        );
        let accounts = ok(run(&mut app, Call::ListAccounts));
        assert_eq!(accounts["accounts"][0]["capabilities"]["search"], false);
    }

    /// No phone number reaches an assistant: a contact with no name, a group
    /// without a subject, a sender, a quote's author, a mention by number and
    /// the account itself are named without one, the unnamed with a label
    /// that stays the same, and message ids and cursors carry no id of the
    /// app's making. A number someone typed is the message's own text.
    #[test]
    fn no_phone_number_reaches_an_assistant() {
        const NAMELESS: &str = "15550009876@s.whatsapp.net";
        const MENTIONED: &str = "15550005432@s.whatsapp.net";
        const UNNAMED_GROUP: &str = "120363000000000077@g.us";
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut nameless = Chat::new(NAMELESS.into(), String::new());
        nameless.last_activity = 1_200;
        let mut group = Chat::new(UNNAMED_GROUP.into(), String::new());
        group.participants = vec![ME.into(), NAMELESS.into()];
        group.last_activity = 1_100;
        app.chats.push(nameless);
        app.chats.push(group);
        let mut said = message(NAMELESS, "15550009876-timer", 1_150, false, "");
        said.sender = NAMELESS.into();
        said.content = crate::model::Content::text("ask @15550005432 or dial 555 0100".to_owned());
        said.quoted = Some(crate::model::Quoted {
            chat: None,
            id: "q-15550009876".into(),
            sender: MENTIONED.into(),
            sender_name: None,
            summary: "see @15550005432".into(),
            labelled: None,
            mentions: Vec::new(),
        });
        app.conversations
            .insert(NAMELESS.into(), conversation(vec![said]));
        let chat = reference(&mut app, NAMELESS);
        let group = reference(&mut app, UNNAMED_GROUP);

        let chats = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        let detail = ok(run(&mut app, get(&group)));
        let page = ok(run(&mut app, read(&chat, None, Some(1))));
        let accounts = ok(run(&mut app, Call::ListAccounts));
        let everything = [&chats, &detail, &page, &accounts]
            .map(|value| value.to_string())
            .join("\n");
        for number in ["15550009876", "15550005432", "15550000001", "1 555"] {
            assert!(!everything.contains(number), "{number} in {everything}");
        }
        assert!(everything.contains("dial 555 0100"), "typed text stays");
        assert_eq!(accounts["accounts"][0]["name"], "Account 1");
        assert_eq!(detail["name"], "Group", "never its members");
        let label = page["messages"][0]["sender"]["name"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(label.starts_with("Unnamed contact "), "{label}");
        assert_eq!(
            detail["members"][1]["name"],
            label.as_str(),
            "the same label"
        );
        let listed = chats["chats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["chat"] == chat.as_str())
            .unwrap();
        assert_eq!(listed["name"], label.as_str());
        let text = page["messages"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("ask @Unnamed contact "), "{text}");
        assert!(
            page["messages"][0]["id"]
                .as_str()
                .unwrap()
                .starts_with("m_")
        );
        // A name search cannot find a chat by its number.
        let args = ListChatsArgs {
            query: Some("9876".into()),
            ..ListChatsArgs::default()
        };
        let found = ok(run(&mut app, Call::ListChats(args)));
        assert!(found["chats"].as_array().unwrap().is_empty());
    }

    /// A mention the composer completed for someone known by no name holds
    /// their number, which the app wrote, not the person: the draft names
    /// them by their label instead, open in the composer, kept for a closed
    /// chat, kept from an earlier run (with no mentions remembered), and
    /// while a message that mentions them is being edited. A name learned
    /// since names them by it.
    #[test]
    fn a_draft_names_a_completed_mention_without_its_number() {
        use crate::app::ComposerMention;
        const NAMELESS: &str = "15550009876@s.whatsapp.net";
        const PRIVATE: &str = "123456789012345@lid";
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats
            .iter_mut()
            .find(|chat| chat.id == GROUP)
            .unwrap()
            .participants
            .extend([NAMELESS.into(), PRIVATE.into()]);
        let shown = app.display_name(NAMELESS);
        assert!(is_number(&shown), "the window offers the number: {shown}");
        let group = reference(&mut app, GROUP);
        let (label, private) = {
            let refs = app.mcp_refs();
            (
                app.mcp_unnamed(&refs, NAMELESS),
                app.mcp_unnamed(&refs, PRIVATE),
            )
        };
        let typed = format!("ask @{shown} and @~Ana, or dial 555 0100");
        let draft = |app: &mut App| {
            ok(run(app, get(&group)))["draft"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let named = format!("ask @{label} and @~Ana, or dial 555 0100");

        // Open in the composer.
        app.open_chat = Some(GROUP.into());
        app.composer = typed.clone();
        app.composer_mentions.push(ComposerMention {
            id: NAMELESS.into(),
            name: shown.clone(),
        });
        assert_eq!(draft(&mut app), named);

        // A name learned since the mention was completed: the mention still
        // names them, now by that name.
        app.contacts.insert(
            NAMELESS.into(),
            crate::model::Contact {
                id: NAMELESS.into(),
                push_name: Some("Nine".into()),
                ..crate::model::Contact::default()
            },
        );
        assert_eq!(
            draft(&mut app),
            "ask @~Nine and @~Ana, or dial 555 0100".to_owned()
        );
        app.contacts.remove(NAMELESS);

        // Kept for the chat while another is open.
        app.open_chat = Some(ANA.into());
        app.composer.clear();
        let picked = std::mem::take(&mut app.composer_mentions);
        app.drafts.insert(GROUP.into(), typed.clone());
        app.draft_mentions.insert(GROUP.into(), picked);
        assert_eq!(draft(&mut app), named);

        // Kept from an earlier run, which remembers no mentions.
        app.draft_mentions.clear();
        assert_eq!(draft(&mut app), named);

        // Editing a message that mentions them by the protocol's tokens, one
        // of them a privacy id's, which only the message's own mentions name
        // as the person they are.
        let mut sent = message(GROUP, "e1", 800, true, "");
        sent.content = Content::text("ask @15550009876 and @123456789012345");
        sent.mentions = vec![
            crate::model::MentionRef {
                user: "15550009876".into(),
                id: NAMELESS.into(),
            },
            crate::model::MentionRef {
                user: "123456789012345".into(),
                id: PRIVATE.into(),
            },
        ];
        app.conversations
            .insert(GROUP.into(), conversation(vec![sent]));
        app.drafts.clear();
        app.open_chat = Some(GROUP.into());
        app.editing = Some("e1".into());
        app.composer = "ask @15550009876 and @123456789012345".into();
        assert_eq!(draft(&mut app), format!("ask @{label} and @{private}"));

        let detail = ok(run(&mut app, get(&group))).to_string();
        for number in ["9876", "123456789012345"] {
            assert!(!detail.contains(number), "{detail}");
        }
    }

    /// Our own chat's title is our name and "(You)", but a profile name that
    /// is our number is checked before the suffix goes on, and leaves "You".
    #[test]
    fn our_own_chat_named_by_our_number_reads_as_you() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut own = Chat::new(ME.into(), String::new());
        own.last_activity = 950;
        app.chats.push(own);
        let me = reference(&mut app, ME);
        for (profile, title) in [
            ("+1 555-000-0001", "You"),
            ("15550000001", "You"),
            ("~15550000001", "You"),
            ("Mira", "Mira (You)"),
        ] {
            app.me_name = Some(profile.into());
            let detail = ok(run(&mut app, get(&me)));
            assert_eq!(detail["name"], title, "{profile}");
            let listed = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
            let listed = listed.to_string();
            for number in ["0000001", "000-0001"] {
                assert!(!listed.contains(number), "{profile}: {listed}");
            }
        }
    }

    /// A contact card whose name is a number reads as "Contact": as its own
    /// message, as a chat's last message and as a quote's summary.
    #[test]
    fn a_contact_card_named_by_a_number_reads_as_contact() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let card = Content::Contact {
            display_name: "+1 555-000-4321".into(),
            vcard: String::new(),
        };
        let mut sent = message(ANA, "c1", 1_000, false, "");
        sent.content = card.clone();
        assert_eq!(shown(&mut app, &sent).text.as_deref(), Some("Contact"));
        let mut named = sent.clone();
        named.content = Content::Contact {
            display_name: "Ana Maria".into(),
            vcard: String::new(),
        };
        assert_eq!(shown(&mut app, &named).text.as_deref(), Some("Ana Maria"));

        let mut reply = message(ANA, "r1", 1_010, false, "this one");
        reply.quoted = Some(crate::model::Quoted {
            chat: None,
            id: "c1".into(),
            sender: ANA.into(),
            sender_name: None,
            summary: card.summary(),
            labelled: Some(true),
            mentions: Vec::new(),
        });
        assert_eq!(shown(&mut app, &reply).quoted.unwrap().summary, "Contact");

        let chat = app.chats.iter_mut().find(|chat| chat.id == ANA).unwrap();
        chat.last = Some(LastMessage {
            from_me: false,
            sender: ANA.into(),
            sender_name: None,
            summary: card.summary(),
            full: card.full_summary(),
            labelled: card.labelled(),
            status: Delivery::None,
        });
        let ana = reference(&mut app, ANA);
        let listed = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        let row = listed["chats"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["chat"] == ana.as_str())
            .unwrap();
        assert_eq!(row["last_message"]["summary"], "Contact");
        assert!(!listed.to_string().contains("000-4321"), "{listed}");
    }

    /// A name that is a person's id, with its server and perhaps its device,
    /// names nobody, as a number does.
    #[test]
    fn a_name_that_is_a_person_s_id_reads_as_unnamed() {
        for id in [
            "15550004444@s.whatsapp.net",
            "15550004444:12@s.whatsapp.net",
            "~15550004444@s.whatsapp.net",
            "15550004444@c.us",
            "123456789012345@lid",
            "123456789012345@LID",
        ] {
            assert!(is_number(id), "{id}");
        }
        for name in ["Ana", "ana@example.com", "120363000000000001@g.us", "12"] {
            assert!(!is_number(name), "{name}");
        }

        const PRIVATE: &str = "123456789012345@lid";
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut chat = Chat::new(PRIVATE.into(), "15550004444@s.whatsapp.net".into());
        chat.last_activity = 950;
        app.chats.push(chat);
        let mut said = message(ANA, "j1", 1_000, false, "hi");
        said.chat = GROUP.into();
        said.sender = "15550005555@s.whatsapp.net".into();
        said.sender_name = Some("15550005555@s.whatsapp.net".into());
        let sender = shown(&mut app, &said).sender.name;
        assert!(sender.starts_with("Unnamed contact "), "{sender}");
        let listed = ok(run(&mut app, Call::ListChats(ListChatsArgs::default())));
        assert!(!listed.to_string().contains("0004444"), "{listed}");
    }

    #[test]
    fn a_search_spans_every_shared_account() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let dirs = AppDirs::under(root.path());
        let mut second = Account::detached(
            &dirs,
            AccountId::parse("2").unwrap(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap()
        .0;
        second.link = LinkStatus::Connected;
        second.chats = vec![Chat::new(GROUP.into(), "Work".into())].into();
        second.conversations.insert(
            GROUP.into(),
            conversation(vec![message(GROUP, "w1", 450, false, "hello from work")]),
        );
        second.settings.mcp = McpAccess {
            enabled: true,
            all_chats: true,
            ..McpAccess::default()
        };
        app.accounts.push(second);
        assert_eq!(
            code(run(&mut app, Call::ListChats(ListChatsArgs::default()))),
            ErrorCode::AccountRequired
        );
        let hits = ok(run(&mut app, search("hello")));
        let order: Vec<(&str, &str)> = hits["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| {
                (
                    hit["account"].as_str().unwrap(),
                    hit["message"]["id"].as_str().unwrap(),
                )
            })
            .collect();
        // Each account's references are its own, even for the same chat.
        let refs = app.mcp_refs();
        let expected: Vec<(&str, String)> = [
            ("1", ANA, "m5"),
            ("2", GROUP, "w1"),
            ("1", ANA, "m4"),
            ("1", ANA, "m3"),
            ("1", ANA, "m2"),
            ("1", ANA, "m1"),
        ]
        .into_iter()
        .map(|(account, chat, id)| (account, refs.message(account, chat, id)))
        .collect();
        let order: Vec<(&str, String)> = order
            .into_iter()
            .map(|(account, id)| (account, id.to_owned()))
            .collect();
        assert_eq!(order, expected);
        assert_eq!(hits["hits"][1]["chat_name"], "Work");
        // Each account logged its own part.
        let second = AccountId::parse("2").unwrap();
        let logged = &app.mcp.demo_log[&second][0];
        assert_eq!((logged.tool.as_str(), logged.items), ("search_messages", 1));
    }

    #[test]
    fn the_log_names_the_call_never_its_content() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        ok(run(&mut app, read(&ana, None, Some(3))));
        code(run(&mut app, read("c_aaaaaaaaaaaaaaaaaaaa", None, None)));
        let id = app.account().id.clone();
        let log = &app.mcp.demo_log[&id];
        assert_eq!(log[0].outcome, "not_found");
        assert_eq!(log[0].chat, None);
        assert_eq!(
            (
                log[1].tool.as_str(),
                log[1].chat.as_deref(),
                log[1].outcome.as_str(),
                log[1].items
            ),
            ("read_messages", Some(ANA), "ok", 3)
        );
        assert!(log.iter().all(|row| row.client == CLIENT));
        // The page reads it back, and empties it.
        app.apply_mcp(McpAction::RefreshLog);
        app.poll_mcp_log();
        assert_eq!(app.mcp.log.as_ref().map(|(_, rows)| rows.len()), Some(2));
        app.apply_mcp(McpAction::ClearLog);
        app.poll_mcp_log();
        assert_eq!(app.mcp.log.as_ref().map(|(_, rows)| rows.len()), Some(0));
    }

    #[test]
    fn a_new_token_is_shown_once_and_revoking_forgets_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.apply_mcp(McpAction::NewToken);
        let token = app.mcp.fresh_token.as_ref().unwrap().0.clone();
        assert!(token.starts_with(policy::TOKEN_PREFIX));
        let verifier = app.settings.mcp_token_hash.clone().unwrap();
        assert!(policy::token_matches(&verifier, &token));
        assert!(!format!("{:?}", app.mcp.fresh_token).contains(&token));
        assert!(app.settings.mcp_ref_key.is_some());
        app.page = Page::Settings;
        app.serve_mcp(&egui::Context::default());
        assert!(app.mcp.fresh_token.is_none(), "leaving the page forgets it");
        assert!(app.mcp.channel.is_some(), "a token opens the channel");
        app.apply_mcp(McpAction::RevokeToken);
        assert_eq!(app.settings.mcp_token_hash, None);
        assert!(app.mcp.channel.is_none());
    }

    /// The time `list_chats` takes for its first page of 25 among 5,000
    /// chats, with none, 100, 1,000 or all 5,000 of them chosen one by one,
    /// and with every chat shared. Prints the median and the 95th
    /// percentile.
    #[test]
    #[ignore = "performance measurement, run by hand"]
    fn bench_list_chats_by_choice() {
        const CHATS: usize = 5_000;
        const WARMUP: usize = 5;
        const SAMPLES: usize = 41;
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats = (0..CHATS)
            .map(|n| {
                let mut chat =
                    Chat::new(format!("4915{n:08}@s.whatsapp.net"), format!("Sample {n}"));
                chat.last_activity = (CHATS - n) as i64;
                chat
            })
            .collect();
        let refs = app.mcp_refs();
        let args = ListChatsArgs {
            limit: Some(25),
            ..ListChatsArgs::default()
        };
        for chosen in [Some(0), Some(100), Some(1_000), Some(CHATS), None] {
            let ids: Vec<String> = app
                .chats
                .iter()
                .take(chosen.unwrap_or(0))
                .map(|chat| chat.id.clone())
                .collect();
            let access = &mut app.account_mut().settings.mcp;
            access.all_chats = chosen.is_none();
            access.chats = ids;
            let mut times = Vec::with_capacity(SAMPLES);
            for sample in 0..WARMUP + SAMPLES {
                let started = Instant::now();
                std::hint::black_box(app.mcp_chats(&refs, &args, 25, true));
                if sample >= WARMUP {
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            times.sort_by(f64::total_cmp);
            let label = chosen.map_or("all".to_owned(), |n| n.to_string());
            println!(
                "BENCH\tlist_chats\tchats={CHATS}\tchosen={label}\tn={SAMPLES}\tmedian_ms={:.3}\tp95_ms={:.3}",
                times[SAMPLES / 2],
                times[(SAMPLES * 95 / 100).min(SAMPLES - 1)],
            );
        }
    }

    /// `list_chats` as it was before it looked chosen chats up in a set and
    /// took references only for the page: every covered chat's reference,
    /// a full sort, then the page. [`mcp_chats_match_the_full_sort`]
    /// compares the two.
    fn list_by_full_sort(
        app: &App,
        refs: &ChatRefs,
        args: &ListChatsArgs,
        limit: usize,
    ) -> (serde_json::Value, u32) {
        let access = &app.account().settings.mcp;
        let account = &app.account().id.0;
        let needle = crate::util::search_key(args.query.as_deref().unwrap_or("").trim());
        let mut chats: Vec<(&Chat, String)> = app
            .chats
            .iter()
            .filter(|chat| access.covers(chat))
            .filter(|chat| args.include_archived || !chat.archived)
            .filter(|chat| !args.unread_only || chat.looks_unread())
            .filter(|chat| {
                needle.is_empty() || app.name_matches(&app.mcp_chat_title(refs, chat), &needle)
            })
            .map(|chat| (chat, refs.of(account, &chat.id)))
            .collect();
        chats.sort_by(|(a, a_ref), (b, b_ref)| {
            b.pinned.cmp(&a.pinned).then_with(|| {
                if a.pinned && b.pinned {
                    b.pinned_at.cmp(&a.pinned_at)
                } else {
                    b.last_activity.cmp(&a.last_activity)
                }
                .then_with(|| a_ref.cmp(b_ref))
            })
        });
        let offset = args.offset.unwrap_or(0) as usize;
        let more = chats.len() > offset.saturating_add(limit);
        let now = crate::util::now();
        let read = access.allows(Capability::Read);
        let page: Vec<ChatOut> = chats
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(chat, reference)| ChatOut {
                chat: reference,
                name: app.mcp_chat_title(refs, chat),
                kind: kind_of(chat),
                unread: chat.unread,
                marked_unread: chat.marked_unread,
                last_activity: (chat.last_activity > 0).then(|| stamp(chat.last_activity)),
                archived: chat.archived,
                pinned: chat.pinned,
                muted: chat.muted(now),
                has_draft: app.has_draft(&chat.id),
                last_message: chat
                    .last
                    .as_ref()
                    .filter(|_| read)
                    .map(|last| app.mcp_last(refs, chat, last)),
            })
            .collect();
        let items = u32::try_from(page.len()).unwrap_or(u32::MAX);
        let out = ChatsOut {
            chats: page,
            next_offset: more.then(|| u32::try_from(offset + limit).unwrap_or(u32::MAX)),
        };
        (serde_json::to_value(out).expect("chats serialize"), items)
    }

    /// Every page `list_chats` hands out, ids, order and `next_offset`
    /// alike, is the one the full sort gave: for chats chosen one by one in
    /// several ways and for every chat shared, with ties of activity and of
    /// pinning (which only the reference breaks), pinned, archived, unread,
    /// locked chats and a community's parent, filtered and not, at every
    /// offset and page size. Taking a chat out of the choice takes it out of
    /// the very next answer.
    #[test]
    fn mcp_chats_match_the_full_sort() {
        const CHATS: usize = 48;
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats = (0..CHATS)
            .map(|n| {
                let mut chat = Chat::new(
                    format!("4917{n:08}@s.whatsapp.net"),
                    if n % 3 == 0 {
                        format!("Tied {n}")
                    } else {
                        format!("Sample {n}")
                    },
                );
                // Few distinct times, so most chats tie with others.
                chat.last_activity = [0, 100, 100, 250, 900][n % 5];
                chat.pinned = n % 11 == 2 || n % 11 == 5;
                chat.pinned_at = [7, 7, 9][n % 3];
                chat.archived = n % 7 == 3;
                chat.unread = u32::from(n % 4 == 1);
                chat.locked = n == 13;
                chat.is_parent_group = n == 21;
                chat
            })
            .collect();
        let refs = app.mcp_refs();
        let ids: Vec<String> = app.chats.iter().map(|chat| chat.id.clone()).collect();
        let selections: Vec<Option<Vec<String>>> = vec![
            Some(Vec::new()),
            Some(ids.iter().step_by(3).cloned().collect()),
            Some(ids.iter().rev().step_by(2).cloned().collect()),
            Some(ids.iter().skip(5).take(30).cloned().collect()),
            Some(ids.clone()),
            None,
        ];
        let mut compared = 0;
        for selection in selections {
            let access = &mut app.account_mut().settings.mcp;
            access.all_chats = selection.is_none();
            access.chats = selection.unwrap_or_default();
            for (query, unread_only, include_archived) in [
                (None, false, true),
                (None, true, true),
                (None, false, false),
                (Some("tied"), false, true),
            ] {
                for limit in [1, 2, 3, 7, 25, 200] {
                    for offset in (0..=CHATS as u32 + 2).step_by(limit.min(5)) {
                        let args = ListChatsArgs {
                            query: query.map(str::to_owned),
                            unread_only,
                            include_archived,
                            offset: Some(offset),
                            ..ListChatsArgs::default()
                        };
                        assert_eq!(
                            app.mcp_chats(&refs, &args, limit, true),
                            list_by_full_sort(&app, &refs, &args, limit),
                            "query={query:?} unread_only={unread_only} \
                             include_archived={include_archived} limit={limit} offset={offset}"
                        );
                        compared += 1;
                    }
                }
            }
        }
        assert!(compared > 1_000, "{compared}");

        // Revoking a chat holds from the next answer on.
        let access = &mut app.account_mut().settings.mcp;
        access.all_chats = false;
        access.chats = ids[..4].to_vec();
        let listed = |app: &mut App| -> Vec<String> {
            let chats = ok(run(app, Call::ListChats(ListChatsArgs::default())));
            chats["chats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|chat| chat["chat"].as_str().unwrap().to_owned())
                .collect()
        };
        let account = app.account().id.0.clone();
        let gone = refs.of(&account, &ids[2]);
        assert!(listed(&mut app).contains(&gone));
        app.apply_mcp(McpAction::Choose {
            chat: ids[2].clone(),
            chosen: false,
        });
        let after = listed(&mut app);
        assert!(!after.contains(&gone), "{after:?}");
        assert_eq!(after.len(), 3);
    }

    /// One account answering nothing while another never answered is no
    /// proof that nothing matches: the hits found go out, saying the search
    /// is incomplete, so an assistant does not take a silent account for
    /// an empty one.
    #[test]
    fn a_search_one_account_missed_says_it_is_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let _commands = add_second_account(&mut app, root.path());
        let asked = |app: &App, index: usize, answer: Answered| Searched {
            account: app.accounts[index].id.clone(),
            unlinks: app.accounts[index].unlinks,
            waiting: mpsc::channel().1,
            chats: vec![ANA.into()],
            answer: Some(answer),
        };
        let searched = vec![
            asked(
                &app,
                0,
                Answered::Archive(McpAnswer::Hits {
                    messages: vec![],
                    truncated: false,
                }),
            ),
            asked(&app, 1, Answered::Archive(McpAnswer::TimedOut)),
        ];
        let out = ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched));
        assert_eq!(out["hits"], serde_json::json!([]));
        assert_eq!(out["truncated"], false, "nothing was left out by the limit");
        assert_eq!(out["incomplete"], true, "an account did not answer: {out}");
    }

    /// Every account searched, as `mcp_hits` receives them.
    fn searched_with(app: &App, answers: Vec<Answered>) -> Vec<Searched> {
        answers
            .into_iter()
            .enumerate()
            .map(|(index, answer)| Searched {
                account: app.accounts[index].id.clone(),
                unlinks: app.accounts[index].unlinks,
                waiting: mpsc::channel().1,
                chats: vec![ANA.into(), GROUP.into()],
                answer: Some(answer),
            })
            .collect()
    }

    fn found(messages: Vec<Message>) -> Answered {
        Answered::Archive(McpAnswer::Hits {
            messages,
            truncated: false,
        })
    }

    /// `incomplete` is there in every answer, and says only that part of
    /// what is still shared went unsearched: an empty answer from every
    /// account is complete, and so are hits cut by the limit, which
    /// `truncated` tells.
    #[test]
    fn a_search_says_whether_it_covered_everything_shared() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let _commands = add_second_account(&mut app, root.path());
        let searched = searched_with(&app, vec![found(vec![]), found(vec![])]);
        assert_eq!(
            ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched)),
            serde_json::json!({"hits": [], "truncated": false, "incomplete": false}),
            "nothing found anywhere, and nothing missed"
        );
        let searched = searched_with(
            &app,
            vec![
                found(vec![message(ANA, "a1", 20, false, "a fixture here")]),
                found(vec![message(GROUP, "g1", 10, false, "a fixture there")]),
            ],
        );
        let out = ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched));
        assert_eq!(out["hits"].as_array().unwrap().len(), 2);
        assert_eq!(out["truncated"], false);
        assert_eq!(out["incomplete"], false);
        // Five hits for a limit of one: cut by the limit, yet complete.
        let out = ok(run(
            &mut app,
            Call::SearchMessages(SearchMessagesArgs {
                account: Some("1".into()),
                query: "hello".into(),
                chat: None,
                from: None,
                until: None,
                limit: Some(1),
            }),
        ));
        assert_eq!(out["hits"].as_array().unwrap().len(), 1);
        assert_eq!(out["truncated"], true);
        assert_eq!(out["incomplete"], false);
    }

    /// An account that did not answer in full, however it failed, leaves
    /// the other's hits in the answer and makes it incomplete; with no
    /// account answering, the call fails, `not_ready` first.
    #[test]
    fn an_account_that_fails_leaves_the_others_hits_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let _commands = add_second_account(&mut app, root.path());
        for failed in [
            Answered::TimedOut,
            Answered::Archive(McpAnswer::TimedOut),
            Answered::Archive(McpAnswer::NotReady),
            Answered::Archive(McpAnswer::Failed),
        ] {
            let searched = searched_with(
                &app,
                vec![
                    found(vec![message(ANA, "a1", 20, false, "a fixture here")]),
                    failed,
                ],
            );
            let out = ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched));
            let hits = out["hits"].as_array().unwrap();
            assert_eq!(hits.len(), 1, "{out}");
            assert_eq!(hits[0]["account"], "1");
            assert_eq!(out["truncated"], false);
            assert_eq!(out["incomplete"], true, "{out}");
        }
        let searched = searched_with(
            &app,
            vec![Answered::Archive(McpAnswer::Failed), Answered::TimedOut],
        );
        assert_eq!(
            code(app.mcp_hits(CLIENT, 25, "fixture", None, searched)),
            ErrorCode::Timeout
        );
        let searched = searched_with(
            &app,
            vec![Answered::Archive(McpAnswer::NotReady), Answered::TimedOut],
        );
        assert_eq!(
            code(app.mcp_hits(CLIENT, 25, "fixture", None, searched)),
            ErrorCode::NotReady
        );
        // An account no longer linked, but still shared, is part of the
        // scope left unsearched.
        app.accounts[1].link = LinkStatus::LoggedOut;
        app.accounts[1].chats.clear();
        let searched = searched_with(
            &app,
            vec![
                found(vec![message(ANA, "a1", 20, false, "a fixture here")]),
                found(vec![]),
            ],
        );
        let out = ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched));
        assert_eq!(out["incomplete"], true, "{out}");
    }

    /// An account that stopped sharing its chats, or searching, while the
    /// search waited leaves its scope without a trace: its hits stay out,
    /// and the answer is not incomplete for it, whether it answered or not.
    /// With nothing answered, the failure told is that of an account still
    /// searched.
    #[test]
    fn an_account_taken_back_meanwhile_leaves_no_trace() {
        let take_backs: [fn(&mut App); 4] = [
            |app| app.accounts[1].settings.mcp.enabled = false,
            |app| app.accounts[1].settings.mcp.search = false,
            |app| app.accounts[1].settings.mcp.read = false,
            |app| app.accounts[1].unlinks += 1,
        ];
        for (case, take_back) in take_backs.into_iter().enumerate() {
            for timed_out in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let mut app = app(root.path());
                let _commands = add_second_account(&mut app, root.path());
                let theirs = if timed_out {
                    Answered::TimedOut
                } else {
                    found(vec![message(GROUP, "g1", 30, false, "a fixture there")])
                };
                let searched = searched_with(
                    &app,
                    vec![
                        found(vec![message(ANA, "a1", 20, false, "a fixture here")]),
                        theirs,
                    ],
                );
                take_back(&mut app);
                let out = ok(app.mcp_hits(CLIENT, 25, "fixture", None, searched));
                let hits = out["hits"].as_array().unwrap();
                assert_eq!(hits.len(), 1, "{case}: {out}");
                assert_eq!(hits[0]["account"], "1", "{case}: {out}");
                assert_eq!(out["truncated"], false, "{case}: {out}");
                assert_eq!(out["incomplete"], false, "{case}: {out}");
            }
        }
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let _commands = add_second_account(&mut app, root.path());
        let searched = searched_with(&app, vec![Answered::TimedOut, found(vec![])]);
        app.accounts[1].settings.mcp.enabled = false;
        assert_eq!(
            code(app.mcp_hits(CLIENT, 25, "fixture", None, searched)),
            ErrorCode::Timeout
        );
    }

    /// A draft no worker takes is never stored, so it is neither shown nor
    /// claimed: kept in the chat, it would vanish at the next start, or be
    /// stored later without its mark.
    #[test]
    fn a_draft_no_worker_takes_is_neither_written_nor_claimed() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let (backend, receiver) = crate::backend::Backend::recording();
        app.backend = backend;
        drop(receiver);
        let outcome = run(&mut app, draft(&ana, "Fixture", false));
        assert_eq!(code(outcome), ErrorCode::DraftNotSaved);
        assert!(!app.drafts.contains_key(ANA), "the chat stays as it was");
        assert!(!app.assistant_drafts.contains_key(ANA));
    }

    /// The active account's commands, from now on, go to the receiver
    /// returned: a worker the test answers for.
    fn recorded(app: &mut App) -> tokio::sync::mpsc::UnboundedReceiver<Command> {
        let (backend, commands) = crate::backend::Backend::recording();
        app.account_mut().backend = backend;
        commands
    }

    /// The reply each draft among `commands` waits for, and the rest.
    fn draft_replies(commands: Vec<Command>) -> (Vec<mpsc::Sender<DraftStored>>, Vec<Command>) {
        let mut replies = Vec::new();
        let mut rest = Vec::new();
        for command in commands {
            match command {
                Command::AssistantDraft {
                    reply: Some(reply), ..
                } => replies.push(reply),
                other => rest.push(other),
            }
        }
        (replies, rest)
    }

    /// The outcomes logged among `commands`.
    fn logged(commands: &[Command]) -> Vec<&str> {
        commands
            .iter()
            .filter_map(|command| match command {
                Command::McpLogAccess { access, .. } => Some(access.outcome.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Starts a draft that waits for its worker.
    fn waiting_draft(app: &mut App, ctx: &egui::Context, call: Call) -> Work {
        match app.answer_mcp(ctx, CLIENT, call) {
            Step::Wait(work) => work,
            Step::Done(outcome) => panic!("answered before the worker: {outcome:?}"),
        }
    }

    /// `write_draft` is answered once the worker says the archive holds the
    /// text with its mark, and not before; the draft is in the chat from
    /// the start, and the call is logged once answered.
    #[test]
    fn a_draft_is_answered_once_the_archive_holds_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let mut commands = recorded(&mut app);
        let ctx = egui::Context::default();
        app.open_chat = Some(ANA.into());
        app.composer = "Hi".into();
        let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", true));
        assert_eq!(app.composer, "See you at 8", "in the chat at once");
        assert!(app.assistant_text_untouched(ANA));
        assert!(app.settle_mcp_work(&mut work, CLIENT, false).is_none());
        let (mut replies, rest) = draft_replies(commands_of(&mut commands));
        assert_eq!(replies.len(), 1);
        assert!(logged(&rest).is_empty(), "not logged before it is answered");
        replies.remove(0).send(DraftStored::Stored).unwrap();
        assert_eq!(
            ok(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
            serde_json::json!({"replaced": true, "shown_in_composer": true})
        );
        assert_eq!(logged(&commands_of(&mut commands)), ["ok"]);
        assert_eq!(app.composer, "See you at 8");
    }

    /// Taking back a refused draft takes back its own notice only: another
    /// draft's from the same client reads the same, and its draft stays.
    #[test]
    fn a_draft_taken_back_takes_back_only_its_own_notice() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let mut commands = recorded(&mut app);
        let ctx = egui::Context::default();
        app.open_chat = Some(ANA.into());
        let notices = |app: &App| {
            app.toasts
                .iter()
                .filter(|toast| toast.message.starts_with("Draft written by"))
                .count()
        };
        let mut first = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", true));
        let (replies, _) = draft_replies(commands_of(&mut commands));
        replies[0].send(DraftStored::Stored).unwrap();
        app.settle_mcp_work(&mut first, CLIENT, false).unwrap();
        let mut second = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 9", true));
        assert_eq!(notices(&app), 2);
        let (replies, _) = draft_replies(commands_of(&mut commands));
        replies[0].send(DraftStored::Failed).unwrap();
        assert_eq!(
            code(app.settle_mcp_work(&mut second, CLIENT, false).unwrap()),
            ErrorCode::DraftNotSaved
        );
        assert_eq!(app.composer, "See you at 8", "the first draft stays");
        assert_eq!(notices(&app), 1, "and so does its notice");
    }

    /// A draft the archive refused is taken back while the chat holds it as
    /// written: what was there comes back, in the composer or among the
    /// drafts, with an earlier assistant's mark, and goes to the archive
    /// again. The assistant hears `draft_not_saved`.
    #[test]
    fn a_draft_the_archive_refuses_is_taken_back() {
        for case in ["open", "closed", "closed, an assistant's before"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            match case {
                "open" => {
                    app.open_chat = Some(ANA.into());
                    app.composer = "Hi".into();
                }
                "closed" => {}
                _ => {
                    app.drafts.insert(ANA.into(), "Earlier".into());
                    app.assistant_drafts.insert(ANA.into(), "Earlier".into());
                }
            }
            let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", true));
            let notice = |app: &App| {
                app.toasts
                    .iter()
                    .any(|toast| toast.message.starts_with("Draft written by"))
            };
            assert_eq!(notice(&app), case == "open", "{case}: its notice");
            let (replies, _) = draft_replies(commands_of(&mut commands));
            replies[0].send(DraftStored::Failed).unwrap();
            assert_eq!(
                code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
                ErrorCode::DraftNotSaved,
                "{case}"
            );
            assert!(!notice(&app), "{case}: no notice of a draft taken back");
            let commands = commands_of(&mut commands);
            assert_eq!(logged(&commands), ["draft_not_saved"], "{case}");
            match case {
                "open" => {
                    assert_eq!(app.composer, "Hi");
                    assert!(!app.assistant_drafts.contains_key(ANA));
                    assert!(commands.iter().any(|command| matches!(
                        command,
                        Command::SaveDraft { chat, text, .. } if chat == ANA && text == "Hi"
                    )));
                }
                "closed" => {
                    assert!(!app.drafts.contains_key(ANA));
                    assert!(!app.assistant_drafts.contains_key(ANA));
                    assert!(commands.iter().any(|command| matches!(
                        command,
                        Command::SaveDraft { chat, text, .. } if chat == ANA && text.is_empty()
                    )));
                }
                _ => {
                    assert_eq!(app.drafts.get(ANA).map(String::as_str), Some("Earlier"));
                    assert_eq!(
                        app.assistant_drafts.get(ANA).map(String::as_str),
                        Some("Earlier"),
                        "with its mark"
                    );
                    assert!(commands.iter().any(|command| matches!(
                        command,
                        Command::AssistantDraft { chat, text, reply: None, .. }
                            if chat == ANA && text == "Earlier"
                    )));
                }
            }
        }
    }

    /// What the person did to the draft before the archive refused it is
    /// theirs: text they edited, or a composer they clicked, stays.
    #[test]
    fn a_draft_the_person_touched_stays_when_the_archive_refuses_it() {
        for case in ["edited", "clicked", "typed back"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            app.open_chat = Some(ANA.into());
            let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", false));
            match case {
                "edited" => app.composer = "See you at 8, I hope".into(),
                "clicked" => {
                    app.apply(crate::model::Action::ReviewAssistantDraft(ANA.into()), &ctx);
                }
                // Typed into, then back to what the assistant wrote: the
                // text reads the same, but the person has worked on it.
                _ => app.apply(
                    crate::model::Action::Composing {
                        chat: ANA.into(),
                        composing: true,
                    },
                    &ctx,
                ),
            }
            let (replies, _) = draft_replies(commands_of(&mut commands));
            replies[0].send(DraftStored::Failed).unwrap();
            assert_eq!(
                code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
                ErrorCode::DraftNotSaved
            );
            let kept = if case == "edited" {
                "See you at 8, I hope"
            } else {
                "See you at 8"
            };
            assert_eq!(app.composer, kept, "{case}");
            let commands = commands_of(&mut commands);
            assert!(
                !commands
                    .iter()
                    .any(|command| matches!(command, Command::SaveDraft { .. })),
                "{case}: {commands:?}"
            );
        }
    }

    /// A worker that does not say in time, or goes without saying, leaves
    /// the draft where it is, as the archive may hold it, and the assistant
    /// hears that nobody knows: never a success, never a second write.
    #[test]
    fn a_draft_not_confirmed_in_time_stays_and_says_so() {
        for case in ["late", "gone"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", false));
            let late = case == "late";
            let (replies, _) = draft_replies(commands_of(&mut commands));
            if !late {
                drop(replies);
            }
            assert_eq!(
                code(app.settle_mcp_work(&mut work, CLIENT, late).unwrap()),
                ErrorCode::DraftOutcomeUnknown,
                "{case}"
            );
            assert_eq!(
                app.drafts.get(ANA).map(String::as_str),
                Some("See you at 8"),
                "{case}"
            );
            assert!(app.assistant_drafts.contains_key(ANA), "{case}");
            let commands = commands_of(&mut commands);
            assert_eq!(logged(&commands), ["draft_outcome_unknown"], "{case}");
            assert!(
                !commands.iter().any(|command| matches!(
                    command,
                    Command::AssistantDraft { .. } | Command::SaveDraft { .. }
                )),
                "{case}: {commands:?}"
            );
        }
    }

    /// Switching accounts while the worker has not answered parks the draft
    /// among the account's drafts: the answer still goes to the account it
    /// was written in, a refusal takes it back there, and the account now
    /// on screen is left alone.
    #[test]
    fn a_draft_follows_its_account_through_a_switch() {
        for stored in [DraftStored::Stored, DraftStored::Failed] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let mut commands = recorded(&mut app);
            let _second = add_second_account(&mut app, root.path());
            let ctx = egui::Context::default();
            app.open_chat(ANA.into());
            app.composer = "Hi".into();
            let call = draft_in(&mut app, "1", ANA, "See you at 8", true);
            let mut work = waiting_draft(&mut app, &ctx, call);
            app.switch_account(&AccountId::parse("2").unwrap());
            app.composer = "typed in the second".into();
            assert_eq!(
                app.accounts[0].drafts.get(ANA).map(String::as_str),
                Some("See you at 8"),
                "parked among its drafts"
            );
            let (replies, _) = draft_replies(commands_of(&mut commands));
            replies[0].send(stored).unwrap();
            let outcome = app.settle_mcp_work(&mut work, CLIENT, false).unwrap();
            let first = &app.accounts[0];
            if stored == DraftStored::Stored {
                assert_eq!(ok(outcome)["shown_in_composer"], true);
                assert_eq!(
                    first.drafts.get(ANA).map(String::as_str),
                    Some("See you at 8")
                );
            } else {
                assert_eq!(code(outcome), ErrorCode::DraftNotSaved);
                assert_eq!(first.drafts.get(ANA).map(String::as_str), Some("Hi"));
                assert!(!first.assistant_drafts.contains_key(ANA));
                assert!(commands_of(&mut commands).iter().any(|command| matches!(
                    command,
                    Command::SaveDraft { chat, text, .. } if chat == ANA && text == "Hi"
                )));
            }
            assert_eq!(
                app.composer, "typed in the second",
                "the second is left alone"
            );
            assert!(app.accounts[1].drafts.is_empty());
        }
    }

    /// Unlinking while the worker has not answered ends the call as any
    /// call its link outlived: `account_not_found`, nothing logged, and the
    /// next link's chat untouched. So does a worker that dropped the draft
    /// because it had already logged out.
    #[test]
    fn a_draft_whose_link_ended_meanwhile_is_not_claimed() {
        for stored in [
            DraftStored::Stored,
            DraftStored::Failed,
            DraftStored::OtherLink,
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", false));
            let (replies, _) = draft_replies(commands_of(&mut commands));
            if stored != DraftStored::OtherLink {
                app.handle_link(LinkStatus::LoggedOut, true);
                assert!(app.drafts.is_empty());
                // The next link files a draft of its own in the same chat.
                app.drafts.insert(ANA.into(), "See you at 8".into());
            }
            commands_of(&mut commands);
            replies[0].send(stored).unwrap();
            assert_eq!(
                code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
                ErrorCode::AccountNotFound,
                "{stored:?}"
            );
            let commands = commands_of(&mut commands);
            assert!(logged(&commands).is_empty(), "{stored:?}: {commands:?}");
            if stored != DraftStored::OtherLink {
                assert_eq!(
                    app.drafts.get(ANA).map(String::as_str),
                    Some("See you at 8"),
                    "{stored:?}: the next link's draft stays"
                );
                assert!(commands.is_empty(), "{stored:?}: {commands:?}");
            }
        }
    }

    /// A draft is seen through after its client left, or its token went:
    /// one the archive refuses is still taken back, with nobody to answer,
    /// while a read is dropped as before.
    #[test]
    fn a_draft_is_taken_back_with_nobody_left_to_answer() {
        for case in ["client left", "token revoked"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            let left = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", false));
            let search = match app.answer_mcp(&ctx, CLIENT, search("hello")) {
                Step::Wait(work) => work,
                Step::Done(outcome) => panic!("answered {outcome:?}"),
            };
            for work in [work, search] {
                app.mcp.pending.push(Pending {
                    connection: 1,
                    caller: Caller::for_tests(std::sync::Arc::clone(&left)),
                    unheard: false,
                    id: 1,
                    client: CLIENT.into(),
                    deadline: Instant::now() + ARCHIVE_WAIT,
                    work,
                });
            }
            if case == "client left" {
                left.store(true, std::sync::atomic::Ordering::Relaxed);
            } else {
                app.stop_mcp();
                assert_eq!(app.mcp.pending.len(), 1, "only the draft is kept");
            }
            let (replies, _) = draft_replies(commands_of(&mut commands));
            replies[0].send(DraftStored::Failed).unwrap();
            app.finish_mcp_calls(Instant::now());
            assert!(app.mcp.pending.is_empty(), "{case}");
            assert!(!app.drafts.contains_key(ANA), "{case}: taken back");
        }
    }

    /// Quitting sees a draft still waiting for its worker through: one the
    /// archive refuses is taken back before the worker stops, and one never
    /// answered holds quitting up only for a moment.
    #[test]
    fn quitting_takes_back_a_draft_the_archive_refuses() {
        for case in ["refused", "unanswered"] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            app.drafts.insert(ANA.into(), "Mine".into());
            let work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", true));
            keep_waiting(&mut app, work);
            let (replies, _) = draft_replies(commands_of(&mut commands));
            if case == "refused" {
                replies[0].send(DraftStored::Failed).unwrap();
            }
            app.stop_mcp();
            let started = Instant::now();
            app.settle_mcp_drafts();
            assert!(started.elapsed() < QUIT_DRAFT_WAIT + Duration::from_secs(2));
            if case == "refused" {
                assert!(app.mcp.pending.is_empty());
                assert_eq!(app.drafts.get(ANA).map(String::as_str), Some("Mine"));
                assert!(commands_of(&mut commands).iter().any(|command| matches!(
                    command,
                    Command::SaveDraft { chat, text, .. } if chat == ANA && text == "Mine"
                )));
            } else {
                assert!(started.elapsed() >= QUIT_DRAFT_WAIT, "it waited");
                assert_eq!(
                    app.drafts.get(ANA).map(String::as_str),
                    Some("See you at 8"),
                    "not known to be refused, it stays"
                );
            }
        }
    }

    /// `list_accounts` counts only the unread chats an assistant can see,
    /// as `list_chats` with `unread_only` lists them: archived ones too,
    /// never a chat left unshared, whose number would tell of it.
    #[test]
    fn an_account_s_unread_chats_are_those_an_assistant_sees() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.chats[1].unread = 1;
        app.chats[1].archived = true;
        app.chats[2].unread = 4;
        for n in 4..=5 {
            let mut unshared = Chat::new(format!("1555000000{n}@s.whatsapp.net"), "Other".into());
            unshared.unread = 3;
            app.chats.push(unshared);
        }
        let access = &mut app.account_mut().settings.mcp;
        access.all_chats = false;
        access.chats = vec![ANA.into(), GROUP.into(), SECRET.into()];
        let accounts = ok(run(&mut app, Call::ListAccounts));
        let unread = ok(run(
            &mut app,
            Call::ListChats(ListChatsArgs {
                unread_only: true,
                ..ListChatsArgs::default()
            }),
        ));
        assert_eq!(unread["chats"].as_array().unwrap().len(), 2, "{unread}");
        assert_eq!(accounts["accounts"][0]["unread_chats"], 2, "{accounts}");
    }

    /// Keeps `work` waiting as `take_mcp_call` does, for a connection that
    /// stays open.
    fn keep_waiting(app: &mut App, work: Work) {
        app.mcp.pending.push(Pending {
            connection: 1,
            caller: Caller::for_tests(std::sync::Arc::default()),
            unheard: false,
            id: 1,
            client: CLIENT.into(),
            deadline: Instant::now() + ARCHIVE_WAIT,
            work,
        });
    }

    /// A chat takes one assistant's draft at a time: a second one while the
    /// first is still being saved is turned away, since taking the first
    /// back would take the second's text, or bring the first back over a
    /// draft the archive holds. Another chat takes one meanwhile.
    #[test]
    fn a_chat_takes_one_draft_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let group = reference(&mut app, GROUP);
        let mut commands = recorded(&mut app);
        let ctx = egui::Context::default();
        app.open_chat = Some(ANA.into());
        app.composer = "Mine".into();
        let work = waiting_draft(&mut app, &ctx, draft(&ana, "First", true));
        keep_waiting(&mut app, work);
        match app.answer_mcp(&ctx, CLIENT, draft(&ana, "Second", true)) {
            Step::Done(outcome) => assert_eq!(code(outcome), ErrorCode::ComposerBusy),
            Step::Wait(_) => panic!("a second draft was written meanwhile"),
        }
        assert_eq!(app.composer, "First");
        assert!(matches!(
            app.answer_mcp(&ctx, CLIENT, draft(&group, "Elsewhere", false)),
            Step::Wait(_)
        ));
        let (replies, _) = draft_replies(commands_of(&mut commands));
        assert_eq!(replies.len(), 2, "the first and the other chat's");
        replies[0].send(DraftStored::Failed).unwrap();
        app.finish_mcp_calls(Instant::now());
        assert_eq!(app.composer, "Mine", "the person's text came back");
        assert!(matches!(
            app.answer_mcp(&ctx, CLIENT, draft(&ana, "Second", true)),
            Step::Wait(_)
        ));
    }

    /// Quitting stores the open chat's text, but never an assistant's the
    /// person left untouched: `Command::AssistantDraft` stores that with its
    /// mark, and one the archive refuses leaves the chat's draft as it was.
    #[test]
    fn quitting_never_stores_an_assistant_s_text_as_the_person_s() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let mut commands = recorded(&mut app);
        let ctx = egui::Context::default();
        app.open_chat = Some(ANA.into());
        app.composer = "Mine".into();
        let _work = waiting_draft(&mut app, &ctx, draft(&ana, "Assistant's", true));
        commands_of(&mut commands);
        app.flush_open_drafts();
        assert!(
            !commands_of(&mut commands)
                .iter()
                .any(|command| matches!(command, Command::SaveDraft { .. })),
            "nothing stored over the person's draft"
        );
        app.composer = "Assistant's, edited".into();
        app.flush_open_drafts();
        assert!(commands_of(&mut commands).iter().any(|command| matches!(
            command,
            Command::SaveDraft { chat, text, .. } if chat == ANA && text == "Assistant's, edited"
        )));
    }

    /// A message being edited holds its own text in the composer, so a
    /// refused draft that reads the same is not taken back over it.
    #[test]
    fn a_refused_draft_never_takes_back_a_message_being_edited() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let mut commands = recorded(&mut app);
        let ctx = egui::Context::default();
        app.open_chat = Some(ANA.into());
        app.composer = "Mine".into();
        let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "hello 2", true));
        app.editing = Some("m2".into());
        let (replies, _) = draft_replies(commands_of(&mut commands));
        replies[0].send(DraftStored::Failed).unwrap();
        assert_eq!(
            code(app.settle_mcp_work(&mut work, CLIENT, false).unwrap()),
            ErrorCode::DraftNotSaved
        );
        assert_eq!(app.composer, "hello 2", "the message's text stays");
        assert_eq!(app.editing.as_deref(), Some("m2"));
    }

    /// A link's text the composer held is not a draft: a refused draft
    /// written over it brings it back while the chat is open, and once the
    /// chat was left, brings back the draft the chat had stored behind it,
    /// which leaving had stored the assistant's text over.
    #[test]
    fn a_refused_draft_over_a_link_s_text_brings_back_the_chat_s_draft() {
        for left in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut app = app(root.path());
            let ana = reference(&mut app, ANA);
            let mut commands = recorded(&mut app);
            let ctx = egui::Context::default();
            app.open_chat = Some(ANA.into());
            app.drafts.insert(ANA.into(), "Mine".into());
            app.composer = "From the link".into();
            app.prefilled = Some((ANA.into(), "From the link".into()));
            let mut work = waiting_draft(&mut app, &ctx, draft(&ana, "Assistant's", true));
            if left {
                app.open_chat(GROUP.into());
            }
            let (replies, _) = draft_replies(commands_of(&mut commands));
            replies[0].send(DraftStored::Failed).unwrap();
            app.settle_mcp_work(&mut work, CLIENT, false).unwrap();
            let stored: Vec<String> = commands_of(&mut commands)
                .into_iter()
                .filter_map(|command| match command {
                    Command::SaveDraft { chat, text, .. } if chat == ANA => Some(text),
                    _ => None,
                })
                .collect();
            assert_eq!(app.drafts.get(ANA).map(String::as_str), Some("Mine"));
            assert!(!app.assistant_drafts.contains_key(ANA));
            if left {
                assert_eq!(stored, ["Mine"], "the chat's draft goes back");
            } else {
                assert_eq!(app.composer, "From the link");
                assert_eq!(
                    app.prefilled,
                    Some((ANA.into(), "From the link".into())),
                    "still a link's text"
                );
                assert!(stored.is_empty(), "the archive still holds the draft");
            }
        }
    }

    /// An account sharing its chats but not linked yet is searched as not
    /// ready, never left out: the answer says it is incomplete rather than
    /// that nothing matches, and its archive is not asked.
    #[test]
    fn a_search_while_an_account_starts_says_it_is_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let mut second = add_second_account(&mut app, root.path());
        app.accounts[1].link = LinkStatus::Starting;
        app.accounts[1].chats.clear();
        let out = ok(run(&mut app, search("absent from every chat")));
        assert_eq!(out["hits"], serde_json::json!([]));
        assert_eq!(out["incomplete"], true, "{out}");
        assert!(
            !commands_of(&mut second)
                .iter()
                .any(|command| matches!(command, Command::McpQuery { .. })),
            "the account starting was not asked"
        );
        app.accounts[1].link = LinkStatus::Connected;
        app.accounts[1].settings.mcp.search = false;
        let out = ok(run(&mut app, search("absent from every chat")));
        assert_eq!(out["incomplete"], false, "one that does not search is out");
    }

    /// An account in no pane parked its composer's text among its drafts
    /// when it left: `get_chat` and `list_chats` read it there, as
    /// `write_draft` does, and never the composer it left empty.
    #[test]
    fn an_account_in_no_pane_shows_its_parked_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let _second = add_second_account(&mut app, root.path());
        let account = &mut app.accounts[1];
        account.open_chat = Some(ANA.into());
        account.drafts.insert(ANA.into(), "Parked draft".into());
        assert!(app.beside.is_none() && !app.on_screen(1), "in no pane");
        let refs = app.mcp_refs();
        let detail = ok(run(
            &mut app,
            Call::GetChat(GetChatArgs {
                account: Some("2".into()),
                chat: refs.of("2", ANA),
            }),
        ));
        assert_eq!(detail["draft"], "Parked draft", "{detail}");
        let listed = ok(run(
            &mut app,
            Call::ListChats(ListChatsArgs {
                account: Some("2".into()),
                query: Some("Ana".into()),
                unread_only: false,
                include_archived: false,
                offset: None,
                limit: None,
            }),
        ));
        assert_eq!(listed["chats"][0]["has_draft"], true, "{listed}");
    }

    /// A call waiting for an archive that never answers still gives up by
    /// its deadline with the window open, when nothing else asks for a
    /// frame: serving asks for one then, not only a hidden tick.
    #[test]
    fn a_waiting_call_asks_for_a_frame_by_its_deadline() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ana = reference(&mut app, ANA);
        let _commands = recorded(&mut app);
        let ctx = egui::Context::default();
        let delay = |app: &mut App, ctx: &egui::Context| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| app.serve_mcp(ui.ctx()));
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT].repaint_delay
        };
        // The first frames ask for more by themselves.
        for _ in 0..3 {
            delay(&mut app, &ctx);
        }
        assert_eq!(delay(&mut app, &ctx), Duration::MAX, "nothing waits");
        let work = waiting_draft(&mut app, &ctx, draft(&ana, "See you at 8", false));
        keep_waiting(&mut app, work);
        let asked = delay(&mut app, &ctx);
        assert!(
            asked <= ARCHIVE_WAIT && asked > ARCHIVE_WAIT - Duration::from_secs(5),
            "{asked:?}"
        );
    }
}
