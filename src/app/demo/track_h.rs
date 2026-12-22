use super::*;
use crate::domain::{ChatId, MediaViewFilter, MediaViewSort, ThemePreference};
use crate::ui::state::{
    CameraEvent, ExportDialogPhase, GlobalMediaEvent, GlobalMediaPhase, LoadState, NavSection,
    SettingsTab, StorageDialogPhase,
};

pub fn camera_preview(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::FirstFrame);
}

pub fn camera_preview_light(s: &mut AppUiState) {
    chat_light(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::FirstFrame);
}

pub fn camera_captured(s: &mut AppUiState) {
    camera_preview(s);
    let _ = s.camera.step(CameraEvent::TakePhoto);
    let _ = s.camera.step(CameraEvent::PhotoTaken {
        path: std::path::PathBuf::from("/tmp/whatsapp-rune-demo-camera.png"),
    });
}

pub fn camera_captured_light(s: &mut AppUiState) {
    camera_preview_light(s);
    let _ = s.camera.step(CameraEvent::TakePhoto);
    let _ = s.camera.step(CameraEvent::PhotoTaken {
        path: std::path::PathBuf::from("/tmp/whatsapp-rune-demo-camera.png"),
    });
}

pub fn camera_failed(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::Failed {
        message: "Couldn't open the camera. It may be in use by another app.".to_owned(),
    });
}

pub fn camera_failed_light(s: &mut AppUiState) {
    chat_light(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::Failed {
        message: "Couldn't open the camera. It may be in use by another app.".to_owned(),
    });
}

pub fn settings_media_light(s: &mut AppUiState) {
    chat_light(s);
    s.settings.theme = ThemePreference::Light;
    seed_storage_demo(s);
    s.storage.phase = StorageDialogPhase::Closed;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::Media));
}

fn demo_media_item(
    id: &str,
    chat: &str,
    sender: &str,
    name: &str,
    ts: i64,
    kind: MessageKind,
) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new(sender),
        sender_name: name.into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind,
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
    }
}

fn seed_global_media(s: &mut AppUiState) {
    let now = now_ts();
    let image_media = |size: u64| MediaMeta {
        mime_type: "image/jpeg".into(),
        size_bytes: Some(size),
        width: Some(1600),
        height: Some(1000),
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    };
    let items = vec![
        demo_media_item(
            "gm-doc",
            MIA,
            MIA,
            "Mia Chen",
            now - 2 * 3_600,
            MessageKind::Document {
                media: MediaMeta {
                    mime_type: "application/pdf".into(),
                    size_bytes: Some(2_450_000),
                    status: MediaStatus::NotDownloaded,
                    ..MediaMeta::default()
                },
                file_name: "launch-brief.pdf".into(),
                caption: None,
            },
        ),
        demo_media_item(
            "gm-image-1",
            TEAM,
            ADA,
            "Ada Lovelace",
            now - 5 * 3_600,
            MessageKind::Image {
                media: image_media(482_113),
                caption: Some("Release notes preview".into()),
            },
        ),
        demo_media_item(
            "gm-video",
            ADA,
            ADA,
            "Ada Lovelace",
            now - 26 * 3_600,
            MessageKind::Video {
                media: MediaMeta {
                    mime_type: "video/mp4".into(),
                    size_bytes: Some(12_400_000),
                    status: MediaStatus::NotDownloaded,
                    ..MediaMeta::default()
                },
                caption: Some("Demo clip".into()),
                duration_secs: Some(18),
                gif_playback: false,
                ptv: false,
            },
        ),
        demo_media_item(
            "gm-link",
            BOB,
            BOB,
            "Bob Martínez",
            now - 30 * 3_600,
            MessageKind::Text("Read the launch post https://example.com/launch".into()),
        ),
        demo_media_item(
            "gm-image-2",
            TEAM,
            BOB,
            "Bob Martínez",
            now - 40 * 86_400,
            MessageKind::Image {
                media: image_media(310_000),
                caption: Some("Team offsite".into()),
            },
        ),
    ];
    s.chat_list.nav_section = NavSection::Media;
    s.media_view.phase = GlobalMediaPhase::Loaded;
    s.media_view.filter = MediaViewFilter::All;
    s.media_view.sort = MediaViewSort::Newest;
    s.media_view.messages = items;
    s.media_view.has_more = false;
    s.media_view.loading_more = false;
    s.media_view.selected.clear();
}

pub fn global_media_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_global_media(s);
}

pub fn global_media_light(s: &mut AppUiState) {
    chat_light(s);
    seed_global_media(s);
}

pub fn global_media_selected_dark(s: &mut AppUiState) {
    global_media_dark(s);
    let _ = s.media_view.step(GlobalMediaEvent::ToggleSelect {
        chat: ChatId::new(MIA),
        message_id: MessageId::new("gm-doc"),
    });
    let _ = s.media_view.step(GlobalMediaEvent::ToggleSelect {
        chat: ChatId::new(TEAM),
        message_id: MessageId::new("gm-image-1"),
    });
}

pub fn global_media_selected_light(s: &mut AppUiState) {
    global_media_light(s);
    let _ = s.media_view.step(GlobalMediaEvent::ToggleSelect {
        chat: ChatId::new(MIA),
        message_id: MessageId::new("gm-doc"),
    });
    let _ = s.media_view.step(GlobalMediaEvent::ToggleSelect {
        chat: ChatId::new(TEAM),
        message_id: MessageId::new("gm-image-1"),
    });
}

pub fn media_delete_confirm_dark(s: &mut AppUiState) {
    global_media_selected_dark(s);
    let _ = s.media_view.step(GlobalMediaEvent::RequestDelete);
}

pub fn media_delete_confirm_light(s: &mut AppUiState) {
    global_media_selected_light(s);
    let _ = s.media_view.step(GlobalMediaEvent::RequestDelete);
}

pub fn gallery_selection_dark(s: &mut AppUiState) {
    chat_dark(s);
    let team = ChatId::new(TEAM);
    let messages = s.chat.messages.get(&team).cloned().unwrap_or_default();
    s.media.gallery_cache.insert(team.clone(), messages.clone());
    s.open_gallery(team.clone());
    let effect = s.media.gallery.step(crate::ui::state::GalleryEvent::Loaded {
        chat: team.clone(),
        messages,
    });
    s.apply_effect(effect);
    if let Some(id) = s
        .media
        .gallery
        .state()
        .and_then(|gallery| gallery.messages.first().map(|m| m.id.clone()))
    {
        s.toggle_gallery_selection(&team, &id);
    }
}

pub fn gallery_selection_light(s: &mut AppUiState) {
    chat_light(s);
    let team = ChatId::new(TEAM);
    let messages = s.chat.messages.get(&team).cloned().unwrap_or_default();
    s.media.gallery_cache.insert(team.clone(), messages.clone());
    s.open_gallery(team.clone());
    let effect = s.media.gallery.step(crate::ui::state::GalleryEvent::Loaded {
        chat: team.clone(),
        messages,
    });
    s.apply_effect(effect);
    if let Some(id) = s
        .media
        .gallery
        .state()
        .and_then(|gallery| gallery.messages.first().map(|m| m.id.clone()))
    {
        s.toggle_gallery_selection(&team, &id);
    }
}

fn seed_export_scope(s: &mut AppUiState) {
    s.request_export_chat(ChatId::new(TEAM));
}

pub fn export_scope_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_export_scope(s);
}

pub fn export_scope_light(s: &mut AppUiState) {
    chat_light(s);
    seed_export_scope(s);
}

fn seed_export_locked(s: &mut AppUiState) {
    let team = ChatId::new(TEAM);
    if let Some(summary) = s.chat_mut(&team) {
        summary.locked = true;
    }
    s.request_export_chat(team);
}

pub fn export_locked_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_export_locked(s);
}

pub fn export_locked_light(s: &mut AppUiState) {
    chat_light(s);
    seed_export_locked(s);
}

fn seed_export_progress(s: &mut AppUiState, done: u64, total: u64) {
    s.export.phase = ExportDialogPhase::Exporting {
        export_id: 1,
        chat: ChatId::new(TEAM),
        done,
        total,
    };
}

pub fn export_progress_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_export_progress(s, 14, 40);
}

pub fn export_progress_light(s: &mut AppUiState) {
    chat_light(s);
    seed_export_progress(s, 14, 40);
}

pub fn export_cancelling_dark(s: &mut AppUiState) {
    chat_dark(s);
    s.export.phase = ExportDialogPhase::Cancelling {
        export_id: 1,
        chat: ChatId::new(TEAM),
    };
}

pub fn export_cancelling_light(s: &mut AppUiState) {
    chat_light(s);
    s.export.phase = ExportDialogPhase::Cancelling {
        export_id: 1,
        chat: ChatId::new(TEAM),
    };
}

fn team_storage_files() -> crate::domain::StorageChatFiles {
    let chat_id = ChatId::new(TEAM);
    crate::domain::StorageChatFiles {
        chat_id,
        title: "Design Team".into(),
        files: vec![
            crate::domain::StorageFileEntry {
                chat_id: ChatId::new(TEAM),
                chat_title: "Design Team".into(),
                path: std::path::PathBuf::from("/tmp/demo-media/workshop-cover.jpg"),
                file_name: "workshop-cover.jpg".into(),
                size_bytes: 7_200_000,
                irreplaceable: true,
                message_count: 2,
            },
            crate::domain::StorageFileEntry {
                chat_id: ChatId::new(TEAM),
                chat_title: "Design Team".into(),
                path: std::path::PathBuf::from("/tmp/demo-media/demo-clip.mp4"),
                file_name: "demo-clip.mp4".into(),
                size_bytes: 5_200_000,
                irreplaceable: false,
                message_count: 1,
            },
            crate::domain::StorageFileEntry {
                chat_id: ChatId::new(TEAM),
                chat_title: "Design Team".into(),
                path: std::path::PathBuf::from("/tmp/demo-media/mockups.pdf"),
                file_name: "mockups.pdf".into(),
                size_bytes: 120_000,
                irreplaceable: false,
                message_count: 1,
            },
        ],
    }
}

pub(super) fn seed_storage_demo(s: &mut AppUiState) {
    let team_files = team_storage_files();
    let large_files: Vec<crate::domain::StorageFileEntry> = team_files
        .files
        .iter()
        .filter(|file| file.size_bytes > crate::domain::LARGE_FILE_THRESHOLD_BYTES)
        .cloned()
        .collect();
    let overview = crate::domain::StorageOverview {
        total_cache_bytes: 18_400_000,
        chats: vec![
            crate::domain::StorageChatEntry {
                chat_id: ChatId::new(TEAM),
                title: "Design Team".into(),
                size_bytes: 12_520_000,
                file_count: 3,
                irreplaceable_count: 1,
            },
            crate::domain::StorageChatEntry {
                chat_id: ChatId::new(ADA),
                title: "Ada Lovelace".into(),
                size_bytes: 4_800_000,
                file_count: 2,
                irreplaceable_count: 0,
            },
            crate::domain::StorageChatEntry {
                chat_id: ChatId::new(MIA),
                title: "Mia Chen".into(),
                size_bytes: 1_080_000,
                file_count: 1,
                irreplaceable_count: 1,
            },
        ],
        large_files,
    };
    s.storage.chat_cache.insert(ChatId::new(TEAM), team_files);
    s.storage.overview = Some(overview);
    s.storage.overview_load = LoadState::Loaded;
    s.storage.phase = StorageDialogPhase::Overview;
    s.storage.selected.clear();
}

pub fn storage_manager_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_storage_demo(s);
}

pub fn storage_manager_light(s: &mut AppUiState) {
    chat_light(s);
    seed_storage_demo(s);
}

fn seed_storage_chat(s: &mut AppUiState) {
    seed_storage_demo(s);
    let team = ChatId::new(TEAM);
    let files = s.storage.chat_cache.get(&team).cloned().unwrap();
    s.storage.phase = StorageDialogPhase::Chat { chat: team };
    s.storage.chat_load = LoadState::Loaded;
    s.storage.chat_files = Some(files);
}

pub fn storage_chat_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_storage_chat(s);
}

pub fn storage_chat_light(s: &mut AppUiState) {
    chat_light(s);
    seed_storage_chat(s);
}

fn seed_storage_confirm(s: &mut AppUiState) {
    seed_storage_chat(s);
    let team = ChatId::new(TEAM);
    if let Some(files) = s.storage.chat_files.as_ref() {
        for file in &files.files {
            s.storage
                .selected
                .insert((team.clone(), file.path.clone()));
        }
    }
    let _ = s
        .storage
        .step(crate::ui::state::StorageEvent::RequestDelete);
}

pub fn storage_confirm_first_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_storage_confirm(s);
}

pub fn storage_confirm_first_light(s: &mut AppUiState) {
    chat_light(s);
    seed_storage_confirm(s);
}

pub fn storage_confirm_second_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_storage_confirm(s);
    let _ = s.storage.step(crate::ui::state::StorageEvent::ConfirmNext);
}

pub fn storage_confirm_second_light(s: &mut AppUiState) {
    chat_light(s);
    seed_storage_confirm(s);
    let _ = s.storage.step(crate::ui::state::StorageEvent::ConfirmNext);
}

fn seed_clear_chat_media(s: &mut AppUiState) {
    seed_storage_demo(s);
    s.storage.phase = StorageDialogPhase::Closed;
    s.request_clear_chat(ChatId::new(TEAM));
    s.toggle_clear_media_only();
}

pub fn clear_chat_media_dark(s: &mut AppUiState) {
    chat_dark(s);
    seed_clear_chat_media(s);
}

pub fn clear_chat_media_light(s: &mut AppUiState) {
    chat_light(s);
    seed_clear_chat_media(s);
}
