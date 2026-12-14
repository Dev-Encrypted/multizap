//! Settings > Appearance > Customize: the theme editor. Controls on the
//! left, a preview of the draft on the right; the window itself is painted
//! with the draft while the page is on screen, so a narrow window, which
//! has no room for the preview, is the preview. The draft and its rules are
//! `crate::theme_editor`'s.

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Stroke, pos2, vec2};

use crate::app::App;
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::{Action, Dialog, Page};
use crate::theme::{self, Icon, Palette};
use crate::theme_editor::{
    COLORS, Check, ColorInfo, Edit, Editor, Group, Start, checks, hex, is_theme_file, parse_hex,
    startable,
};

use super::widgets;

/// The header over each column, as the wallpaper page has it.
const HEADER_HEIGHT: f32 = 52.0;
/// The narrowest the preview column gets beside the controls.
const MIN_PREVIEW_WIDTH: f32 = 260.0;
/// The least height of a colour's top line: its swatch, name, hex field and
/// marks. The words on what it paints follow under it.
const TOP_HEIGHT: f32 = 30.0;
/// The width of a colour's swatch, which opens the colour picker.
pub(super) const SWATCH_WIDTH: f32 = 32.0;
/// Its height.
pub(super) const SWATCH_HEIGHT: f32 = 26.0;
/// The least room a colour's name has beside its hex field; with less, the
/// field moves under the name.
const NAME_MIN_WIDTH: f32 = 120.0;
/// The width of a colour's hex field.
const HEX_WIDTH: f32 = 92.0;
/// The room kept at a row's end for its warning, and again for its way back
/// to the automatic colour: an icon button's width.
const MARK_WIDTH: f32 = 16.0 + theme::ICON_BUTTON_PAD;

/// The id of the draft's name field.
pub fn name_field_id() -> egui::Id {
    super::pane_id("theme-editor-name")
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    super::banner(app, ui);
    let palette = app.palette;
    let locale = app.locale;
    let narrow = super::narrow(ui.ctx());
    let busy = app.theme_files.busy();
    let look = app.wallpaper();
    let body_height = ui.available_height().max(0.0);
    // The theme files the draft may start from, by name.
    let starts: Vec<String> = app
        .custom_themes
        .picker_themes()
        .filter(|theme| startable(theme))
        .map(|theme| theme.filename.clone())
        .collect();
    let deletable = app
        .theme_editor
        .as_ref()
        .and_then(|editor| editor.draft.origin.as_deref())
        .is_some_and(|origin| {
            is_theme_file(origin) && app.custom_themes.find(origin).is_some_and(startable)
        });
    let Some(editor) = app.theme_editor.as_mut() else {
        return;
    };
    let painted = editor.draft.palette();
    let mut view = View {
        palette,
        locale,
        checks: checks(&painted),
        painted,
        busy,
        deletable,
        actions: Vec::new(),
    };
    ui.with_layout(
        Layout::left_to_right(Align::Min).with_main_align(Align::Min),
        |ui| {
            let total_width = ui.available_width();
            let left_width = if narrow {
                total_width
            } else {
                (total_width * 0.5)
                    .clamp(340.0, 560.0)
                    .min((total_width - MIN_PREVIEW_WIDTH).max(0.0))
            };
            ui.allocate_ui_with_layout(
                vec2(left_width, body_height),
                Layout::top_down(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header =
                        Rect::from_min_size(section.left_top(), vec2(left_width, HEADER_HEIGHT));
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.scope_builder(
                        egui::UiBuilder::new().max_rect(header).layout(
                            Layout::left_to_right(Align::Center).with_main_align(Align::Min),
                        ),
                        |ui| {
                            ui.add_space(24.0);
                            if theme::icon_button(
                                ui,
                                Icon::ArrowLeft,
                                20.0,
                                palette.secondary,
                                palette.text,
                                gettext(locale, "Back to settings").as_ref(),
                            )
                            .clicked()
                            {
                                view.actions.push(Action::Open(Page::Settings));
                            }
                            theme::text(
                                ui,
                                gettext(locale, "Customize theme"),
                                theme::bold(18.0),
                                palette.text,
                            );
                        },
                    );
                    let body = Rect::from_min_max(
                        pos2(section.left(), header.bottom()),
                        pos2(section.left() + left_width, section.top() + body_height),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(body)
                            .layout(Layout::top_down(Align::Min)),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt(super::pane_id("theme-editor"))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    Frame::new().inner_margin(Margin::symmetric(20, 16)).show(
                                        ui,
                                        |ui| {
                                            ui.set_width((left_width - 40.0).max(0.0));
                                            view.controls(ui, editor, &starts);
                                        },
                                    );
                                });
                        },
                    );
                },
            );
            if narrow {
                return;
            }
            let divider_x = ui.cursor().left();
            let divider_top = ui.cursor().top();
            let preview_width = (total_width - left_width).max(0.0);
            ui.allocate_ui_with_layout(
                vec2(preview_width, body_height),
                Layout::top_down(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header =
                        Rect::from_min_size(section.left_top(), vec2(preview_width, HEADER_HEIGHT));
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.painter().text(
                        header.center(),
                        egui::Align2::CENTER_CENTER,
                        gettext(locale, "Preview"),
                        theme::bold(18.0),
                        palette.text,
                    );
                    let area = Rect::from_min_size(
                        header.left_bottom(),
                        vec2(preview_width, (body_height - HEADER_HEIGHT).max(0.0)),
                    );
                    crate::wallpaper::paint_rect(ui, area, &look);
                    preview(ui, area, &view.painted, locale);
                },
            );
            ui.painter().line_segment(
                [
                    pos2(divider_x, divider_top),
                    pos2(divider_x, divider_top + body_height),
                ],
                Stroke::new(1.0, palette.outline),
            );
        },
    );
    app.actions.extend(view.actions);
}

/// What the page's parts share while it is drawn.
struct View {
    /// The window's palette, the draft's own while the page is on screen.
    palette: Palette,
    locale: Locale,
    /// What the draft paints.
    painted: Palette,
    /// Its contrast, pair by pair.
    checks: Vec<Check>,
    /// Whether a save or removal is running.
    busy: bool,
    /// Whether the draft came from a theme file the editor may delete.
    deletable: bool,
    /// What the page asks of the app, applied after the frame.
    actions: Vec<Action>,
}

impl View {
    /// The column of controls: the draft's name, base and start, the page's
    /// buttons, a word on contrast, then every colour by group.
    fn controls(&mut self, ui: &mut egui::Ui, editor: &mut Editor, starts: &[String]) {
        let (palette, locale) = (self.palette, self.locale);
        ui.spacing_mut().item_spacing.y = 8.0;
        if editor.changed() {
            ui.horizontal(|ui| {
                theme::icon(ui, Icon::Info, 16.0, palette.secondary);
                theme::text(
                    ui,
                    gettext(locale, "Unsaved changes"),
                    theme::medium(13.5),
                    palette.secondary,
                );
            });
        }

        heading(ui, &palette, &gettext(locale, "Name"));
        let name_error = editor.draft.filename().err();
        let field = Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(
                1.0,
                if name_error.is_some() {
                    palette.danger
                } else {
                    palette.outline
                },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS))
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                // As the hex fields: the margin is the padding.
                ui.spacing_mut().interact_size.y = 0.0;
                ui.add(
                    egui::TextEdit::singleline(&mut editor.draft.name)
                        .id(name_field_id())
                        .font(theme::regular(14.0))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .desired_width(f32::INFINITY),
                )
            });
        field.inner.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::TextInput, true, gettext(locale, "Name"))
        });
        theme::focus_outline(
            ui,
            name_field_id(),
            field.response.rect,
            f32::from(theme::RADIUS),
        );
        if let Some(error) = name_error {
            widgets::rich_text(
                ui,
                &error.message(locale),
                theme::regular(12.5),
                palette.danger,
            );
        }

        ui.add_space(4.0);
        heading(ui, &palette, &gettext(locale, "Base"));
        ui.horizontal(|ui| {
            for (base, word) in [
                (fastframe_theme::Base::Dark, gettext(locale, "Dark")),
                (fastframe_theme::Base::Light, gettext(locale, "Light")),
            ] {
                let chosen = editor.draft.base == base;
                if theme::soft_button(ui, &palette, None, &word, chosen).clicked() && !chosen {
                    self.actions.push(Action::EditTheme(Edit::Base(base)));
                }
            }
        });

        ui.add_space(4.0);
        heading(ui, &palette, &gettext(locale, "Start from"));
        let response = egui::ComboBox::from_id_salt(super::pane_id("theme-editor-start"))
            .selected_text(gettext(locale, "Choose a theme"))
            .width(240.0_f32.min(ui.available_width()))
            .height(320.0)
            .show_ui(ui, |ui| {
                for (start, word) in [
                    (Start::Dark, gettext(locale, "MultiZap dark")),
                    (Start::Light, gettext(locale, "MultiZap light")),
                ] {
                    if ui.selectable_label(false, word.as_ref()).clicked() {
                        self.actions.push(Action::EditTheme(Edit::StartFrom(start)));
                    }
                }
                if !starts.is_empty() {
                    ui.separator();
                }
                for filename in starts {
                    if ui
                        .selectable_label(false, fastframe_theme::display_name(filename))
                        .clicked()
                    {
                        self.actions
                            .push(Action::EditTheme(Edit::StartFrom(Start::Theme(
                                filename.clone(),
                            ))));
                    }
                }
            });
        theme::reveal_focus(&response.response);

        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let save = ui
                .add_enabled_ui(!self.busy && name_error.is_none(), |ui| {
                    theme::pill_button(ui, &palette, &gettext(locale, "Save"), true)
                })
                .inner;
            if save.clicked() {
                self.actions.push(Action::SaveTheme { replace: None });
            }
            if theme::pill_button(ui, &palette, &gettext(locale, "Discard"), false).clicked() {
                self.actions.push(Action::DiscardThemeDraft);
            }
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Copy),
                &gettext(locale, "Copy JSON"),
                false,
            )
            .clicked()
            {
                self.actions.push(Action::CopyThemeJson);
            }
            if self.deletable
                && let Some(origin) = editor.draft.origin.clone()
                && ui
                    .add_enabled_ui(!self.busy, |ui| {
                        theme::soft_button(
                            ui,
                            &palette,
                            Some(Icon::Trash),
                            &gettext(locale, "Delete theme…"),
                            false,
                        )
                    })
                    .inner
                    .clicked()
            {
                self.actions
                    .push(Action::ShowDialog(Dialog::ConfirmDeleteTheme(origin)));
            }
        });

        let failing = self.checks.iter().filter(|check| !check.passes()).count();
        if failing > 0 {
            ui.add_space(8.0);
            Frame::new()
                .fill(palette.surface)
                .corner_radius(CornerRadius::same(theme::RADIUS))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        theme::icon(ui, Icon::CircleAlert, 16.0, palette.warning);
                        theme::paragraph(
                            ui,
                            ngettext(
                                locale,
                                "One pair of colours is hard to read. The marked rows say which.",
                                "{count} pairs of colours are hard to read. The marked rows say \
                                 which.",
                                failing as u32,
                            )
                            .replace("{count}", &failing.to_string()),
                            theme::regular(13.0),
                            palette.text,
                        );
                    });
                });
        }

        for group in Group::ALL {
            ui.add_space(10.0);
            theme::text(ui, group.label(locale), theme::bold(16.0), palette.text);
            for color in COLORS.iter().filter(|color| color.group == group) {
                self.color_row(ui, editor, color);
            }
        }
    }

    /// One colour: its swatch, which opens the colour picker; its name and
    /// what it paints; its hex field; and, where they apply, its contrast
    /// warning and the way back to the automatic colour.
    fn color_row(&mut self, ui: &mut egui::Ui, editor: &mut Editor, color: &ColorInfo) {
        let (palette, locale) = (self.palette, self.locale);
        let value = self.painted.get(color.name).unwrap_or_default();
        let given = editor.draft.given.contains_key(color.name);
        let name = color.label(locale);
        let failing: Vec<String> = self
            .checks
            .iter()
            .filter(|check| !check.passes() && check.involves(color.name))
            .map(|check| contrast_note(locale, check))
            .collect();
        let mut note = color.description(locale).into_owned();
        if color.derived && !given {
            note = gettext(locale, "Automatic. {description}").replace("{description}", &note);
        }
        ui.push_id(color.name, |ui| {
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            // The name has what the swatch, the hex field and the two marks
            // leave beside it, on two lines at most; in a narrow column the
            // field goes under it instead.
            let beside = width - SWATCH_WIDTH - 2.0 * MARK_WIDTH - 3.0 * gap;
            let stacked = beside - HEX_WIDTH - gap < NAME_MIN_WIDTH;
            let name_width = if stacked {
                beside
            } else {
                beside - HEX_WIDTH - gap
            }
            .max(48.0);
            let title = widgets::line(ui, &name, theme::medium(14.0), palette.text, name_width, 2);
            let height = (title.size().y + 8.0).max(TOP_HEIGHT);
            ui.allocate_ui_with_layout(
                vec2(width, height),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let mut picked = value;
                    let alpha = if color.alpha {
                        egui::color_picker::Alpha::OnlyBlend
                    } else {
                        egui::color_picker::Alpha::Opaque
                    };
                    let swatch = color_swatch(ui, &mut picked, alpha, &name);
                    if swatch.changed() && picked != value {
                        self.actions
                            .push(Action::EditTheme(Edit::Color(color.name, picked)));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // From the row's end: the warning, the way back to
                        // the automatic colour, the hex field, the name.
                        mark(ui, height, |ui| {
                            if !failing.is_empty() {
                                theme::icon(ui, Icon::CircleAlert, 16.0, palette.warning)
                                    .on_hover_text(failing.join("\n"));
                            }
                        });
                        mark(ui, height, |ui| {
                            if color.derived
                                && given
                                && theme::icon_button(
                                    ui,
                                    Icon::RotateLeft,
                                    16.0,
                                    palette.secondary,
                                    palette.text,
                                    &gettext(locale, "Use the automatic colour"),
                                )
                                .clicked()
                            {
                                self.actions
                                    .push(Action::EditTheme(Edit::Automatic(color.name)));
                            }
                        });
                        // A cell of its own, so the field keeps one line's
                        // height in a taller row.
                        if !stacked {
                            ui.allocate_ui_with_layout(
                                vec2(HEX_WIDTH, height),
                                Layout::left_to_right(Align::Center),
                                |ui| self.hex_field(ui, editor, color, value),
                            );
                        }
                        let (rect, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), height),
                            egui::Sense::hover(),
                        );
                        title.paint(
                            ui,
                            pos2(rect.left(), rect.center().y - title.size().y / 2.0),
                            palette.text,
                        );
                    });
                },
            );
            let indent = SWATCH_WIDTH + gap;
            if stacked {
                ui.allocate_ui_with_layout(
                    vec2(width, TOP_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        // With the item spacing after it, under the name.
                        ui.add_space(SWATCH_WIDTH);
                        ui.allocate_ui_with_layout(
                            vec2(HEX_WIDTH, TOP_HEIGHT),
                            Layout::left_to_right(Align::Center),
                            |ui| self.hex_field(ui, editor, color, value),
                        );
                    },
                );
            }
            // What the colour paints, whole, under its name and across the
            // row.
            let words = widgets::paragraph(
                ui,
                &note,
                theme::regular(12.0),
                palette.secondary,
                (width - indent).max(48.0),
                Align::Min,
            );
            let (rect, _) =
                ui.allocate_exact_size(vec2(width, words.size().y), egui::Sense::hover());
            words.paint(
                ui,
                pos2(rect.left() + indent, rect.top()),
                palette.secondary,
            );
            ui.add_space(6.0);
        });
    }

    /// A colour's hex field. What is typed stays in the editor's fields while
    /// it does not show the colour's own value: once it reads as a colour,
    /// the draft takes it, and a value that does not is marked and left out.
    fn hex_field(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut Editor,
        color: &ColorInfo,
        value: egui::Color32,
    ) {
        let (palette, locale) = (self.palette, self.locale);
        let id = super::pane_id(("theme-editor-hex", color.name));
        let typed = editor.fields.get(color.name);
        let invalid = typed.is_some_and(|text| parse_hex(color, text).is_none());
        let mut text = typed.cloned().unwrap_or_else(|| hex(value));
        let field = Frame::new()
            .fill(palette.surface)
            .stroke(Stroke::new(
                1.0,
                if invalid {
                    palette.danger
                } else {
                    palette.outline
                },
            ))
            .corner_radius(CornerRadius::same(theme::RADIUS_SMALL))
            .inner_margin(Margin::symmetric(6, 4))
            .show(ui, |ui| {
                // The frame's margin is the field's padding: no floor from
                // the style's control height on top of it.
                ui.spacing_mut().interact_size.y = 0.0;
                ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .id(id)
                        .font(egui::FontId::monospace(12.5))
                        .text_color(palette.text)
                        .frame(Frame::NONE)
                        .char_limit(9)
                        .desired_width(HEX_WIDTH - 14.0),
                )
            });
        let response = field.inner;
        let label = gettext(locale, "{colour} in hex").replace("{colour}", &color.label(locale));
        response.widget_info(|| egui::WidgetInfo::text_edit(true, "", text.as_str(), &label));
        if invalid {
            let hint = if color.alpha {
                gettext(locale, "Use #RRGGBB, or #RRGGBBAA to see through.")
            } else {
                gettext(locale, "Use #RRGGBB.")
            };
            field.response.on_hover_text(hint);
        }
        theme::focus_outline(ui, id, response.rect, f32::from(theme::RADIUS_SMALL));
        if response.changed() {
            if let Some(typed) = parse_hex(color, &text)
                && typed != value
            {
                self.actions
                    .push(Action::EditTheme(Edit::Color(color.name, typed)));
            }
            editor.fields.insert(color.name, text);
        } else if response.lost_focus()
            && editor
                .fields
                .get(color.name)
                .is_some_and(|text| parse_hex(color, text).is_some())
        {
            // Typed and taken: the field shows the colour's own value again.
            editor.fields.remove(color.name);
        }
    }
}

/// The swatch that shows `value` and opens egui's colour picker on it,
/// named `label`: the editor's colour rows have it, and so do Settings'
/// quick colours and the wallpaper's own colours. Its size alone: a hex
/// field beside it keeps the height of its one line.
pub(super) fn color_swatch(
    ui: &mut egui::Ui,
    value: &mut egui::Color32,
    alpha: egui::color_picker::Alpha,
    label: &str,
) -> egui::Response {
    let swatch = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size = vec2(SWATCH_WIDTH, SWATCH_HEIGHT);
            egui::color_picker::color_edit_button_srgba(ui, value, alpha)
        })
        .inner
        .on_hover_text(label);
    swatch.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    swatch
}

/// One of the fixed cells at a row's end, `MARK_WIDTH` wide whether or not
/// it holds anything, so the hex fields line up.
fn mark(ui: &mut egui::Ui, height: f32, contents: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(MARK_WIDTH, height), egui::Sense::hover());
    // A child of the cell, which the row has already made room for.
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center).with_main_align(Align::Center)),
    );
    contents(&mut cell);
}

/// A small heading over a control.
fn heading(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    theme::text(ui, text, theme::medium(14.0), palette.text);
}

/// What a failed contrast check says: the two colours, the contrast they
/// have and the least they need.
fn contrast_note(locale: Locale, check: &Check) -> String {
    let name = |name: &str| {
        crate::theme_editor::info(name)
            .map(|color| color.label(locale).into_owned())
            .unwrap_or_default()
    };
    gettext(
        locale,
        "{colour} on {background}: {ratio}:1, needs {minimum}:1",
    )
    .replace("{colour}", &name(check.color))
    .replace("{background}", &name(check.on))
    .replace("{ratio}", &format!("{:.1}", check.ratio))
    .replace("{minimum}", &format!("{:.1}", check.minimum))
}

/// The draft at work over the wallpaper: a chat list row, a message
/// received with a link, one sent and read, a main button and a danger
/// action, each in the draft's colours.
fn preview(ui: &egui::Ui, area: Rect, painted: &Palette, locale: Locale) {
    let painter = ui.painter().with_clip_rect(area);
    let width = (area.width() - 48.0).clamp(0.0, 420.0);
    let left = area.center().x - width / 2.0;
    let mut top = area.top() + 28.0;
    let radius = CornerRadius::same(theme::RADIUS);
    let text = |text: &str, font: egui::FontId, color: egui::Color32, wrap: f32| {
        painter.layout(text.to_owned(), font, color, wrap.max(1.0))
    };

    // The chat list: one chat, open and with unread messages.
    let list = Rect::from_min_size(pos2(left, top), vec2(width, 88.0));
    painter.rect_filled(list, radius, painted.panel);
    painter.rect_stroke(
        list,
        radius,
        Stroke::new(1.0, painted.outline),
        egui::StrokeKind::Inside,
    );
    let row = list.shrink(8.0);
    painter.rect_filled(
        row,
        CornerRadius::same(theme::RADIUS_SMALL),
        painted.surface_active,
    );
    let avatar = pos2(row.left() + 28.0, row.center().y);
    painter.circle_filled(avatar, 20.0, painted.avatar(250.0));
    painter.text(
        avatar,
        egui::Align2::CENTER_CENTER,
        "A",
        theme::semibold(16.0),
        egui::Color32::WHITE,
    );
    let words_left = row.left() + 58.0;
    let words_width = row.right() - words_left - 48.0;
    let name = text("Ana", theme::semibold(14.5), painted.text, words_width);
    painter.galley(pos2(words_left, row.top() + 12.0), name, painted.text);
    let line = text(
        &gettext(locale, "See you at seven?"),
        theme::regular(13.0),
        painted.secondary,
        words_width,
    );
    painter.galley(pos2(words_left, row.top() + 36.0), line, painted.secondary);
    painter.text(
        pos2(row.right() - 10.0, row.top() + 14.0),
        egui::Align2::RIGHT_TOP,
        "18:04",
        theme::regular(12.0),
        painted.dim,
    );
    let badge = pos2(row.right() - 20.0, row.top() + 46.0);
    painter.circle_filled(badge, 10.0, painted.accent);
    painter.text(
        badge,
        egui::Align2::CENTER_CENTER,
        "2",
        theme::semibold(12.0),
        painted.on_accent,
    );
    top = list.bottom() + 24.0;

    // A message received, with a link.
    let theirs = painted.on_bubble(false);
    let bubble_width = (width * 0.8).max(1.0);
    let body = text(
        &gettext(locale, "Have you seen the new theme?"),
        theme::regular(14.0),
        theirs.text,
        bubble_width - 24.0,
    );
    let link = text(
        "dev-encrypted.github.io/multizap",
        theme::regular(14.0),
        theirs.link,
        bubble_width - 24.0,
    );
    let height = body.size().y + link.size().y + 40.0;
    let bubble = Rect::from_min_size(pos2(left, top), vec2(bubble_width, height));
    painter.add(painted.bubble_shadow().as_shape(bubble, radius));
    painter.rect_filled(bubble, radius, painted.bubble_in);
    let mut y = bubble.top() + 8.0;
    let body_height = body.size().y;
    painter.galley(pos2(bubble.left() + 12.0, y), body, theirs.text);
    y += body_height + 2.0;
    let link_rect = Rect::from_min_size(pos2(bubble.left() + 12.0, y), link.size());
    painter.galley(link_rect.min, link, theirs.link);
    painter.hline(
        link_rect.x_range(),
        link_rect.bottom(),
        Stroke::new(1.0, theirs.link),
    );
    painter.text(
        pos2(bubble.right() - 10.0, bubble.bottom() - 6.0),
        egui::Align2::RIGHT_BOTTOM,
        "18:05",
        theme::regular(11.5),
        theirs.secondary,
    );
    top = bubble.bottom() + 12.0;

    // A message sent, and read.
    let ours = painted.on_bubble(true);
    let body = text(
        &gettext(locale, "It looks great."),
        theme::regular(14.0),
        ours.text,
        bubble_width - 24.0,
    );
    let height = body.size().y + 32.0;
    let bubble_width = (body.size().x + 96.0).min(bubble_width);
    let bubble = Rect::from_min_size(
        pos2(left + width - bubble_width, top),
        vec2(bubble_width, height),
    );
    painter.add(painted.bubble_shadow().as_shape(bubble, radius));
    painter.rect_filled(bubble, radius, painted.bubble_out);
    painter.galley(
        pos2(bubble.left() + 12.0, bubble.top() + 8.0),
        body,
        ours.text,
    );
    let ticks = Rect::from_min_size(
        pos2(bubble.right() - 26.0, bubble.bottom() - 22.0),
        vec2(16.0, 16.0),
    );
    theme::paint_icon(ui, Icon::CheckCheck, ticks, 16.0, ours.read);
    painter.text(
        pos2(ticks.left() - 4.0, bubble.bottom() - 6.0),
        egui::Align2::RIGHT_BOTTOM,
        "18:06",
        theme::regular(11.5),
        ours.secondary,
    );
    top = bubble.bottom() + 24.0;

    // A panel with a main button and an action that deletes.
    let card = Rect::from_min_size(pos2(left, top), vec2(width, 64.0));
    painter.rect_filled(card, radius, painted.panel);
    painter.rect_stroke(
        card,
        radius,
        Stroke::new(1.0, painted.outline),
        egui::StrokeKind::Inside,
    );
    let label = text(
        &gettext(locale, "Save"),
        theme::semibold(14.0),
        painted.on_accent,
        width,
    );
    let button = Rect::from_min_size(
        pos2(card.left() + 14.0, card.center().y - 17.0),
        vec2(label.size().x + 36.0, 34.0),
    );
    painter.rect_filled(button, CornerRadius::same(17), painted.accent);
    painter.galley(
        button.center() - label.size() / 2.0,
        label,
        painted.on_accent,
    );
    painter.text(
        pos2(button.right() + 20.0, card.center().y),
        egui::Align2::LEFT_CENTER,
        gettext(locale, "Delete chat"),
        theme::medium(14.0),
        painted.danger,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_notes_name_both_colours_and_both_ratios() {
        let check = Check {
            color: "text",
            on: "panel",
            minimum: 4.5,
            ratio: 2.04,
        };
        assert_eq!(
            contrast_note(Locale::English, &check),
            "Text on Panels: 2.0:1, needs 4.5:1"
        );
    }
}
