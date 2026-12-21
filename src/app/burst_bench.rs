//! What a catch-up costs the window: the worker's events for a backlog of
//! messages, applied by the real frame (`App::background_frame`, which polls
//! each account's backend and applies what it holds), with one account and
//! with two, the second beside the first or in no pane. `catch_up_bench`
//! measures the worker filing the same backlog; this measures the interface
//! thread, which draws nothing while it applies what arrived.
//!
//! Ignored, so it never runs with the suite. Run it alone:
//!
//! ```sh
//! cargo test --release --lib burst_bench -- --ignored --nocapture
//! ```
//!
//! The events are the worker's own, captured once from a catch-up filed into
//! a fresh archive on a thread of its own, with the times they reached the
//! window. Replayed, the window takes a frame whenever something has arrived
//! and takes the next one a frame interval later, or once applying the last
//! one ends if that took longer, so a slow frame gathers more for the next.
//! Each frame's time is the whole `background_frame`, without drawing.
//!
//! `MULTIZAP_BENCH_MESSAGES` and `MULTIZAP_BENCH_CHATS` size the backlog as
//! in `catch_up_bench`, `MULTIZAP_BENCH_LISTED` lists that many older chats
//! in each account first, `MULTIZAP_BENCH_LOADED` holds that many older
//! messages of each of the backlog's chats in memory, and
//! `MULTIZAP_BENCH_SAMPLES` sets the runs per layout. All the data is
//! synthetic.
//!
//! One test here runs with the suite: a smaller catch-up, through the same
//! frames, leaves every account's chat list and conversations exactly as
//! filing each event alone, with every loaded row indexed, did.

use super::*;
use crate::backend::Event;
use std::collections::BTreeMap;

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// The window draws at most once a vsync.
const FRAME: Duration = Duration::from_micros(16_667);

/// The variant's name, for the profile.
fn kind(event: &Event) -> String {
    let text = format!("{event:?}");
    let end = text
        .find(|c: char| !c.is_alphanumeric())
        .unwrap_or(text.len());
    text[..end].to_owned()
}

/// A copy of `event`, for the variants a catch-up sends; `None` for any
/// other, which the benchmark then names.
fn copy(event: &Event) -> Option<Event> {
    Some(match event {
        Event::ChatUpdated(chat) => Event::ChatUpdated(chat.clone()),
        Event::Incoming {
            chat,
            message,
            notify,
        } => Event::Incoming {
            chat: chat.clone(),
            message: message.clone(),
            notify: *notify,
        },
        Event::Messages {
            chat,
            messages,
            older,
            complete,
        } => Event::Messages {
            chat: chat.clone(),
            messages: messages.clone(),
            older: *older,
            complete: *complete,
        },
        Event::MessageUpdated(message) => Event::MessageUpdated(message.clone()),
        Event::ChatSharedChanged(chat) => Event::ChatSharedChanged(chat.clone()),
        Event::Chats(chats) => Event::Chats(chats.clone()),
        Event::Contacts(contacts) => Event::Contacts(contacts.clone()),
        Event::Receipts(receipts) => Event::Receipts(receipts.clone()),
        Event::Statuses(statuses) => Event::Statuses(statuses.clone()),
        Event::Syncing(syncing) => Event::Syncing(*syncing),
        Event::SyncProgress(percent) => Event::SyncProgress(*percent),
        Event::Typing {
            chat,
            sender,
            activity,
        } => Event::Typing {
            chat: chat.clone(),
            sender: sender.clone(),
            activity: *activity,
        },
        Event::Avatar { id, full, path } => Event::Avatar {
            id: id.clone(),
            full: *full,
            path: path.clone(),
        },
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// One account, on screen.
    One,
    /// Two accounts, the second in the pane beside the first.
    Beside,
    /// Two accounts, the second in no pane.
    OffScreen,
}

/// The burst's chat ids, as `catch_up_bench` names them.
fn burst_chat(index: usize) -> String {
    if index.is_multiple_of(3) {
        format!("1203630000{index:05}@g.us")
    } else {
        format!("1202555{index:05}@s.whatsapp.net")
    }
}

/// What the window holds before the burst: `listed` older chats in each
/// account's list, and `loaded` older messages of each of the burst's chats
/// in memory, as a chat opened or prefetched earlier has.
struct Before {
    listed: usize,
    loaded: usize,
    /// One message of each of the burst's chats, to copy older ones from.
    samples: BTreeMap<String, Message>,
}

impl Before {
    fn new(burst: &[(Duration, Event)]) -> Self {
        let mut samples = BTreeMap::new();
        for (_, event) in burst {
            if let Event::Messages { chat, messages, .. } = event
                && let Some(message) = messages.first()
            {
                samples
                    .entry(chat.clone())
                    .or_insert_with(|| message.clone());
            }
        }
        Self {
            listed: setting("MULTIZAP_BENCH_LISTED", 500),
            loaded: setting("MULTIZAP_BENCH_LOADED", 0),
            samples,
        }
    }

    fn conversations(&self) -> HashMap<ChatId, Conversation> {
        if self.loaded == 0 {
            return HashMap::new();
        }
        self.samples
            .iter()
            .map(|(chat, sample)| {
                let messages = (0..self.loaded)
                    .map(|n| {
                        let mut message = sample.clone();
                        message.id = format!("L{n}");
                        message.timestamp = 1_700_000_000 + n as i64;
                        message
                    })
                    .collect();
                (
                    chat.clone(),
                    Conversation {
                        messages,
                        ..Conversation::default()
                    },
                )
            })
            .collect()
    }
}

/// A window laid out as `layout`, each account holding what `before` says
/// and showing one of the burst's chats, and the senders that deliver to each
/// account's backend as its worker would.
fn window(
    directory: &std::path::Path,
    layout: Layout,
    before: &Before,
) -> (App, Vec<std::sync::mpsc::Sender<Event>>) {
    let listed = before.listed;
    let dirs = AppDirs::under(directory);
    let (mut app, first) = App::headless(dirs.clone(), Settings::default());
    let mut senders = vec![first];
    if layout != Layout::One {
        let (second, events) = Account::detached(
            &dirs,
            AccountId::parse("2").unwrap(),
            crate::settings::AccountSettings::default(),
        )
        .unwrap();
        app.accounts.push(second);
        senders.push(events);
    }
    let ctx = egui::Context::default();
    if layout == Layout::Beside {
        app.apply(Action::OpenBeside(AccountId::parse("2").unwrap()), &ctx);
        app.beside_shown = true;
    }
    for account in &mut app.accounts {
        account.link = LinkStatus::Connected;
        account.chats = (0..listed)
            .map(|n| {
                let mut chat = Chat::new(
                    format!("1303555{n:06}@s.whatsapp.net"),
                    format!("Listed {n}"),
                );
                chat.last_activity = 1_700_000_000 - n as i64;
                chat
            })
            .collect();
        account.conversations = before.conversations();
        account.open_chat = Some(burst_chat(1));
    }
    app.window_focused = true;
    app.active = 0;
    (app, senders)
}

/// One replay: each frame's time and how many events it applied.
struct Run {
    frames: Vec<(Duration, usize)>,
    total: Duration,
}

/// Replays `burst` into every account of `app` on the window's clock.
fn replay(
    app: &mut App,
    senders: &[std::sync::mpsc::Sender<Event>],
    burst: &[(Duration, Event)],
) -> Run {
    let ctx = egui::Context::default();
    let mut frames = Vec::new();
    let mut total = Duration::ZERO;
    let mut next = 0;
    let mut now = Duration::ZERO;
    while next < burst.len() {
        now = now.max(burst[next].0);
        let first = next;
        while next < burst.len() && burst[next].0 <= now {
            for sender in senders {
                sender.send(copy(&burst[next].1).unwrap()).unwrap();
            }
            next += 1;
        }
        let started = Instant::now();
        app.background_frame(&ctx);
        let took = started.elapsed();
        total += took;
        frames.push((took, (next - first) * senders.len()));
        now += took.max(FRAME);
    }
    Run { frames, total }
}

/// Delivers the whole burst before one frame, as a window that drew nothing
/// meanwhile (asleep, or held by the compositor) finds it.
fn all_at_once(
    app: &mut App,
    senders: &[std::sync::mpsc::Sender<Event>],
    burst: &[(Duration, Event)],
) -> Duration {
    let ctx = egui::Context::default();
    for (_, event) in burst {
        for sender in senders {
            sender.send(copy(event).unwrap()).unwrap();
        }
    }
    let started = Instant::now();
    app.background_frame(&ctx);
    started.elapsed()
}

/// Each variant's share: events applied one at a time through
/// `handle_events`, so each takes its own time.
fn profile(
    app: &mut App,
    senders: &[std::sync::mpsc::Sender<Event>],
    burst: &[(Duration, Event)],
) -> BTreeMap<String, (usize, Duration)> {
    let mut kinds: BTreeMap<String, (usize, Duration)> = BTreeMap::new();
    let names: Vec<String> = burst.iter().map(|(_, event)| kind(event)).collect();
    for ((_, event), name) in burst.iter().zip(&names) {
        for sender in senders {
            sender.send(copy(event).unwrap()).unwrap();
        }
        let started = Instant::now();
        app.handle_events();
        let took = started.elapsed();
        let entry = kinds.entry(name.clone()).or_default();
        entry.0 += senders.len();
        entry.1 += took;
    }
    kinds
}

fn quantile(sorted: &[Duration], q: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let at = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[at]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// `runs` timings of `work`, sorted, after one that warms up.
fn timed(runs: usize, mut work: impl FnMut()) -> Vec<Duration> {
    work();
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let started = Instant::now();
            work();
            started.elapsed()
        })
        .collect();
    times.sort();
    times
}

/// People viewing our status, each read receipt filed by the worker, which
/// reads the whole feed again and sends it (`Worker::status_viewed`), and
/// applied by the window. Run it alone:
///
/// ```sh
/// cargo test --release --lib status_views_bench -- --ignored --nocapture
/// ```
///
/// `MULTIZAP_BENCH_VIEWERS` and `MULTIZAP_BENCH_POSTS` size it.
#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn status_views_bench() {
    let viewers = setting("MULTIZAP_BENCH_VIEWERS", 300);
    let posts = setting("MULTIZAP_BENCH_POSTS", 150);
    let samples = setting("MULTIZAP_BENCH_SAMPLES", 15).max(1);
    let (mut worker, sent) = crate::backend::status_view_window_events(posts, viewers);
    worker.sort();
    let worker_total: Duration = worker.iter().sum();
    println!(
        "status views: {viewers} receipts with {posts} other posts; the worker median {:.2} ms, p95 {:.2} ms a receipt, {:.0} ms in all; {} window events",
        ms(quantile(&worker, 0.5)),
        ms(quantile(&worker, 0.95)),
        ms(worker_total),
        sent.len(),
    );
    let mut each = Vec::new();
    let mut whole = Vec::new();
    for sample in 0..=samples {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, events) =
            App::headless(AppDirs::under(directory.path()), Settings::default());
        app.accounts[0].link = LinkStatus::Connected;
        let mut times = Vec::new();
        for event in &sent {
            events.send(copy(event).unwrap()).unwrap();
            let started = Instant::now();
            app.handle_events();
            times.push(started.elapsed());
        }
        let directory = tempfile::tempdir().unwrap();
        let (mut app, events) =
            App::headless(AppDirs::under(directory.path()), Settings::default());
        app.accounts[0].link = LinkStatus::Connected;
        for event in &sent {
            events.send(copy(event).unwrap()).unwrap();
        }
        let started = Instant::now();
        app.handle_events();
        let once = started.elapsed();
        if sample > 0 {
            each.extend(times);
            whole.push(once);
        }
    }
    each.sort();
    whole.sort();
    println!(
        "status views: the window median {:.1} us, p95 {:.1} us an event (n={}); all of them in one frame median {:.2} ms, p95 {:.2} ms (n={samples})",
        ms(quantile(&each, 0.5)) * 1000.0,
        ms(quantile(&each, 0.95)) * 1000.0,
        each.len(),
        ms(quantile(&whole, 0.5)),
        ms(quantile(&whole, 0.95)),
    );
}

#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn burst_bench() {
    let messages = setting("MULTIZAP_BENCH_MESSAGES", 15_000);
    let chats = setting("MULTIZAP_BENCH_CHATS", 60);
    let samples = setting("MULTIZAP_BENCH_SAMPLES", 15).max(1);
    let burst = crate::backend::catch_up_window_events(messages, chats);
    let before = Before::new(&burst);
    let mut census: BTreeMap<String, usize> = BTreeMap::new();
    for (_, event) in &burst {
        *census.entry(kind(event)).or_default() += 1;
    }
    let missing: Vec<_> = burst
        .iter()
        .filter(|(_, event)| copy(event).is_none())
        .map(|(_, event)| kind(event))
        .collect();
    assert!(missing.is_empty(), "variants to copy: {missing:?}");
    println!(
        "burst: {} window events for {messages} messages in {chats} chats over {:.2} s of worker time, \
         {} chats listed and {} messages loaded per chat before; {census:?}",
        burst.len(),
        burst.last().map_or(0.0, |(at, _)| at.as_secs_f64()),
        before.listed,
        before.loaded,
    );
    for layout in [Layout::One, Layout::Beside, Layout::OffScreen] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, senders) = window(directory.path(), layout, &before);
        let mut kinds: Vec<_> = profile(&mut app, &senders, &burst).into_iter().collect();
        kinds.sort_by_key(|(_, (_, took))| std::cmp::Reverse(*took));
        let profiled: Duration = kinds.iter().map(|(_, (_, took))| *took).sum();
        let shares: Vec<String> = kinds
            .iter()
            .take(6)
            .map(|(name, (count, took))| {
                format!(
                    "{name} {count}x {:.1} ms ({:.1} us each, {:.0}%)",
                    ms(*took),
                    took.as_secs_f64() * 1e6 / *count as f64,
                    100.0 * took.as_secs_f64() / profiled.as_secs_f64()
                )
            })
            .collect();
        println!(
            "{layout:?}: one event at a time {:.1} ms: {}",
            ms(profiled),
            shares.join("; ")
        );
        // What each frame recounts whatever arrived, once per frame rather
        // than per event: the taskbar's and tray's unread chats
        // (`sync_badge`), and the rail's list of every account's unread chats
        // (`refresh_all_unread`, while it shows), measured after the burst.
        let recount = timed(201, || {
            std::hint::black_box(app.unread_chat_count_everywhere());
        });
        let listing = timed(31, || {
            std::hint::black_box(app.all_unread_rows());
        });
        println!(
            "{layout:?}: once a frame after the burst, counting unread chats median {:.1} us, p95 {:.1} us (n=201); \
             listing every account's unread chats median {:.2} ms, p95 {:.2} ms (n=31)",
            ms(quantile(&recount, 0.5)) * 1000.0,
            ms(quantile(&recount, 0.95)) * 1000.0,
            ms(quantile(&listing, 0.5)),
            ms(quantile(&listing, 0.95)),
        );
        let mut frames = Vec::new();
        let mut worst = (Duration::ZERO, 0);
        let mut totals = Vec::new();
        let mut whole = Vec::new();
        // The first run of each warms up and is not counted.
        for sample in 0..=samples {
            let directory = tempfile::tempdir().unwrap();
            let (mut app, senders) = window(directory.path(), layout, &before);
            let run = replay(&mut app, &senders, &burst);
            let directory = tempfile::tempdir().unwrap();
            let (mut app, senders) = window(directory.path(), layout, &before);
            let once = all_at_once(&mut app, &senders, &burst);
            if sample == 0 {
                continue;
            }
            for &(took, count) in &run.frames {
                if took > worst.0 {
                    worst = (took, count);
                }
                frames.push(took);
            }
            totals.push(run.total);
            whole.push(once);
        }
        frames.sort();
        totals.sort();
        whole.sort();
        println!(
            "{layout:?}: per frame median {:.2} ms, p95 {:.2} ms, worst {:.1} ms ({} events), n={} frames; \
             applying the burst median {:.0} ms, p95 {:.0} ms; the whole burst in one frame median {:.0} ms, p95 {:.0} ms; n={samples} runs",
            ms(quantile(&frames, 0.5)),
            ms(quantile(&frames, 0.95)),
            ms(worst.0),
            worst.1,
            frames.len(),
            ms(quantile(&totals, 0.5)),
            ms(quantile(&totals, 0.95)),
            ms(quantile(&whole, 0.5)),
            ms(quantile(&whole, 0.95)),
        );
    }
}

/// How `Conversation::merge` filed a page before it looked a few rows up
/// one at a time: every loaded row indexed by id for each page. The tests
/// hold the merge to the same rows.
pub(super) fn indexed_merge(conversation: &mut Conversation, incoming: Vec<Message>, older: bool) {
    let old_len = conversation.messages.len();
    let mut positions: HashMap<String, usize> = conversation
        .messages
        .iter()
        .enumerate()
        .map(|(index, message)| (message.id.clone(), index))
        .collect();
    for message in incoming {
        match positions.get(&message.id) {
            Some(&index) => {
                let existing = &mut conversation.messages[index];
                let media = existing
                    .content
                    .media()
                    .map(|media| (media.state.clone(), media.path.clone()));
                *existing = message;
                if let (Some((state, path)), Some(media)) = (media, existing.content.media_mut())
                    && media.path.is_none()
                {
                    media.state = state;
                    media.path = path;
                }
            }
            None => {
                positions.insert(message.id.clone(), conversation.messages.len());
                conversation.messages.push(message);
            }
        }
    }
    if older {
        let added = conversation.messages.len() - old_len;
        conversation.messages.rotate_right(added);
    }
    conversation.sort();
}

/// A catch-up applied through the window's frames, with one account and
/// with two (beside, and in no pane), leaves each account's chat list and
/// conversations exactly as filing each event alone, with every loaded row
/// indexed for each page, did: frames of many events and the merge that
/// looks a few rows up one at a time change nothing the window holds.
#[test]
fn a_catch_up_leaves_the_window_as_filing_each_event_alone_did() {
    let burst = crate::backend::catch_up_window_events(900, 12);
    let mut before = Before::new(&burst);
    before.listed = 40;
    before.loaded = 30;
    for layout in [Layout::One, Layout::Beside, Layout::OffScreen] {
        let directory = tempfile::tempdir().unwrap();
        let (mut app, senders) = window(directory.path(), layout, &before);
        // Nothing is read on screen, so each chat is filed as it arrived.
        app.window_focused = false;
        let mut chats = app.accounts[0].chats.clone();
        let mut conversations = before.conversations();
        for (_, event) in &burst {
            match event {
                Event::ChatUpdated(chat) => {
                    match chats.iter_mut().find(|known| known.id == chat.id) {
                        Some(known) => *known = (**chat).clone(),
                        None => chats.push((**chat).clone()),
                    }
                    chats.sort_by_key(|chat| std::cmp::Reverse(chat.last_activity));
                }
                Event::Messages {
                    chat,
                    messages,
                    older,
                    ..
                } => indexed_merge(
                    conversations.entry(chat.clone()).or_default(),
                    messages.clone(),
                    *older,
                ),
                _ => {}
            }
        }
        replay(&mut app, &senders, &burst);
        for account in &app.accounts {
            assert_eq!(account.chats, chats, "{layout:?}: account {}", account.id.0);
            assert_eq!(
                account.conversations.len(),
                conversations.len(),
                "{layout:?}: account {}",
                account.id.0
            );
            for (chat, expected) in &conversations {
                assert_eq!(
                    account.conversations[chat].messages, expected.messages,
                    "{layout:?}: account {} chat {chat}",
                    account.id.0
                );
            }
        }
    }
}

/// What looking at remembered profile pictures' files costs the interface
/// thread (achado M-27): `MULTIZAP_BENCH_PICTURES` pictures on disk, each
/// remembered in both sizes, looked at once a check interval.
#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn picture_check_bench() {
    let pictures = setting("MULTIZAP_BENCH_PICTURES", 5_000);
    let directory = tempfile::tempdir().unwrap();
    let (mut app, _events) = App::headless(AppDirs::under(directory.path()), Settings::default());
    let folder = directory.path().join("pictures");
    std::fs::create_dir_all(&folder).unwrap();
    for n in 0..pictures {
        let path = folder.join(format!("{n}.jpg"));
        std::fs::write(&path, b"picture").unwrap();
        app.avatars
            .insert(format!("{n}@s.whatsapp.net"), Some(path.clone()));
        app.avatars_full
            .insert(format!("{n}@s.whatsapp.net"), Some(path));
    }
    let mut at = app.pictures_checked;
    let mut times = Vec::new();
    for _ in 0..21 {
        at += PICTURE_CHECK;
        let started = Instant::now();
        app.forget_vanished_pictures(at);
        times.push(started.elapsed());
        // The next check comes a check interval later, in real time too.
        std::thread::sleep(Duration::from_millis(50));
    }
    times.remove(0);
    times.sort();
    println!(
        "PICTURES\tpictures={pictures}\tinterface_median_us={:.0}\tinterface_p95_us={:.0}\tinterface_max_us={:.0}\tn={}",
        times[times.len() / 2].as_secs_f64() * 1e6,
        times[times.len() * 95 / 100].as_secs_f64() * 1e6,
        times[times.len() - 1].as_secs_f64() * 1e6,
        times.len()
    );
}
