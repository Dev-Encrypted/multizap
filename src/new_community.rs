//! Creating a WhatsApp Community from the Communities tab: the dialog's own
//! state (the name, the description, the groups picked to join it) and what
//! can go wrong.
//!
//! The dialog draws from [`Draft`] and pushes `Action`s; `App` applies them
//! here, sends `Command::CreateCommunity`, and selects the community once the
//! worker answers with `Event::CommunityCreated`.

use crate::i18n::Locale;
use crate::model::{Chat, ChatId, CommunityInfo, GROUP_DESCRIPTION_LIMIT, GROUP_NAME_LIMIT};
use crate::new_group::Step;

/// Where the New community dialog is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// The community's name and, optionally, its description.
    #[default]
    Naming,
    /// Groups we run that may join it, all optional.
    Linking,
}

/// A community being put together in the New community dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub stage: Stage,
    /// The name being typed, the view's own field.
    pub name: String,
    /// The description being typed, the view's own field.
    pub description: String,
    /// The groups picked to join the community, in the order picked.
    pub groups: Vec<ChatId>,
    /// Whether the community was asked for and WhatsApp has not answered yet.
    pub creating: bool,
    /// Whether WhatsApp did not answer in time and the communities are being
    /// read again to learn whether it made the community anyway. Create
    /// waits for that, so a community is not made twice.
    pub checking: bool,
}

impl Draft {
    /// The name as it is sent: trimmed.
    pub fn subject(&self) -> &str {
        self.name.trim()
    }

    /// The description as it is sent: trimmed, and `None` when blank.
    pub fn about(&self) -> Option<&str> {
        Some(self.description.trim()).filter(|text| !text.is_empty())
    }

    /// Why the draft cannot be sent yet, if anything stops it. The limits
    /// are whatsapp-rust's, counted in characters as it counts them.
    pub fn problem(&self) -> Option<Failure> {
        if self.subject().is_empty() {
            Some(Failure::NoName)
        } else if self.subject().chars().count() > GROUP_NAME_LIMIT {
            Some(Failure::NameTooLong)
        } else if self
            .about()
            .is_some_and(|text| text.chars().count() > GROUP_DESCRIPTION_LIMIT)
        {
            Some(Failure::DescriptionTooLong)
        } else {
            None
        }
    }

    /// Next is offered once the name is one WhatsApp takes.
    pub fn can_advance(&self) -> bool {
        self.stage == Stage::Naming && !self.creating && self.problem().is_none()
    }

    pub fn advance(&mut self) {
        if self.can_advance() {
            self.stage = Stage::Linking;
        }
    }

    /// Back from the groups returns to the name, and from the name closes
    /// the dialog. Nothing moves while WhatsApp is creating the community.
    pub fn back(&mut self) -> Step {
        if self.creating {
            return Step::Stay;
        }
        match self.stage {
            Stage::Linking => {
                self.stage = Stage::Naming;
                Step::Stay
            }
            Stage::Naming => Step::Leave,
        }
    }

    /// Picks a group, or lets it go.
    pub fn toggle(&mut self, id: &str) {
        if self.creating {
            return;
        }
        if let Some(index) = self.groups.iter().position(|group| group == id) {
            self.groups.remove(index);
        } else {
            self.groups.push(id.to_owned());
        }
    }

    pub fn picked(&self, id: &str) -> bool {
        self.groups.iter().any(|group| group == id)
    }

    /// Whether Create is offered: from the groups, which may be none.
    pub fn can_create(&self) -> bool {
        self.stage == Stage::Linking && !self.creating && !self.checking && self.problem().is_none()
    }
}

/// Whether `chat` may join a new community: a group we are an admin of,
/// not hidden by chat lock, and in no community yet, neither as one of its
/// groups nor as a community itself. `communities` are the account's known
/// ones, whose group lists can name a group before its metadata does.
pub fn linkable(chat: &Chat, communities: &[CommunityInfo]) -> bool {
    chat.can_manage_group()
        && !chat.locked
        && !chat.is_parent_group
        && !chat.is_default_sub_group
        && chat.parent_group_jid.is_none()
        && !communities.iter().any(|community| {
            community.id == chat.id
                || community
                    .subgroups
                    .iter()
                    .any(|subgroup| subgroup.id == chat.id)
        })
}

/// Why a community was not created, in the terms the window explains it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NoName,
    NameTooLong,
    DescriptionTooLong,
    /// There is no link to WhatsApp.
    Offline,
    /// WhatsApp did not answer in time; the community may still have been
    /// made, so the communities are read again before another try.
    Timeout,
    /// Anything else.
    Failed,
}

impl Failure {
    /// A short name for the log, never anything about the community.
    pub fn kind(self) -> &'static str {
        match self {
            Self::NoName => "no name",
            Self::NameTooLong => "name too long",
            Self::DescriptionTooLong => "description too long",
            Self::Offline => "offline",
            Self::Timeout => "timeout",
            Self::Failed => "failed",
        }
    }

    /// What the toast says. Literal calls, so xgettext extracts each.
    pub fn message(self, locale: Locale) -> String {
        use crate::i18n::gettext;
        match self {
            Self::NoName => gettext(locale, "Enter a name for the community.").into_owned(),
            Self::NameTooLong => gettext(
                locale,
                "A community name can have at most {count} characters.",
            )
            .replace("{count}", &GROUP_NAME_LIMIT.to_string()),
            Self::DescriptionTooLong => gettext(
                locale,
                "A community description can have at most {count} characters.",
            )
            .replace("{count}", &GROUP_DESCRIPTION_LIMIT.to_string()),
            Self::Offline => {
                gettext(locale, "Connect to WhatsApp to create a community.").into_owned()
            }
            Self::Timeout => gettext(
                locale,
                "WhatsApp did not answer in time. Checking whether the community was created…",
            )
            .into_owned(),
            Self::Failed => {
                gettext(locale, "Could not create the community. Try again.").into_owned()
            }
        }
    }
}

/// A community WhatsApp created, as the window hears of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub community: ChatId,
    /// The groups picked that did not join it, by chat id.
    pub unlinked: Vec<ChatId>,
    /// Whether WhatsApp made the community but refused its description, a
    /// request of its own after the community exists.
    pub description_failed: bool,
}

/// What the window says after creating a community some groups could not
/// join.
pub fn unlinked_message(locale: Locale, names: &[String]) -> String {
    crate::i18n::gettext(locale, "{names} could not be added to the community.")
        .replace("{names}", &names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CommunitySubgroup;

    fn named(name: &str) -> Draft {
        Draft {
            name: name.into(),
            ..Draft::default()
        }
    }

    #[test]
    fn next_needs_a_name_and_back_steps_out_one_stage_at_a_time() {
        let mut draft = Draft::default();
        assert_eq!(draft.problem(), Some(Failure::NoName));
        assert!(!draft.can_advance());
        draft.name = "   ".into();
        assert!(!draft.can_advance(), "a blank name is no name");
        draft.name = " Book lovers ".into();
        assert!(draft.can_advance());
        assert!(!draft.can_create(), "Create is the second step's");
        draft.advance();
        assert_eq!(draft.stage, Stage::Linking);
        assert_eq!(draft.subject(), "Book lovers");
        assert!(draft.can_create(), "no group is needed");
        assert_eq!(draft.back(), Step::Stay);
        assert_eq!(draft.stage, Stage::Naming);
        assert_eq!(draft.name, " Book lovers ", "the name is kept");
        assert_eq!(draft.back(), Step::Leave);
    }

    #[test]
    fn the_limits_are_whatsapps_in_characters() {
        let mut draft = named(&"é".repeat(GROUP_NAME_LIMIT));
        assert_eq!(draft.problem(), None, "counted in characters, not bytes");
        draft.name.push('é');
        assert_eq!(draft.problem(), Some(Failure::NameTooLong));
        let mut draft = named("Club");
        draft.description = format!("  {}  ", "x".repeat(GROUP_DESCRIPTION_LIMIT));
        assert_eq!(draft.problem(), None, "the description is trimmed first");
        draft.description.insert(3, 'x');
        assert_eq!(draft.problem(), Some(Failure::DescriptionTooLong));
        assert!(!draft.can_advance());
        draft.description = " \n ".into();
        assert_eq!(draft.about(), None, "a blank description is none");
    }

    #[test]
    fn groups_are_picked_and_let_go_but_not_while_creating() {
        let mut draft = named("Club");
        draft.advance();
        draft.toggle("1@g.us");
        draft.toggle("2@g.us");
        assert!(draft.picked("1@g.us"));
        draft.toggle("1@g.us");
        assert_eq!(draft.groups, ["2@g.us"]);
        draft.creating = true;
        draft.toggle("2@g.us");
        assert_eq!(draft.groups, ["2@g.us"]);
        assert!(!draft.can_create(), "Create is not offered twice");
        draft.creating = false;
        draft.checking = true;
        assert!(
            !draft.can_create(),
            "nor while the list says whether WhatsApp made it"
        );
        draft.checking = false;
        assert!(draft.can_create());
        draft.creating = true;
        assert_eq!(draft.back(), Step::Stay);
        assert_eq!(draft.stage, Stage::Linking);
    }

    /// Only groups we run and that no community holds may join.
    #[test]
    fn only_groups_we_run_outside_any_community_may_join() {
        let group = |id: &str| {
            let mut chat = Chat::new(id.into(), "Group".into());
            chat.admin = true;
            chat
        };
        let ours = group("1@g.us");
        let mut member = group("2@g.us");
        member.admin = false;
        let mut left = group("3@g.us");
        left.left = true;
        let mut locked = group("4@g.us");
        locked.locked = true;
        let mut linked = group("5@g.us");
        linked.parent_group_jid = Some("9@g.us".into());
        let listed = group("6@g.us");
        let parent = group("9@g.us");
        let mut person = Chat::new("15550000001@s.whatsapp.net".into(), "Ada".into());
        person.admin = true;
        let communities = [CommunityInfo {
            id: "9@g.us".into(),
            subgroups: vec![CommunitySubgroup {
                id: "6@g.us".into(),
                ..Default::default()
            }],
            ..Default::default()
        }];
        assert!(linkable(&ours, &communities));
        for chat in [&member, &left, &locked, &linked, &listed, &parent, &person] {
            assert!(!linkable(chat, &communities), "{}", chat.id);
        }
    }

    #[test]
    fn failures_read_as_plain_reasons() {
        let limit = Failure::NameTooLong.message(Locale::English);
        assert!(limit.contains(&GROUP_NAME_LIMIT.to_string()), "{limit}");
        let limit = Failure::DescriptionTooLong.message(Locale::English);
        assert!(
            limit.contains(&GROUP_DESCRIPTION_LIMIT.to_string()),
            "{limit}"
        );
        // WhatsApp may have made it: another try waits for the list.
        let unanswered = Failure::Timeout.message(Locale::English);
        assert!(!unanswered.contains("try again"), "{unanswered}");
        assert_eq!(
            unlinked_message(Locale::English, &["Family".into(), "Book club".into()]),
            "Family, Book club could not be added to the community."
        );
    }
}
