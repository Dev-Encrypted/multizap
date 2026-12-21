//! How long the worker takes to file a catch-up, the backlog WhatsApp sends
//! after a long time offline. The library hands it over in batches of up to
//! 200, all queued at once, and the window shows "Connecting…" until the
//! worker reaches the `Connected` event behind them.
//!
//! Ignored, so it never runs with the suite. Run it alone:
//!
//! ```sh
//! cargo test --release --lib catch_up_bench -- --ignored --nocapture
//! ```
//!
//! `MULTIZAP_BENCH_MESSAGES` and `MULTIZAP_BENCH_CHATS` change the size, and
//! `MULTIZAP_BENCH_ARCHIVED` files that many older messages first, untimed,
//! as a long-used archive holds; with `MULTIZAP_BENCH_READ=1` they are read
//! before the catch-up starts. All the data is synthetic: made-up ids, names
//! and text.

use super::*;

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// The `n`th message of the backlog: chats take turns, a third of them
/// groups, with a photo now and then and some replies.
fn backlog_message(prefix: &str, n: usize, chats: usize, at: i64) -> wa_events::InboundMessage {
    let index = n % chats;
    let group = index.is_multiple_of(3);
    let chat = if group {
        format!("1203630000{index:05}@g.us")
    } else {
        format!("1202555{index:05}@s.whatsapp.net")
    };
    let sender = if group {
        format!("1202666{:05}@s.whatsapp.net", n % 11)
    } else {
        chat.clone()
    };
    let mut message = wa::Message::default();
    match n % 20 {
        0 => {
            message.image_message = MessageField::some({
                let mut image = wa::message::ImageMessage::default();
                image.url = Some(format!("https://mmg.example.invalid/{n}"));
                image.direct_path = Some(format!("/v/t62/{n}"));
                image.mimetype = Some("image/jpeg".into());
                image.media_key = Some(vec![7; 32]);
                image.file_sha256 = Some(vec![8; 32]);
                image.file_enc_sha256 = Some(vec![9; 32]);
                image.file_length = Some(180_000);
                image.jpeg_thumbnail = Some(vec![1; 6_000]);
                image
            });
        }
        1..=3 => {
            message.extended_text_message = MessageField::some({
                let mut text = wa::message::ExtendedTextMessage::default();
                text.text = Some(format!("a reply number {n} with a few more words in it"));
                text.context_info = MessageField::some({
                    let mut context = wa::ContextInfo::default();
                    context.stanza_id = Some(format!("{prefix}{}", n.saturating_sub(chats)));
                    context.participant = Some(sender.clone());
                    context.quoted_message = MessageField::some({
                        let mut quoted = wa::Message::default();
                        quoted.conversation = Some("the message replied to".into());
                        quoted
                    });
                    context
                });
                text
            });
        }
        _ => {
            message.conversation = Some(format!(
                "synthetic message {n}: a line of ordinary chat text of ordinary length"
            ));
        }
    }
    wa_events::InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(MessageInfo {
            id: format!("{prefix}{n}").as_str().into(),
            source: MessageSource {
                chat: chat.parse().unwrap(),
                sender: sender.parse().unwrap(),
                is_group: group,
                ..Default::default()
            },
            timestamp: whatsapp_rust::wacore::time::from_secs(at + n as i64).unwrap(),
            push_name: format!("Person {}", n % 97).as_str().into(),
            is_offline: true,
            ..Default::default()
        }))
        .build()
}

/// The window events a catch-up of `messages` in `chats` sends, each with
/// when it reached the window's end of the channel, counted from the first
/// batch. The worker files the backlog into a fresh archive on a thread of
/// its own, as it does beside the window, so the times are the worker's
/// pace; `app::burst_bench` replays them into the window.
pub(crate) fn catch_up_window_events(
    messages: usize,
    chats: usize,
) -> Vec<(Duration, crate::backend::Event)> {
    let (handed, receiver) = std::sync::mpsc::channel();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::clone(&done);
    let filer = std::thread::spawn(move || {
        let directory = tempfile::tempdir().unwrap();
        let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
        worker.archive =
            Archive::open_encrypted_for_test(&directory.path().join("archive.db"), &[7; 32])
                .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (sender, mut waiting) = mpsc::unbounded_channel();
        let batch: Vec<_> = (0..messages)
            .map(|n| backlog_message("B", n, chats, 1_760_000_000))
            .collect();
        for chunk in batch.chunks(200) {
            let event = wa_events::Event::Messages(
                wa_events::MessageBatch::builder()
                    .messages(chunk.to_vec().into())
                    .origin(wa_events::BatchOrigin::OfflineDrain)
                    .build(),
            );
            let _ = sender.send(RuntimeEvent::WhatsApp {
                session: worker.account_session,
                event: Arc::new(event),
            });
        }
        drop(sender);
        handed.send(events).unwrap();
        runtime.block_on(async {
            while let Some(event) = waiting.recv().await {
                worker.runtime_events(event, &mut waiting).await;
            }
        });
        finished.store(true, std::sync::atomic::Ordering::Release);
    });
    let events = receiver.recv().unwrap();
    let mut started = None;
    let mut arrived = Vec::new();
    loop {
        match events.recv_timeout(Duration::from_millis(20)) {
            Ok(event) => {
                let at = *started.get_or_insert_with(Instant::now);
                arrived.push((at.elapsed(), event));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                if !done.load(std::sync::atomic::Ordering::Acquire) => {}
            Err(_) => break,
        }
    }
    let at = started.unwrap_or_else(Instant::now);
    arrived.extend(events.try_iter().map(|event| (at.elapsed(), event)));
    filer.join().unwrap();
    arrived
}

/// What `viewers` people viewing our status costs the worker, one read
/// receipt after another, with `posts` other posts in the feed: each view is
/// filed and the whole feed read again and sent (`Worker::status_viewed`).
/// Returns how long each receipt took the worker and the events it sent the
/// window, for `app::burst_bench::status_views_bench`.
pub(crate) fn status_view_window_events(
    posts: usize,
    viewers: usize,
) -> (Vec<Duration>, Vec<crate::backend::Event>) {
    let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
    let now = crate::util::now();
    let post = |id: String, sender: String, from_me: bool, at: i64| crate::model::StatusUpdate {
        id,
        sender,
        sender_name: None,
        timestamp: at,
        from_me,
        content: crate::model::Content::text("a synthetic status of ordinary length"),
        background: Some(0xff22_3344),
        viewed: false,
        download_failed: false,
        viewers: Vec::new(),
    };
    for n in 0..posts {
        let status = post(
            format!("S{n}"),
            format!("1303555{n:06}@s.whatsapp.net"),
            false,
            now - 3_600 - n as i64,
        );
        worker.archive.put_status(&status).unwrap();
    }
    worker
        .archive
        .put_status(&post("OWN".into(), worker.me(), true, now - 60))
        .unwrap();
    while events.try_recv().is_ok() {}
    let mut took = Vec::with_capacity(viewers);
    let mut sent = Vec::with_capacity(viewers);
    for n in 0..viewers {
        let started = Instant::now();
        let viewer = format!("1404555{n:06}@s.whatsapp.net");
        if worker
            .archive
            .add_status_view("OWN", &viewer, now - 30)
            .unwrap()
        {
            worker.emit_statuses();
        }
        took.push(started.elapsed());
        sent.extend(events.try_iter());
    }
    (took, sent)
}

#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn catch_up_bench() {
    let messages = setting("MULTIZAP_BENCH_MESSAGES", 15_000);
    let chats = setting("MULTIZAP_BENCH_CHATS", 60);
    let archived = setting("MULTIZAP_BENCH_ARCHIVED", 0);
    let read = setting("MULTIZAP_BENCH_READ", 0) == 1;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("archive.db");
    let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
    worker.archive = Archive::open_encrypted_for_test(&path, &[7; 32]).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // What a long-used archive already holds, filed the same way, untimed.
    let (sender, mut waiting) = mpsc::unbounded_channel();
    let older: Vec<_> = (0..archived)
        .map(|n| backlog_message("H", n, chats, 1_700_000_000))
        .collect();
    for chunk in older.chunks(200) {
        let event = wa_events::Event::Messages(
            wa_events::MessageBatch::builder()
                .messages(chunk.to_vec().into())
                .origin(wa_events::BatchOrigin::OfflineDrain)
                .build(),
        );
        let _ = sender.send(RuntimeEvent::WhatsApp {
            session: worker.account_session,
            event: Arc::new(event),
        });
    }
    drop(sender);
    runtime.block_on(async {
        while let Some(event) = waiting.recv().await {
            worker.runtime_events(event, &mut waiting).await;
            while events.try_recv().is_ok() {}
        }
    });
    if read {
        for chat in worker.archive.chats().unwrap() {
            worker.archive.set_unread(&chat.id, 0).unwrap();
        }
    }
    let (sender, mut waiting) = mpsc::unbounded_channel();
    let batch: Vec<_> = (0..messages)
        .map(|n| backlog_message("B", n, chats, 1_760_000_000))
        .collect();
    for chunk in batch.chunks(200) {
        let event = wa_events::Event::Messages(
            wa_events::MessageBatch::builder()
                .messages(chunk.to_vec().into())
                .origin(wa_events::BatchOrigin::OfflineDrain)
                .build(),
        );
        let _ = sender.send(RuntimeEvent::WhatsApp {
            session: worker.account_session,
            event: Arc::new(event),
        });
    }
    drop(sender);
    let mut ui_events = 0usize;
    let mut slowest = (Duration::ZERO, 0usize);
    let mut filed = 0usize;
    let started = Instant::now();
    runtime.block_on(async {
        while let Some(event) = waiting.recv().await {
            let round = Instant::now();
            worker.runtime_events(event, &mut waiting).await;
            let took = round.elapsed();
            filed += 1;
            if took > slowest.0 {
                slowest = (took, filed);
            }
            while events.try_recv().is_ok() {
                ui_events += 1;
            }
        }
    });
    let seconds = started.elapsed().as_secs_f64();
    let stored = worker
        .archive
        .count_messages_for_test()
        .expect("count the messages") as usize
        - archived;
    println!(
        "catch-up: {messages} messages in {chats} chats ({archived} already archived{}) filed in {seconds:.2} s ({:.0} a second, {:.2} ms each); {stored} stored; {ui_events} window events; slowest round {:.0} ms",
        if read { ", read" } else { ", unread" },
        messages as f64 / seconds,
        seconds * 1000.0 / messages as f64,
        slowest.0.as_secs_f64() * 1000.0,
    );
}

/// What sending the chat list costs the worker (achado M-26): `emit_chats`,
/// which every history chunk ends with, on an encrypted archive of
/// `MULTIZAP_BENCH_CHATS` chats, a third of them labelled.
#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn emit_chats_bench() {
    let chats = setting("MULTIZAP_BENCH_CHATS", 5_000);
    let directory = tempfile::tempdir().unwrap();
    let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
    worker.archive =
        Archive::open_encrypted_for_test(&directory.path().join("archive.db"), &[7; 32]).unwrap();
    let label = worker
        .archive
        .create_label("Work", "#00a884", 1)
        .unwrap()
        .expect("a label");
    worker.archive.begin_batch().unwrap();
    for n in 0..chats {
        let mut chat = crate::model::Chat::new(
            format!("4915{n:08}@s.whatsapp.net"),
            format!("Synthetic contact {n}"),
        );
        chat.last_activity = 1_760_000_000 - n as i64;
        worker.archive.upsert_chat(&chat).unwrap();
        if n % 3 == 0 {
            worker
                .archive
                .set_chat_labels(&chat.id, std::slice::from_ref(&label.id))
                .unwrap();
        }
    }
    worker.archive.end_batch().unwrap();
    let mut times = Vec::new();
    for _ in 0..12 {
        let started = Instant::now();
        worker.emit_chats();
        times.push(started.elapsed());
        while events.try_recv().is_ok() {}
    }
    times.remove(0);
    times.sort();
    println!(
        "EMIT-CHATS\tchats={chats}\tmedian_ms={:.1}\tp95_ms={:.1}\tn={}",
        times[times.len() / 2].as_secs_f64() * 1000.0,
        times[times.len() * 95 / 100].as_secs_f64() * 1000.0,
        times.len()
    );
}
