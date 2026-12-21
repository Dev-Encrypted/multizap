//! The column of accounts at the window's left, beside the navigation rail,
//! while two or more numbers are linked: each account's picture, name,
//! connection and unread chats, the one on screen lit, so every number is in
//! view and one click away. Compact, it keeps the pictures alone, ringed in
//! their connection's colour. Hidden from its header, it leaves the window
//! as it is with one account; the account switcher under our avatar in the
//! rail shows it again. With one account there is no column.

use std::borrow::Cow;

use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, Sense, Vec2, pos2, vec2};

use crate::app::App;
use crate::backend::LinkStatus;
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::{AccountId, Action, Dialog};
use crate::settings::AccountColumn;
use crate::theme::{self, Icon, Palette};

use super::focus::{Stop, TabStop};
use super::widgets;

/// Width of the column, on every platform: room for a picture, a name and
/// a status line beside the unread count, and on macOS for the traffic
/// lights beside its title.
pub const WIDTH: f32 = 232.0;
/// Width of the compact column: a picture, its ring and badges, with the
/// inset the full rows leave around their card.
pub const COMPACT_WIDTH: f32 = 64.0;
/// The ring round a picture in the compact column, in its connection's
/// colour, and the room between the two.
const RING: f32 = 2.0;
const RING_GAP: f32 = 2.0;
/// The square button at the right of an account's row that opens it beside
/// the account on screen.
const BESIDE_BUTTON: f32 = 28.0;
/// Height of one account's row.
const ROW: f32 = 56.0;
/// An account's picture in its row.
const AVATAR: f32 = 36.0;
/// Room between the column's sides and a row's card, as the chat list
/// leaves around its rows' highlight.
const INSET: f32 = 8.0;
/// Width of the accent bar at the column's left edge beside the account on
/// screen.
const BAR: f32 = 3.0;
/// Height of Add account at the column's foot.
const FOOT_ROW: f32 = 40.0;
/// What the header needs beside the caption buttons MultiZap draws: the title,
/// Show pictures only and Hide accounts.
const HEADER_MIN_CONTENT: f32 = 148.0;
/// What the compact header needs: its two buttons.
const COMPACT_HEADER_MIN_CONTENT: f32 = COMPACT_WIDTH - 2.0 * INSET;
/// The row the compact header's buttons take under the macOS traffic
/// lights, which are wider than the compact column.
const COMPACT_BUTTON_ROW: f32 = 36.0;
/// The label colours' green (`labels::PRESET_COLORS`), for a connected
/// account's dot.
const CONNECTED_GREEN: &str = "#22c55e";

/// Where the column was laid out, for layout tests.
pub(crate) fn rect_id() -> egui::Id {
    super::pane_id("account-column")
}

/// Stable id of an account's row, for tests and the demo.
pub fn row_id(id: &AccountId) -> egui::Id {
    super::pane_id(("account-column-row", id.as_str()))
}

/// Stable id of an account's button for opening it beside the one on screen.
pub fn beside_button_id(id: &AccountId) -> egui::Id {
    super::pane_id(("account-column-beside", id.as_str()))
}

/// Stable id of Add account at the column's foot.
pub fn add_account_id() -> egui::Id {
    super::pane_id("account-column-add")
}

fn width_id() -> egui::Id {
    super::pane_id("account-column-width")
}

/// How wide the column stands in `mode`; nothing while hidden.
pub fn width(mode: AccountColumn) -> f32 {
    match mode {
        AccountColumn::Full => WIDTH,
        AccountColumn::Compact => COMPACT_WIDTH,
        AccountColumn::Hidden => 0.0,
    }
}

/// Whether the column stands at the window's left: two or more accounts,
/// not hidden, and a window wide enough that what is beside it would not
/// be narrow without it, at the width of its mode. It steps aside before the
/// rail and the list do, when the info panel or the search pane needs the
/// room.
pub fn shown(app: &App, ctx: &egui::Context) -> bool {
    let column = width(app.settings.account_column);
    if !app.has_several_accounts() || column == 0.0 || !app.is_linked() || app.app_lock.is_locked()
    {
        return false;
    }
    let width = super::layout_width(ctx);
    if width - column < super::NARROW_WIDTH {
        return false;
    }
    let mut list = super::chats::compact_width(ctx);
    if super::full_list(app) {
        list += app.settings.sidebar_width;
    }
    !super::pane::crowds(app, width - column - list)
}

/// Notes, before anything is laid out, how wide the column stands at the
/// left this frame, for the headers beside it ([`drawn_width`]).
pub(crate) fn begin(app: &App, ctx: &egui::Context) {
    let width = if shown(app, ctx) {
        width(app.settings.account_column)
    } else {
        0.0
    };
    ctx.data_mut(|data| data.insert_temp(width_id(), width));
}

/// How wide the column stands at the window's left this frame: what the
/// rail and the headers beside it are moved along by.
pub fn drawn_width(ctx: &egui::Context) -> f32 {
    ctx.data(|data| data.get_temp::<f32>(width_id()))
        .unwrap_or(0.0)
}

/// How an account's connection reads in its row: its dot's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Connected to WhatsApp: green.
    Connected,
    /// On its way, or waiting for the phone: amber.
    Waiting,
    /// Cut off, unlinked by the phone, or failed: red.
    Trouble,
}

/// The mark the compact column adds to a connection that is not up, so its
/// state does not rest on colour alone: a clock while it is on its way or
/// waiting for the phone, a warning while it is cut off or failed. A
/// connected account has none.
fn tone_icon(tone: Tone) -> Option<Icon> {
    match tone {
        Tone::Connected => None,
        Tone::Waiting => Some(Icon::Clock),
        Tone::Trouble => Some(Icon::CircleAlert),
    }
}

/// What an account's row says of its connection, and in which tone.
pub(crate) fn status(locale: Locale, link: &LinkStatus) -> (Cow<'static, str>, Tone) {
    match link {
        LinkStatus::Connected => (gettext(locale, "Connected"), Tone::Connected),
        LinkStatus::Starting | LinkStatus::Connecting => {
            (gettext(locale, "Connecting…"), Tone::Waiting)
        }
        // Linking by phone number shows a code to type, not one to scan.
        LinkStatus::Unlinked {
            pair_code: None,
            pairing_phone: None,
            ..
        } => (gettext(locale, "Scan the code to link"), Tone::Waiting),
        LinkStatus::Unlinked { .. } => (gettext(locale, "Link with a phone number"), Tone::Waiting),
        // What the window announces for the same state.
        LinkStatus::Disconnected { .. } => (gettext(locale, "Connection lost"), Tone::Trouble),
        LinkStatus::LoggedOut => (gettext(locale, "Not linked to a phone"), Tone::Trouble),
        LinkStatus::Failed(_) => (gettext(locale, "Could not connect"), Tone::Trouble),
    }
}

/// The colour of a tone's dot: the theme's warning and danger colours, and
/// the labels' green made readable on the column (3:1, as for any mark
/// that carries meaning).
pub(crate) fn tone_color(tone: Tone, palette: &Palette) -> Color32 {
    match tone {
        Tone::Connected => theme::readable_on(
            palette.panel,
            super::labels::color_of(palette, CONNECTED_GREEN),
            palette.text,
            3.0,
        ),
        Tone::Waiting => palette.warning,
        Tone::Trouble => palette.danger,
    }
}

/// What the column lists for one account.
struct Entry {
    id: AccountId,
    name: String,
    status: Cow<'static, str>,
    tone: Tone,
    me: String,
    picture: Option<std::path::PathBuf>,
    unread: u32,
    current: bool,
    /// Whether this account's desktop notifications are off.
    muted: bool,
    /// Whether the account stands in the pane beside the one on screen.
    beside: bool,
    /// Whether it can be opened or closed beside now: linked, not the one on
    /// screen, and the window has room for two.
    can_beside: bool,
}

fn entries(app: &mut App, room: bool) -> Vec<Entry> {
    let locale = app.locale;
    let active = app.active;
    let beside = app.beside.clone();
    (0..app.accounts.len())
        .map(|index| {
            let account = &mut app.accounts[index];
            let me = account.me.clone().unwrap_or_default();
            let picture = (!me.is_empty()).then(|| account.avatar(&me)).flatten();
            let (status, tone) = status(locale, &account.link);
            Entry {
                id: account.id.clone(),
                name: account.display_label(locale),
                status,
                tone,
                me,
                picture,
                unread: account.unread_chat_count(),
                current: index == active,
                muted: !account.settings.notifications,
                beside: beside.as_ref() == Some(&account.id),
                can_beside: account.is_linked()
                    && index != active
                    && (room || beside.as_ref() == Some(&account.id)),
            }
        })
        .collect()
}

/// The column as a fixed panel at the window's left, in the chat list's
/// own colour: it is a list too, and its rows light as the chat rows do.
/// The rail beside it, a shade darker, parts the two without a line.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let compact = app.settings.account_column == AccountColumn::Compact;
    let panel = egui::Panel::left("account-column")
        .resizable(false)
        .exact_size(if compact { COMPACT_WIDTH } else { WIDTH })
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(palette.sidebar())
                .inner_margin(Margin::ZERO),
        );
    let response = panel.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if compact {
            compact_header(app, ui);
        } else {
            header(app, ui);
        }
        let entries = entries(app, super::beside::fits(ui.ctx()));
        let rows = (ui.available_height() - FOOT_ROW - 2.0 * INSET).max(0.0);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), rows),
            Layout::top_down(Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("account-column-rows")
                    .auto_shrink([false, false])
                    .max_height(rows)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (index, entry) in entries.iter().enumerate() {
                            if compact {
                                compact_row(app, ui, index, entry);
                            } else {
                                row(app, ui, index, entry);
                            }
                        }
                    });
            },
        );
        ui.add_space(INSET);
        add_account(app, ui, compact);
    });
    let rect = response.response.rect;
    ui.ctx().data_mut(|data| data.insert_temp(rect_id(), rect));
}

/// The title, Show pictures only and Hide accounts, on the row the headers
/// beside it have theirs, clear of the traffic lights or the caption buttons
/// MultiZap draws over the corner. It drags the window.
fn header(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let ctx = ui.ctx().clone();
    let top = ui.max_rect();
    let macos = theme::macos_chrome(&ctx);
    let room = super::caption_room(
        &ctx,
        Rect::from_min_size(top.min, vec2(top.width(), theme::TOP_BAR_HEIGHT)),
        HEADER_MIN_CONTENT,
    );
    let (rect, _) = ui.allocate_exact_size(
        vec2(top.width(), theme::TOP_BAR_HEIGHT + room.top),
        Sense::hover(),
    );
    // Before the button, so it keeps its clicks.
    if macos {
        super::titlebar_drag(ui, rect);
    } else {
        super::caption_drag(ui, rect);
    }
    let left = if macos {
        theme::traffic_light_inset(&ctx)
    } else {
        room.left
    };
    // The same margins and row as the chat list's header, so the titles
    // share a centre line.
    let row = Rect::from_min_max(
        pos2(rect.left() + 14.0 + left, rect.top() + 8.0 + room.top),
        pos2(
            rect.right() - 14.0,
            rect.top() + 8.0 + room.top + super::conversation::HEADER_ROW,
        ),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(Layout::right_to_left(Align::Center)),
    );
    // Right to left: Hide accounts at the edge, Show pictures only beside it.
    hide_button(app, &mut child);
    mode_button(app, &mut child, false);
    let room = (child.min_rect().left() - row.left() - 8.0).max(0.0);
    let title = widgets::line(
        &child,
        &gettext(app.locale, "Accounts"),
        theme::bold(16.0),
        palette.text,
        room,
        1,
    );
    title.paint(
        &child,
        pos2(row.left(), row.center().y - title.size().y / 2.0),
        palette.text,
    );
}

/// The compact column's header: Show names and Hide accounts side by side,
/// on the row the headers beside it have theirs. On macOS the traffic
/// lights, wider than the column, take that row and reach over the rail
/// (which starts under them, as it does with no column), and the buttons
/// stand in a row of their own under them. It drags the window.
fn compact_header(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let top = ui.max_rect();
    let macos = theme::macos_chrome(&ctx);
    let lights = macos && theme::traffic_light_inset(&ctx) > 0.0;
    let room = super::caption_room(
        &ctx,
        Rect::from_min_size(top.min, vec2(top.width(), theme::TOP_BAR_HEIGHT)),
        COMPACT_HEADER_MIN_CONTENT,
    );
    let below = if lights { COMPACT_BUTTON_ROW } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(
        vec2(top.width(), theme::TOP_BAR_HEIGHT + room.top + below),
        Sense::hover(),
    );
    if macos {
        super::titlebar_drag(ui, rect);
    } else {
        super::caption_drag(ui, rect);
    }
    let row = if lights {
        Rect::from_min_max(
            pos2(
                rect.left() + INSET / 2.0,
                rect.bottom() - COMPACT_BUTTON_ROW,
            ),
            pos2(rect.right() - INSET / 2.0, rect.bottom()),
        )
    } else {
        let left = rect.left() + INSET / 2.0 + room.left;
        let right = (rect.right() - INSET / 2.0 - room.right).max(left);
        Rect::from_min_max(
            pos2(left, rect.top() + 8.0 + room.top),
            pos2(
                right,
                rect.top() + 8.0 + room.top + super::conversation::HEADER_ROW,
            ),
        )
    };
    // One cell each, in reading order: Show names, then Hide accounts.
    let half = row.width() / 2.0;
    for (index, cell) in [
        Rect::from_min_size(row.min, vec2(half, row.height())),
        Rect::from_min_size(row.min + vec2(half, 0.0), vec2(half, row.height())),
    ]
    .into_iter()
    .enumerate()
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cell)
                .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
        );
        if index == 0 {
            mode_button(app, &mut child, true);
        } else {
            hide_button(app, &mut child);
        }
    }
}

/// Hide accounts: the column goes, and the switcher brings it back.
fn hide_button(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let hide = theme::icon_button(
        ui,
        Icon::PanelLeft,
        18.0,
        palette.secondary,
        palette.text,
        &gettext(app.locale, "Hide accounts"),
    )
    .tab_stop(Stop::HideAccounts);
    if hide.clicked() {
        app.actions
            .push(Action::SetAccountColumn(AccountColumn::Hidden));
    }
}

/// Show pictures only in the full column, Show names in the compact one.
fn mode_button(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let palette = app.palette;
    let (icon, label, mode) = if compact {
        (
            Icon::ChevronRight,
            gettext(app.locale, "Show names"),
            AccountColumn::Full,
        )
    } else {
        (
            Icon::ChevronLeft,
            gettext(app.locale, "Show pictures only"),
            AccountColumn::Compact,
        )
    };
    let button = theme::icon_button(ui, icon, 18.0, palette.secondary, palette.text, &label)
        .tab_stop(Stop::AccountColumnMode);
    if button.clicked() {
        app.actions.push(Action::SetAccountColumn(mode));
    }
}

/// One account: its picture, its name with its connection under it, and its
/// unread chats; the one on screen lit, with the accent's bar at the
/// column's edge. A click shows it, and a right-click offers what the
/// switcher does for it, and Rename….
fn row(app: &mut App, ui: &mut egui::Ui, index: usize, entry: &Entry) {
    let palette = app.palette;
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let card = cell.shrink2(vec2(INSET, 0.0));
    let response = ui.interact(card, row_id(&entry.id), Sense::click());
    theme::reveal_focus_in(ui, &response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            entry.current,
            row_label(app.locale, entry),
        )
    });
    if ui.is_rect_visible(cell) {
        let hovered = response.hovered() || response.has_focus();
        if entry.current {
            widgets::highlight_card(ui, &palette, card, palette.surface_active);
            current_bar(ui, &palette, cell, card);
        } else if hovered {
            widgets::highlight_card(ui, &palette, card, palette.surface_hover);
        }
        let avatar = Rect::from_center_size(
            pos2(card.left() + 10.0 + AVATAR / 2.0, card.center().y),
            Vec2::splat(AVATAR),
        );
        widgets::paint_avatar(
            ui,
            &palette,
            avatar,
            &entry.name,
            if entry.me.is_empty() {
                entry.id.as_str()
            } else {
                &entry.me
            },
            entry.picture.as_deref(),
        );
        // The unread count and the muted bell at the right, as the chat
        // rows have them; the name and status take what is left.
        let mut right = card.right() - 10.0;
        // Opening the account in a pane beside the one on screen, or closing
        // that pane: offered while the window has room for two.
        let beside_button = entry.can_beside.then(|| {
            right -= BESIDE_BUTTON + 4.0;
            Rect::from_center_size(
                pos2(card.right() - 10.0 - BESIDE_BUTTON / 2.0, card.center().y),
                Vec2::splat(BESIDE_BUTTON),
            )
        });
        if entry.unread > 0 {
            let width = widgets::badge(
                ui,
                &palette,
                pos2(right - 10.0, card.center().y),
                entry.unread,
                entry.muted,
            );
            right -= width.max(20.0) + 6.0;
        }
        if entry.muted {
            let bell =
                Rect::from_center_size(pos2(right - 7.0, card.center().y), Vec2::splat(14.0));
            Icon::BellOff.image(palette.dim, 14.0).paint_at(ui, bell);
            right -= 20.0;
        }
        let x = avatar.right() + 10.0;
        let width = (right - x).max(0.0);
        let name = widgets::line(
            ui,
            &entry.name,
            theme::semibold(14.0),
            palette.text,
            width,
            1,
        );
        let dot = 7.0;
        let status = widgets::line(
            ui,
            &entry.status,
            theme::regular(12.5),
            palette.secondary,
            (width - dot - 6.0).max(0.0),
            1,
        );
        let height = name.size().y + 2.0 + status.size().y;
        let top = card.center().y - height / 2.0;
        name.paint(ui, pos2(x, top), palette.text);
        let status_top = top + name.size().y + 2.0;
        ui.painter().circle_filled(
            pos2(x + dot / 2.0, status_top + status.size().y / 2.0),
            dot / 2.0,
            tone_color(entry.tone, &palette),
        );
        status.paint(ui, pos2(x + dot + 6.0, status_top), palette.secondary);
        if let Some(button) = beside_button {
            let toggle = ui.interact(button, beside_button_id(&entry.id), Sense::click());
            let label = if entry.beside {
                gettext(app.locale, "Close side by side")
            } else {
                gettext(app.locale, "Open side by side")
            };
            toggle.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::Button,
                    ui.is_enabled(),
                    entry.beside,
                    format!("{label}, {}", entry.name),
                )
            });
            let lit = toggle.hovered() || toggle.has_focus();
            if lit || entry.beside {
                widgets::highlight_card(
                    ui,
                    &palette,
                    button,
                    if lit {
                        palette.surface_hover
                    } else {
                        palette.surface_active
                    },
                );
            }
            let tint = if entry.beside {
                palette.accent
            } else if lit {
                palette.text
            } else {
                palette.dim
            };
            Icon::Columns2.image(tint, 16.0).paint_at(
                ui,
                Rect::from_center_size(button.center(), Vec2::splat(16.0)),
            );
            if toggle.clicked() {
                app.actions.push(if entry.beside {
                    Action::CloseBeside
                } else {
                    Action::OpenBeside(entry.id.clone())
                });
            }
            toggle
                .on_hover_text(label)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        }
    }
    let response = response.tab_stop(Stop::Account(u8::try_from(index).unwrap_or(u8::MAX)));
    if response.clicked() && !entry.current {
        app.actions.push(Action::SwitchAccount(entry.id.clone()));
    }
    let response = if entry.current {
        response
    } else {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    fastframe_ui::Menu::new()
        .id(response.id.with("popup"))
        .min_width(190.0)
        .show_context(&response, |menu| context_menu(app, menu, entry));
}

/// One account in the compact column: its picture ringed in its
/// connection's colour, its unread chats on the picture's corner and the
/// crossed-out bell under them while muted; the one on screen lit, with the
/// accent's bar at the column's edge. Its name and connection are in the
/// tooltip; a click and a right-click do what they do on a full row.
fn compact_row(app: &mut App, ui: &mut egui::Ui, index: usize, entry: &Entry) {
    let palette = app.palette;
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let card = cell.shrink2(vec2(INSET, 0.0));
    let response = ui.interact(card, row_id(&entry.id), Sense::click());
    theme::reveal_focus_in(ui, &response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            entry.current,
            row_label(app.locale, entry),
        )
    });
    if ui.is_rect_visible(cell) {
        let hovered = response.hovered() || response.has_focus();
        let fill = if entry.current {
            palette.surface_active
        } else if hovered {
            palette.surface_hover
        } else {
            palette.sidebar()
        };
        if entry.current {
            widgets::highlight_card(ui, &palette, card, palette.surface_active);
            current_bar(ui, &palette, cell, card);
        } else if hovered {
            widgets::highlight_card(ui, &palette, card, palette.surface_hover);
        }
        let avatar = Rect::from_center_size(card.center(), Vec2::splat(AVATAR));
        ui.painter().circle_stroke(
            avatar.center(),
            AVATAR / 2.0 + RING_GAP + RING / 2.0,
            egui::Stroke::new(RING, tone_color(entry.tone, &palette)),
        );
        widgets::paint_avatar(
            ui,
            &palette,
            avatar,
            &entry.name,
            if entry.me.is_empty() {
                entry.id.as_str()
            } else {
                &entry.me
            },
            entry.picture.as_deref(),
        );
        if entry.unread > 0 {
            widgets::badge(
                ui,
                &palette,
                pos2(avatar.right() - 2.0, avatar.top() + 4.0),
                entry.unread,
                entry.muted,
            );
        }
        if let Some(icon) = tone_icon(entry.tone) {
            // The ring's colour again as a shape, at the corner the bell and
            // the count leave free, on a disc of the row's colour.
            let at = pos2(avatar.left() + 2.0, avatar.bottom() - 4.0);
            ui.painter().circle_filled(at, 8.0, fill);
            icon.image(tone_color(entry.tone, &palette), 11.0)
                .paint_at(ui, Rect::from_center_size(at, Vec2::splat(11.0)));
        }
        if entry.muted {
            // On a disc of the row's own colour, so it reads over the picture.
            let at = pos2(avatar.right() - 2.0, avatar.bottom() - 4.0);
            ui.painter().circle_filled(at, 8.0, fill);
            Icon::BellOff
                .image(palette.dim, 11.0)
                .paint_at(ui, Rect::from_center_size(at, Vec2::splat(11.0)));
        }
    }
    let response = response
        .tab_stop(Stop::Account(u8::try_from(index).unwrap_or(u8::MAX)))
        .on_hover_text(format!("{}\n{}", entry.name, entry.status));
    if response.clicked() && !entry.current {
        app.actions.push(Action::SwitchAccount(entry.id.clone()));
    }
    let response = if entry.current {
        response
    } else {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    fastframe_ui::Menu::new()
        .id(response.id.with("popup"))
        .min_width(190.0)
        .show_context(&response, |menu| context_menu(app, menu, entry));
}

/// The accent's bar at the column's left edge beside the account on screen.
fn current_bar(ui: &egui::Ui, palette: &Palette, cell: Rect, card: Rect) {
    let bar = Rect::from_min_size(
        pos2(cell.left(), card.top() + 12.0),
        vec2(BAR, card.height() - 24.0),
    );
    ui.painter().rect_filled(
        bar,
        CornerRadius {
            nw: 0,
            sw: 0,
            ne: 2,
            se: 2,
        },
        palette.accent,
    );
}

/// What a right-click on an account offers: its notifications, as the
/// switcher's bell, and a name of its own on this computer.
fn context_menu(app: &mut App, menu: &mut fastframe_ui::MenuUi<'_>, entry: &Entry) {
    let locale = app.locale;
    let (icon, label) = if entry.muted {
        (Icon::Bell, gettext(locale, "Unmute notifications"))
    } else {
        (Icon::BellOff, gettext(locale, "Mute notifications"))
    };
    if super::menu::item(menu, Some(icon), &label) {
        app.actions.push(Action::SetAccountNotifications(
            entry.id.clone(),
            entry.muted,
        ));
    }
    if entry.can_beside {
        let (label, action) = if entry.beside {
            (gettext(locale, "Close side by side"), Action::CloseBeside)
        } else {
            (
                gettext(locale, "Open side by side"),
                Action::OpenBeside(entry.id.clone()),
            )
        };
        if super::menu::item(menu, Some(Icon::Columns2), &label) {
            app.actions.push(action);
        }
    }
    if super::menu::item(menu, Some(Icon::Pencil), &gettext(locale, "Rename…")) {
        app.actions
            .push(Action::ShowDialog(Dialog::RenameAccount(entry.id.clone())));
    }
}

/// Add account at the column's foot, as the switcher offers it: its plus
/// alone in the compact column, named by its tooltip.
fn add_account(app: &mut App, ui: &mut egui::Ui, compact: bool) {
    let palette = app.palette;
    let label = gettext(app.locale, "Add account");
    let (cell, _) = ui.allocate_exact_size(vec2(ui.available_width(), FOOT_ROW), Sense::hover());
    let card = cell.shrink2(vec2(INSET, 0.0));
    let response = ui.interact(card, add_account_id(), Sense::click());
    theme::reveal_focus(&response);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &*label));
    if ui.is_rect_visible(cell) {
        let hovered = response.hovered() || response.has_focus();
        if hovered {
            widgets::highlight_card(ui, &palette, card, palette.surface_hover);
        }
        let tint = if hovered {
            palette.text
        } else {
            palette.secondary
        };
        if compact {
            Icon::Plus
                .image(tint, 18.0)
                .paint_at(ui, Rect::from_center_size(card.center(), Vec2::splat(18.0)));
        } else {
            // The plus in a circle as wide as the rows' pictures, so the
            // label lines up with their names.
            let icon = Rect::from_center_size(
                pos2(card.left() + 10.0 + AVATAR / 2.0, card.center().y),
                Vec2::splat(18.0),
            );
            Icon::Plus.image(tint, 18.0).paint_at(ui, icon);
            let x = card.left() + 10.0 + AVATAR + 10.0;
            let text = widgets::line(
                ui,
                &label,
                theme::medium(13.5),
                tint,
                (card.right() - 10.0 - x).max(0.0),
                1,
            );
            text.paint(ui, pos2(x, card.center().y - text.size().y / 2.0), tint);
        }
    }
    let response = response
        .tab_stop(Stop::AddAccount)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = if compact {
        response.on_hover_text(&*label)
    } else {
        response
    };
    if response.clicked() {
        app.actions.push(Action::AddAccount);
    }
}

/// What a screen reader says for an account's row, with the switcher's
/// words for its unread chats and muted notifications.
fn row_label(locale: Locale, entry: &Entry) -> String {
    let mut label = format!("{}, {}", entry.name, entry.status);
    if entry.unread > 0 {
        label.push_str(", ");
        label.push_str(
            &ngettext(
                locale,
                "{count} unread chat",
                "{count} unread chats",
                entry.unread,
            )
            .replace("{count}", &entry.unread.to_string()),
        );
    }
    if entry.muted {
        label.push_str(", ");
        label.push_str(&gettext(locale, "notifications muted"));
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each connection state reads as the app already says it elsewhere,
    /// in green while connected, amber on its way or waiting for the phone,
    /// and red when cut off.
    #[test]
    fn the_status_line_follows_the_link() {
        let locale = Locale::default();
        for (link, text, tone) in [
            (LinkStatus::Connected, "Connected", Tone::Connected),
            (LinkStatus::Starting, "Connecting…", Tone::Waiting),
            (LinkStatus::Connecting, "Connecting…", Tone::Waiting),
            (
                LinkStatus::Unlinked {
                    qr: Some("code".into()),
                    pair_code: None,
                    pairing_phone: None,
                },
                "Scan the code to link",
                Tone::Waiting,
            ),
            (
                LinkStatus::Unlinked {
                    qr: None,
                    pair_code: Some("ABCD-EFGH".into()),
                    pairing_phone: Some("15550001111".into()),
                },
                "Link with a phone number",
                Tone::Waiting,
            ),
            (
                LinkStatus::Disconnected {
                    reason: "timeout".into(),
                },
                "Connection lost",
                Tone::Trouble,
            ),
            (
                LinkStatus::LoggedOut,
                "Not linked to a phone",
                Tone::Trouble,
            ),
            (
                LinkStatus::Failed("boom".into()),
                "Could not connect",
                Tone::Trouble,
            ),
        ] {
            assert_eq!(
                status(locale, &link),
                (Cow::Borrowed(text), tone),
                "{link:?}"
            );
        }
    }

    /// The compact column's ring says the connection by colour, so every
    /// state that is not up also has a mark of its own shape.
    #[test]
    fn a_connection_that_is_not_up_has_a_mark_besides_its_colour() {
        assert!(tone_icon(Tone::Connected).is_none());
        let waiting = tone_icon(Tone::Waiting).expect("waiting is marked");
        let trouble = tone_icon(Tone::Trouble).expect("trouble is marked");
        assert!(waiting != trouble);
    }

    /// One unread chat reads in the singular, as every other count does.
    #[test]
    fn the_row_names_its_unread_chats_in_the_right_number() {
        let entry = |unread| Entry {
            id: AccountId("1".to_owned()),
            name: "Work".to_owned(),
            status: Cow::Borrowed("Connected"),
            tone: Tone::Connected,
            me: String::new(),
            picture: None,
            unread,
            current: false,
            muted: false,
            beside: false,
            can_beside: false,
        };
        let locale = Locale::default();
        assert_eq!(
            row_label(locale, &entry(1)),
            "Work, Connected, 1 unread chat"
        );
        assert_eq!(
            row_label(locale, &entry(3)),
            "Work, Connected, 3 unread chats"
        );
    }

    /// The dots take the theme's own warning and danger colours; the green
    /// is the labels' green, darkened only as far as a light panel needs to
    /// keep it visible.
    #[test]
    fn the_dots_take_the_themes_colours() {
        for palette in [Palette::dark(), Palette::light()] {
            assert_eq!(tone_color(Tone::Waiting, &palette), palette.warning);
            assert_eq!(tone_color(Tone::Trouble, &palette), palette.danger);
            let green = tone_color(Tone::Connected, &palette);
            assert!(
                theme::contrast(green, palette.panel) >= 3.0,
                "{green:?} on {:?}",
                palette.panel
            );
            assert!(green.g() > green.r() && green.g() > green.b(), "{green:?}");
        }
        assert_eq!(
            tone_color(Tone::Connected, &Palette::dark()),
            Color32::from_rgb(0x22, 0xc5, 0x5e),
            "on a dark panel the green stays as the labels have it"
        );
    }
}
