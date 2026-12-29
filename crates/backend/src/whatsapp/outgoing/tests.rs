use super::*;

#[test]
fn cross_chat_reply_sets_remote_jid_and_stages_origin_chat() {
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::{core::Core, jid};
    let (_app, worker) = crate::bridge::channel(None);
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let core = Core::new(store.clone(), worker.sink(), std::env::temp_dir());
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);
    let ana = "15550001111@s.whatsapp.net";
    let sender = jid::parse(ana).unwrap();
    let group = ChatId::new("1203630000@g.us");
    let dm = ChatId::new(ana);
    store.upsert_chat(&core.blank_chat(&group)).unwrap();
    store.upsert_chat(&core.blank_chat(&dm)).unwrap();
    let original_id = MessageId::new("G1");
    let original = MessageItem {
        id: original_id.clone(),
        chat_id: group.clone(),
        sender_id: UserId::new(ana),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        seq: 0,
        kind: MessageKind::Text("hello group".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_message(&original).unwrap();
    core.remember_wire_sender(&group, &original_id, &sender);

    let delivery = super::text_replying(
        &core,
        &dm,
        "private reply".into(),
        Some(&original_id),
        Some(&group),
        Vec::new(),
    )
    .unwrap();
    let context = delivery.message.context_info().unwrap();
    assert_eq!(context.remote_jid.as_deref(), Some(group.as_str()));
    assert_eq!(context.stanza_id.as_deref(), Some(original_id.as_str()));
    assert_eq!(context.participant.as_deref(), Some(ana));
    assert!(context.quoted_message.as_option().is_some());
    let stored = store.get_message(&dm, &delivery.id).unwrap().unwrap();
    let quoted = stored.reply_to.unwrap();
    assert_eq!(quoted.message_id, original_id);
    assert_eq!(quoted.remote_jid, Some(group.clone()));
    assert_eq!(quoted.preview, "hello group");

    let same_chat = super::text_replying(
        &core,
        &group,
        "same chat".into(),
        Some(&original_id),
        Some(&group),
        Vec::new(),
    )
    .unwrap();
    let context = same_chat.message.context_info().unwrap();
    assert_eq!(context.remote_jid, None);
    assert_eq!(context.stanza_id.as_deref(), Some(original_id.as_str()));
    let stored = store.get_message(&group, &same_chat.id).unwrap().unwrap();
    assert_eq!(stored.reply_to.unwrap().remote_jid, None);
}

#[test]
fn contact_vcards_round_trip_through_phone_extraction() {
    let vcard = contact_vcard("Ada Lovelace", "15551234567");
    assert!(vcard.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
    assert!(vcard.contains("FN:Ada Lovelace\r\n"));
    assert!(vcard.contains("TEL;TYPE=CELL:+15551234567\r\n"));
    assert_eq!(extract_vcard_phones(&vcard), vec!["15551234567"]);
    let escaped = contact_vcard("Ana; María, López", "573001234567");
    assert!(escaped.contains("FN:Ana\\; María\\, López"));
    assert_eq!(extract_vcard_phones(&escaped), vec!["573001234567"]);
}

#[test]
fn ogg_voice_notes_advertise_ogg_opus_mime() {
    assert_eq!(
        mime_for(Path::new("note.ogg"), OutgoingMediaKind::Audio),
        "audio/ogg; codecs=opus"
    );
    assert_eq!(
        mime_for(Path::new("note.ogg"), OutgoingMediaKind::Document),
        "audio/ogg; codecs=opus"
    );
}

#[test]
fn parses_open_graph_and_html_title() {
    let html = r#"<html><head><meta property="og:title" content="Hello &amp; welcome"><meta content="A description" property="og:description"><title>Fallback</title></head></html>"#;
    let (title, description) = parse_open_graph(html);
    assert_eq!(title.as_deref(), Some("Hello & welcome"));
    assert_eq!(description.as_deref(), Some("A description"));

    let fallback = r#"<html><head><title>  Page   Title &#39;x&#39; </title></head></html>"#;
    assert_eq!(
        parse_open_graph(fallback).0.as_deref(),
        Some("Page Title 'x'")
    );

    let empty = "<html><head></head></html>";
    assert_eq!(parse_open_graph(empty), (None, None));
}

#[test]
fn wraps_view_once_media_and_sets_ephemeral_send_options() {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let wrapped = wrap_view_once(inner.clone(), true);
    let decoded = wrapped
        .view_once_message_v2
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option())
        .unwrap();
    assert_eq!(
        decoded
            .image_message
            .as_option()
            .and_then(|image| image.view_once),
        Some(true)
    );
    let plain = wrap_view_once(inner, false);
    assert!(plain.image_message.is_set());
    assert!(!plain.view_once_message_v2.is_set());

    let mut audio = wa::message::AudioMessage::default();
    audio.mimetype = Some("audio/ogg; codecs=opus".into());
    audio.ptt = Some(true);
    let mut voice = wa::Message::default();
    voice.audio_message = MessageField::some(audio);
    let wrapped_voice = wrap_view_once(voice, true);
    assert!(wrapped_voice.view_once_message_v2.is_unset());
    let decoded_voice = wrapped_voice
        .view_once_message_v2_extension
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option())
        .unwrap();
    assert_eq!(
        decoded_voice
            .audio_message
            .as_option()
            .and_then(|audio| audio.view_once),
        Some(true)
    );
    assert!(decoded_voice.audio_message.as_option().unwrap().ptt.unwrap());

    let id = whatsapp_rust::MessageId::new("M1").unwrap();
    let options = send_options(id, 86_400);
    assert_eq!(options.ephemeral_expiration, Some(86_400));
    let id = whatsapp_rust::MessageId::new("M2").unwrap();
    assert_eq!(send_options(id, 0).ephemeral_expiration, None);
}

#[test]
fn extracts_only_https_urls_from_text() {
    assert_eq!(
        convert::first_https_url("see https://example.com/a?b=1."),
        Some("https://example.com/a?b=1".into())
    );
    assert_eq!(convert::first_https_url("http://example.com"), None);
    assert_eq!(convert::first_https_url("no url"), None);
}

#[test]
fn image_processing_generates_thumbnails_and_scales_standard_quality() {
    use crate::media::test_dir::TestDir;
    let dir = TestDir::new();
    let big = dir.path().join("big.png");
    image::RgbaImage::from_pixel(2000, 1000, image::Rgba([20, 140, 90, 255]))
        .save(&big)
        .unwrap();
    assert_eq!(image_dimensions(&big), Some((2000, 1000)));
    let thumbnail = generate_jpeg_thumbnail(&big, THUMBNAIL_MAX_SIDE).unwrap();
    assert!(thumbnail.starts_with(&[0xff, 0xd8]));
    let decoded = image::load_from_memory(&thumbnail).unwrap();
    assert_eq!(decoded.dimensions(), (320, 160));

    let standard = process_outgoing_image(&big, false).unwrap();
    assert_eq!((standard.width, standard.height), (1600, 800));
    assert!(standard.thumbnail.starts_with(&[0xff, 0xd8]));
    let encoded = standard.encoded.unwrap();
    let decoded = image::load_from_memory(&encoded).unwrap();
    assert_eq!(decoded.dimensions(), (1600, 800));

    let hd = process_outgoing_image(&big, true).unwrap();
    assert_eq!((hd.width, hd.height), (2000, 1000));
    assert!(hd.encoded.is_some());
    assert!(hd.thumbnail.starts_with(&[0xff, 0xd8]));

    let huge = dir.path().join("huge.png");
    image::RgbaImage::from_pixel(5000, 100, image::Rgba([1, 2, 3, 255]))
        .save(&huge)
        .unwrap();
    let hd = process_outgoing_image(&huge, true).unwrap();
    assert_eq!((hd.width, hd.height), (4096, 82));
    assert!(hd.encoded.is_some());
}

#[test]
fn group_avatar_is_scaled_within_640_and_encoded_as_jpeg() {
    use crate::media::test_dir::TestDir;
    let dir = TestDir::new();
    let large = dir.path().join("large.png");
    image::RgbaImage::from_pixel(1280, 960, image::Rgba([10, 120, 200, 255]))
        .save(&large)
        .unwrap();
    let encoded = encode_group_avatar(&large).unwrap();
    assert!(encoded.starts_with(&[0xff, 0xd8]));
    let decoded = image::load_from_memory(&encoded).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (640, 480));

    let small = dir.path().join("small.png");
    image::RgbaImage::from_pixel(120, 80, image::Rgba([1, 2, 3, 255]))
        .save(&small)
        .unwrap();
    let encoded = encode_group_avatar(&small).unwrap();
    let decoded = image::load_from_memory(&encoded).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (120, 80));
    assert_eq!(encode_group_avatar(&dir.path().join("missing.png")), None);
}

#[test]
fn image_dimensions_read_webp_png_and_jpeg() {
    use crate::media::test_dir::TestDir;
    let dir = TestDir::new();
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        18,
        image::Rgba([7, 8, 9, 255]),
    ));
    let png = dir.path().join("a.png");
    image.save(&png).unwrap();
    assert_eq!(image_dimensions(&png), Some((32, 18)));
    let jpeg = dir.path().join("a.jpg");
    image.save(&jpeg).unwrap();
    assert_eq!(image_dimensions(&jpeg), Some((32, 18)));
    let mut cursor = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut cursor, image::ImageFormat::WebP)
        .unwrap();
    let webp = dir.path().join("a.webp");
    std::fs::write(&webp, cursor.into_inner()).unwrap();
    assert_eq!(image_dimensions(&webp), Some((32, 18)));
    assert_eq!(image_dimensions(&dir.path().join("missing.png")), None);
}

#[test]
fn outgoing_media_wire_sets_gif_playback_and_image_thumbnail() {
    use crate::media::test_dir::TestDir;
    let dir = TestDir::new();
    let photo = dir.path().join("photo.png");
    image::RgbaImage::from_pixel(20, 10, image::Rgba([5, 20, 30, 255]))
        .save(&photo)
        .unwrap();
    let thumbnail_bytes = generate_jpeg_thumbnail(&photo, THUMBNAIL_MAX_SIDE).unwrap();
    let thumbnail = dir.path().join("photo.thumb.jpg");
    std::fs::write(&thumbnail, &thumbnail_bytes).unwrap();
    let upload = || UploadFields {
        url: "https://example.invalid/upload".into(),
        direct_path: "/v/upload".into(),
        media_key: [1; 32],
        file_enc_sha256: [2; 32],
        file_sha256: [3; 32],
        file_length: 10,
        media_key_timestamp: 0,
        streaming_sidecar: None,
    };
    let image_kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/png".into(),
            width: Some(20),
            height: Some(10),
            local_path: Some(photo),
            thumbnail_path: Some(thumbnail),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    let wire = media_message_fields(&image_kind, upload(), None).unwrap();
    let image = wire.image_message.as_option().unwrap();
    assert_eq!(
        image.jpeg_thumbnail.as_deref(),
        Some(thumbnail_bytes.as_slice())
    );
    assert_eq!((image.width, image.height), (Some(20), Some(10)));

    let video_kind = build_attachment_kind(
        OutgoingMediaKind::Video,
        MediaMeta {
            mime_type: "video/mp4".into(),
            ..MediaMeta::default()
        },
        "clip.mp4".into(),
        None,
        None,
        true,
        false,
    );
    assert!(matches!(
        video_kind,
        MessageKind::Video {
            gif_playback: true,
            ..
        }
    ));
    let wire = media_message_fields(&video_kind, upload(), None).unwrap();
    assert_eq!(
        wire.video_message.as_option().unwrap().gif_playback,
        Some(true)
    );
}

#[test]
fn reads_image_sizes() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend_from_slice(&640u32.to_be_bytes());
    png.extend_from_slice(&480u32.to_be_bytes());
    assert_eq!(image_size(&png), Some((640, 480)));
    let jpeg = [
        0xff, 0xd8, 0xff, 0xe0, 0x00, 0x02, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x20, 0x00, 0x40,
    ];
    assert_eq!(image_size(&jpeg), Some((64, 32)));
    assert_eq!(image_size(b"nope"), None);
    assert_eq!(image_size(&[0xff, 0xd8, 0xff]), None);
}

#[test]
fn delivery_pipeline_marks_sent_or_fails_and_dismisses_missing() {
    let (phase, effects) = step_delivery(DeliveryPhase::Queued, DeliveryEvent::MessageMissing);
    assert_eq!(phase, DeliveryPhase::Dismissed);
    assert_eq!(effects, vec![DeliveryEffect::ClearSending]);
    let (phase, effects) = step_delivery(DeliveryPhase::Queued, DeliveryEvent::BeginSend);
    assert_eq!(phase, DeliveryPhase::Sending);
    assert!(effects.is_empty());
    let (phase, effects) = step_delivery(phase, DeliveryEvent::SendSucceeded);
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    assert_eq!(effects, vec![DeliveryEffect::AwaitServerAck]);
    let (phase, effects) = step_delivery(
        DeliveryPhase::Sending,
        DeliveryEvent::SendFailed {
            error: "timed out".into(),
        },
    );
    assert_eq!(
        phase,
        DeliveryPhase::Failed {
            error: "timed out".into()
        }
    );
    assert_eq!(
        effects,
        vec![
            DeliveryEffect::ClearSending,
            DeliveryEffect::Fail {
                error: "timed out".into()
            },
        ]
    );
}

#[test]
fn upload_pipeline_reports_failures_and_ready_raw_messages() {
    let (phase, _) = step_upload(UploadPhase::Preparing, UploadEvent::UploadStarted);
    assert_eq!(phase, UploadPhase::Uploading);
    let (phase, _) = step_upload(phase, UploadEvent::UploadSucceeded);
    assert_eq!(phase, UploadPhase::Building);
    let (phase, effects) = step_upload(phase, UploadEvent::Built);
    assert_eq!(phase, UploadPhase::Ready);
    assert_eq!(effects, vec![UploadEffect::RawReady]);
    let (phase, effects) = step_upload(
        UploadPhase::Uploading,
        UploadEvent::UploadFailed {
            error: "offline".into(),
        },
    );
    assert_eq!(phase, UploadPhase::Failed);
    assert_eq!(
        effects,
        vec![UploadEffect::ReportFailure {
            error: "offline".into()
        }]
    );
    let (phase, effects) = step_upload(
        UploadPhase::Building,
        UploadEvent::BuildFailed {
            error: "invalid".into(),
        },
    );
    assert_eq!(phase, UploadPhase::Failed);
    assert_eq!(
        effects,
        vec![UploadEffect::ReportFailure {
            error: "invalid".into()
        }]
    );
}

#[test]
fn resend_machine_resends_failed_or_stuck_messages_only() {
    let (phase, _) = step_resend(
        ResendPhase::Idle,
        ResendEvent::Inspect {
            outgoing: false,
            receipt: ReceiptState::Failed,
            in_flight: false,
        },
    );
    assert_eq!(phase, ResendPhase::Ineligible);
    let (phase, effects) = step_resend(
        phase,
        ResendEvent::Retry {
            raw_available: true,
        },
    );
    assert_eq!(phase, ResendPhase::Ineligible);
    assert!(effects.is_empty());
    let (phase, _) = step_resend(
        ResendPhase::Idle,
        ResendEvent::Inspect {
            outgoing: true,
            receipt: ReceiptState::Pending,
            in_flight: true,
        },
    );
    assert_eq!(phase, ResendPhase::InFlightPending);
    let (phase, effects) = step_resend(
        phase,
        ResendEvent::Retry {
            raw_available: false,
        },
    );
    assert_eq!(phase, ResendPhase::InFlightPending);
    assert!(effects.is_empty());
    let (phase, _) = step_resend(
        ResendPhase::Idle,
        ResendEvent::Inspect {
            outgoing: true,
            receipt: ReceiptState::Failed,
            in_flight: false,
        },
    );
    assert_eq!(phase, ResendPhase::Failed);
    let (phase, effects) = step_resend(
        phase,
        ResendEvent::Retry {
            raw_available: false,
        },
    );
    assert_eq!(phase, ResendPhase::Reuploading);
    assert_eq!(
        effects,
        vec![
            ResendEffect::MarkPending,
            ResendEffect::TrackSending,
            ResendEffect::NotifyPending,
            ResendEffect::RefreshPreview,
        ]
    );
    let (phase, _) = step_resend(
        ResendPhase::Idle,
        ResendEvent::Inspect {
            outgoing: true,
            receipt: ReceiptState::Pending,
            in_flight: false,
        },
    );
    assert_eq!(phase, ResendPhase::StuckPending);
    let (phase, _) = step_resend(
        phase,
        ResendEvent::Retry {
            raw_available: true,
        },
    );
    assert_eq!(phase, ResendPhase::ResentRaw);
}
