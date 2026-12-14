//! The settings page.

use std::borrow::Cow;

use egui::{Align, CornerRadius, Frame, Layout, Margin, Rect, Sense, Stroke, Vec2, pos2, vec2};

use crate::app::App;
use crate::i18n::Locale;
use crate::model::{Action, Dialog, Page};
use crate::privacy::{PrivacyChoice, PrivacyKind};
use crate::settings::{
    Gradient, GradientDirection, QuickColor, Rgb, Settings, ThemeChoice, WallpaperColor,
};
use crate::theme::{self, Icon, Palette};
use crate::wallpaper;

use super::widgets;

/// The settings search field, which Ctrl+F focuses on this page.
pub const SEARCH_ID: &str = "settings-search";

/// A settings string with its English source, so the search finds a
/// translated setting by either wording.
#[derive(Clone, Debug, Default)]
struct Text {
    shown: Cow<'static, str>,
    source: Cow<'static, str>,
}

impl From<&'static str> for Text {
    fn from(text: &'static str) -> Self {
        Self {
            shown: text.into(),
            source: text.into(),
        }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self {
            source: text.clone().into(),
            shown: text.into(),
        }
    }
}

/// Translates a settings string and keeps its English source for the search.
fn translated(locale: Locale, source: &'static str) -> Text {
    Text {
        shown: crate::i18n::gettext(locale, source),
        source: source.into(),
    }
}

/// The words a settings row is found by: its title and description, and for
/// rows that draw themselves, the labels of what they contain.
#[derive(Debug, Default)]
struct Row {
    title: Text,
    description: Text,
    keywords: Vec<Text>,
}

/// The settings search, folded like chat search so case and accents do not
/// matter.
struct Filter {
    needle: String,
}

impl Filter {
    fn new(query: &str) -> Self {
        Self {
            needle: crate::util::search_key(query.trim()),
        }
    }

    fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    fn finds(&self, text: &Text) -> bool {
        crate::util::search_key(&text.shown).contains(&self.needle)
            || crate::util::search_key(&text.source).contains(&self.needle)
    }

    /// Whether a row shows. A match on the section title keeps the whole
    /// section, as a match on the row keeps the row.
    fn shows(&self, section: &Text, row: &Row) -> bool {
        self.is_empty()
            || self.finds(section)
            || self.finds(&row.title)
            || self.finds(&row.description)
            || row.keywords.iter().any(|keyword| self.finds(keyword))
    }
}

type Draw = Box<dyn FnOnce(&mut egui::Ui, &mut App)>;

enum Control {
    /// The control beside a titled row.
    Row(Draw),
    /// A control too wide to stand beside its title: it goes under the
    /// title and description, across the row.
    Wide(Draw),
    /// A switch bound to a setting.
    Toggle(fn(&mut Settings) -> &mut bool),
    /// A switch bound to the active WhatsApp account.
    AccountToggle(fn(&mut crate::settings::AccountSettings) -> &mut bool),
    /// Something that lays itself out, like the account card.
    Block(Draw),
}

/// A titled card of settings, drawn only when the search leaves a row in it.
struct Section {
    title: Text,
    entries: Vec<(Row, Control)>,
}

impl Section {
    fn new(title: Text) -> Self {
        Self {
            title,
            entries: Vec::new(),
        }
    }

    fn row(
        &mut self,
        title: impl Into<Text>,
        description: impl Into<Text>,
        control: impl FnOnce(&mut egui::Ui, &mut App) + 'static,
    ) {
        let row = Row {
            title: title.into(),
            description: description.into(),
            keywords: Vec::new(),
        };
        self.entries.push((row, Control::Row(Box::new(control))));
    }

    fn wide(
        &mut self,
        title: impl Into<Text>,
        description: impl Into<Text>,
        control: impl FnOnce(&mut egui::Ui, &mut App) + 'static,
    ) {
        let row = Row {
            title: title.into(),
            description: description.into(),
            keywords: Vec::new(),
        };
        self.entries.push((row, Control::Wide(Box::new(control))));
    }

    fn toggle(
        &mut self,
        title: impl Into<Text>,
        description: impl Into<Text>,
        field: fn(&mut Settings) -> &mut bool,
    ) {
        let row = Row {
            title: title.into(),
            description: description.into(),
            keywords: Vec::new(),
        };
        self.entries.push((row, Control::Toggle(field)));
    }

    fn account_toggle(
        &mut self,
        title: impl Into<Text>,
        description: impl Into<Text>,
        field: fn(&mut crate::settings::AccountSettings) -> &mut bool,
    ) {
        let row = Row {
            title: title.into(),
            description: description.into(),
            keywords: Vec::new(),
        };
        self.entries.push((row, Control::AccountToggle(field)));
    }

    fn block(&mut self, keywords: Vec<Text>, draw: impl FnOnce(&mut egui::Ui, &mut App) + 'static) {
        let row = Row {
            keywords,
            ..Row::default()
        };
        self.entries.push((row, Control::Block(Box::new(draw))));
    }

    /// The rows the search leaves, in order.
    fn visible(self, filter: &Filter) -> (Text, Vec<(Row, Control)>) {
        let entries = self
            .entries
            .into_iter()
            .filter(|(row, _)| filter.shows(&self.title, row))
            .collect();
        (self.title, entries)
    }

    /// Draws the section, returning whether anything in it matched.
    fn show(self, ui: &mut egui::Ui, app: &mut App, filter: &Filter) -> bool {
        let (title, entries) = self.visible(filter);
        if entries.is_empty() {
            return false;
        }
        let palette = app.palette;
        section(ui, &palette, &title.shown, |ui| {
            for (row, control) in entries {
                match control {
                    Control::Row(control) => widgets::setting_row(
                        ui,
                        &palette,
                        &row.title.shown,
                        &row.description.shown,
                        |ui| control(ui, app),
                    ),
                    Control::Wide(control) => widgets::setting_row_needing(
                        ui,
                        &palette,
                        &row.title.shown,
                        &row.description.shown,
                        f32::INFINITY,
                        |ui| control(ui, app),
                    ),
                    Control::Toggle(field) => {
                        toggle(ui, app, &row.title.shown, &row.description.shown, field);
                    }
                    Control::AccountToggle(field) => {
                        account_toggle(ui, app, &row.title.shown, &row.description.shown, field);
                    }
                    Control::Block(draw) => draw(ui, app),
                }
            }
        });
        true
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let title = crate::i18n::gettext(locale, "Settings");
    let back = crate::i18n::gettext(locale, "Back (Esc)");
    let mut index: IndexState = ui
        .ctx()
        .data(|data| data.get_temp(index_id()))
        .unwrap_or_default();
    // Scrolling by hand lets the section picked last go.
    if ui.input(|input| input.smooth_scroll_delta != egui::Vec2::ZERO) {
        index.picked = None;
    }
    let jump = index.jump.take();
    let mut drawn: Vec<(String, f32)> = Vec::new();
    let heading = Heading {
        salt: "settings",
        title: &title,
        back_label: &back,
        back: Page::Chats,
    };
    let aside = column_beside(app, ui, heading, INDEX_WIDTH + INDEX_GAP, |ui, app| {
        let palette = app.palette;
        search(app, ui);
        ui.add_space(6.0);
        let filter = Filter::new(&app.settings_search);
        for section in sections(app) {
            let name = section.title.shown.to_string();
            let top = ui.cursor().min.y;
            if section.show(ui, app, &filter) {
                if jump.as_deref() == Some(name.as_str()) {
                    ui.scroll_to_rect(
                        Rect::from_min_size(pos2(ui.min_rect().left(), top), vec2(1.0, 1.0)),
                        Some(Align::TOP),
                    );
                }
                drawn.push((name, top));
            }
        }
        if drawn.is_empty() {
            ui.add_space(24.0);
            theme::paragraph(
                ui,
                crate::i18n::gettext(locale, "No settings match “{query}”.")
                    .replace("{query}", app.settings_search.trim()),
                theme::regular(14.0),
                palette.secondary,
            );
        }
    });
    if let Some(aside) = aside {
        section_index(ui, app, &aside, &drawn, &mut index);
    }
    ui.ctx()
        .data_mut(|data| data.insert_temp(index_id(), index));
}

/// Room the section index takes left of the settings column, and the gap
/// between the two.
const INDEX_WIDTH: f32 = 168.0;
const INDEX_GAP: f32 = 28.0;
/// Height of a section's entry in the index, and the least it shrinks to in
/// a short window before the index gives way.
const INDEX_ROW: f32 = 32.0;
const INDEX_ROW_MIN: f32 = 24.0;
/// How far below the top of the view a section's title may stand and still
/// count as the section being read.
const INDEX_READING: f32 = 24.0;

/// What the section index keeps between frames: the section asked for and
/// not scrolled to yet, and the one picked last, which stays lit while the
/// page is scrolled to its end, where a short last section cannot reach
/// the top.
#[derive(Clone, Default)]
struct IndexState {
    jump: Option<String>,
    picked: Option<String>,
}

fn index_id() -> egui::Id {
    super::pane_id("settings-index")
}

/// The sections left of the settings in a wide page: each title, the one
/// being read lit with the accent's bar, and a click scrolls to it. Not
/// drawn for a single section, or where the page is too short for all.
fn section_index(
    ui: &mut egui::Ui,
    app: &App,
    aside: &Aside,
    drawn: &[(String, f32)],
    index: &mut IndexState,
) {
    if drawn.len() < 2 {
        return;
    }
    let row = (aside.rect.height() / drawn.len() as f32).min(INDEX_ROW);
    if row < INDEX_ROW_MIN {
        return;
    }
    let palette = app.palette;
    let viewport = aside.viewport;
    let reading = drawn
        .iter()
        .rposition(|(_, top)| *top <= viewport.top() + INDEX_READING)
        .unwrap_or(0);
    let picked = index
        .picked
        .as_deref()
        .and_then(|picked| drawn.iter().position(|(name, _)| name == picked))
        .filter(|&at| aside.at_end && viewport.y_range().contains(drawn[at].1));
    let lit = picked.unwrap_or(reading);
    let painter = ui.painter_at(aside.rect);
    for (at, (name, _)) in drawn.iter().enumerate() {
        let rect = Rect::from_min_size(
            pos2(aside.rect.left(), aside.rect.top() + at as f32 * row),
            vec2(aside.rect.width(), row),
        );
        let response = ui.interact(rect, index_id().with(at), Sense::click());
        let selected = at == lit;
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
        if response.hovered() {
            painter.rect_filled(
                rect,
                CornerRadius::same(theme::RADIUS_SMALL),
                palette.surface_hover,
            );
        }
        if selected {
            painter.rect_filled(
                Rect::from_center_size(
                    pos2(rect.left() + 1.5, rect.center().y),
                    vec2(3.0, (row - 14.0).max(10.0)),
                ),
                CornerRadius::same(2),
                palette.accent,
            );
        }
        let (font, color) = if selected {
            (theme::semibold(14.0), palette.text)
        } else {
            (theme::regular(14.0), palette.secondary)
        };
        let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), font, color);
        job.wrap = egui::text::TextWrapping {
            max_width: rect.width() - 22.0,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('\u{2026}'),
        };
        let galley = crate::bidi::layout_job(ui, job);
        painter.galley(
            pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
        theme::reveal_focus(&response);
        if response.clicked() {
            index.jump = Some(name.clone());
            index.picked = Some(name.clone());
            ui.ctx().request_repaint();
        }
    }
}

/// A page in the settings column: Back to `back` and the title, then
/// `body`, scrolling in a column of readable width in the middle of the
/// pane. `salt` keeps each page's scrolling its own.
pub(super) fn column(
    app: &mut App,
    ui: &mut egui::Ui,
    salt: &str,
    title: &str,
    back_label: &str,
    back: Page,
    body: impl FnOnce(&mut egui::Ui, &mut App),
) {
    let heading = Heading {
        salt,
        title,
        back_label,
        back,
    };
    column_beside(app, ui, heading, 0.0, body);
}

/// A settings page's heading: Back to `back` and the title. `salt` keeps
/// each page's scrolling its own.
struct Heading<'a> {
    salt: &'a str,
    title: &'a str,
    back_label: &'a str,
    back: Page,
}

/// Where [`column_beside`] left room for something of the page's own left of
/// the column, and what the page's scrolling shows.
struct Aside {
    /// The room left of the column, from where the page's body starts.
    rect: Rect,
    /// The part of the page in view.
    viewport: Rect,
    /// Whether the page is scrolled as far down as it goes.
    at_end: bool,
}

/// [`column`], keeping `aside` points left of the column, which the column
/// and the room beside it share the middle of the page with, when the page
/// is wide enough for both at the column's full width. Returns that room.
fn column_beside(
    app: &mut App,
    ui: &mut egui::Ui,
    heading: Heading<'_>,
    aside: f32,
    body: impl FnOnce(&mut egui::Ui, &mut App),
) -> Option<Aside> {
    let Heading {
        salt,
        title,
        back_label,
        back,
    } = heading;
    super::banner(app, ui);
    let palette = app.palette;
    // The caption buttons MultiZap draws, beside the column's title row when
    // it reaches the top-right corner, or above it when the window is narrow.
    // Measured where the row stands unscrolled, so scrolling moves it away.
    let page = ui.max_rect();
    let aside = if aside > 0.0 && page.width() - 2.0 * SIDE_MARGIN >= COLUMN_WIDTH + aside {
        aside
    } else {
        0.0
    };
    let column_width = (page.width() - 2.0 * SIDE_MARGIN - aside).clamp(0.0, COLUMN_WIDTH);
    let room = super::caption_room(
        ui.ctx(),
        Rect::from_min_size(
            pos2(
                page.center().x - (column_width - aside) / 2.0,
                page.top() + TOP_MARGIN,
            ),
            vec2(column_width, 32.0),
        ),
        TITLE_MIN_CONTENT,
    );
    let output = egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Where the page's top stands, moved up by its scrolling.
            let page_top = ui.cursor().min.y;
            // The column keeps a readable width and sits in the middle of a
            // wide window instead of leaving the space on its right empty.
            let full = ui.available_width();
            let width = (full - 2.0 * SIDE_MARGIN - aside).clamp(0.0, COLUMN_WIDTH);
            let column = Rect::from_min_size(
                ui.cursor().min + vec2((full - width - aside) / 2.0 + aside, TOP_MARGIN),
                vec2(width, ui.available_height()),
            );
            ui.ctx()
                .data_mut(|data| data.insert_temp(column_id(), column.x_range()));
            let placed = ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(column)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.set_width(width);
                    ui.add_space(room.top);
                    ui.horizontal(|ui| {
                        ui.add_space(room.left);
                        if theme::icon_button(
                            ui,
                            Icon::ArrowLeft,
                            20.0,
                            palette.secondary,
                            palette.text,
                            back_label,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::Open(back));
                        }
                        theme::text(ui, title, theme::bold(24.0), palette.text);
                    });
                    ui.add_space(14.0);
                    // Where the body starts, from the top of the page.
                    let body_top = ui.cursor().min.y - (column.top() - TOP_MARGIN);
                    body(ui, app);
                    (body_top, column.left())
                },
            );
            ui.add_space(TOP_MARGIN);
            (placed.inner, page_top)
        });
    // The room keeps still beside the scrolling column, level with where the
    // body starts unscrolled.
    let ((body_top, column_left), page_top) = output.inner;
    let viewport = output.inner_rect;
    (aside > 0.0).then(|| Aside {
        rect: Rect::from_min_max(
            pos2(column_left - aside, viewport.top() + body_top),
            pos2(column_left - INDEX_GAP, viewport.bottom() - TOP_MARGIN),
        ),
        viewport,
        at_end: page_top + output.content_size.y <= viewport.bottom() + 1.0,
    })
}

/// Widest the settings column grows.
const COLUMN_WIDTH: f32 = 640.0;
/// Least space beside the settings column.
const SIDE_MARGIN: f32 = 32.0;
/// Space above and below the settings column.
const TOP_MARGIN: f32 = 24.0;
/// What the title row needs beside the caption buttons MultiZap draws: Back
/// and the title.
const TITLE_MIN_CONTENT: f32 = 220.0;

/// Where the settings column was laid out, for layout tests.
pub fn column_id() -> egui::Id {
    super::pane_id("settings-column")
}

/// The search field above the settings. Ctrl+F focuses it.
fn search(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let mut text = app.settings_search.clone();
    let response = widgets::search_field(
        ui,
        app.locale,
        &palette,
        super::pane_id(SEARCH_ID),
        &mut text,
        &crate::i18n::gettext(app.locale, "Search settings"),
        ui.available_width(),
    );
    if text != app.settings_search {
        app.actions.push(Action::SearchSettings(text));
    }
    if app.focus_settings_search {
        app.focus_settings_search = false;
        response.request_focus();
        response.scroll_to_me(Some(Align::Min));
    }
}

/// What the theme setting says under it while the catalogue loads or when
/// something went wrong. Each message is asked for by itself, so every
/// language can say it its own way, and through `translated`, so that the
/// search keeps its English words.
fn theme_status(locale: Locale, status: fastframe_theme::Status) -> Text {
    use fastframe_theme::{Problem, Status};
    match status {
        Status::Loading => translated(locale, "Loading local themes…"),
        Status::SelectedUnavailable => translated(
            locale,
            "The selected theme is unavailable. Keeping the last usable appearance. See the log for details.",
        ),
        Status::Problem(Problem::Unreadable) => translated(
            locale,
            "The themes folder could not be read. See the log for details.",
        ),
        Status::Problem(Problem::TooManyEntries) => translated(
            locale,
            "The themes folder has more than 512 entries. Keep fewer files there to list the custom palettes.",
        ),
        Status::Problem(Problem::TooManyThemes) => translated(
            locale,
            "Only 128 custom palettes can be listed. Keep fewer JSON files in the themes folder to see the rest.",
        ),
        Status::Problem(Problem::OmarchyUnreadable) => translated(
            locale,
            "The Omarchy palette could not be loaded. Keeping the last usable appearance. See the log for details.",
        ),
        Status::Problem(Problem::LoaderFailed | _) => translated(
            locale,
            "Custom themes could not be loaded. Run multizap reload-themes to try again.",
        ),
    }
}

/// Every settings section, in page order, with the rows this setup offers.
fn sections(app: &App) -> Vec<Section> {
    let locale = app.locale;
    let palette = app.palette;

    let mut appearance = Section::new(translated(locale, "Appearance"));
    let status = app
        .custom_themes
        .status(app.settings.custom_theme.as_deref());
    let detail = if let Some(status) = status {
        theme_status(locale, status)
    } else if app.custom_themes.follows_omarchy() {
        translated(locale, "Follow system uses your Omarchy colours.")
    } else {
        Text::default()
    };
    appearance.row(translated(locale, "Theme"), detail, theme_picker);
    if pair_rows_shown(app) {
        // Literal calls, so the titles reach the translation template.
        for (base, title) in [
            (
                fastframe_theme::Base::Light,
                translated(locale, "Light theme"),
            ),
            (
                fastframe_theme::Base::Dark,
                translated(locale, "Dark theme"),
            ),
        ] {
            let detail = app
                .settings
                .theme_pair
                .status(base, &app.custom_themes)
                .map_or_else(Text::default, |status| theme_status(locale, status));
            let label = title.shown.clone().into_owned();
            appearance.row(title, detail, move |ui, app| {
                pair_picker(ui, app, base, &label);
            });
        }
    }
    // Literal calls, so the titles reach the translation template.
    for (color, title, description) in [
        (
            QuickColor::Accent,
            translated(locale, "Accent colour"),
            translated(
                locale,
                "Buttons, links and read ticks follow it. Light and dark keep their own.",
            ),
        ),
        (
            QuickColor::BubbleOut,
            translated(locale, "Your messages"),
            Text::default(),
        ),
        (
            QuickColor::BubbleIn,
            translated(locale, "Their messages"),
            Text::default(),
        ),
    ] {
        appearance.wide(title, description, move |ui, app| {
            quick_color_picker(ui, app, color);
        });
    }
    appearance.row(
        translated(locale, "Wallpaper"),
        Text::default(),
        move |ui, app| {
            let label = if app.account().settings.wallpaper_image.is_some() {
                crate::i18n::gettext(app.locale, "Image").into_owned()
            } else {
                wallpaper_label(app.locale, app.settings.wallpaper_color_for(palette.dark))
            };
            if theme::soft_button(ui, &palette, Some(Icon::ChevronRight), &label, false).clicked() {
                app.actions.push(Action::Open(Page::Wallpaper));
            }
        },
    );
    appearance.row(translated(locale, "Language"), "", language_picker);
    // macOS keeps its own traffic lights over MultiZap's headers.
    if cfg!(any(windows, target_os = "linux")) {
        appearance.row(
            translated(locale, "Custom title bar"),
            translated(
                locale,
                "Draw MultiZap's own title bar and window buttons instead of the desktop's.",
            ),
            custom_titlebar_switch,
        );
    }

    // How text reads: its typeface, the size of messages, and the zoom
    // over everything.
    let mut text = Section::new(translated(locale, "Text and zoom"));
    text.row(
        translated(locale, "Font"),
        translated(
            locale,
            "System is your desktop's interface font. Inter looks the same on every computer.",
        ),
        font_picker,
    );
    text.row(
        translated(locale, "Message text size"),
        translated(
            locale,
            "The size of messages, their quotes and the text you write, apart from the zoom.",
        ),
        message_text_size,
    );
    text.row(
        translated(locale, "Zoom"),
        keyed(translated(
            locale,
            "Ctrl+Plus and Ctrl+Minus work anywhere, and Ctrl+0 resets it.",
        )),
        move |ui, app| {
            if theme::icon_button(
                ui,
                Icon::Plus,
                16.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(app.locale, "Larger"),
            )
            .clicked()
            {
                app.actions.push(Action::ZoomBy(0.1));
            }
            zoom_menu(ui, app);
            if theme::icon_button(
                ui,
                Icon::Minus,
                16.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(app.locale, "Smaller"),
            )
            .clicked()
            {
                app.actions.push(Action::ZoomBy(-0.1));
            }
        },
    );

    let layout = layout_section(app);

    let mut chats = Section::new(translated(locale, "Chats"));
    chats.toggle(
        translated(locale, "Enter sends"),
        keyed(translated(locale, "When off, Ctrl+Enter sends.")),
        |settings| &mut settings.enter_sends,
    );
    chats.account_toggle(
        translated(locale, "Download files automatically"),
        translated(
            locale,
            "Files up to 64 MiB download as they come into view.",
        ),
        |settings| &mut settings.auto_download,
    );
    chats.account_toggle(
        translated(locale, "Fetch older history"),
        translated(
            locale,
            "Asks your phone in the background for older messages in the open, pinned and ten most recent chats.",
        ),
        |settings| &mut settings.history_prefetch,
    );
    // macOS has no public API to pause other apps' media.
    if crate::media_pause::SUPPORTED {
        chats.toggle(
            translated(locale, "Pause other media while recording or playing"),
            translated(locale, "Music and videos in other apps resume afterwards."),
            |settings| &mut settings.pause_other_media,
        );
    }
    chats.row(
        translated(locale, "Keep chats archived"),
        translated(
            locale,
            "When off, a new message brings an archived chat back to the list.",
        ),
        move |ui, app| {
            let mut keep = app.settings.keep_chats_archived;
            let response = widgets::switch(ui, &mut keep);
            theme::reveal_focus(&response);
            let label = crate::i18n::gettext(app.locale, "Keep chats archived");
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::CheckBox,
                    ui.is_enabled(),
                    keep,
                    label.as_ref(),
                )
            });
            if response.changed() {
                app.actions.push(Action::SetKeepChatsArchived(keep));
            }
        },
    );
    chats.row(
        translated(locale, "Locked chats code"),
        translated(
            locale,
            "Opens the Locked tab on this computer. It hides chats, it does not encrypt them.",
        ),
        move |ui, app| {
            // The buffer lives in egui memory: the hash is the only
            // stored form, so there is nothing to read it back from.
            let code_id = super::pane_id("settings-chat-lock-code");
            let mut code: String = ui.data_mut(|data| data.get_temp(code_id).unwrap_or_default());
            let response = ui.add(
                egui::TextEdit::singleline(&mut code)
                    .font(theme::regular(13.0))
                    .text_color(palette.text)
                    .desired_width(220.0)
                    .hint_text(crate::i18n::gettext(app.locale, "Secret code"))
                    .password(true),
            );
            if response.changed() {
                let trimmed = code.trim().to_owned();
                app.actions.push(Action::SetChatLockCode(Some(trimmed)));
            }
            if app.settings.chat_lock_code_hash.is_some()
                && ui
                    .small_button(crate::i18n::gettext(app.locale, "Clear"))
                    .clicked()
            {
                code.clear();
                app.actions.push(Action::SetChatLockCode(None));
            }
            ui.data_mut(|data| data.insert_temp(code_id, code));
        },
    );

    let mut notifications = Section::new(translated(locale, "Notifications"));
    notifications.account_toggle(
        translated(locale, "Desktop notifications"),
        translated(
            locale,
            "For chats you are not looking at. Muted chats stay quiet.",
        ),
        |settings| &mut settings.notifications,
    );
    if app.account().settings.notifications {
        let (title, description) = sound_text(locale, false);
        notifications.toggle(
            translated(locale, "Show message content in notifications"),
            translated(locale, "When off, they say only “New message”."),
            |settings| &mut settings.notification_content,
        );
        notifications.row(title, description, |ui, app| sound_control(ui, app, false));
        notifications.row(
            translated(locale, "Limit repeat notifications"),
            translated(
                locale,
                "After one notification, a chat stays quiet for 10 minutes. Opening the chat resets this. In groups, mentions and replies to you still notify.",
            ),
            |ui, app| {
                let palette = app.palette;
                let locale = app.locale;
                let selected = app.account().settings.limit_notifications;
                let response = egui::ComboBox::from_id_salt("limit_notifications")
                    .selected_text(selected.label(locale))
                    .width(200.0_f32.min(ui.available_width()))
                    .show_ui(ui, |ui| {
                        for limit in crate::settings::NotificationLimit::ALL {
                            if theme_option(
                                ui,
                                &palette,
                                limit.label(locale).as_ref(),
                                limit == selected,
                            ) {
                                app.account_mut().settings.limit_notifications = limit;
                                app.account_mut().mark_settings_dirty();
                            }
                        }
                    });
                theme::reveal_focus(&response.response);
            },
        );
        notifications.toggle(
            translated(locale, "Play sounds for group messages"),
            translated(
                locale,
                "When off, only mentions and replies to you make a sound.",
            ),
            |settings| &mut settings.group_sounds,
        );
        let (title, description) = sound_text(locale, true);
        notifications.row(title, description, |ui, app| sound_control(ui, app, true));
    }

    let mut privacy = Section::new(translated(locale, "Privacy"));
    let receipts_note = if app.account_receipts_off {
        translated(locale, "Off for your account, so only groups get them.")
    } else {
        translated(locale, "Let people see when you read their messages.")
    };
    privacy.account_toggle(
        translated(locale, "Send read receipts"),
        receipts_note,
        |settings| &mut settings.send_read_receipts,
    );
    privacy.account_toggle(
        translated(locale, "Show when you are typing"),
        "",
        |settings| &mut settings.send_typing,
    );
    app_lock_rows(app, &mut privacy);
    privacy.row(
        translated(locale, "Blocked contacts"),
        "",
        move |ui, app| {
            if theme::pill_button(
                ui,
                &app.palette,
                &crate::i18n::gettext(locale, "Manage"),
                false,
            )
            .clicked()
            {
                app.actions
                    .push(Action::ShowDialog(Dialog::BlockedContacts));
            }
        },
    );
    privacy.row(
        translated(locale, "AI assistants (MCP)"),
        translated(
            locale,
            "Let an AI client read the chats you choose and write drafts you send yourself.",
        ),
        move |ui, app| {
            let label = if app.account().settings.mcp.enabled {
                crate::i18n::gettext(app.locale, "On")
            } else {
                crate::i18n::gettext(app.locale, "Off")
            };
            if theme::soft_button(ui, &palette, Some(Icon::ChevronRight), &label, false).clicked() {
                app.actions.push(Action::Open(Page::Assistants));
            }
        },
    );
    // The account values live on the phone: they are shown once fetched and
    // edited only while connected with a fresh snapshot.
    let editable = app.is_connected() && app.account_privacy.editable();
    let note = if app.account_privacy.fetch_failed {
        Some(crate::i18n::gettext(
            locale,
            "Could not load your account privacy. Trying again when MultiZap reconnects.",
        ))
    } else if !app.is_connected() {
        Some(crate::i18n::gettext(
            locale,
            "Connect to WhatsApp to change your account privacy.",
        ))
    } else if !app.account_privacy.loaded {
        Some(crate::i18n::gettext(
            locale,
            "Loading your account privacy…",
        ))
    } else {
        None
    };
    if let Some(note) = note {
        privacy.block(Vec::new(), move |ui, _app| {
            widgets::rich_text(ui, &note, theme::regular(12.5), palette.secondary);
            ui.add_space(10.0);
        });
    }
    for kind in PrivacyKind::ALL {
        let Some(current) = app.account_privacy.get(kind) else {
            continue;
        };
        let title = Text {
            shown: kind.label(locale),
            source: kind.label(Locale::English),
        };
        let mut description = Text {
            shown: kind.hint(locale),
            source: kind.hint(Locale::English),
        };
        // The people an Except list leaves out are chosen on the phone.
        if current == PrivacyChoice::Except {
            let note = translated(locale, "Change who is excluded on your phone.");
            let join = |hint: &str, note: &str| {
                if hint.is_empty() {
                    note.to_owned()
                } else {
                    format!("{hint} {note}")
                }
            };
            description = Text {
                shown: join(&description.shown, &note.shown).into(),
                source: join(&description.source, &note.source).into(),
            };
        }
        privacy.row(title, description, move |ui, app| {
            ui.add_enabled_ui(editable, |ui| privacy_control(ui, app, kind));
        });
    }

    let mut system = Section::new(translated(locale, "System"));
    // A closed Mac app stays in the Dock, which brings its window back, so
    // on macOS the same setting decides only the menu-bar item.
    if cfg!(target_os = "macos") {
        system.toggle(
            translated(locale, "Show in the menu bar"),
            keyed(translated(
                locale,
                "Closing the window keeps MultiZap in the Dock. Quit with Ctrl+Q.",
            )),
            |settings| &mut settings.keep_running_in_background,
        );
    } else {
        system.toggle(
            translated(locale, "Keep running when the window closes"),
            keyed(translated(locale, "Quit from the tray or with Ctrl+Q.")),
            |settings| &mut settings.keep_running_in_background,
        );
    }
    if app.start_with_system.is_some() {
        system.row(
            translated(locale, "Start at login"),
            translated(locale, "Starts in the tray, without a window."),
            move |ui, app| {
                let Some(mut enabled) = app.start_with_system else {
                    return;
                };
                let response = widgets::switch(ui, &mut enabled);
                theme::reveal_focus(&response);
                let label = crate::i18n::gettext(app.locale, "Start at login");
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::CheckBox,
                        ui.is_enabled(),
                        enabled,
                        label.as_ref(),
                    )
                });
                if response.changed() {
                    app.actions.push(Action::SetStartWithSystem(enabled));
                }
            },
        );
    }
    system.toggle(
        translated(locale, "Check for updates"),
        translated(
            locale,
            "Asks GitHub once a day, sending only the MultiZap version.",
        ),
        |settings| &mut settings.check_for_updates,
    );
    system.toggle(
        translated(locale, "Download updates automatically"),
        translated(
            locale,
            "You still choose when to restart. Package managers and Flatpak update MultiZap themselves.",
        ),
        |settings| &mut settings.download_updates_automatically,
    );
    let environment = app
        .settings
        .proxy
        .is_empty()
        .then(crate::proxy::for_whatsapp)
        .flatten();
    let description = match environment {
        Some(proxy) => {
            let redacted = proxy.redacted();
            let text = translated(locale, "Using {proxy} from the environment.");
            Text {
                shown: text.shown.replace("{proxy}", &redacted).into(),
                source: text.source.replace("{proxy}", &redacted).into(),
            }
        }
        None => translated(
            locale,
            "For WhatsApp, media, and updates. Empty uses ALL_PROXY or HTTPS_PROXY.",
        ),
    };
    system.row(translated(locale, "Proxy"), description, move |ui, app| {
        let id = super::pane_id("settings-proxy-draft");
        let mut draft = ui
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| app.settings.proxy.clone());
        let response = ui.add(
            egui::TextEdit::singleline(&mut draft)
                .hint_text("socks5h://127.0.0.1:9050")
                .font(theme::regular(13.0))
                .text_color(palette.text)
                .desired_width(220.0),
        );
        if response.lost_focus() {
            app.actions.push(Action::SetProxy(draft.clone()));
            ui.data_mut(|data| data.remove::<String>(id));
        } else if response.has_focus() {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
    });
    system.row(
        translated(locale, "GIPHY API key"),
        if crate::settings::BUILT_IN_GIPHY_KEY.is_some() {
            translated(
                locale,
                "For GIF search. Replaces the key this build includes.",
            )
        } else {
            translated(
                locale,
                "For GIF search. Get a free key at developers.giphy.com.",
            )
        },
        move |ui, app| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut app.settings.giphy_key)
                    .font(theme::regular(13.0))
                    .text_color(palette.text)
                    .desired_width(220.0),
            );
            if response.changed() {
                app.actions.push(Action::SettingsChanged);
            }
        },
    );

    let mut account_section = Section::new(translated(locale, "Account"));
    account_section.block(
        vec![
            translated(locale, "Your name"),
            Text {
                shown: crate::i18n::pgettext(locale, "profile", "About"),
                source: "About".into(),
            },
            translated(locale, "Change profile picture"),
            translated(locale, "Unlink this computer"),
            translated(locale, "Add account"),
            translated(locale, "Remove this account"),
        ],
        |ui, app| account(app, ui),
    );

    let mut files = Section::new(translated(locale, "Files"));
    // The account on screen: each number keeps its own archive and media.
    let state = app.account().dirs.state.clone();
    let open_folder = crate::i18n::gettext(locale, "Open folder");
    files.row(
        translated(locale, "Message archive"),
        app.account().dirs.archive_db().display().to_string(),
        {
            let open_folder = open_folder.clone();
            move |ui, app| {
                if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), &open_folder, false)
                    .clicked()
                {
                    app.actions.push(Action::OpenFolder(state));
                }
            }
        },
    );
    let custom = app.settings.download_folder.clone();
    let media = custom
        .clone()
        .unwrap_or_else(|| app.account().dirs.media_cache_dir());
    files.row(
        translated(locale, "Downloads"),
        media.display().to_string(),
        move |ui, app| {
            if theme::soft_button(ui, &palette, Some(Icon::ExternalLink), &open_folder, false)
                .clicked()
            {
                let _ = std::fs::create_dir_all(&media);
                app.actions.push(Action::OpenFolder(media.clone()));
            }
            if theme::soft_button(
                ui,
                &palette,
                None,
                &crate::i18n::gettext(app.locale, "Change…"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::PickDownloadFolder);
            }
            if custom.is_some()
                && theme::soft_button(
                    ui,
                    &palette,
                    None,
                    &crate::i18n::gettext(app.locale, "Use default"),
                    false,
                )
                .clicked()
            {
                app.actions.push(Action::SetDownloadFolder(None));
            }
        },
    );
    files.block(
        vec![
            translated(locale, "Storage used"),
            translated(locale, "Media cache"),
            translated(locale, "Images"),
            translated(locale, "Videos and GIFs"),
            translated(locale, "Stickers"),
            translated(locale, "Other"),
            translated(locale, "Clear…"),
        ],
        storage_usage,
    );
    let log = app.dirs.log_file();
    files.row(
        translated(locale, "Log"),
        log.display().to_string(),
        move |ui, app| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::FileText),
                &crate::i18n::gettext(app.locale, "Open"),
                false,
            )
            .clicked()
            {
                app.actions.push(Action::OpenLog(log));
            }
        },
    );

    let mut about_section = Section::new(translated(locale, "About"));
    about_section.block(
        vec![
            "MultiZap".into(),
            translated(locale, "Keyboard shortcuts"),
            translated(locale, "Source code"),
        ],
        |ui, app| about(app, ui),
    );

    vec![
        appearance,
        text,
        layout,
        chats,
        notifications,
        privacy,
        system,
        account_section,
        files,
        about_section,
    ]
}

/// Where things stand in the window: the column of accounts, the page it
/// opens on, the rail's destinations and the chat list's rows.
fn layout_section(app: &App) -> Section {
    let locale = app.locale;
    let mut layout = Section::new(translated(locale, "Layout"));
    layout.row(
        translated(locale, "Account column"),
        translated(
            locale,
            "How your numbers stand at the window's left while two or more are linked.",
        ),
        account_column_picker,
    );
    layout.row(
        translated(locale, "Open on"),
        translated(
            locale,
            "The page every account opens on when MultiZap starts.",
        ),
        start_page_picker,
    );
    layout.row(
        translated(locale, "Navigation rail"),
        translated(
            locale,
            "Choose the pages the rail shows and their order. Hidden pages keep their keyboard shortcuts.",
        ),
        |ui, app| {
            let palette = app.palette;
            let label = crate::i18n::gettext(app.locale, "Restore defaults");
            let custom = app.settings.rail != crate::model::RailLayout::default();
            let restore = ui
                .add_enabled_ui(custom, |ui| {
                    theme::soft_button(ui, &palette, Some(Icon::RotateLeft), &label, false)
                })
                .inner;
            if restore.clicked() {
                app.actions.push(Action::SetRailLayout(
                    crate::model::RailLayout::default(),
                ));
            }
        },
    );
    layout.block(
        vec![
            translated(locale, "Navigation rail"),
            translated(locale, "Calls"),
            translated(locale, "Updates"),
            translated(locale, "Communities"),
            translated(locale, "Unread in every account"),
            translated(locale, "Starred messages"),
            translated(locale, "Archived"),
        ],
        rail_editor,
    );
    layout.row(
        translated(locale, "Chat list density"),
        translated(locale, "How tall each chat's row is in the list."),
        density_picker,
    );
    layout.toggle(
        translated(locale, "Message previews"),
        translated(
            locale,
            "Show each chat's last message under its name. Typing and drafts show either way.",
        ),
        |settings| &mut settings.show_chat_preview,
    );
    layout
}

/// A menu of choices, each named in the reader's language, that queues
/// `action` with the one picked.
fn choice_picker<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    app: &mut App,
    salt: &str,
    choices: &[(T, Cow<'static, str>)],
    selected: T,
    action: fn(T) -> Action,
) {
    let palette = app.palette;
    let shown = choices
        .iter()
        .find(|(choice, _)| *choice == selected)
        .map(|(_, label)| label.clone())
        .unwrap_or_default();
    let response = egui::ComboBox::from_id_salt(salt)
        .selected_text(shown)
        .width(200.0_f32.min(ui.available_width()))
        .show_ui(ui, |ui| {
            for (choice, label) in choices {
                if theme_option(ui, &palette, label, *choice == selected) {
                    app.actions.push(action(*choice));
                }
            }
        });
    theme::reveal_focus(&response.response);
}

fn account_column_picker(ui: &mut egui::Ui, app: &mut App) {
    use crate::i18n::gettext;
    use crate::settings::AccountColumn;
    let locale = app.locale;
    let choices = AccountColumn::ALL.map(|mode| {
        let label = match mode {
            AccountColumn::Full => gettext(locale, "Full"),
            AccountColumn::Compact => gettext(locale, "Pictures only"),
            AccountColumn::Hidden => gettext(locale, "Hidden"),
        };
        (mode, label)
    });
    let selected = app.settings.account_column;
    choice_picker(
        ui,
        app,
        "account_column",
        &choices,
        selected,
        Action::SetAccountColumn,
    );
}

fn start_page_picker(ui: &mut egui::Ui, app: &mut App) {
    use crate::i18n::gettext;
    use crate::settings::StartPage;
    let locale = app.locale;
    let choices = StartPage::ALL.map(|start| {
        let label = match start {
            StartPage::Chats => gettext(locale, "Chats"),
            StartPage::Calls => gettext(locale, "Calls"),
            StartPage::Updates => gettext(locale, "Updates"),
            StartPage::Communities => gettext(locale, "Communities"),
            StartPage::LastUsed => gettext(locale, "Last used page"),
        };
        (start, label)
    });
    let selected = app.settings.start_page;
    choice_picker(
        ui,
        app,
        "start_page",
        &choices,
        selected,
        Action::SetStartPage,
    );
}

fn density_picker(ui: &mut egui::Ui, app: &mut App) {
    use crate::i18n::gettext;
    use crate::settings::ChatDensity;
    let locale = app.locale;
    let choices = ChatDensity::ALL.map(|density| {
        let label = match density {
            ChatDensity::Compact => gettext(locale, "Compact"),
            ChatDensity::Normal => gettext(locale, "Normal"),
            ChatDensity::Spacious => gettext(locale, "Spacious"),
        };
        (density, label)
    });
    let selected = app.settings.chat_density;
    choice_picker(
        ui,
        app,
        "chat_density",
        &choices,
        selected,
        Action::SetChatDensity,
    );
}

/// A rail destination's name, as its tooltip in the rail says it.
fn rail_item_label(locale: Locale, item: crate::model::RailItem) -> Cow<'static, str> {
    use crate::i18n::gettext;
    use crate::model::RailItem;
    match item {
        RailItem::Calls => gettext(locale, "Calls"),
        RailItem::Updates => gettext(locale, "Updates"),
        RailItem::Communities => gettext(locale, "Communities"),
        RailItem::AllUnread => gettext(locale, "Unread in every account"),
        RailItem::Starred => gettext(locale, "Starred messages"),
        RailItem::Archived => gettext(locale, "Archived"),
    }
}

/// The rail's movable destinations, group by group in their order: a box
/// that shows or hides each (Archived, the only way to the archive, stays)
/// and buttons that move it up or down within its group.
fn rail_editor(ui: &mut egui::Ui, app: &mut App) {
    use crate::i18n::gettext;
    let palette = app.palette;
    let locale = app.locale;
    let layout = app.settings.rail.clone();
    for (top, caption) in [
        (true, gettext(locale, "Top of the rail")),
        (false, gettext(locale, "Bottom of the rail")),
    ] {
        ui.add_space(6.0);
        theme::text(ui, caption, theme::semibold(12.5), palette.secondary);
        for item in layout.group(top) {
            let name = rail_item_label(locale, item);
            ui.horizontal(|ui| {
                let mut shown = !layout.is_hidden(item);
                let response = ui.add_enabled(
                    item.hideable(),
                    egui::Checkbox::new(&mut shown, name.as_ref()),
                );
                theme::reveal_focus(&response);
                let response = response.on_disabled_hover_text(gettext(
                    locale,
                    "The rail is the way to your archived chats, so it stays.",
                ));
                if response.changed() {
                    app.actions
                        .push(Action::SetRailLayout(layout.with_shown(item, shown)));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (up, icon, label) in [
                        // Translators: {name} is a page of the navigation
                        // rail, such as Calls.
                        (
                            false,
                            Icon::ChevronDown,
                            gettext(locale, "Move {name} down"),
                        ),
                        (true, Icon::ChevronUp, gettext(locale, "Move {name} up")),
                    ] {
                        let label = label.replace("{name}", &name);
                        let button = ui
                            .add_enabled_ui(layout.can_move(item, up), |ui| {
                                theme::icon_button(
                                    ui,
                                    icon,
                                    16.0,
                                    palette.secondary,
                                    palette.text,
                                    &label,
                                )
                            })
                            .inner;
                        if button.clicked() {
                            app.actions
                                .push(Action::SetRailLayout(layout.moved(item, up)));
                        }
                    }
                });
            });
        }
    }
    // The gap every settings row ends with.
    ui.add_space(10.0);
}

/// The app lock: a password, how long MultiZap may go unused, and the form
/// that sets, changes, or removes the password.
fn app_lock_rows(app: &App, privacy: &mut Section) {
    use crate::app_lock::FormMode;
    let locale = app.locale;
    let palette = app.palette;
    let enabled = app.settings.app_lock_hash.is_some();
    privacy.row(
        translated(locale, "App lock"),
        translated(
            locale,
            "Asks for a password at start and after a while unused. It keeps people using this computer out of your chats and encrypts nothing more. A forgotten password means unlinking.",
        ),
        move |ui, app| {
            use crate::i18n::gettext;
            // The row lays its controls out from the right.
            let modes = if enabled {
                vec![
                    (FormMode::TurnOff, gettext(app.locale, "Turn off…")),
                    (FormMode::Change, gettext(app.locale, "Change password…")),
                ]
            } else {
                vec![(FormMode::Set, gettext(app.locale, "Set password…"))]
            };
            for (mode, label) in modes {
                if theme::soft_button(ui, &palette, None, &label, false).clicked() {
                    app.actions.push(Action::AppLockForm(Some(mode)));
                }
            }
        },
    );
    if app.app_lock.form.is_some() {
        // Found by the same words as its row, so a search keeps them together.
        privacy.block(
            vec![
                translated(locale, "App lock"),
                translated(locale, "Lock after"),
            ],
            app_lock_form,
        );
    }
    if enabled {
        privacy.row(
            translated(locale, "Lock after"),
            keyed(translated(
                locale,
                "Time without using MultiZap, also counted while it is in the tray. Ctrl+Shift+L locks it at once.",
            )),
            move |ui, app| {
                let selected = app.settings.app_lock_after;
                let response = egui::ComboBox::from_id_salt("app_lock_after")
                    .selected_text(selected.label(app.locale))
                    .width(200.0_f32.min(ui.available_width()))
                    .show_ui(ui, |ui| {
                        for after in crate::settings::AutoLock::ALL {
                            if theme_option(
                                ui,
                                &palette,
                                after.label(app.locale).as_ref(),
                                after == selected,
                            ) {
                                app.actions.push(Action::SetAutoLock(after));
                            }
                        }
                    });
                theme::reveal_focus(&response.response);
            },
        );
    }
}

/// The password form under the app lock row. Its fields belong to the view;
/// the passwords leave them only for the checking thread.
fn app_lock_form(ui: &mut egui::Ui, app: &mut App) {
    use crate::app_lock::{FormError, FormMode, MIN_PASSWORD_CHARS};
    use crate::i18n::gettext;
    let palette = app.palette;
    let locale = app.locale;
    let Some(form) = app.app_lock.form.as_mut() else {
        return;
    };
    let mode = form.mode;
    let busy = form.busy;
    let mut submit = false;
    ui.add_space(4.0);
    theme::text(
        ui,
        match mode {
            FormMode::Set => gettext(locale, "Set an app lock password"),
            FormMode::Change => gettext(locale, "Change the app lock password"),
            FormMode::TurnOff => gettext(locale, "Turn off the app lock"),
        },
        theme::semibold(14.0),
        palette.text,
    );
    let count = MIN_PASSWORD_CHARS.to_string();
    let mut fields: Vec<(&mut String, String, &'static str)> = Vec::new();
    if mode != FormMode::Set {
        fields.push((
            &mut form.current,
            gettext(locale, "Current password").into_owned(),
            "app-lock-current",
        ));
    }
    if mode != FormMode::TurnOff {
        fields.push((
            &mut form.new,
            gettext(locale, "New password, at least {count} characters").replace("{count}", &count),
            "app-lock-new",
        ));
        fields.push((
            &mut form.confirm,
            gettext(locale, "Type the new password again").into_owned(),
            "app-lock-confirm",
        ));
    }
    let focus_first = ui.memory(|memory| memory.focused().is_none());
    for (index, (text, hint, id)) in fields.into_iter().enumerate() {
        let id = super::pane_id(id);
        // TextEdit surrenders focus on Enter; take the key before drawing it.
        submit |= ui.memory(|memory| memory.has_focus(id))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let response = ui.add_enabled(
            !busy,
            egui::TextEdit::singleline(text)
                .id(id)
                .password(true)
                .hint_text(hint)
                .font(theme::regular(13.0))
                .desired_width(320.0_f32.min(ui.available_width())),
        );
        if index == 0 && focus_first && !busy {
            response.request_focus();
        }
    }
    let error = form.error.map(|error| match error {
        FormError::TooShort => gettext(locale, "The password needs at least {count} characters.")
            .replace("{count}", &count),
        FormError::Mismatch => gettext(locale, "The two new passwords are different.").into_owned(),
        FormError::WrongCurrent => gettext(locale, "Wrong password. Try again.").into_owned(),
    });
    if let Some(error) = error {
        widgets::rich_text(ui, &error, theme::regular(12.5), palette.danger);
    }
    ui.horizontal(|ui| {
        let confirm = match mode {
            FormMode::Set => gettext(locale, "Turn on"),
            FormMode::Change => gettext(locale, "Change password"),
            FormMode::TurnOff => gettext(locale, "Turn off"),
        };
        submit |= ui
            .add_enabled_ui(!busy, |ui| theme::pill_button(ui, &palette, &confirm, true))
            .inner
            .clicked();
        if busy {
            theme::spinner(ui, 16.0, palette.accent);
        } else if theme::pill_button(ui, &palette, &gettext(locale, "Cancel"), false).clicked() {
            app.actions.push(Action::AppLockForm(None));
        }
    });
    ui.add_space(10.0);
    if submit && !busy {
        app.actions.push(Action::SubmitAppLockForm);
    }
}

/// A translated description that names keys, with Cmd and Option on macOS.
/// The search still finds it by its English source.
fn keyed(text: Text) -> Text {
    Text {
        shown: super::keys::label(&text.shown).into(),
        source: text.source,
    }
}

/// The theme menu and the button that opens the themes folder.
fn theme_picker(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        let selected = app
            .settings
            .custom_theme
            .as_deref()
            .map(|name| fastframe_theme::display_name(name).to_owned())
            .unwrap_or_else(|| app.settings.theme.said(app.locale).into_owned());
        let response = egui::ComboBox::from_id_salt("appearance_theme")
            .selected_text(" ")
            .width(200.0_f32.min(ui.available_width()))
            .height(320.0)
            .show_ui(ui, |ui| {
                let dark = system_dark(ui.ctx());
                for &choice in ThemeChoice::ALL {
                    if swatch_option(
                        ui,
                        &palette,
                        &choice.said(app.locale),
                        app.settings.custom_theme.is_none() && app.settings.theme == choice,
                        &app.settings.choice_palette(choice, dark),
                    ) {
                        app.actions.push(Action::SetTheme(choice));
                    }
                }
                if app.custom_themes.picker_themes().next().is_some() {
                    ui.separator();
                }
                for custom in app.custom_themes.picker_themes() {
                    if swatch_option(
                        ui,
                        &palette,
                        fastframe_theme::display_name(&custom.filename),
                        app.settings.custom_theme.as_deref() == Some(custom.filename.as_str()),
                        &custom.palette,
                    ) {
                        app.actions
                            .push(Action::SetCustomTheme(custom.filename.clone()));
                    }
                }
            });
        theme::reveal_focus(&response.response);
        let rect = response.response.rect;
        let text = widgets::line(
            ui,
            &selected,
            theme::regular(14.0),
            palette.text,
            rect.width() - 36.0,
            1,
        );
        text.paint(
            ui,
            egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y / 2.0),
            palette.text,
        );
        response.response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(
                egui::Role::ComboBox,
                ui.is_enabled(),
                crate::i18n::gettext(app.locale, "Theme"),
            );
            info.current_text_value = Some(selected.to_owned());
            info
        });
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Pencil),
            &crate::i18n::gettext(app.locale, "Customize…"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::Open(Page::ThemeEditor));
        }
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::ExternalLink),
            &crate::i18n::gettext(app.locale, "Open themes folder"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::OpenThemesFolder);
        }
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::ExternalLink),
            &crate::i18n::gettext(app.locale, "How to make a theme"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::OpenUrl(THEMES_GUIDE.to_owned()));
        }
    });
}

/// Whether the appearance is dark while the choice is Follow system: what
/// `App::apply_theme` resolves it to, whatever palette is drawn now.
fn system_dark(ctx: &egui::Context) -> bool {
    ctx.system_theme()
        .unwrap_or_else(|| ctx.options(|options| options.fallback_theme))
        == egui::Theme::Dark
}

/// Whether Follow system has a light and a dark theme to choose: only while
/// it is the choice, no local theme is chosen and the desktop's own palette
/// (Omarchy) is not what it follows.
fn pair_rows_shown(app: &App) -> bool {
    app.settings.theme == ThemeChoice::System
        && app.settings.custom_theme.is_none()
        && !app.custom_themes.follows_omarchy()
}

/// The menu for one slot of Follow system's pair: MultiZap's own palette and
/// the themes folder's palettes built on that base.
fn pair_picker(ui: &mut egui::Ui, app: &mut App, base: fastframe_theme::Base, label: &str) {
    let palette = app.palette;
    let own_palette = <theme::Palette as fastframe_theme::Palette>::base(base);
    let chosen = app.settings.theme_pair.filename(base).map(str::to_owned);
    let selected = chosen.as_deref().map_or_else(
        || "MultiZap".to_owned(),
        |name| fastframe_theme::display_name(name).to_owned(),
    );
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        let salt = match base {
            fastframe_theme::Base::Light => "appearance_light_theme",
            fastframe_theme::Base::Dark => "appearance_dark_theme",
        };
        let response = egui::ComboBox::from_id_salt(salt)
            .selected_text(" ")
            .width(200.0_f32.min(ui.available_width()))
            .height(320.0)
            .show_ui(ui, |ui| {
                if swatch_option(ui, &palette, "MultiZap", chosen.is_none(), &own_palette) {
                    app.actions.push(Action::SetPairTheme {
                        base,
                        filename: None,
                    });
                }
                for custom in app.custom_themes.pair_themes(base) {
                    if swatch_option(
                        ui,
                        &palette,
                        fastframe_theme::display_name(&custom.filename),
                        chosen.as_deref() == Some(custom.filename.as_str()),
                        &custom.palette,
                    ) {
                        app.actions.push(Action::SetPairTheme {
                            base,
                            filename: Some(custom.filename.clone()),
                        });
                    }
                }
            });
        theme::reveal_focus(&response.response);
        let rect = response.response.rect;
        let text = widgets::line(
            ui,
            &selected,
            theme::regular(14.0),
            palette.text,
            rect.width() - 36.0,
            1,
        );
        text.paint(
            ui,
            egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y / 2.0),
            palette.text,
        );
        response.response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), label);
            info.current_text_value = Some(selected.clone());
            info
        });
    });
}

/// The side of a ready-made quick colour, and the gap between them.
const QUICK_SWATCH: f32 = 24.0;
const QUICK_GAP: f32 = 6.0;

/// A quick colour's row: its ready-made colours for the appearance on
/// screen, Custom… with the colour picker, and Theme's own, which goes back
/// to the theme's colour. The one in use is ringed.
fn quick_color_picker(ui: &mut egui::Ui, app: &mut App, color: QuickColor) {
    let palette = app.palette;
    let locale = app.locale;
    let dark = palette.dark;
    let chosen = app.settings.quick_colors(dark).get(color);
    let presets = color.presets(dark);
    let painted = match color {
        QuickColor::Accent => palette.accent,
        QuickColor::BubbleOut => palette.bubble_out,
        QuickColor::BubbleIn => palette.bubble_in,
    };
    let custom_label = crate::i18n::gettext(locale, "Custom…");
    let theme_label = crate::i18n::gettext(locale, "Theme's own");
    let salt = match color {
        QuickColor::Accent => "quick-accent",
        QuickColor::BubbleOut => "quick-bubble-out",
        QuickColor::BubbleIn => "quick-bubble-in",
    };
    ui.push_id(salt, |ui| {
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), QUICK_SWATCH + 8.0),
            Layout::left_to_right(Align::Center).with_main_wrap(true),
            |ui| {
                ui.spacing_mut().item_spacing.x = QUICK_GAP;
                for preset in presets {
                    if quick_swatch(ui, &palette, *preset, chosen == Some(*preset)).clicked() {
                        app.actions.push(Action::SetQuickColor {
                            color,
                            value: Some(*preset),
                        });
                    }
                }
                let custom = chosen.is_some_and(|value| !presets.contains(&value));
                let mut picked = painted;
                let swatch = super::theme_editor::color_swatch(
                    ui,
                    &mut picked,
                    egui::color_picker::Alpha::Opaque,
                    &custom_label,
                );
                let rect = swatch.rect;
                theme::paint_icon(
                    ui,
                    Icon::Pencil,
                    rect,
                    13.0,
                    theme::text_on(painted, palette.text),
                );
                if custom {
                    selected_ring(ui, &palette, rect, f32::from(theme::RADIUS_SMALL));
                }
                if swatch.changed() && picked != painted {
                    app.actions.push(Action::SetQuickColor {
                        color,
                        value: Some(Rgb::of(picked)),
                    });
                }
                if theme::soft_button(ui, &palette, None, &theme_label, chosen.is_none()).clicked()
                    && chosen.is_some()
                {
                    app.actions
                        .push(Action::SetQuickColor { color, value: None });
                }
            },
        );
    });
}

/// One ready-made quick colour: a round swatch, ringed while in use.
fn quick_swatch(
    ui: &mut egui::Ui,
    palette: &Palette,
    color: Rgb,
    selected: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(QUICK_SWATCH), Sense::click());
    let label = color.hex();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = QUICK_SWATCH / 2.0;
        // A firmer edge than the card's outline, so dark bubbles' colours
        // still stand out on a dark card.
        painter.circle(
            rect.center(),
            radius - 1.0,
            color.color32(),
            Stroke::new(1.0, theme::blend(palette.outline, palette.secondary, 0.5)),
        );
        if selected {
            selected_ring(ui, palette, rect, radius);
        } else if response.hovered() {
            painter.circle_stroke(
                rect.center(),
                radius + 2.0,
                Stroke::new(1.5, palette.secondary),
            );
        }
    }
    theme::focus_outline(ui, response.id, rect.expand(3.0), QUICK_SWATCH / 2.0 + 3.0);
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &label)
    });
    response.on_hover_text(label)
}

/// The ring around the colour in use, a little outside `rect`.
fn selected_ring(ui: &egui::Ui, palette: &Palette, rect: Rect, radius: f32) {
    ui.painter().rect_stroke(
        rect.expand(3.0),
        CornerRadius::same((radius + 3.0).round() as u8),
        Stroke::new(2.0, palette.text),
        egui::StrokeKind::Inside,
    );
}

/// The website's page on writing a theme.
const THEMES_GUIDE: &str = "https://dev-encrypted.github.io/multizap/themes/";

/// The interface font menu: Inter, the platform's font, a face installed
/// on this computer (from a list of them) or a font file of one's own.
fn font_picker(ui: &mut egui::Ui, app: &mut App) {
    use crate::settings::FontChoice;
    let palette = app.palette;
    let locale = app.locale;
    // "Inter" is a name; "System" is a word.
    let system = crate::i18n::gettext(locale, "System").into_owned();
    let installed = crate::i18n::gettext(locale, "Installed font…").into_owned();
    let file = crate::i18n::gettext(locale, "Font file…").into_owned();
    let selected = match &app.settings.font {
        FontChoice::Inter => "Inter".to_owned(),
        FontChoice::System => system.clone(),
        FontChoice::Installed(face) | FontChoice::File(face) => face.family.clone(),
    };
    let current = app.settings.font.clone();
    let response = egui::ComboBox::from_id_salt("interface_font")
        .selected_text(selected)
        .width(200.0_f32.min(ui.available_width()))
        .show_ui(ui, |ui| {
            if theme_option(ui, &palette, "Inter", current == FontChoice::Inter) {
                app.actions.push(Action::SetFont(FontChoice::Inter));
            }
            if theme_option(ui, &palette, &system, current == FontChoice::System) {
                app.actions.push(Action::SetFont(FontChoice::System));
            }
            // The face of one's own in use, named, then the ways to another.
            if let Some(face) = current.local_face()
                && theme_option(ui, &palette, &face.family, true)
            {
                app.actions.push(Action::SetFont(current.clone()));
            }
            if theme_option(ui, &palette, &installed, false) {
                app.actions.push(Action::ShowDialog(Dialog::InstalledFonts));
            }
            if theme_option(ui, &palette, &file, false) {
                app.actions.push(Action::PickFontFile);
            }
        });
    theme::reveal_focus(&response.response);
}

/// The size of messages' text: a slider over the sizes Settings offer, in
/// half points, with the size beside it.
fn message_text_size(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let mut size = app.settings.message_text_size;
    theme::text(ui, text_size_label(size), theme::medium(13.5), palette.text);
    ui.spacing_mut().slider_width = 140.0_f32.min((ui.available_width() - 8.0).max(40.0));
    let label = crate::i18n::gettext(app.locale, "Message text size");
    let response = ui.add(
        egui::Slider::new(&mut size, crate::settings::MESSAGE_TEXT_SIZES)
            .step_by(0.5)
            .show_value(false),
    );
    response
        .widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), f64::from(size), label.as_ref()));
    theme::reveal_focus(&response);
    if size != app.settings.message_text_size {
        app.actions.push(Action::SetMessageTextSize(size));
    }
}

/// A text size as Settings show it: whole points without a fraction.
fn text_size_label(size: f32) -> String {
    if size.fract() == 0.0 {
        format!("{size:.0}")
    } else {
        format!("{size:.1}")
    }
}

/// The zoom factor, as a menu of the usual factors and Reset.
fn zoom_menu(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let zoom = app.settings.zoom;
    let percent = |zoom: f32| format!("{:.0}%", zoom * 100.0);
    let response = egui::ComboBox::from_id_salt("interface_zoom")
        .selected_text(percent(zoom))
        .width(84.0)
        .show_ui(ui, |ui| {
            for preset in crate::settings::ZOOM_PRESETS {
                if theme_option(
                    ui,
                    &palette,
                    &percent(preset),
                    (zoom - preset).abs() < 0.001,
                ) {
                    app.actions.push(Action::SetZoom(preset));
                }
            }
            ui.separator();
            if theme_option(
                ui,
                &palette,
                &crate::i18n::gettext(app.locale, "Reset"),
                false,
            ) {
                app.actions.push(Action::ResetZoom);
            }
        });
    theme::reveal_focus(&response.response);
}

/// The font families installed on this computer, searchable, to draw the
/// interface with one. Read on a thread when the dialog opens; the list
/// shows only the faces the interface can draw with.
pub(super) fn installed_fonts(app: &mut App, ui: &mut egui::Ui) {
    use crate::settings::FontChoice;
    let palette = app.palette;
    let locale = app.locale;
    super::dialogs::title(ui, app, &crate::i18n::gettext(locale, "Installed fonts"));
    let width = ui.available_width();
    let field = super::pane_id("installed-fonts-search");
    let search = widgets::search_field(
        ui,
        locale,
        &palette,
        field,
        &mut app.font_search,
        &crate::i18n::gettext(locale, "Search fonts"),
        width,
    );
    if ui.memory(|memory| memory.focused().is_none()) {
        search.request_focus();
    }
    let Some(families) = app.installed_fonts.families() else {
        ui.horizontal(|ui| {
            theme::spinner(ui, 16.0, palette.accent);
            theme::text(
                ui,
                crate::i18n::gettext(locale, "Reading the installed fonts…"),
                theme::regular(13.5),
                palette.secondary,
            );
        });
        return;
    };
    let needle = crate::util::search_key(app.font_search.trim());
    let shown: Vec<crate::settings::LocalFace> = families
        .iter()
        .filter(|face| needle.is_empty() || crate::util::search_key(&face.family).contains(&needle))
        .cloned()
        .collect();
    if shown.is_empty() {
        theme::paragraph(
            ui,
            crate::i18n::gettext(locale, "No fonts match."),
            theme::regular(13.5),
            palette.secondary,
        );
        return;
    }
    let chosen = match &app.settings.font {
        FontChoice::Installed(face) => Some(face.clone()),
        _ => None,
    };
    let room = (ui.ctx().content_rect().height() - 240.0).clamp(120.0, 420.0);
    egui::ScrollArea::vertical()
        .id_salt("installed-fonts")
        .max_height(room)
        .auto_shrink([false, true])
        .show_rows(ui, 28.0, shown.len(), |ui, range| {
            for face in &shown[range] {
                ui.push_id((&face.path, face.index), |ui| {
                    if theme_option(ui, &palette, &face.family, chosen.as_ref() == Some(face)) {
                        app.actions
                            .push(Action::SetFont(FontChoice::Installed(face.clone())));
                        app.actions.push(Action::CloseDialog);
                    }
                });
            }
        });
}

fn language_picker(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let selected = app.settings.interface_language;
    let label = match selected {
        Some(locale) => locale.label().to_owned(),
        None => crate::i18n::gettext(app.locale, "Auto").into_owned(),
    };
    let response = egui::ComboBox::from_id_salt("interface_language")
        .selected_text(label)
        .width(200.0_f32.min(ui.available_width()))
        .show_ui(ui, |ui| {
            if theme_option(
                ui,
                &palette,
                crate::i18n::gettext(app.locale, "Auto").as_ref(),
                selected.is_none(),
            ) {
                app.actions.push(Action::SetInterfaceLanguage(None));
            }
            for locale in Locale::ALL {
                if theme_option(ui, &palette, locale.label(), selected == Some(locale)) {
                    app.actions.push(Action::SetInterfaceLanguage(Some(locale)));
                }
            }
        });
    theme::reveal_focus(&response.response);
}

/// Wallpaper colour picker and live preview.
pub fn wallpaper_show(app: &mut App, ui: &mut egui::Ui) {
    super::banner(app, ui);
    let palette = app.palette;
    let body_height = ui.available_height().max(0.0);
    ui.with_layout(
        Layout::left_to_right(Align::Min).with_main_align(Align::Min),
        |ui| {
            const HEADER_HEIGHT: f32 = 52.0;
            const MIN_PREVIEW_WIDTH: f32 = 180.0;
            let total_width = ui.available_width();
            let left_width = (total_width * 0.42)
                .clamp(220.0, 520.0)
                .min((total_width - MIN_PREVIEW_WIDTH).max(0.0));
            let palette_width = (left_width - 40.0).max(0.0);
            let preview_width = (total_width - left_width).max(0.0);
            ui.allocate_ui_with_layout(
                vec2(left_width, body_height),
                Layout::top_down(Align::Min).with_main_align(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header = Rect::from_min_size(
                        section.left_top(),
                        vec2(left_width, HEADER_HEIGHT),
                    );
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(header)
                            .layout(
                                Layout::left_to_right(Align::Center)
                                    .with_main_align(Align::Min),
                            ),
                        |ui| {
                            ui.add_space(24.0);
                            if theme::icon_button(
                                ui,
                                Icon::ArrowLeft,
                                20.0,
                                palette.secondary,
                                palette.text,
                                crate::i18n::gettext(app.locale, "Back to settings").as_ref(),
                            )
                            .clicked()
                            {
                                app.actions.push(Action::Open(Page::Settings));
                            }
                            theme::text(
                                ui,
                                crate::i18n::gettext(app.locale, "Set chat wallpaper"),
                                theme::bold(18.0),
                                palette.text,
                            );
                        },
                    );

                    let palette_rect = Rect::from_min_size(
                        pos2(section.left() + 20.0, header.bottom() + 20.0),
                        vec2(palette_width, (body_height - HEADER_HEIGHT - 20.0).max(0.0)),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(palette_rect)
                            .layout(Layout::top_down(Align::Min).with_main_align(Align::Min)),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("wallpaper-palette")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.allocate_ui_with_layout(
                                        vec2(palette_width, 28.0),
                                        Layout::top_down(Align::Center),
                                        |ui| {
                                            let mut doodles = app.settings.show_wallpaper;
                                            let checkbox = ui.checkbox(
                                                &mut doodles,
                                                crate::i18n::gettext(app.locale, "Add doodles"),
                                            );
                                            checkbox.on_hover_text(crate::i18n::gettext(
                                                app.locale,
                                                "Show the default doodles over the selected colour.",
                                            ));
                                            if doodles != app.settings.show_wallpaper {
                                                app.actions.push(Action::SetWallpaperDoodles(doodles));
                                            }
                                        },
                                    );
                                    ui.add_space(12.0);
                                    image_buttons(app, ui, palette_width);
                                    ui.add_space(18.0);
                                    let button_width = 80.0;
                                    let item_spacing = ui.spacing().item_spacing.x;
                                    let columns = ((palette_width + item_spacing)
                                        / (button_width + item_spacing))
                                        .floor()
                                        .max(1.0)
                                        as usize;
                                    let grid_width = button_width * columns as f32
                                        + item_spacing * columns.saturating_sub(1) as f32;
                                    ui.horizontal(|ui| {
                                        ui.add_space((palette_width - grid_width).max(0.0) / 2.0);
                                        ui.horizontal_wrapped(|ui| {
                                            let selected =
                                                app.settings.wallpaper_color_for(palette.dark);
                                            for color in WallpaperColor::choices(palette.dark) {
                                                if wallpaper_color_button(
                                                    ui,
                                                    &palette,
                                                    app.locale,
                                                    *color,
                                                    selected,
                                                ) {
                                                    app.actions.push(Action::SetWallpaperColor(*color));
                                                }
                                            }
                                        });
                                    });
                                    let inset = (palette_width - grid_width).max(0.0) / 2.0;
                                    wallpaper_own_colours(app, ui, inset, grid_width);
                                });
                        },
                    );
                },
            );
            let divider_x = ui.cursor().left();
            let divider_top = ui.cursor().top();
            ui.allocate_ui_with_layout(
                vec2(preview_width, body_height),
                Layout::top_down(Align::Min).with_main_align(Align::Min),
                |ui| {
                    let section = ui.max_rect();
                    let header = Rect::from_min_size(
                        section.left_top(),
                        vec2(preview_width, HEADER_HEIGHT),
                    );
                    ui.painter().rect_filled(header, 0.0, palette.panel);
                    ui.painter().text(
                        header.center(),
                        egui::Align2::CENTER_CENTER,
                        crate::i18n::gettext(app.locale, "Wallpaper preview").as_ref(),
                        theme::bold(18.0),
                        palette.text,
                    );
                    let preview = Rect::from_min_size(
                        header.left_bottom(),
                        vec2(preview_width, (body_height - HEADER_HEIGHT).max(0.0)),
                    );
                    // The same look the chat draws, image and theme colour included.
                    wallpaper::paint_rect(ui, preview, &app.wallpaper());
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
}

/// "Choose image…", and "Remove image" while one is set, centred over the
/// colours. An image replaces the colour and doodles in the chat.
fn image_buttons(app: &mut App, ui: &mut egui::Ui, width: f32) {
    let palette = app.palette;
    let choose = crate::i18n::gettext(app.locale, "Choose image…");
    let remove = crate::i18n::gettext(app.locale, "Remove image");
    let has_image = app.account().settings.wallpaper_image.is_some();
    let spacing = ui.spacing().item_spacing.x;
    let mut row_width = theme::soft_button_width(ui, &choose, true);
    if has_image {
        row_width += spacing + theme::soft_button_width(ui, &remove, true);
    }
    ui.allocate_ui_with_layout(
        vec2(width, 32.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(((width - row_width) / 2.0).max(0.0));
            if theme::soft_button(ui, &palette, Some(Icon::Image), &choose, false).clicked() {
                app.actions.push(Action::PickWallpaperImage);
            }
            if has_image
                && theme::soft_button(ui, &palette, Some(Icon::Trash), &remove, false).clicked()
            {
                app.actions.push(Action::RemoveWallpaperImage);
            }
        },
    );
}

/// Under WhatsApp's colours: a colour of the reader's own, the ready-made
/// gradients of the appearance on screen, and a gradient of their own, its
/// two colours and its direction. The grid of colours is `width` wide,
/// `inset` from the column's edge, and these line up with it.
fn wallpaper_own_colours(app: &mut App, ui: &mut egui::Ui, inset: f32, width: f32) {
    let palette = app.palette;
    let locale = app.locale;
    let selected = app.settings.wallpaper_color_for(palette.dark);
    let heading = |ui: &mut egui::Ui, text: &str| {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.add_space(inset);
            theme::text(ui, text, theme::medium(14.0), palette.text);
        });
        ui.add_space(6.0);
    };

    heading(ui, &crate::i18n::gettext(locale, "Custom colour"));
    ui.horizontal(|ui| {
        ui.add_space(inset);
        let shown = selected.color32(&palette);
        let mut picked = shown;
        let label = crate::i18n::gettext(locale, "Custom colour");
        let swatch = super::theme_editor::color_swatch(
            ui,
            &mut picked,
            egui::color_picker::Alpha::Opaque,
            &label,
        );
        if matches!(selected, WallpaperColor::Custom(_)) {
            selected_ring(ui, &palette, swatch.rect, f32::from(theme::RADIUS_SMALL));
        }
        if swatch.changed() && picked != shown {
            app.actions
                .push(Action::SetWallpaperColor(WallpaperColor::Custom(Rgb::of(
                    picked,
                ))));
        }
    });

    heading(ui, &crate::i18n::gettext(locale, "Gradients"));
    ui.horizontal(|ui| {
        ui.add_space(inset);
        ui.allocate_ui_with_layout(
            vec2(width, 80.0),
            Layout::left_to_right(Align::Min).with_main_wrap(true),
            |ui| {
                for (index, gradient) in Gradient::presets(palette.dark).iter().enumerate() {
                    let label = crate::i18n::gettext(locale, "Gradient {number}")
                        .replace("{number}", &(index + 1).to_string());
                    let value = WallpaperColor::Gradient(*gradient);
                    if wallpaper_gradient_button(ui, &palette, value, selected, &label) {
                        app.actions.push(Action::SetWallpaperColor(value));
                    }
                }
            },
        );
    });

    heading(ui, &crate::i18n::gettext(locale, "Custom gradient"));
    // The gradient shown, or the first ready-made one to start from.
    let current = match selected {
        WallpaperColor::Gradient(gradient) => gradient,
        _ => Gradient::presets(palette.dark)[0],
    };
    ui.horizontal(|ui| {
        ui.add_space(inset);
        for (end, label) in [
            (false, crate::i18n::gettext(locale, "Gradient start")),
            (true, crate::i18n::gettext(locale, "Gradient end")),
        ] {
            let shown = if end { current.to } else { current.from }.color32();
            let mut picked = shown;
            let swatch = super::theme_editor::color_swatch(
                ui,
                &mut picked,
                egui::color_picker::Alpha::Opaque,
                &label,
            );
            if swatch.changed() && picked != shown {
                let mut gradient = current;
                if end {
                    gradient.to = Rgb::of(picked);
                } else {
                    gradient.from = Rgb::of(picked);
                }
                app.actions
                    .push(Action::SetWallpaperColor(WallpaperColor::Gradient(
                        gradient,
                    )));
            }
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(inset);
        for (direction, label) in [
            (
                GradientDirection::Vertical,
                crate::i18n::gettext(locale, "Vertical"),
            ),
            (
                GradientDirection::Diagonal,
                crate::i18n::gettext(locale, "Diagonal"),
            ),
        ] {
            let active = matches!(selected, WallpaperColor::Gradient(gradient) if gradient.direction == direction);
            if theme::soft_button(ui, &palette, None, &label, active).clicked() && !active {
                app.actions.push(Action::SetWallpaperColor(WallpaperColor::Gradient(
                    Gradient {
                        direction,
                        ..current
                    },
                )));
            }
        }
    });
    ui.add_space(12.0);
}

/// One ready-made gradient, painted as the chat paints it, framed as the
/// colours beside it are while it is in use.
fn wallpaper_gradient_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    value: WallpaperColor,
    selected: WallpaperColor,
    label: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(80.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let fill = value.fill(palette);
        wallpaper::paint_fill(&painter, rect, fill);
        let middle = value.color32(palette);
        let stroke = if value == selected {
            Stroke::new(4.0, middle.gamma_multiply(0.5))
        } else if response.hovered() {
            Stroke::new(1.0, palette.outline)
        } else {
            Stroke::NONE
        };
        painter.rect_stroke(rect, CornerRadius::ZERO, stroke, egui::StrokeKind::Inside);
    }
    theme::focus_outline(ui, response.id, rect, 0.0);
    theme::reveal_focus(&response);
    let response = response.on_hover_text(label);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            value == selected,
            label,
        )
    });
    response.clicked()
}

/// A wallpaper colour's name in the interface language.
fn wallpaper_label(locale: Locale, color: WallpaperColor) -> String {
    match color {
        WallpaperColor::Theme => {
            crate::i18n::pgettext(locale, "wallpaper colour", "Theme").into_owned()
        }
        WallpaperColor::Custom(_) => crate::i18n::gettext(locale, "Custom colour").into_owned(),
        WallpaperColor::Gradient(_) => crate::i18n::gettext(locale, "Gradient").into_owned(),
        color => color.label().to_owned(),
    }
}

fn wallpaper_color_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    locale: Locale,
    color: WallpaperColor,
    selected: WallpaperColor,
) -> bool {
    let fill = color.color32(palette);
    let label = wallpaper_label(locale, color);
    // Theme follows the palette, so its swatch names itself.
    let text = if color == WallpaperColor::Theme {
        egui::RichText::new(label.as_str())
            .font(theme::medium(13.0))
            .color(palette.text)
    } else {
        egui::RichText::new(" ")
    };
    let button = egui::Button::new(text)
        .min_size(Vec2::splat(80.0))
        .fill(fill)
        .stroke(if color == selected {
            Stroke::new(4.0, fill.gamma_multiply(0.5))
        } else if color == WallpaperColor::Theme {
            // Otherwise the swatch vanishes into a panel of the same colour.
            Stroke::new(1.0, palette.outline)
        } else {
            Stroke::NONE
        })
        .corner_radius(CornerRadius::ZERO);
    let response = ui.add(button).on_hover_text(label.as_str());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            color == selected,
            label.as_str(),
        )
    });
    response.clicked()
}

/// The space this account's media cache takes, split by kind, with the
/// button that empties it.
fn storage_usage(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let stats = app.storage_stats.unwrap_or_default();
    let measured = app.storage_stats.is_some();
    let total = stats.bytes_total();
    ui.horizontal(|ui| {
        theme::text(
            ui,
            crate::i18n::gettext(locale, "Storage used"),
            theme::medium(14.0),
            palette.text,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clearing = app.storage_clearing;
            let label = crate::i18n::gettext(locale, "Clear…");
            let clear = ui
                .add_enabled_ui(measured && total > 0 && !clearing, |ui| {
                    theme::soft_button(ui, &palette, Some(Icon::Trash), &label, false)
                })
                .inner;
            if clear.clicked() {
                let id = app.account().id.clone();
                app.actions
                    .push(Action::ShowDialog(Dialog::ConfirmClearMediaCache(id)));
            }
            // A reading that never arrived shows no size rather than zero.
            if measured {
                theme::text(
                    ui,
                    crate::util::bytes(total),
                    theme::semibold(14.0),
                    palette.text,
                );
            }
        });
    });
    ui.add_space(2.0);
    // Each number has a cache of its own: say whose this is.
    let account = app.account().display_label(locale);
    let hint = widgets::line(
        ui,
        &crate::i18n::gettext(
            locale,
            "Photos, videos, stickers and files {account} downloaded to this computer. Clearing them keeps your messages; attachments download again when you open them.",
        )
        .replace("{account}", &account),
        theme::regular(12.5),
        palette.secondary,
        ui.available_width(),
        usize::MAX,
    );
    let (rect, _) = ui.allocate_exact_size(hint.size(), Sense::hover());
    if ui.is_rect_visible(rect) {
        hint.paint(ui, rect.min, palette.secondary);
    }
    if !measured {
        return;
    }
    ui.add_space(10.0);
    // Other only shows when there is something in it.
    for (label, count, bytes, always) in [
        (
            crate::i18n::gettext(locale, "Images"),
            stats.images,
            stats.image_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Videos and GIFs"),
            stats.videos,
            stats.video_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Stickers"),
            stats.stickers,
            stats.sticker_bytes,
            true,
        ),
        (
            crate::i18n::gettext(locale, "Other"),
            stats.other,
            stats.other_bytes,
            false,
        ),
    ] {
        if always || count > 0 {
            storage_bar_row(ui, &palette, &label, count, bytes, total);
        }
    }
}

/// One labelled bar: the kind, how many files and how much they weigh, and
/// the share of the total they take.
fn storage_bar_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    count: u64,
    bytes: u64,
    total: u64,
) {
    ui.horizontal(|ui| {
        theme::text(ui, label, theme::medium(14.0), palette.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme::text(
                ui,
                format!("{count} · {}", crate::util::bytes(bytes)),
                theme::regular(12.5),
                palette.secondary,
            );
        });
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, rect.height() / 2.0, palette.outline);
        let width = crate::model::StorageStats::bar_width(bytes, total, rect.width());
        if width > 0.5 {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, vec2(width, rect.height())),
                rect.height() / 2.0,
                palette.accent,
            );
        }
    }
    ui.add_space(8.0);
}

/// A titled group of settings on a rounded card.
pub(super) fn section(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    ui.add_space(12.0);
    theme::text(ui, title, theme::bold(18.0), palette.text);
    ui.add_space(8.0);
    Frame::new()
        .fill(theme::blend(palette.panel, palette.surface, 0.5))
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 2))
        // Every row ends with its own gap, so the bottom margin is smaller.
        .inner_margin(Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
    ui.add_space(8.0);
}

/// The profile picture's side in Settings > Account.
const ACCOUNT_AVATAR: f32 = 56.0;
/// The gap between the picture, the profile, and each account button.
const ACCOUNT_GAP: f32 = 14.0;
/// The least room the profile keeps for its name and number beside the
/// account buttons; with less, the buttons take a row of their own.
const ACCOUNT_NAME_MIN: f32 = 200.0;
/// The pencil beside our name that edits it, and the gap before it.
const ACCOUNT_PENCIL: f32 = 15.0;
const ACCOUNT_PENCIL_GAP: f32 = 6.0;
/// What the pencil takes from the name's row: its button and the gap.
pub(crate) const ACCOUNT_PENCIL_ROOM: f32 =
    ACCOUNT_PENCIL + theme::ICON_BUTTON_PAD + ACCOUNT_PENCIL_GAP;

/// The buttons under our profile, left to right, each with what it does.
/// With other numbers here, unlinking this one also takes it off the
/// switcher; the last one stays, waiting to be linked again.
fn account_buttons(app: &App) -> Vec<(Icon, String, Action)> {
    let leave = if app.has_several_accounts() {
        (
            Icon::LogOut,
            crate::i18n::gettext(app.locale, "Remove this account").to_string(),
            Action::ShowDialog(Dialog::ConfirmRemoveAccount(app.account().id.clone())),
        )
    } else {
        (
            Icon::LogOut,
            crate::i18n::gettext(app.locale, "Unlink this computer").to_string(),
            Action::ShowDialog(Dialog::ConfirmUnlink),
        )
    };
    vec![
        (
            Icon::Plus,
            crate::i18n::gettext(app.locale, "Add account").to_string(),
            Action::AddAccount,
        ),
        leave,
    ]
}

/// Whether account buttons `buttons` points wide fit beside the profile in a
/// row `row` points wide, leaving the name its least room.
fn account_buttons_beside(row: f32, buttons: f32) -> bool {
    row - ACCOUNT_AVATAR - 2.0 * ACCOUNT_GAP - buttons >= ACCOUNT_NAME_MIN
}

/// Our WhatsApp profile, which can be edited in place, and unlinking.
fn account(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let name = app.me_name.clone().unwrap_or_default();
    let me = app.me.clone().unwrap_or_default();
    let phone = crate::model::phone_of(&me)
        .map(crate::util::phone)
        .unwrap_or_else(|| me.clone());
    // The name and About being edited; `None` while not editing.
    let draft_id = ui.scope_id().with("profile_draft");
    let mut draft: Option<(String, String)> = ui.data_mut(|data| data.get_temp(draft_id));
    let mut submitted = false;
    // The buttons are measured in the reader's language: a fixed slot beside
    // the profile let longer labels run over the name and number (#1303).
    let buttons = account_buttons(app);
    let buttons_width = buttons
        .iter()
        .map(|(_, label, _)| theme::soft_button_width(ui, label, true))
        .sum::<f32>()
        + ACCOUNT_GAP * buttons.len().saturating_sub(1) as f32;
    let row = ui.available_width();
    let beside = account_buttons_beside(row, buttons_width);
    let name_width = if beside {
        row - ACCOUNT_AVATAR - 2.0 * ACCOUNT_GAP - buttons_width
    } else {
        row - ACCOUNT_AVATAR - ACCOUNT_GAP
    }
    .max(0.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ACCOUNT_GAP;
        let picture = app.avatar_full(&me).or_else(|| app.avatar(&me));
        let change_picture = crate::i18n::gettext(app.locale, "Change profile picture");
        if widgets::clickable_avatar(
            ui,
            &palette,
            &name,
            &me,
            ACCOUNT_AVATAR,
            picture.as_deref(),
            &change_picture,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(change_picture.as_ref())
        .clicked()
        {
            app.actions.push(Action::PickProfilePicture);
        }
        ui.vertical(|ui| {
            ui.set_width(name_width);
            if let Some((draft_name, draft_about)) = &mut draft {
                submitted |= profile_field(
                    ui,
                    &palette,
                    draft_name,
                    &crate::i18n::gettext(app.locale, "Your name"),
                    25,
                );
                ui.add_space(6.0);
                submitted |= profile_field(
                    ui,
                    &palette,
                    draft_about,
                    &crate::i18n::pgettext(app.locale, "profile", "About"),
                    139,
                );
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = ACCOUNT_PENCIL_GAP;
                let shown = if name.is_empty() {
                    crate::i18n::gettext(app.locale, "Linked device")
                } else {
                    name.clone().into()
                };
                // A long name is cut short of the pencil, so the pair stays
                // inside the room the buttons leave it.
                ui.scope(|ui| {
                    ui.set_max_width((name_width - ACCOUNT_PENCIL_ROOM).max(0.0));
                    theme::text(ui, shown, theme::semibold(16.0), palette.text);
                });
                if theme::icon_button(
                    ui,
                    Icon::Pencil,
                    ACCOUNT_PENCIL,
                    palette.secondary,
                    palette.text,
                    &crate::i18n::gettext(app.locale, "Edit your name and About"),
                )
                .clicked()
                {
                    draft = Some((name.clone(), app.me_about.clone().unwrap_or_default()));
                }
            });
            theme::text(ui, &phone, theme::regular(13.0), palette.secondary);
            if let Some(about) = &app.me_about {
                theme::paragraph(ui, about, theme::regular(13.0), palette.secondary);
            }
        });
        if beside {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Right to left: the last button is the rightmost.
                for (icon, label, action) in buttons.iter().rev() {
                    if theme::soft_button(ui, &palette, Some(*icon), label, false).clicked() {
                        app.actions.push(action.clone());
                    }
                }
            });
        }
    });
    if !beside {
        // Too narrow for the buttons beside the profile: a row of their own
        // under the name, which wraps when even that is too narrow.
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(ACCOUNT_AVATAR + ACCOUNT_GAP);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(ACCOUNT_GAP, 8.0);
                for (icon, label, action) in &buttons {
                    if theme::soft_button(ui, &palette, Some(*icon), label, false).clicked() {
                        app.actions.push(action.clone());
                    }
                }
            });
        });
    }
    if let Some((draft_name, draft_about)) = &draft {
        ui.add_space(10.0);
        let mut done = false;
        ui.horizontal(|ui| {
            ui.add_space(ACCOUNT_AVATAR + ACCOUNT_GAP);
            let name = draft_name.trim();
            let about = draft_about.trim();
            let changed_name =
                (!name.is_empty() && app.me_name.as_deref() != Some(name)).then(|| name.to_owned());
            let changed_about =
                (app.me_about.as_deref().unwrap_or_default() != about).then(|| about.to_owned());
            let save = crate::i18n::gettext(app.locale, "Save");
            if theme::pill_button(ui, &palette, &save, true).clicked() || submitted {
                if changed_name.is_some() || changed_about.is_some() {
                    app.actions.push(Action::SetProfile {
                        name: changed_name,
                        about: changed_about,
                    });
                }
                done = true;
            }
            let cancel = crate::i18n::gettext(app.locale, "Cancel");
            if theme::pill_button(ui, &palette, &cancel, false).clicked() {
                done = true;
            }
        });
        if done {
            draft = None;
        }
    }
    ui.add_space(10.0);
    ui.data_mut(|data| {
        if let Some(draft) = draft {
            data.insert_temp(draft_id, draft);
        } else {
            data.remove::<(String, String)>(draft_id);
        }
    });
}

/// A single-line profile text field with its caption above it. Returns
/// whether Enter submitted it.
fn profile_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    value: &mut String,
    label: &str,
    limit: usize,
) -> bool {
    theme::text(ui, label, theme::medium(12.5), palette.secondary);
    let response = ui.add(
        egui::TextEdit::singleline(value)
            .font(theme::regular(14.0))
            .text_color(palette.text)
            .char_limit(limit)
            .desired_width(ui.available_width()),
    );
    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
}

/// The version, links to more about MultiZap, and who made it.
fn about(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let (logo, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
        theme::mark(ui, logo.center(), 44.0);
        ui.vertical(|ui| {
            theme::text(
                ui,
                format!("MultiZap {}", env!("CARGO_PKG_VERSION")),
                theme::semibold(16.0),
                palette.text,
            );
            theme::paragraph(
                ui,
                crate::i18n::gettext(
                    app.locale,
                    "A native WhatsApp client built with Rust, egui, and whatsapp-rust.",
                ),
                theme::regular(13.0),
                palette.secondary,
            );
        });
    });
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        if let Some(update) = &app.update {
            let label = crate::i18n::gettext(app.locale, "Update to {version}")
                .replace("{version}", &update.version);
            if theme::soft_button(ui, &palette, Some(Icon::Download), &label, false).clicked() {
                app.actions.push(Action::ShowUpdate);
            }
        }
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Keyboard),
            &crate::i18n::gettext(app.locale, "Keyboard shortcuts"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::ShowDialog(Dialog::Shortcuts));
        }
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::Info),
            &crate::i18n::gettext(app.locale, "About"),
            false,
        )
        .clicked()
        {
            app.actions.push(Action::ShowDialog(Dialog::About));
        }
        if theme::soft_button(
            ui,
            &palette,
            Some(Icon::ExternalLink),
            &crate::i18n::gettext(app.locale, "Source code"),
            false,
        )
        .clicked()
        {
            app.actions
                .push(Action::OpenUrl(env!("CARGO_PKG_REPOSITORY").to_owned()));
        }
    });
    ui.add_space(14.0);
    if widgets::credit(ui, &palette, app.locale) {
        app.actions
            .push(Action::OpenUrl(widgets::AUTHOR_URL.to_owned()));
    }
}

/// The Custom title bar switch. Turning it over replaces the window, so it
/// goes through its action rather than straight into the settings.
fn custom_titlebar_switch(ui: &mut egui::Ui, app: &mut App) {
    let label = crate::i18n::gettext(app.locale, "Custom title bar");
    let mut value = app.settings.custom_titlebar;
    let response = widgets::switch(ui, &mut value);
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), value, &label)
    });
    if response.changed() {
        app.actions.push(Action::SetCustomTitlebar(value));
    }
}

fn toggle(
    ui: &mut egui::Ui,
    app: &mut App,
    label: &str,
    description: &str,
    field: impl Fn(&mut crate::settings::Settings) -> &mut bool,
) {
    let palette = app.palette;
    let mut value = *field(&mut app.settings);
    let mut changed = false;
    widgets::setting_row_needing(
        ui,
        &palette,
        label,
        description,
        widgets::SETTING_SWITCH_ROOM,
        |ui| {
            let response = widgets::switch(ui, &mut value);
            theme::reveal_focus(&response);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), value, label)
            });
            changed = response.changed();
        },
    );
    if changed {
        *field(&mut app.settings) = value;
        app.actions.push(Action::SettingsChanged);
    }
}

pub(super) fn account_toggle(
    ui: &mut egui::Ui,
    app: &mut App,
    label: &str,
    description: &str,
    field: impl Fn(&mut crate::settings::AccountSettings) -> &mut bool,
) {
    let palette = app.palette;
    let mut value = *field(&mut app.account_mut().settings);
    let mut changed = false;
    widgets::setting_row_needing(
        ui,
        &palette,
        label,
        description,
        widgets::SETTING_SWITCH_ROOM,
        |ui| {
            let response = widgets::switch(ui, &mut value);
            theme::reveal_focus(&response);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), value, label)
            });
            changed = response.changed();
        },
    );
    if changed {
        *field(&mut app.account_mut().settings) = value;
        app.account_mut().mark_settings_dirty();
    }
}

/// Title and description of the sound for new messages or for mentions and
/// replies to us, as Pidgin plays one sound for messages and alerts when a
/// chat says your name.
fn sound_text(locale: Locale, mention: bool) -> (Text, Text) {
    if mention {
        (
            translated(locale, "Mention sound"),
            translated(locale, "When a group mentions you or replies to you."),
        )
    } else {
        (translated(locale, "Message sound"), Text::default())
    }
}

/// The sound menu, with a button that plays the current choice.
fn sound_control(ui: &mut egui::Ui, app: &mut App, mention: bool) {
    use crate::i18n::{gettext, pgettext};
    use crate::settings::NotificationSound;
    let palette = app.palette;
    let locale = app.locale;
    let current = if mention {
        app.settings.mention_sound.clone()
    } else {
        app.settings.message_sound.clone()
    };
    let choices = [
        (NotificationSound::Receive, "Pidgin".into()),
        (NotificationSound::Alert, gettext(locale, "Pidgin alert")),
        (NotificationSound::System, gettext(locale, "System default")),
        // Translators: no notification sound.
        (NotificationSound::None, pgettext(locale, "sound", "None")),
    ];
    let selected = match &current {
        NotificationSound::Custom(path) => path.file_name().map_or_else(
            || crate::i18n::gettext(locale, "Custom").into_owned(),
            |name| name.to_string_lossy().into_owned(),
        ),
        sound => choices
            .iter()
            .find(|(choice, _)| choice == sound)
            .map(|(_, name)| name.to_string())
            .unwrap_or_default(),
    };
    if !matches!(current, NotificationSound::System | NotificationSound::None)
        && theme::icon_button(
            ui,
            Icon::Play,
            16.0,
            palette.secondary,
            palette.text,
            &gettext(locale, "Play"),
        )
        .clicked()
    {
        app.actions.push(Action::PreviewSound(current.clone()));
    }
    let response = egui::ComboBox::from_id_salt(("notification-sound", mention))
        .selected_text(selected)
        .width(170.0_f32.min(ui.available_width()))
        .show_ui(ui, |ui| {
            for (sound, name) in choices {
                if ui.selectable_label(current == sound, name).clicked() {
                    app.actions
                        .push(Action::SetNotificationSound { mention, sound });
                }
            }
            if ui
                .selectable_label(false, gettext(locale, "Choose a file…"))
                .clicked()
            {
                app.actions.push(Action::PickNotificationSound { mention });
            }
        });
    theme::reveal_focus(&response.response);
}

/// One account privacy category's picker: what the phone holds, and the
/// values it takes. While a write is in flight it is disabled, so a second
/// pick cannot race the first.
fn privacy_control(ui: &mut egui::Ui, app: &mut App, kind: PrivacyKind) {
    let palette = app.palette;
    let current = app.account_privacy.get(kind);
    let locale = app.locale;
    let selected = current.map_or(Cow::Borrowed("\u{2014}"), |choice| choice.label(locale));
    let pending = app.account_privacy.pending(kind);
    ui.add_enabled_ui(!pending, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
            let salt = format!("privacy_{}", kind.wire_name());
            let response = egui::ComboBox::from_id_salt(salt)
                .selected_text(" ")
                .width(220.0_f32.min(ui.available_width()))
                .show_ui(ui, |ui| {
                    for choice in kind.choices() {
                        if theme_option(
                            ui,
                            &palette,
                            &choice.label(locale),
                            current == Some(*choice),
                        ) {
                            app.actions.push(Action::SetAccountPrivacy {
                                kind,
                                choice: *choice,
                            });
                        }
                    }
                });
            theme::reveal_focus(&response.response);
            let rect = response.response.rect;
            let text = widgets::line(
                ui,
                &selected,
                theme::regular(14.0),
                palette.text,
                rect.width() - 36.0,
                1,
            );
            text.paint(
                ui,
                egui::pos2(rect.left() + 8.0, rect.center().y - text.size().y / 2.0),
                palette.text,
            );
            response.response.widget_info(|| {
                let mut info = egui::WidgetInfo::labeled(
                    egui::Role::ComboBox,
                    ui.is_enabled(),
                    kind.label(locale),
                );
                info.current_text_value = Some(selected.to_string());
                info
            });
        });
    });
}

/// The side of one swatch in a theme menu, and the gap between swatches.
const SWATCH: f32 = 12.0;
const SWATCH_GAP: f32 = 3.0;

/// The room `swatches` takes: four squares in a row.
fn swatches_width() -> f32 {
    4.0 * SWATCH + 3.0 * SWATCH_GAP
}

/// Four small rounded squares with an outline: the window, a surface, the
/// accent and the sent bubble of `colors`, ending at `right` and centred on
/// `y`.
fn paint_swatches(
    painter: &egui::Painter,
    ui_palette: &theme::Palette,
    colors: &theme::Palette,
    right: f32,
    y: f32,
) {
    let left = right - swatches_width();
    for (index, color) in [
        colors.window,
        colors.surface,
        colors.accent,
        colors.bubble_out,
    ]
    .into_iter()
    .enumerate()
    {
        let x = left + index as f32 * (SWATCH + SWATCH_GAP);
        painter.rect(
            egui::Rect::from_min_size(egui::pos2(x, y - SWATCH / 2.0), egui::Vec2::splat(SWATCH)),
            egui::CornerRadius::same(3),
            color,
            egui::Stroke::new(1.0, ui_palette.outline),
            egui::StrokeKind::Inside,
        );
    }
}

/// One option of a menu. Theme filenames can contain emoji, so their names
/// are painted through the shared line renderer.
fn theme_option(ui: &mut egui::Ui, palette: &theme::Palette, text: &str, selected: bool) -> bool {
    option(ui, palette, text, selected, None)
}

/// One option of a theme menu, with the swatches of the palette it shows at
/// its right. The text stays the option's label.
fn swatch_option(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
    selected: bool,
    swatches: &theme::Palette,
) -> bool {
    option(ui, palette, text, selected, Some(swatches))
}

fn option(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    text: &str,
    selected: bool,
    swatches: Option<&theme::Palette>,
) -> bool {
    let response = ui.add(
        egui::Button::selectable(selected, " ").min_size(egui::vec2(ui.available_width(), 28.0)),
    );
    let rect = response.rect;
    let room = swatches.map_or(0.0, |_| swatches_width() + 8.0);
    let line = widgets::line(
        ui,
        text,
        theme::regular(14.0),
        palette.text,
        rect.width() - 16.0 - room,
        1,
    );
    if ui.is_rect_visible(rect) {
        line.paint(
            ui,
            egui::pos2(rect.left() + 8.0, rect.center().y - line.size().y / 2.0),
            palette.text,
        );
        if let Some(colors) = swatches {
            paint_swatches(
                ui.painter(),
                palette,
                colors,
                rect.right() - 8.0,
                rect.center().y,
            );
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, text)
    });
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_buttons_move_below_the_profile_when_they_leave_the_name_too_little() {
        // The picture, two gaps and the buttons, then the name's least room.
        let buttons = 330.0;
        let fits = ACCOUNT_AVATAR + 2.0 * ACCOUNT_GAP + buttons + ACCOUNT_NAME_MIN;
        assert!(account_buttons_beside(fits, buttons));
        assert!(account_buttons_beside(fits + 300.0, buttons));
        assert!(!account_buttons_beside(fits - 1.0, buttons));
        // Longer labels, as a translation has them, need a wider row.
        assert!(!account_buttons_beside(fits, buttons + 40.0));
        assert!(!account_buttons_beside(0.0, 0.0));
    }

    fn titles(section: Section, filter: &Filter) -> Vec<String> {
        let (_, rows) = section.visible(filter);
        rows.into_iter()
            .map(|(row, _)| row.title.shown.into_owned())
            .collect()
    }

    fn window(locale: Locale) -> Section {
        let mut window = Section::new(translated(locale, "Notifications"));
        window.toggle("Check for updates", "Ask GitHub once a day.", |settings| {
            &mut settings.check_for_updates
        });
        let (title, description) = sound_text(locale, false);
        window.row(title, description, |_, _| {});
        window.toggle(
            translated(locale, "Play sounds for group messages"),
            "",
            |settings| &mut settings.group_sounds,
        );
        window
    }

    #[test]
    fn an_empty_search_shows_every_row() {
        let filter = Filter::new("  ");
        assert!(filter.is_empty());
        assert_eq!(window(Locale::English).visible(&filter).1.len(), 3);
    }

    #[test]
    fn the_search_matches_titles_and_descriptions_ignoring_case_and_accents() {
        let rows = |query| titles(window(Locale::English), &Filter::new(query));
        assert_eq!(
            rows("SOUND"),
            ["Message sound", "Play sounds for group messages"]
        );
        assert_eq!(rows("github"), ["Check for updates"]);
        assert!(rows("proxy").is_empty(), "an empty section is left out");
        // German folds its umlauts, so "tone" finds "Töne".
        let german = |query| titles(window(Locale::German), &Filter::new(query));
        assert_eq!(german("tone"), ["Töne für Gruppennachrichten abspielen"]);
    }

    #[test]
    fn a_translated_setting_is_found_in_english_too() {
        let german = |query| titles(window(Locale::German), &Filter::new(query));
        assert_eq!(german("Nachrichtenton"), ["Nachrichtenton"]);
        assert_eq!(german("message sound"), ["Nachrichtenton"]);
    }

    /// What the theme setting says of a status is found in English too. It is
    /// asked for through `translated`, as the rows are: text asked for
    /// through `gettext` keeps no English words for the search.
    #[test]
    fn a_theme_status_is_found_in_english_too() {
        const SOURCE: &str = include_str!("settings.rs");
        // A checkout may hold the file's lines ended with CRLF.
        let source = SOURCE.replace("\r\n", "\n");
        let said = source
            .split("fn theme_status(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("the function that says them");
        assert!(
            !said.contains("gettext("),
            "asked for through gettext, a status loses its English words: {said}"
        );
        let text = theme_status(Locale::German, fastframe_theme::Status::Loading);
        assert_eq!(text.source, "Loading local themes…");
        assert_eq!(
            text.shown,
            crate::i18n::gettext(Locale::German, "Loading local themes…")
        );
    }

    #[test]
    fn a_matching_section_title_keeps_all_its_rows() {
        let rows = titles(window(Locale::German), &Filter::new("notifications"));
        assert_eq!(rows.len(), 3);
        let rows = titles(window(Locale::German), &Filter::new("benachrichtigungen"));
        assert_eq!(rows.len(), 3);
        let rows = titles(window(Locale::Turkish), &Filter::new("bildirimler"));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn blocks_are_found_by_their_keywords() {
        let mut account = Section::new(translated(Locale::English, "Account"));
        account.block(
            vec![translated(Locale::English, "Unlink this computer")],
            |_, _| {},
        );
        assert_eq!(account.visible(&Filter::new("unlink")).1.len(), 1);
        let mut account = Section::new(translated(Locale::English, "Account"));
        account.block(Vec::new(), |_, _| {});
        assert!(account.visible(&Filter::new("unlink")).1.is_empty());
    }
}
