//! Everyone on a message that shares several contacts, with the bubble's own
//! Chat and Add for each.

use egui::{Align, Layout, Rect, Sense, pos2, vec2};

use super::conversation::{
    shared_contact_buttons, shared_contact_id, shared_contact_number, shared_contacts,
};
use super::widgets;
use crate::app::App;
use crate::model::{Action, Content};
use crate::theme;

const ROW_HEIGHT: f32 = 56.0;
const AVATAR: f32 = 38.0;
/// The room the modal's frame and heading take from the window.
const INSET: f32 = 140.0;

pub fn show(app: &mut App, ui: &mut egui::Ui, chat: &str, message: &str) {
    let palette = app.palette;
    let contacts = app
        .conversations
        .get(chat)
        .and_then(|conversation| conversation.message(message))
        .and_then(|row| match &row.content {
            Content::Contact {
                display_name,
                vcard,
            } => Some(shared_contacts(vcard, display_name)),
            _ => None,
        });
    // Deleted for everyone meanwhile: there is nobody left to list.
    let Some(contacts) = contacts else {
        app.actions.push(Action::CloseDialog);
        return;
    };
    let heading = crate::i18n::ngettext(
        app.locale,
        "{count} contact",
        "{count} contacts",
        contacts.len() as u32,
    )
    .replace("{count}", &contacts.len().to_string());
    super::dialogs::title(ui, app, &heading);
    let height = (ui.ctx().content_rect().height() - INSET).clamp(ROW_HEIGHT, 420.0);
    egui::ScrollArea::vertical()
        .id_salt("shared-contacts")
        .max_height(height)
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
        .show_rows(ui, ROW_HEIGHT, contacts.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for index in range {
                let contact = &contacts[index];
                let id = contact.account.as_deref().map(shared_contact_id);
                let known = id.as_ref().is_some_and(|id| app.contacts.contains_key(id));
                // A stranger's picture is not asked for: the card is all
                // WhatsApp is known to have said about them.
                let picture = id
                    .as_deref()
                    .filter(|_| known)
                    .and_then(|id| app.avatar(id));
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                let face = Rect::from_center_size(
                    pos2(rect.left() + 4.0 + AVATAR / 2.0, rect.center().y),
                    egui::Vec2::splat(AVATAR),
                );
                widgets::paint_avatar(
                    ui,
                    &palette,
                    face,
                    &contact.name,
                    id.as_deref().unwrap_or(&contact.name),
                    picture.as_deref(),
                );
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("shared-contact", index))
                        .max_rect(rect)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                row.spacing_mut().item_spacing.x = 6.0;
                shared_contact_buttons(
                    &mut row,
                    &palette,
                    app.locale,
                    contact,
                    known,
                    &mut app.actions,
                );
                let left = face.right() + 10.0;
                let width = (row.min_rect().left() - 10.0 - left).max(0.0);
                let name = widgets::line(
                    ui,
                    &contact.name,
                    theme::medium(14.5),
                    palette.text,
                    width,
                    1,
                );
                let number = shared_contact_number(contact);
                if number.is_empty() || number == contact.name {
                    name.paint(
                        ui,
                        pos2(left, rect.center().y - name.size().y / 2.0),
                        palette.text,
                    );
                } else {
                    let number =
                        widgets::line(ui, &number, theme::regular(12.5), palette.dim, width, 1);
                    name.paint(ui, pos2(left, rect.top() + 10.0), palette.text);
                    number.paint(ui, pos2(left, rect.top() + 31.0), palette.dim);
                }
            }
        });
}
