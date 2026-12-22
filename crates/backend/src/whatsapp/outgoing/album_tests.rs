use super::*;
use crate::storage::ChatStore as _;
use crate::whatsapp::test_support::Rig;

fn item(path: PathBuf, kind: OutgoingMediaKind) -> crate::domain::AlbumItem {
    crate::domain::AlbumItem {
        path,
        kind,
        caption: None,
        hd: false,
        gif_playback: false,
    }
}

#[tokio::test]
async fn album_rejects_short_or_offline_requests_with_friendly_errors() {
    let rig = Rig::new();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let deliveries = album(
        rig.core.clone(),
        None,
        AlbumRequest {
            chat: chat.clone(),
            items: vec![
                item(PathBuf::from("/missing/a.jpg"), OutgoingMediaKind::Image),
                item(PathBuf::from("/missing/b.jpg"), OutgoingMediaKind::Image),
            ],
            reply_to: None,
            reply_chat: None,
        },
    )
    .await;
    assert!(deliveries.is_empty());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. }
            if message.contains("Not connected")
    )), "{events:?}");

    let rig = Rig::new();
    let deliveries = album(
        rig.core.clone(),
        None,
        AlbumRequest {
            chat: chat.clone(),
            items: vec![item(
                PathBuf::from("/missing/a.pdf"),
                OutgoingMediaKind::Document,
            )],
            reply_to: None,
            reply_chat: None,
        },
    )
    .await;
    assert!(deliveries.is_empty());
    assert!(rig.events().iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. }
            if message.contains("at least two")
    )));
}

#[test]
fn outgoing_ptv_uses_ptv_message_field() {
    let kind = build_attachment_kind(
        OutgoingMediaKind::Video,
        MediaMeta {
            mime_type: "video/mp4".into(),
            width: Some(320),
            height: Some(320),
            ..MediaMeta::default()
        },
        "note.mp4".into(),
        None,
        None,
        false,
        true,
    );
    assert!(matches!(kind, MessageKind::Video { ptv: true, .. }));
    let message = media_message_fields(
        &kind,
        UploadFields {
            url: "https://example.invalid/v".into(),
            direct_path: "/v".into(),
            media_key: [1; 32],
            file_enc_sha256: [2; 32],
            file_sha256: [3; 32],
            file_length: 10,
            media_key_timestamp: 1,
            streaming_sidecar: None,
        },
        None,
    )
    .unwrap();
    assert!(message.ptv_message.is_set());
    assert!(message.video_message.is_unset());
    let normal = build_attachment_kind(
        OutgoingMediaKind::Video,
        MediaMeta {
            mime_type: "video/mp4".into(),
            ..MediaMeta::default()
        },
        "clip.mp4".into(),
        None,
        None,
        false,
        false,
    );
    assert!(matches!(normal, MessageKind::Video { ptv: false, .. }));
}

#[tokio::test]
async fn album_reports_error_when_files_are_missing_even_when_body_is_valid() {
    let rig = Rig::new();
    let delivered = album(
        rig.core.clone(),
        None,
        AlbumRequest {
            chat: ChatId::new("15550001111@s.whatsapp.net"),
            items: vec![
                item(PathBuf::from("/missing/a.jpg"), OutgoingMediaKind::Image),
                item(PathBuf::from("/missing/b.mp4"), OutgoingMediaKind::Video),
            ],
            reply_to: None,
            reply_chat: None,
        },
    )
    .await;
    assert!(delivered.is_empty());
    assert!(rig.store.list_messages(&ChatId::new("15550001111@s.whatsapp.net"), None, 10).unwrap().is_empty());
}
