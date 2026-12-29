use super::*;

pub(super) fn community_subgroups(
    s: &AppUiState,
    community: &CommunitySummary,
) -> Vec<CommunitySubgroup> {
    s.communities
        .community_subgroups
        .get(&community.id)
        .cloned()
        .unwrap_or_else(|| community.subgroups.clone())
}

pub(super) fn linked_subgroup_ids(s: &AppUiState, community: &ChatId) -> Vec<ChatId> {
    if let Some(list) = s.communities.community_subgroups.get(community) {
        return list.iter().map(|subgroup| subgroup.id.clone()).collect();
    }
    s.communities
        .items
        .iter()
        .find(|summary| &summary.id == community)
        .map(|summary| {
            summary
                .subgroups
                .iter()
                .map(|subgroup| subgroup.id.clone())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn link_candidates<'a>(
    s: &'a AppUiState,
    community: &ChatId,
) -> Vec<&'a crate::domain::ChatSummary> {
    let linked = linked_subgroup_ids(s, community);
    let mut candidates: Vec<&crate::domain::ChatSummary> = s
        .chat_list
        .chats
        .iter()
        .filter(|chat| chat.kind == ChatKind::Group)
        .filter(|chat| !s.is_chat_locked_hidden(&chat.id))
        .filter(|chat| &chat.id != community)
        .filter(|chat| !linked.contains(&chat.id))
        .filter(|chat| {
            !s.communities
                .items
                .iter()
                .any(|summary| summary.id == chat.id)
        })
        .filter(|chat| {
            s.groups
                .group_info
                .get(&chat.id)
                .is_none_or(|group| group_admin::is_group_admin(s, group))
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    candidates
}
