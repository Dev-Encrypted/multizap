//! The Forward picker's list on a large account (#1423): the same chats as
//! before, chosen once per search and per change to the chats rather than
//! once per frame. `demo::perf::perf_forward_picker` measures the frames.

use std::cmp::Reverse;

use super::tests::{app, render};
use super::*;
use crate::ui::dialogs::{forward_choices, forwardable, times_chosen};

/// A mixed account: named and unsaved one-to-one chats, groups with and
/// without a subject, a locked chat, a read-only one and a blocked one.
fn crowd(app: &mut App) {
    for n in 0..120 {
        let mut chat = Chat::new(
            format!("4915{n:08}@s.whatsapp.net"),
            if n % 2 == 0 {
                format!("Synthetic contact {n}")
            } else {
                String::new()
            },
        );
        chat.last_activity = 1_700_000_000 + (n * 37 % 101) as i64;
        match n {
            10 => chat.locked = true,
            11 => chat.read_only = true,
            _ => {}
        }
        app.chats.push(chat);
    }
    let people: Vec<String> = (0..40)
        .map(|n| format!("4916{n:08}@s.whatsapp.net"))
        .collect();
    for n in 0..30 {
        let mut chat = Chat::new(
            format!("1203630000{n:05}@g.us"),
            if n % 3 == 0 {
                String::new()
            } else {
                format!("Synthetic group {n}")
            },
        );
        chat.participants = people.clone();
        chat.last_activity = 1_700_000_000 + (n * 53 % 97) as i64;
        app.chats.push(chat);
    }
    app.blocklist.ids = Some(["491500000012@s.whatsapp.net".to_owned()].into());
}

/// What the picker listed before it kept its list: every chat asked for its
/// title, the matches sorted by activity.
fn listed_before(app: &App, needle: &str) -> Vec<String> {
    let mut chats: Vec<&Chat> = app
        .chats
        .iter()
        .filter(|chat| forwardable(chat) && !app.blocklist.contains(&chat.id))
        .filter(|chat| {
            needle.is_empty()
                || crate::util::search_key(&app.chat_title(chat)).contains(needle)
                || chat.phone().is_some_and(|phone| phone.contains(needle))
        })
        .collect();
    chats.sort_by_key(|chat| Reverse(chat.last_activity));
    chats.into_iter().map(|chat| chat.id.clone()).collect()
}

#[test]
fn the_list_is_what_it_was_before_it_was_kept() {
    let mut app = app();
    crowd(&mut app);
    for query in [
        "",
        "synthetic",
        "SYNTHETIC GROUP 2",
        "4915",
        "49150000001",
        "zzz",
    ] {
        let needle = crate::util::search_key(query);
        let kept = forward_choices(&mut app, needle.clone());
        assert_eq!(kept.ids, listed_before(&app, &needle), "{query:?}");
        app.forward_choices = Some(kept);
    }
    let everyone = forward_choices(&mut app, String::new());
    assert!(everyone.ids.len() > 100, "the crowd is listed");
    for id in [
        "491500000010@s.whatsapp.net",
        "491500000011@s.whatsapp.net",
        "491500000012@s.whatsapp.net",
    ] {
        assert!(
            !everyone.ids.iter().any(|listed| listed == id),
            "{id} is locked, read-only or blocked"
        );
    }
}

#[test]
fn the_list_is_chosen_again_only_when_the_search_or_the_chats_change() {
    let mut app = app();
    crowd(&mut app);
    let before = times_chosen();
    let chosen = |app: &mut App, needle: &str| {
        let kept = forward_choices(app, needle.to_owned());
        let ids = kept.ids.clone();
        app.forward_choices = Some(kept);
        ids
    };
    let first = chosen(&mut app, "synthetic");
    for _ in 0..50 {
        assert_eq!(chosen(&mut app, "synthetic"), first);
    }
    assert_eq!(times_chosen() - before, 1, "frames at rest choose nothing");

    chosen(&mut app, "group");
    assert_eq!(times_chosen() - before, 2, "a new search chooses");

    let mut fresh = Chat::new("1203630099999@g.us".into(), "Synthetic newcomer".into());
    fresh.last_activity = 1_800_000_000;
    app.chats.push(fresh);
    let after = chosen(&mut app, "group");
    assert_eq!(times_chosen() - before, 3, "a new chat chooses");
    assert!(!after.iter().any(|id| id == "1203630099999@g.us"));
    let after = chosen(&mut app, "synthetic");
    assert_eq!(after[0], "1203630099999@g.us", "the newest chat leads");

    app.chats
        .iter_mut()
        .find(|chat| chat.id == "491500000002@s.whatsapp.net")
        .unwrap()
        .locked = true;
    let locked = chosen(&mut app, "synthetic");
    assert!(
        !locked.iter().any(|id| id == "491500000002@s.whatsapp.net"),
        "a chat locked since leaves the list"
    );

    let blocked_before = times_chosen();
    app.blocklist.ids = Some(["491500000004@s.whatsapp.net".to_owned()].into());
    let blocked = chosen(&mut app, "synthetic");
    assert_eq!(times_chosen() - blocked_before, 1);
    assert!(!blocked.iter().any(|id| id == "491500000004@s.whatsapp.net"));
}

/// Drawing the open picker frame after frame, with the pointer moving over
/// it and a recipient picked, chooses its list once.
#[test]
fn frames_with_the_picker_open_do_not_choose_the_list_again() {
    let mut app = app();
    crowd(&mut app);
    let chat = app.open_chat.clone().expect("an open sample chat");
    app.dialog = Some(Dialog::Forward {
        chat,
        messages: vec!["ada-format".to_owned()],
    });
    app.forward_limit = crate::model::FORWARD_LIMIT;
    let ctx = egui::Context::default();
    app.attach(&ctx);
    render(&mut app, &ctx);
    let drawn = times_chosen();
    assert!(drawn >= 1, "the picker drew its list");
    for step in 0..20 {
        let moved = egui::pos2(500.0 + step as f32, 300.0 + 8.0 * step as f32);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1180.0, 780.0),
                )),
                events: vec![egui::Event::PointerMoved(moved)],
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx().clone();
                app.background_frame(&ctx);
                app.frame_ui(ui);
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(times_chosen(), drawn, "hovering rows chooses nothing");
    app.forward_recipients = vec!["491500000002@s.whatsapp.net".to_owned()];
    render(&mut app, &ctx);
    assert_eq!(times_chosen(), drawn, "picking a recipient chooses nothing");
    app.forward_search = "group".into();
    render(&mut app, &ctx);
    assert_eq!(times_chosen(), drawn + 1, "a search chooses once");
}
