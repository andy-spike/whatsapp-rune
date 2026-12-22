use whatsapp_rust::Jid;
use whatsapp_rust::wacore::voip_control::group::GroupCallState;

use super::*;
use crate::domain::CallMuteState;

pub(super) fn canonical_user(core: &Core, jid: &Jid) -> UserId {
    UserId::new(core.canonical(jid, None))
}

pub(super) fn is_own_jid(core: &Core, jid: &Jid) -> bool {
    let raw = jid.to_non_ad_string();
    core.own().is(&raw) || core.own().is(&core.canonical(jid, None))
}

pub(super) fn same_user(core: &Core, left: &UserId, right: &UserId) -> bool {
    left == right
        || left.as_str() == right.as_str()
        || core.canonical_str(left.as_str()) == core.canonical_str(right.as_str())
}

pub(super) fn matches_jid(core: &Core, user: &UserId, jid: &Jid) -> bool {
    let raw = jid.to_non_ad_string();
    let canonical = core.canonical(jid, None);
    user.as_str() == raw
        || user.as_str() == canonical
        || core.canonical_str(user.as_str()) == canonical
}

pub(super) fn map_participants(
    core: &Core,
    update: &GroupCallUpdate,
) -> Vec<ActiveCallParticipant> {
    update
        .participants
        .iter()
        .map(|participant| {
            if let Some(pn) = participant.pn.as_ref() {
                core.learn(&participant.jid, pn);
            }
            let user_id = UserId::new(core.canonical(&participant.jid, participant.pn.as_ref()));
            let name = participant_name(core, &user_id);
            ActiveCallParticipant {
                user_id,
                name,
                muted: CallMuteState::Unknown,
                hand_raised: false,
                connected: participant.is_connected(),
                call_jid: Some(participant.jid.to_non_ad_string()),
            }
        })
        .collect()
}

pub(super) fn map_snapshot_participants(
    core: &Core,
    update: &GroupCallUpdate,
    group: Option<&GroupCallState>,
) -> Vec<ActiveCallParticipant> {
    let mut participants = map_participants(core, update);
    if let Some(group) = group {
        for participant in &mut participants {
            participant.hand_raised = group
                .raised_hands()
                .iter()
                .any(|jid| matches_jid(core, &participant.user_id, jid));
        }
    }
    participants
}

pub(super) fn merge_participants(
    core: &Core,
    previous: &[ActiveCallParticipant],
    mut next: Vec<ActiveCallParticipant>,
    group: Option<&GroupCallState>,
) -> Vec<ActiveCallParticipant> {
    for participant in &mut next {
        if let Some(old) = previous
            .iter()
            .find(|old| same_user(core, &old.user_id, &participant.user_id))
        {
            participant.muted = old.muted;
            if group.is_none() {
                participant.hand_raised = old.hand_raised;
            }
        }
    }
    if let Some(group) = group {
        for participant in &mut next {
            participant.hand_raised = group
                .raised_hands()
                .iter()
                .any(|jid| matches_jid(core, &participant.user_id, jid));
        }
    }
    next
}

pub(super) fn apply_hand_raised(
    core: &Core,
    state: &mut ActiveCallState,
    participant: &Jid,
    raised: bool,
) -> bool {
    if is_own_jid(core, participant) {
        return false;
    }
    let target = canonical_user(core, participant);
    let mut changed = false;
    for entry in &mut state.participants {
        if (matches_jid(core, &entry.user_id, participant)
            || same_user(core, &entry.user_id, &target))
            && entry.hand_raised != raised
        {
            entry.hand_raised = raised;
            changed = true;
        }
    }
    changed
}

pub(super) fn apply_peer_mute(
    core: &Core,
    state: &mut ActiveCallState,
    participant: &Jid,
    muted: bool,
) -> bool {
    if is_own_jid(core, participant) {
        return false;
    }
    let target = canonical_user(core, participant);
    let next = if muted {
        CallMuteState::Muted
    } else {
        CallMuteState::Unmuted
    };
    let mut changed = false;
    for entry in &mut state.participants {
        if (matches_jid(core, &entry.user_id, participant)
            || same_user(core, &entry.user_id, &target))
            && entry.muted != next
        {
            entry.muted = next;
            changed = true;
        }
    }
    changed
}

pub(super) fn apply_local_hand(core: &Core, state: &mut ActiveCallState, raised: bool) -> bool {
    let mut changed = state.hand_raised != raised;
    state.hand_raised = raised;
    for entry in &mut state.participants {
        let own = core.own().is(entry.user_id.as_str())
            || core.own().is(&core.canonical_str(entry.user_id.as_str()));
        if own && entry.hand_raised != raised {
            entry.hand_raised = raised;
            changed = true;
        }
    }
    changed
}

pub(super) fn apply_local_mute(core: &Core, state: &mut ActiveCallState, muted: bool) -> bool {
    let next = if muted {
        CallMuteState::Muted
    } else {
        CallMuteState::Unmuted
    };
    let mut changed = false;
    for entry in &mut state.participants {
        let own = core.own().is(entry.user_id.as_str())
            || core.own().is(&core.canonical_str(entry.user_id.as_str()));
        if own && entry.muted != next {
            entry.muted = next;
            changed = true;
        }
    }
    changed
}

pub(super) fn reaction_event(
    core: &Core,
    state: &ActiveCallState,
    participant: &Jid,
    emoji: Option<String>,
    removed: bool,
) -> BackendEvent {
    let user_id = canonical_user(core, participant);
    let name = participant_name(core, &user_id);
    let emoji = if removed {
        None
    } else {
        emoji.filter(|value| !value.is_empty())
    };
    BackendEvent::CallReaction {
        call_id: state.call_id.clone(),
        participant: user_id,
        name,
        emoji,
    }
}
