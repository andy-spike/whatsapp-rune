use super::*;

fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(unix)]
fn random_message_secret() -> Result<[u8; 32], String> {
    use std::io::Read;
    let mut secret = [0u8; 32];
    let mut file = std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?;
    file.read_exact(&mut secret).map_err(|e| e.to_string())?;
    Ok(secret)
}

#[cfg(not(unix))]
fn random_message_secret() -> Result<[u8; 32], String> {
    Err("OS CSPRNG unavailable".to_owned())
}

pub(crate) fn build_ephemeral_poll_message(
    question: &str,
    options: &[String],
    selectable_count: u32,
    correct_option: Option<usize>,
    secret: [u8; 32],
    ephemeral: u32,
) -> Result<wa::Message, String> {
    if options.len() < 2 {
        return Err("poll must have at least 2 options".to_owned());
    }
    if options.len() > 12 {
        return Err("polls can have a maximum of 12 options".to_owned());
    }
    if selectable_count < 1 || selectable_count > options.len() as u32 {
        return Err(format!(
            "selectable_count must be between 1 and {} (got {selectable_count})",
            options.len()
        ));
    }
    let mut seen = HashSet::new();
    for opt in options {
        if !seen.insert(opt) {
            return Err(format!("duplicate option name: {opt}"));
        }
    }
    let (poll_type, correct_answer) = match correct_option {
        Some(idx) => {
            let correct = options.get(idx).ok_or_else(|| {
                format!(
                    "correct_index {idx} out of range (poll has {} options)",
                    options.len()
                )
            })?;
            let mut answer = wa::message::poll_creation_message::Option::default();
            answer.option_name = Some(correct.clone());
            answer.option_hash = Some(hex_lower(&compute_option_hash(correct)));
            (Some(wa::message::PollType::QUIZ), MessageField::some(answer))
        }
        None => (None, MessageField::none()),
    };
    let poll_options = options
        .iter()
        .map(|name| {
            let mut proto = wa::message::poll_creation_message::Option::default();
            proto.option_name = Some(name.clone());
            proto.option_hash = None;
            proto
        })
        .collect();
    let mut poll = wa::message::PollCreationMessage::default();
    poll.enc_key = None;
    poll.name = Some(question.to_owned());
    poll.options = poll_options;
    poll.selectable_options_count = Some(selectable_count);
    poll.context_info = if ephemeral > 0 {
        let mut ctx = wa::ContextInfo::default();
        ctx.expiration = Some(ephemeral);
        MessageField::some(ctx)
    } else {
        MessageField::none()
    };
    poll.poll_content_type = Some(wa::message::PollContentType::TEXT);
    poll.poll_type = poll_type;
    poll.correct_answer = correct_answer;
    let mut message = wa::Message::default();
    if poll.selectable_options_count == Some(1) {
        message.poll_creation_message_v3 = MessageField::some(poll);
    } else {
        message.poll_creation_message = MessageField::some(poll);
    }
    let mut msg_ctx = wa::MessageContextInfo::default();
    msg_ctx.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(msg_ctx);
    Ok(message)
}

pub(crate) fn build_ephemeral_event_message(
    params: EventCreationParams,
    secret: [u8; 32],
    ephemeral: u32,
) -> wa::Message {
    let mut event = wa::message::EventMessage::default();
    event.name = Some(params.name);
    event.description = params.description;
    event.start_time = params.start_time;
    event.end_time = params.end_time;
    event.join_link = params.join_link;
    event.location = params.location.into();
    event.is_schedule_call = params.is_scheduled_call;
    event.extra_guests_allowed = params.extra_guests_allowed;
    if ephemeral > 0 {
        let mut ctx = wa::ContextInfo::default();
        ctx.expiration = Some(ephemeral);
        event.context_info = MessageField::some(ctx);
    }
    let mut message = wa::Message::default();
    message.event_message = MessageField::some(event);
    let mut msg_ctx = wa::MessageContextInfo::default();
    msg_ctx.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(msg_ctx);
    message
}

async fn own_creator_jid(core: &Core, client: &Client, chat_jid: &Jid) -> Result<Jid, String> {
    let is_lid = if chat_jid.is_group() {
        client.groups().routing_info(chat_jid).await.is_ok_and(|info| {
            info.addressing_mode == whatsapp_rust::wacore::types::message::AddressingMode::Lid
        })
    } else {
        chat_jid.server == whatsapp_rust::wacore_binary::Server::Bot
    };
    let own_lid = || client.lid().or_else(|| core.own().lid.as_deref().and_then(jid::parse));
    let own_pn = || client.pn().or_else(|| core.own().pn.as_deref().and_then(jid::parse));
    let chosen = if is_lid {
        own_lid().or_else(own_pn)
    } else {
        own_pn().or_else(own_lid)
    };
    chosen
        .map(|jid| jid.to_non_ad())
        .ok_or_else(|| "Missing sender identity".to_owned())
}

pub fn trimmed_opt(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn message_creator_jid(core: &Core, message: &MessageItem) -> Result<Jid, String> {
    let wire = core.wire_sender(message);
    jid::parse(&wire)
        .or_else(|| jid::parse(message.sender_id.as_str()))
        .or_else(|| core.own().pn.as_deref().and_then(jid::parse))
        .or_else(|| core.own().lid.as_deref().and_then(jid::parse))
        .ok_or_else(|| "Invalid sender address".to_owned())
}

pub fn record_sent_creation(
    core: &Core,
    chat: &ChatId,
    id: MessageId,
    kind: MessageKind,
    raw: &wa::Message,
    secret: &[u8],
    creator: &Jid,
) {
    let ephemeral_expiration = raw
        .get_ephemeral_expiration()
        .or_else(|| raw.get_base_message().get_ephemeral_expiration())
        .unwrap_or(0);
    let item = MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(core.own().id()),
        sender_name: "You".to_owned(),
        outgoing: true,
        timestamp: core.effective_now(),
        seq: 0,
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(raw);
    let Some((saved, _)) =
        core.insert_message_with_chat(item, Some(&encoded), false, |summary, saved| {
            if saved.timestamp >= summary.last_message_ts {
                set_last(summary, saved);
            }
            summary.unread_count = 0;
        })
    else {
        return;
    };
    let _ = core.checked(
        core.store
            .set_message_secret(&saved.chat_id, &saved.id, secret),
    );
    core.remember_wire_sender(&saved.chat_id, &saved.id, creator);
}

pub async fn create_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    question: String,
    options: Vec<String>,
    selectable_count: u32,
    correct_option: Option<usize>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "create the poll");
        return;
    };
    let question = question.trim().to_owned();
    let options: Vec<String> = options
        .into_iter()
        .map(|option| option.trim().to_owned())
        .filter(|option| !option.is_empty())
        .collect();
    if question.is_empty() {
        core.error(Some(chat), "Enter a question for the poll");
        return;
    }
    if options.len() < 2 {
        core.error(Some(chat), "Add at least two options");
        return;
    }
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let ephemeral = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let (id, raw_message, secret, creator) = if ephemeral > 0 {
        let effective_selectable = if correct_option.is_some() {
            1
        } else {
            selectable_count
        };
        let sent = async {
            let secret = random_message_secret()?;
            let message = build_ephemeral_poll_message(
                &question,
                &options,
                effective_selectable,
                correct_option,
                secret,
                ephemeral,
            )?;
            let send_options =
                whatsapp_rust::SendOptions::default().with_ephemeral_expiration(ephemeral);
            let result = client
                .send(whatsapp_rust::SendRequest::new(&chat_jid, message).with_options(send_options))
                .await
                .map_err(|error| error.to_string())?;
            let creator = own_creator_jid(&core, &client, &chat_jid).await?;
            Ok::<_, String>((result, secret.to_vec(), creator))
        }
        .await;
        match sent {
            Ok((result, secret, creator)) => (
                MessageId::new(result.message_id.as_str()),
                result.message,
                secret,
                creator,
            ),
            Err(error) => {
                tracing::warn!(error = %error, "could not create poll");
                core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't create the poll. Try again.", &error),
                );
                return;
            }
        }
    } else {
        let created = match correct_option {
            Some(index) => client
                .polls()
                .create_quiz(&chat_jid, &question, &options, index)
                .await
                .map_err(|error| error.to_string()),
            None => client
                .polls()
                .create(&chat_jid, &question, &options, selectable_count)
                .await
                .map_err(|error| error.to_string()),
        };
        let created = match created {
            Ok(created) => created,
            Err(error) => {
                tracing::warn!(error = %error, "could not create poll");
                core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't create the poll. Try again.", &error),
                );
                return;
            }
        };
        let send_result = created.send_result();
        (
            MessageId::new(send_result.message_id.as_str()),
            send_result.message.clone(),
            created.secret().as_bytes().to_vec(),
            created.creator().clone(),
        )
    };
    let is_quiz = correct_option.is_some();
    let kind = MessageKind::Poll {
        question,
        options: options
            .iter()
            .map(|name| PollOption { name: name.clone() })
            .collect(),
        selectable_count: if is_quiz { 1 } else { selectable_count.max(1) },
        is_quiz,
        correct_option: correct_option.and_then(|index| options.get(index).cloned()),
        votes: Vec::new(),
    };
    let chat = core.resolve_merged(&chat);
    record_sent_creation(
        &core,
        &chat,
        id,
        kind,
        raw_message.as_ref(),
        &secret,
        &creator,
    );
}

pub async fn vote_poll(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    selected_options: Vec<String>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &message_id) else {
        core.error(Some(chat), "That poll is no longer available");
        return;
    };
    let MessageKind::Poll { options, .. } = &message.kind else {
        core.error(Some(chat), "That message is not a poll");
        return;
    };
    let selected: Vec<String> = selected_options
        .into_iter()
        .filter(|name| options.iter().any(|option| &option.name == name))
        .collect();
    let Some(client) = client else {
        offline(&core, &chat, "vote in the poll");
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, &message_id))
        .flatten()
    else {
        core.error(Some(chat), "Could not vote: the poll key is missing");
        return;
    };
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let creator = match message_creator_jid(&core, &message) {
        Ok(creator) => creator,
        Err(error) => {
            tracing::warn!(error = %error, "could not resolve poll creator");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't vote in the poll. Try again.", &error),
            );
            return;
        }
    };
    if let Err(error) = client
        .polls()
        .vote_raw(chat_jid, message_id.as_str(), &creator, &secret, &selected)
        .await
    {
        tracing::warn!(error = %error, "could not vote in poll");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't vote in the poll. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    apply_local_poll_vote(&core, &chat, &message_id, selected);
}

pub(crate) fn apply_local_poll_vote(
    core: &Core,
    chat: &ChatId,
    message_id: &MessageId,
    selected: Vec<String>,
) {
    let updated = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(fresh) = core.get_message(&chat, message_id) else {
            return;
        };
        let mut kind = fresh.kind;
        if kind.apply_poll_vote(PollVote {
            voter_id: UserId::new(core.own().id()),
            voter_name: Some("You".to_owned()),
            selected,
            timestamp: core.effective_now(),
        }) && core.checked(core.store.update_message_kind(&chat, message_id, &kind)) == Some(true)
        {
            Some(chat)
        } else {
            None
        }
    };
    if let Some(chat) = updated {
        core.emit_message(&chat, message_id);
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn create_event(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    name: String,
    description: Option<String>,
    start_time: i64,
    end_time: Option<i64>,
    location_name: Option<String>,
    join_link: Option<String>,
    extra_guests_allowed: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "create the event");
        return;
    };
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(Some(chat), "Enter a name for the event");
        return;
    }
    let description = trimmed_opt(description);
    let location_name = trimmed_opt(location_name);
    let join_link = trimmed_opt(join_link);
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let location = location_name.as_ref().map(|name| {
        let mut location = wa::message::LocationMessage::default();
        location.name = Some(name.clone());
        location
    });
    let params = EventCreationParams::builder()
        .name(name.clone())
        .maybe_description(description.clone())
        .maybe_start_time(Some(start_time))
        .maybe_end_time(end_time)
        .maybe_join_link(join_link.clone())
        .maybe_location(location)
        .extra_guests_allowed(extra_guests_allowed)
        .build();
    let ephemeral = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let (id, raw_message, secret, creator) = if ephemeral > 0 {
        let sent = async {
            let secret = random_message_secret()?;
            let message = build_ephemeral_event_message(params, secret, ephemeral);
            let send_options =
                whatsapp_rust::SendOptions::default().with_ephemeral_expiration(ephemeral);
            let result = client
                .send(whatsapp_rust::SendRequest::new(&chat_jid, message).with_options(send_options))
                .await
                .map_err(|error| error.to_string())?;
            let creator = own_creator_jid(&core, &client, &chat_jid).await?;
            Ok::<_, String>((result, secret.to_vec(), creator))
        }
        .await;
        match sent {
            Ok((result, secret, creator)) => (
                MessageId::new(result.message_id.as_str()),
                result.message,
                secret,
                creator,
            ),
            Err(error) => {
                tracing::warn!(error = %error, "could not create event");
                core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't create the event. Try again.", &error),
                );
                return;
            }
        }
    } else {
        let created = match client.events().create(&chat_jid, params).await {
            Ok(created) => created,
            Err(error) => {
                tracing::warn!(error = %error, "could not create event");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't create the event. Try again.",
                        &error.to_string(),
                    ),
                );
                return;
            }
        };
        let send_result = created.send_result();
        (
            MessageId::new(send_result.message_id.as_str()),
            send_result.message.clone(),
            created.secret().as_bytes().to_vec(),
            created.creator().clone(),
        )
    };
    let kind = event_kind(
        name,
        description,
        start_time,
        end_time,
        location_name,
        join_link,
        extra_guests_allowed,
    );
    let chat = core.resolve_merged(&chat);
    record_sent_creation(
        &core,
        &chat,
        id,
        kind,
        raw_message.as_ref(),
        &secret,
        &creator,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn event_kind(
    name: String,
    description: Option<String>,
    start_time: i64,
    end_time: Option<i64>,
    location_name: Option<String>,
    join_link: Option<String>,
    extra_guests_allowed: bool,
) -> MessageKind {
    MessageKind::Event {
        name,
        description,
        start_time,
        end_time,
        location_name,
        location_address: None,
        join_link,
        canceled: false,
        extra_guests_allowed,
        responses: Vec::new(),
    }
}

pub fn normalized_event_extra_guests(
    kind: &MessageKind,
    status: EventRsvpStatus,
    requested: u32,
) -> u32 {
    let MessageKind::Event {
        extra_guests_allowed,
        ..
    } = kind
    else {
        return 0;
    };
    if !*extra_guests_allowed || status == EventRsvpStatus::NotGoing {
        0
    } else {
        requested.min(1)
    }
}

pub fn event_response_type(status: EventRsvpStatus) -> EventResponseType {
    match status {
        EventRsvpStatus::Going => EventResponseType::Going,
        EventRsvpStatus::NotGoing => EventResponseType::NotGoing,
        EventRsvpStatus::Maybe => EventResponseType::Maybe,
    }
}

pub async fn respond_event(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    status: EventRsvpStatus,
    extra_guests: u32,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &message_id) else {
        core.error(Some(chat), "That event is no longer available");
        return;
    };
    if !matches!(message.kind, MessageKind::Event { .. }) {
        core.error(Some(chat), "That message is not an event");
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "respond to the event");
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(&chat, &message_id))
        .flatten()
    else {
        core.error(Some(chat), "Could not respond: the event key is missing");
        return;
    };
    let Ok(chat_jid) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return;
    };
    let creator = match message_creator_jid(&core, &message) {
        Ok(creator) => creator,
        Err(error) => {
            tracing::warn!(error = %error, "could not resolve event creator");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't respond to the event. Try again.",
                    &error,
                ),
            );
            return;
        }
    };
    if let Err(error) = client
        .events()
        .respond_raw(
            chat_jid,
            message_id.as_str(),
            &creator,
            &secret,
            event_response_type(status),
            (extra_guests > 0).then_some(extra_guests as i32),
        )
        .await
    {
        tracing::warn!(error = %error, "could not respond to event");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't respond to the event. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    apply_local_event_rsvp(&core, &chat, &message_id, status, extra_guests);
}

pub(crate) fn apply_local_event_rsvp(
    core: &Core,
    chat: &ChatId,
    message_id: &MessageId,
    status: EventRsvpStatus,
    requested_extra_guests: u32,
) {
    let updated = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(fresh) = core.get_message(&chat, message_id) else {
            return;
        };
        let extra_guests =
            normalized_event_extra_guests(&fresh.kind, status, requested_extra_guests);
        let mut kind = fresh.kind;
        if kind.apply_event_rsvp(EventRsvp {
            user_id: UserId::new(core.own().id()),
            user_name: Some("You".to_owned()),
            status,
            extra_guests,
            timestamp: core.effective_now(),
        }) && core.checked(core.store.update_message_kind(&chat, message_id, &kind)) == Some(true)
        {
            Some(chat)
        } else {
            None
        }
    };
    if let Some(chat) = updated {
        core.emit_message(&chat, message_id);
    }
}

pub async fn join_group_invite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    group_jid: String,
    invite_code: String,
    expiration: Option<i64>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "join the group");
        return;
    };
    let invite_code = invite_code.trim();
    if invite_code.is_empty() {
        core.error(Some(chat), "This group invite has no code");
        return;
    }
    let admin = core
        .get_message(&chat, &message_id)
        .and_then(|message| message_creator_jid(&core, &message).ok());
    let result = match (jid_of(group_jid.trim()), admin) {
        (Ok(group), Some(admin)) => {
            client
                .groups()
                .join_with_invite_v4(group, invite_code, expiration.unwrap_or(0), admin)
                .await
        }
        _ => client.groups().join_with_invite_code(invite_code).await,
    };
    match result {
        Ok(JoinGroupResult::Joined(jid)) => {
            let group_chat = ChatId::new(jid.to_non_ad_string());
            group_info(core.clone(), Some(client.clone()), group_chat.clone()).await;
            if core.lacks_chat(&group_chat) {
                core.add_joined_group(&group_chat, None, now());
            }
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Ok(JoinGroupResult::PendingApproval(_)) => core.emit(BackendEvent::Toast {
            message: "Join request sent".to_owned(),
            is_error: false,
        }),
        Err(error) => {
            tracing::warn!(error = %error, "could not join group from invite");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't join the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
