use super::*;

pub(super) async fn learn_batch_identities(core: &Core, client: &Client, batch: &[InboundMessage]) {
    if core.is_quarantined() {
        return;
    }
    if core.own().pn.is_none() {
        core.set_own(client.pn().as_ref(), client.lid().as_ref());
    }
    for inbound in batch {
        if core.is_quarantined() {
            return;
        }
        for address in [&inbound.info.source.chat, &inbound.info.source.sender] {
            learn_lid(core, client, address).await;
        }
    }
}

pub(crate) async fn learn_lid(core: &Core, client: &Client, address: &whatsapp_rust::Jid) {
    if core.is_quarantined()
        || !address.is_lid()
        || address.is_group()
        || core.knows_lid(&address.to_non_ad_string())
    {
        return;
    }
    if let Ok(Some(entry)) = client.get_lid_pn_entry(address).await
        && !core.is_quarantined()
        && let Some(pn) = super::jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
    {
        core.learn(address, &pn);
    }
}

pub(super) async fn learn_identities(core: &Core, client: &Client, event: &Event) {
    if core.is_quarantined() {
        return;
    }
    if core.own().pn.is_none() {
        core.set_own(client.pn().as_ref(), client.lid().as_ref());
    }
    if let Event::IncomingCall(call) = event
        && let whatsapp_rust::types::call::CallAction::Offer {
            caller_pn: Some(pn),
            call_creator,
            ..
        } = &call.action
    {
        core.learn(&call.from, pn);
        if call_creator.is_lid() && call_creator != &call.from {
            core.learn(call_creator, pn);
        }
    }
    for address in event_addresses(event) {
        learn_lid(core, client, address).await;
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
        Event::LabelAssociationUpdate(u) => addresses.push(&u.chat_jid),
        Event::MarkChatAsReadUpdate(u) => addresses.push(&u.jid),
        Event::DeleteChatUpdate(u) => addresses.push(&u.jid),
        Event::ClearChatUpdate(u) => addresses.push(&u.jid),
        Event::StarUpdate(u) => addresses.push(&u.chat_jid),
        Event::DeleteMessageForMeUpdate(u) => addresses.push(&u.chat_jid),
        Event::PictureUpdate(u) => addresses.push(&u.jid),
        Event::UserStatusMuteUpdate(u) => addresses.push(&u.jid),
        Event::ContactUpdate(u) => addresses.push(&u.jid),
        Event::ContactRemoved(u) => addresses.push(&u.jid),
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
