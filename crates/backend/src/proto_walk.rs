use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::RECURSION_LIMIT;

pub(crate) fn visit_context_info_mut(
    msg: &mut wa::Message,
    f: &mut impl FnMut(&mut wa::ContextInfo) -> bool,
) -> bool {
    visit_context_info_bounded(msg, 0, f)
}

fn visit_context_info_bounded(
    msg: &mut wa::Message,
    depth: u32,
    f: &mut impl FnMut(&mut wa::ContextInfo) -> bool,
) -> bool {
    if depth >= RECURSION_LIMIT {
        return false;
    }
    let mut changed = false;
    macro_rules! visit_ctx {
        ($($field:ident),+ $(,)?) => {
            $(
                if let Some(inner) = msg.$field.as_option_mut()
                    && let Some(ctx) = inner.context_info.as_option_mut()
                {
                    changed |= f(ctx);
                }
            )+
        };
    }
    visit_ctx!(
        extended_text_message,
        image_message,
        video_message,
        ptv_message,
        audio_message,
        document_message,
        sticker_message,
        location_message,
        live_location_message,
        contact_message,
        contacts_array_message,
        buttons_message,
        buttons_response_message,
        list_message,
        list_response_message,
        template_message,
        template_button_reply_message,
        interactive_message,
        interactive_response_message,
        poll_creation_message,
        poll_creation_message_v2,
        poll_creation_message_v3,
        product_message,
        order_message,
        group_invite_message,
        event_message,
        sticker_pack_message,
        newsletter_admin_invite_message,
        poll_creation_message_v5,
        poll_creation_message_v6,
        call,
        request_phone_number_message,
        message_history_bundle,
        album_message,
        poll_result_snapshot_message,
        rich_response_message,
        message_history_notice,
        newsletter_follower_invite_message_v2,
        poll_result_snapshot_message_v3,
        event_invite_message,
        split_payment_message,
        music_message,
        instant_image_message,
        request_location_message,
        instant_video_message,
        payment_details_message,
    );
    macro_rules! recurse_wrapper {
        ($($wrapper:ident),+ $(,)?) => {
            $(
                if let Some(wrapper) = msg.$wrapper.as_option_mut()
                    && let Some(inner) = wrapper.message.as_option_mut()
                {
                    changed |= visit_context_info_bounded(inner, depth + 1, f);
                }
            )+
        };
    }
    recurse_wrapper!(
        ephemeral_message,
        view_once_message,
        view_once_message_v2,
        view_once_message_v2_extension,
        device_sent_message,
        document_with_caption_message,
        edited_message,
        group_mentioned_message,
        bot_invoke_message,
        lottie_sticker_message,
        event_cover_image,
        status_mention_message,
        poll_creation_option_image_message,
        associated_child_message,
        group_status_mention_message,
        poll_creation_message_v4,
        status_add_yours,
        group_status_message,
        limit_sharing_message,
        bot_task_message,
        question_message,
        group_status_message_v2,
        bot_forwarded_message,
        question_reply_message,
        newsletter_admin_profile_message,
        newsletter_admin_profile_message_v2,
        spoiler_message,
        newsletter_admin_profile_status_message,
        bot_platform_registration_success_message,
        newsletter_scheduled_message,
        acp2_setting_message,
        audio_sticker_message,
        bot_group_participant_message,
        comment_message,
    );
    if let Some(payment) = msg.send_payment_message.as_option_mut()
        && let Some(note) = payment.note_message.as_option_mut()
    {
        changed |= visit_context_info_bounded(note, depth + 1, f);
    }
    if let Some(payment) = msg.request_payment_message.as_option_mut()
        && let Some(note) = payment.note_message.as_option_mut()
    {
        changed |= visit_context_info_bounded(note, depth + 1, f);
    }
    if let Some(proto) = msg.protocol_message.as_option_mut()
        && let Some(inner) = proto.edited_message.as_option_mut()
    {
        changed |= visit_context_info_bounded(inner, depth + 1, f);
    }
    changed
}

pub(crate) fn unwrap_first_inner_mut(msg: &mut wa::Message) -> Option<&mut wa::Message> {
    macro_rules! first_inner {
        ($($wrapper:ident),+ $(,)?) => {
            $(
                if msg.$wrapper.as_option().is_some_and(|w| w.message.is_set()) {
                    return msg.$wrapper.as_option_mut().and_then(|w| w.message.as_option_mut());
                }
            )+
        };
    }
    first_inner!(
        associated_child_message,
        view_once_message,
        view_once_message_v2,
        view_once_message_v2_extension,
        document_with_caption_message,
        ephemeral_message,
        group_mentioned_message,
        edited_message,
        lottie_sticker_message,
        device_sent_message,
        bot_invoke_message,
        event_cover_image,
        status_mention_message,
        poll_creation_option_image_message,
        group_status_mention_message,
        poll_creation_message_v4,
        status_add_yours,
        group_status_message,
        limit_sharing_message,
        bot_task_message,
        question_message,
        group_status_message_v2,
        bot_forwarded_message,
        question_reply_message,
        newsletter_admin_profile_message,
        newsletter_admin_profile_message_v2,
        spoiler_message,
        newsletter_admin_profile_status_message,
        bot_platform_registration_success_message,
        newsletter_scheduled_message,
        acp2_setting_message,
        audio_sticker_message,
        bot_group_participant_message,
        comment_message,
    );
    None
}
