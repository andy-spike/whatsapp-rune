use super::*;

fn set_own_fenced(core: &Core, client: &Client, epoch: u64) {
    let pn = client.pn();
    let lid = client.lid();
    if pn.is_none() && lid.is_none() {
        return;
    }
    let Some((db_epoch, _guard)) = core.begin_blocking_db_work() else {
        return;
    };
    if db_epoch != epoch || core.is_fenced(epoch) {
        return;
    }
    core.set_own(pn.as_ref(), lid.as_ref());
}

fn learn_fenced(core: &Core, a: &whatsapp_rust::Jid, b: &whatsapp_rust::Jid, epoch: u64) {
    let Some((db_epoch, _guard)) = core.begin_blocking_db_work() else {
        return;
    };
    if db_epoch != epoch || core.is_fenced(epoch) {
        return;
    }
    core.learn(a, b);
}

fn learn_fenced_if_unknown(
    core: &Core,
    a: &whatsapp_rust::Jid,
    b: &whatsapp_rust::Jid,
    epoch: u64,
) -> bool {
    let Some((db_epoch, _guard)) = core.begin_blocking_db_work() else {
        return true;
    };
    if db_epoch != epoch || core.is_fenced(epoch) {
        return true;
    }
    core.learn_if_unknown(a, b)
}

pub(super) async fn learn_batch_identities(
    core: &Core,
    client: &Client,
    batch: &[InboundMessage],
    epoch: u64,
) {
    if core.is_fenced(epoch) {
        return;
    }
    if core.own().pn.is_none() {
        set_own_fenced(core, client, epoch);
    }
    for inbound in batch {
        if core.is_fenced(epoch) {
            return;
        }
        for address in [&inbound.info.source.chat, &inbound.info.source.sender] {
            learn_lid(core, client, address, epoch).await;
            if core.is_fenced(epoch) {
                return;
            }
        }
    }
}

pub(crate) async fn learn_lid(
    core: &Core,
    client: &Client,
    address: &whatsapp_rust::Jid,
    epoch: u64,
) {
    if core.is_fenced(epoch)
        || !address.is_lid()
        || address.is_group()
        || core.knows_lid(&address.to_non_ad_string())
    {
        return;
    }
    let result = client.get_lid_pn_entry(address).await;
    if core.is_fenced(epoch) {
        return;
    }
    if let Ok(Some(entry)) = result
        && let Some(pn) = super::jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
    {
        learn_fenced(core, address, &pn, epoch);
    }
}

pub(super) async fn learn_identities(core: &Core, client: &Client, event: &Event, epoch: u64) {
    if core.is_fenced(epoch) {
        return;
    }
    if core.own().pn.is_none() {
        set_own_fenced(core, client, epoch);
    }
    if let Event::IncomingCall(call) = event
        && let whatsapp_rust::types::call::CallAction::Offer {
            caller_pn: Some(pn),
            ..
        } = &call.action
        && !learn_fenced_if_unknown(core, &call.from, pn, epoch)
        && !core.is_fenced(epoch)
        && call.from.is_lid()
        && !call.from.is_group()
        && pn.is_pn()
    {
        let result = client.get_lid_pn_entry(&call.from).await;
        if !core.is_fenced(epoch)
            && let Ok(Some(entry)) = result
            && let Some(authoritative_pn) =
                super::jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
        {
            learn_fenced(core, &call.from, &authoritative_pn, epoch);
        }
    }
    if let Event::FavoritesUpdate(update) = event {
        for favorite in &update.action.favorites {
            if core.is_fenced(epoch) {
                return;
            }
            if let Some(parsed) = favorite.id.as_deref().and_then(super::jid::parse) {
                learn_lid(core, client, &parsed, epoch).await;
                if core.is_fenced(epoch) {
                    return;
                }
            }
        }
    }
    for address in event_addresses(event) {
        learn_lid(core, client, address, epoch).await;
        if core.is_fenced(epoch) {
            return;
        }
    }
}

pub(super) fn event_addresses(event: &Event) -> Vec<&whatsapp_rust::Jid> {
    let mut addresses = Vec::new();
    match event {
        Event::Messages(batch) => {
            for inbound in batch.iter() {
                addresses.push(&inbound.info.source.chat);
                addresses.push(&inbound.info.source.sender);
            }
        }
        Event::Receipt(receipt) => {
            addresses.push(&receipt.source.chat);
            addresses.push(&receipt.source.sender);
        }
        Event::ChatPresence(update) => {
            addresses.push(&update.source.chat);
            addresses.push(&update.source.sender);
        }
        Event::Presence(update) => addresses.push(&update.from),
        Event::UndecryptableMessage(update) => {
            addresses.push(&update.info.source.chat);
            addresses.push(&update.info.source.sender);
        }
        Event::PinUpdate(u) => addresses.push(&u.jid),
        Event::MuteUpdate(u) => addresses.push(&u.jid),
        Event::ArchiveUpdate(u) => addresses.push(&u.jid),
        Event::LockChatUpdate(u) => addresses.push(&u.jid),
        Event::ChatThemeUpdate(u) => {
            addresses.push(&u.chat);
            addresses.push(&u.sender);
        }
        Event::LabelAssociationUpdate(u) => addresses.push(&u.chat_jid),
        Event::MessageLabelAssociationUpdate(u) => addresses.push(&u.chat_jid),
        Event::MarkChatAsReadUpdate(u) => addresses.push(&u.jid),
        Event::DeleteChatUpdate(u) => addresses.push(&u.jid),
        Event::ClearChatUpdate(u) => addresses.push(&u.jid),
        Event::StarUpdate(u) => addresses.push(&u.chat_jid),
        Event::DeleteMessageForMeUpdate(u) => addresses.push(&u.chat_jid),
        Event::PictureUpdate(u) => addresses.push(&u.jid),
        Event::UserStatusMuteUpdate(u) => addresses.push(&u.jid),
        Event::ContactUpdate(u) => addresses.push(&u.jid),
        Event::ContactRemoved(u) => addresses.push(&u.jid),
        Event::DisappearingModeChanged(u) => addresses.push(&u.from),
        Event::UserAboutUpdate(u) => addresses.push(&u.jid),
        Event::ScheduledMessageRevealed(u) => {
            if let Some(chat) = &u.chat {
                addresses.push(chat);
            }
        }
        Event::IncomingCall(call) => {
            addresses.push(&call.from);
            addresses.push(call.action.call_creator());
            if let whatsapp_rust::types::call::CallAction::Offer {
                caller_pn: Some(pn),
                ..
            } = &call.action
            {
                addresses.push(pn);
            }
            if let Some(group) = call
                .group
                .as_ref()
                .and_then(|group| group.group_jid.as_ref())
            {
                addresses.push(group);
            }
        }
        Event::MissedCall(call) => addresses.push(&call.from),
        Event::CallEndedElsewhere(call) => addresses.push(&call.from),
        Event::CallLogSync(call) => addresses.push(&call.call_creator_jid),
        Event::CallLogHistory(call) => {
            if let Some(creator) = &call.call_creator_jid {
                addresses.push(creator);
            }
        }
        Event::ServerAck(u) => {
            if let Some(from) = &u.from {
                addresses.push(from);
            }
        }
        _ => {}
    }
    addresses
}
