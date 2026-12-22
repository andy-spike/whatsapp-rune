use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DestructiveAction {
    LeaveGroup(ChatId),
    RemoveGroupParticipant(ChatId, UserId),
    LeaveChannel(ChatId),
    DemoteChannelAdmin(ChatId, UserId),
    TransferChannelOwnership(ChatId, UserId),
    RemoveCommunityMember(ChatId, UserId),
}

#[derive(Default)]
pub struct PendingActionsState {
    in_flight: HashSet<DestructiveAction>,
}

impl PendingActionsState {
    pub fn begin(&mut self, action: DestructiveAction) -> bool {
        self.in_flight.insert(action)
    }

    pub fn is_pending(&self, action: &DestructiveAction) -> bool {
        self.in_flight.contains(action)
    }

    pub fn finish(&mut self, action: &DestructiveAction) -> bool {
        self.in_flight.remove(action)
    }

    pub fn finish_matching(&mut self, predicate: impl Fn(&DestructiveAction) -> bool) -> bool {
        let before = self.in_flight.len();
        self.in_flight.retain(|action| !predicate(action));
        self.in_flight.len() != before
    }

    pub fn clear(&mut self) -> bool {
        let changed = !self.in_flight.is_empty();
        self.in_flight.clear();
        changed
    }
}

impl AppUiState {
    pub fn begin_destructive(&mut self, action: DestructiveAction) -> bool {
        self.pending.begin(action)
    }

    pub fn is_destructive_pending(&self, action: &DestructiveAction) -> bool {
        self.pending.is_pending(action)
    }

    pub fn resolve_pending_action(&mut self, event: &BackendEvent) -> bool {
        match event {
            BackendEvent::ChatRemoved(chat) => {
                let changed = self.pending.finish_matching(|action| match action {
                    DestructiveAction::LeaveGroup(target)
                    | DestructiveAction::RemoveGroupParticipant(target, _) => target == chat,
                    _ => false,
                });
                if self.groups.confirm_leave_group.as_ref() == Some(chat) {
                    self.groups.confirm_leave_group.close();
                }
                if self
                    .groups
                    .confirm_remove_participant
                    .as_ref()
                    .is_some_and(|(target, _, _)| target == chat)
                {
                    self.groups.confirm_remove_participant.close();
                }
                changed
            }
            BackendEvent::GroupInfoLoaded(group) => {
                let dialog_action = self
                    .groups
                    .confirm_remove_participant
                    .as_ref()
                    .filter(|(target, _, _)| target == &group.id)
                    .map(|(target, user, _)| {
                        DestructiveAction::RemoveGroupParticipant(target.clone(), user.clone())
                    });
                let was_pending = dialog_action
                    .as_ref()
                    .is_some_and(|action| self.pending.is_pending(action));
                let changed = self.pending.finish_matching(|action| {
                    matches!(
                        action,
                        DestructiveAction::RemoveGroupParticipant(target, _) if target == &group.id
                    )
                });
                if was_pending {
                    self.groups.confirm_remove_participant.close();
                }
                changed
            }
            BackendEvent::ChannelsLoaded(_) => {
                let leave_action = self
                    .channels
                    .confirm_leave_channel
                    .as_ref()
                    .map(|channel| DestructiveAction::LeaveChannel(channel.clone()));
                let leave_was_pending = leave_action
                    .as_ref()
                    .is_some_and(|action| self.pending.is_pending(action));
                let transfer_action = self.channels.channel_transfer_dialog.as_ref().map(|dialog| {
                    DestructiveAction::TransferChannelOwnership(
                        dialog.channel.clone(),
                        dialog.user.clone(),
                    )
                });
                let transfer_was_pending = transfer_action
                    .as_ref()
                    .is_some_and(|action| self.pending.is_pending(action));
                let changed = self.pending.finish_matching(|action| {
                    matches!(
                        action,
                        DestructiveAction::LeaveChannel(_)
                            | DestructiveAction::TransferChannelOwnership(_, _)
                    )
                });
                if leave_was_pending {
                    self.channels.confirm_leave_channel.close();
                }
                if transfer_was_pending {
                    self.channels.channel_transfer_dialog.close();
                }
                changed
            }
            BackendEvent::ChannelFollowersLoaded { channel, .. }
            | BackendEvent::ChannelAdminInfoLoaded { channel, .. } => {
                let dialog_action = self
                    .channels
                    .confirm_demote_admin
                    .as_ref()
                    .filter(|(target, _, _)| target == channel)
                    .map(|(target, user, _)| {
                        DestructiveAction::DemoteChannelAdmin(target.clone(), user.clone())
                    });
                let was_pending = dialog_action
                    .as_ref()
                    .is_some_and(|action| self.pending.is_pending(action));
                let changed = self.pending.finish_matching(|action| {
                    matches!(
                        action,
                        DestructiveAction::DemoteChannelAdmin(target, _) if target == channel
                    )
                });
                if was_pending {
                    self.channels.confirm_demote_admin.close();
                }
                changed
            }
            BackendEvent::CommunityMembersLoaded { community, .. } => {
                let dialog_action = self
                    .communities
                    .confirm_remove_member
                    .as_ref()
                    .filter(|(target, _, _)| target == community)
                    .map(|(target, user, _)| {
                        DestructiveAction::RemoveCommunityMember(target.clone(), user.clone())
                    });
                let was_pending = dialog_action
                    .as_ref()
                    .is_some_and(|action| self.pending.is_pending(action));
                let changed = self.pending.finish_matching(|action| {
                    matches!(
                        action,
                        DestructiveAction::RemoveCommunityMember(target, _) if target == community
                    )
                });
                if was_pending {
                    self.communities.confirm_remove_member.close();
                }
                changed
            }
            BackendEvent::Error { .. } => self.pending.clear(),
            _ => false,
        }
    }
}
