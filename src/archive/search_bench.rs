//! How long the archive's searches take on an encrypted archive of 10,000
//! and 100,000 messages: the window's global and in-chat searches and an
//! assistant's (`multizap mcp`) over every chat, three and one. Each runs on
//! the account's worker, which answers nothing else meanwhile.
//!
//! Ignored, so it never runs with the suite. Run it alone:
//!
//! ```sh
//! cargo test --release --lib archive_search_bench -- --ignored --nocapture
//! ```
//!
//! `MULTIZAP_BENCH_SAMPLES` changes how many timed runs each case takes (15
//! by default, after two untimed ones), `MULTIZAP_BENCH_CHATS` how many
//! chats the messages are spread over (40), and `MULTIZAP_BENCH_SIZES` the
//! archive sizes, comma-separated. All the data is synthetic: made-up ids,
//! names and text.

use std::time::{Duration, Instant};

use super::Archive;
use crate::model::{Content, Media, MentionRef, Message, Quoted};

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// The `index`th of `chats` synthetic chats: every fourth a group.
pub(crate) fn synthetic_chat(index: usize) -> String {
    if index.is_multiple_of(4) {
        format!("1203630000{index:05}@g.us")
    } else {
        format!("1202555{index:05}@s.whatsapp.net")
    }
}

/// `len` bytes that do not compress to nothing, as a protobuf or a JPEG
/// would not.
fn filler(seed: usize, len: usize) -> Vec<u8> {
    let mut state = seed as u64 ^ 0x9E37_79B9_7F4A_7C15;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

fn media(mime: &str, size: u64) -> Media {
    Media {
        mime: mime.into(),
        size,
        width: Some(1280),
        height: Some(960),
        album: None,
        path: None,
        state: Default::default(),
    }
}

/// The `n`th message of a synthetic archive spread over `chats` chats, with
/// the raw protobuf the archive keeps beside it. In each chat every
/// twentieth is a photo and another a video, both with a stored preview;
/// then a document, replies (from the same chat and from another one), a
/// mention, an edit, a contact card, a message deleted for everyone, and
/// text with accents. Every text
/// holds "mensagem", a third "reunião", one in a thousand "xilofone".
pub(crate) fn synthetic_message(n: usize, chats: usize) -> (Message, Vec<u8>) {
    let index = n % chats;
    let chat = synthetic_chat(index);
    let group = index.is_multiple_of(4);
    let from_me = n.is_multiple_of(5);
    let sender = if from_me {
        "1202999000001@s.whatsapp.net".to_owned()
    } else if group {
        format!("1202666{:05}@s.whatsapp.net", n % 11)
    } else {
        chat.clone()
    };
    let topic = if n.is_multiple_of(3) {
        "a reunião de amanhã"
    } else {
        "o almoço de sábado"
    };
    let rare = if n.is_multiple_of(1_000) {
        " e o xilofone"
    } else {
        ""
    };
    let text = format!(
        "Mensagem {n}: você vem para {topic}{rare}? Combinamos às {}h.",
        n % 24
    );
    let mut message = Message {
        id: format!("3EB0{n:012X}"),
        chat: chat.clone(),
        sender,
        sender_name: (!from_me).then(|| format!("Pessoa {}", n % 97)),
        from_me,
        timestamp: 1_700_000_000 + 7 * n as i64,
        content: Content::text(text.clone()),
        status: if from_me {
            crate::model::Delivery::Read
        } else {
            crate::model::Delivery::None
        },
        delivered_at: from_me.then_some(1_700_000_000 + 7 * n as i64 + 2),
        read_at: from_me.then_some(1_700_000_000 + 7 * n as i64 + 5),
        quoted: None,
        reactions: Vec::new(),
        history_order: None,
        edited: false,
        mentions: Vec::new(),
        forwarded: n.is_multiple_of(50),
        thumbnail: None,
    };
    let mut raw_len = 180 + n % 120;
    // By round rather than by message, so every chat gets every kind.
    let kind = (n / chats) % 20;
    match kind {
        0 => {
            message.content = Content::Image {
                caption: Some(format!("Foto da {topic}, mensagem {n}")),
                media: media("image/jpeg", 180_000),
                motion: None,
            };
            message.thumbnail = Some(filler(n, 6_000));
            raw_len = 6_400;
        }
        7 => {
            message.content = Content::Video {
                caption: Some(format!("Vídeo do {topic}, mensagem {n}")),
                media: media("video/mp4", 2_400_000),
                seconds: Some(14),
                gif: false,
                note: false,
            };
            message.thumbnail = Some(filler(n, 4_000));
            raw_len = 4_300;
        }
        1 => {
            message.content = Content::Document {
                media: media("application/pdf", 90_000),
                file_name: format!("orçamento-{n}.pdf"),
                caption: None,
                pages: Some(3),
            };
            raw_len = 420;
        }
        2 | 3 => {
            message.quoted = Some(Quoted {
                chat: (kind == 3).then(|| synthetic_chat((index + 4) % chats)),
                id: format!("3EB0{:012X}", n.saturating_sub(chats)),
                sender: format!("1202666{:05}@s.whatsapp.net", n % 7),
                sender_name: Some("Pessoa citada".into()),
                summary: "a mensagem citada, com acentuação".into(),
                labelled: None,
                mentions: Vec::new(),
            });
        }
        5 => {
            message.content = Content::text(format!(
                "Mensagem {n}: fala com @5511988887777 sobre {topic}"
            ));
            message.mentions = vec![MentionRef {
                user: "5511988887777".into(),
                id: "5511988887777@s.whatsapp.net".into(),
            }];
        }
        6 => message.edited = true,
        9 => {
            message.content = Content::Contact {
                display_name: "+55 11 98888-7777".into(),
                vcard: String::new(),
            };
        }
        13 => message.content = Content::Revoked,
        _ => {}
    }
    (message, filler(n.wrapping_mul(31), raw_len))
}

/// Files messages `from..to` of the synthetic archive in one batch, with
/// their chats.
pub(crate) fn fill(archive: &Archive, from: usize, to: usize, chats: usize) {
    archive.begin_batch().unwrap();
    for index in 0..chats.min(to) {
        archive
            .ensure_chat(&synthetic_chat(index), &format!("Conversa {index}"))
            .unwrap();
    }
    for n in from..to {
        let (message, raw) = synthetic_message(n, chats);
        archive.insert_message(&message, Some(&raw)).unwrap();
    }
    archive.end_batch().unwrap();
}

/// Median and 95th percentile of `samples`, in milliseconds.
pub(crate) fn summary(samples: &mut [Duration]) -> (f64, f64) {
    samples.sort();
    let at = |q: f64| {
        let index = ((samples.len() as f64 * q).ceil() as usize).clamp(1, samples.len()) - 1;
        samples[index].as_secs_f64() * 1_000.0
    };
    (at(0.5), at(0.95))
}

/// Runs `work` twice untimed, then `samples` times timed, and returns the
/// median and 95th percentile with the number of hits it found.
fn measure(samples: usize, mut work: impl FnMut() -> usize) -> (f64, f64, usize) {
    let mut found = 0;
    for _ in 0..2 {
        found = work();
    }
    let mut taken: Vec<Duration> = (0..samples)
        .map(|_| {
            let started = Instant::now();
            std::hint::black_box(work());
            started.elapsed()
        })
        .collect();
    let (median, p95) = summary(&mut taken);
    (median, p95, found)
}

#[test]
#[ignore = "a benchmark: run alone with --ignored --nocapture"]
fn archive_search_bench() {
    let samples = setting("MULTIZAP_BENCH_SAMPLES", 15);
    let chats = setting("MULTIZAP_BENCH_CHATS", 40);
    let sizes: Vec<usize> = std::env::var("MULTIZAP_BENCH_SIZES")
        .ok()
        .map(|sizes| {
            sizes
                .split(',')
                .filter_map(|size| size.trim().parse().ok())
                .collect()
        })
        .unwrap_or_else(|| vec![10_000, 100_000]);
    let folder = tempfile::tempdir().unwrap();
    let mut archive =
        Archive::open_encrypted_for_test(&folder.path().join("archive.db"), &[7; 32]).unwrap();
    let every: Vec<String> = (0..chats).map(synthetic_chat).collect();
    let one = vec![synthetic_chat(1)];
    let three: Vec<String> = [1, 2, 3].into_iter().map(synthetic_chat).collect();
    // What the window asks: 50 hits for the global search, one past the
    // pane's 80 in a chat; what an assistant's default 25 hits ask the
    // worker for: twice the limit, and one past it.
    let mcp_limit = 2 * crate::mcp::protocol::HIT_DEFAULT as usize + 1;
    let later = || Instant::now() + Duration::from_secs(600);
    let mut filed = 0;
    for size in sizes {
        fill(&archive, filed, size, chats);
        filed = size;
        println!(
            "archive search: {size} messages in {chats} chats, encrypted, {samples} samples each"
        );
        for term in ["absentterm", "xilofone", "reuniao", "mensagem"] {
            let cases: [(&str, (f64, f64, usize)); 5] = [
                (
                    "window, every chat",
                    measure(samples, || archive.search_messages(term, 50).unwrap().len()),
                ),
                (
                    "window, one chat",
                    measure(samples, || {
                        archive
                            .search_chat_messages(&one[0], term, None, None, 81)
                            .unwrap()
                            .len()
                    }),
                ),
                (
                    "assistant, every chat",
                    measure(samples, || {
                        archive
                            .search_shared_messages(&every, term, None, None, mcp_limit, later())
                            .unwrap()
                            .unwrap()
                            .len()
                    }),
                ),
                (
                    "assistant, one chat",
                    measure(samples, || {
                        archive
                            .search_shared_messages(&one, term, None, None, mcp_limit, later())
                            .unwrap()
                            .unwrap()
                            .len()
                    }),
                ),
                (
                    "assistant, three chats",
                    measure(samples, || {
                        archive
                            .search_shared_messages(&three, term, None, None, mcp_limit, later())
                            .unwrap()
                            .unwrap()
                            .len()
                    }),
                ),
            ];
            for (case, (median, p95, hits)) in cases {
                println!(
                    "  {term:<10} {case:<22} median {median:8.2} ms  p95 {p95:8.2} ms  n={samples}  hits {hits}"
                );
            }
        }
    }
}
