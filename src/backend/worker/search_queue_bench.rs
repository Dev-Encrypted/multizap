//! How long the account's other work waits behind a search of the archive.
//! The worker answers one command or event at a time, so a command queued
//! while a search runs, and a message arriving meanwhile, wait for it.
//!
//! The loop here takes commands and WhatsApp events as the worker's own loop
//! does (`tokio::select!` over both), without a connection: a search, the
//! window's or an assistant's, starts; 2 ms later the window opens a chat
//! (`Command::LoadChat`), and a new message arrives every 20 ms until the
//! search and everything behind it are done. Each is timed from when it was
//! queued to when the worker finished it, beside the same without a search.
//!
//! Ignored, so it never runs with the suite. Run it alone:
//!
//! ```sh
//! cargo test --release --lib search_queue_bench -- --ignored --nocapture
//! ```
//!
//! `MULTIZAP_BENCH_SAMPLES` (15), `MULTIZAP_BENCH_CHATS` (40) and
//! `MULTIZAP_BENCH_SIZE` (100,000 messages) change it. All the data is
//! synthetic: made-up ids, names and text.

use super::*;
use crate::archive::search_bench::{fill, summary, synthetic_chat};

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// A new text message in `chat`, as WhatsApp hands one over live.
fn arriving(worker: &Worker, chat: &str, n: usize) -> RuntimeEvent {
    let mut message = wa::Message::default();
    message.conversation = Some(format!("Mensagem nova {n}, chegou durante a busca"));
    let inbound = wa_events::InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(MessageInfo {
            id: format!("LIVE{n:08}").as_str().into(),
            source: MessageSource {
                chat: chat.parse().unwrap(),
                sender: chat.parse().unwrap(),
                ..Default::default()
            },
            timestamp: whatsapp_rust::wacore::time::from_secs(1_800_000_000 + n as i64).unwrap(),
            push_name: "Pessoa".into(),
            ..Default::default()
        }))
        .build();
    RuntimeEvent::WhatsApp {
        session: worker.account_session,
        event: Arc::new(wa_events::Event::Messages(
            wa_events::MessageBatch::builder()
                .messages(vec![inbound].into())
                .origin(wa_events::BatchOrigin::Live)
                .build(),
        )),
    }
}

/// What waits behind the search, in milliseconds from being queued to
/// being done: the chat opened, and each message that arrived.
struct Waited {
    opened: Duration,
    arrived: Vec<Duration>,
}

/// Runs one round: `search`, if any, then the chat opened and messages
/// arriving while the worker is busy.
fn round(
    runtime: &tokio::runtime::Runtime,
    worker: &mut Worker,
    search: Option<Command>,
    next_message: &mut usize,
) -> Waited {
    let (commands, mut inbox) = mpsc::unbounded_channel::<(Instant, Command)>();
    let (incoming, mut wa_events) = mpsc::unbounded_channel::<(Instant, RuntimeEvent)>();
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let searching = search.is_some();
    if let Some(search) = search {
        commands.send((Instant::now(), search)).unwrap();
    }
    let open = synthetic_chat(1);
    let arrivals: Vec<RuntimeEvent> = (0..200)
        .map(|n| arriving(worker, &synthetic_chat(2), *next_message + n))
        .collect();
    let producer = {
        let busy = busy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
            let _ = commands.send((
                Instant::now(),
                Command::LoadChat {
                    chat: open,
                    before: None,
                },
            ));
            let mut sent = 0;
            for event in arrivals {
                if sent > 0 && !busy.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let _ = incoming.send((Instant::now(), event));
                sent += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            sent
        })
    };
    let mut opened = None;
    let mut arrived = Vec::new();
    let mut searched = !searching;
    runtime.block_on(async {
        let mut nothing = mpsc::unbounded_channel::<RuntimeEvent>().1;
        loop {
            tokio::select! {
                Some((queued, command)) = inbox.recv() => {
                    let opening = matches!(command, Command::LoadChat { .. });
                    worker.handle_command(command).await;
                    if opening {
                        opened = Some(queued.elapsed());
                    } else {
                        searched = true;
                    }
                }
                Some((queued, event)) = wa_events.recv() => {
                    worker.runtime_events(event, &mut nothing).await;
                    arrived.push(queued.elapsed());
                }
                else => break,
            }
            if searched && opened.is_some() {
                busy.store(false, std::sync::atomic::Ordering::Relaxed);
                break;
            }
        }
    });
    let sent = producer.join().unwrap();
    // The messages sent while the worker was busy, and that are still
    // queued, are filed now, outside the timing.
    runtime.block_on(async {
        while arrived.len() < sent {
            let Some((queued, event)) = wa_events.recv().await else {
                break;
            };
            let waited = queued.elapsed();
            worker
                .runtime_events(event, &mut mpsc::unbounded_channel::<RuntimeEvent>().1)
                .await;
            arrived.push(waited);
        }
    });
    *next_message += sent;
    Waited {
        opened: opened.unwrap(),
        arrived,
    }
}

#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn search_queue_bench() {
    let samples = setting("MULTIZAP_BENCH_SAMPLES", 15);
    let chats = setting("MULTIZAP_BENCH_CHATS", 40);
    let size = setting("MULTIZAP_BENCH_SIZE", 100_000);
    let folder = tempfile::tempdir().unwrap();
    let (mut worker, events, _commands, _wa) = super::receipt_tests::worker();
    worker.archive =
        Archive::open_encrypted_for_test(&folder.path().join("archive.db"), &[7; 32]).unwrap();
    fill(&worker.archive, 0, size, chats);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let every: Vec<String> = (0..chats).map(synthetic_chat).collect();
    let assistant = |needle: &str| {
        // The reply is dropped unread, as when the app stopped waiting.
        let (reply, _) = std::sync::mpsc::channel();
        Command::McpQuery {
            query: crate::backend::McpQuery::Search {
                chats: every.clone(),
                needle: needle.into(),
                from: None,
                until: None,
                limit: 2 * crate::mcp::protocol::HIT_DEFAULT as usize,
                deadline: Instant::now() + Duration::from_secs(600),
            },
            reply,
        }
    };
    let window = |query: &str| Command::SearchMessages {
        query: query.into(),
    };
    let cases: [(&str, &dyn Fn() -> Option<Command>); 5] = [
        ("no search", &|| None),
        ("window, \"mensagem\"", &|| Some(window("mensagem"))),
        ("window, absent", &|| Some(window("absentterm"))),
        ("assistant, \"mensagem\"", &|| Some(assistant("mensagem"))),
        ("assistant, absent", &|| Some(assistant("absentterm"))),
    ];
    println!(
        "search queue: {size} messages in {chats} chats, encrypted; the chat opened 2 ms after the search, a message every 20 ms; {samples} samples each"
    );
    let mut next_message = 0;
    for (case, search) in cases {
        for _ in 0..2 {
            round(&runtime, &mut worker, search(), &mut next_message);
            while events.try_recv().is_ok() {}
        }
        let mut opened = Vec::new();
        let mut arrived = Vec::new();
        for _ in 0..samples {
            let waited = round(&runtime, &mut worker, search(), &mut next_message);
            while events.try_recv().is_ok() {}
            opened.push(waited.opened);
            arrived.extend(waited.arrived);
        }
        let (open_median, open_p95) = summary(&mut opened);
        let (arrival_median, arrival_p95) = summary(&mut arrived);
        println!(
            "  {case:<24} chat opened: median {open_median:8.2} ms  p95 {open_p95:8.2} ms  n={samples};  message filed: median {arrival_median:8.2} ms  p95 {arrival_p95:8.2} ms  n={}",
            arrived.len()
        );
    }
}
