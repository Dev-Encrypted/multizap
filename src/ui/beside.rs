//! The pane beside: a second linked account shown next to the first, so both
//! can be read and written to without switching.
//!
//! It is drawn with the views the window's own pane uses, laid out as a
//! narrow window is: the account's chat list while it has no chat open, and
//! the chat with a way back to the list once it has. Those views draw the
//! active account, so the pane makes its account the active one while it
//! draws (`App::as_beside`), and what they queue is applied to that account.
//! The account in `active` keeps the rail, the list and the keyboard unless
//! the pointer last pressed in this pane (`App::beside_focus`).

use egui::{Align, Layout, Rect, Sense, pos2, vec2};

use crate::app::App;
use crate::i18n::gettext;
use crate::model::Action;
use crate::theme::{self, Icon};

use super::account_column;
use super::pane::{self, Docking};
use super::widgets;

/// The narrowest the pane gets: a chat and its header need about this much.
pub const MIN_WIDTH: f32 = 360.0;
/// Height of the strip naming the account, under the caption buttons.
const STRIP: f32 = 40.0;
/// What the strip needs beside the caption buttons MultiZap draws.
const STRIP_MIN_CONTENT: f32 = 180.0;
/// An account's picture in the strip.
const AVATAR: f32 = 24.0;

/// Whether the window has room for the pane beside another: what stands to
/// its left keeps at least the width a narrow window starts at.
pub fn fits(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() - super::NARROW_WIDTH >= MIN_WIDTH
}

/// How wide the pane is drawn, or `None` while the window has no room for it:
/// what stands to its left keeps at least the width a narrow window starts at, so neither
/// is squeezed into a layout it was not made for. Also `None` with no pane,
/// before an account is linked and behind the lock.
pub fn width(app: &App, ctx: &egui::Context) -> Option<f32> {
    let beside = app.beside_index()?;
    // Both accounts must be linked: the window's own shows its link screen
    // otherwise, and an account that was cut off has nothing to show.
    if !app.is_linked() || !app.accounts[beside].is_linked() || app.app_lock.is_locked() {
        return None;
    }
    let room = ctx.content_rect().width() - super::NARROW_WIDTH;
    fits(ctx).then(|| app.settings.beside_pane_width.clamp(MIN_WIDTH, room))
}

/// Draws the pane at the window's right edge, before what stands to its left
/// is laid out. Nothing when the window has no room for it.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let Some(wanted) = width(app, ui.ctx()) else {
        app.beside_rect = None;
        return;
    };
    // The window's own pane is the narrower for it.
    let docking = pane::docked(
        app,
        ui,
        "beside-pane",
        wanted,
        MIN_WIDTH,
        super::NARROW_WIDTH,
        |app, ui| {
            app.as_beside(|app| contents(app, ui));
        },
    );
    // Only a drag moves the edge off the width asked for.
    if let Docking::Docked { width, wanted } = docking
        && (width - wanted).abs() > 1.0
    {
        app.settings.beside_pane_width = width;
        app.actions.push(Action::SettingsChanged);
    }
}

/// The strip naming the account, then its chat list or its open chat.
fn contents(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    app.beside_rect = Some(ui.max_rect());
    strip(app, ui);
    // The rule that also says whether its chat counts as seen.
    if !app.shows_open_chat() {
        super::chats::side_show(app, ui);
        return;
    }
    let search_overlay = pane::show(app, ui);
    let info_overlay = super::info::show(app, ui);
    egui::CentralPanel::default()
        .frame(super::central_frame(app))
        .show(ui, |ui| super::conversation::show(app, ui));
    if let Some(region) = search_overlay {
        pane::show_overlay(app, &ctx, region);
    }
    if let Some(region) = info_overlay {
        super::info::show_overlay(app, &ctx, region);
    }
}

/// The account's picture, its name and connection, and what to do with the
/// pane: show this account in the window's main place, or close it. The
/// top of it drags the window, clear of the caption buttons MultiZap draws.
fn strip(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let ctx = ui.ctx().clone();
    let top = ui.max_rect();
    let room = super::caption_room(
        &ctx,
        Rect::from_min_size(top.min, vec2(top.width(), STRIP)),
        STRIP_MIN_CONTENT,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(top.width(), STRIP + room.top), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, palette.sidebar());
    // Before the buttons, so they keep their clicks.
    super::caption_drag(ui, rect);
    let row = Rect::from_min_max(
        pos2(rect.left() + 12.0 + room.left, rect.top() + room.top),
        pos2(rect.right() - 8.0 - room.right, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let close = theme::icon_button(
        &mut child,
        Icon::X,
        16.0,
        palette.secondary,
        palette.text,
        &gettext(locale, "Close side by side"),
    );
    if close.clicked() {
        app.actions.push(Action::CloseBeside);
    }
    let swap = theme::icon_button(
        &mut child,
        Icon::ArrowLeftRight,
        16.0,
        palette.secondary,
        palette.text,
        &gettext(locale, "Swap sides"),
    );
    if swap.clicked() {
        app.actions
            .push(Action::SwitchAccount(app.account().id.clone()));
    }
    let room_left = (child.min_rect().left() - row.left() - 8.0).max(0.0);
    let me = app.account().me.clone().unwrap_or_default();
    let name = app.account().display_label(locale);
    let (status, tone) = account_column::status(locale, &app.account().link);
    let dot = account_column::tone_color(tone, &palette);
    let center = row.center().y;
    let mut x = row.left();
    let picture = (!me.is_empty())
        .then(|| app.account_mut().avatar(&me))
        .flatten();
    let image = Rect::from_min_size(pos2(x, center - AVATAR / 2.0), vec2(AVATAR, AVATAR));
    widgets::paint_avatar(
        &child,
        &palette,
        image,
        &name,
        if me.is_empty() {
            app.account().id.as_str()
        } else {
            &me
        },
        picture.as_deref(),
    );
    x += AVATAR + 8.0;
    let text_width = (row.left() + room_left - x).max(0.0);
    let title = widgets::line(
        &child,
        &name,
        theme::bold(14.0),
        palette.text,
        text_width,
        1,
    );
    title.paint(&child, pos2(x, center - title.size().y / 2.0), palette.text);
    let after = x + title.size().x + 8.0;
    let dot_center = pos2(after + 3.0, center);
    if after + 8.0 < row.left() + room_left {
        child.painter().circle_filled(dot_center, 3.0, dot);
        let status = widgets::line(
            &child,
            &status,
            theme::regular(12.0),
            palette.dim,
            (row.left() + room_left - after - 14.0).max(0.0),
            1,
        );
        status.paint(
            &child,
            pos2(after + 12.0, center - status.size().y / 2.0),
            palette.dim,
        );
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, palette.outline),
    );
}
