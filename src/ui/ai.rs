//! The built-in AI's views (`docs/specs/ia-integrada.md`): its dialog, the
//! question asked before it first reads a chat, and its section of
//! Settings > AI assistants.

use crate::ai::{AiProvider, AiReply, AiTask};
use crate::app::App;
use crate::app::ai::{Answer, KeyStatus};
use crate::i18n::{Locale, gettext, ngettext};
use crate::model::{Action, AiAction, Chat};
use crate::theme::{self, Icon};

use super::settings::{account_toggle, section};
use super::widgets;

/// The most of an answer shown before it scrolls.
const ANSWER_HEIGHT: f32 = 360.0;
/// The height of a chat in the list of chats allowed.
const ROW_HEIGHT: f32 = 40.0;
/// The most of that list shown before it scrolls.
const LIST_HEIGHT: f32 = 5.5 * ROW_HEIGHT;

/// The id of the field the key is typed in, whose state the app wipes once
/// the key goes to the keyring.
pub(crate) fn key_field_id() -> egui::Id {
    super::pane_id("ai-key-field")
}

/// Whether the chat menus offer the built-in AI for `chat`: the account
/// has it on and the chat could ever be allowed.
pub(crate) fn offered(app: &App, chat: &Chat) -> bool {
    app.account().settings.ai.enabled && crate::mcp::policy::shareable(chat)
}

/// The dialog of a request: its task and chat, which provider answers, and
/// the answer, or a spinner while it comes.
pub(super) fn result(app: &mut App, ui: &mut egui::Ui) {
    let palette = app.palette;
    let locale = app.locale;
    let Some(view) = app.ai.view.as_ref() else {
        // Its request was dropped: nothing to show.
        app.actions.push(Action::CloseDialog);
        return;
    };
    let task = view.task;
    let input_cut = view.input_cut;
    let chat = view.chat.clone();
    let answer = view.answer.clone();
    let heading = gettext(locale, "{chat} · by {provider}")
        .replace("{chat}", &view.chat_title)
        .replace("{provider}", &view.provider);
    let provider = view.provider.clone();
    super::dialogs::title(ui, app, &task.title(locale));
    theme::paragraph(ui, heading, theme::regular(13.0), palette.secondary);
    ui.add_space(6.0);
    match answer {
        Answer::Waiting => {
            ui.horizontal(|ui| {
                theme::spinner(ui, 18.0, palette.accent);
                theme::text(
                    ui,
                    gettext(locale, "Waiting for {provider}…").replace("{provider}", &provider),
                    theme::regular(13.5),
                    palette.secondary,
                );
            });
            ui.add_space(8.0);
            if theme::pill_button(ui, &palette, &gettext(locale, "Cancel"), false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        }
        Answer::Failed(error) => {
            theme::paragraph(
                ui,
                error.said(locale, &provider),
                theme::regular(13.5),
                palette.text,
            );
            ui.add_space(8.0);
            if theme::pill_button(ui, &palette, &gettext(locale, "Close"), false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        }
        Answer::Done {
            reply: AiReply::Text(text),
            truncated,
        } => {
            answer_text(ui, app, &text);
            if input_cut {
                notice(
                    ui,
                    app,
                    &gettext(
                        locale,
                        "The message is longer than MultiZap sends: only its beginning was \
                         translated.",
                    ),
                );
            }
            if truncated {
                cut_short(ui, app);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if task == AiTask::SuggestReply {
                    let replace = !app.composer.trim().is_empty();
                    let label = if replace {
                        gettext(locale, "Replace the draft")
                    } else {
                        gettext(locale, "Use this reply")
                    };
                    if theme::pill_button(ui, &palette, &label, true).clicked() {
                        app.actions.push(Action::Ai(AiAction::UseReply));
                    }
                }
                if theme::soft_button(
                    ui,
                    &palette,
                    Some(Icon::Copy),
                    &gettext(locale, "Copy"),
                    false,
                )
                .clicked()
                {
                    app.actions.push(Action::CopyText(text.clone()));
                }
            });
            if task == AiTask::SuggestReply {
                theme::paragraph(
                    ui,
                    gettext(
                        locale,
                        "The reply goes into the message box. Read it and send it yourself.",
                    ),
                    theme::regular(12.5),
                    palette.secondary,
                );
            }
        }
        Answer::Done {
            reply: AiReply::Questions(questions),
            truncated,
        } => {
            if questions.is_empty() {
                theme::paragraph(
                    ui,
                    gettext(locale, "No questions are waiting for your answer."),
                    theme::regular(13.5),
                    palette.text,
                );
            }
            let here = app.open_chat.as_deref() == Some(chat.as_str());
            egui::ScrollArea::vertical()
                .id_salt("ai-questions")
                .max_height(ANSWER_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for question in &questions {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&question.text)
                                        .font(theme::regular(14.0))
                                        .color(palette.text),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                        if here
                            && theme::link(
                                ui,
                                gettext(locale, "Go to the message"),
                                theme::medium(13.0),
                                palette.link,
                            )
                            .clicked()
                        {
                            app.actions.push(Action::CloseDialog);
                            app.actions.push(Action::ScrollTo(question.message.clone()));
                        }
                        ui.add_space(8.0);
                    }
                });
            if truncated {
                cut_short(ui, app);
            }
            ui.add_space(4.0);
            if theme::pill_button(ui, &palette, &gettext(locale, "Close"), false).clicked() {
                app.actions.push(Action::CloseDialog);
            }
        }
    }
}

/// The answer's text, which can be swept and copied.
fn answer_text(ui: &mut egui::Ui, app: &App, text: &str) {
    let palette = app.palette;
    egui::ScrollArea::vertical()
        .id_salt("ai-answer")
        .max_height(ANSWER_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .font(theme::regular(14.0))
                        .color(palette.text),
                )
                .wrap()
                .selectable(true),
            );
        });
}

/// Says the answer above stops where the provider's length limit stopped
/// it, so the person does not take it for the whole.
fn cut_short(ui: &mut egui::Ui, app: &App) {
    notice(
        ui,
        app,
        &gettext(
            app.locale,
            "This answer was cut short: it reached the provider's length limit.",
        ),
    );
}

/// A short warning under the answer.
fn notice(ui: &mut egui::Ui, app: &App, text: &str) {
    ui.add_space(4.0);
    theme::paragraph(ui, text, theme::regular(12.5), app.palette.warning);
}

/// Asks before the built-in AI first reads a chat, naming who will read it.
pub(super) fn consent(app: &mut App, ui: &mut egui::Ui, asked: AiAction) {
    let palette = app.palette;
    let locale = app.locale;
    let chat = match &asked {
        AiAction::Start { chat, .. } | AiAction::Translate { chat, .. } => chat.clone(),
        _ => {
            app.actions.push(Action::CloseDialog);
            return;
        }
    };
    let name = app
        .chat(&chat)
        .map(|found| app.chat_title(found))
        .unwrap_or_default();
    // The host too for the OpenAI-compatible provider, whose name alone
    // does not say who will read the chat.
    let provider = app.settings.ai.recipient_name(locale);
    super::dialogs::title(ui, app, &gettext(locale, "Use AI in this chat?"));
    theme::paragraph(
        ui,
        gettext(
            locale,
            "MultiZap will send the messages of {chat} that each request needs to {provider}, \
             under your account with it and its terms. Nothing is sent until you ask, and \
             nothing is sent to WhatsApp.",
        )
        .replace("{chat}", &name)
        .replace("{provider}", &provider),
        theme::regular(13.0),
        palette.secondary,
    );
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if theme::pill_button(ui, &palette, &gettext(locale, "Allow in this chat"), true).clicked()
        {
            app.actions.push(Action::CloseDialog);
            app.actions.push(Action::Ai(AiAction::Allow {
                chat: chat.clone(),
                allowed: true,
            }));
            app.actions.push(Action::Ai(asked.clone()));
        }
        if theme::pill_button(ui, &palette, &gettext(locale, "Cancel"), false).clicked() {
            app.actions.push(Action::CloseDialog);
        }
    });
}

/// The built-in AI's section of Settings > AI assistants: the provider, its
/// model and key, and what this account lets it read.
pub(super) fn settings(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    section(ui, &palette, &gettext(locale, "Built-in AI"), |ui| {
        theme::paragraph(
            ui,
            gettext(
                locale,
                "Summarize a chat, suggest a reply, list the questions waiting for you or \
                 translate a message, with a provider you choose and your own key. Only what \
                 a request needs goes to that provider, only when you ask, and only from chats \
                 you allow. It never sends anything: you read a reply and send it yourself.",
            ),
            theme::regular(13.0),
            palette.secondary,
        );
        ui.add_space(8.0);
        provider_rows(ui, app);
        account_rows(ui, app);
    });
}

/// The provider, its model, its address and its key.
fn provider_rows(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    let chosen = app.settings.ai.provider;
    let needs = AiProvider::ALL
        .iter()
        .map(|provider| {
            theme::soft_button_width(ui, &provider.name(locale), false)
                + ui.spacing().item_spacing.x
        })
        .sum();
    widgets::setting_row_needing(
        ui,
        &palette,
        &gettext(locale, "Provider"),
        &gettext(
            locale,
            "Who answers. Each request goes to it over the internet.",
        ),
        needs,
        |ui| {
            // The row lays its control out from the right.
            for provider in AiProvider::ALL.into_iter().rev() {
                if theme::soft_button(
                    ui,
                    &palette,
                    None,
                    &provider.name(locale),
                    provider == chosen,
                )
                .clicked()
                    && provider != chosen
                {
                    app.settings.ai.provider = provider;
                    app.actions.push(Action::SettingsChanged);
                }
            }
        },
    );
    let model_help = match chosen {
        AiProvider::Anthropic => gettext(locale, "Starts with Claude Opus 5.5."),
        AiProvider::OpenAi => gettext(locale, "The name the server gives the model."),
        AiProvider::Gemini => gettext(locale, "The model's name, such as in Google AI Studio."),
    };
    widgets::setting_row(ui, &palette, &gettext(locale, "Model"), &model_help, |ui| {
        let response = ui.add(
            egui::TextEdit::singleline(app.settings.ai.model_mut(chosen))
                .font(theme::regular(13.0))
                .text_color(palette.text)
                .desired_width(220.0),
        );
        if response.changed() {
            app.actions.push(Action::SettingsChanged);
        }
    });
    if chosen == AiProvider::OpenAi {
        let valid = crate::ai::providers::origin(&app.settings.ai.openai_base_url).is_some();
        let help = if valid {
            gettext(
                locale,
                "OpenAI, OpenRouter, Groq, or a server on this computer such as Ollama or LM \
                 Studio.",
            )
        } else {
            gettext(
                locale,
                "Use https://, or http:// only for a server on this computer.",
            )
        };
        widgets::setting_row(ui, &palette, &gettext(locale, "Address"), &help, |ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut app.settings.ai.openai_base_url)
                    .font(theme::regular(13.0))
                    .text_color(if valid { palette.text } else { palette.danger })
                    .desired_width(220.0),
            );
            if response.changed() {
                app.actions.push(Action::SettingsChanged);
            }
        });
    }
    key_row(ui, app, chosen);
}

/// The chosen provider's key: typed once, saved to the keyring, then only
/// said to be there.
fn key_row(ui: &mut egui::Ui, app: &mut App, provider: AiProvider) {
    let palette = app.palette;
    let locale = app.locale;
    let held = app.settings.ai.has_key(provider);
    // One key changes at a time: while any is being saved or deleted, the
    // buttons wait, and the row says which key it is.
    let busy = app.ai.key_busy();
    let elsewhere = app
        .ai
        .key_status
        .clone()
        .filter(|status| busy && status.provider() != provider);
    let status = app
        .ai
        .key_status
        .clone()
        .filter(|status| status.provider() == provider);
    let help = match (&elsewhere, &status) {
        (Some(KeyStatus::Deleting(other)), _) => {
            gettext(locale, "Deleting the key for {provider}…")
                .replace("{provider}", &other.name(locale))
        }
        (Some(other), _) => gettext(locale, "Saving the key for {provider}…")
            .replace("{provider}", &other.provider().name(locale)),
        (None, status) => key_help(
            locale,
            provider,
            held,
            status.as_ref(),
            app.settings
                .ai
                .openai_key_elsewhere()
                .filter(|_| provider == AiProvider::OpenAi),
        ),
    };
    widgets::setting_row(ui, &palette, &gettext(locale, "API key"), &help, |ui| {
        if busy {
            ui.disable();
        }
        if held {
            if theme::soft_button(
                ui,
                &palette,
                Some(Icon::Trash),
                &gettext(locale, "Delete"),
                false,
            )
            .clicked()
                && !busy
            {
                app.actions.push(Action::Ai(AiAction::ForgetKey));
            }
            return;
        }
        // An OpenAI-compatible key is saved for an address, which must be a
        // valid one first.
        let addressed = provider != AiProvider::OpenAi
            || crate::ai::providers::origin(&app.settings.ai.openai_base_url).is_some();
        // The row lays its control out from the right: Save, then the field.
        let save = ui
            .add_enabled_ui(addressed, |ui| {
                theme::soft_button(ui, &palette, None, &gettext(locale, "Save"), false)
            })
            .inner
            .clicked();
        let response = ui.add(
            egui::TextEdit::singleline(&mut *app.ai.key_draft)
                .id(key_field_id())
                .password(true)
                .hint_text(gettext(locale, "Paste the key"))
                .font(theme::regular(13.0))
                .text_color(palette.text)
                .desired_width(160.0),
        );
        let entered =
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if (save || entered) && addressed && !busy && !app.ai.key_draft.trim().is_empty() {
            app.actions.push(Action::Ai(AiAction::SaveKey));
        }
    });
}

/// What the key row of `provider` says under its name, from how its last
/// change went (`status`), whether a key is `held` and, for the
/// OpenAI-compatible one, the other address it was saved for (`elsewhere`).
fn key_help(
    locale: Locale,
    provider: AiProvider,
    held: bool,
    status: Option<&KeyStatus>,
    elsewhere: Option<&str>,
) -> String {
    match status {
        Some(KeyStatus::Saving(_)) => gettext(locale, "Saving…").into_owned(),
        Some(KeyStatus::Deleting(_)) => gettext(locale, "Deleting…").into_owned(),
        Some(KeyStatus::Failed(_, error)) => {
            gettext(locale, "The OS keyring said: {error}").replace("{error}", error)
        }
        // Saved for another address, so it is not sent to this one.
        _ if held && elsewhere.is_some_and(|origin| !origin.is_empty()) => gettext(
            locale,
            "Saved for {address}, so it is not sent to this address. Delete it to save one \
             for this address.",
        )
        .replace("{address}", elsewhere.unwrap_or_default()),
        _ if held && elsewhere.is_some() => gettext(
            locale,
            "Saved for another address, so it is not sent to this one. Delete it to save one \
             for this address.",
        )
        .into_owned(),
        _ if held => gettext(locale, "Key saved in the OS keyring.").into_owned(),
        _ if !provider.needs_key() => gettext(
            locale,
            "Optional: a server on this computer may need none. Kept in the OS keyring.",
        )
        .into_owned(),
        _ => gettext(locale, "Kept in the OS keyring, never in MultiZap's files.").into_owned(),
    }
}

/// What this account lets the built-in AI read.
fn account_rows(ui: &mut egui::Ui, app: &mut App) {
    let palette = app.palette;
    let locale = app.locale;
    account_toggle(
        ui,
        app,
        &gettext(locale, "Use AI in this account"),
        &gettext(
            locale,
            "Offers the AI in this account's chat menus. Each chat asks before its first \
             request.",
        ),
        |settings| &mut settings.ai.enabled,
    );
    if !app.account().settings.ai.enabled {
        return;
    }
    let all = app.account().settings.ai.all_chats;
    account_toggle(
        ui,
        app,
        &gettext(locale, "Allow in every chat of this account"),
        &gettext(
            locale,
            "No question before a chat's first request. Locked chats are never read.",
        ),
        |settings| &mut settings.ai.all_chats,
    );
    if all {
        return;
    }
    let recipient = app.settings.ai.recipient();
    let allowed: Vec<(String, String)> = app
        .account()
        .settings
        .ai
        .allowed(&recipient)
        .iter()
        .filter_map(|id| app.chat(id))
        .filter(|chat| crate::mcp::policy::shareable(chat))
        .map(|chat| (chat.id.clone(), app.chat_title(chat)))
        .collect();
    theme::text(
        ui,
        allowed_count(locale, allowed.len()),
        theme::medium(13.5),
        palette.text,
    );
    ui.add_space(4.0);
    if allowed.is_empty() {
        theme::paragraph(
            ui,
            gettext(
                locale,
                "None yet. A chat is added when you allow it from its menu.",
            ),
            theme::regular(13.0),
            palette.secondary,
        );
        ui.add_space(8.0);
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("ai-allowed-chats")
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (id, title) in allowed {
                ui.horizontal(|ui| {
                    ui.set_min_height(ROW_HEIGHT);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&title)
                                .font(theme::regular(14.0))
                                .color(palette.text),
                        )
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::soft_button(ui, &palette, None, &gettext(locale, "Remove"), false)
                            .clicked()
                        {
                            app.actions.push(Action::Ai(AiAction::Allow {
                                chat: id.clone(),
                                allowed: false,
                            }));
                        }
                    });
                });
            }
        });
    ui.add_space(8.0);
}

fn allowed_count(locale: Locale, count: usize) -> String {
    ngettext(
        locale,
        "{} chat allowed",
        "{} chats allowed",
        u32::try_from(count).unwrap_or(u32::MAX),
    )
    .replace("{}", &count.to_string())
}
