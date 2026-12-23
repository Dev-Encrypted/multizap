//! Review staged files before sending them, without leaving the chat's composer.

use egui::{
    Align, Color32, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2,
};

use crate::app::{App, Pending, Staged, StagedVideo};
use crate::model::Action;
use crate::outgoing_video::{Preview, Route};
use crate::theme::{self, Icon};

use super::focus::{Stop, TabStop};
use super::widgets;

const TILE: f32 = 56.0;

/// Keep each chat and account's file selection independent.
fn selection_key(app: &App) -> egui::Id {
    super::pane_id(("attachment-review", &app.account().id, &app.open_chat))
}

/// Resolve the selected attachment by identity after additions and removals.
fn selected(app: &App, ctx: &egui::Context) -> usize {
    let id = ctx.data(|data| data.get_temp::<u64>(selection_key(app)));
    app.pending
        .iter()
        .position(|item| Some(item.id) == id)
        .unwrap_or(0)
}

/// Name a file without exposing its directory.
fn file_name(item: &Pending) -> String {
    match item {
        Pending::Picture { .. } => String::new(),
        Pending::File(path) | Pending::Document(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// Only photos sent as photos may enter the cropper.
fn editable(item: &Pending) -> bool {
    match item {
        Pending::Picture { .. } => true,
        Pending::File(path) => Pending::is_picture_file(path),
        Pending::Document(_) => false,
    }
}

/// Uploads a staged video's frame for this window, once it has one.
fn video_frame(ui: &egui::Ui, staged: &mut Staged) -> Option<egui::TextureHandle> {
    let Some(StagedVideo::Found { preview, texture }) = &mut staged.video else {
        return None;
    };
    let picture = preview.picture.as_ref()?;
    let handle = texture.get_or_insert_with(|| {
        ui.ctx().load_texture(
            format!("pending-video-{}", staged.id),
            std::sync::Arc::clone(picture),
            egui::TextureOptions::LINEAR,
        )
    });
    Some(handle.clone())
}

/// Reuses one bounded preview texture for a pasted picture, in its tile and on the stage.
fn image(ui: &egui::Ui, staged: &mut Staged) -> Option<egui::Image<'static>> {
    if let Some(frame) = video_frame(ui, staged) {
        return Some(egui::Image::from_texture(&frame));
    }
    match &mut staged.item {
        Pending::Picture {
            width,
            height,
            rgba,
            texture,
        } => {
            if texture.is_none()
                && let Some(image) = &staged.preview
            {
                *texture = Some(ui.ctx().load_texture(
                    format!("pending-picture-{}", staged.id),
                    std::sync::Arc::clone(image),
                    egui::TextureOptions::LINEAR,
                ));
            }
            if texture.is_none() {
                // Larger buffers are resized by the backend before the UI sees them.
                if *width > crate::backend::picture_edit::PREVIEW_SIDE
                    || *height > crate::backend::picture_edit::PREVIEW_SIDE
                {
                    return None;
                }
                *texture = Some(ui.ctx().load_texture(
                    format!("pending-picture-{}", staged.id),
                    egui::ColorImage::from_rgba_unmultiplied([*width, *height], rgba),
                    egui::TextureOptions::LINEAR,
                ));
            }
            let handle = texture.as_ref().expect("prepared above");
            Some(egui::Image::from_texture(handle))
        }
        Pending::File(path) if Pending::is_picture_file(path) => {
            Some(widgets::file_image(ui, path))
        }
        _ => None,
    }
}

/// Bottom file strip and Send. Returns the Send button, whose click the
/// composer weighs and sends through its normal send path.
pub fn bar(app: &mut App, ui: &mut egui::Ui) -> egui::Response {
    let palette = app.palette;
    let selection_key = selection_key(app);
    let selected = selected(app, ui.ctx());
    let locale = app.locale;
    let mut remove = None;
    let mut add = false;
    let send = egui::Panel::bottom("attachment-review-strip")
        .show_separator_line(false)
        .resizable(false)
        .exact_size(TILE + 12.0)
        .frame(
            Frame::new()
                .fill(palette.surface)
                // In line with the caption field above it.
                .inner_margin(Margin {
                    left: 8,
                    right: 8,
                    top: 2,
                    bottom: 10,
                }),
        )
        .show(ui, |ui| {
            // Rows as tall as a tile: a shorter centred row pushes tiles down
            // and off the bottom of the panel.
            let row = vec2(ui.available_width(), TILE);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                let width = (ui.available_width() - 60.0).max(0.0);
                ui.allocate_ui_with_layout(
                    vec2(width, TILE),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("pending-files")
                            .max_height(TILE)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                                    for (index, item) in app.pending.iter_mut().enumerate() {
                                        let (clicked, removed) = tile(
                                            ui,
                                            &palette,
                                            item,
                                            index,
                                            index == selected,
                                            locale,
                                        );
                                        if removed {
                                            remove = Some(index);
                                        } else if clicked {
                                            ui.ctx().data_mut(|data| {
                                                data.insert_temp(selection_key, item.id)
                                            });
                                        }
                                    }
                                    let button = add_tile(ui, &palette);
                                    button.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::Button,
                                            true,
                                            crate::i18n::gettext(locale, "Add attachments"),
                                        )
                                    });
                                    add = button
                                        .on_hover_text(crate::i18n::gettext(
                                            locale,
                                            "Add attachments",
                                        ))
                                        .clicked();
                                });
                            });
                    },
                );
                theme::circle_button(
                    ui,
                    Icon::Send,
                    44.0,
                    palette.accent,
                    palette.accent_hover,
                    palette.on_accent,
                    crate::i18n::gettext(app.locale, "Send").as_ref(),
                )
                .tab_stop(Stop::Send)
            })
            .inner
        })
        .inner;
    if let Some(index) = remove {
        app.actions.push(Action::RemovePending(index));
    }
    if add {
        app.actions.push(Action::Attach { documents: false });
    }
    send
}

/// The tile after the files, the same size, that adds another.
fn add_tile(ui: &mut egui::Ui, palette: &theme::Palette) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
    let response = response.tab_stop(Stop::ReviewAdd);
    theme::reveal_focus(&response);
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.has_focus();
        ui.painter().rect(
            rect,
            6.0,
            if hovered {
                palette.surface_hover
            } else {
                egui::Color32::TRANSPARENT
            },
            Stroke::new(1.0, palette.secondary.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
        theme::paint_icon(
            ui,
            Icon::Plus,
            Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
            22.0,
            if hovered {
                palette.text
            } else {
                palette.secondary
            },
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A visible tile selects its file; its corner button removes only that file.
fn tile(
    ui: &mut egui::Ui,
    palette: &theme::Palette,
    item: &mut Staged,
    index: usize,
    selected: bool,
    locale: crate::i18n::Locale,
) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
    let response = response.tab_stop(Stop::ReviewFile(index));
    theme::reveal_focus(&response);
    let name = file_name(&item.item);
    let label = if name.is_empty() {
        crate::i18n::gettext(locale, "Photo {}").replace("{}", &(index + 1).to_string())
    } else {
        format!(
            "{}: {name}",
            crate::i18n::gettext(locale, "Attachment {}").replace("{}", &(index + 1).to_string())
        )
    };
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
    if !ui.is_rect_visible(rect) {
        return (false, false);
    }
    ui.painter().rect_filled(rect, 6.0, palette.surface_hover);
    let area = rect.shrink(4.0);
    if let Some(image) = image(ui, item) {
        // The middle of it, in its own shape: a tall one is not squashed.
        let uv = match image.load_for_size(ui.ctx(), area.size()) {
            Ok(egui::load::TexturePoll::Ready { texture }) => {
                super::call::cover_uv(texture.size, area.size())
            }
            _ => Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        };
        image.uv(uv).corner_radius(4.0).paint_at(ui, area);
        if item.video.is_some() {
            let mark =
                Rect::from_min_size(area.left_bottom() + vec2(3.0, -19.0), Vec2::splat(16.0));
            ui.painter()
                .circle_filled(mark.center(), 8.0, Color32::from_black_alpha(150));
            theme::paint_icon(ui, Icon::Play, mark, 9.0, Color32::WHITE);
        }
    } else if matches!(item.video, Some(StagedVideo::Looking)) {
        theme::paint_spinner(ui, rect, 18.0, palette.secondary);
    } else if item.video.is_some() {
        theme::paint_icon(ui, Icon::Play, rect, 22.0, palette.secondary);
    } else {
        theme::paint_icon(ui, Icon::FileText, rect, 24.0, palette.secondary);
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(2.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    let mut removed = false;
    if response.hovered() || response.has_focus() || selected {
        let close = Rect::from_min_size(rect.right_top() + vec2(-20.0, 0.0), Vec2::splat(20.0));
        let close_response = ui
            .interact(
                close,
                ui.scope_id().with(("unstage", item.id)),
                Sense::click(),
            )
            .tab_stop(Stop::ReviewRemove(index));
        close_response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                crate::i18n::gettext(locale, "Remove attachment"),
            )
        });
        ui.painter()
            .circle_filled(close.center(), 10.0, palette.overlay);
        theme::paint_icon(ui, Icon::X, close, 12.0, palette.text);
        removed = close_response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    }
    let clicked = response.clicked();
    response
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (clicked, removed)
}

/// Large selected file, below the chat header and above its existing caption field.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let selected = selected(app, ui.ctx());
    let Some(item) = app.pending.get_mut(selected) else {
        return;
    };
    let target = item.id;
    let can_edit = editable(&item.item);
    let name = file_name(&item.item);
    let mut edit = false;
    let mut close = false;
    ui.painter()
        .rect_filled(ui.available_rect_before_wrap(), 0.0, palette.surface);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            close = theme::icon_button(
                ui,
                Icon::X,
                20.0,
                palette.secondary,
                palette.text,
                &crate::i18n::gettext(locale, "Discard attachments"),
            )
            .tab_stop(Stop::ReviewClose)
            .clicked();
            if can_edit {
                edit = theme::icon_button(
                    ui,
                    Icon::Pencil,
                    20.0,
                    palette.secondary,
                    palette.text,
                    &crate::i18n::gettext(locale, "Edit picture"),
                )
                .tab_stop(Stop::ReviewEdit)
                .clicked();
            }
        });
    });
    let rect = ui.available_rect_before_wrap().shrink(20.0);
    let clip = clip(ui, item);
    leave_other_videos(app, target);
    let Some(item) = app.pending.get_mut(selected) else {
        return;
    };
    if rect.is_positive() {
        if let Some(clip) = clip {
            play_clip(app, ui, rect, target, &clip);
        } else if let Some(image) = image(ui, item) {
            if let Ok(egui::load::TexturePoll::Ready { texture }) =
                image.load_for_size(ui.ctx(), rect.size())
            {
                let scale = (rect.width() / texture.size.x).min(rect.height() / texture.size.y);
                image.paint_at(
                    ui,
                    Rect::from_center_size(rect.center(), texture.size * scale),
                );
            } else {
                image.max_size(rect.size()).paint_at(ui, rect);
            }
        } else if matches!(item.item, Pending::Picture { .. }) {
            theme::paint_spinner(ui, rect, 24.0, palette.secondary);
        } else {
            let mut body = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::top_down(Align::Center)),
            );
            body.add_space((rect.height() / 2.0 - 65.0).max(0.0));
            let (icon, _) = body.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
            theme::paint_icon(&body, Icon::FileText, icon, 54.0, palette.secondary);
            body.add(egui::Label::new(egui::RichText::new(name).color(palette.text)).wrap());
            let size = match &item.item {
                Pending::Picture { .. } => None,
                Pending::File(path) | Pending::Document(path) => file_size(ui.ctx(), path),
            };
            if let Some(size) = size {
                body.label(egui::RichText::new(crate::util::bytes(size)).color(palette.secondary));
            }
        }
    }
    if edit {
        app.actions.push(Action::EditPicture(target));
    }
    if close {
        app.actions.push(Action::ClearPending);
    }
}

/// What the stage shows of a staged video, taken out of the attachment so the
/// player can be drawn beside it.
struct Clip {
    path: std::path::PathBuf,
    frame: Option<egui::TextureHandle>,
    /// `None` while the file is being looked at.
    found: Option<Preview>,
}

/// The staged video to show on the stage; `None` for anything else, and for a
/// video that could not be read, which shows as a file.
fn clip(ui: &egui::Ui, staged: &mut Staged) -> Option<Clip> {
    let frame = video_frame(ui, staged);
    let Pending::File(path) = &staged.item else {
        return None;
    };
    let found = match staged.video.as_ref()? {
        StagedVideo::Looking => None,
        StagedVideo::Found { preview, .. } => Some((**preview).clone()),
        StagedVideo::Unreadable => return None,
    };
    Some(Clip {
        path: path.clone(),
        frame,
        found,
    })
}

/// Pauses a staged video playing behind another attachment's preview.
fn leave_other_videos(app: &mut App, shown: crate::app::AttachmentId) {
    let shown = app.staged_video_key(shown);
    let left = app
        .video
        .message()
        .filter(|key| app.video.is_active() && *key != shown && app.stages_video(key))
        .zip(app.video.path())
        .map(|(key, path)| Action::PlayVideo {
            message: key.to_owned(),
            path: path.to_owned(),
        });
    app.actions.extend(left);
}

/// A staged video on the stage: its frame, played in place by a click with
/// the chats' own player, and under it what the other side will get.
fn play_clip(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    target: crate::app::AttachmentId,
    clip: &Clip,
) {
    let palette = app.palette;
    let locale = app.locale;
    let key = app.staged_video_key(target);
    let Some(found) = &clip.found else {
        theme::paint_spinner(ui, rect, 24.0, palette.secondary);
        return;
    };
    let note = route_note(found.route, locale);
    let words = if note.is_some() { 44.0 } else { 24.0 };
    let room = rect.with_max_y((rect.bottom() - words).max(rect.top()));
    let playing = app.video.status(&key);
    // The player pauses a clip it is not told is on screen.
    app.video.saw(&key);
    let frame = playing
        .as_ref()
        .and_then(|playing| playing.frame.as_ref())
        .or(clip.frame.as_ref());
    let shape = frame
        .map(egui::TextureHandle::resolution_vec2)
        .or_else(|| {
            (found.width > 0 && found.height > 0)
                .then(|| vec2(found.width as f32, found.height as f32))
        })
        .unwrap_or(vec2(16.0, 9.0));
    let scale = (room.width() / shape.x).min(room.height() / shape.y);
    let area = Rect::from_center_size(room.center(), shape * scale);
    match frame {
        Some(frame) => {
            ui.painter().image(
                frame.id(),
                area,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().rect_filled(area, 8.0, palette.surface_hover);
        }
    }
    let response = ui
        .interact(
            area,
            ui.scope_id().with(("staged-video", target)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .tab_stop(Stop::ReviewPlay);
    let label = crate::i18n::gettext(locale, "Play or pause the video");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label.as_ref())
    });
    theme::reveal_focus(&response);
    if response.clicked() {
        app.actions.push(Action::PlayVideo {
            message: key.clone(),
            path: clip.path.clone(),
        });
    }
    let disc = Rect::from_center_size(area.center(), Vec2::splat(64.0));
    match &playing {
        Some(playing) => {
            if playing.frame.is_none() {
                theme::paint_spinner(ui, disc, 28.0, Color32::WHITE);
            }
            let mut actions = Vec::new();
            super::conversation::video_controls(
                ui,
                &super::conversation::VideoControls {
                    player: &app.video,
                    locale,
                    accent: palette.accent,
                    expanded: false,
                    window: false,
                },
                &key,
                &clip.path,
                super::updates::controls_area(area, room),
                playing,
                &mut actions,
            );
            app.actions.append(&mut actions);
        }
        None => {
            ui.painter()
                .circle_filled(disc.center(), 32.0, Color32::from_black_alpha(150));
            theme::paint_icon(ui, Icon::Play, disc, 28.0, Color32::WHITE);
        }
    }
    let mut foot = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.with_min_y(room.bottom() + 6.0))
            .layout(Layout::top_down(Align::Center)),
    );
    foot.spacing_mut().item_spacing.y = 2.0;
    foot.add(
        egui::Label::new(
            RichText::new(details(found))
                .font(theme::tabular(fastframe_fonts::Weight::Regular, 13.0))
                .color(palette.text),
        )
        .truncate(),
    );
    if let Some(note) = note {
        foot.add(
            egui::Label::new(RichText::new(note).size(12.5).color(palette.secondary)).truncate(),
        );
    }
}

/// The size, length and weight a staged video arrives with, such as
/// "HD · 1280 × 720 · 0:12 · 8.1 MB". How heavy a converted one gets is known
/// only once it is made.
fn details(found: &Preview) -> String {
    let mut parts = Vec::new();
    if found.is_hd() {
        parts.push("HD".to_owned());
    }
    if found.width > 0 && found.height > 0 {
        parts.push(format!("{} × {}", found.width, found.height));
    }
    if let Some(seconds) = found.seconds {
        parts.push(crate::util::duration(seconds));
    }
    if found.route != Route::Converted {
        parts.push(crate::util::bytes(found.size));
    }
    parts.join(" · ")
}

/// What to know before sending, when the video does not go as it is.
fn route_note(route: Route, locale: crate::i18n::Locale) -> Option<std::borrow::Cow<'static, str>> {
    match route {
        Route::Original | Route::Rewrapped => None,
        Route::Converted => Some(crate::i18n::gettext(
            locale,
            "Converted to MP4 while sending, so it plays on every phone",
        )),
        Route::Document => Some(crate::i18n::gettext(
            locale,
            "Goes as a document: phones do not play this format in the chat",
        )),
    }
}

/// File inspection happens off the UI thread; only the selected file's answer is retained.
#[derive(Clone)]
struct FileSize {
    path: std::path::PathBuf,
    size: std::sync::Arc<std::sync::OnceLock<Option<u64>>>,
}

fn file_size(ctx: &egui::Context, path: &std::path::Path) -> Option<u64> {
    let key = super::pane_id("attachment-review-file-size");
    let current = ctx.data(|data| data.get_temp::<FileSize>(key));
    if let Some(current) = current.filter(|current| current.path == path) {
        return current.size.get().copied().flatten();
    }
    let size = std::sync::Arc::new(std::sync::OnceLock::new());
    ctx.data_mut(|data| {
        data.insert_temp(
            key,
            FileSize {
                path: path.to_owned(),
                size: size.clone(),
            },
        )
    });
    let path = path.to_owned();
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new()
        .name("attachment-info".into())
        .spawn(move || {
            let _ = size.set(std::fs::metadata(path).ok().map(|info| info.len()));
            ctx.request_repaint();
        });
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_staged_videos_line_says_what_arrives() {
        let found = |route, width, height, seconds| Preview {
            route,
            picture: None,
            width,
            height,
            seconds,
            size: 8_500_000,
        };
        assert_eq!(
            details(&found(Route::Original, 1280, 720, Some(12))),
            "HD · 1280 × 720 · 0:12 · 8.1 MB"
        );
        assert_eq!(
            details(&found(Route::Rewrapped, 480, 854, Some(75))),
            "480 × 854 · 1:15 · 8.1 MB"
        );
        assert_eq!(
            details(&found(Route::Converted, 1920, 1080, Some(12))),
            "HD · 1920 × 1080 · 0:12",
            "how heavy it gets is not known yet"
        );
        assert_eq!(
            details(&found(Route::Document, 0, 0, None)),
            "8.1 MB",
            "nothing is made up about a video that could not be measured"
        );
        let english = crate::i18n::Locale::English;
        assert!(route_note(Route::Original, english).is_none());
        assert!(route_note(Route::Converted, english).is_some());
        assert!(route_note(Route::Document, english).is_some());
    }
}
