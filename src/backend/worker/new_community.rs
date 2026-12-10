//! Creating a community from the Communities tab.
//!
//! `create_community` asks whatsapp-rust's `community().create` on a task of
//! its own, with the library's and WhatsApp Web's defaults, then links the
//! groups picked with `link_subgroups`, which answers group by group. Making a
//! community is not atomic: its description is a request of its own once the
//! community exists, so a refused description is reported beside the
//! community, never as a failure that would invite making it twice.
//! `community_created` files the community as a refresh would, so the window
//! can select it at once, and then reads the communities from WhatsApp again.

use super::*;
use crate::backend::CreatedCommunity;
use crate::model::{CommunityInfo, CommunitySubgroup};
use crate::new_community::{Created, Failure, linkable};
use whatsapp_rust::{CommunityError, CreateCommunityOptions, GroupDescription, GroupError};

impl Worker {
    /// Creates a community called `name` and links `groups` to it.
    pub(super) fn create_community(
        &mut self,
        request: u64,
        name: String,
        description: Option<String>,
        groups: Vec<ChatId>,
    ) {
        let refuse = |worker: &mut Self, failure: Failure| {
            log::warn!("could not create a community ({})", failure.kind());
            worker.emit(Event::CommunityCreated {
                request,
                result: Err(failure),
            });
        };
        let name = name.trim().to_owned();
        if name.is_empty() {
            return refuse(self, Failure::NoName);
        }
        let Ok(mut options) = CreateCommunityOptions::new(name.clone()) else {
            return refuse(self, Failure::NameTooLong);
        };
        let description = description
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        if let Some(text) = &description {
            match GroupDescription::new(text.clone()) {
                Ok(valid) => options = options.with_description(valid),
                Err(_) => return refuse(self, Failure::DescriptionTooLong),
            }
        }
        let Some(client) = self.client.clone() else {
            return refuse(self, Failure::Offline);
        };
        let (picked, mut unlinked) = self.linkable_groups(groups);
        log::info!("creating a community with {} groups to link", picked.len());
        let session = self.account_session;
        let commands = self.commands.clone();
        let waker = self.waker.clone();
        tokio::spawn(async move {
            let (jid, description_failed) = match client.community().create(options).await {
                Ok(created) => (created.metadata.id, false),
                Err(CommunityError::ConfigurationFailed { created_jid, .. }) => {
                    log::warn!("created a community, but not its description");
                    (created_jid, true)
                }
                Err(error) => {
                    let _ = commands.send(Command::CommunityCreated {
                        session,
                        request,
                        result: Err(failure_of(&error)),
                    });
                    waker.wake();
                    return;
                }
            };
            let mut linked = Vec::new();
            if !picked.is_empty() {
                let jids: Vec<Jid> = picked.iter().map(|(_, group)| group.clone()).collect();
                match client.community().link_subgroups(&jid, &jids).await {
                    Ok(answer) => {
                        for (id, group) in picked {
                            let group = group.to_non_ad_string();
                            if answer
                                .linked_jids
                                .iter()
                                .any(|done| done.to_non_ad_string() == group)
                            {
                                linked.push(id);
                            } else {
                                unlinked.push(id);
                            }
                        }
                    }
                    Err(_) => {
                        log::warn!("could not link groups to a new community");
                        unlinked.extend(picked.into_iter().map(|(id, _)| id));
                    }
                }
            }
            let _ = commands.send(Command::CommunityCreated {
                session,
                request,
                result: Ok(CreatedCommunity {
                    community: jid.to_string(),
                    name,
                    description: description.filter(|_| !description_failed),
                    linked,
                    unlinked,
                    description_failed,
                }),
            });
            waker.wake();
        });
    }

    /// The groups picked that may join a new community, each once with its
    /// JID, and the rest: groups we no longer run, or that a community
    /// already holds, are not sent and are reported as not added.
    fn linkable_groups(&self, groups: Vec<ChatId>) -> (Vec<(ChatId, Jid)>, Vec<ChatId>) {
        let communities = self.archive.communities().unwrap_or_else(|error| {
            log::warn!("could not list communities: {error}");
            Vec::new()
        });
        let mut picked: Vec<(ChatId, Jid)> = Vec::new();
        let mut refused: Vec<ChatId> = Vec::new();
        for id in groups {
            if picked.iter().any(|(seen, _)| *seen == id) || refused.contains(&id) {
                continue;
            }
            let chat = self.archive.chat(&id).ok().flatten();
            match (chat, Self::jid_of(&id)) {
                (Some(chat), Some(jid)) if linkable(&chat, &communities) => picked.push((id, jid)),
                _ => refused.push(id),
            }
        }
        (picked, refused)
    }

    /// Files a community WhatsApp created, tells the window, and reads the
    /// communities again, which adds its Announcements group.
    pub(super) fn community_created(
        &mut self,
        session: u64,
        request: u64,
        result: Result<CreatedCommunity, Failure>,
    ) {
        // An answer for an account since unlinked is not this one's.
        if session != self.account_session {
            return;
        }
        let created = match result {
            Ok(created) => created,
            Err(failure) => {
                log::warn!("could not create a community ({})", failure.kind());
                self.emit(Event::CommunityCreated {
                    request,
                    result: Err(failure),
                });
                return;
            }
        };
        log::info!(
            "created a community; {} of the groups picked were not added",
            created.unlinked.len()
        );
        self.file_community(&created);
        self.emit(Event::CommunityCreated {
            request,
            result: Ok(Created {
                community: created.community,
                unlinked: created.unlinked,
                description_failed: created.description_failed,
            }),
        });
        self.refresh_communities();
    }

    /// Adds the new community to the archive's communities with the groups
    /// that joined it, as a refresh would, and shows the window.
    fn file_community(&mut self, created: &CreatedCommunity) {
        let known = match self.archive.communities() {
            Ok(known) => known,
            Err(error) => {
                // Saving without the others would drop them.
                log::warn!("could not file a new community: {error}");
                return;
            }
        };
        let subgroups = created
            .linked
            .iter()
            .map(|id| {
                let chat = self.archive.chat(id).ok().flatten();
                CommunitySubgroup {
                    id: id.clone(),
                    name: chat
                        .as_ref()
                        .map(|chat| chat.name.clone())
                        .unwrap_or_default(),
                    participant_count: chat
                        .and_then(|chat| u32::try_from(chat.participants.len()).ok())
                        .filter(|count| *count > 0),
                    ..Default::default()
                }
            })
            .collect();
        // The others keep the groups they had (`false`); the new one has
        // exactly those that joined it.
        let mut snapshot: Vec<(CommunityInfo, bool)> = known
            .into_iter()
            .filter(|community| community.id != created.community)
            .map(|community| (community, false))
            .collect();
        snapshot.push((
            CommunityInfo {
                id: created.community.clone(),
                name: created.name.clone(),
                description: created.description.clone(),
                participant_count: None,
                subgroups,
            },
            true,
        ));
        if let Err(error) = self.archive.save_communities(&snapshot) {
            log::warn!("could not file a new community: {error}");
        }
        self.emit_chats();
    }
}

/// What a failed `community().create` comes to, in the window's terms.
fn failure_of(error: &CommunityError) -> Failure {
    use whatsapp_rust::IqError;
    let (CommunityError::Iq(iq) | CommunityError::Group(GroupError::Iq(iq))) = error else {
        return Failure::Failed;
    };
    match iq {
        IqError::Timeout => Failure::Timeout,
        IqError::NotConnected
        | IqError::Disconnected(_)
        | IqError::Socket(_)
        | IqError::ClientState(_)
        | IqError::InternalChannelClosed => Failure::Offline,
        _ => Failure::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> (Worker, std::sync::mpsc::Receiver<Event>) {
        let (worker, events, _commands, _wa) = super::super::receipt_tests::worker();
        (worker, events)
    }

    fn answers(events: &std::sync::mpsc::Receiver<Event>) -> Vec<(u64, Result<Created, Failure>)> {
        events
            .try_iter()
            .filter_map(|event| match event {
                Event::CommunityCreated { request, result } => Some((request, result)),
                _ => None,
            })
            .collect()
    }

    fn create(name: &str, description: Option<&str>) -> Command {
        Command::CreateCommunity {
            request: 7,
            name: name.into(),
            description: description.map(str::to_owned),
            groups: vec!["120363000000000001@g.us".into()],
        }
    }

    /// Nothing reaches WhatsApp without a name and a description it takes,
    /// and without a link the window hears so at once.
    #[tokio::test]
    async fn a_community_needs_a_name_and_the_link() {
        let (mut worker, events) = worker();
        let long_name = "x".repeat(crate::model::GROUP_NAME_LIMIT + 1);
        let long_about = "x".repeat(crate::model::GROUP_DESCRIPTION_LIMIT + 1);
        for (command, failure) in [
            (create("  ", None), Failure::NoName),
            (create(&long_name, None), Failure::NameTooLong),
            (
                create("Readers", Some(&long_about)),
                Failure::DescriptionTooLong,
            ),
            (create(" Readers ", Some("  ")), Failure::Offline),
            (create("Readers", Some("Books")), Failure::Offline),
        ] {
            worker.handle_command(command).await;
            assert_eq!(answers(&events), [(7, Err(failure))]);
        }
    }

    /// Only the groups we run outside any community are sent, each once.
    #[tokio::test]
    async fn only_groups_we_run_outside_communities_are_linked() {
        let (worker, _events) = worker();
        let ours = "120363000000000001@g.us";
        let theirs = "120363000000000002@g.us";
        let taken = "120363000000000003@g.us";
        let unknown = "120363000000000004@g.us";
        for id in [ours, theirs, taken] {
            worker.archive.ensure_chat(id, "Group").unwrap();
        }
        worker.archive.set_group_rights(ours, true, true).unwrap();
        worker
            .archive
            .set_group_rights(theirs, true, false)
            .unwrap();
        worker.archive.set_group_rights(taken, true, true).unwrap();
        worker
            .archive
            .set_group_community_meta(taken, Some("120363000000000009@g.us"), false, false)
            .unwrap();
        let (picked, refused) = worker.linkable_groups(
            [ours, theirs, ours, taken, unknown]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        );
        assert_eq!(
            picked.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [ours]
        );
        assert_eq!(refused, [theirs, taken, unknown]);
    }

    /// The answer files the community with the groups that joined it before
    /// the window hears, so it can be selected, then asks for the
    /// communities again.
    #[tokio::test]
    async fn a_created_community_is_filed_before_the_window_hears() {
        let (mut worker, events) = worker();
        let community = "120363000000000009@g.us";
        let joined = "120363000000000001@g.us";
        let refused = "120363000000000002@g.us";
        worker.archive.ensure_chat(joined, "Family").unwrap();
        worker
            .handle_command(Command::CommunityCreated {
                session: worker.account_session,
                request: 3,
                result: Ok(CreatedCommunity {
                    community: community.into(),
                    name: "Neighbours".into(),
                    description: Some("Street news".into()),
                    linked: vec![joined.into()],
                    unlinked: vec![refused.into()],
                    description_failed: false,
                }),
            })
            .await;
        let filed = worker.archive.communities().unwrap();
        assert_eq!(filed.len(), 1);
        assert_eq!(filed[0].id, community);
        assert_eq!(filed[0].name, "Neighbours");
        assert_eq!(filed[0].description.as_deref(), Some("Street news"));
        assert_eq!(filed[0].subgroups.len(), 1);
        assert_eq!(filed[0].subgroups[0].name, "Family");
        let row = worker.archive.chat(joined).unwrap().unwrap();
        assert_eq!(row.parent_group_jid.as_deref(), Some(community));

        let seen: Vec<_> = events.try_iter().collect();
        let listed = seen.iter().position(|event| {
            matches!(event, Event::Communities(list) if list.iter().any(|c| c.id == community))
        });
        let answered = seen.iter().position(|event| {
            matches!(
                event,
                Event::CommunityCreated {
                    request: 3,
                    result: Ok(Created { community: id, unlinked, description_failed: false }),
                } if id == community && unlinked == &[refused.to_owned()]
            )
        });
        // Without a client the refresh says it cannot read them.
        let refreshed = seen
            .iter()
            .position(|event| matches!(event, Event::CommunitiesRefreshFailed(_)));
        assert!(
            listed.is_some() && listed < answered && answered < refreshed,
            "filed, answered, then read again: {seen:?}"
        );
    }

    /// A refusal reaches the window and files nothing; an answer for an
    /// account since unlinked is dropped.
    #[tokio::test]
    async fn a_refusal_files_nothing_and_old_sessions_are_dropped() {
        let (mut worker, events) = worker();
        worker
            .handle_command(Command::CommunityCreated {
                session: worker.account_session,
                request: 4,
                result: Err(Failure::Timeout),
            })
            .await;
        assert_eq!(answers(&events), [(4, Err(Failure::Timeout))]);
        worker
            .handle_command(Command::CommunityCreated {
                session: worker.account_session.wrapping_add(1),
                request: 5,
                result: Ok(CreatedCommunity {
                    community: "120363000000000009@g.us".into(),
                    name: "Neighbours".into(),
                    description: None,
                    linked: Vec::new(),
                    unlinked: Vec::new(),
                    description_failed: false,
                }),
            })
            .await;
        assert!(answers(&events).is_empty());
        assert!(worker.archive.communities().unwrap().is_empty());
    }

    #[test]
    fn library_errors_read_as_plain_reasons() {
        use whatsapp_rust::IqError;
        assert_eq!(
            failure_of(&CommunityError::Iq(IqError::Timeout)),
            Failure::Timeout
        );
        assert_eq!(
            failure_of(&CommunityError::Group(GroupError::Iq(
                IqError::NotConnected
            ))),
            Failure::Offline
        );
        assert_eq!(
            failure_of(&CommunityError::InvalidRequest("bad".into())),
            Failure::Failed
        );
    }
}
