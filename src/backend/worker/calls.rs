//! The worker's side of a 1:1 call: commands, signaling routing, and media events.
//!
//! One call at a time. [`Worker::call`] holds the only one, and every entry point here refuses to
//! start or accept a second while it exists — a double click, a second chat's call button, and a
//! second inbound offer all land on the same refusal.
//!
//! The state the UI renders is never computed here: it comes from the backend. The window draws a
//! call as placing the moment its button is pressed; from there `<preaccept>` says the peer's
//! phone rings, `<accept>` moves an outgoing call out of dialing, the media plane's `RelayAllocated` is what makes a call Active and
//! starts the timer, and a `<reject>`/`<terminate>`/relay loss ends it with the reason the peer
//! gave. Nothing is inferred from the button that was pressed.

use super::*;
use crate::calls::{self, Call, CallUpdate, VideoTick};
use whatsapp_rust::types::call::IncomingCall;
use whatsapp_rust::voip::{CallEvent, KeyframeUrgency};

/// The call this worker owns: its state, and the channels the tasks around it feed.
///
/// Dropped the moment the call reaches a terminal phase, which is what releases the media tasks,
/// the microphone and speaker streams and the camera thread.
pub(super) struct CallRuntime {
    pub(super) call: Call,
    /// Media-plane events, and the signal that the media task finished.
    pub(super) events: async_channel::Receiver<CallRuntimeEvent>,
    /// Video frames for the UI.
    pub(super) frames: Option<async_channel::Receiver<VideoTick>>,
    /// Whether the media-plane watcher was started for this call's handle.
    watching: bool,
    /// The snapshot the UI was last handed, so the periodic check publishes only real changes.
    last: CallUpdate,
    /// The newest picture of each video stream, waiting for the window.
    pictures: Pictures,
    /// The window's word that it gave up on the call while it was being placed, read again when
    /// the offer's answer arrives.
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Signaling that arrived while a 1:1 call of ours was being placed, before its call id was
    /// known: the peer's `<preaccept>` or `<accept>` can beat the offer's answer to this loop,
    /// and is applied once that answer names the call.
    early: Vec<IncomingCall>,
}

/// How many stanzas with no known call are kept while a 1:1 call is being placed. The offer's
/// answer follows its sending at once, so only what the peer sends in that moment needs keeping.
const EARLY_SIGNALING: usize = 16;

/// Where a call's pictures wait for the window: one slot per stream, so a window that falls
/// behind is handed the newest picture of each, and never a backlog (see [`calls::FrameSlot`]).
#[derive(Default)]
struct Pictures {
    local: calls::FrameSlot,
    remote: calls::FrameSlot,
    /// A group call's members, by the chat id their tiles have.
    members: std::collections::HashMap<String, calls::FrameSlot>,
}

/// What a call's background tasks report back to the worker loop.
pub(super) enum CallRuntimeEvent {
    /// One event off the call's media plane.
    Media(CallEvent),
    /// The media task is gone: relay disconnect, send failure, or hangup.
    Ended,
    /// A call link's join finished: the call is in, or why it is not.
    LinkJoined(Result<whatsapp_rust::voip::CallHandle, String>),
    /// The call service answered a group call we started: it is out, or why it is not.
    GroupStarted(Result<whatsapp_rust::voip::CallHandle, calls::GroupRefusal>),
    /// The library sent the offer of a 1:1 call we are placing, or says why it could not.
    Placed(Result<whatsapp_rust::voip::CallHandle, String>),
    /// The library answered a call we picked up, or says why it could not.
    Answered(Result<whatsapp_rust::voip::CallHandle, String>),
}

impl CallRuntimeEvent {
    /// The call an answer set up, which nobody holds if the answer is never applied.
    fn into_late_call(self) -> Option<whatsapp_rust::voip::CallHandle> {
        match self {
            Self::LinkJoined(Ok(handle))
            | Self::GroupStarted(Ok(handle))
            | Self::Placed(Ok(handle))
            | Self::Answered(Ok(handle)) => Some(handle),
            _ => None,
        }
    }
}

/// How long letting the call go on the way out (quitting, removing the account) waits for the
/// calls answered after they were let go to be ended, before the connection they are ended over
/// stops. A `<terminate>` is one round trip; a library that has not answered by then is not
/// waited for, so quitting stays within the window's own wait for the backend.
const LATE_CALL_TIME: Duration = Duration::from_secs(3);

/// Keeps a task that may still end a call with the peer or the call service, so letting the call
/// go on the way out can wait for it ([`Worker::settle_call_tasks`]). Tasks already done are
/// dropped as another is kept.
fn keep_call_task(tasks: &mut Vec<tokio::task::JoinHandle<()>>, task: tokio::task::JoinHandle<()>) {
    tasks.retain(|task| !task.is_finished());
    tasks.push(task);
}

/// Hands a call task's answer to the worker as the runtime's first event, on a channel of its
/// own. A runtime let go before it is read closes that channel, and the call the answer set up
/// comes back here, to be ended: dropping its `CallHandle` would leave it up with the peer or the
/// call service. The forwarding task is kept in `tasks`, since it is what ends that call.
fn forward_answer<E: Send + 'static>(
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    answers: async_channel::Receiver<Result<whatsapp_rust::voip::CallHandle, E>>,
    wrap: fn(Result<whatsapp_rust::voip::CallHandle, E>) -> CallRuntimeEvent,
) -> async_channel::Receiver<CallRuntimeEvent> {
    let (tx, events) = async_channel::bounded(1);
    let task = tokio::spawn(async move {
        if let Ok(answer) = answers.recv().await
            && let Err(unread) = tx.send(wrap(answer)).await
            && let Some(handle) = unread.into_inner().into_late_call()
        {
            calls::end_late_call(handle).await;
        }
    });
    keep_call_task(tasks, task);
    events
}

/// Closes a runtime's events as it is let go, and ends any call an answer already waiting there
/// set up, on a task kept in `tasks`. Closed first, so an answer still on its way is handed back
/// to [`forward_answer`], which ends it the same way.
fn let_answers_go(
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    events: &async_channel::Receiver<CallRuntimeEvent>,
) {
    events.close();
    while let Ok(event) = events.try_recv() {
        if let Some(handle) = event.into_late_call() {
            keep_call_task(tasks, tokio::spawn(calls::end_late_call(handle)));
        }
    }
}

impl CallRuntime {
    /// A runtime whose media plane is not watched yet: a call that is still ringing has no handle
    /// to watch, and gets one the moment it is placed or answered.
    pub(super) fn new(call: Call, frames: Option<async_channel::Receiver<VideoTick>>) -> Self {
        let (_tx, events) = async_channel::bounded(64);
        Self::joining(call, frames, events)
    }

    /// A runtime whose events are a call task's answer until it has a handle to watch.
    fn joining(
        call: Call,
        frames: Option<async_channel::Receiver<VideoTick>>,
        events: async_channel::Receiver<CallRuntimeEvent>,
    ) -> Self {
        let last = call.update();
        Self {
            call,
            events,
            frames,
            watching: false,
            last,
            pictures: Pictures::default(),
            cancel: None,
            early: Vec::new(),
        }
    }

    /// Starts forwarding this call's media events and its media-finished signal, once.
    pub(super) fn watch(&mut self) {
        if self.watching {
            return;
        }
        let Some(handle) = self.call.handle() else {
            return;
        };
        self.watching = true;
        let (tx, events) = async_channel::bounded(64);
        self.events = events;
        // The handle's event queue has one reader, and this is it.
        let Some(mut media) = handle.take_events() else {
            log::warn!("[CALL] the call's events were already taken");
            return;
        };
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    event = media.recv() => match event {
                        Ok(event) => {
                            if tx.send(CallRuntimeEvent::Media(event)).await.is_err() {
                                return;
                            }
                        }
                        Err(_) => {
                            let _ = tx.send(CallRuntimeEvent::Ended).await;
                            return;
                        }
                    },
                    _ = handle.wait_ended() => {
                        let _ = tx.send(CallRuntimeEvent::Ended).await;
                        return;
                    }
                }
            }
        });
    }
}

impl Worker {
    // -----------------------------------------------------------------------
    // Command entry points
    // -----------------------------------------------------------------------

    /// Hands the call screen the microphones, speakers and cameras it can offer, and keeps them:
    /// they are how a device that goes away is named by the description the user saw.
    pub(super) async fn emit_call_devices(&mut self) -> calls::DeviceList {
        let devices = discover_devices().await;
        self.publish_call_devices(devices.clone());
        devices
    }

    /// Stores and publishes a device list, so the pickers and the fallback naming share one
    /// snapshot of the machine.
    pub(super) fn publish_call_devices(&mut self, devices: calls::DeviceList) {
        self.call_devices = devices.clone();
        self.emit(Event::CallDevices(Box::new(devices)));
    }

    /// Re-sends the current call after privacy recovery, since call updates are withheld while the
    /// lock state is unknown.
    ///
    /// Nothing is rediscovered: the last published list is what the picker already had, and the
    /// runtime's own snapshot is what the surface should draw. The chat can finally be judged
    /// private or not, so a call that arrived mid-recovery rings behind the right lock state rather
    /// than being dropped for the whole recovery.
    pub(super) fn replay_call(&mut self) {
        let Some(runtime) = self.call.as_ref() else {
            return;
        };
        let devices = self.call_devices.clone();
        let update = runtime.last.clone();
        self.publish_call_devices(devices);
        self.emit_call(update);
    }

    /// Publishes one call state, and lets the call go once it reaches a terminal phase.
    ///
    /// The UI keeps rendering the snapshot it was handed; what is released here is the media, so a
    /// finished call holds no child process and no task.
    pub(super) fn emit_call(&mut self, update: CallUpdate) {
        let update = self.canonical_call(update);
        let finished = !update.phase.is_live();
        // Remembered so the periodic check can tell a real change from a snapshot it already sent.
        if let Some(runtime) = self.call.as_mut()
            && runtime.call.generation() == update.generation
        {
            runtime.last = update.clone();
        }
        self.emit(Event::Call(Box::new(update.clone())));
        // Only the call this update is about: a call refused before it was placed must not end the
        // one that made it busy.
        if finished
            && self
                .call
                .as_ref()
                .is_some_and(|runtime| runtime.call.generation() == update.generation)
            && let Some(runtime) = self.call.take()
        {
            // A call task's answer may already wait in the runtime's queue: an offer that went
            // out, an answer the library completed, a group call the service started or a call
            // link it let us into, after all.
            let_answers_go(&mut self.call_tasks, &runtime.events);
            self.file_finished_call(&runtime.call, &update);
        }
    }

    /// Files a group call's people under the chat ids the rest of the app uses, as every other
    /// `Jid` that reaches the window is: a privacy id becomes the phone number once it is known. Our
    /// own entry on the roster is left out, since the call screen draws the others.
    fn canonical_call(&self, mut update: CallUpdate) -> CallUpdate {
        if let Some(group) = update.group.as_mut() {
            group.caller = group.caller.as_deref().map(|id| self.canonical_str(id));
            for person in &mut group.participants {
                person.id = self.canonical_str(&person.id);
            }
            let me = self.me();
            group.participants.retain(|person| person.id != me);
        }
        update
    }

    /// Ends the call ringing here if its ring lapsed with no word of its end (see
    /// [`calls::Call::ring_lapsed`]), filing it as missed, so it no longer holds the call slot.
    pub(super) fn let_lapsed_ring_go(&mut self) {
        let now = std::time::Instant::now();
        let update = self
            .call
            .as_mut()
            .filter(|runtime| runtime.call.ring_lapsed(now))
            .and_then(|runtime| runtime.call.lapse_ring());
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    /// Lets go of a 1:1 call the window gave up on while its offer was on its way (it stopped
    /// waiting, or the call was hung up), so it no longer holds the call slot until the library
    /// answers. An offer that went out after all is ended when its answer arrives.
    fn let_cancelled_placing_go(&mut self) {
        let update = self
            .call
            .as_mut()
            .filter(|runtime| {
                runtime
                    .cancel
                    .as_ref()
                    .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Relaxed))
            })
            .and_then(|runtime| runtime.call.cancel_placing());
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    /// Whether a call is already up, which every entry point refuses to double. A ring that lapsed
    /// is let go first, and so is a call given up on while it was being placed: neither is a call,
    /// and neither must refuse every one that follows.
    pub(super) fn call_busy(&mut self) -> bool {
        self.let_lapsed_ring_go();
        self.let_cancelled_placing_go();
        if self.call.is_some() {
            log::warn!("[CALL] refusing a new call: one is already up");
            return true;
        }
        false
    }

    /// Places the call the window is already showing as placing under `generation`.
    ///
    /// Every way this can stop short of an offer answers the window with that generation failed,
    /// so the screen it drew at once says so and goes instead of waiting on a call that will never
    /// ring. A call hung up while it was still placing (`cancel`) is let go without a word: the
    /// window already took it down, and the peer was never rung.
    pub(super) async fn start_call(
        &mut self,
        chat: ChatId,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        if crate::model::ChatKind::from_id(&chat) == crate::model::ChatKind::Group {
            if !calls::group_calls_enabled() {
                // The interface offers no button for it; the worker is the boundary all the same.
                log::warn!("[CALL] refusing to start a group call: group calls are off");
                let mut placing = CallUpdate::placing(generation, chat.to_string(), video);
                placing.group = Some(calls::GroupCall::default());
                self.emit_call(placing.not_placed());
                return;
            }
            self.start_group_call(chat, video, generation, cancel).await;
            return;
        }
        let placing = CallUpdate::placing(generation, chat.to_string(), video);
        if self.blocklist.contains(&self.canonical_str(&chat)) {
            self.emit(Event::Error("Unblock this contact to call them.".into()));
            self.emit_call(placing.not_placed());
            return;
        }
        if self.call_busy() {
            self.emit_call(placing.not_placed());
            return;
        }
        if !callable_chat(&chat) {
            log::warn!("[CALL] refusing a call to a chat that is neither a person nor a group");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "Calls are one to one only").into_owned(),
            ));
            self.emit_call(placing.not_placed());
            return;
        }
        let Some(client) = self.client.clone() else {
            log::warn!("[CALL] cannot start a call: WhatsApp is not connected");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "MultiZap is not connected to WhatsApp")
                    .into_owned(),
            ));
            self.emit_call(placing.not_placed());
            return;
        };
        // A call opens on the devices picked in Settings, else the system's defaults; the call
        // screen's pickers move it to others while it runs.
        let devices = self.emit_call_devices().await;
        let resolved = self.preferred_call_devices(&devices, video);
        let lost = resolved.lost_devices;
        let (done, answers) = async_channel::bounded(1);
        let placed = Call::place(
            &client,
            generation,
            chat.to_string(),
            video,
            resolved.microphone,
            resolved.speaker,
            resolved.camera,
            &cancel,
            done,
        )
        .await;
        match placed {
            Ok((mut call, frames)) => {
                call.set_lost_devices(lost);
                // The offer's answer arrives as [`CallRuntimeEvent::Placed`]. The window already
                // draws the call as placing, and nothing is said until the offer is out.
                let mut runtime = CallRuntime::joining(
                    call,
                    frames,
                    forward_answer(&mut self.call_tasks, answers, CallRuntimeEvent::Placed),
                );
                runtime.cancel = Some(cancel);
                self.call = Some(runtime);
            }
            Err(error) if error.is::<calls::Cancelled>() => {
                log::info!("[CALL] {error}");
                self.emit_call(placing.not_placed());
            }
            Err(error) => {
                log::error!("[CALL] could not start the call: {error}");
                self.emit(Event::Error(
                    crate::i18n::gettext(self.locale, "The call could not be started: {error}")
                        .replace("{error}", &error.to_string()),
                ));
                self.emit_call(placing.not_placed());
            }
        }
    }

    /// Starts a call in the group `chat`, which the window is already showing as placing under
    /// `generation`, the way [`Worker::start_call`] places a 1:1 call.
    ///
    /// The offer runs on a task of its own (the library waits for the call service's answer and
    /// the relay before it hands the call back), and its answer comes back as
    /// [`CallRuntimeEvent::GroupStarted`]. Until then the call reads as calling.
    async fn start_group_call(
        &mut self,
        chat: ChatId,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        let mut placing = CallUpdate::placing(generation, chat.to_string(), video);
        placing.group = Some(calls::GroupCall::default());
        if self.call_busy() {
            self.emit_call(placing.not_placed());
            return;
        }
        let Some(client) = self.client.clone() else {
            log::warn!("[CALL] cannot start a call: WhatsApp is not connected");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "MultiZap is not connected to WhatsApp")
                    .into_owned(),
            ));
            self.emit_call(placing.not_placed());
            return;
        };
        let devices = self.emit_call_devices().await;
        let resolved = self.preferred_call_devices(&devices, video);
        let (done, answers) = async_channel::bounded(1);
        let placed = Call::place_group(
            &client,
            generation,
            chat.to_string(),
            video,
            resolved,
            &cancel,
            done,
        )
        .await;
        match placed {
            Ok((call, frames)) => {
                // The call service's answer, as the runtime's first event.
                let events = forward_answer(
                    &mut self.call_tasks,
                    answers,
                    CallRuntimeEvent::GroupStarted,
                );
                let runtime = CallRuntime::joining(call, frames, events);
                let update = runtime.call.update();
                self.call = Some(runtime);
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    log::info!("[CALL] the call was hung up while it was being placed");
                    self.hangup_call(generation).await;
                } else {
                    self.emit_call(update);
                }
            }
            Err(error) if error.is::<calls::Cancelled>() => {
                log::info!("[CALL] {error}");
                self.emit_call(placing.not_placed());
            }
            Err(error) => {
                log::error!("[CALL] could not start the group call: {error}");
                self.emit(Event::Error(
                    crate::i18n::gettext(self.locale, "The call could not be started: {error}")
                        .replace("{error}", &error.to_string()),
                ));
                self.emit_call(placing.not_placed());
            }
        }
    }

    /// Joins a call link the window is already showing as placing under `generation`.
    ///
    /// The join itself runs on a task of its own (the call service may hold us in its waiting
    /// room), and its answer comes back as [`CallRuntimeEvent::LinkJoined`]. A call link belongs
    /// to no chat, so it is drawn under its roster and filed nowhere.
    pub(super) async fn join_call_link(
        &mut self,
        token: String,
        video: bool,
        generation: u64,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        let mut placing = CallUpdate::placing(generation, String::new(), video);
        placing.group = Some(calls::GroupCall {
            link: true,
            ..calls::GroupCall::default()
        });
        if !calls::group_calls_enabled() {
            log::warn!("[CALL] not joining a call link: group calls are off");
            self.emit(Event::Error(calls::CALL_LINKS_OFF.to_owned()));
            self.emit_call(placing.not_placed());
            return;
        }
        if self.call_busy() {
            self.emit_call(placing.not_placed());
            return;
        }
        let Some(client) = self.client.clone() else {
            log::warn!("[CALL] cannot join a call link: WhatsApp is not connected");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "MultiZap is not connected to WhatsApp")
                    .into_owned(),
            ));
            self.emit_call(placing.not_placed());
            return;
        };
        let devices = self.emit_call_devices().await;
        let resolved = self.preferred_call_devices(&devices, video);
        let (done, answers) = async_channel::bounded(1);
        let joined =
            Call::join_link(&client, generation, token, video, resolved, &cancel, done).await;
        match joined {
            Ok((call, frames)) => {
                // The join's answer, as the runtime's first event.
                let events =
                    forward_answer(&mut self.call_tasks, answers, CallRuntimeEvent::LinkJoined);
                let runtime = CallRuntime::joining(call, frames, events);
                let update = runtime.call.update();
                self.call = Some(runtime);
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    self.hangup_call(generation).await;
                } else {
                    self.emit_call(update);
                }
            }
            Err(error) if error.is::<calls::Cancelled>() => {
                self.emit_call(placing.not_placed());
            }
            Err(error) => {
                log::error!("[CALL] could not join the call link: {error}");
                self.emit(Event::Error(
                    crate::i18n::gettext(self.locale, "The call link could not be joined: {error}")
                        .replace("{error}", &error.to_string()),
                ));
                self.emit_call(placing.not_placed());
            }
        }
    }

    /// Asks WhatsApp for a new call link, on a task of its own so the worker keeps going while the
    /// call service answers. The answer reaches the window as [`Event::CallLinkCreated`]; the link
    /// is a secret, so it is never logged, and the worker keeps no copy of it.
    pub(super) fn create_call_link(&mut self, video: bool) {
        let refuse = |worker: &Self, failure| {
            worker.emit(Event::CallLinkCreated {
                video,
                result: Err(failure),
            });
        };
        // A call link is a group call: with group calls off there is nothing to create one for.
        if !calls::group_calls_enabled() {
            log::warn!("[CALL] not creating a call link: group calls are off");
            return refuse(self, calls::CallLinkFailure::Failed);
        }
        let Some(client) = self.connected_client() else {
            log::warn!("[CALL] cannot create a call link: WhatsApp is not connected");
            return refuse(self, calls::CallLinkFailure::Offline);
        };
        let events = self.events.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            use whatsapp_rust::types::group_call::CallLinkMedia;
            let media = if video {
                CallLinkMedia::Video
            } else {
                CallLinkMedia::Audio
            };
            let result = call_link_of(client.voip().create_call_link(media).await);
            if let Ok(link) = &result {
                log::info!("[CALL] created a call link (video: {})", link.video());
            }
            let _ = events.send(Event::CallLinkCreated { video, result });
            waker.wake();
        });
    }

    /// Whether `generation` names the call this worker holds. Answering, declining and hanging up
    /// say which call they are for: the call the window showed may have ended, and another begun
    /// ringing, before the worker read the command, and that one must not be answered, declined or
    /// ended in its place.
    fn holds_call(&self, generation: u64) -> bool {
        let Some(runtime) = self.call.as_ref() else {
            return false;
        };
        if runtime.call.generation() != generation {
            log::info!("[CALL] ignoring a command for a call that is no longer the current one");
            return false;
        }
        true
    }

    pub(super) async fn answer_call(&mut self, generation: u64) {
        if !self.holds_call(generation) {
            return;
        }
        // A second Accept that arrived while the first was being answered finds the offer already
        // spent. The call it names is the one just picked up, so it is not ours to fail.
        if self
            .call
            .as_ref()
            .is_some_and(|runtime| !runtime.call.answerable())
        {
            log::info!("[CALL] ignoring an answer for a call that is no longer ringing");
            return;
        }
        let Some(client) = self.client.clone() else {
            // Nothing can be answered without a connection, and the window already drew the call
            // as being picked up: it ends here, rather than holding the account's call slot until
            // its ring lapses.
            let update = match self.call.as_mut() {
                Some(runtime) if runtime.call.answerable() => {
                    log::warn!("[CALL] cannot answer the call: WhatsApp is not connected");
                    Some(runtime.call.abandon(None).await)
                }
                _ => None,
            };
            if let Some(update) = update {
                self.emit(Event::Error(
                    crate::i18n::gettext(self.locale, "MultiZap is not connected to WhatsApp")
                        .into_owned(),
                ));
                self.emit_call(update);
            }
            return;
        };
        let mut answering = false;
        let update = match self.call.as_mut() {
            Some(runtime) => {
                // Whatever the user picked while the phone was ringing is what the media binds to,
                // checked against the machine so one that vanished falls back rather than opening a
                // stream that can never deliver.
                let (microphone, speaker, camera) = runtime.call.selections();
                let mut resolved = answered_devices(
                    &discover_devices().await,
                    (microphone, speaker, camera),
                    runtime.call.is_video(),
                );
                self.preferred_devices.name_lost(&mut resolved.lost_devices);
                let (done, answers) = async_channel::bounded(1);
                let answered = runtime
                    .call
                    .answer(
                        &client,
                        resolved.microphone,
                        resolved.speaker,
                        resolved.camera,
                        done,
                    )
                    .await;
                match answered {
                    Ok(frames) => {
                        if frames.is_some() {
                            runtime.frames = frames;
                        }
                        runtime.call.set_lost_devices(resolved.lost_devices);
                        // The library's answer arrives as [`CallRuntimeEvent::Answered`]. The
                        // window already draws the call as being picked up, so nothing is said
                        // until the call is: its controls need the call's handle.
                        runtime.events = forward_answer(
                            &mut self.call_tasks,
                            answers,
                            CallRuntimeEvent::Answered,
                        );
                        answering = true;
                        None
                    }
                    Err(error) => {
                        log::error!("[CALL] could not answer the call: {error}");
                        let update = runtime.call.abandon(Some(&client)).await;
                        self.emit(Event::Error(
                            crate::i18n::gettext(
                                self.locale,
                                "The call could not be answered: {error}",
                            )
                            .replace("{error}", &error.to_string()),
                        ));
                        Some(update)
                    }
                }
            }
            None => None,
        };
        if answering {
            // Counted as published, so the heartbeat, which publishes only changes, does not hand
            // the window the call as accepted before the library has answered: the window draws it
            // as being picked up meanwhile.
            let current = self
                .call
                .as_ref()
                .map(|runtime| self.canonical_call(runtime.call.update()));
            if let Some((runtime, current)) = self.call.as_mut().zip(current) {
                runtime.last = current;
            }
        }
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) async fn decline_call(&mut self, generation: u64) {
        if !self.holds_call(generation) {
            return;
        }
        let client = self.client.clone();
        let update = match self.call.as_mut() {
            Some(runtime) => runtime.call.decline(client.as_ref()).await,
            None => None,
        };
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) async fn hangup_call(&mut self, generation: u64) {
        if !self.holds_call(generation) {
            return;
        }
        let client = self.client.clone();
        let update = match self.call.as_mut() {
            Some(runtime) => Some(runtime.call.hangup(client.as_ref()).await),
            None => None,
        };
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) async fn set_call_muted(&mut self, muted: bool) {
        let update = match self.call.as_mut() {
            Some(runtime) => runtime.call.set_muted(muted).await,
            None => None,
        };
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) async fn set_call_camera(&mut self, on: bool) {
        let outcome = match self.call.as_mut() {
            Some(runtime) => {
                if on && !runtime.call.is_video() {
                    // A voice call: ask the peer for video, or answer the peer who asked, and start
                    // draining the frames it brings, from the camera picked on the call screen or
                    // in Settings, else the first camera the machine reports.
                    // The one picked on the call screen while it was a voice call comes first.
                    let picked = runtime
                        .call
                        .selections()
                        .2
                        .or_else(|| self.preferred_devices.camera.clone());
                    let mut lost = calls::lost_camera(&self.call_devices, picked.as_deref());
                    self.preferred_devices.name_lost(lost.as_mut_slice());
                    let camera = calls::default_camera(&self.call_devices, picked);
                    if let Some(lost) = lost {
                        runtime.call.note_lost_device(lost);
                    }
                    match runtime.call.upgrade_to_video(camera).await {
                        Ok(frames) => {
                            if frames.is_some() {
                                runtime.frames = frames;
                            }
                            Ok(runtime.call.update())
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    runtime.call.set_camera(on).await
                }
            }
            None => return,
        };
        match outcome {
            Ok(update) => self.emit_call(update),
            Err(error) => {
                log::error!("[CALL] the camera could not be toggled: {error}");
                self.emit(Event::Error(error.to_string()));
            }
        }
    }

    /// The devices a call starts on: those picked in Settings, checked against what the machine
    /// has, so one that is unplugged falls back to the default and the call screen says so. A
    /// voice call takes no camera.
    fn preferred_call_devices(
        &self,
        devices: &calls::DeviceList,
        video: bool,
    ) -> calls::ResolvedDevices {
        preferred_call_devices(devices, &self.preferred_devices, video)
    }

    pub(super) fn set_call_microphone(&mut self, device: Option<String>) {
        let update = self
            .call
            .as_mut()
            .map(|runtime| runtime.call.set_microphone(device));
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) fn set_call_speaker_muted(&mut self, muted: bool) {
        let update = self
            .call
            .as_mut()
            .map(|runtime| runtime.call.set_speaker_muted(muted));
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) fn set_call_speaker(&mut self, device: Option<String>) {
        let update = self
            .call
            .as_mut()
            .map(|runtime| runtime.call.set_speaker(device));
        if let Some(update) = update {
            self.emit_call(update);
        }
    }

    pub(super) async fn set_call_camera_device(&mut self, device: Option<String>) {
        // `None` is the picker's "First camera": a camera has no system default, so it is read as
        // the first camera the machine reports, the same reading a call's startup applies.
        let device = calls::default_camera(&self.call_devices, device);
        let outcome = match self.call.as_mut() {
            Some(runtime) => Some(runtime.call.set_camera_device(device).await),
            None => None,
        };
        match outcome {
            Some(Ok(update)) => self.emit_call(update),
            Some(Err(error)) => {
                log::error!("[CALL] the camera could not be switched: {error}");
                self.emit(Event::Error(error.to_string()));
            }
            None => {}
        }
    }

    // -----------------------------------------------------------------------
    // Backend events
    // -----------------------------------------------------------------------

    /// One event from the current call's media plane, or a call task's answer.
    pub(super) async fn call_runtime(&mut self, event: CallRuntimeEvent) {
        let mut refused = None;
        let mut group_refused = None;
        let mut not_placed = None;
        let mut not_answered = None;
        let mut hang_up = None;
        let update = match self.call.as_mut() {
            Some(runtime) => match event {
                CallRuntimeEvent::Placed(placed) => {
                    // A call the window gave up on while its offer was on its way is ended with
                    // the peer now that there is something to end, and says nothing more.
                    let cancelled = runtime
                        .cancel
                        .as_ref()
                        .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Relaxed));
                    let live = runtime.call.phase().is_live();
                    not_placed = placed
                        .as_ref()
                        .err()
                        .filter(|_| live && !cancelled)
                        .cloned();
                    let update = runtime.call.placed(placed);
                    runtime.watch();
                    if cancelled && runtime.call.phase().is_live() {
                        log::info!("[CALL] the call was hung up while it was being placed");
                        hang_up = Some(runtime.call.generation());
                        None
                    } else {
                        update
                    }
                }
                CallRuntimeEvent::Answered(answered) => {
                    let live = runtime.call.phase().is_live();
                    not_answered = answered.as_ref().err().filter(|_| live).cloned();
                    let update = runtime.call.answered(answered);
                    runtime.watch();
                    update
                }
                CallRuntimeEvent::LinkJoined(joined) => {
                    refused = joined.as_ref().err().cloned();
                    let update = runtime.call.link_joined(joined);
                    runtime.watch();
                    update
                }
                CallRuntimeEvent::GroupStarted(started) => {
                    let live = runtime.call.phase().is_live();
                    group_refused = started.as_ref().err().filter(|_| live).cloned();
                    let update = runtime.call.group_started(started);
                    runtime.watch();
                    update
                }
                CallRuntimeEvent::Ended => runtime.call.media_ended(),
                CallRuntimeEvent::Media(media) => {
                    if matches!(media, CallEvent::RelayAllocated)
                        && runtime.call.is_video()
                        && let Some(handle) = runtime.call.handle()
                    {
                        // A decoder cannot start on a delta frame, so ask for an IDR at once.
                        handle.request_peer_keyframe(KeyframeUrgency::Immediate);
                    }
                    runtime.call.media(&media)
                }
            },
            None => {
                // No call to apply it to: whatever the answer set up is ended, never dropped.
                if let Some(handle) = event.into_late_call() {
                    keep_call_task(
                        &mut self.call_tasks,
                        tokio::spawn(calls::end_late_call(handle)),
                    );
                }
                None
            }
        };
        if let Some(error) = refused {
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "The call link could not be joined: {error}")
                    .replace("{error}", &error.to_string()),
            ));
        }
        if let Some(refusal) = group_refused {
            self.emit(Event::Error(group_refusal_text(self.locale, &refusal)));
        }
        if let Some(error) = not_placed {
            log::error!("[CALL] could not start the call: {error}");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "The call could not be started: {error}")
                    .replace("{error}", &error.to_string()),
            ));
        }
        if let Some(error) = not_answered {
            log::error!("[CALL] could not answer the call: {error}");
            self.emit(Event::Error(
                crate::i18n::gettext(self.locale, "The call could not be answered: {error}")
                    .replace("{error}", &error.to_string()),
            ));
        }
        if let Some(generation) = hang_up {
            self.hangup_call(generation).await;
            return;
        }
        if let Some(update) = update {
            self.emit_call(update);
        }
        self.apply_early_signaling();
    }

    /// Applies the signaling kept while a 1:1 call of ours was being placed, once its offer's
    /// answer names the call; what belonged to no call of ours is dropped.
    pub(super) fn apply_early_signaling(&mut self) {
        let Some(runtime) = self.call.as_mut() else {
            return;
        };
        if runtime.early.is_empty() || runtime.call.awaits_offer() {
            return;
        }
        let early = std::mem::take(&mut runtime.early);
        for incoming in early {
            // A stanza for another call id is not this call's, and `signaling` leaves it.
            let update = self
                .call
                .as_mut()
                .and_then(|runtime| runtime.call.signaling(&incoming.action));
            if let Some(update) = update {
                self.emit_call(update);
            }
        }
    }

    /// One video frame from the current call, straight to the UI, or word of how its camera fared.
    pub(super) async fn call_frame(&mut self, tick: VideoTick) {
        match tick {
            VideoTick::CameraUp { camera } => {
                if let Some(runtime) = self.call.as_ref()
                    && runtime.call.is_current_camera(camera)
                {
                    runtime.call.camera_came_up();
                }
            }
            VideoTick::CameraFailed {
                camera,
                error,
                asked,
            } => self.camera_failed(camera, error, asked).await,
            VideoTick::Lost => {
                if let Some(handle) = self.call.as_ref().and_then(|runtime| runtime.call.handle()) {
                    handle.request_peer_keyframe(KeyframeUrgency::Coalesced);
                }
            }
            VideoTick::Local(image) => {
                let notice = self
                    .call
                    .as_ref()
                    .and_then(|runtime| runtime.pictures.local.put(image));
                if let Some(notice) = notice {
                    self.emit(Event::CallVideo {
                        local: Some(notice),
                        remote: None,
                        from: None,
                    });
                }
            }
            VideoTick::RemoteFrom { sender, image } => {
                // A group member's picture, for their own tile, under the id their tile has.
                let Some((id, first)) = self
                    .call
                    .as_mut()
                    .and_then(|runtime| runtime.call.group_picture(&sender))
                else {
                    return;
                };
                let from = self.canonical_str(&id);
                let notice = self.call.as_mut().and_then(|runtime| {
                    runtime
                        .pictures
                        .members
                        .entry(from.clone())
                        .or_default()
                        .put(image)
                });
                if let Some(notice) = notice {
                    self.emit(Event::CallVideo {
                        local: None,
                        remote: Some(notice),
                        from: Some(from),
                    });
                }
                // Their tile turns from their photo to their picture.
                if first && let Some(runtime) = self.call.as_ref() {
                    let update = self.canonical_call(runtime.call.update());
                    self.emit(Event::Call(Box::new(update)));
                }
            }
            VideoTick::Remote(image) => {
                let first = self
                    .call
                    .as_mut()
                    .is_some_and(|runtime| runtime.call.saw_remote_video());
                // The flag is what the UI gates the picture on, so a frame that arrives after the
                // peer said their video stopped is not drawn: it is a picture of a stream that has
                // ended, and showing it would contradict the state the peer just sent.
                let still_sending = self
                    .call
                    .as_ref()
                    .is_none_or(|runtime| runtime.call.peer_video_visible());
                let notice = self
                    .call
                    .as_ref()
                    .filter(|_| still_sending)
                    .and_then(|runtime| runtime.pictures.remote.put(image));
                if let Some(notice) = notice {
                    self.emit(Event::CallVideo {
                        local: None,
                        remote: Some(notice),
                        from: None,
                    });
                }
                if first && let Some(runtime) = self.call.as_ref() {
                    let update = self.canonical_call(runtime.call.update());
                    self.emit(Event::Call(Box::new(update)));
                }
            }
        }
    }

    /// The camera `camera` could not open, or not in time, and has stopped.
    ///
    /// Nothing waited for it to open, so this is where its failure lands: a camera the person
    /// turned on says why it is not on, as it did when turning it on waited for the camera, and a
    /// camera the peer was already told about is stopped with the peer as one that stopped by
    /// itself is, rather than leaving them a frozen picture. The screen shows it off at once.
    async fn camera_failed(&mut self, camera: u64, error: String, asked: bool) {
        if !self
            .call
            .as_ref()
            .is_some_and(|runtime| runtime.call.is_current_camera(camera))
        {
            return;
        }
        log::warn!("[CALL] the camera could not start: {error}");
        if asked {
            self.emit(Event::Error(error));
        }
        let update = match self.call.as_mut() {
            Some(runtime) => {
                if runtime.call.camera_stalled()
                    && let Err(error) = runtime.call.set_camera(false).await
                {
                    log::warn!("[CALL] the peer was not told the camera stopped: {error}");
                }
                runtime.call.update()
            }
            None => return,
        };
        self.emit_call(update);
    }

    /// Routes one inbound `<call>` stanza: either it belongs to the call we own, or it is a new
    /// offer that should ring.
    ///
    /// This is where an outgoing call learns it was answered, rejected, or ended, so the phase the
    /// UI shows is the peer's, not the dialer's.
    pub(super) async fn call_signaling(&mut self, incoming: &IncomingCall) {
        let action = &incoming.action;
        let mine = self
            .call
            .as_ref()
            .is_some_and(|runtime| runtime.call.call_id() == action.call_id());
        if mine {
            let update = self
                .call
                .as_mut()
                .and_then(|runtime| runtime.call.signaling(action));
            if let Some(update) = update {
                self.emit_call(update);
            }
            return;
        }
        if let Some(index) = self.phone_only_call(action.call_id()) {
            if let Some(update) = self.phone_only_calls[index].signaling(action) {
                self.phone_only_changed(index, update);
            }
            return;
        }
        if !calls::is_offer(action) {
            // The peer may answer a 1:1 call of ours before the library has handed back the
            // call's id: kept until it does ([`Worker::apply_early_signaling`]).
            if let Some(runtime) = self.call.as_mut()
                && runtime.call.awaits_offer()
                && runtime.early.len() < EARLY_SIGNALING
            {
                runtime.early.push(incoming.clone());
            }
            return;
        }
        // Starting a group call on the phone and inviting someone must not ring here (#1163).
        if self.own_call_elsewhere(incoming) {
            log::info!(
                "[CALL] ignored the offer of a call this account started elsewhere call_id={}",
                action.call_id()
            );
            return;
        }
        // A group call this device cannot join yet rings on the phone alone. Nothing goes back to
        // WhatsApp, not even while another call is up here, since a refusal could stop the phone
        // ringing; the window only says who is calling and to answer there.
        let group = calls::offer_is_group(incoming);
        if group && !calls::group_calls_enabled() {
            self.ring_on_phone_only(incoming);
            return;
        }
        if self.call_busy() {
            // Refuse it to the caller rather than dropping it. An offer that is only dropped leaves
            // the other side ringing until its own protocol timeout, believing this device might
            // still answer; a real `<reject>` ends it there and then. The call that is already up
            // is untouched: this is the second offer's own call id being refused, not ours.
            match self.client.as_ref() {
                Some(client) => match client.voip().reject(incoming).await {
                    Ok(()) => log::info!(
                        "[CALL] refused a second offer while one is up call_id={}",
                        action.call_id()
                    ),
                    Err(error) => {
                        log::warn!("[CALL] a second offer could not be refused: {error}")
                    }
                },
                None => log::warn!("[CALL] no client to refuse a second offer with"),
            }
            return;
        }
        let chat = self.offer_chat(incoming, group);
        // A broadcast or newsletter offer never reaches the call surface, and neither does a
        // group's offer that names something other than a group. The worker is the boundary: such
        // an offer is refused here rather than rung, so no call is created and no history entry is
        // written.
        //
        // Refuse it to the caller instead of only dropping it: a dropped offer leaves the other
        // side ringing until its own protocol timeout, believing this device might still answer,
        // while a real `<reject>` ends it there and then.
        if !rings_in(&chat, group) {
            match self.client.as_ref() {
                Some(client) => match client.voip().reject(incoming).await {
                    Ok(()) => log::warn!(
                        "[CALL] refused an incoming offer from a chat that cannot be called group={group}"
                    ),
                    Err(error) => {
                        log::warn!("[CALL] a non-direct offer could not be refused: {error}")
                    }
                },
                None => log::warn!("[CALL] no client to refuse a non-direct offer with"),
            }
            return;
        }
        let video = calls::offer_is_video(action);
        let mut call = Call::ringing(chat, Box::new(incoming.clone()), video);
        call.prefer_devices(&self.preferred_devices);
        let update = call.update();
        self.call = Some(CallRuntime::new(call, None));
        self.emit_call_devices().await;
        self.emit_call(update);
    }

    /// Whether an offer is for a call this account started on another of its devices, which is no
    /// call to answer here. Someone on it who rings us back after we left does ring: the offer then
    /// comes from them, and its roster says we are asked and not on the call.
    fn own_call_elsewhere(&self, incoming: &IncomingCall) -> bool {
        let is_me = |jid: &Jid| self.is_me(&self.canonical(jid));
        is_me(incoming.action.call_creator())
            && (is_me(&calls::offer_caller(incoming)) || !calls::offer_asks(incoming, is_me))
    }

    /// The chat an offer rings in. A group call rings under its group, as WhatsApp files it; a
    /// call among several people with no group behind it rings under the person who started it.
    /// Either way the roster the offer carried says who else is on it.
    fn offer_chat(&self, incoming: &IncomingCall, group: bool) -> ChatId {
        match calls::offer_group(incoming) {
            Some(jid) => self.canonical(&jid),
            None if group => self.canonical(&incoming.action.call_creator().to_non_ad()),
            None => self.canonical(&incoming.from),
        }
    }

    /// Keeps a group call's offer that only the phone can answer while group calls are off, and
    /// tells the window, which says who is calling and to answer on the phone. The call is not
    /// this worker's call: it takes no devices, never rings here, and leaves the worker free for
    /// another. It is filed in its group as it ends, as a call that rang here would be.
    fn ring_on_phone_only(&mut self, incoming: &IncomingCall) {
        let chat = self.offer_chat(incoming, true);
        // An offer naming something other than a group is no group's call to tell anyone about.
        if !rings_in(&chat, true) {
            log::warn!("[CALL] ignored a group offer from a chat that cannot be called");
            return;
        }
        let video = calls::offer_is_video(&incoming.action);
        let call = Call::ringing(chat, Box::new(incoming.clone()), video);
        log::info!(
            "[CALL] a group call rings on the phone only, group calls are off call_id={}",
            call.call_id()
        );
        let update = self.canonical_call(call.update());
        if self.phone_only_calls.len() >= MAX_PHONE_ONLY_CALLS {
            self.phone_only_calls.remove(0);
        }
        self.phone_only_calls.push(call);
        self.emit(Event::PhoneOnlyCall(Box::new(update)));
    }

    /// Where the call `call_id` is among the group calls ringing on the phone only.
    fn phone_only_call(&self, call_id: &str) -> Option<usize> {
        self.phone_only_calls
            .iter()
            .position(|call| call.call_id() == call_id)
    }

    /// A group call ringing on the phone only moved on: once it is over it is filed in its group
    /// and the window takes back its word about it.
    fn phone_only_changed(&mut self, index: usize, update: CallUpdate) {
        if update.phase.is_live() {
            return;
        }
        let call = self.phone_only_calls.remove(index);
        let update = self.canonical_call(update);
        self.file_finished_call(&call, &update);
        self.emit(Event::PhoneOnlyCall(Box::new(update)));
    }

    /// A call we were ringing for was resolved on another of the account's devices (`elsewhere`
    /// says how), or the caller gave up before anyone answered (`None`).
    ///
    /// Returns whether the call was this worker's own, which files its entry as it ends.
    pub(super) fn call_resolved(
        &mut self,
        call_id: &str,
        elsewhere: Option<calls::CallOutcome>,
    ) -> bool {
        let mut mine = false;
        let update = match self.call.as_mut() {
            Some(runtime) if runtime.call.call_id() == call_id => {
                mine = true;
                runtime.call.resolved_elsewhere(elsewhere)
            }
            _ => None,
        };
        if let Some(update) = update {
            self.emit_call(update);
        }
        if let Some(index) = self.phone_only_call(call_id) {
            mine = true;
            if let Some(update) = self.phone_only_calls[index].resolved_elsewhere(elsewhere) {
                self.phone_only_changed(index, update);
            }
        }
        mine
    }

    /// Releases the call on the way out, so quitting leaves no child process or task behind.
    ///
    /// Called while the connection is still up, and waits (within [`LATE_CALL_TIME`]) for the
    /// calls answered after they were let go to be ended: each is ended with a `<terminate>` over
    /// that connection, and once the bot stops a call left up stays up with the peer or the call
    /// service until it times out there.
    pub(super) async fn shutdown_call(&mut self) {
        if let Some(mut runtime) = self.call.take() {
            // A call task still on its way (an offer, an answer, a group call, a call link) ends
            // what it set up once it finishes, as does an answer already waiting here: a logout or
            // a removal must not leave a call up with the peer or the call service.
            let_answers_go(&mut self.call_tasks, &runtime.events);
            let update = runtime.call.hangup(self.client.as_ref()).await;
            let update = self.canonical_call(update);
            // The window lets the call go as it lets any other finished one.
            self.emit(Event::Call(Box::new(update.clone())));
            self.file_finished_call(&runtime.call, &update);
        }
        self.settle_call_tasks(LATE_CALL_TIME).await;
    }

    /// Waits, for `within` at most, for the tasks that may still end a call: an answer still on
    /// its way when its call was let go, and the ending of one already answered. What is still
    /// running then is left to finish on its own, if the runtime lasts that long.
    async fn settle_call_tasks(&mut self, within: Duration) {
        let deadline = tokio::time::Instant::now() + within;
        for task in std::mem::take(&mut self.call_tasks) {
            if tokio::time::timeout_at(deadline, task).await.is_err() {
                log::warn!("[CALL] a call answered after it was let go may still be up");
                return;
            }
        }
    }

    /// Keeps a live call's picture of the machine honest.
    ///
    /// A device the user picked can disappear mid-call — a Bluetooth headset switching off, a camera
    /// unplugged, a sound card taken over by another app — and nothing here ends the call over it.
    /// The stream behind it is rebound to the system default, a camera that stopped is stopped for
    /// the peer as well, and the snapshot carries the reason, so the picker stops claiming a device
    /// that is not there.
    ///
    /// The fresh list is also published when it changed, so a device that came or went shows up in
    /// the pickers without anyone pressing anything.
    pub(super) async fn reconcile_call(&mut self) {
        // A ring whose end never arrived goes on the heartbeat too, so its surface does not stay up.
        self.let_lapsed_ring_go();
        if self
            .call
            .as_ref()
            .is_none_or(|runtime| !runtime.call.phase().is_live())
        {
            return;
        }
        // Once per heartbeat, the engine's own counters for this call. A call that is up but carrying
        // no audio is otherwise indistinguishable in a bug report from one where nobody spoke, and
        // these numbers are what tell the two apart.
        if let Some(runtime) = self.call.as_mut() {
            runtime.call.check_video_queue();
            runtime.call.budget_video_fec();
            runtime.call.log_media_stats();
        }
        // Discovery opens every audio device and asks every camera to name itself, so it runs on a
        // blocking thread rather than on the worker's async loop: a slow device must not hold up
        // message handling or the call's own events.
        let devices = discover_devices().await;
        // Read before the fresh list replaces it: a device that just went away is still named in
        // here by the description the user saw.
        let known = self.call_devices.clone();
        if devices != known {
            self.call_devices = devices.clone();
            self.emit(Event::CallDevices(Box::new(devices.clone())));
        }
        let mut lost = Vec::new();
        if let Some(runtime) = self.call.as_mut() {
            lost.extend(runtime.call.take_stream_fallbacks());
            lost.extend(runtime.call.verify_devices(&devices).await);
            if runtime.call.camera_stalled()
                && let Err(error) = runtime.call.set_camera(false).await
            {
                log::warn!("[CALL] the peer was not told the camera stopped: {error}");
            }
        }
        if !lost.is_empty() {
            // Worded by the call screen, which knows the reader's language; the log says it plainly.
            let lost: Vec<calls::LostDevice> = lost
                .into_iter()
                .map(|(kind, id)| {
                    let name = calls::device_name(&known, kind, &id);
                    log::warn!("[CALL] {kind:?} \"{name}\" is not available any more");
                    calls::LostDevice { kind, name }
                })
                .collect();
            if let Some(runtime) = self.call.as_mut() {
                runtime.call.set_lost_devices(lost);
            }
        }
        // Compared against the snapshot the UI was handed, so a camera that stopped on its own or a
        // mute another device set reaches the screen even though no user pressed anything.
        let current = self
            .call
            .as_ref()
            .map(|runtime| self.canonical_call(runtime.call.update()));
        let changed = self
            .call
            .as_mut()
            .zip(current)
            .and_then(|(runtime, current)| {
                let changed = current != runtime.last;
                runtime.last = current.clone();
                changed.then_some(current)
            });
        if let Some(update) = changed {
            self.emit_call(update);
        }
    }
}

/// How many group calls ringing on the phone only are kept at once. A call the phone never says
/// the end of is let go once this many newer ones have come.
const MAX_PHONE_ONLY_CALLS: usize = 4;

/// A call to file among a chat's messages.
pub(super) struct CallEntry {
    pub chat: ChatId,
    /// Who placed a call we did not: the chat itself for a one-to-one call, the member who rang
    /// for a group's. `None` reads as the chat.
    pub caller: Option<String>,
    pub call_id: String,
    pub from_me: bool,
    pub timestamp: i64,
    pub video: bool,
    pub status: calls::CallOutcome,
    pub duration: u64,
    pub group: bool,
    /// How many people were on a group call, this account included; `None` when the entry's
    /// record does not name who took part.
    pub participants: Option<u32>,
}

impl Worker {
    /// Files a call among its chat's messages, as WhatsApp shows calls, unless
    /// the chat already has an entry for it (the phone's own call-log
    /// message). The entry is local: an id of MultiZap's own, never sent, never
    /// unread.
    pub(super) fn file_call_entry(&mut self, entry: CallEntry) {
        if entry.chat.is_empty() || entry.call_id.is_empty() || entry.timestamp <= 0 {
            return;
        }
        // Nobody calls themselves: a person's call under our own chat
        // named us for the other side.
        if !entry.group && self.is_me(&entry.chat) {
            log::debug!("[CALL] not filing a call under our own chat");
            return;
        }
        let id = format!("{}{}", crate::model::CALL_ENTRY_PREFIX, entry.call_id);
        if !self.settle_misfiled_call(&entry, &id) {
            return;
        }
        match self
            .archive
            .call_entry_near(&entry.chat, entry.timestamp, entry.from_me, &id)
        {
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => {
                log::warn!("[CALL] the chat's call entries could not be read: {error}");
                return;
            }
        }
        let link = entry.chat == crate::model::CALL_LINK_CHAT;
        if !link {
            self.ensure_chat(&entry.chat, None);
        }
        let sender = if entry.from_me {
            self.me()
        } else {
            entry.caller.clone().unwrap_or_else(|| entry.chat.clone())
        };
        let message = Message {
            id,
            chat: entry.chat.clone(),
            sender,
            sender_name: None,
            from_me: entry.from_me,
            timestamp: entry.timestamp,
            history_order: None,
            content: Content::Call {
                video: entry.video,
                status: entry.status,
                duration: entry.duration,
                group: entry.group,
                participants: entry.participants,
            },
            status: Delivery::None,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        if let Err(error) = self.archive.insert_message(&message, None) {
            log::warn!("[CALL] a call entry could not be filed: {error}");
            return;
        }
        if link {
            // No chat shows it: the Calls page is where it goes.
            self.emit_call_log();
            return;
        }
        self.emit(Event::Messages {
            chat: entry.chat.clone(),
            messages: vec![message],
            older: false,
            complete: false,
        });
        self.emit_chat(&entry.chat);
    }

    /// Keeps one call in one chat, its group's when it was a group's (#1471). Returns whether
    /// `entry`, kept as `id`, is still to be filed.
    ///
    /// A missed call's notice names only the device that rang: a group call that waited offline,
    /// or whose ring here lapsed before the notice came, reaches [`Self::missed_call_entry`] with
    /// no word of its group, and would be filed in the caller's private chat. The phone's record
    /// of the call, and the call that rang here, name the group. So an entry for a group finds
    /// the same call filed under any other chat and takes it from there, and an entry for any
    /// other chat is not filed where its group already holds it.
    fn settle_misfiled_call(&mut self, entry: &CallEntry, id: &str) -> bool {
        use crate::model::ChatKind;
        let in_group = |chat: &str| ChatKind::from_id(chat) == ChatKind::Group;
        let elsewhere = match self
            .archive
            .call_entry_elsewhere(id, &entry.chat, entry.timestamp)
        {
            Ok(chats) => chats,
            Err(error) => {
                log::warn!("[CALL] the call's other entries could not be read: {error}");
                return true;
            }
        };
        if !in_group(&entry.chat) {
            return !elsewhere.iter().any(|chat| in_group(chat));
        }
        for chat in elsewhere.into_iter().filter(|chat| !in_group(chat)) {
            match self.archive.delete_message(&chat, id) {
                Ok(_) => {
                    log::info!("[CALL] a group call's entry moved to its group");
                    self.emit(Event::MessageDeleted {
                        chat: chat.clone(),
                        id: id.to_owned(),
                    });
                    self.emit_chat(&chat);
                }
                Err(error) => log::warn!("[CALL] a misfiled call entry stays: {error}"),
            }
        }
        true
    }

    /// Removes the call entries earlier versions filed under our own chat,
    /// where a call log record that listed us beside the person called put
    /// them (#919). Nobody calls themselves, so none of them belongs there;
    /// the phone's own call-log messages are left alone.
    pub(super) fn drop_own_chat_calls(&mut self) {
        let Some(me) = self.me_pn.clone().or_else(|| self.me_lid.clone()) else {
            return;
        };
        let chat = self.canonical_str(&me);
        let ids = match self.archive.local_call_entries(&chat) {
            Ok(ids) => ids,
            Err(error) => {
                log::warn!("[CALL] our own chat's call entries could not be read: {error}");
                return;
            }
        };
        if ids.is_empty() {
            return;
        }
        log::info!(
            "[CALL] removing {} call entries from our own chat",
            ids.len()
        );
        for id in ids {
            match self.archive.delete_message(&chat, &id) {
                Ok(_) => self.emit(Event::MessageDeleted {
                    chat: chat.clone(),
                    id,
                }),
                Err(error) => log::warn!("[CALL] a call entry in our own chat stays: {error}"),
            }
        }
        self.emit_chat(&chat);
    }

    /// Removes MultiZap's own entries for a call once the phone's own message
    /// for it is filed, so the chat shows the call once.
    pub(super) fn retire_local_call_twins(&mut self, message: &Message) {
        if !matches!(message.content, Content::Call { .. })
            || message.id.starts_with(crate::model::CALL_ENTRY_PREFIX)
        {
            return;
        }
        let twins =
            match self
                .archive
                .local_call_twins(&message.chat, message.timestamp, message.from_me)
            {
                Ok(twins) => twins,
                Err(error) => {
                    log::warn!("[CALL] the chat's call entries could not be read: {error}");
                    return;
                }
            };
        for id in twins {
            match self.archive.delete_message(&message.chat, &id) {
                Ok(_) => self.emit(Event::MessageDeleted {
                    chat: message.chat.clone(),
                    id,
                }),
                Err(error) => log::warn!("[CALL] a duplicate call entry stays: {error}"),
            }
        }
    }

    /// Files a call this worker took part in once it is over.
    fn file_finished_call(&mut self, call: &Call, update: &CallUpdate) {
        let Some(status) = update.outcome else {
            return;
        };
        // A call joined through a link belongs to no chat, and is filed under
        // the id kept for such calls.
        let link = update.group.as_ref().is_some_and(|group| group.link);
        // Everyone the call service's roster reported as on the call, minus our own entry, plus
        // this account when its own outcome says it was there: the service lists our entry on a
        // call we started, and a call that only rang here must not put us on it.
        let participants = call.group_people().and_then(|people| {
            let me = self.me();
            // The archive's canonical id is what tells one person from another: a participant
            // named once by privacy id and once by phone number is counted once.
            let mut others: Vec<String> = people
                .iter()
                .map(|id| self.canonical_str(id.as_str()))
                .filter(|id| *id != me)
                .collect();
            others.sort_unstable();
            others.dedup();
            // A call cut off before it was up never put this account on it, whatever the
            // service calls the outcome.
            let was_up = update.started.is_some();
            let on_call = account_was_on_call(status)
                && (status != calls::CallOutcome::ConnectionLost || was_up);
            let count = others.len() as u32 + u32::from(on_call);
            (count > 0).then_some(count)
        });
        self.file_call_entry(CallEntry {
            chat: if link {
                crate::model::CALL_LINK_CHAT.to_owned()
            } else {
                update.chat.clone()
            },
            caller: update.group.as_ref().and_then(|group| group.caller.clone()),
            call_id: call.call_id().to_owned(),
            from_me: update.direction == crate::model::CallDirection::Outgoing,
            timestamp: call.began(),
            video: call.carried_video(),
            status,
            duration: update
                .started
                .map_or(0, |started| started.elapsed().as_secs()),
            group: call.is_group(),
            participants,
        });
    }

    /// Files a call the phone reports as missed while this device was away.
    ///
    /// The notice names only who rang, never a group, so it is filed under the caller; a group
    /// call it reported moves to its group once the phone's record names it, and is not filed
    /// here at all when the group already holds it (see [`Self::settle_misfiled_call`]).
    pub(super) fn missed_call_entry(&mut self, call: &whatsapp_rust::types::call::MissedCall) {
        // A group call's notice can come from the call service itself (`@call`), which is no chat
        // to file it in; the phone's own call log files that one in its group.
        if matches!(call.from.server, whatsapp_rust::prelude::Server::Call) {
            return;
        }
        let chat = self.canonical(&call.from);
        self.file_call_entry(CallEntry {
            chat,
            caller: None,
            call_id: call.call_id.clone(),
            from_me: false,
            timestamp: call.timestamp.as_secs(),
            video: false,
            status: calls::CallOutcome::Missed,
            duration: 0,
            group: false,
            // The notice names nobody on the call.
            participants: None,
        });
    }

    /// Files a call from the phone's call log: synced as it happens, or sent
    /// with history when this device was linked.
    pub(super) fn call_log_entry(
        &mut self,
        call_id: &str,
        creator: Option<&Jid>,
        from_me: Option<bool>,
        record: &wa::CallLogRecord,
    ) {
        use wa::call_log_record::CallResult;
        let Some(from_me) = from_me else {
            return;
        };
        let Some(status) = record_status(record, from_me) else {
            return;
        };
        let group = record
            .group_jid
            .as_deref()
            .and_then(|jid| jid.parse::<Jid>().ok());
        let chat = match (&group, from_me) {
            (Some(group), _) => self.canonical(group),
            (None, false) => match creator {
                Some(creator) => self.canonical(&creator.to_non_ad()),
                None => return,
            },
            // Our own call: the other side is its participant. The record
            // can list us too, and a call filed under us lands in "Message
            // yourself" (#919).
            (None, true) => match record
                .participants
                .iter()
                .filter_map(|participant| participant.user_jid.as_deref())
                .filter_map(|jid| jid.parse::<Jid>().ok())
                .map(|peer| self.canonical(&peer.to_non_ad()))
                .find(|peer| !self.is_me(peer))
            {
                Some(peer) => peer,
                None => return,
            },
        };
        // The phone's record names who placed a group call it did not.
        let caller = (group.is_some() && !from_me)
            .then(|| creator.map(|creator| self.canonical(&creator.to_non_ad())))
            .flatten();
        let participants = group.is_some().then(|| {
            counted_people(
                record
                    .participants
                    .iter()
                    .filter(|participant| participant.call_result == Some(CallResult::CONNECTED))
                    .filter_map(|participant| participant.user_jid.as_deref()),
                account_was_on_call(status),
            )
        });
        self.file_call_entry(CallEntry {
            chat,
            caller,
            call_id: call_id.to_owned(),
            from_me,
            timestamp: record.start_time.unwrap_or(0),
            video: record.is_video.unwrap_or(false),
            status,
            duration: record.duration.unwrap_or(0).max(0) as u64,
            group: group.is_some(),
            participants: participants.flatten(),
        });
    }

    /// Hands the Calls page this account's calls.
    pub(super) fn emit_call_log(&mut self) {
        match self.archive.call_log(crate::archive::CALL_LOG_LIMIT) {
            Ok(entries) => self.emit(Event::CallLog(entries)),
            Err(error) => log::warn!("[CALL] the call log could not be read: {error}"),
        }
    }
}

/// What a call-log record says became of a call; `None` for a call that has
/// not happened yet or is still going on.
fn record_status(record: &wa::CallLogRecord, from_me: bool) -> Option<calls::CallOutcome> {
    use calls::CallOutcome as Status;
    use wa::call_log_record::CallResult;
    Some(match record.call_result? {
        CallResult::CONNECTED => Status::Answered,
        CallResult::REJECTED => Status::Declined,
        CallResult::ACCEPTEDELSEWHERE => Status::AnsweredElsewhere,
        CallResult::MISSED => Status::Missed,
        CallResult::CANCELLED | CallResult::ABANDONED | CallResult::UNAVAILABLE => {
            if from_me {
                Status::NoAnswer
            } else {
                Status::Missed
            }
        }
        CallResult::INVALID | CallResult::FAILED => Status::Failed,
        CallResult::UPCOMING | CallResult::ONGOING => return None,
        _ => return None,
    })
}

/// A call-log message in a chat, as WhatsApp files a call there.
pub(super) fn call_log_content(log: &wa::message::CallLogMessage) -> Content {
    use calls::CallOutcome as Status;
    use wa::message::call_log_message::CallOutcome;
    let status = match log.call_outcome {
        Some(CallOutcome::CONNECTED) | None => Status::Answered,
        Some(CallOutcome::REJECTED) => Status::Declined,
        Some(CallOutcome::ACCEPTED_ELSEWHERE) => Status::AnsweredElsewhere,
        Some(CallOutcome::FAILED) => Status::Failed,
        Some(CallOutcome::ONGOING) => Status::Answered,
        // Missed, silenced while Do Not Disturb was on or for an unknown
        // caller: either way nobody answered.
        _ => Status::Missed,
    };
    let group = log.participants.len() > 1;
    let participants = if group {
        counted_people(
            log.participants
                .iter()
                .filter(|participant| participant.call_outcome == Some(CallOutcome::CONNECTED))
                .filter_map(|participant| participant.jid.as_deref()),
            account_was_on_call(status),
        )
    } else {
        None
    };
    Content::Call {
        video: log.is_video.unwrap_or(false),
        status,
        duration: log.duration_secs.unwrap_or(0).max(0) as u64,
        group,
        participants,
    }
}

/// Whether this account was on the call: answered here or on another of its devices, or cut off
/// after the call was up. One that only rang, one refused, and one that never connected did not
/// put this account on it, and so must not be counted among the people who were.
fn account_was_on_call(status: calls::CallOutcome) -> bool {
    use calls::CallOutcome as Status;
    matches!(
        status,
        Status::Answered | Status::AnsweredElsewhere | Status::ConnectionLost
    )
}

/// How many people a call's own record says were on it: the people it lists as having connected,
/// each counted once, plus this account when the record says it was on the call.
///
/// A record can list a person's device more than once, so the ids are compared without their
/// device suffix. Only the count comes back: who was on the call is never kept.
fn counted_people<'a>(ids: impl Iterator<Item = &'a str>, ours: bool) -> Option<u32> {
    let mut people: Vec<String> = Vec::new();
    for id in ids {
        let Ok(jid) = id.parse::<Jid>() else {
            continue;
        };
        let person = jid.to_non_ad_string();
        if !people.contains(&person) {
            people.push(person);
        }
    }
    let count = people.len() as u32 + u32::from(ours);
    (count > 0).then_some(count)
}

/// A missed call the phone filed as a bare notice in a chat's history.
pub(super) fn missed_call_stub(stub: wa::web_message_info::StubType) -> Option<Content> {
    use wa::web_message_info::StubType;
    let (video, group) = match stub {
        StubType::CALL_MISSED_VOICE => (false, false),
        StubType::CALL_MISSED_VIDEO => (true, false),
        StubType::CALL_MISSED_GROUP_VOICE => (false, true),
        StubType::CALL_MISSED_GROUP_VIDEO => (true, true),
        _ => return None,
    };
    Some(Content::Call {
        video,
        status: calls::CallOutcome::Missed,
        duration: 0,
        group,
        // A notice that the call was missed carries no roster.
        participants: None,
    })
}

/// Device discovery off the worker thread: enumerating opens every audio device to name it, so it
/// runs on a blocking thread rather than on the async loop, where a slow device would hold up
/// message handling and the call's own events.
async fn discover_devices() -> calls::DeviceList {
    tokio::task::spawn_blocking(calls::devices)
        .await
        .unwrap_or_default()
}

/// What WhatsApp answered for a new call link, in the window's terms: only a
/// link MultiZap would join itself is handed over.
fn call_link_of(
    answer: Result<whatsapp_rust::types::group_call::CallLink, whatsapp_rust::CallError>,
) -> Result<calls::CallLink, calls::CallLinkFailure> {
    match answer {
        Ok(link) => calls::CallLink::new(link.url()).ok_or_else(|| {
            log::warn!("[CALL] WhatsApp answered with a call link MultiZap cannot use");
            calls::CallLinkFailure::Failed
        }),
        Err(error) => {
            log::warn!("[CALL] could not create a call link: {error}");
            Err(calls::CallLinkFailure::Failed)
        }
    }
}

/// What the window says when the call service refused a group call we started. The plain words
/// are a catalog key the window translates; any other refusal keeps the generic failure.
fn group_refusal_text(locale: crate::i18n::Locale, refusal: &calls::GroupRefusal) -> String {
    if refusal.not_enabled {
        calls::GROUP_CALLS_NOT_ENABLED.to_owned()
    } else {
        crate::i18n::gettext(locale, "The call could not be started: {detail}")
            .replace("{detail}", &refusal.detail)
    }
}

/// The devices answering a ringing call opens, from its selections checked against the machine.
/// A voice call opens no camera, so its camera stays as picked, unchecked: resolving it would
/// replace a camera picked in Settings with the first one listed, which turning video on would
/// then open, and an unplugged one would be named lost on a call that never uses it. Turning video
/// on checks it then.
fn answered_devices(
    devices: &calls::DeviceList,
    (microphone, speaker, camera): (Option<String>, Option<String>, Option<String>),
    video: bool,
) -> calls::ResolvedDevices {
    if video {
        return calls::resolve_devices(devices, microphone, speaker, camera);
    }
    let mut resolved = calls::resolve_devices(devices, microphone, speaker, None);
    resolved.camera = camera;
    resolved
}

/// The devices a call starts on, from those picked in Settings: checked against the machine's
/// list so one that is unplugged falls back to the default and is named as lost. A voice call
/// takes no camera; a video call with no camera picked takes the first one listed.
fn preferred_call_devices(
    devices: &calls::DeviceList,
    preferred: &crate::settings::DevicePreferences,
    video: bool,
) -> calls::ResolvedDevices {
    let mut resolved = calls::resolve_devices(
        devices,
        preferred.microphone.clone(),
        preferred.speaker.clone(),
        video.then(|| preferred.camera.clone()).flatten(),
    );
    if !video {
        resolved.camera = None;
    }
    preferred.name_lost(&mut resolved.lost_devices);
    resolved
}

/// Whether a chat can take a one-to-one call.
///
/// The interface only draws the call buttons on a person's chat or a group's (which goes to
/// [`Worker::start_group_call`]), but the worker is the boundary rather than the interface: a
/// channel or a broadcast list reaching the 1:1 builder would be refused by the protocol at best
/// and misbehave at worst, so the JID is checked here as well.
fn callable_chat(chat: &str) -> bool {
    matches!(
        crate::model::ChatKind::from_id(chat),
        crate::model::ChatKind::Direct
    )
}

/// Whether an offer may ring in `chat`: a one-to-one offer in a direct chat, a group call's in its
/// group, or, for a call among several people with no group behind it, in its creator's chat.
fn rings_in(chat: &str, group: bool) -> bool {
    match crate::model::ChatKind::from_id(chat) {
        crate::model::ChatKind::Direct => true,
        crate::model::ChatKind::Group => group,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The task inside `create_call_link` hands the window WhatsApp's link,
    /// and turns a refusal, or a link MultiZap would not join itself, into a
    /// plain failure that names no link.
    #[test]
    fn a_created_call_link_is_handed_over_and_anything_else_fails() {
        use whatsapp_rust::CallError;
        use whatsapp_rust::types::group_call::{CallLink as Made, CallLinkMedia};
        let made =
            |token: &str, media| Made::builder().token(token.to_owned()).media(media).build();
        let link = call_link_of(Ok(made("AbCdEf1234567890", CallLinkMedia::Video))).unwrap();
        assert!(link.video());
        assert_eq!(link.token(), "AbCdEf1234567890");
        let voice = call_link_of(Ok(made("AbCdEf1234567890", CallLinkMedia::Audio))).unwrap();
        assert!(!voice.video());
        // `CallLink::new` takes no link without a token.
        assert_eq!(
            call_link_of(Ok(made("", CallLinkMedia::Audio))),
            Err(calls::CallLinkFailure::Failed)
        );
        assert_eq!(
            call_link_of(Err(CallError::Response("refused".into()))),
            Err(calls::CallLinkFailure::Failed)
        );
        assert_eq!(
            call_link_of(Err(CallError::EmptyCallId)),
            Err(calls::CallLinkFailure::Failed)
        );
    }

    fn machine() -> calls::DeviceList {
        calls::DeviceList {
            microphones: vec![calls::AudioDevice {
                id: "usb-mic".into(),
                label: "USB Microphone".into(),
            }],
            speakers: vec![calls::AudioDevice {
                id: "headset".into(),
                label: "Headset".into(),
            }],
            cameras: vec![
                calls::CameraDevice {
                    id: "0".into(),
                    label: "Integrated Camera".into(),
                },
                calls::CameraDevice {
                    id: "1".into(),
                    label: "USB Webcam".into(),
                },
            ],
        }
    }

    #[test]
    fn a_call_starts_on_the_devices_picked_in_settings() {
        let picked = crate::settings::DevicePreferences {
            microphone: Some("usb-mic".into()),
            speaker: Some("headset".into()),
            camera: Some("1".into()),
            ..Default::default()
        };
        let video = preferred_call_devices(&machine(), &picked, true);
        assert_eq!(video.microphone.as_deref(), Some("usb-mic"));
        assert_eq!(video.speaker.as_deref(), Some("headset"));
        assert_eq!(video.camera.as_deref(), Some("1"));
        assert!(video.lost_devices.is_empty());

        let voice = preferred_call_devices(&machine(), &picked, false);
        assert_eq!(voice.microphone.as_deref(), Some("usb-mic"));
        assert_eq!(voice.camera, None, "a voice call opens no camera");
    }

    #[test]
    fn nothing_picked_is_the_default_sound_and_the_first_camera() {
        let none = crate::settings::DevicePreferences::default();
        let resolved = preferred_call_devices(&machine(), &none, true);
        assert_eq!(resolved.microphone, None);
        assert_eq!(resolved.speaker, None);
        assert_eq!(resolved.camera.as_deref(), Some("0"));
    }

    #[test]
    fn an_unplugged_pick_falls_back_and_is_named() {
        let picked = crate::settings::DevicePreferences {
            microphone: Some("gone-mic".into()),
            speaker: None,
            camera: Some("gone-camera".into()),
            ..Default::default()
        };
        let resolved = preferred_call_devices(&machine(), &picked, true);
        assert_eq!(resolved.microphone, None);
        assert_eq!(resolved.camera.as_deref(), Some("0"));
        let kinds: Vec<_> = resolved.lost_devices.iter().map(|lost| lost.kind).collect();
        assert_eq!(
            kinds,
            vec![calls::DeviceKind::Microphone, calls::DeviceKind::Camera]
        );
    }

    /// Turning a voice call into video with a camera that is gone names it, and a camera that is
    /// still there names nothing.
    #[test]
    fn an_unplugged_camera_is_named_when_a_voice_call_gains_video() {
        let lost = calls::lost_camera(&machine(), Some("gone-camera")).expect("named");
        assert_eq!(lost.kind, calls::DeviceKind::Camera);
        assert_eq!(calls::lost_camera(&machine(), Some("1")), None);
        assert_eq!(calls::lost_camera(&machine(), None), None);
        assert_eq!(
            calls::lost_camera(&calls::DeviceList::default(), Some("gone-camera")),
            None,
            "an empty list knows nothing about what is plugged in"
        );

        let mut call = Call::test_snapshot("5511999999999@s.whatsapp.net");
        call.set_lost_devices(vec![calls::LostDevice {
            kind: calls::DeviceKind::Microphone,
            name: "USB mic".into(),
        }]);
        call.note_lost_device(lost);
        let kinds: Vec<_> = call
            .update()
            .lost_devices
            .iter()
            .map(|lost| lost.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![calls::DeviceKind::Microphone, calls::DeviceKind::Camera],
            "the microphone's warning stays"
        );
    }

    /// Answering a voice call keeps the camera picked in Settings for a later turn to video, even
    /// one unplugged now, and names nothing lost; a video call checks it and falls back.
    #[test]
    fn answering_a_voice_call_leaves_its_camera_for_video_later() {
        let picked = || {
            (
                Some("usb-mic".to_owned()),
                None,
                Some("gone-camera".to_owned()),
            )
        };
        let voice = answered_devices(&machine(), picked(), false);
        assert_eq!(voice.microphone.as_deref(), Some("usb-mic"));
        assert_eq!(voice.camera.as_deref(), Some("gone-camera"));
        assert!(voice.lost_devices.is_empty(), "{:?}", voice.lost_devices);

        let settings_camera = answered_devices(&machine(), (None, None, Some("1".into())), false);
        assert_eq!(settings_camera.camera.as_deref(), Some("1"));
        assert_eq!(
            answered_devices(&machine(), (None, None, None), false).camera,
            None,
            "nothing picked stays the first camera, read when video starts"
        );

        let video = answered_devices(&machine(), picked(), true);
        assert_eq!(video.camera.as_deref(), Some("0"));
        assert_eq!(
            video
                .lost_devices
                .iter()
                .map(|lost| lost.kind)
                .collect::<Vec<_>>(),
            vec![calls::DeviceKind::Camera]
        );
    }

    #[test]
    fn a_ringing_call_starts_on_the_picked_devices() {
        let mut call = Call::test_snapshot("5511999999999@s.whatsapp.net");
        call.prefer_devices(&crate::settings::DevicePreferences {
            microphone: Some("usb-mic".into()),
            speaker: Some("headset".into()),
            camera: Some("1".into()),
            ..Default::default()
        });
        let (microphone, speaker, camera) = call.selections();
        assert_eq!(microphone.as_deref(), Some("usb-mic"));
        assert_eq!(speaker.as_deref(), Some("headset"));
        assert_eq!(
            camera.as_deref(),
            Some("1"),
            "a voice call keeps the picked camera, which turning video on opens"
        );
    }

    /// A call that rang here and whose end never arrived must not keep the account busy: the next
    /// offer would be refused at once, and the caller would hear one ring and the call drop.
    #[test]
    fn a_ring_whose_end_never_came_does_not_refuse_the_next_call() {
        use crate::calls::test_offers::{GROUP, group_offer};
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let mut call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        call.rang_ago(calls::RING_LIMIT - std::time::Duration::from_secs(5));
        worker.call = Some(CallRuntime::new(call, None));

        // Still ringing: a second offer meets a busy account.
        assert!(
            worker.call_busy(),
            "a call that is still ringing holds the slot"
        );

        // Rung past any offer with no word of its end: the slot is free again.
        if let Some(runtime) = worker.call.as_mut() {
            runtime
                .call
                .rang_ago(calls::RING_LIMIT + std::time::Duration::from_secs(1));
        }
        assert!(!worker.call_busy(), "a lapsed ring frees the slot");
        assert!(worker.call.is_none());
        let ended = events
            .try_iter()
            .find_map(|event| match event {
                Event::Call(update) => Some(update),
                _ => None,
            })
            .expect("the window hears the ring ended");
        assert_eq!(ended.phase, calls::CallPhase::Failed);
        assert_eq!(ended.outcome, Some(calls::CallOutcome::Missed));
    }

    /// A second Accept clicked while the first answer was on its way reaches the worker after the
    /// call is up. It leaves that call alone: no error, no teardown, no update (#1024).
    #[tokio::test]
    async fn a_second_answer_leaves_the_answered_call_up() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let call = Call::test_answered(crate::calls::test_offers::GROUP);
        let generation = call.generation();
        worker.call = Some(CallRuntime::new(call, None));
        worker.answer_call(generation).await;
        let call = &worker.call.as_ref().expect("the call is still here").call;
        assert_eq!(call.phase(), calls::CallPhase::Accepted);
        let events: Vec<Event> = events.try_iter().collect();
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Error(_) | Event::Call(_))),
            "nothing is reported for an answer that came twice"
        );
    }

    /// A decline that cannot reach WhatsApp still ends the call here. The window took the call
    /// down at the press; left ringing here it would refuse every other offer as busy until its
    /// ring lapsed two minutes later.
    #[tokio::test]
    async fn a_decline_without_a_connection_ends_the_call_here() {
        use crate::calls::test_offers::{GROUP, group_offer};
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        assert!(worker.client.is_none(), "the test worker has no connection");
        let call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        let generation = call.generation();
        worker.call = Some(CallRuntime::new(call, None));
        worker.decline_call(generation).await;
        assert!(worker.call.is_none(), "the call slot is free at once");
        assert!(!worker.call_busy(), "so the next offer can ring");
        let ended = events
            .try_iter()
            .find_map(|event| match event {
                Event::Call(update) => Some(update),
                _ => None,
            })
            .expect("the call's end is published");
        assert_eq!(ended.phase, calls::CallPhase::Ended);
        assert_eq!(ended.outcome, Some(calls::CallOutcome::Declined));
    }

    /// An answer with no connection to send it over ends the call here and says why, instead of
    /// leaving it ringing behind a screen that already drew it as picked up.
    #[tokio::test]
    async fn an_answer_without_a_connection_ends_the_call_and_says_why() {
        use crate::calls::test_offers::{GROUP, group_offer};
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        let generation = call.generation();
        worker.call = Some(CallRuntime::new(call, None));
        worker.answer_call(generation).await;
        assert!(worker.call.is_none(), "the call slot is free at once");
        let events: Vec<Event> = events.try_iter().collect();
        assert!(
            events.iter().any(|event| matches!(event, Event::Error(_))),
            "the reader is told why the call could not be answered"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Call(update) if update.phase == calls::CallPhase::Failed
        )));
    }

    /// Pictures the window has not read yet are not queued for it: the events channel carries one
    /// notice per stream, and it hands over the newest picture.
    #[tokio::test]
    async fn call_pictures_do_not_pile_up_behind_a_slow_window() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let call = Call::test_answered(crate::calls::test_offers::GROUP);
        worker.call = Some(CallRuntime::new(call, None));
        let pictures: Vec<_> = (0..4u8)
            .map(|shade| {
                Arc::new(egui::ColorImage::new(
                    [2, 2],
                    vec![egui::Color32::from_gray(shade); 4],
                ))
            })
            .collect();
        for picture in &pictures {
            worker
                .call_frame(VideoTick::Local(Arc::clone(picture)))
                .await;
        }
        let notices: Vec<_> = events
            .try_iter()
            .filter_map(|event| match event {
                Event::CallVideo { local, .. } => Some(local.expect("our own preview")),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "one notice for four pictures");
        let shown = notices[0].take().expect("a picture waits");
        assert!(Arc::ptr_eq(&shown, &pictures[3]), "the newest one");
        drop(notices);

        worker
            .call_frame(VideoTick::Local(Arc::clone(&pictures[0])))
            .await;
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::CallVideo { local: Some(_), .. })),
            "once read, the next picture is announced"
        );
    }

    /// A camera the call went on without waiting for, and that then failed, is shown off at once;
    /// only one the person turned on says why. A camera switched away from before it failed is no
    /// longer the call's concern.
    #[tokio::test]
    async fn a_camera_that_fails_after_the_call_went_on_is_shown_off() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (call, ticks) = Call::test_with_camera(
            crate::calls::test_offers::GROUP,
            crate::calls::SLOW_TEST_CAMERA,
        );
        worker.call = Some(CallRuntime::new(call, Some(ticks.clone())));
        let word = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match ticks.recv().await {
                    Ok(word @ VideoTick::CameraFailed { .. }) => break word,
                    Ok(_) => {}
                    Err(error) => panic!("the camera's channel closed: {error}"),
                }
            }
        })
        .await
        .expect("the camera's failure is reported");
        let VideoTick::CameraFailed { camera, error, .. } = word.clone() else {
            unreachable!()
        };

        worker
            .call_frame(VideoTick::CameraFailed {
                camera: camera + 1,
                error: error.clone(),
                asked: true,
            })
            .await;
        assert!(
            events.try_iter().next().is_none(),
            "another camera's failure changes nothing"
        );

        worker.call_frame(word).await;
        let said: Vec<Event> = events.try_iter().collect();
        assert!(
            !said.iter().any(|event| matches!(event, Event::Error(_))),
            "a camera the call started with fails quietly"
        );
        assert!(
            said.iter()
                .any(|event| matches!(event, Event::Call(update) if !update.camera_on)),
            "the screen shows the camera off"
        );

        worker
            .call_frame(VideoTick::CameraFailed {
                camera,
                error,
                asked: true,
            })
            .await;
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_))),
            "one the person turned on says why"
        );
    }

    /// Answering, declining and hanging up name the call they are for. A call that ended, with
    /// another ringing in its place before the worker read the command, leaves the new one alone:
    /// it is not picked up, declined or ended for the call the reader saw.
    #[tokio::test]
    async fn a_command_for_a_call_that_ended_leaves_the_next_one_ringing() {
        use crate::calls::test_offers::{CALL_ID, GROUP, group_offer};
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let first = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        let gone = first.generation();
        worker.call = Some(CallRuntime::new(first, None));
        assert!(worker.call_resolved(CALL_ID, None), "the first call ends");
        assert!(worker.call.is_none());
        let second = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        let ringing = second.generation();
        worker.call = Some(CallRuntime::new(second, None));
        let _ = events.try_iter().count();

        worker.answer_call(gone).await;
        worker.decline_call(gone).await;
        worker.hangup_call(gone).await;
        let call = &worker
            .call
            .as_ref()
            .expect("the second call is still here")
            .call;
        assert_eq!(call.generation(), ringing);
        assert_eq!(
            call.phase(),
            calls::CallPhase::Incoming,
            "and still ringing"
        );
        assert!(events.try_iter().next().is_none(), "nothing was done to it");

        // Named, it is the one ended.
        worker.hangup_call(ringing).await;
        assert!(worker.call.is_none());
    }

    /// A group call reaches the window under the app's own ids, without our own roster entry, and
    /// is filed in its group, under the member who rang, once it is over.
    #[tokio::test]
    async fn a_group_call_is_drawn_and_filed_under_its_group() {
        use crate::calls::test_offers::{GROUP, group_offer, member};
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.archive.ensure_chat(GROUP, "Book club").unwrap();
        // The caller's privacy id is known to be this phone number; ours is our own.
        worker
            .lid_to_pn
            .insert("200000000000001".to_owned(), "15550002222".to_owned());
        worker.me_lid = Some("200000000000009@lid".to_owned());
        let incoming = group_offer(vec![
            member("200000000000001", true),
            member("200000000000002", true),
            member("200000000000009", true),
        ]);
        let call = Call::ringing(GROUP.to_owned(), Box::new(incoming), false);
        let update = call.update();
        worker.call = Some(CallRuntime::new(call, None));
        worker.emit_call(update);
        let drawn = events
            .try_iter()
            .find_map(|event| match event {
                Event::Call(update) => Some(update),
                _ => None,
            })
            .expect("the call rings");
        assert_eq!(drawn.chat, GROUP);
        let group = drawn.group.expect("a group call");
        assert_eq!(group.caller.as_deref(), Some("15550002222@s.whatsapp.net"));
        let ids: Vec<&str> = group.participants.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            ["15550002222@s.whatsapp.net", "200000000000002@lid"],
            "named by phone number where known, and without us"
        );

        // A member's picture reaches the window under their chat id, and turns their tile.
        let image = std::sync::Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::BLACK));
        worker
            .call_frame(VideoTick::RemoteFrom {
                sender: "200000000000001:5@lid".parse().unwrap(),
                image,
            })
            .await;
        let events: Vec<Event> = events.try_iter().collect();
        assert!(events.iter().any(|event| matches!(
            event,
            Event::CallVideo { from: Some(id), remote: Some(_), .. }
                if id == "15550002222@s.whatsapp.net"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            Event::Call(update) if update.group.as_ref().is_some_and(|group| group.participants[0].video)
        )));

        // The caller gives up before we answer: a missed group call, in the group.
        assert!(worker.call_resolved(crate::calls::test_offers::CALL_ID, None));
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1);
        let entry = &filed[0];
        assert_eq!(entry.chat, GROUP);
        assert_eq!(entry.sender, "15550002222@s.whatsapp.net");
        assert!(!entry.from_me);
        assert!(matches!(
            entry.content,
            Content::Call {
                group: true,
                status: calls::CallOutcome::Missed,
                ..
            }
        ));
    }

    /// A worker whose account created the call [`group_offer`] offers, by the privacy id its number
    /// was learned for.
    ///
    /// [`group_offer`]: crate::calls::test_offers::group_offer
    fn creators_worker() -> (Worker, std::sync::mpsc::Receiver<Event>) {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.me_pn = Some("15550002222@s.whatsapp.net".to_owned());
        worker
            .lid_to_pn
            .insert("200000000000001".to_owned(), "15550002222".to_owned());
        (worker, events)
    }

    /// Whether the window was told of a call.
    fn told_of_a_call(events: &std::sync::mpsc::Receiver<Event>) -> bool {
        events
            .try_iter()
            .any(|event| matches!(event, Event::Call(_) | Event::PhoneOnlyCall(_)))
    }

    /// Starting a group call on the phone and inviting someone offers it to this device too: it
    /// does not ring, whether or not group calls are on, and whoever the offer says it is from,
    /// while we are on the call (#1163).
    #[tokio::test]
    async fn a_group_call_this_account_started_on_the_phone_does_not_ring_here() {
        use crate::calls::test_offers::{CALL_ID, group_offer, member};
        for enabled in [true, false] {
            let _group_calls = calls::override_group_calls(enabled);
            let ours = group_offer(vec![
                member("200000000000001", true),
                member("200000000000002", false),
            ]);
            let mut from_the_service = ours.clone();
            from_the_service.from = format!("{CALL_ID}@call").parse().unwrap();
            let mut from_a_member = from_the_service.clone();
            from_a_member.participant = Some("200000000000002:7@lid".parse().unwrap());
            let mut without_a_roster = from_a_member.clone();
            without_a_roster.group = None;
            for offer in [ours, from_the_service, from_a_member, without_a_roster] {
                let (mut worker, events) = creators_worker();
                worker.call_signaling(&offer).await;
                assert!(worker.call.is_none());
                assert!(worker.phone_only_calls.is_empty());
                assert!(!told_of_a_call(&events));
            }
        }
    }

    /// Someone on a group call we started and left rings us back: the offer still names us as the
    /// call's creator, and it rings.
    #[tokio::test]
    async fn being_called_back_to_a_group_call_we_started_rings() {
        use crate::calls::test_offers::{CALL_ID, group_offer, member};
        let _on = calls::override_group_calls(true);
        let mut offer = group_offer(vec![
            member("200000000000001", false),
            member("200000000000002", true),
        ]);
        offer.from = format!("{CALL_ID}@call").parse().unwrap();
        offer.participant = Some("200000000000002:7@lid".parse().unwrap());
        let (mut worker, events) = creators_worker();
        worker.call_signaling(&offer).await;
        assert!(worker.call.is_some());
        assert!(told_of_a_call(&events));
    }

    /// With group calls off, a group's offer never becomes this worker's call: the window is told
    /// who is calling, nothing is sent back, the worker stays free for another call, and the call
    /// is filed in its group as it ends, as one that rang here and was answered on the phone.
    #[tokio::test]
    async fn with_group_calls_off_a_group_call_rings_on_the_phone_only() {
        use crate::calls::test_offers::{CALL_ID, GROUP, group_offer, member};
        let _off = calls::override_group_calls(false);
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.archive.ensure_chat(GROUP, "Book club").unwrap();
        worker
            .lid_to_pn
            .insert("200000000000001".to_owned(), "15550002222".to_owned());
        let incoming = group_offer(vec![
            member("200000000000001", true),
            member("200000000000002", false),
        ]);
        worker.call_signaling(&incoming).await;
        assert!(worker.call.is_none(), "the worker stays free");
        let first: Vec<Event> = events.try_iter().collect();
        assert!(
            !first.iter().any(|event| matches!(event, Event::Call(_))),
            "no call screen"
        );
        let told = first
            .iter()
            .find_map(|event| match event {
                Event::PhoneOnlyCall(update) => Some(update),
                _ => None,
            })
            .expect("the window is told");
        assert_eq!(told.chat, GROUP);
        assert_eq!(told.phase, calls::CallPhase::Incoming);
        assert_eq!(
            told.group
                .as_ref()
                .and_then(|group| group.caller.as_deref()),
            Some("15550002222@s.whatsapp.net")
        );
        // The same offer again is the same call.
        worker.call_signaling(&incoming).await;
        assert_eq!(worker.phone_only_calls.len(), 1);

        // Answered on the phone: filed in the group, and the window takes its word back.
        assert!(worker.call_resolved(CALL_ID, Some(calls::CallOutcome::AnsweredElsewhere)));
        assert!(worker.phone_only_calls.is_empty());
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].chat, GROUP);
        assert_eq!(filed[0].sender, "15550002222@s.whatsapp.net");
        assert!(matches!(
            filed[0].content,
            Content::Call {
                group: true,
                status: calls::CallOutcome::AnsweredElsewhere,
                ..
            }
        ));
        assert!(events.try_iter().any(|event| matches!(
            event,
            Event::PhoneOnlyCall(update) if !update.phase.is_live()
        )));
    }

    /// With group calls off, a group call or a call link cannot be started here even if asked:
    /// the window hears it was not placed, and a link says why.
    #[tokio::test]
    async fn with_group_calls_off_nothing_starts_a_group_call() {
        let _off = calls::override_group_calls(false);
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        worker
            .start_call(
                "120363000000000009@g.us".to_owned(),
                false,
                7,
                cancel.clone(),
            )
            .await;
        worker
            .join_call_link("AbCdEf1234567890".to_owned(), true, 8, cancel)
            .await;
        assert!(worker.call.is_none());
        let events: Vec<Event> = events.try_iter().collect();
        for generation in [7, 8] {
            assert!(
                events.iter().any(|event| matches!(
                    event,
                    Event::Call(update) if update.generation == generation && !update.phase.is_live()
                )),
                "{generation} was not placed"
            );
        }
        assert!(events.iter().any(
            |event| matches!(event, Event::Error(message) if message == calls::CALL_LINKS_OFF)
        ));
    }

    /// Without a connection to WhatsApp a call link is refused at once, saying why, and with
    /// group calls off it is refused whatever the connection; nothing is left waiting.
    #[tokio::test]
    async fn a_call_link_is_not_created_without_a_connection_or_group_calls() {
        for (enabled, expected) in [
            (true, calls::CallLinkFailure::Offline),
            (false, calls::CallLinkFailure::Failed),
        ] {
            let _switch = calls::override_group_calls(enabled);
            let (mut worker, events, _, _) = super::super::receipt_tests::worker();
            worker
                .handle_command(Command::CreateCallLink { video: true })
                .await;
            let answers: Vec<_> = events
                .try_iter()
                .filter_map(|event| match event {
                    Event::CallLinkCreated { video, result } => Some((video, result)),
                    _ => None,
                })
                .collect();
            assert!(
                matches!(answers.as_slice(), [(true, Err(failure))] if *failure == expected),
                "group calls {enabled}: {answers:?}"
            );
        }
    }

    /// A call joined through a link is filed under the id kept for such calls, which no chat
    /// has, and reaches the Calls page without making a chat of it.
    #[test]
    fn a_call_link_call_is_filed_for_the_calls_page_only() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.file_call_entry(CallEntry {
            chat: crate::model::CALL_LINK_CHAT.to_owned(),
            caller: None,
            call_id: "LINKCALL".to_owned(),
            from_me: true,
            timestamp: 1_000,
            video: true,
            status: calls::CallOutcome::Answered,
            duration: 75,
            group: true,
            participants: None,
        });
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].chat, crate::model::CALL_LINK_CHAT);
        assert!(
            worker
                .archive
                .chat(crate::model::CALL_LINK_CHAT)
                .unwrap()
                .is_none(),
            "no chat is made for it"
        );
        let events: Vec<Event> = events.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::CallLog(_)))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Messages { .. } | Event::ChatUpdated(_)))
        );
    }

    #[test]
    fn a_group_call_rings_in_its_group_and_nowhere_else() {
        assert!(rings_in("15551234567@s.whatsapp.net", false));
        assert!(
            rings_in("15551234567@s.whatsapp.net", true),
            "a call with no group"
        );
        assert!(rings_in("12345-67890@g.us", true));
        assert!(
            !rings_in("12345-67890@g.us", false),
            "a one-to-one offer never rings as a group's"
        );
        assert!(!rings_in("1234567890@broadcast", true));
        assert!(!rings_in("1234567890@newsletter", true));
    }

    #[test]
    fn only_a_one_to_one_chat_can_be_called() {
        assert!(callable_chat("15551234567@s.whatsapp.net"));
        assert!(callable_chat("123456789012345@lid"));
        assert!(!callable_chat("12345-67890@g.us"));
        assert!(!callable_chat("1234567890@broadcast"));
        assert!(!callable_chat("1234567890@newsletter"));
    }

    #[test]
    fn the_phones_call_log_says_how_each_call_ended() {
        use calls::CallOutcome as Status;
        use wa::call_log_record::CallResult;
        let record = |result| {
            let mut record = wa::CallLogRecord::default();
            record.call_result = result;
            record
        };
        assert_eq!(
            record_status(&record(Some(CallResult::CONNECTED)), true),
            Some(Status::Answered)
        );
        assert_eq!(
            record_status(&record(Some(CallResult::REJECTED)), false),
            Some(Status::Declined)
        );
        assert_eq!(
            record_status(&record(Some(CallResult::ACCEPTEDELSEWHERE)), false),
            Some(Status::AnsweredElsewhere)
        );
        // A call nobody picked up: unanswered when we placed it, missed when
        // it rang here.
        assert_eq!(
            record_status(&record(Some(CallResult::CANCELLED)), true),
            Some(Status::NoAnswer)
        );
        assert_eq!(
            record_status(&record(Some(CallResult::CANCELLED)), false),
            Some(Status::Missed)
        );
        assert_eq!(
            record_status(&record(Some(CallResult::FAILED)), true),
            Some(Status::Failed)
        );
        // Calls still to come or still going on are not filed yet.
        assert_eq!(
            record_status(&record(Some(CallResult::ONGOING)), true),
            None
        );
        assert_eq!(record_status(&record(None), true), None);
    }

    #[test]
    fn a_call_log_message_reads_as_a_call() {
        use wa::message::call_log_message::CallOutcome;
        let mut log = wa::message::CallLogMessage::default();
        log.is_video = Some(true);
        log.call_outcome = Some(CallOutcome::CONNECTED);
        log.duration_secs = Some(754);
        assert!(matches!(
            call_log_content(&log),
            Content::Call {
                video: true,
                status: calls::CallOutcome::Answered,
                duration: 754,
                group: false,
                participants: None,
            }
        ));
        let mut missed = wa::message::CallLogMessage::default();
        missed.call_outcome = Some(CallOutcome::MISSED);
        assert!(matches!(
            call_log_content(&missed),
            Content::Call {
                video: false,
                status: calls::CallOutcome::Missed,
                duration: 0,
                ..
            }
        ));
    }

    /// How many people a call's own record says were on it: the ids it lists as connected, each
    /// person once, plus this account when the record says it was on the call. A record that names
    /// nobody leaves the entry without a count rather than with zero people.
    #[test]
    fn a_records_people_are_counted_once_each() {
        let ids = [
            "4917000000001@lid",
            "4917000000001:4@lid",
            "not a jid",
            "4917000000002@s.whatsapp.net",
        ];
        assert_eq!(
            counted_people(ids.into_iter(), false),
            Some(2),
            "the same person under two device ids is one person, and a malformed id is nobody"
        );
        assert_eq!(
            counted_people(ids.into_iter(), true),
            Some(3),
            "the account is one of the people on the call"
        );
        assert_eq!(counted_people(["not a jid"].into_iter(), false), None);
        assert_eq!(counted_people(std::iter::empty(), false), None);
        assert_eq!(counted_people(std::iter::empty(), true), Some(1));
    }

    /// Whether the entry's own outcome puts this account on the call: a call that only rang, one
    /// refused, and one that never connected did not.
    #[test]
    fn only_an_answered_call_puts_this_account_on_it() {
        use calls::CallOutcome as Status;
        for status in [
            Status::Answered,
            Status::AnsweredElsewhere,
            Status::ConnectionLost,
        ] {
            assert!(account_was_on_call(status), "{status:?}");
        }
        for status in [
            Status::Missed,
            Status::NoAnswer,
            Status::Declined,
            Status::DeclinedElsewhere,
            Status::Busy,
            Status::Failed,
        ] {
            assert!(!account_was_on_call(status), "{status:?}");
        }
    }

    /// A group's call-log message counts the people it lists as having connected, and only them:
    /// a member who refused, a member named twice, and an id that is not one are not people who
    /// were on the call.
    #[test]
    fn a_group_call_log_message_counts_who_connected() {
        use wa::message::call_log_message::{CallOutcome, CallParticipant};
        let participant = |jid: &str, outcome: CallOutcome| {
            let mut person = CallParticipant::default();
            person.jid = Some(jid.to_owned());
            person.call_outcome = Some(outcome);
            person
        };
        let mut log = wa::message::CallLogMessage::default();
        log.is_video = Some(true);
        log.call_outcome = Some(CallOutcome::CONNECTED);
        log.duration_secs = Some(754);
        log.participants = vec![
            participant("4917000000001@s.whatsapp.net", CallOutcome::CONNECTED),
            participant("4917000000001:4@s.whatsapp.net", CallOutcome::CONNECTED),
            participant("4917000000002@s.whatsapp.net", CallOutcome::REJECTED),
        ];
        assert!(
            matches!(
                call_log_content(&log),
                Content::Call {
                    group: true,
                    status: calls::CallOutcome::Answered,
                    participants: Some(2),
                    ..
                }
            ),
            "we were on it and so was one other person: {:?}",
            call_log_content(&log)
        );

        // Nobody connected: a missed group call shows no count rather than zero people.
        let mut missed = wa::message::CallLogMessage::default();
        missed.call_outcome = Some(CallOutcome::MISSED);
        missed.participants = vec![
            participant("4917000000001@s.whatsapp.net", CallOutcome::REJECTED),
            participant("4917000000002@s.whatsapp.net", CallOutcome::REJECTED),
        ];
        assert!(matches!(
            call_log_content(&missed),
            Content::Call {
                group: true,
                status: calls::CallOutcome::Missed,
                participants: None,
                ..
            }
        ));

        // A one-to-one call has nobody to count.
        let mut alone = wa::message::CallLogMessage::default();
        alone.call_outcome = Some(CallOutcome::CONNECTED);
        alone.participants = vec![participant(
            "4917000000001@s.whatsapp.net",
            CallOutcome::CONNECTED,
        )];
        assert!(matches!(
            call_log_content(&alone),
            Content::Call {
                group: false,
                participants: None,
                ..
            }
        ));
    }

    /// The phone's own record of a group call files how many people were on it, and only that:
    /// no name, number, or id of anyone on the call is kept.
    #[tokio::test]
    async fn the_phones_group_record_files_how_many_were_on_the_call() {
        use wa::call_log_record::{CallResult, ParticipantInfo};
        let (mut worker, _events, _inbox, _wa) = super::super::receipt_tests::worker();
        let group = "120363000000000009@g.us";
        let person = |jid: &str, result: CallResult| {
            let mut info = ParticipantInfo::default();
            info.user_jid = Some(jid.to_owned());
            info.call_result = Some(result);
            info
        };
        let mut record = wa::CallLogRecord::default();
        record.call_result = Some(CallResult::CONNECTED);
        record.group_jid = Some(group.to_owned());
        record.duration = Some(754);
        record.start_time = Some(1_700_000_000);
        record.participants = vec![
            person("4917000000001@s.whatsapp.net", CallResult::CONNECTED),
            person("4917000000001:9@s.whatsapp.net", CallResult::CONNECTED),
            person("4917000000002@s.whatsapp.net", CallResult::REJECTED),
        ];
        worker.call_log_entry("CALLGROUP1", None, Some(true), &record);
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].chat, group);
        assert!(
            matches!(
                filed[0].content,
                Content::Call {
                    group: true,
                    status: calls::CallOutcome::Answered,
                    participants: Some(2),
                    ..
                }
            ),
            "this account and one other person: {:?}",
            filed[0].content
        );
        let stored = serde_json::to_string(&filed[0].content).unwrap();
        assert!(stored.contains("\"participants\":2"), "{stored}");
        assert!(
            !stored.contains("4917000000001") && !stored.contains("4917000000002"),
            "only the number is kept: {stored}"
        );
    }

    /// The phone's record of our own call can list this account beside the person called: the
    /// call is filed under that person, never under "Message yourself", and a record naming
    /// nobody else is not filed at all (#919).
    #[tokio::test]
    async fn our_own_call_is_filed_under_the_person_called_not_ourselves() {
        use wa::call_log_record::{CallResult, ParticipantInfo};
        let me = "4917000000001@s.whatsapp.net";
        let peer = "4917000000002@s.whatsapp.net";
        let person = |jid: &str| {
            let mut info = ParticipantInfo::default();
            info.user_jid = Some(jid.to_owned());
            info.call_result = Some(CallResult::CONNECTED);
            info
        };
        let record = |people: &[&str]| {
            let mut record = wa::CallLogRecord::default();
            record.call_result = Some(CallResult::CONNECTED);
            record.duration = Some(7);
            record.start_time = Some(1_700_000_000);
            record.participants = people.iter().map(|jid| person(jid)).collect();
            record
        };
        let (mut worker, _events, _inbox, _wa) = super::super::receipt_tests::worker();
        worker.me_pn = Some(me.to_owned());
        worker.me_lid = Some("200000000000009@lid".to_owned());
        worker.call_log_entry(
            "CALLOWN1",
            None,
            Some(true),
            &record(&["4917000000001:9@s.whatsapp.net", peer]),
        );
        worker.call_log_entry(
            "CALLOWN2",
            None,
            Some(true),
            &record(&["200000000000009@lid", me]),
        );
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1, "{filed:?}");
        assert_eq!(filed[0].chat, peer);
        assert!(filed[0].from_me);
    }

    /// Call entries an earlier version filed under our own chat are removed
    /// when we connect; the phone's own call messages there, and entries in
    /// other chats, stay (#919).
    #[tokio::test]
    async fn call_entries_filed_under_our_own_chat_are_removed() {
        use crate::model::{CallStatus, Content, Delivery, Message};
        let me = "4917000000001@s.whatsapp.net";
        let peer = "4917000000002@s.whatsapp.net";
        let call = |chat: &str, id: &str| Message {
            id: id.to_owned(),
            chat: chat.to_owned(),
            sender: me.to_owned(),
            sender_name: None,
            from_me: true,
            timestamp: 1_700_000_000,
            history_order: None,
            content: Content::Call {
                video: false,
                status: CallStatus::Answered,
                duration: 7,
                group: false,
                participants: None,
            },
            status: Delivery::None,
            delivered_at: None,
            read_at: None,
            quoted: None,
            reactions: Vec::new(),
            edited: false,
            mentions: Vec::new(),
            forwarded: false,
            thumbnail: None,
        };
        let (mut worker, _events, _inbox, _wa) = super::super::receipt_tests::worker();
        worker.me_pn = Some(me.to_owned());
        let local = format!("{}OWN1", crate::model::CALL_ENTRY_PREFIX);
        for (chat, id) in [(me, local.as_str()), (me, "PHONE1"), (peer, local.as_str())] {
            worker.ensure_chat(chat, None);
            worker
                .archive
                .insert_message(&call(chat, id), None)
                .unwrap();
        }
        worker.drop_own_chat_calls();
        assert!(worker.archive.message(me, &local).unwrap().is_none());
        assert!(worker.archive.message(me, "PHONE1").unwrap().is_some());
        assert!(worker.archive.message(peer, &local).unwrap().is_some());
    }

    /// A group call this device handled is filed with how many people were on it. One answered
    /// here counts this account with the members the roster named; one that only rang, and one
    /// cut off before it came up, count the members and not us.
    #[tokio::test]
    async fn a_group_call_entry_says_how_many_people_were_on_it() {
        use crate::calls::test_offers::{CALL_ID, GROUP, group_offer, member};
        use calls::CallOutcome as Status;
        let _on = calls::override_group_calls(true);
        for (outcome, expected) in [
            (Some(Status::Answered), 2),
            (None, 1),
            (Some(Status::ConnectionLost), 1),
        ] {
            let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
            worker.archive.ensure_chat(GROUP, "Book club").unwrap();
            worker.me_lid = Some("200000000000009@lid".to_owned());
            let incoming = group_offer(vec![
                member("200000000000001", true),
                member("200000000000002", false),
                member("200000000000009", true),
            ]);
            worker.call_signaling(&incoming).await;
            assert!(worker.call.is_some(), "the group's call rings here");
            assert!(worker.call_resolved(CALL_ID, outcome));
            let filed = worker.archive.call_log(10).unwrap();
            assert_eq!(filed.len(), 1);
            assert!(
                matches!(
                    filed[0].content,
                    Content::Call {
                        group: true,
                        participants: Some(count),
                        ..
                    } if count == expected
                ),
                "{outcome:?}: the member on the roster, our own entry left out, and this account only when it answered: {:?}",
                filed[0].content
            );
        }
    }

    #[test]
    fn only_missed_call_notices_become_calls() {
        use wa::web_message_info::StubType;
        assert!(matches!(
            missed_call_stub(StubType::CALL_MISSED_GROUP_VIDEO),
            Some(Content::Call {
                video: true,
                group: true,
                status: calls::CallOutcome::Missed,
                ..
            })
        ));
        assert!(matches!(
            missed_call_stub(StubType::CALL_MISSED_VOICE),
            Some(Content::Call {
                video: false,
                group: false,
                ..
            })
        ));
        assert!(missed_call_stub(StubType::GROUP_CREATE).is_none());
    }

    /// The notice of a missed call names only the device that rang (#1471): a group call that
    /// waited offline, or whose `offer_notice` did, reaches the worker as `MissedCall` from the
    /// member who started it, with no word of the group.
    fn missed_notice(
        from: &str,
        call_id: &str,
        timestamp: i64,
    ) -> whatsapp_rust::types::call::MissedCall {
        whatsapp_rust::types::call::MissedCall::new(
            from.parse().unwrap(),
            call_id.to_owned(),
            whatsapp_rust::Timestamp::from_secs(timestamp).unwrap(),
            whatsapp_rust::types::call::MissedReason::Offline,
        )
    }

    /// The phone's record of a group call that rang us and was not answered.
    fn missed_group_record(group: &str, timestamp: i64) -> wa::CallLogRecord {
        let mut record = wa::CallLogRecord::default();
        record.call_result = Some(wa::call_log_record::CallResult::MISSED);
        record.group_jid = Some(group.to_owned());
        record.is_video = Some(true);
        record.start_time = Some(timestamp);
        record
    }

    /// The local entry ids of the calls filed under `chat`.
    fn filed_under(worker: &Worker, chat: &str) -> Vec<String> {
        worker.archive.local_call_entries(chat).unwrap()
    }

    /// A missed group call is filed in its group, never in the private chat of the member who
    /// rang (#1471), whichever comes first: the notice, which names only the caller, or the
    /// phone's record, which names the group.
    #[tokio::test]
    async fn a_missed_group_call_is_filed_in_its_group_not_with_its_caller() {
        use crate::calls::test_offers::GROUP;
        let caller = "4917000000001@s.whatsapp.net";
        let creator: Jid = caller.parse().unwrap();
        let at = 1_700_000_000;
        let entry = format!("{}GROUPMISSED", crate::model::CALL_ENTRY_PREFIX);

        // The notice first: it lands under the caller, the only chat it can name, and the
        // phone's record then moves the call to its group.
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        worker.missed_call_entry(&missed_notice(caller, "GROUPMISSED", at));
        assert_eq!(filed_under(&worker, caller), std::slice::from_ref(&entry));
        worker.call_log_entry(
            "GROUPMISSED",
            Some(&creator),
            Some(false),
            &missed_group_record(GROUP, at + 3),
        );
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1, "the call is filed once: {filed:?}");
        assert_eq!(filed[0].chat, GROUP);
        assert_eq!(filed[0].sender, caller, "under the member who rang");
        assert!(matches!(
            filed[0].content,
            Content::Call {
                group: true,
                video: true,
                status: calls::CallOutcome::Missed,
                ..
            }
        ));
        assert!(filed_under(&worker, caller).is_empty());
        assert!(
            events.try_iter().any(|event| matches!(
                &event,
                Event::MessageDeleted { chat, id } if chat == caller && *id == entry
            )),
            "the caller's chat lets the misfiled entry go"
        );

        // The record first: the notice that follows files nothing under the caller.
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        worker.call_log_entry(
            "GROUPMISSED",
            Some(&creator),
            Some(false),
            &missed_group_record(GROUP, at),
        );
        worker.missed_call_entry(&missed_notice(caller, "GROUPMISSED", at + 3));
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1, "the call is filed once: {filed:?}");
        assert_eq!(filed[0].chat, GROUP);
        assert!(filed_under(&worker, caller).is_empty());
    }

    /// A group call that rang here and lapsed is filed in its group; the caller's notice that the
    /// call was missed, arriving after the slot was let go, files nothing under the caller (#1471).
    #[test]
    fn a_late_notice_of_a_lapsed_group_ring_stays_out_of_the_callers_chat() {
        use crate::calls::test_offers::{CALL_ID, CREATOR, GROUP, group_offer};
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        worker.archive.ensure_chat(GROUP, "Book club").unwrap();
        let mut call = Call::ringing(GROUP.to_owned(), Box::new(group_offer(Vec::new())), false);
        let began = call.began();
        call.rang_ago(calls::RING_LIMIT + std::time::Duration::from_secs(1));
        worker.call = Some(CallRuntime::new(call, None));
        worker.let_lapsed_ring_go();
        assert!(worker.call.is_none(), "the lapsed ring let the slot go");
        assert!(
            !worker.call_resolved(CALL_ID, None),
            "the call is no longer this worker's"
        );
        worker.missed_call_entry(&missed_notice(CREATOR, CALL_ID, began));
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1, "the call is filed once: {filed:?}");
        assert_eq!(filed[0].chat, GROUP);
        assert!(filed_under(&worker, CREATOR).is_empty());
    }

    /// A one-to-one call missed while this device was away is filed under the person who rang, as
    /// before; the phone's record of it lands on the same entry.
    #[tokio::test]
    async fn a_missed_call_from_a_person_stays_in_their_chat() {
        let caller = "4917000000001@s.whatsapp.net";
        let creator: Jid = caller.parse().unwrap();
        let at = 1_700_000_000;
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        worker.missed_call_entry(&missed_notice(caller, "PERSONMISSED", at));
        let mut record = wa::CallLogRecord::default();
        record.call_result = Some(wa::call_log_record::CallResult::MISSED);
        record.start_time = Some(at + 3);
        worker.call_log_entry("PERSONMISSED", Some(&creator), Some(false), &record);
        let filed = worker.archive.call_log(10).unwrap();
        assert_eq!(filed.len(), 1, "{filed:?}");
        assert_eq!(filed[0].chat, caller);
        assert!(matches!(
            filed[0].content,
            Content::Call {
                group: false,
                status: calls::CallOutcome::Missed,
                ..
            }
        ));
    }

    /// A 1:1 call of ours whose offer is still with the library, as `start_call` leaves it: the
    /// runtime's events are the offer's answer, which the test delivers itself through the
    /// sender it gets back, and `cancel` is the window's flag.
    fn placing(
        worker: &mut Worker,
        generation: u64,
    ) -> (
        async_channel::Sender<CallRuntimeEvent>,
        Arc<std::sync::atomic::AtomicBool>,
    ) {
        let (answers, events) = async_channel::bounded(1);
        let call = Call::test_placing(crate::calls::test_offers::PERSON, generation);
        let mut runtime = CallRuntime::joining(call, None, events);
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        runtime.cancel = Some(Arc::clone(&cancel));
        worker.call = Some(runtime);
        (answers, cancel)
    }

    /// A call we picked up whose answer is still with the library, as `answer_call` leaves it.
    fn answering(worker: &mut Worker) -> (async_channel::Sender<CallRuntimeEvent>, u64) {
        let (answers, events) = async_channel::bounded(1);
        let call = Call::test_answered(crate::calls::test_offers::PERSON);
        let generation = call.generation();
        worker.call = Some(CallRuntime::joining(call, None, events));
        (answers, generation)
    }

    /// The updates the window was handed for the call `generation`.
    fn updates_for(events: &std::sync::mpsc::Receiver<Event>, generation: u64) -> Vec<CallUpdate> {
        events
            .try_iter()
            .filter_map(|event| match event {
                Event::Call(update) if update.generation == generation => Some(*update),
                _ => None,
            })
            .collect()
    }

    /// Placing a call waits on the network on a task of its own, so the account goes on meanwhile.
    /// Hung up before the library answers, the call lets go of the slot at once, files nothing
    /// (no offer of ours is known to have gone out), and its runtime's channel is closed, so the
    /// answer, when it comes, goes back to the task that forwards it, which ends the call it set
    /// up with the peer.
    #[tokio::test]
    async fn a_call_hung_up_while_its_offer_is_on_its_way_frees_the_slot_at_once() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (answers, _cancel) = placing(&mut worker, 41);
        assert!(worker.call_busy(), "a call being placed holds the slot");

        worker.hangup_call(41).await;
        assert!(worker.call.is_none(), "the slot is free at once");
        assert!(!worker.call_busy());
        assert!(
            answers.is_closed(),
            "the offer's answer can no longer reach a call, so it is ended where it lands"
        );
        assert!(
            answers
                .send(CallRuntimeEvent::Placed(Err("late".to_owned())))
                .await
                .is_err()
        );
        let ended = updates_for(&events, 41);
        assert!(
            ended.iter().all(|update| !update.phase.is_live()),
            "{ended:?}"
        );
        assert!(
            worker.archive.call_log(10).unwrap().is_empty(),
            "nothing is filed"
        );
    }

    /// The window gives up on a call that stays placing too long and only raises its flag. The
    /// worker does not keep that call until the library answers: the next call or offer finds
    /// the slot free.
    #[tokio::test]
    async fn a_call_the_window_gave_up_on_while_placing_does_not_hold_the_slot() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (answers, cancel) = placing(&mut worker, 42);
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(!worker.call_busy(), "the slot is free");
        assert!(worker.call.is_none());
        assert!(answers.is_closed());
        let ended = updates_for(&events, 42);
        assert!(
            matches!(ended.as_slice(), [update] if update.phase == calls::CallPhase::Failed),
            "{ended:?}"
        );
    }

    /// Another offer arriving while our call is being placed meets a busy account, as it did
    /// when the worker waited for the offer, and the call being placed is left alone.
    #[tokio::test]
    async fn an_offer_while_a_call_is_being_placed_is_refused_and_leaves_it_placing() {
        use crate::calls::test_offers::person_offer;
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (_answers, _cancel) = placing(&mut worker, 43);
        worker.call_signaling(&person_offer("OTHERCALL")).await;
        let call = &worker.call.as_ref().expect("still placing").call;
        assert_eq!(call.generation(), 43);
        assert_eq!(call.phase(), calls::CallPhase::Placing);
        assert!(
            !events
                .try_iter()
                .any(|event| matches!(event, Event::Call(_))),
            "the other offer does not ring"
        );
    }

    /// The peer's phone can ring, and say so, before the offer's answer reaches this loop. What
    /// it sends meanwhile is kept, and applied once the offer's answer names the call; a stanza
    /// for some other call is dropped, and only so many are kept.
    #[tokio::test]
    async fn signaling_that_beats_the_offers_answer_is_applied_once_the_call_is_known() {
        use crate::calls::test_offers::preaccept;
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (_answers, _cancel) = placing(&mut worker, 44);
        worker.call_signaling(&preaccept("OURCALL")).await;
        worker.call_signaling(&preaccept("SOMEONEELSE")).await;
        let runtime = worker.call.as_ref().expect("still placing");
        assert_eq!(runtime.call.phase(), calls::CallPhase::Placing);
        assert_eq!(runtime.early.len(), 2);
        assert!(updates_for(&events, 44).is_empty(), "nothing is drawn yet");

        // The offer went out as OURCALL: what the peer said about it is applied, in order.
        worker.call.as_mut().unwrap().call.test_went_out("OURCALL");
        worker.apply_early_signaling();
        let runtime = worker.call.as_ref().expect("the call goes on");
        assert_eq!(runtime.call.phase(), calls::CallPhase::Ringing);
        assert!(runtime.early.is_empty());
        assert!(
            updates_for(&events, 44)
                .iter()
                .any(|update| update.phase == calls::CallPhase::Ringing)
        );

        // Kept only while the call's id is unknown, and never without bound.
        let (_answers, _cancel) = placing(&mut worker, 45);
        for _ in 0..EARLY_SIGNALING + 4 {
            worker.call_signaling(&preaccept("OURCALL")).await;
        }
        assert_eq!(worker.call.as_ref().unwrap().early.len(), EARLY_SIGNALING);
    }

    /// An offer the library could not send ends the call and says why; one the window had
    /// already given up on ends without a word.
    #[tokio::test]
    async fn an_offer_that_could_not_go_out_ends_the_call_and_says_why() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (_answers, _cancel) = placing(&mut worker, 46);
        worker
            .call_runtime(CallRuntimeEvent::Placed(Err("no devices".to_owned())))
            .await;
        assert!(worker.call.is_none());
        let said: Vec<Event> = events.try_iter().collect();
        assert!(
            said.iter()
                .any(|event| matches!(event, Event::Error(text) if text.contains("no devices")))
        );
        assert!(said.iter().any(|event| matches!(
            event,
            Event::Call(update) if update.generation == 46 && update.phase == calls::CallPhase::Failed
        )));

        let (_answers, cancel) = placing(&mut worker, 47);
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        worker
            .call_runtime(CallRuntimeEvent::Placed(Err("no devices".to_owned())))
            .await;
        assert!(worker.call.is_none());
        assert!(
            !events
                .try_iter()
                .any(|event| matches!(event, Event::Error(_))),
            "a call nobody waits for says nothing"
        );
    }

    /// A logout or a removal while a call task is on its way lets the call go, and closes its
    /// runtime's channel, ending an answer already waiting there rather than dropping the call it
    /// set up: nothing of it stays for the next account.
    #[tokio::test]
    async fn letting_the_call_go_ends_an_answer_still_on_its_way_or_waiting() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let (answers, _cancel) = placing(&mut worker, 48);
        answers
            .send(CallRuntimeEvent::Placed(Err("waiting".to_owned())))
            .await
            .unwrap();
        worker.shutdown_call().await;
        assert!(worker.call.is_none());
        assert!(answers.is_closed());
        assert!(
            answers.is_empty(),
            "the waiting answer was taken, to be ended"
        );

        let (answers, _) = answering(&mut worker);
        worker.shutdown_call().await;
        assert!(worker.call.is_none());
        assert!(answers.is_closed());
    }

    /// Each call's task answers on a channel of that call's own: the answer of a call hung up
    /// cannot reach the call placed after it, and neither can a command naming the old one.
    #[tokio::test]
    async fn an_old_calls_answer_never_reaches_the_next_call() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let (old, _cancel) = placing(&mut worker, 49);
        worker.hangup_call(49).await;
        let (_new, _cancel) = placing(&mut worker, 50);
        assert!(
            old.send(CallRuntimeEvent::Placed(Err("old".to_owned())))
                .await
                .is_err()
        );
        worker.hangup_call(49).await;
        let call = &worker.call.as_ref().expect("the new call goes on").call;
        assert_eq!(call.generation(), 50);
        assert_eq!(call.phase(), calls::CallPhase::Placing);
    }

    /// Answering waits on the network on a task of its own too. Meanwhile a second offer meets a
    /// busy account and the call is left alone; the library's refusal ends the call and says why;
    /// a hang-up frees the slot at once and closes the answer's channel.
    #[tokio::test]
    async fn a_call_being_answered_is_busy_ends_on_a_refusal_and_hangs_up_at_once() {
        use crate::calls::test_offers::person_offer;
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (_answers, generation) = answering(&mut worker);
        worker.call_signaling(&person_offer("OTHERCALL")).await;
        assert_eq!(
            worker
                .call
                .as_ref()
                .map(|runtime| runtime.call.generation()),
            Some(generation),
            "the offer is refused as busy"
        );
        worker.answer_call(generation).await;
        assert!(worker.call.is_some(), "a second Accept changes nothing");

        worker
            .call_runtime(CallRuntimeEvent::Answered(Err("relay".to_owned())))
            .await;
        assert!(worker.call.is_none());
        let said: Vec<Event> = events.try_iter().collect();
        assert!(
            said.iter()
                .any(|event| matches!(event, Event::Error(text) if text.contains("relay")))
        );
        assert!(said.iter().any(|event| matches!(
            event,
            Event::Call(update) if update.generation == generation && update.phase == calls::CallPhase::Failed
        )));

        let (answers, generation) = answering(&mut worker);
        worker.hangup_call(generation).await;
        assert!(worker.call.is_none());
        assert!(answers.is_closed());
    }

    /// Letting the call go on the way out waits for an answer still on its way: the library
    /// answers a moment after the call was let go, and the task forwarding that answer, which
    /// ends the call it set up, is seen through before the connection it would end it over stops.
    #[tokio::test]
    async fn letting_the_call_go_waits_for_an_answer_still_on_its_way() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let (library, answers) = async_channel::bounded(1);
        let events = forward_answer(&mut worker.call_tasks, answers, CallRuntimeEvent::Placed);
        let call = Call::test_placing(crate::calls::test_offers::PERSON, 60);
        worker.call = Some(CallRuntime::joining(call, None, events));
        let late = library.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let _ = late.send(Err("late".to_owned())).await;
        });
        worker.shutdown_call().await;
        assert!(worker.call.is_none());
        assert!(
            library.is_closed(),
            "the answer that came after the call was let go was seen through"
        );
        assert!(worker.call_tasks.is_empty());
    }

    /// A library that never answers does not hold quitting: the wait ends at its deadline.
    #[tokio::test]
    async fn letting_the_call_go_waits_no_longer_than_its_deadline() {
        let (mut worker, _events, _, _) = super::super::receipt_tests::worker();
        let (_library, answers) =
            async_channel::bounded::<Result<whatsapp_rust::voip::CallHandle, String>>(1);
        let events = forward_answer(&mut worker.call_tasks, answers, CallRuntimeEvent::Placed);
        let_answers_go(&mut worker.call_tasks, &events);
        let settled = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            worker.settle_call_tasks(std::time::Duration::from_millis(100)),
        )
        .await;
        assert!(settled.is_ok(), "the wait ended at its deadline");
        assert!(worker.call_tasks.is_empty());
    }

    /// Unlinking ends the call before the logout, which closes the link it is ended over. The
    /// logout is announced through the library's own event, so a call still here once the command
    /// returns would have waited for that.
    #[tokio::test]
    async fn unlinking_ends_the_call_before_the_logout() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (_session, bot) = super::super::receipt_tests::offline_bot().await;
        worker.client = Some(bot.client());
        let (answers, generation) = answering(&mut worker);
        worker.handle_command(Command::Unlink).await;
        assert!(worker.call.is_none());
        assert!(answers.is_closed());
        assert!(
            updates_for(&events, generation)
                .iter()
                .any(|update| !update.phase.is_live()),
            "the window lets the call go"
        );
    }

    /// Removing the account ends its call while the link is still up, before the bot stops and
    /// the account is reported removed: a call let go after the bot stopped could not be ended
    /// with the peer.
    #[tokio::test]
    async fn removing_the_account_ends_its_call_before_the_link_stops() {
        let (mut worker, events, _, _) = super::super::receipt_tests::worker();
        let (answers, generation) = answering(&mut worker);
        worker.handle_command(Command::RemoveAccount).await;
        assert!(worker.call.is_none());
        assert!(
            answers.is_closed(),
            "the answer on its way is ended where it lands"
        );
        let said: Vec<Event> = events.try_iter().collect();
        let ended = said.iter().position(|event| {
            matches!(
                event,
                Event::Call(update) if update.generation == generation && !update.phase.is_live()
            )
        });
        let removed = said
            .iter()
            .position(|event| matches!(event, Event::AccountRemoved));
        assert!(
            matches!((ended, removed), (Some(ended), Some(removed)) if ended < removed),
            "{ended:?} {removed:?}"
        );
    }
}
