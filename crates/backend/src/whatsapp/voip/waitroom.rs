use whatsapp_rust::wacore::types::group_call::WaitingRoom;

use super::*;
use crate::domain::{CallWaitingRoom, CallWaitingUser};

pub(super) fn map_waiting_room(core: &Core, room: &WaitingRoom) -> CallWaitingRoom {
    let users = room
        .users
        .iter()
        .map(|user| {
            if let Some(pn) = user.pn.as_ref() {
                core.learn(&user.jid, pn);
            }
            let user_id = UserId::new(core.canonical(&user.jid, user.pn.as_ref()));
            let name = participant_name(core, &user_id);
            CallWaitingUser { user_id, name }
        })
        .collect();
    CallWaitingRoom {
        approval_required: room.enabled,
        is_admin: room.is_admin,
        users,
    }
}

pub(super) fn waiting_room_from_handle(
    core: &Core,
    handle: &CallHandle,
) -> Option<CallWaitingRoom> {
    handle
        .group_state()
        .and_then(|state| state.waiting_room().cloned())
        .map(|room| map_waiting_room(core, &room))
}

pub(super) fn waiting_room_jid(
    core: &Core,
    handle: &CallHandle,
    target: &UserId,
) -> Option<whatsapp_rust::Jid> {
    let room = handle
        .group_state()
        .and_then(|state| state.waiting_room().cloned())?;
    room.users.into_iter().find_map(|user| {
        let user_id = UserId::new(core.canonical(&user.jid, user.pn.as_ref()));
        let matches = user_id == *target
            || core.canonical_str(target.as_str()) == user_id.as_str()
            || core.canonical_str(user_id.as_str()) == core.canonical_str(target.as_str());
        matches.then_some(user.jid)
    })
}

pub(super) fn remove_waiting_user(
    core: &Core,
    state: &mut ActiveCallState,
    user: &UserId,
) -> bool {
    let Some(room) = state.waiting_room.as_mut() else {
        return false;
    };
    let before = room.users.len();
    let target = core.canonical_str(user.as_str());
    room.users.retain(|entry| {
        entry.user_id != *user
            && core.canonical_str(entry.user_id.as_str()) != target
            && core.canonical_str(entry.user_id.as_str()) != core.canonical_str(user.as_str())
    });
    room.users.len() != before
}

pub(super) fn set_approval_required_state(state: &mut ActiveCallState, enabled: bool) -> bool {
    let Some(room) = state.waiting_room.as_mut() else {
        return false;
    };
    let changed = room.approval_required != enabled;
    room.approval_required = enabled;
    changed
}

pub(super) fn join_link_failure_message(waiting_room: bool, ended_during_setup: bool) -> &'static str {
    if waiting_room && ended_during_setup {
        "You weren't admitted to the call"
    } else {
        "Couldn't join the call. Check your connection and try again."
    }
}
