//! What lets a send leave a composer that holds an assistant's draft.
//!
//! An assistant's draft (`write_draft`, `docs/specs/mcp.md`) goes out only
//! by the person's own gesture. While the composer holds that text as the
//! assistant wrote it, a send goes only by a gesture begun after the text was
//! first drawn there: a key pressed afresh, never a repeat of one already
//! held, or a click whose press came after. A key held down or a button
//! pressed before then was meant for what the composer showed before. Every
//! way the composer sends asks this one gate: Enter in the field, Enter,
//! Space or a click on its send button, and the attachment review's send.

use egui::{Context, Event, Id, Key, PointerButton, Response};

use crate::app::App;

/// The run of passes in which a composer has drawn an assistant's text
/// untouched: whose composer, chat and text (`owner`, a hash of the three),
/// the egui time of the pass that first drew it, and the last pass that
/// drew it. A pass without it ends the run, so the text counts as new each
/// time it comes back: a chat opened or an account switched to, the pane
/// beside drawn again, a window made again, a draft loaded after a restart.
#[derive(Clone, Copy)]
struct Shown {
    owner: Id,
    since: f64,
    pass: u64,
}

/// The primary button's press as the composers saw it, once per pass: egui
/// forgets when a press began in the pass that lets it go, the one where a
/// click is decided.
#[derive(Clone, Copy, Default)]
struct Press {
    /// The pass this was worked out in.
    pass: Option<u64>,
    /// When the press that a release in this pass ends began.
    began: Option<f64>,
    /// When the press still held at the end of this pass began.
    held_since: Option<f64>,
}

/// Whether a send from the composer drawn now may go, decided once per pass
/// before any of its sends is read.
pub(super) struct SendGate {
    /// When the composer first showed the assistant's text it still holds
    /// untouched; `None` while it holds the person's own text.
    since: Option<f64>,
    now: f64,
    /// When the press behind a click in this pass began, if a composer saw it.
    press_began: Option<f64>,
}

impl SendGate {
    /// The gate of the composer `field` of the account drawn now, open on
    /// `chat`. Called each pass that draws the field, which is what keeps
    /// the run of passes showing the text going.
    pub(super) fn new(app: &App, ctx: &Context, field: Id, chat: &str) -> Self {
        let pass = ctx.cumulative_pass_nr();
        let now = ctx.input(|input| input.time);
        let press_began = press_began(ctx, pass, now);
        let key = field.with("assistant-shown");
        let since = if app.assistant_text_untouched(chat) {
            let owner = field.with((app.account().id.as_str(), chat, app.composer.as_str()));
            Some(ctx.data_mut(|data| {
                let shown = data.get_temp_mut_or_default::<Option<Shown>>(key);
                match shown {
                    Some(run) if run.owner == owner && run.pass + 1 >= pass => {
                        run.pass = pass;
                        run.since
                    }
                    _ => {
                        *shown = Some(Shown {
                            owner,
                            since: now,
                            pass,
                        });
                        now
                    }
                }
            }))
        } else {
            ctx.data_mut(|data| data.remove::<Option<Shown>>(key));
            None
        };
        Self {
            since,
            now,
            press_began,
        }
    }

    /// Whether a send key pressed in this pass sends: always for the
    /// person's own text, and for an assistant's only when the press is
    /// fresh and the text was on screen before it.
    pub(super) fn key(&self, repeat: bool) -> bool {
        self.since.is_none_or(|since| !repeat && self.now > since)
    }

    /// Whether `button` was clicked in this pass by a gesture that may send.
    /// A pointer's click counts from when its press began; Enter or Space
    /// on the focused button, or a screen reader's click, from this pass.
    pub(super) fn button(&self, button: &Response) -> bool {
        if !button.clicked() {
            return false;
        }
        let Some(since) = self.since else {
            return true;
        };
        if button.clicked_by(PointerButton::Primary) {
            return self.press_began.is_some_and(|began| began > since);
        }
        let fresh = button.ctx.input(|input| {
            input.has_accesskit_action_request(button.id, egui::accesskit::Action::Click)
                || input.events.iter().any(|event| {
                    matches!(
                        event,
                        Event::Key {
                            key: Key::Enter | Key::Space,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                })
        });
        fresh && self.now > since
    }
}

/// When the press that a primary release in this pass ends began, worked out
/// once per pass for both panes, which share the pointer. A press egui saw
/// while no composer was drawn is unknown, and refuses: the run showing an
/// assistant's text starts with the composer's next pass anyway.
fn press_began(ctx: &Context, pass: u64, now: f64) -> Option<f64> {
    let (first, last) = ctx.input(|input| {
        let mut presses = input.events.iter().filter_map(|event| match event {
            Event::PointerButton {
                button: PointerButton::Primary,
                pressed,
                ..
            } => Some(*pressed),
            _ => None,
        });
        let first = presses.next();
        (first, presses.next_back().or(first))
    });
    // The pointer is the window's, not a pane's: one record for both.
    let id = Id::unique("composer-send-press");
    ctx.data_mut(|data| {
        let press = data.get_temp_mut_or_default::<Press>(id);
        if press.pass != Some(pass) {
            // A release first in the pass ends the press held before it,
            // whatever follows; a press first starts the gesture now.
            press.began = match first {
                Some(true) => Some(now),
                _ => press.held_since,
            };
            press.held_since = match last {
                Some(true) => Some(now),
                Some(false) => None,
                None => press.held_since,
            };
            press.pass = Some(pass);
        }
        press.began
    })
}
