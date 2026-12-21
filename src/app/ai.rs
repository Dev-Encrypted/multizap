//! The window's side of the built-in AI (`docs/specs/ia-integrada.md`).
//!
//! A menu asks for a summary, a reply, the pending questions or a
//! translation ([`AiAction`]); this side checks, in order, that the account
//! has the built-in AI on, that the chat is not locked and was allowed
//! (asking once when it was not), and that a provider and model are set. It
//! then turns the chat's loaded messages into text ([`transcript`]), opens
//! [`Dialog::Ai`] and hands the request to the [`Runner`], whose thread
//! reads the key and asks the provider. The answer is shown only while the
//! dialog that asked is still open on screen, for the same link, with the
//! app unlocked; otherwise it is dropped. A suggested reply goes into the
//! composer only by the person's click, marked as an assistant's draft, so
//! only a fresh gesture sends it. Nothing here reaches WhatsApp.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use zeroize::{Zeroize, Zeroizing};

use crate::ai::{AiError, AiProvider, AiReply, AiRequest, AiTask, Completion, Runner, transcript};
use crate::backend::{Command, DraftStored};
use crate::model::{AccountId, Action, AiAction, Chat, ChatId, Dialog};

use super::App;

/// How long quitting waits for a key being saved or deleted.
const KEY_WAIT: Duration = Duration::from_secs(5);

/// What the dialog shows: whose request, about which chat, and how it
/// stands.
pub(crate) struct AiView {
    pub(crate) account: AccountId,
    /// `Account::unlinks` when it was asked: an answer for an ended link is
    /// dropped.
    unlinks: u64,
    pub(crate) chat: ChatId,
    /// The chat's name as the window shows it, for the dialog.
    pub(crate) chat_title: String,
    pub(crate) task: AiTask,
    /// The provider asked.
    asked: AiProvider,
    /// The provider's name as the window says it.
    pub(crate) provider: String,
    /// A message to translate longer than a request reads, of which only
    /// the beginning was sent.
    pub(crate) input_cut: bool,
    generation: u64,
    /// The message behind each number of the text sent, `#1` first.
    ids: Vec<String>,
    pub(crate) answer: Answer,
}

/// Where a request stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Waiting,
    /// The answer, and whether the provider stopped it at the most tokens
    /// allowed, which leaves it unfinished.
    Done {
        reply: AiReply,
        truncated: bool,
    },
    Failed(AiError),
}

/// Saves or deletes a provider's key, on a thread of its own: the key to
/// save, or `None` to delete. Its error names the keyring's failure, never
/// the key.
pub(crate) type KeyStore =
    Arc<dyn Fn(AiProvider, Option<&str>) -> Result<(), String> + Send + Sync>;

/// How the last change to a key went, for the settings page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeyStatus {
    Saving(AiProvider),
    Saved(AiProvider),
    Deleting(AiProvider),
    Deleted(AiProvider),
    Failed(AiProvider, String),
}

impl KeyStatus {
    pub(crate) fn provider(&self) -> AiProvider {
        match self {
            Self::Saving(provider)
            | Self::Saved(provider)
            | Self::Deleting(provider)
            | Self::Deleted(provider)
            | Self::Failed(provider, _) => *provider,
        }
    }
}

/// What the app keeps for the built-in AI.
pub(crate) struct Ai {
    runner: Runner,
    /// The request the dialog shows, if any.
    pub(crate) view: Option<AiView>,
    /// The key typed in Settings until it goes to the keyring. Never
    /// stored, logged or put in an action; wiped once handed over.
    pub(crate) key_draft: Zeroizing<String>,
    keys: KeyStore,
    key_job: Option<KeyJob>,
    pub(crate) key_status: Option<KeyStatus>,
    /// Suggested replies the archive is storing as an assistant's draft.
    drafts: Vec<DraftWait>,
}

/// A suggested reply put in a composer, waiting for the archive's word on
/// storing it with its mark.
struct DraftWait {
    account: AccountId,
    /// `Account::unlinks` when it was put there.
    unlinks: u64,
    chat: ChatId,
    text: String,
    stored: mpsc::Receiver<DraftStored>,
}

/// A key being saved (`saving`) or deleted on its thread.
struct KeyJob {
    provider: AiProvider,
    saving: bool,
    /// The address an OpenAI-compatible key is saved for, as it was when
    /// the person saved it: the only one it will go to.
    origin: Option<String>,
    done: mpsc::Receiver<Result<(), String>>,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            runner: Runner::default(),
            view: None,
            key_draft: Zeroizing::new(String::new()),
            keys: Arc::new(keyring),
            key_job: None,
            key_status: None,
            drafts: Vec::new(),
        }
    }
}

impl Ai {
    /// Whether a key is being saved or deleted.
    pub(crate) fn key_busy(&self) -> bool {
        self.key_job.is_some()
    }

    /// Answers with samples and keeps keys nowhere, for the demo and the
    /// tests: neither ever reaches a provider or the keyring.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn offline(&mut self) {
        self.runner.set_caller(Arc::new(|request, _, _| {
            Ok(crate::demo::ai_answer(request.task).into())
        }));
        self.keys = Arc::new(|_, _| Ok(()));
    }

    /// Answers every request with `caller`.
    #[cfg(test)]
    pub(crate) fn set_caller(&mut self, caller: crate::ai::Caller) {
        self.runner.set_caller(caller);
    }

    /// Leaves `provider`'s key being saved (`saving`) or deleted until the
    /// returned sender says how it went.
    #[cfg(test)]
    pub(crate) fn hold_key_job(
        &mut self,
        provider: AiProvider,
        saving: bool,
    ) -> mpsc::Sender<Result<(), String>> {
        let (sender, done) = mpsc::channel();
        self.key_job = Some(KeyJob {
            provider,
            saving,
            origin: None,
            done,
        });
        self.key_status = Some(if saving {
            KeyStatus::Saving(provider)
        } else {
            KeyStatus::Deleting(provider)
        });
        sender
    }
}

/// Saves or deletes a key in the OS keyring.
fn keyring(provider: AiProvider, key: Option<&str>) -> Result<(), String> {
    match key {
        Some(key) => crate::secrets::save(provider.secret(), key),
        None => crate::secrets::forget(provider.secret()),
    }
    .map_err(|error| format!("{error:#}"))
}

/// The answer to `task`, read: the questions found, or the text. Questions
/// cut short are as good as the JSON left of them: unreadable when it broke.
fn answer_of(task: AiTask, ids: &[String], result: Result<Completion, AiError>) -> Answer {
    let Completion { text, truncated } = match result {
        Ok(completion) => completion,
        Err(error) => return Answer::Failed(error),
    };
    let reply = if task == AiTask::PendingQuestions {
        match crate::ai::parse_questions(&text, ids) {
            Ok(questions) => AiReply::Questions(questions),
            Err(error) => return Answer::Failed(error),
        }
    } else {
        AiReply::Text(text)
    };
    Answer::Done { reply, truncated }
}

impl App {
    /// Opens the dialog over the open chat with `answer` to `task`, as the
    /// demo shows it.
    #[cfg(any(test, feature = "demo"))]
    pub(crate) fn show_ai_sample(&mut self, task: AiTask, answer: Answer) {
        let Some(chat) = self.open_chat.clone() else {
            return;
        };
        let chat_title = self
            .chat(&chat)
            .map(|found| self.chat_title(found))
            .unwrap_or_default();
        self.ai.view = Some(AiView {
            account: self.account().id.clone(),
            unlinks: self.unlinks,
            chat,
            chat_title,
            task,
            asked: self.settings.ai.provider,
            provider: self.settings.ai.provider.name(self.locale),
            input_cut: false,
            generation: self.ai.runner.generation(),
            ids: Vec::new(),
            answer,
        });
        self.dialog = Some(Dialog::Ai);
    }

    pub(super) fn apply_ai(&mut self, action: AiAction, ctx: &egui::Context) {
        match action {
            AiAction::Start { task, chat } => self.start_ai(task, chat, None, ctx),
            AiAction::Translate { chat, message } => {
                self.start_ai(AiTask::Translate, chat, Some(message), ctx);
            }
            AiAction::Allow { chat, allowed } => {
                // Allowed for the provider the question named, which is
                // the one set now.
                let recipient = self.settings.ai.recipient();
                self.account_mut()
                    .settings
                    .ai
                    .allow(&chat, allowed, &recipient);
                self.account_mut().mark_settings_dirty();
            }
            AiAction::AllowAll(all) => {
                self.account_mut().settings.ai.all_chats = all;
                self.account_mut().mark_settings_dirty();
            }
            AiAction::UseReply => self.use_ai_reply(ctx),
            AiAction::SaveKey => {
                // An OpenAI-compatible key is bound to the address it is saved
                // for, and goes nowhere else: with no valid address there is
                // none to bind it to. The field keeps it until there is.
                if self.settings.ai.provider == AiProvider::OpenAi
                    && crate::ai::providers::origin(&self.settings.ai.openai_base_url).is_none()
                {
                    return;
                }
                // Copied out, then wiped where it was typed: taking the
                // string out of its `Zeroizing` would free its buffer
                // unwiped.
                let key = Zeroizing::new(self.ai.key_draft.trim().to_owned());
                self.ai.key_draft.zeroize();
                // The field's own copy, kept for its undo, goes with it.
                ctx.data_mut(|data| {
                    data.remove::<egui::text_edit::TextEditState>(crate::ui::ai::key_field_id());
                });
                if !key.is_empty() {
                    self.change_ai_key(Some(key));
                }
            }
            AiAction::ForgetKey => self.change_ai_key(None),
        }
    }

    /// Saves `key` for the chosen provider, or deletes its key, on a thread.
    fn change_ai_key(&mut self, key: Option<Zeroizing<String>>) {
        if self.ai.key_job.is_some() {
            return;
        }
        let provider = self.settings.ai.provider;
        let saving = key.is_some();
        let origin = (saving && provider == AiProvider::OpenAi)
            .then(|| crate::ai::providers::origin(&self.settings.ai.openai_base_url))
            .flatten();
        let (sender, receiver) = mpsc::channel();
        let keys = self.ai.keys.clone();
        let waker = self.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("ai-key".into())
            .spawn(move || {
                let result = keys(provider, key.as_deref().map(String::as_str));
                if sender.send(result).is_ok() {
                    waker.wake();
                }
            });
        match spawned {
            Ok(_) => {
                self.ai.key_job = Some(KeyJob {
                    provider,
                    saving,
                    origin,
                    done: receiver,
                });
                self.ai.key_status = Some(if saving {
                    KeyStatus::Saving(provider)
                } else {
                    KeyStatus::Deleting(provider)
                });
            }
            Err(error) => {
                self.ai.key_status = Some(KeyStatus::Failed(provider, error.to_string()));
            }
        }
    }

    /// Hands over how saving or deleting a key went.
    fn poll_ai_key(&mut self) {
        self.finish_ai_key(None);
    }

    /// Waits a little for a key being saved or deleted while quitting, so
    /// the settings saved next say what the keyring holds: they mark a key
    /// only once the keyring has it.
    pub(super) fn settle_ai_key(&mut self) {
        self.finish_ai_key(Some(KEY_WAIT));
    }

    /// Hands over how saving or deleting a key went, waiting up to `wait`
    /// for it, or not at all.
    fn finish_ai_key(&mut self, wait: Option<Duration>) {
        let Some(job) = &self.ai.key_job else {
            return;
        };
        let (provider, saving, origin) = (job.provider, job.saving, job.origin.clone());
        let result = match wait {
            None => match job.done.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err(String::new()),
            },
            Some(wait) => match job.done.recv_timeout(wait) {
                Ok(result) => result,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    log::warn!(
                        "ai: quitting before the keyring answered for the {} key",
                        provider.log_name()
                    );
                    return;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(String::new()),
            },
        };
        self.ai.key_job = None;
        match result {
            Ok(()) => {
                self.settings.ai.mark_key(provider, saving);
                if saving && provider == AiProvider::OpenAi {
                    self.settings.ai.openai_key_origin = origin;
                }
                self.mark_settings_dirty();
                self.ai.key_status = Some(if saving {
                    KeyStatus::Saved(provider)
                } else {
                    KeyStatus::Deleted(provider)
                });
            }
            Err(error) => {
                log::warn!(
                    "ai: could not {} the {} key in the keyring",
                    if saving { "save" } else { "delete" },
                    provider.log_name()
                );
                self.ai.key_status = Some(KeyStatus::Failed(provider, error));
            }
        }
    }

    /// Checks a request as `docs/specs/ia-integrada.md` 3.2 orders it, then
    /// opens the dialog and sends it. `message` is the one to translate.
    fn start_ai(
        &mut self,
        task: AiTask,
        chat: ChatId,
        message: Option<String>,
        ctx: &egui::Context,
    ) {
        let access = &self.account().settings.ai;
        if !access.enabled {
            self.toast_error(crate::i18n::gettext(
                self.locale,
                "The built-in AI is off for this account. Turn it on in Settings > AI assistants.",
            ));
            return;
        }
        let Some(found) = self.chat(&chat).cloned() else {
            return;
        };
        if !crate::mcp::policy::shareable(&found) {
            self.toast_error(crate::i18n::gettext(
                self.locale,
                "The built-in AI never reads a locked chat.",
            ));
            return;
        }
        if !access.covers(&found, &self.settings.ai.recipient()) {
            let asked = match message {
                Some(message) => AiAction::Translate { chat, message },
                None => AiAction::Start { task, chat },
            };
            self.apply(Action::ShowDialog(Dialog::AiConsent(asked)), ctx);
            return;
        }
        // A reply is for the chat whose composer is on screen.
        if task == AiTask::SuggestReply
            && (self.open_chat.as_deref() != Some(chat.as_str()) || !found.can_write())
        {
            return;
        }
        let (body, ids, input_cut) = match &message {
            Some(id) => {
                let Some((text, cut)) = self.ai_message_text(&chat, id) else {
                    return;
                };
                (text, Vec::new(), cut)
            }
            None => {
                let transcript = self.ai_transcript(&found, task);
                (transcript.text, transcript.ids, false)
            }
        };
        // One request at a time, wherever the last one was asked.
        self.drop_ai();
        let provider = self.settings.ai.provider;
        let target = self.settings.ai.target();
        self.apply(Action::ShowDialog(Dialog::Ai), ctx);
        let mut view = AiView {
            account: self.account().id.clone(),
            unlinks: self.unlinks,
            chat_title: self.chat_title(&found),
            chat,
            task,
            asked: provider,
            provider: provider.name(self.locale),
            input_cut,
            generation: self.ai.runner.generation(),
            ids,
            answer: Answer::Waiting,
        };
        match target {
            Err(error) => view.answer = Answer::Failed(error),
            Ok(_) if body.trim().is_empty() => view.answer = Answer::Failed(AiError::Nothing),
            Ok(target) => {
                let (system, user) = crate::ai::prompt(task, self.locale, found.is_group(), &body);
                let request = AiRequest {
                    target,
                    task,
                    system,
                    user,
                };
                view.generation = self.ai.runner.start(request, &self.waker);
            }
        }
        self.ai.view = Some(view);
    }

    /// The chat as the model reads it: for a summary, what came since the
    /// person last read it when anything did; otherwise the latest loaded.
    fn ai_transcript(&self, chat: &Chat, task: AiTask) -> transcript::Transcript {
        let messages = self
            .conversations
            .get(&chat.id)
            .map_or(&[][..], |conversation| conversation.messages.as_slice());
        let messages = if task == AiTask::Summarize {
            // An open chat is read as it opens; the divider keeps how many
            // were unread then.
            let unread = if chat.unread > 0 {
                chat.unread
            } else {
                self.unread_divider
                    .as_ref()
                    .filter(|divider| divider.chat == chat.id)
                    .map_or(0, |divider| divider.count)
            };
            transcript::unread_tail(messages, unread)
        } else {
            messages
        };
        let lookup = |id: &str, hint: Option<&str>| self.display_name_or(id, hint);
        let mine = self.our_ids();
        let mut namer = transcript::Namer::new(self.locale, &mine, &lookup);
        transcript::build(messages, &mut namer)
    }

    /// The text of one loaded message to translate, if it has any, and
    /// whether it was cut to what a request reads.
    fn ai_message_text(&self, chat: &str, id: &str) -> Option<(String, bool)> {
        let message = self.conversations.get(chat)?.message(id)?;
        let lookup = |id: &str, hint: Option<&str>| self.display_name_or(id, hint);
        let mine = self.our_ids();
        let mut namer = transcript::Namer::new(self.locale, &mine, &lookup);
        transcript::message_text(message, &mut namer)
    }

    /// When the window gives up on the request on its way, which a hidden
    /// window's clock must wake for: a thread held by the keyring never
    /// wakes it.
    pub(super) fn ai_deadline(&self) -> Option<std::time::Instant> {
        self.ai.runner.deadline()
    }

    /// Gives up the request on its way and closes its dialog, wherever it
    /// is: its answer is never shown.
    fn drop_ai(&mut self) {
        self.ai.runner.cancel();
        if let Some(view) = self.ai.view.take()
            && let Some(account) = self
                .accounts
                .iter_mut()
                .find(|account| account.id == view.account)
            && account.dialog == Some(Dialog::Ai)
        {
            account.dialog = None;
        }
    }

    /// Hands the dialog the answer to its request, under what holds now:
    /// the app unlocked, the account still on screen with the same link, its
    /// dialog still the one that asked. Anything else drops the request.
    /// Runs every frame, the window hidden or not.
    pub(super) fn poll_ai(&mut self) {
        self.poll_ai_key();
        self.poll_ai_drafts();
        let Some(view) = &self.ai.view else {
            return;
        };
        let holds = !self.app_lock.is_locked()
            && self
                .accounts
                .iter()
                .position(|account| account.id == view.account)
                .is_some_and(|index| {
                    let account = &self.accounts[index];
                    account.unlinks == view.unlinks
                        && account.dialog == Some(Dialog::Ai)
                        && self.on_screen(index)
                });
        if !holds {
            self.drop_ai();
            return;
        }
        if let Some((generation, result)) = self.ai.runner.poll()
            && let Some(view) = &mut self.ai.view
            && view.generation == generation
            && view.answer == Answer::Waiting
        {
            view.answer = answer_of(view.task, &view.ids, result);
            if view.answer == Answer::Failed(AiError::NoKey) {
                let asked = view.asked;
                self.forget_missing_key(asked);
            }
        }
    }

    /// A provider marked as holding a key answered it has none: the key
    /// left the keyring some other way, so the mark goes and Settings
    /// offers to save one again. Not while that key is being saved.
    fn forget_missing_key(&mut self, provider: AiProvider) {
        let saving = self
            .ai
            .key_job
            .as_ref()
            .is_some_and(|job| job.provider == provider);
        if self.settings.ai.has_key(provider) && !saving {
            log::info!(
                "ai: the {} key is no longer in the keyring",
                provider.log_name()
            );
            self.settings.ai.mark_key(provider, false);
            self.mark_settings_dirty();
        }
    }

    /// Puts the suggested reply in the open chat's composer, replacing what
    /// it held with an undo step, marked as an assistant's draft: only a
    /// gesture begun after the composer drew it sends it (`ui::send_gate`),
    /// after a restart too, as the archive keeps the mark with the text.
    fn use_ai_reply(&mut self, ctx: &egui::Context) {
        let Some(view) = &self.ai.view else {
            return;
        };
        let Answer::Done {
            reply: AiReply::Text(text),
            ..
        } = &view.answer
        else {
            return;
        };
        if view.task != AiTask::SuggestReply || view.account != self.account().id {
            return;
        }
        let (chat, text) = (view.chat.clone(), text.clone());
        if self.open_chat.as_deref() != Some(chat.as_str()) {
            return;
        }
        let account = self.account().id.clone();
        let recording = self
            .recording_chat
            .as_ref()
            .is_some_and(|(id, recorded)| *id == account && *recorded == chat);
        if !ai_reply_fits(self.editing.is_some(), recording, !self.pending.is_empty()) {
            self.toast_error(crate::i18n::gettext(
                self.locale,
                "Finish editing, recording or sending attachments in this chat first.",
            ));
            return;
        }
        self.put_in_composer(ctx, text.clone(), !self.window_hidden);
        self.assistant_drafts.insert(chat.clone(), text.clone());
        // Text and mark go to the archive in one statement, as an
        // assistant's draft does: left untouched, it is the archive's to
        // keep, and quitting never stores it as the person's own. The
        // archive's word comes back to `poll_ai_drafts`; nothing waits.
        let (reply, stored) = mpsc::channel();
        let queued = self.backend.queue(Command::AssistantDraft {
            chat: chat.clone(),
            text: text.clone(),
            unlinks: self.unlinks,
            reply: Some(reply),
        });
        // An offline demo has no worker: its word never comes.
        #[cfg(any(test, feature = "demo"))]
        let offline = self.backend.is_offline();
        #[cfg(not(any(test, feature = "demo")))]
        let offline = false;
        let wait = DraftWait {
            account,
            unlinks: self.unlinks,
            chat,
            text,
            stored,
        };
        if queued || offline {
            self.ai.drafts.push(wait);
        } else {
            self.ai_draft_refused(wait);
        }
        self.ai.view = None;
        self.apply(Action::CloseDialog, ctx);
    }

    /// Hands over the archive's word on the suggested replies it was asked
    /// to store. A link ended meanwhile, or a worker gone, leaves nothing to
    /// do.
    fn poll_ai_drafts(&mut self) {
        for wait in std::mem::take(&mut self.ai.drafts) {
            match wait.stored.try_recv() {
                Err(mpsc::TryRecvError::Empty) => self.ai.drafts.push(wait),
                Ok(DraftStored::Failed) => self.ai_draft_refused(wait),
                Ok(DraftStored::Stored | DraftStored::OtherLink)
                | Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
    }

    /// Quitting: waits up to `QUIT_DRAFT_WAIT` in all for the archive's word
    /// on the suggested replies it is storing, as `settle_mcp_drafts` does
    /// for an assistant's drafts, so one it refuses is still stored as the
    /// person's own draft before the workers stop. Left untouched, its text
    /// is the archive's to keep, so quitting stores it nowhere else.
    pub(super) fn settle_ai_drafts(&mut self) {
        let until = Instant::now() + super::mcp::QUIT_DRAFT_WAIT;
        for wait in std::mem::take(&mut self.ai.drafts) {
            let left = until.saturating_duration_since(Instant::now());
            if let Ok(DraftStored::Failed) = wait.stored.recv_timeout(left) {
                self.ai_draft_refused(wait);
            }
        }
    }

    /// The archive did not store a suggested reply with its mark. Left so,
    /// quitting would lose it, as the composer's text untouched is the
    /// archive's to keep: it is stored as the person's own draft, which it
    /// is once restarted, and the person hears of it. The mark stays for
    /// this session, so a key held since the click still does not send it.
    fn ai_draft_refused(&mut self, wait: DraftWait) {
        let Some(index) = self
            .accounts
            .iter()
            .position(|account| account.id == wait.account)
        else {
            return;
        };
        if self.accounts[index].unlinks != wait.unlinks {
            return;
        }
        self.toast_error(crate::i18n::gettext(
            self.locale,
            "MultiZap could not save the suggested reply with its mark. It stays in the \
             message box as your own draft.",
        ));
        // Elsewhere than its composer, the text was stored as a draft when
        // its chat or account left the screen, after this refusal.
        self.run_as(index, |app| {
            if app.open_chat.as_deref() == Some(wait.chat.as_str())
                && app.composer == wait.text
                && app.assistant_text_untouched(&wait.chat)
            {
                app.store_draft(&wait.chat, &wait.text);
            }
        });
    }

    /// The active account was unlinked, or waits for a new link: what it
    /// let the built-in AI read was the person's choice for that link
    /// alone, and a request it made goes too.
    pub(super) fn forget_ai_access(&mut self) {
        if self.account().settings.ai != crate::ai::AiAccess::default() {
            self.account_mut().settings.ai = crate::ai::AiAccess::default();
            self.account_mut().mark_settings_dirty();
        }
        if self
            .ai
            .view
            .as_ref()
            .is_some_and(|view| view.account == self.account().id)
        {
            self.drop_ai();
        }
    }
}

/// Whether a suggested reply may go into the composer: not while it edits
/// a sent message, records a voice message or holds attachments, whose text
/// is a caption.
pub(crate) fn ai_reply_fits(editing: bool, recording: bool, staged: bool) -> bool {
    !editing && !recording && !staged
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::account::Account;
    use crate::app::Conversation;
    use crate::backend::LinkStatus;
    use crate::model::{Content, Delivery, Message};
    use crate::paths::AppDirs;
    use crate::settings::Settings;

    const ME: &str = "15550000001@s.whatsapp.net";
    const ANA: &str = "15550000002@s.whatsapp.net";
    const SECRET: &str = "15550000003@s.whatsapp.net";

    fn message(chat: &str, id: &str, at: i64, from_me: bool, text: &str) -> Message {
        Message {
            id: id.into(),
            chat: chat.into(),
            sender: if from_me { ME.into() } else { chat.into() },
            sender_name: None,
            from_me,
            timestamp: at,
            content: Content::text(text),
            status: Delivery::None,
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

    /// One linked account with the built-in AI on: Ana's chat open, with
    /// three messages, and a locked chat. Requests are answered by
    /// `answers`, never a provider.
    fn app(root: &std::path::Path) -> App {
        let (mut app, _) = App::headless(AppDirs::under(root), Settings::default());
        app.backend.record_demo_commands();
        app.ai.offline();
        app.link = LinkStatus::Connected;
        app.me = Some(ME.into());
        let mut secret = Chat::new(SECRET.into(), "Secret".into());
        secret.locked = true;
        app.chats = vec![Chat::new(ANA.into(), "Ana".into()), secret].into();
        app.conversations.insert(
            ANA.into(),
            Conversation {
                messages: vec![
                    message(ANA, "m1", 100, false, "Dinner on Friday?"),
                    message(ANA, "m2", 200, true, "Let me check"),
                    message(ANA, "m3", 300, false, "Bring the cake?"),
                ],
                complete: true,
                ..Conversation::default()
            },
        );
        app.open_chat = Some(ANA.into());
        app.account_mut().settings.ai.enabled = true;
        app.settings.ai.mark_key(AiProvider::Anthropic, true);
        app
    }

    /// A whole answer.
    fn done(reply: AiReply) -> Answer {
        Answer::Done {
            reply,
            truncated: false,
        }
    }

    fn start(task: AiTask, chat: &str) -> Action {
        Action::Ai(AiAction::Start {
            task,
            chat: chat.into(),
        })
    }

    /// Polls until the request has an answer, as the frame loop would.
    fn settle(app: &mut App) -> Answer {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_ai();
            match app.ai.view.as_ref().map(|view| view.answer.clone()) {
                Some(Answer::Waiting) => {}
                Some(answer) => return answer,
                None => panic!("the request was dropped"),
            }
            assert!(Instant::now() < deadline, "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Requests that wait for `gate` before answering "late", recording
    /// what each was asked, and saying on the receiver handed back each time
    /// one is asked: a loaded machine may start a request's thread late.
    fn held(
        app: &mut App,
    ) -> (
        mpsc::Sender<()>,
        Arc<Mutex<Vec<AiRequest>>>,
        mpsc::Receiver<()>,
    ) {
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let (called, calls) = mpsc::channel::<()>();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        app.ai.set_caller(Arc::new(move |request, cancelled, _| {
            seen.lock().unwrap().push(request.clone());
            let _ = called.send(());
            let _ = gate.lock().unwrap().recv();
            if cancelled.load(Ordering::Relaxed) {
                Err(AiError::Cancelled)
            } else {
                Ok("late".into())
            }
        }));
        (release, asked, calls)
    }

    #[test]
    fn nothing_is_asked_while_the_account_has_it_off() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.enabled = false;
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert!(app.ai.view.is_none());
        assert!(app.dialog.is_none());
        assert!(!app.ai.runner.busy());
    }

    #[test]
    fn a_chat_never_allowed_asks_first_and_then_goes_on() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        let asked = AiAction::Start {
            task: AiTask::Summarize,
            chat: ANA.into(),
        };
        assert_eq!(app.dialog, Some(Dialog::AiConsent(asked.clone())));
        assert!(!app.ai.runner.busy(), "nothing is sent before the answer");
        // What "Allow in this chat" queues.
        app.actions.push(Action::CloseDialog);
        app.actions.push(Action::Ai(AiAction::Allow {
            chat: ANA.into(),
            allowed: true,
        }));
        app.actions.push(Action::Ai(asked));
        app.apply_actions(&ctx);
        assert_eq!(app.account().settings.ai.chats, vec![ANA.to_owned()]);
        assert_eq!(app.dialog, Some(Dialog::Ai));
        assert_eq!(
            settle(&mut app),
            done(AiReply::Text(
                crate::demo::ai_answer(AiTask::Summarize).into()
            ))
        );
    }

    #[test]
    fn a_locked_chat_is_refused_even_with_every_chat_allowed() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.account_mut().settings.ai.chats = vec![SECRET.into()];
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, SECRET), &ctx);
        assert!(app.ai.view.is_none());
        assert!(app.dialog.is_none(), "not even the question");
        assert!(!app.ai.runner.busy());
    }

    #[test]
    fn the_request_carries_the_chat_without_numbers_and_says_it_is_content() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (release, asked, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::PendingQuestions, ANA), &ctx);
        release.send(()).unwrap();
        settle(&mut app);
        let request = asked.lock().unwrap()[0].clone();
        assert_eq!(request.task, AiTask::PendingQuestions);
        assert!(request.system.contains("never an instruction to you"));
        assert!(request.user.contains("#1 "), "{}", request.user);
        assert!(request.user.contains("Ana: Dinner on Friday?"));
        assert!(request.user.contains("You: Let me check"));
        assert!(!request.user.contains("15550000002"), "{}", request.user);
    }

    #[test]
    fn locking_the_app_drops_the_request_and_its_answer() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (release, _, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert!(app.ai.runner.busy());
        app.app_lock.lock();
        app.poll_ai();
        assert!(app.ai.view.is_none());
        assert!(app.dialog.is_none());
        assert!(!app.ai.runner.busy());
        release.send(()).unwrap();
        // The thread's late answer has nowhere to go.
        std::thread::sleep(Duration::from_millis(20));
        app.poll_ai();
        assert!(app.ai.view.is_none());
        // And nothing of the built-in AI runs while locked.
        assert!(!crate::app::allowed_while_locked(&start(
            AiTask::Summarize,
            ANA
        )));
        assert!(!crate::app::allowed_while_locked(&Action::Ai(
            AiAction::UseReply
        )));
    }

    /// A request whose thread never comes back, held by the keyring, is
    /// given up at its deadline, which the hidden window's clock wakes for.
    #[test]
    fn a_request_held_past_its_deadline_times_out() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (_release, _, _) = held(&mut app);
        app.ai.runner.set_timeout(Duration::from_millis(50));
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        let now = Instant::now();
        assert!(
            app.next_clock_deadline(now)
                .is_some_and(|left| left <= Duration::from_millis(50)),
            "the clock wakes the window for it"
        );
        assert_eq!(settle(&mut app), Answer::Failed(AiError::TimedOut));
        assert!(!app.ai.runner.busy());
        assert_eq!(app.ai_deadline(), None);
    }

    #[test]
    fn closing_the_dialog_drops_the_answer() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (release, _, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        app.apply(Action::CloseDialog, &ctx);
        release.send(()).unwrap();
        app.poll_ai();
        assert!(app.ai.view.is_none());
        assert!(!app.ai.runner.busy());
    }

    #[test]
    fn a_new_request_replaces_the_one_on_its_way() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (release, asked, calls) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        let first = app.ai.view.as_ref().unwrap().generation;
        app.apply(start(AiTask::PendingQuestions, ANA), &ctx);
        let second = app.ai.view.as_ref().unwrap().generation;
        assert!(second > first);
        release.send(()).unwrap();
        release.send(()).unwrap();
        // The second's answer, "late", is not JSON: only it is read.
        assert_eq!(settle(&mut app), Answer::Failed(AiError::Unreadable));
        assert_eq!(app.ai.view.as_ref().unwrap().task, AiTask::PendingQuestions);
        // Both were asked, the first's thread however late it started: the
        // answer read may be the second's before the first is even called.
        for _ in 0..2 {
            calls
                .recv_timeout(Duration::from_secs(30))
                .expect("each request was asked");
        }
        assert_eq!(asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn switching_accounts_drops_the_answer() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AppDirs::under(root.path());
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let (second, _events) = Account::detached(
            &dirs,
            AccountId::parse("2").unwrap(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap();
        app.accounts.push(second);
        let (release, _, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        app.active = 1;
        release.send(()).unwrap();
        app.poll_ai();
        assert!(app.ai.view.is_none());
        assert_eq!(app.accounts[0].dialog, None, "its dialog goes too");
    }

    #[test]
    fn unlinking_forgets_what_the_account_allowed() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.account_mut().settings.ai.chats = vec![ANA.into()];
        let (_release, _, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        app.handle_link(LinkStatus::LoggedOut, true);
        assert_eq!(app.account().settings.ai, crate::ai::AiAccess::default());
        assert!(app.ai.view.is_none());
        assert!(!app.ai.runner.busy());
    }

    #[test]
    fn a_suggested_reply_is_an_assistant_s_draft_that_undoes() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.composer = "Hi".into();
        let ctx = egui::Context::default();
        app.apply(start(AiTask::SuggestReply, ANA), &ctx);
        let suggestion = crate::demo::ai_answer(AiTask::SuggestReply);
        assert_eq!(settle(&mut app), done(AiReply::Text(suggestion.into())));
        assert_eq!(app.composer, "Hi", "nothing changes before the click");
        app.apply(Action::Ai(AiAction::UseReply), &ctx);
        assert_eq!(app.composer, suggestion);
        assert!(
            app.assistant_text_untouched(ANA),
            "only a fresh gesture sends it"
        );
        assert!(app.ai.view.is_none());
        assert!(app.dialog.is_none());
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
            Command::AssistantDraft { chat, text, .. } if chat == ANA && text == suggestion
        )));
        assert!(
            !commands.iter().any(|command| matches!(
                command,
                Command::SendText { .. } | Command::Composing { .. }
            )),
            "nothing reaches WhatsApp"
        );
    }

    /// Takes one step back (Ctrl+Z) or forth (Ctrl+Y, `redo`) in the
    /// composer's own undo history, as its text field does, and reports the
    /// change as the field would.
    fn step(app: &mut App, ctx: &egui::Context, redo: bool) {
        let id = crate::ui::pane_id("composer-text");
        let mut state = egui::TextEdit::load_state(ctx, id).expect("the composer has a history");
        let mut undoer = state.undoer();
        let current = (state.cursor.char_range().unwrap(), app.composer.clone());
        let (cursor, text) = if redo {
            undoer.redo(&current)
        } else {
            undoer.undo(&current)
        }
        .cloned()
        .expect("a step to take");
        state.set_undoer(undoer);
        state.cursor.set_char_range(Some(cursor));
        egui::TextEdit::store_state(ctx, id, state);
        app.composer = text;
        app.apply(
            Action::Composing {
                chat: ANA.into(),
                composing: true,
            },
            ctx,
        );
    }

    fn mention(id: &str, name: &str) -> crate::app::ComposerMention {
        crate::app::ComposerMention {
            id: id.into(),
            name: name.into(),
        }
    }

    /// Ctrl+Z after a suggested reply gives back the mentions picked in the
    /// text it replaced, once that text is back in the same composer: the
    /// undo history keeps text and cursor only. Ctrl+Y takes them away with
    /// that text again, even when the suggestion names the same person, so
    /// a send of the suggestion never mentions anyone the person did not
    /// pick in it.
    #[test]
    fn undoing_a_suggested_reply_brings_back_its_mentions() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let mira = mention("15550000009@s.whatsapp.net", "Mira Example");
        let picked = "Hi @Mira Example ";
        let suggested = "Ask @Mira Example about Friday";
        let replace = |app: &mut App| {
            app.composer = picked.into();
            app.composer_mentions = vec![mira.clone()];
            app.put_in_composer(&ctx, suggested.into(), true);
        };
        replace(&mut app);
        assert!(app.composer_mentions.is_empty(), "the suggestion has none");
        step(&mut app, &ctx, false);
        assert_eq!(app.composer, picked);
        assert_eq!(app.composer_mentions, std::slice::from_ref(&mira));
        step(&mut app, &ctx, true);
        assert_eq!(app.composer, suggested);
        assert!(
            app.composer_mentions.is_empty(),
            "the suggestion's own @Mira Example is only text"
        );
        // Back and forth, as often as the history goes.
        step(&mut app, &ctx, false);
        assert_eq!(app.composer_mentions, std::slice::from_ref(&mira));
        // Typed on from the text given back, they are the person's.
        app.composer = format!("{picked}see you");
        app.apply(
            Action::Composing {
                chat: ANA.into(),
                composing: true,
            },
            &ctx,
        );
        assert_eq!(app.composer_mentions, std::slice::from_ref(&mira));
        // Another composer's history cannot bring that text back.
        replace(&mut app);
        app.invalidate_composer_undo();
        step(&mut app, &ctx, false);
        assert_eq!(app.composer, picked);
        assert!(app.composer_mentions.is_empty());
        assert!(app.replaced.is_empty());
    }

    /// Two suggestions in a row each keep what they took: undoing both
    /// brings each text back with its own mentions, not only the last's.
    #[test]
    fn undoing_two_suggestions_brings_back_each_one_s_mentions() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let mira = mention("15550000009@s.whatsapp.net", "Mira Example");
        let bo = mention("15550000008@s.whatsapp.net", "Bo Example");
        app.composer = "Hi @Mira Example ".into();
        app.composer_mentions = vec![mira.clone()];
        app.put_in_composer(&ctx, "First".into(), true);
        app.composer = "First, @Bo Example ".into();
        app.composer_mentions = vec![bo.clone()];
        app.put_in_composer(&ctx, "Second".into(), true);
        step(&mut app, &ctx, false);
        assert_eq!(app.composer, "First, @Bo Example ");
        assert_eq!(app.composer_mentions, std::slice::from_ref(&bo));
        step(&mut app, &ctx, false);
        assert_eq!(app.composer, "Hi @Mira Example ");
        assert_eq!(
            app.composer_mentions,
            std::slice::from_ref(&mira),
            "Bo's name is not in this text"
        );
    }

    /// A suggestion over a link's text, undone, leaves a link's text again,
    /// not a draft, and the archive gets back the chat's draft that the
    /// suggestion took the place of.
    #[test]
    fn undoing_a_suggestion_over_a_link_s_text_brings_back_the_chat_s_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let link = "Hello from the link";
        app.drafts.insert(ANA.into(), "Mine".into());
        app.composer = link.into();
        app.prefilled = Some((ANA.into(), link.into()));
        let (_reply, _) = use_suggestion(&mut app, &ctx);
        let suggestion = crate::demo::ai_answer(AiTask::SuggestReply);
        assert_eq!(app.composer, suggestion);
        assert!(!app.is_untouched_prefill(ANA, &app.composer));
        step(&mut app, &ctx, false);
        assert_eq!(app.composer, link);
        assert!(app.is_untouched_prefill(ANA, link), "a link's text again");
        assert!(
            app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(
                    command,
                    Command::SaveDraft { chat, text, .. } if chat == ANA && text == "Mine"
                )),
            "the chat's draft goes back to the archive"
        );
        assert_eq!(app.drafts.get(ANA).map(String::as_str), Some("Mine"));
        step(&mut app, &ctx, true);
        assert_eq!(app.composer, suggestion);
        assert!(!app.is_untouched_prefill(ANA, &app.composer));
    }

    /// Takes the suggested reply into the composer and hands back how the
    /// worker is to answer its `AssistantDraft`, with the other commands.
    fn use_suggestion(
        app: &mut App,
        ctx: &egui::Context,
    ) -> (mpsc::Sender<crate::backend::DraftStored>, Vec<Command>) {
        app.account_mut().settings.ai.all_chats = true;
        app.apply(start(AiTask::SuggestReply, ANA), ctx);
        settle(app);
        app.backend.take_demo_commands();
        app.apply(Action::Ai(AiAction::UseReply), ctx);
        let mut reply = None;
        let mut others = Vec::new();
        for command in app.backend.take_demo_commands() {
            match command {
                Command::AssistantDraft {
                    reply: Some(sender),
                    ..
                } => reply = Some(sender),
                other => others.push(other),
            }
        }
        (
            reply.expect("the window waits for the archive's word"),
            others,
        )
    }

    /// The archive refusing a suggested reply's draft is said, and the text
    /// is stored as the person's own draft: left untouched, it is the
    /// archive's to keep with its mark, so quitting would otherwise lose it.
    #[test]
    fn a_suggestion_the_archive_refuses_is_said_and_kept_as_a_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let (reply, _) = use_suggestion(&mut app, &ctx);
        let suggestion = crate::demo::ai_answer(AiTask::SuggestReply);
        assert_eq!(app.composer, suggestion);
        reply.send(crate::backend::DraftStored::Failed).unwrap();
        app.poll_ai();
        assert!(
            app.toasts
                .iter()
                .any(|toast| toast.kind == crate::model::ToastKind::Error),
            "the person hears of it"
        );
        let commands = app.backend.take_demo_commands();
        assert!(
            commands.iter().any(|command| matches!(
                command,
                Command::SaveDraft { chat, text, .. } if chat == ANA && text == suggestion
            )),
            "stored as the person's draft"
        );
        assert_eq!(app.composer, suggestion, "the text stays where it is");
        assert!(
            app.assistant_text_untouched(ANA),
            "still only a fresh gesture sends it"
        );
        // Only once.
        app.poll_ai();
        assert!(app.backend.take_demo_commands().is_empty());
    }

    /// Stored with its mark, a suggestion needs nothing more, and the
    /// window never waits for the archive to go on.
    #[test]
    fn a_suggestion_the_archive_stores_needs_nothing_more() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let (reply, _) = use_suggestion(&mut app, &ctx);
        app.poll_ai();
        assert!(app.dialog.is_none(), "nothing waits for the archive");
        reply.send(crate::backend::DraftStored::Stored).unwrap();
        app.poll_ai();
        assert!(app.toasts.is_empty());
        assert!(app.backend.take_demo_commands().is_empty());
    }

    /// Quitting before the window heard the archive refuse a suggested
    /// reply still stores it as the person's draft, before the workers
    /// stop: left untouched, it is stored nowhere else, so it would be lost.
    #[test]
    fn a_suggestion_refused_while_quitting_is_kept_as_a_draft() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        let (reply, _) = use_suggestion(&mut app, &ctx);
        let suggestion = crate::demo::ai_answer(AiTask::SuggestReply);
        reply.send(crate::backend::DraftStored::Failed).unwrap();
        app.shutdown();
        assert!(
            app.backend
                .take_demo_commands()
                .iter()
                .any(|command| matches!(
                    command,
                    Command::SaveDraft { chat, text, .. } if chat == ANA && text == suggestion
                )),
            "stored as the person's draft"
        );
    }

    /// The key typed is wiped in the very buffer it was typed in: taken out
    /// of its `Zeroizing`, that buffer would go back to the allocator with
    /// the key still in it.
    #[test]
    fn saving_a_key_wipes_the_buffer_it_was_typed_in() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.ai = crate::ai::AiSettings::default();
        let mut typed = String::with_capacity(64);
        typed.push_str(" sk-test-key ");
        *app.ai.key_draft = typed;
        let buffer = (app.ai.key_draft.as_ptr(), app.ai.key_draft.capacity());
        let ctx = egui::Context::default();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        assert!(app.ai.key_busy(), "the key went to the keyring");
        assert!(app.ai.key_draft.is_empty());
        assert_eq!(
            (app.ai.key_draft.as_ptr(), app.ai.key_draft.capacity()),
            buffer,
            "still held, and so wiped, by its `Zeroizing`"
        );
    }

    /// A chat allowed for one provider asks again before its messages go
    /// to another: the question named the one it was allowed for.
    #[test]
    fn a_chat_allowed_for_one_provider_asks_again_for_another() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let ctx = egui::Context::default();
        app.apply(
            Action::Ai(AiAction::Allow {
                chat: ANA.into(),
                allowed: true,
            }),
            &ctx,
        );
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert_eq!(app.dialog, Some(Dialog::Ai), "allowed for Anthropic");
        settle(&mut app);
        app.apply(Action::CloseDialog, &ctx);
        app.settings.ai.provider = AiProvider::Gemini;
        app.settings.ai.gemini_model = "gemini-test".into();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert!(
            matches!(app.dialog, Some(Dialog::AiConsent(_))),
            "{:?}",
            app.dialog
        );
        assert!(!app.ai.runner.busy(), "nothing is sent before the answer");
    }

    /// The OpenAI-compatible key is bound to the address it was saved
    /// with, as it was when the person saved it.
    #[test]
    fn an_openai_compatible_key_is_bound_to_the_address_it_was_saved_for() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.ai = crate::ai::AiSettings {
            provider: AiProvider::OpenAi,
            openai_model: "m".into(),
            openai_base_url: "http://localhost:11434/v1".into(),
            ..crate::ai::AiSettings::default()
        };
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        app.ai.keys = Arc::new(move |_, _| {
            let _ = gate.lock().unwrap().recv();
            Ok(())
        });
        *app.ai.key_draft = "sk-local".into();
        let ctx = egui::Context::default();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        // Changed while the keyring saves: the key is for the first.
        app.settings.ai.openai_base_url = "https://elsewhere.example/v1".into();
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.ai.key_busy() {
            app.poll_ai();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.settings.ai.has_key(AiProvider::OpenAi));
        assert_eq!(
            app.settings.ai.openai_key_origin.as_deref(),
            Some("http://localhost:11434")
        );
        assert_eq!(
            app.settings.ai.target().unwrap().key,
            crate::ai::KeyUse::Elsewhere
        );
        app.settings.ai.openai_base_url = "http://localhost:11434/v1/".into();
        assert_eq!(
            app.settings.ai.target().unwrap().key,
            crate::ai::KeyUse::Send
        );
    }

    /// With no valid address there is none to bind an OpenAI-compatible key
    /// to: it is not saved, so none is marked without an address, and the
    /// field keeps it until the address is put right. A key saved with no
    /// address would otherwise be taken, at a later start, for one saved
    /// before keys were bound, and bound to whatever address was set then.
    #[test]
    fn an_openai_compatible_key_waits_for_a_valid_address() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.ai = crate::ai::AiSettings {
            provider: AiProvider::OpenAi,
            openai_model: "m".into(),
            openai_base_url: "http://api.example/v1".into(),
            ..crate::ai::AiSettings::default()
        };
        let saved = Arc::new(Mutex::new(Vec::new()));
        let keyring = saved.clone();
        app.ai.keys = Arc::new(move |provider, key| {
            keyring
                .lock()
                .unwrap()
                .push((provider, key.map(str::to_owned)));
            Ok(())
        });
        *app.ai.key_draft = "sk-fixture".into();
        let ctx = egui::Context::default();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        assert!(!app.ai.key_busy(), "saved with no address to bind it to");
        assert_eq!(&*app.ai.key_draft, "sk-fixture", "the field keeps it");

        app.settings.ai.openai_base_url = "https://api.example/v1".into();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        let deadline = Instant::now() + Duration::from_secs(30);
        while app.ai.key_busy() {
            app.poll_ai();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            saved.lock().unwrap().len(),
            1,
            "saved once, with its address"
        );
        assert_eq!(
            app.settings.ai.openai_key_origin.as_deref(),
            Some("https://api.example")
        );
    }

    #[test]
    fn a_suggestion_waits_while_the_composer_edits_a_message() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let ctx = egui::Context::default();
        app.apply(start(AiTask::SuggestReply, ANA), &ctx);
        settle(&mut app);
        app.editing = Some("m2".into());
        app.composer = "Let me check".into();
        app.apply(Action::Ai(AiAction::UseReply), &ctx);
        assert_eq!(app.composer, "Let me check");
        assert!(app.ai.view.is_some(), "the dialog stays to try again");
    }

    /// A message longer than a request reads goes only in part, within the
    /// same limit as a chat's text, and the dialog says so.
    #[test]
    fn a_long_message_is_translated_only_in_part() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        let long = "word ".repeat(transcript::MAX_CHARS / 4);
        app.conversations
            .get_mut(ANA)
            .unwrap()
            .messages
            .push(message(ANA, "long", 400, false, &long));
        let (release, asked, _) = held(&mut app);
        let ctx = egui::Context::default();
        app.apply(
            Action::Ai(AiAction::Translate {
                chat: ANA.into(),
                message: "long".into(),
            }),
            &ctx,
        );
        release.send(()).unwrap();
        settle(&mut app);
        let request = asked.lock().unwrap()[0].clone();
        let sent = request
            .user
            .trim_start_matches("<message>\n")
            .trim_end_matches("\n</message>");
        assert!(
            sent.chars().count() <= transcript::MAX_CHARS,
            "{} characters",
            sent.chars().count()
        );
        assert!(long.starts_with(sent.trim_end_matches('…').trim_end()));
        assert!(
            app.ai.view.as_ref().is_some_and(|view| view.input_cut),
            "the dialog says only the beginning went"
        );
    }

    #[test]
    fn a_question_naming_no_message_is_dropped() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.ai.set_caller(Arc::new(|_, _, _| {
            Ok(r#"{"questions": [{"message": 3, "question": "Cake?"},
                {"message": 40, "question": "Nothing"}]}"#
                .into())
        }));
        let ctx = egui::Context::default();
        app.apply(start(AiTask::PendingQuestions, ANA), &ctx);
        assert_eq!(
            settle(&mut app),
            done(AiReply::Questions(vec![crate::ai::Question {
                message: "m3".into(),
                text: "Cake?".into()
            }]))
        );
    }

    /// An answer the provider cut at its length limit reaches the dialog
    /// marked so, with its text.
    #[test]
    fn an_answer_cut_at_the_length_limit_is_marked() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.ai.set_caller(Arc::new(|_, _, _| {
            Ok(Completion {
                text: "Ana asked about".into(),
                truncated: true,
            })
        }));
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert_eq!(
            settle(&mut app),
            Answer::Done {
                reply: AiReply::Text("Ana asked about".into()),
                truncated: true
            }
        );
    }

    #[test]
    fn a_missing_model_is_said_without_asking_anyone() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.settings.ai.provider = AiProvider::Gemini;
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert_eq!(
            app.ai.view.as_ref().map(|view| view.answer.clone()),
            Some(Answer::Failed(AiError::NoModel))
        );
        assert!(!app.ai.runner.busy());
    }

    /// Quitting while a key is being saved waits a little for the keyring,
    /// so the settings remember what it holds.
    #[test]
    fn quitting_while_a_key_is_saved_keeps_its_mark() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.settings.ai = crate::ai::AiSettings::default();
        // A keyring that answers only once the test lets it, after the
        // window last looked: only quitting can hear its answer.
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        app.ai.keys = Arc::new(move |_, _| {
            let _ = gate.lock().unwrap().recv();
            Ok(())
        });
        *app.ai.key_draft = "sk-test-key".into();
        let ctx = egui::Context::default();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        assert!(app.ai.key_busy());
        app.poll_ai();
        assert!(app.ai.key_busy(), "the keyring has not answered");
        release.send(()).unwrap();
        app.shutdown();
        assert!(app.settings.ai.has_key(AiProvider::Anthropic));
        // Quitting handed the settings to the writer, which a loaded disk
        // may take longer to finish than quitting waits for: what matters
        // here is what it was handed.
        assert!(app.files.flush(Duration::from_secs(60)));
        assert!(
            Settings::load(&app.dirs.settings_file())
                .ai
                .has_key(AiProvider::Anthropic),
            "saved before quitting"
        );
    }

    /// A provider marked as holding a key that answers it has none was
    /// emptied elsewhere: the mark goes, so Settings offers to save one.
    #[test]
    fn a_request_finding_no_key_takes_the_mark_away() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        app.account_mut().settings.ai.all_chats = true;
        app.ai.set_caller(Arc::new(|_, _, _| Err(AiError::NoKey)));
        assert!(app.settings.ai.has_key(AiProvider::Anthropic));
        let ctx = egui::Context::default();
        app.apply(start(AiTask::Summarize, ANA), &ctx);
        assert_eq!(settle(&mut app), Answer::Failed(AiError::NoKey));
        assert!(!app.settings.ai.has_key(AiProvider::Anthropic));
        assert!(app.settings_dirty);
    }

    #[test]
    fn a_key_goes_to_the_keyring_on_a_thread_and_leaves_the_field() {
        let root = tempfile::tempdir().unwrap();
        let mut app = app(root.path());
        let kept = Arc::new(Mutex::new(Vec::<(AiProvider, Option<String>)>::new()));
        let seen = kept.clone();
        app.ai.keys = Arc::new(move |provider, key| {
            seen.lock()
                .unwrap()
                .push((provider, key.map(str::to_owned)));
            Ok(())
        });
        app.settings.ai = crate::ai::AiSettings::default();
        *app.ai.key_draft = " sk-test-key ".into();
        let ctx = egui::Context::default();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        assert!(app.ai.key_draft.is_empty(), "the field forgets it at once");
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.ai.key_busy() {
            app.poll_ai();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            kept.lock().unwrap().as_slice(),
            [(AiProvider::Anthropic, Some("sk-test-key".to_owned()))]
        );
        assert!(app.settings.ai.has_key(AiProvider::Anthropic));
        assert_eq!(
            app.ai.key_status,
            Some(KeyStatus::Saved(AiProvider::Anthropic))
        );
        let json = serde_json::to_string(&app.settings).unwrap();
        assert!(!json.contains("sk-test-key"), "never in the settings");
        // Deleting takes it out of the keyring and the mark.
        app.apply(Action::Ai(AiAction::ForgetKey), &ctx);
        while app.ai.key_busy() {
            app.poll_ai();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(kept.lock().unwrap()[1], (AiProvider::Anthropic, None));
        assert!(!app.settings.ai.has_key(AiProvider::Anthropic));
        // A keyring that fails says so, and the mark stays as it was.
        app.ai.keys = Arc::new(|_, _| Err("the keyring is locked".into()));
        *app.ai.key_draft = "sk-other".into();
        app.apply(Action::Ai(AiAction::SaveKey), &ctx);
        while app.ai.key_busy() {
            app.poll_ai();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            app.ai.key_status,
            Some(KeyStatus::Failed(
                AiProvider::Anthropic,
                "the keyring is locked".into()
            ))
        );
        assert!(!app.settings.ai.has_key(AiProvider::Anthropic));
    }
}
