use super::*;

fn image(width: u32, height: u32) -> MediaMeta {
    MediaMeta {
        mime_type: "image/jpeg".into(),
        size_bytes: Some(320_000),
        width: Some(width),
        height: Some(height),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    }
}

fn voice(id: &'static str, from: &'static str, name: &'static str, ago: i64) -> MessageItem {
    msg(Msg {
        id,
        from,
        name,
        ago,
        kind: MessageKind::Audio {
            media: MediaMeta {
                mime_type: "audio/ogg; codecs=opus".into(),
                size_bytes: Some(38_000),
                status: MediaStatus::NotDownloaded,
                ..MediaMeta::default()
            },
            duration_secs: Some(27),
            ptt: true,
            waveform: (0..32).map(|i| (12 + (i * 37) % 84) as u8).collect(),
        },
    })
}

fn quote(id: &str, sender: &str, preview: &str) -> QuotedMessage {
    QuotedMessage {
        message_id: MessageId::new(id),
        sender_name: sender.into(),
        preview: preview.into(),
        thumbnail_path: None,
        remote_jid: None,
        from_me: sender == "You",
    }
}

fn said(id: &'static str, from: &'static str, name: &'static str, ago: i64, body: &str) -> MessageItem {
    msg(Msg {
        id,
        from,
        name,
        ago,
        kind: text(body),
    })
}

fn album(id: &'static str, ago: i64, width: u32, height: u32) -> MessageItem {
    msg(Msg {
        id,
        from: ADA,
        name: "Ada",
        ago,
        kind: MessageKind::Image {
            media: image(width, height),
            caption: None,
        },
    })
}

fn image_reply() -> MessageItem {
    let mut item = album("b20d", 2_700, 1_600, 1_000);
    item.reply_to = Some(quote("b20", "You", "This is the one from yesterday"));
    item.reactions = vec![react("😍", ME, "You")];
    item
}

fn conversation() -> Vec<MessageItem> {
    let mut reacted = said("b04", ADA, "Ada", 5_380, "Two quick things before the review:");
    reacted.reactions = vec![react("👍", BOB, "Bob"), react("👍", MIA, "Mia"), react("❤️", ME, "You")];
    let mut reply = said("b07", ME, "You", 5_200, "Yes, sending it now");
    reply.reply_to = Some(quote("b05", "Ada Lovelace", "Can you send me the latest file?"));
    let mut long = said(
        "b08",
        ME,
        "You",
        5_190,
        "I moved the summary to the first page, so everyone sees the numbers before the details. The rest of the document keeps the same order as last week.",
    );
    long.receipt = ReceiptState::Delivered;
    long.edited = true;
    let mut own_reacted = said("b11", ME, "You", 4_980, "Perfect");
    own_reacted.reactions = vec![react("🙌", ADA, "Ada")];
    let mut forwarded = said(
        "b13",
        BOB,
        "Bob",
        4_400,
        "The room is booked from 3 to 5. Bring your own charger, there are only two outlets.",
    );
    forwarded.forwarded = true;
    let mut starred = said("b14", BOB, "Bob", 4_390, "ok");
    starred.starred = true;
    let mut deleted = said("b17", MIA, "Mia", 4_000, "");
    deleted.deleted = true;
    let mut own_deleted = said("b18", ME, "You", 3_950, "");
    own_deleted.deleted = true;
    let mut failed = said("b26", ME, "You", 600, "Last one, I promise");
    failed.receipt = ReceiptState::Failed;
    let mut pending = said("b27", ME, "You", 590, "👀");
    pending.receipt = ReceiptState::Pending;
    let mut reply_group = said(
        "b15",
        MIA,
        "Mia",
        4_200,
        "That works for me. I'll be there ten minutes early to set up the projector.",
    );
    reply_group.reply_to = Some(quote("b13", "Bob", "The room is booked from 3 to 5. Bring your own charger, there are only two outlets."));
    vec![
        said("b01", ADA, "Ada", 90_000, "Good night! See you tomorrow"),
        said("b02", ADA, "Ada", 5_400, "Hi"),
        said("b03", ADA, "Ada", 5_395, "How are you?"),
        reacted,
        said("b05", ADA, "Ada", 5_300, "Can you send me the latest file?"),
        said("b06", ME, "You", 5_250, "Hey!"),
        reply,
        long,
        msg(Msg {
            id: "b09",
            from: ME,
            name: "You",
            ago: 5_100,
            kind: MessageKind::Document {
                media: MediaMeta {
                    mime_type: "application/pdf".into(),
                    size_bytes: Some(2_450_000),
                    status: MediaStatus::NotDownloaded,
                    ..MediaMeta::default()
                },
                file_name: "quarterly-report-final.pdf".into(),
                caption: None,
            },
        }),
        said("b10", ADA, "Ada", 5_000, "Got it, thank you 🙏"),
        own_reacted,
        voice("b12", ADA, "Ada", 4_900),
        forwarded,
        starred,
        reply_group,
        voice("b16", ME, "You", 4_100),
        deleted,
        own_deleted,
        msg(Msg {
            id: "b19",
            from: MIA,
            name: "Mia",
            ago: 3_600,
            kind: MessageKind::Image {
                media: image(1_600, 1_000),
                caption: None,
            },
        }),
        msg(Msg {
            id: "b20",
            from: ME,
            name: "You",
            ago: 3_000,
            kind: MessageKind::Image {
                media: image(900, 1_200),
                caption: Some("This is the one from yesterday".into()),
            },
        }),
        album("b20a", 2_900, 1_600, 1_000),
        album("b20b", 2_895, 900, 1_200),
        album("b20c", 2_890, 1_200, 1_200),
        image_reply(),
        said("b21", BOB, "Bob", 2_400, "😂😂😂"),
        said("b22", BOB, "Bob", 2_390, "🎉"),
        said("b23", ME, "You", 2_000, "❤️"),
        said(
            "b24",
            BOB,
            "Bob",
            1_800,
            "• Pack the banners\n• Print the badges\n• Confirm lunch with the venue",
        ),
        said("b25", ME, "You", 610, "On it"),
        failed,
        pending,
    ]
}

fn scene(s: &mut AppUiState, dark: bool, group: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    let chat = ChatId::new(if group { TEAM } else { ADA });
    let messages = conversation()
        .into_iter()
        .filter(|m| group || m.outgoing || m.sender_id.as_str() == ADA)
        .map(|mut m| {
            m.chat_id = chat.clone();
            m
        })
        .collect();
    s.chat.messages.insert(chat.clone(), messages);
    s.chat.has_more.insert(chat.clone(), false);
    let _ = s.chat.active_chat.step(ActiveChatEvent::Open(chat));
    s.composer.composer_draft = rune::TextEdit::new("");
    s.chat.timeline = Default::default();
}

pub fn bubbles_group_dark(s: &mut AppUiState) {
    scene(s, true, true);
}

pub fn bubbles_group_light(s: &mut AppUiState) {
    scene(s, false, true);
}

pub fn bubbles_direct_dark(s: &mut AppUiState) {
    scene(s, true, false);
}

pub fn bubbles_direct_light(s: &mut AppUiState) {
    scene(s, false, false);
}
