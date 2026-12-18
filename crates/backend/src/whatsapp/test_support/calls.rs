#![allow(unused_imports)]
use std::sync::Arc;

use whatsapp_rust::prelude::wa;
use whatsapp_rust::types::events::Event;
use whatsapp_rust::types::message::MessageSource;

use crate::domain::*;
use crate::whatsapp::jid;

#[allow(clippy::too_many_arguments)]
pub(crate) fn call_proto_record(
    call_id: &str,
    creator: &str,
    result: wa::call_log_record::CallResult,
    start_time: i64,
    duration: Option<i64>,
    is_video: bool,
    group: Option<&str>,
    participants: &[&str],
) -> wa::CallLogRecord {
    let mut record = wa::CallLogRecord::default();
    record.call_id = Some(call_id.to_owned());
    record.call_creator_jid = Some(creator.to_owned());
    record.call_result = Some(result);
    record.start_time = Some(start_time);
    record.duration = duration;
    record.is_video = Some(is_video);
    record.group_jid = group.map(str::to_owned);
    record.participants = participants
        .iter()
        .map(|raw| {
            let mut info = wa::call_log_record::ParticipantInfo::default();
            info.user_jid = Some((*raw).to_owned());
            info
        })
        .collect();
    record
}

pub(crate) fn call_sync_event(
    call_id: &str,
    creator: &str,
    from_me: bool,
    record: wa::CallLogRecord,
) -> Event {
    use whatsapp_rust::types::events::CallLogSync;
    Event::CallLogSync(
        CallLogSync::builder()
            .call_creator_jid(jid::parse(creator).unwrap())
            .call_id(call_id.to_owned())
            .from_me(from_me)
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_100).unwrap())
            .record(Box::new(record))
            .from_full_sync(false)
            .build(),
    )
}

pub(crate) fn call_history_event(
    creator: Option<&str>,
    from_me: Option<bool>,
    record: wa::CallLogRecord,
) -> Event {
    use whatsapp_rust::types::events::CallLogHistory;
    let timestamp = record
        .start_time
        .and_then(whatsapp_rust::Timestamp::from_secs);
    Event::CallLogHistory(
        CallLogHistory::builder()
            .maybe_call_creator_jid(creator.map(|raw| jid::parse(raw).unwrap()))
            .maybe_from_me(from_me)
            .maybe_timestamp(timestamp)
            .record(Box::new(record))
            .maybe_sync_type(None)
            .maybe_chunk_order(None)
            .build(),
    )
}

pub(crate) fn incoming_call_event(
    call_id: &str,
    from: &str,
    notify: Option<&str>,
    is_video: bool,
    group_jid: Option<&str>,
    timestamp: i64,
) -> Event {
    use whatsapp_rust::types::call::{CallAction, IncomingCall};
    let from_jid = jid::parse(from).unwrap();
    let action = CallAction::Offer {
        call_id: call_id.to_owned(),
        call_creator: from_jid.clone(),
        caller_pn: None,
        caller_country_code: None,
        device_class: None,
        joinable: false,
        is_video,
        audio: Vec::new(),
        group_jid: group_jid.map(|raw| jid::parse(raw).unwrap()),
    };
    let incoming = IncomingCall::builder()
        .from(from_jid)
        .stanza_id(format!("stanza-{call_id}"))
        .maybe_notify(notify.map(str::to_owned))
        .maybe_timestamp(whatsapp_rust::Timestamp::from_secs(timestamp))
        .offline(false)
        .action(action)
        .build();
    Event::IncomingCall(Box::new(incoming))
}
