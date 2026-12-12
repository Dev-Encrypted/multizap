//! The New community dialog: the community's name and description, then
//! the groups we run that may join it.
//!
//! The draft lives in `Account::new_community`; this view edits only its
//! name and description, and pushes `Action`s for everything else.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Sense, pos2, vec2};

use crate::app::App;
use crate::model::{Action, Chat};
use crate::new_community::{Draft, Stage, linkable};
use crate::theme::{self, Icon};

const ROW_HEIGHT: f32 = 52.0;
// Leave room for the modal frame, the action row, and their spacing.
const BODY_INSET: f32 = 104.0;

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    match app.new_community.as_ref().map(|draft| draft.stage) {
        Some(Stage::Naming) => naming(app, ui),
        Some(Stage::Linking) => linking(app, ui),
        // The account that asked went away.
        None => app.actions.push(Action::CloseDialog),
    }
}

/// The community's name field.
pub fn name_field_id() -> egui::Id {
    super::pane_id("new-community-name")
}

/// The community's description field.
pub fn description_field_id() -> egui::Id {
    super::pane_id("new-community-description")
}

/// The id of the rect a group's row was drawn in, for tests.
#[cfg(any(test, feature = "demo"))]
pub fn group_row_id(id: &str) -> egui::Id {
    super::pane_id(("new-community-group", id))
}

/// The groups that may join the new community, as the chat list orders them.
pub fn candidates(app: &App) -> Vec<Chat> {
    app.chats
        .iter()
        .filter(|chat| linkable(chat, &app.communities))
        .cloned()
        .collect()
}

/// The dialog's heading, with Back before it on the second step and Close
/// after it.
fn header(app: &mut App, ui: &mut egui::Ui, label: &str, back: bool) {
    let palette = app.palette;
    ui.horizontal(|ui| {
        if back
            && theme::icon_button(
                ui,
                Icon::ArrowLeft,
                16.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(app.locale, "Back"),
            )
            .clicked()
        {
            app.actions.push(Action::NewCommunityBack);
        }
        theme::text(ui, label, theme::bold(18.0), palette.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::icon_button(
                ui,
                Icon::X,
                16.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(app.locale, "Close"),
            )
            .clicked()
            {
                app.actions.push(Action::CloseDialog);
            }
        });
    });
    ui.add_space(4.0);
}

/// Bounds the scrolling content while keeping the action row in the dialog.
fn body<R>(ui: &mut egui::Ui, id: &str, contents: impl FnOnce(&mut egui::Ui, f32) -> R) -> R {
    let height = (ui.ctx().content_rect().height() - BODY_INSET).max(1.0);
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
        .show(ui, |ui| contents(ui, height))
        .inner
}

fn naming(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(draft) = app.new_community.clone() else {
        return;
    };
    let submitted = body(ui, "name-community", |ui, _| {
        naming_details(app, ui, &draft)
    });
    ui.add_space(12.0);
    let ready = app.new_community.as_ref().is_some_and(Draft::can_advance);
    let problem = app
        .new_community
        .as_ref()
        .and_then(Draft::problem)
        .map(|problem| problem.message(app.locale));
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let next = crate::i18n::gettext(app.locale, "Next");
            let clicked = ui
                .add_enabled_ui(ready, |ui| {
                    let button = theme::pill_button(ui, &palette, &next, true);
                    match &problem {
                        Some(problem) => button.on_disabled_hover_text(problem.as_str()),
                        None => button,
                    }
                })
                .inner
                .clicked();
            if (clicked || submitted) && ready {
                app.actions.push(Action::NewCommunityNext);
            }
        });
    });
}

/// The name and description fields. Returns whether Enter was pressed in the
/// name, which goes on as Next does.
fn naming_details(app: &mut App, ui: &mut egui::Ui, draft: &Draft) -> bool {
    let palette = app.palette;
    let heading = crate::i18n::gettext(app.locale, "New community");
    header(app, ui, &heading, false);
    ui.add_space(4.0);

    let hint = crate::i18n::gettext(app.locale, "Community name (required)");
    let format = egui::TextFormat::simple(theme::regular(16.0), palette.text);
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        crate::bidi::layout_field(ui, text.as_str(), &format)
    };
    let mut name = draft.name.clone();
    let align = if crate::bidi::base_rtl(&name) {
        Align::RIGHT
    } else {
        Align::LEFT
    };
    let typed = name.chars().count();
    let field = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let counter = super::widgets::line(
                    ui,
                    &format!("{typed}/{}", crate::model::GROUP_NAME_LIMIT),
                    theme::regular(12.0),
                    palette.dim,
                    80.0,
                    1,
                );
                let width = (ui.available_width() - counter.size().x - 8.0).max(40.0);
                let response = ui.add_enabled(
                    !draft.creating,
                    egui::TextEdit::singleline(&mut name)
                        .id(name_field_id())
                        .hint_text(
                            egui::RichText::new(hint.as_ref())
                                .color(palette.dim)
                                .font(theme::regular(16.0)),
                        )
                        .font(theme::regular(16.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .char_limit(crate::model::GROUP_NAME_LIMIT)
                        .desired_width(width)
                        .align(egui::Align2([align, egui::Align::TOP]))
                        .layouter(&mut layouter),
                );
                let (spot, _) = ui.allocate_exact_size(counter.size(), Sense::hover());
                counter.paint(ui, spot.min, palette.dim);
                response
            })
            .inner
        });
    theme::focus_outline(
        ui,
        field.inner.id,
        field.response.rect,
        f32::from(theme::RADIUS),
    );
    if !draft.creating && ui.memory(|memory| memory.focused().is_none()) {
        field.inner.request_focus();
    }
    theme::reveal_focus_in(ui, &field.inner);
    let submitted =
        field.inner.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    ui.add_space(8.0);

    // Enter starts a new line, as a description may have several.
    let mut description = draft.description.clone();
    let hint = crate::i18n::gettext(app.locale, "Description (optional)");
    let area = Frame::new()
        .fill(palette.surface)
        .corner_radius(CornerRadius::same(theme::RADIUS))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.add_enabled(
                !draft.creating,
                egui::TextEdit::multiline(&mut description)
                    .id(description_field_id())
                    .hint_text(
                        egui::RichText::new(hint.as_ref())
                            .color(palette.dim)
                            .font(theme::regular(14.0)),
                    )
                    .font(theme::regular(14.0))
                    .text_color(palette.text)
                    .frame(Frame::NONE)
                    .char_limit(crate::model::GROUP_DESCRIPTION_LIMIT)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            )
        });
    theme::focus_outline(
        ui,
        area.inner.id,
        area.response.rect,
        f32::from(theme::RADIUS),
    );
    theme::reveal_focus_in(ui, &area.inner);
    if let Some(edited) = app.new_community.as_mut() {
        edited.name = name;
        edited.description = description;
    }
    submitted
}

fn linking(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let Some(draft) = app.new_community.clone() else {
        return;
    };
    body(ui, "link-community-groups", |ui, height| {
        group_picker(app, ui, &draft, height);
    });
    ui.add_space(8.0);
    let ready = draft.can_create() && !app.community_held();
    // A community asked for from a dialog since closed is still on its way,
    // and one WhatsApp did not answer for waits for its list.
    let creating = draft.creating || app.new_community_request.is_some();
    ui.horizontal(|ui| {
        if creating {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "Creating the community…"),
                theme::regular(12.5),
                palette.secondary,
            );
        } else if app.community_unconfirmed && app.communities_loading {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                crate::i18n::gettext(app.locale, "Checking whether the community was created…"),
                theme::regular(12.5),
                palette.secondary,
            );
        } else if app.community_unconfirmed {
            theme::text(
                ui,
                crate::i18n::gettext(
                    app.locale,
                    "WhatsApp did not say whether the community was created.",
                ),
                theme::regular(12.5),
                palette.secondary,
            );
            let again = crate::i18n::gettext(app.locale, "Check again");
            if ui
                .add_enabled_ui(app.is_connected(), |ui| {
                    theme::pill_button(ui, &palette, &again, false)
                })
                .inner
                .clicked()
            {
                app.actions.push(Action::RefreshCommunities);
            }
        } else {
            theme::text(
                ui,
                crate::i18n::ngettext(
                    app.locale,
                    "{count} selected",
                    "{count} selected",
                    u32::try_from(draft.groups.len()).unwrap_or(u32::MAX),
                )
                .replace("{count}", &draft.groups.len().to_string()),
                theme::regular(13.5),
                palette.secondary,
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let create = crate::i18n::gettext(app.locale, "Create");
            if ui
                .add_enabled_ui(ready, |ui| theme::pill_button(ui, &palette, &create, true))
                .inner
                .clicked()
                && ready
            {
                app.actions.push(Action::CreateCommunity);
            }
            let back = crate::i18n::gettext(app.locale, "Back");
            if ui
                .add_enabled_ui(!draft.creating, |ui| {
                    theme::pill_button(ui, &palette, &back, false)
                })
                .inner
                .clicked()
            {
                app.actions.push(Action::NewCommunityBack);
            }
        });
    });
}

fn group_picker(app: &mut App, ui: &mut egui::Ui, draft: &Draft, height: f32) {
    let palette = app.palette;
    let top = ui.cursor().top();
    let heading = crate::i18n::gettext(app.locale, "Add existing groups");
    header(app, ui, &heading, true);
    let groups = candidates(app);
    let note = if groups.is_empty() {
        crate::i18n::gettext(
            app.locale,
            "None of your groups can join. Only groups you are an admin of, and that are in no other community, can.",
        )
    } else {
        crate::i18n::gettext(
            app.locale,
            "Optional: groups you are an admin of, and that are in no other community, can join it.",
        )
    };
    theme::paragraph(ui, note, theme::regular(13.0), palette.secondary);
    ui.add_space(4.0);
    let max_height = (height - (ui.cursor().top() - top)).clamp(ROW_HEIGHT, 420.0);
    ui.add_enabled_ui(!draft.creating, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("new-community-groups")
            .max_height(max_height)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, groups.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for chat in &groups[range] {
                    group_row(app, ui, chat, draft.picked(&chat.id));
                }
            });
    });
}

/// One group with its check box. The row and the box both pick.
fn group_row(app: &mut App, ui: &mut egui::Ui, chat: &Chat, picked: bool) {
    let palette = app.palette;
    let name = app.chat_title(chat);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), picked, &name)
    });
    #[cfg(any(test, feature = "demo"))]
    ui.ctx()
        .data_mut(|data| data.insert_temp(group_row_id(&chat.id), rect));
    let mut toggled = false;
    if ui.is_rect_visible(rect) {
        if response.hovered() || picked {
            super::widgets::dialog_row_highlight(ui, rect, palette.surface_hover);
        }
        let check = Rect::from_center_size(
            pos2(rect.right() - 18.0, rect.center().y),
            egui::Vec2::splat(20.0),
        );
        toggled = super::widgets::round_check(
            ui,
            &palette,
            check,
            &chat.id,
            picked,
            ui.is_enabled(),
            &name,
        );
        let avatar = Rect::from_center_size(
            pos2(rect.left() + 23.0, rect.center().y),
            egui::Vec2::splat(38.0),
        );
        let picture = app.avatar(&chat.id);
        super::widgets::paint_avatar(ui, &palette, avatar, &name, &chat.id, picture.as_deref());
        let left = rect.left() + 50.0;
        let width = rect.width() - 90.0;
        let line = super::widgets::line(ui, &name, theme::medium(14.5), palette.text, width, 1);
        let members = chat.participants.len();
        if members > 0 {
            let count = crate::i18n::ngettext(
                app.locale,
                "{} member",
                "{} members",
                u32::try_from(members).unwrap_or(u32::MAX),
            )
            .replace("{}", &members.to_string());
            let count =
                super::widgets::line(ui, &count, theme::regular(12.5), palette.dim, width, 1);
            line.paint(ui, pos2(left, rect.top() + 8.0), palette.text);
            count.paint(ui, pos2(left, rect.top() + 29.0), palette.dim);
        } else {
            line.paint(
                ui,
                pos2(left, rect.center().y - line.size().y / 2.0),
                palette.text,
            );
        }
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        || toggled
    {
        app.actions
            .push(Action::ToggleCommunityGroup(chat.id.clone()));
    }
}
