//! Settings > AI assistants: the built-in AI's section
//! (`docs/specs/ia-integrada.md`, drawn by `ui::ai`), then the read-and-draft
//! MCP server's (`docs/specs/mcp.md` 5.2). That one says what the server
//! does and does not do, makes and revokes the access token, shows who is
//! connected, what the account on screen shares, and what assistants asked
//! of it.

use egui::{Rect, Sense, pos2, vec2};

use crate::app::App;
use crate::i18n::{Locale, gettext, ngettext};
use crate::mcp::policy;
use crate::model::{Action, McpAction, Page};
use crate::theme::{self, Icon};

use super::settings::{account_toggle, column, section};
use super::widgets;

/// The guide that explains connecting an assistant.
pub const GUIDE: &str = "https://dev-encrypted.github.io/multizap/ai-assistants/";

/// The height of a chat in the list of chats to share.
const ROW_HEIGHT: f32 = 48.0;
/// The most of the chat list shown before it scrolls.
const LIST_HEIGHT: f32 = 6.5 * ROW_HEIGHT;
/// The most of the access log shown before it scrolls.
const LOG_HEIGHT: f32 = 320.0;

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let locale = app.locale;
    let title = gettext(locale, "AI assistants");
    let back = gettext(locale, "Back to settings");
    column(
        app,
        ui,
        "assistants",
        &title,
        &back,
        Page::Settings,
        |ui, app| {
            super::ai::settings(ui, app);
            intro(ui, app);
            token(ui, app);
            connection(ui, app);
            account(ui, app);
            access_log(ui, app);
        },
    );
}

/// What assistants may and may not do, where what they read goes, and why
/// they only write drafts.
fn intro(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    // Under the built-in AI's section, this part needs its own heading.
    ui.add_space(12.0);
    theme::text(
        ui,
        gettext(locale, "AI clients on this computer").into_owned(),
        theme::bold(18.0),
        palette.text,
    );
    ui.add_space(8.0);
    for text in [
        gettext(
            locale,
            "Let an AI client on this computer, such as Claude Desktop or Claude Code, read \
             the chats you choose, search them, and write drafts into a chat's message box. \
             It cannot send anything: you read each draft and send it yourself. Reading \
             sends no read receipts.",
        ),
        gettext(
            locale,
            "What an assistant reads goes to the company that runs it, under its terms. \
             WhatsApp forbids automated messaging, which is why assistants only write drafts.",
        ),
    ] {
        theme::paragraph(ui, text, theme::regular(13.5), palette.secondary);
        ui.add_space(6.0);
    }
    if theme::link(
        ui,
        gettext(locale, "How to connect an assistant"),
        theme::medium(13.5),
        palette.link,
    )
    .on_hover_text(GUIDE)
    .clicked()
    {
        app.actions.push(Action::OpenUrl(GUIDE.to_owned()));
    }
    ui.add_space(4.0);
}

/// How an MCP client starts this server: this very executable, or the
/// Flatpak that holds it.
fn launch() -> (String, Vec<String>) {
    if let Ok(id) = std::env::var("FLATPAK_ID") {
        return (
            "flatpak".to_owned(),
            vec!["run".to_owned(), id, "mcp".to_owned()],
        );
    }
    let exe = std::env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| "multizap".to_owned());
    (exe, vec!["mcp".to_owned()])
}

/// Claude Desktop's configuration for this server, with `token`: written
/// out by hand to keep the order a person reads it in (`serde_json` sorts
/// keys), each value quoted as JSON.
pub fn desktop_config(token: &str) -> String {
    let (command, args) = launch();
    let quote = |text: &str| serde_json::Value::from(text).to_string();
    let args = args
        .iter()
        .map(|arg| quote(arg))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{{\n  \"mcpServers\": {{\n    \"multizap\": {{\n      \"command\": {},\n      \
         \"args\": [{args}],\n      \"env\": {{\n        {}: {}\n      }}\n    }}\n  }}\n}}",
        quote(&command),
        quote(crate::mcp::TOKEN_VARIABLE),
        quote(token),
    )
}

/// The command that adds this server to Claude Code, for the user rather
/// than a project, whose configuration may end up in git. The name comes
/// before `--env`, which takes every value up to `--`.
pub fn code_command(token: &str) -> String {
    let (command, args) = launch();
    format!(
        "claude mcp add multizap --transport stdio --scope user --env {}={token} -- \"{command}\" {}",
        crate::mcp::TOKEN_VARIABLE,
        args.join(" ")
    )
}

/// A block of text to copy, in a monospaced box, with its Copy button.
fn copyable(ui: &mut egui::Ui, app: &App, label: &str, hint: &str, text: &str) {
    let palette = app.palette;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        theme::text(ui, label, theme::semibold(13.5), palette.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Copy),
                &gettext(app.locale, "Copy"),
                false,
            )
            .clicked()
            {
                ui.ctx().copy_text(text.to_owned());
            }
        });
    });
    if !hint.is_empty() {
        theme::paragraph(ui, hint, theme::regular(12.5), palette.secondary);
    }
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(palette.surface)
        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .font(egui::FontId::monospace(12.0))
                        .color(palette.text),
                )
                .wrap()
                .selectable(true),
            );
        });
    ui.add_space(8.0);
}

/// The access token: made here, shown once, revoked here.
fn token(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    section(ui, &palette, &gettext(locale, "Access token"), |ui| {
        let made = app.settings.mcp_token_created;
        let fresh = app.mcp.fresh_token.as_ref().map(|token| token.0.clone());
        let has_token = app.settings.mcp_token_hash.is_some();
        let (label, description) = match (&fresh, has_token, made) {
            (Some(_), _, _) => (
                gettext(locale, "New token").into_owned(),
                gettext(
                    locale,
                    "Copy it now: MultiZap keeps only a fingerprint of it and cannot show it again.",
                ),
            ),
            (None, true, at) => (
                match at {
                    Some(at) => gettext(locale, "Made {when}")
                        .replace("{when}", &crate::util::moment_stamp(locale, at)),
                    None => gettext(locale, "In use").into_owned(),
                },
                gettext(
                    locale,
                    "Assistants that have it can connect. Make another to shut them out.",
                ),
            ),
            (None, false, _) => (
                gettext(locale, "No token").into_owned(),
                gettext(locale, "Make one to connect an assistant."),
            ),
        };
        widgets::setting_row(ui, &palette, &label, &description, |ui| {
            if has_token {
                if theme::pill_button(ui, &palette, &gettext(locale, "Revoke"), false).clicked() {
                    app.actions.push(Action::Mcp(McpAction::RevokeToken));
                }
                if theme::pill_button(ui, &palette, &gettext(locale, "Make another"), false)
                    .clicked()
                {
                    app.actions.push(Action::Mcp(McpAction::NewToken));
                }
            } else if theme::pill_button(ui, &palette, &gettext(locale, "Make a token"), true)
                .clicked()
            {
                app.actions.push(Action::Mcp(McpAction::NewToken));
            }
        });
        if let Some(token) = fresh {
            copyable(ui, app, &gettext(locale, "Token"), "", &token);
            copyable(
                ui,
                app,
                "Claude Desktop",
                &gettext(
                    locale,
                    "Add this to claude_desktop_config.json, then restart Claude Desktop.",
                ),
                &desktop_config(&token),
            );
            copyable(
                ui,
                app,
                "Claude Code",
                &gettext(locale, "Run this once in a terminal."),
                &code_command(&token),
            );
        }
    });
}

/// Who is connected, or why nobody can be.
fn connection(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let sharing = app
        .accounts
        .iter()
        .any(|account| account.settings.mcp.enabled);
    let mut lines: Vec<String> = Vec::new();
    match (app.settings.mcp_token_hash.is_some(), app.mcp.status()) {
        (false, _) => lines.push(gettext(locale, "Off: there is no access token.").into_owned()),
        (true, None) => lines.push(
            gettext(
                locale,
                "Assistants cannot connect: MultiZap could not open their connection. The log \
                 file says why.",
            )
            .into_owned(),
        ),
        (true, Some(status)) => {
            if !sharing {
                lines.push(
                    gettext(locale, "Waiting: no account shares its chats yet.").into_owned(),
                );
            } else if status.clients.is_empty() {
                lines.push(gettext(locale, "Waiting for an assistant to connect.").into_owned());
            }
            for client in &status.clients {
                lines.push(
                    gettext(locale, "Connected: {client}, since {when}")
                        .replace("{client}", &client.name)
                        .replace("{when}", &crate::util::moment_stamp(locale, client.since)),
                );
            }
            if let Some(at) = status.last_refused {
                lines.push(
                    gettext(
                        locale,
                        "A connection with a wrong or old token was refused {when}.",
                    )
                    .replace("{when}", &crate::util::moment_stamp(locale, at)),
                );
            }
        }
    }
    section(ui, &palette, &gettext(locale, "Connection"), |ui| {
        for line in lines {
            theme::paragraph(ui, line, theme::regular(13.5), palette.text);
            ui.add_space(10.0);
        }
    });
}

/// What the account on screen shares, and with which capabilities.
fn account(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let title = gettext(locale, "This account: {name}")
        .replace("{name}", &app.account().display_label(locale));
    section(ui, &palette, &title, |ui| {
        account_toggle(
            ui,
            app,
            &gettext(locale, "Allow AI assistants"),
            &gettext(
                locale,
                "Assistants may use this account's chats as set below. Off, they cannot even \
                 see it.",
            ),
            |settings| &mut settings.mcp.enabled,
        );
        if !app.account().settings.mcp.enabled {
            return;
        }
        account_toggle(
            ui,
            app,
            &gettext(locale, "Read messages"),
            &gettext(
                locale,
                "Read the shared chats' messages, members and drafts.",
            ),
            |settings| &mut settings.mcp.read,
        );
        // A search hands back the messages it finds, so it is offered only
        // while reading is allowed.
        if app.account().settings.mcp.read {
            account_toggle(
                ui,
                app,
                &gettext(locale, "Search messages"),
                &gettext(locale, "Search the shared chats in MultiZap's archive."),
                |settings| &mut settings.mcp.search,
            );
        }
        account_toggle(
            ui,
            app,
            &gettext(locale, "Write drafts"),
            &gettext(
                locale,
                "Put a draft in a shared chat's message box. Only you can send it.",
            ),
            |settings| &mut settings.mcp.draft,
        );
        scope(ui, app);
    });
}

/// Every chat, or only those chosen, and the list to choose them from.
fn scope(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let all_chats = app.account().settings.mcp.all_chats;
    let chosen = {
        let coverage = app.account().settings.mcp.coverage();
        app.chats
            .iter()
            .filter(|chat| coverage.covers(chat))
            .count()
    };
    let description = if all_chats {
        gettext(
            locale,
            "Every chat but locked ones. Locked chats are never shared.",
        )
        .into_owned()
    } else {
        ngettext(
            locale,
            "{} chat chosen. Locked chats are never shared.",
            "{} chats chosen. Locked chats are never shared.",
            u32::try_from(chosen).unwrap_or(u32::MAX),
        )
        .replace("{}", &chosen.to_string())
    };
    widgets::setting_row(
        ui,
        &palette,
        &gettext(locale, "Chats"),
        &description,
        |ui| {
            if theme::soft_button(ui, &palette, None, &gettext(locale, "Chosen"), !all_chats)
                .clicked()
                && all_chats
            {
                app.actions.push(Action::Mcp(McpAction::ShareAll(false)));
            }
            if theme::soft_button(ui, &palette, None, &gettext(locale, "All"), all_chats).clicked()
                && !all_chats
            {
                app.actions.push(Action::Mcp(McpAction::ShareAll(true)));
            }
        },
    );
    if all_chats {
        return;
    }
    let width = ui.available_width();
    widgets::search_field(
        ui,
        locale,
        &palette,
        super::pane_id("assistants-chat-filter"),
        &mut app.mcp.chat_filter,
        &gettext(locale, "Search chats"),
        width,
    );
    ui.add_space(6.0);
    let needle = crate::util::search_key(app.mcp.chat_filter.trim());
    let mut chats: Vec<(String, String, bool)> = {
        let coverage = app.account().settings.mcp.coverage();
        app.chats
            .iter()
            .filter(|chat| policy::shareable(chat))
            .map(|chat| (chat, app.chat_title(chat)))
            .filter(|(_, title)| needle.is_empty() || app.name_matches(title, &needle))
            .map(|(chat, title)| (chat.id.clone(), title, coverage.covers(chat)))
            .collect()
    };
    // The chosen first, then by name, so what is shared stays in view.
    chats.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    if chats.is_empty() {
        theme::paragraph(
            ui,
            gettext(locale, "No chats match."),
            theme::regular(13.0),
            palette.secondary,
        );
        ui.add_space(10.0);
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("assistants-chats")
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Rows touch, so the list's height ends half way down one and
            // shows there is more.
            ui.spacing_mut().item_spacing.y = 0.0;
            for (id, title, chosen) in chats {
                chat_row(app, ui, &id, &title, chosen);
            }
        });
    ui.add_space(10.0);
}

/// One chat with its check box. The row and the box both choose.
fn chat_row(app: &mut App, ui: &mut egui::Ui, id: &str, title: &str, chosen: bool) {
    let palette = app.palette;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    theme::reveal_focus(&response);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), chosen, title)
    });
    let mut toggled = false;
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            widgets::dialog_row_highlight(ui, rect, palette.surface_hover);
        }
        let check = Rect::from_center_size(
            pos2(rect.right() - 18.0, rect.center().y),
            egui::Vec2::splat(20.0),
        );
        toggled = widgets::round_check(ui, &palette, check, id, chosen, true, title);
        let avatar = Rect::from_center_size(
            pos2(rect.left() + 20.0, rect.center().y),
            egui::Vec2::splat(34.0),
        );
        let picture = app.avatar(id);
        widgets::paint_avatar(ui, &palette, avatar, title, id, picture.as_deref());
        let line = widgets::line(
            ui,
            title,
            theme::medium(14.0),
            palette.text,
            rect.width() - 90.0,
            1,
        );
        line.paint(
            ui,
            pos2(rect.left() + 46.0, rect.center().y - line.size().y / 2.0),
            palette.text,
        );
    }
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        || toggled
    {
        app.actions.push(Action::Mcp(McpAction::Choose {
            chat: id.to_owned(),
            chosen: !chosen,
        }));
    }
}

/// What assistants asked of the account on screen: when, who, which tool,
/// which chat and how it went, never what they read.
fn access_log(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let account = app.account().id.clone();
    if app.mcp.log_wanted(&account) {
        app.actions.push(Action::Mcp(McpAction::RefreshLog));
    }
    let rows: Vec<(String, String)> = app
        .mcp
        .log_shown(&account, crate::util::now())
        .into_iter()
        .map(|row| {
            let chat = row.chat.as_deref().map(|id| log_chat(app, locale, id));
            let head = format!(
                "{}  {}",
                crate::util::moment_stamp(locale, row.at),
                row.client
            );
            let mut detail = row.tool.clone();
            if let Some(chat) = chat {
                detail.push_str(": ");
                detail.push_str(&chat);
            }
            if row.outcome != "ok" {
                detail.push_str(&format!(" ({})", row.outcome));
            } else if row.items > 0 {
                detail.push_str(&format!(" ({})", row.items));
            }
            (head, detail)
        })
        .collect();
    section(ui, &palette, &gettext(locale, "Access log"), |ui| {
        widgets::setting_row(
            ui,
            &palette,
            &gettext(locale, "Recent requests"),
            &gettext(
                locale,
                "What assistants asked of this account in the last 30 days, never what they read.",
            ),
            |ui| {
                if ui
                    .add_enabled_ui(!rows.is_empty(), |ui| {
                        theme::pill_button(ui, &palette, &gettext(locale, "Clear log"), false)
                    })
                    .inner
                    .clicked()
                {
                    app.actions.push(Action::Mcp(McpAction::ClearLog));
                }
            },
        );
        if rows.is_empty() {
            theme::paragraph(
                ui,
                gettext(locale, "Nothing yet."),
                theme::regular(13.0),
                palette.secondary,
            );
            ui.add_space(10.0);
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("assistants-log")
            .max_height(LOG_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (head, detail) in rows {
                    theme::text(ui, head, theme::regular(12.5), palette.secondary);
                    theme::text(ui, detail, theme::regular(13.5), palette.text);
                    ui.add_space(8.0);
                }
            });
        ui.add_space(6.0);
    });
}

/// A chat as the log names it: its title today, or nothing that gives a
/// locked chat away.
fn log_chat(app: &App, locale: Locale, id: &str) -> String {
    match app.chat(id) {
        Some(chat) if chat.locked => gettext(locale, "Locked chat").into_owned(),
        Some(chat) => app.chat_title(chat),
        None => app.display_name(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snippets_start_this_executable_with_the_token() {
        let token = "mzp_a\"b";
        let config: serde_json::Value = serde_json::from_str(&desktop_config(token)).unwrap();
        let server = &config["mcpServers"]["multizap"];
        let exe = std::env::current_exe().unwrap();
        assert_eq!(server["command"], exe.display().to_string());
        assert_eq!(server["args"], serde_json::json!(["mcp"]));
        assert_eq!(server["env"][crate::mcp::TOKEN_VARIABLE], token);
        let command = code_command("mzp_x");
        assert!(
            command.starts_with("claude mcp add multizap "),
            "the name comes before --env: {command}"
        );
        assert!(
            command.ends_with(&format!("-- \"{}\" mcp", exe.display())),
            "{command}"
        );
        assert!(command.contains(" --scope user --env MULTIZAP_MCP_TOKEN=mzp_x -- "));
    }
}
