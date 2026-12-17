#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};
use whatsapp_rune::bridge::{self, BackendEvent, OutgoingMediaKind, UiCommand};
use whatsapp_rune::desktop::classify_dropped_files;
use whatsapp_rune::domain::{
    ActiveCallState, AppSettings, AuthPrompt, CallDirection, CallOutcome, CallPhaseUi, CallRecord,
    ChannelPollOption, ChannelPost, ChannelPostKind, ChannelReactionCount, ChannelRole,
    ChannelSummary, ChatFilter, ChatId, ChatKind, ChatLabel, ChatSummary, CommentItem,
    CommunitySubgroup, CommunitySummary, ConnectionState, ContactInfo, GroupInfo, GroupJoinRequest,
    GroupParticipant, GroupParticipantAction, IncomingCallAlert, MediaMeta, MediaStatus, Mention,
    MessageId, MessageItem, MessageKind, OwnProfile, PrivacyScope, PrivacySettingKind,
    PrivacySettings, Reaction, ReceiptState, SearchMediaFilter, StatusAuthorGroup, StatusContent,
    StatusItem, TextStatusDuration, ThemePreference, UserId,
};
use whatsapp_rune::media::{
    DecodedAnimation, DecodedFrame, MediaError, open_externally,
};
use whatsapp_rune::storage::{ChatStore, SqliteChatStore};
use whatsapp_rune::theme::WhatsAppTheme;
use whatsapp_rune::ui::composer::COMPOSER_INPUT_KEY;
use whatsapp_rune::ui::root::{DROP_ZONE_KEY, handle_global_key};
use whatsapp_rune::ui::state::{
    ContextMenuState, ContextMenuTarget, LightboxState, NavSection, SettingsTab,
};
use whatsapp_rune::ui::{AppUiState, root_view};
use whatsapp_rune::whatsapp::{WorkerConfig, spawn_worker};

const ADA: &str = "15551230001@s.whatsapp.net";
const TEAM: &str = "120363025@g.us";
const TIMEOUT: Duration = Duration::from_secs(10);
const PNG_2X2: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x72, 0xB6, 0x0D,
    0x24, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0,
    0x1F, 0x0A, 0x21, 0x14, 0x00, 0x45, 0xCC, 0x07, 0xF9, 0x66, 0xCB, 0xFF, 0x39, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "whatsapp-rune-e2e-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chat(id: &str, kind: ChatKind, title: &str, ts: i64, unread: u32) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind,
        title: title.into(),
        avatar_path: None,
        initials: title[..1].into(),
        last_message_preview: "latest".into(),
        last_sender: None,
        last_media: None,
        last_message_ts: ts,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: unread,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
    }
}

fn message(chat: &str, id: &str, ts: i64, kind: MessageKind) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new(ADA),
        sender_name: "Ada".into(),
        outgoing: false,
        timestamp: ts,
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
        link_preview: None,
    }
}

fn text(chat: &str, id: &str, ts: i64, body: &str) -> MessageItem {
    message(chat, id, ts, MessageKind::Text(body.into()))
}

fn ready_media(path: &Path) -> MediaMeta {
    MediaMeta {
        local_path: Some(path.to_owned()),
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    }
}

fn seed(store: &SqliteChatStore) {
    store
        .upsert_chat(&chat(ADA, ChatKind::Direct, "Ada", 1_700_000_200, 2))
        .unwrap();
    store
        .upsert_chat(&chat(TEAM, ChatKind::Group, "Team", 1_700_000_100, 0))
        .unwrap();
    store
        .upsert_messages(&[
            text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?"),
            text(ADA, "a2", 1_700_000_200, "Bring the zeppelin blueprints"),
            text(TEAM, "t1", 1_700_000_100, "Standup moved to ten"),
        ])
        .unwrap();
}

struct Backend {
    worker: Option<JoinHandle<()>>,
    store: Arc<SqliteChatStore>,
    dir: TempDir,
}

impl Backend {
    fn start(s: &mut AppUiState) -> Self {
        Self::start_with(s, |_| {})
    }

    fn start_with(s: &mut AppUiState, extra: impl FnOnce(&SqliteChatStore)) -> Self {
        let dir = TempDir::new();
        let store = Arc::new(SqliteChatStore::open(dir.0.join("app.db")).unwrap());
        seed(&store);
        extra(&store);
        let (app, worker_end) = bridge::channel(None);
        let worker = spawn_worker(
            WorkerConfig {
                session_db_path: dir.0.join("session.db"),
                media_cache_dir: dir.0.join("media"),
            },
            store.clone(),
            worker_end,
        );
        s.bridge = Some(app);
        Self {
            worker: Some(worker),
            store,
            dir,
        }
    }

    fn join(&mut self) {
        let worker = self.worker.take().expect("worker still running");
        let deadline = Instant::now() + TIMEOUT;
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "worker did not stop");
            std::thread::sleep(Duration::from_millis(5));
        }
        worker.join().unwrap();
    }
}

fn pump_until(s: &mut AppUiState, what: &str, done: impl Fn(&AppUiState) -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    let mut events: Vec<BackendEvent> = Vec::new();
    loop {
        s.bridge.as_ref().unwrap().drain_events(&mut events);
        for event in events.drain(..) {
            s.apply_event(event);
        }
        if done(s) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn runtime(s: AppUiState) -> Runtime<AppUiState> {
    let mut rt = Runtime::new(s, root_view, (1280.0, 820.0), Env::new(true, 1.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<AppUiState>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<AppUiState>, key: &str) {
    rt.click(key);
    settle(rt);
}

fn scroll_to(rt: &mut Runtime<AppUiState>, key: &str) {
    rt.update(|_, tx| tx.scroll_into_view(key));
    settle(rt);
}

fn press(rt: &mut Runtime<AppUiState>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    let mut taken = false;
    rt.update(|s, tx| taken = handle_global_key(s, &event, tx));
    if !taken {
        rt.key(event);
    }
    settle(rt);
}

fn ctrl() -> Mods {
    Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    }
}

fn has(rt: &Runtime<AppUiState>, key: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
}

fn click_suffix(rt: &mut Runtime<AppUiState>, suffix: &str) {
    let key = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .find(|k| k.ends_with(suffix))
        .unwrap_or_else(|| panic!("no element ending in {suffix}"));
    click(rt, &key);
}

fn right_click(rt: &mut Runtime<AppUiState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element {key}"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
}

fn root_fill_is(rt: &Runtime<AppUiState>, dark: bool) -> bool {
    let expected = WhatsAppTheme::new(dark).chat_bg;
    rt.elements()
        .iter()
        .any(|e| e.key.as_deref() == Some("root") && e.fill == expected)
}

fn commands(rt: &mut Runtime<AppUiState>) -> Vec<UiCommand> {
    std::mem::take(&mut rt.state.dispatched_commands)
}

fn linked(messages: Vec<MessageItem>) -> AppUiState {
    let mut s = AppUiState {
        connection: ConnectionState::Connected,
        ..AppUiState::default()
    };
    s.chats = vec![
        chat(ADA, ChatKind::Direct, "Ada", 1_700_000_200, 0),
        chat(TEAM, ChatKind::Group, "Team", 1_700_000_100, 0),
    ];
    s.messages.insert(ChatId::new(ADA), messages);
    s.has_more.insert(ChatId::new(ADA), false);
    s
}

#[test]
fn store_worker_bridge_and_ui_state_round_trip() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start(&mut s);
    s.settings.theme = ThemePreference::Light;

    pump_until(&mut s, "cached settings and chats", |s| {
        s.settings == AppSettings::default() && s.chats.len() == 2
    });
    assert_eq!(s.chats[0].id.as_str(), ADA, "newest chat first");
    assert_eq!(s.total_unread(), 2);

    s.select_chat(ChatId::new(ADA));
    pump_until(&mut s, "messages", |s| s.active_messages().len() == 2);
    assert_eq!(s.active_messages()[0].id.as_str(), "a1", "oldest first");
    assert_eq!(s.total_unread(), 0);

    s.trigger_search("zeppel".into(), None);
    pump_until(&mut s, "search results", |s| !s.search_hits.is_empty());
    assert_eq!(s.search_hits.len(), 1);
    let hit = &s.search_hits[0];
    assert_eq!(
        (hit.message_id.as_str(), hit.chat_title.as_str()),
        ("a2", "Ada")
    );
    let (start, end) = hit.highlights[0];
    assert_eq!(&hit.snippet[start..end], "zeppelin");

    whatsapp_rune::ui::settings::update_settings(&mut s, |st| {
        st.theme = ThemePreference::Dark;
        st.keep_running_in_tray = false;
    });
    let wanted = s.settings.clone();
    s.settings = AppSettings::default();
    pump_until(&mut s, "saved settings", |s| s.settings == wanted);

    s.dispatch(UiCommand::Shutdown);
    backend.join();
    assert!(!s.bridge.as_ref().unwrap().send(UiCommand::LoadSettings));

    let reopened = SqliteChatStore::open(backend.dir.0.join("app.db")).unwrap();
    assert_eq!(reopened.load_settings().unwrap(), wanted);
    assert!(
        !backend.dir.0.join("session.db").exists(),
        "never connected"
    );
}

#[test]
fn contacts_starred_and_clear_chat_round_trip_through_worker() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start(&mut s);
    pump_until(&mut s, "chats", |s| s.chats.len() == 2);
    let contact = ContactInfo {
        id: UserId::new(ADA),
        name: Some("Ada Lovelace".into()),
        push_name: Some("Ada".into()),
        phone: Some("15551230001".into()),
        about: None,
        avatar_path: None,
    };
    backend.store.upsert_contact(&contact).unwrap();
    let ada = ChatId::new(ADA);
    let mut starred = backend
        .store
        .get_message(&ada, &MessageId::new("a2"))
        .unwrap()
        .unwrap();
    starred.starred = true;
    backend.store.upsert_message(&starred).unwrap();

    s.dispatch(UiCommand::LoadContacts);
    pump_until(&mut s, "contacts", |s| s.contact_directory.len() == 1);
    assert_eq!(s.contact_directory[0].display_name(), "Ada Lovelace");

    s.open_starred(None);
    pump_until(&mut s, "starred messages", |s| {
        s.starred_open && !s.starred_loading && s.starred_messages.len() == 1
    });
    assert_eq!(s.starred_messages[0].id.as_str(), "a2");

    s.dispatch(UiCommand::ClearChat {
        chat: ada.clone(),
        delete_starred: false,
    });
    pump_until(&mut s, "clear keeping starred", |s| {
        s.messages
            .get(&ada)
            .is_some_and(|messages| {
                messages.len() == 1 && messages[0].id.as_str() == "a2"
            })
    });
    assert!(backend.store.get_chat(&ada).unwrap().is_some());
    assert!(
        backend
            .store
            .get_message(&ada, &MessageId::new("a1"))
            .unwrap()
            .is_none()
    );
    assert!(
        backend
            .store
            .get_message(&ada, &MessageId::new("a2"))
            .unwrap()
            .is_some()
    );
    let summary = s.chats.iter().find(|c| c.id == ada).unwrap();
    assert_eq!(summary.last_message_preview, "Bring the zeppelin blueprints");

    s.dispatch(UiCommand::ClearChat {
        chat: ada.clone(),
        delete_starred: true,
    });
    pump_until(&mut s, "clear deleting starred", |s| {
        s.messages.get(&ada).is_some_and(Vec::is_empty)
    });
    assert!(
        backend
            .store
            .get_message(&ada, &MessageId::new("a2"))
            .unwrap()
            .is_none()
    );
    assert!(backend.store.get_chat(&ada).unwrap().is_some());
    let summary = s.chats.iter().find(|c| c.id == ada).unwrap();
    assert_eq!(summary.last_message_preview, "");

    s.dispatch(UiCommand::Shutdown);
    backend.join();
}

#[test]
fn new_chat_starred_and_clear_chat_overlays_work_end_to_end() {
    let mut s = linked(vec![text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?")]);
    s.own_user_id = Some(UserId::new("15550000000@s.whatsapp.net"));
    let ada_contact = ContactInfo {
        id: UserId::new(ADA),
        name: Some("Ada Lovelace".into()),
        push_name: Some("Ada".into()),
        phone: Some("15551230001".into()),
        about: None,
        avatar_path: None,
    };
    s.contacts.insert(ada_contact.id.clone(), ada_contact.clone());
    s.contact_directory = vec![ada_contact];
    let mut rt = runtime(s);
    commands(&mut rt);

    press(&mut rt, Key::Text("n".into()), ctrl());
    assert!(rt.state.new_chat_open && has(&rt, "new-chat-dialog"));
    assert!(has(&rt, "new-chat-self"));
    rt.update(|s, _| s.new_chat_query = TextEdit::new("+57 300 123 4567"));
    settle(&mut rt);
    assert!(has(&rt, "new-chat-phone"));
    click(&mut rt, "new-chat-phone");
    assert!(!rt.state.new_chat_open);
    assert!(commands(&mut rt).contains(&UiCommand::StartChatByPhone {
        phone: "573001234567".into(),
    }));

    press(&mut rt, Key::Text("n".into()), ctrl());
    click(&mut rt, &format!("new-chat-contact-{ADA}"));
    assert!(!rt.state.new_chat_open);
    assert_eq!(rt.state.active_chat, Some(ChatId::new(ADA)));

    click(&mut rt, "open-starred");
    assert!(rt.state.starred_open && has(&rt, "starred-dialog"));
    rt.update(|s, _| {
        let mut message = message(ADA, "a1", 1_700_000_150, MessageKind::Text("Lunch".into()));
        message.starred = true;
        s.apply_event(BackendEvent::StarredMessagesLoaded {
            chat: None,
            messages: vec![message],
        });
    });
    settle(&mut rt);
    assert!(has(&rt, &format!("starred-row-{ADA}-a1")));
    click(&mut rt, &format!("starred-open-{ADA}-a1"));
    assert!(!rt.state.starred_open);
    assert_eq!(rt.state.active_chat, Some(ChatId::new(ADA)));
    assert_eq!(rt.state.highlighted_message, Some(MessageId::new("a1")));
    assert_eq!(
        rt.state.pending_around,
        Some((ChatId::new(ADA), MessageId::new("a1")))
    );

    right_click(&mut rt, &format!("chat-{ADA}"));
    click_suffix(&mut rt, "ctx-clear-chat");
    assert!(has(&rt, "confirm-clear-chat-dialog"));
    assert!(!rt.state.clear_chat_delete_starred);
    click(&mut rt, "clear-chat-starred");
    assert!(rt.state.clear_chat_delete_starred);
    click(&mut rt, "cancel-clear-chat");
    assert!(rt.state.confirm_clear_chat.is_none());
    assert!(!rt.state.clear_chat_delete_starred);

    commands(&mut rt);
    right_click(&mut rt, &format!("chat-{ADA}"));
    click_suffix(&mut rt, "ctx-clear-chat");
    click(&mut rt, "confirm-clear-chat");
    assert_eq!(
        commands(&mut rt),
        [UiCommand::ClearChat {
            chat: ChatId::new(ADA),
            delete_starred: false,
        }]
    );

    rt.update(|s, _| s.info_drawer_open = true);
    settle(&mut rt);
    assert!(has(&rt, "info-starred"));
    assert!(has(&rt, "info-clear-chat"));
    assert!(has(&rt, "info-contact-edit"));
    assert!(has(&rt, "info-remove-contact"));
    click(&mut rt, "info-contact-edit");
    assert!(has(&rt, "info-contact-name"));
    rt.update(|s, _| s.contact_name_input = TextEdit::new("Ada Updated"));
    settle(&mut rt);
    click(&mut rt, "info-contact-save");
    assert!(commands(&mut rt).contains(&UiCommand::SaveContact {
        user: UserId::new(ADA),
        full_name: "Ada Updated".into(),
        first_name: "Ada".into(),
    }));
    click(&mut rt, "info-remove-contact");
    assert!(commands(&mut rt).contains(&UiCommand::RemoveContact {
        user: UserId::new(ADA),
    }));
    click(&mut rt, "info-starred");
    assert!(rt.state.starred_open);
    assert_eq!(rt.state.starred_chat, Some(ChatId::new(ADA)));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.starred_open);
    assert!(rt.state.info_drawer_open);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.info_drawer_open);
}

#[test]
fn settings_dialog_theme_and_logout_against_the_real_worker() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start(&mut s);
    pump_until(&mut s, "chats", |s| s.chats.len() == 2);
    s.connection = ConnectionState::Connected;
    s.pairing_phone_mode = true;
    s.phone_input = TextEdit::new("15551230001");
    s.drafts.insert(ChatId::new(TEAM), "unsent".into());

    let mut rt = runtime(s);
    press(&mut rt, Key::Text(",".into()), ctrl());
    assert!(has(&rt, "settings-content"));

    click(&mut rt, "theme-picker/segment1");
    assert_eq!(rt.state.settings.theme, ThemePreference::Light);
    assert!(root_fill_is(&rt, false));
    click(&mut rt, "theme-picker/segment2");
    assert_eq!(rt.state.settings.theme, ThemePreference::Dark);
    assert!(root_fill_is(&rt, true));

    click(&mut rt, "settings-logout");
    assert!(has(&rt, "settings-logout-confirmation"));
    click(&mut rt, "settings-logout-confirm");

    pump_until(&mut rt.state, "logout", |s| {
        s.connection == ConnectionState::Unlinked && s.chats.is_empty()
    });
    rt.update(|_, _| {});
    settle(&mut rt);
    assert!(has(&rt, "linking") && !has(&rt, "shell"));
    assert!(has(&rt, "qr-mode"), "back to QR, not the old phone form");
    assert!(rt.state.phone_input.text.is_empty());
    assert!(rt.state.drafts.is_empty() && rt.state.messages.is_empty());
    assert_eq!(rt.state.settings.theme, ThemePreference::Dark);

    rt.state.dispatch(UiCommand::Shutdown);
    backend.join();
    assert!(backend.store.get_chat(&ChatId::new(ADA)).unwrap().is_none());
    assert_eq!(
        backend.store.load_settings().unwrap().theme,
        ThemePreference::Dark
    );
}

#[test]
fn settings_privacy_media_and_shortcuts_workflows() {
    let mut s = linked(Vec::new());
    s.settings_open = true;
    s.settings_tab = SettingsTab::Privacy;
    s.blocklist_loaded = true;
    let blocked = UserId::new("15550002222@s.whatsapp.net");
    s.blocklist.insert(blocked.clone());
    let mut privacy = PrivacySettings {
        loaded: true,
        default_disappearing_secs: 86_400,
        ..PrivacySettings::default()
    };
    privacy.set_scope(
        PrivacySettingKind::LastSeen,
        Some(PrivacyScope::ContactsExcept),
    );
    privacy.set_scope(PrivacySettingKind::Online, Some(PrivacyScope::MatchLastSeen));
    privacy.set_scope(PrivacySettingKind::ProfilePhoto, Some(PrivacyScope::Everyone));
    privacy.set_scope(PrivacySettingKind::About, Some(PrivacyScope::Contacts));
    privacy.set_scope(PrivacySettingKind::GroupAdd, Some(PrivacyScope::Nobody));
    privacy.set_scope(PrivacySettingKind::ReadReceipts, Some(PrivacyScope::Everyone));
    privacy.set_scope(PrivacySettingKind::CallAdd, Some(PrivacyScope::Everyone));
    privacy.set_scope(PrivacySettingKind::Messages, Some(PrivacyScope::Contacts));
    privacy.set_scope(PrivacySettingKind::DefenseMode, Some(PrivacyScope::Off));
    s.apply_event(BackendEvent::PrivacySettingsLoaded(privacy));
    s.privacy_loading = true;
    let mut rt = runtime(s);
    assert!(has(&rt, "settings-content"));
    assert!(has(&rt, "set-privacy-last-seen"));
    assert!(has(&rt, "set-privacy-last-seen-picker"));
    assert!(has(&rt, "blocklist-unblock-15550002222@s.whatsapp.net"));

    scroll_to(&mut rt, "set-privacy-last-seen-picker");
    click(&mut rt, "set-privacy-last-seen-picker/segment2");
    assert!(commands(&mut rt).contains(&UiCommand::SetPrivacySetting {
        kind: PrivacySettingKind::LastSeen,
        scope: PrivacyScope::Nobody,
    }));
    assert_eq!(
        rt.state.privacy.scope(PrivacySettingKind::LastSeen),
        Some(&PrivacyScope::Nobody)
    );

    scroll_to(&mut rt, "set-privacy-read-receipts");
    click(&mut rt, "set-privacy-read-receipts");
    assert!(commands(&mut rt).contains(&UiCommand::SetPrivacySetting {
        kind: PrivacySettingKind::ReadReceipts,
        scope: PrivacyScope::Nobody,
    }));

    scroll_to(&mut rt, "set-privacy-calls-picker");
    click(&mut rt, "set-privacy-calls-picker/segment1");
    assert!(commands(&mut rt).contains(&UiCommand::SetPrivacySetting {
        kind: PrivacySettingKind::CallAdd,
        scope: PrivacyScope::Contacts,
    }));

    scroll_to(&mut rt, "set-disappearing-picker");
    click(&mut rt, "set-disappearing-picker/segment2");
    assert!(commands(&mut rt).contains(&UiCommand::SetDefaultDisappearingTimer {
        secs: 604_800,
    }));
    assert_eq!(rt.state.privacy.default_disappearing_secs, 604_800);

    scroll_to(&mut rt, "set-keep-archived");
    click(&mut rt, "set-keep-archived");
    assert!(!rt.state.settings.keep_chats_archived);
    assert!(commands(&mut rt).contains(&UiCommand::SetKeepChatsArchived(false)));

    scroll_to(&mut rt, "blocklist-unblock-15550002222@s.whatsapp.net");
    click(&mut rt, "blocklist-unblock-15550002222@s.whatsapp.net");
    assert!(commands(&mut rt).contains(&UiCommand::SetBlocked {
        user: blocked,
        blocked: false,
    }));

    scroll_to(&mut rt, "settings-tabs");
    click(&mut rt, "settings-tabs/segment2");
    assert_eq!(rt.state.settings_tab, SettingsTab::Media);
    assert!(has(&rt, "settings-media"));
    assert!(has(&rt, "set-autodl"));
    assert!(has(&rt, "set-autodl-photos"));
    assert!(has(&rt, "set-autodl-audio"));
    assert!(has(&rt, "set-autodl-videos"));
    assert!(has(&rt, "set-autodl-docs"));
    assert!(has(&rt, "set-download-dir"));
    assert!(has(&rt, "set-download-dir-value"));
    assert!(rt.state.settings.auto_download_photos);
    click(&mut rt, "set-autodl-photos");
    assert!(!rt.state.settings.auto_download_photos);
    assert!(commands(&mut rt).iter().any(|command| matches!(
        command,
        UiCommand::UpdateSettings(settings) if !settings.auto_download_photos
    )));
    click(&mut rt, "set-autodl-videos");
    assert!(rt.state.settings.auto_download_videos);
    assert!(commands(&mut rt).iter().any(|command| matches!(
        command,
        UiCommand::UpdateSettings(settings) if settings.auto_download_videos
    )));

    scroll_to(&mut rt, "settings-tabs");
    click(&mut rt, "settings-tabs/segment3");
    assert_eq!(rt.state.settings_tab, SettingsTab::Shortcuts);
    assert!(has(&rt, "settings-shortcuts"));
    assert!(has(&rt, "shortcut-0"));

    click(&mut rt, "settings-tabs/segment4");
    assert_eq!(rt.state.settings_tab, SettingsTab::Account);
    assert!(has(&rt, "settings-logout"));
}

#[test]
fn linking_by_phone_number_lands_in_the_shell() {
    let mut rt = runtime(AppUiState::default());
    rt.update(|s, _| {
        s.apply_event(BackendEvent::ConnectionChanged(ConnectionState::Linking));
        s.apply_event(BackendEvent::Auth(AuthPrompt::QrCode {
            data: "2@pairing-payload".into(),
            expires_at: None,
        }));
    });
    settle(&mut rt);
    assert!(has(&rt, "linking") && has(&rt, "qr-code"));

    click(&mut rt, "use-phone");
    assert!(has(&rt, "phone-mode"));
    click(&mut rt, "phone-input");
    rt.paste("+1 (555) 123-4567");
    settle(&mut rt);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        commands(&mut rt),
        [UiCommand::RequestPairingCode {
            phone: "15551234567".into()
        }]
    );

    rt.update(|s, _| {
        s.apply_event(BackendEvent::Auth(AuthPrompt::PairingCode {
            code: "ABCD1234".into(),
        }));
    });
    settle(&mut rt);
    assert!(has(&rt, "linking"));

    rt.update(|s, _| {
        s.apply_event(BackendEvent::ConnectionChanged(ConnectionState::Connected));
        s.apply_event(BackendEvent::ChatsLoaded {
            filter: s.filter.clone(),
            chats: vec![chat(ADA, ChatKind::Direct, "Ada", 1_700_000_200, 0)],
        });
    });
    settle(&mut rt);
    assert!(!has(&rt, "linking"));
    assert!(has(&rt, "shell") && has(&rt, "sidebar") && has(&rt, "chat-empty"));
}

#[test]
fn open_chat_send_reply_insert_emoji_and_switch() {
    let mut rt = runtime(linked(vec![text(
        ADA,
        "a1",
        1_700_000_150,
        "Lunch tomorrow?",
    )]));

    click(&mut rt, &format!("chat-{ADA}"));
    assert_eq!(rt.state.active_chat, Some(ChatId::new(ADA)));
    assert!(has(&rt, "bubble/a1"));
    commands(&mut rt);

    click(&mut rt, COMPOSER_INPUT_KEY);
    rt.paste("On my way");
    settle(&mut rt);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(commands(&mut rt).contains(&UiCommand::SendText {
        chat: ChatId::new(ADA),
        text: "On my way".into(),
        reply_to: None,
        reply_chat: None,
        mentions: Vec::new(),
    }));
    assert!(rt.state.composer_draft.text.is_empty());

    right_click(&mut rt, "bubble/a1");
    click_suffix(&mut rt, "ctx-reply");
    assert!(has(&rt, "composer/banner"));

    click(&mut rt, "composer/emoji");
    let first = emojis::Group::SmileysAndEmotion
        .emojis()
        .next()
        .unwrap()
        .as_str();
    click(&mut rt, &format!("emoji/{first}"));
    assert_eq!(rt.state.composer_draft.text, first);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.emoji_picker_open);

    click(&mut rt, "composer/send");
    assert!(commands(&mut rt).contains(&UiCommand::SendText {
        chat: ChatId::new(ADA),
        text: first.into(),
        reply_to: Some(MessageId::new("a1")),
        reply_chat: None,
        mentions: Vec::new(),
    }));
    assert!(!has(&rt, "composer/banner"));

    press(&mut rt, Key::Text("k".into()), ctrl());
    assert!(rt.state.quick_switcher_open);
    rt.paste("tea");
    settle(&mut rt);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.quick_switcher_open);
    assert_eq!(rt.state.active_chat, Some(ChatId::new(TEAM)));
}

#[test]
fn mention_picker_inserts_names_and_sends_wire_tokens() {
    const BOB: &str = "15551230002@s.whatsapp.net";
    let mut s = linked(Vec::new());
    s.messages.insert(ChatId::new(TEAM), Vec::new());
    s.has_more.insert(ChatId::new(TEAM), false);
    let member = |id: &str, name: &str, wire: Option<&str>| GroupParticipant {
        id: UserId::new(id),
        name: Some(name.into()),
        is_admin: false,
        is_super_admin: false,
        wire: wire.map(Into::into),
    };
    s.group_info.insert(
        ChatId::new(TEAM),
        GroupInfo {
            id: ChatId::new(TEAM),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![
                member(ADA, "Ada Lovelace", None),
                member(BOB, "Bob Martínez", Some("99887766@lid")),
                member("15550000000@s.whatsapp.net", "You", None),
            ],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        },
    );
    let mut rt = runtime(s);
    click(&mut rt, &format!("chat-{TEAM}"));
    click(&mut rt, COMPOSER_INPUT_KEY);
    commands(&mut rt);

    for c in ["@", "b"] {
        press(&mut rt, Key::Text(c.into()), Mods::default());
    }
    assert!(has(&rt, "composer/mentions/0"));
    assert!(!has(&rt, "composer/mentions/1"));
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer_draft.text, "@Bob Martínez ");
    assert!(!has(&rt, "composer/mentions"));

    for c in ["h", "i"] {
        press(&mut rt, Key::Text(c.into()), Mods::default());
    }
    press(&mut rt, Key::Enter, Mods::default());
    assert!(commands(&mut rt).contains(&UiCommand::SendText {
        chat: ChatId::new(TEAM),
        text: "@99887766 hi".into(),
        reply_to: None,
        reply_chat: None,
        mentions: vec![Mention {
            token: "99887766".into(),
            user: Some(UserId::new(BOB)),
            wire: Some("99887766@lid".into()),
        }],
    }));
    assert!(rt.state.composer_mentions.is_empty());

    for c in ["@", "a"] {
        press(&mut rt, Key::Text(c.into()), Mods::default());
    }
    assert!(has(&rt, "composer/mentions/0"));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "composer/mentions"));
    assert_eq!(rt.state.composer_draft.text, "@a");
}

#[test]
fn escape_closes_one_layer_at_a_time() {
    let dir = TempDir::new();
    let photo = dir.file("photo.png", b"not really a png");
    let image = message(
        ADA,
        "img",
        1_700_000_150,
        MessageKind::Image {
            media: ready_media(&photo),
            caption: None,
        },
    );
    let mut s = linked(vec![image]);
    s.select_chat(ChatId::new(ADA));
    let mut rt = runtime(s);

    right_click(&mut rt, "bubble/img");
    let at = rt.state.context_menu.as_ref().expect("menu opened").at;
    press(&mut rt, Key::Escape, Mods::default());
    click(&mut rt, "media/img");
    assert!(rt.state.lightbox.is_some());
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.lightbox.is_none());

    rt.update(|s, _| {
        s.info_drawer_open = true;
        s.settings_open = true;
        s.quick_switcher_open = true;
        s.context_menu = Some(ContextMenuState {
            target: ContextMenuTarget::Message {
                chat_id: ChatId::new(ADA),
                message_id: MessageId::new("img"),
            },
            at,
        });
        s.lightbox = Some(LightboxState {
            chat_id: ChatId::new(ADA),
            message_id: None,
            path: photo.clone(),
            fallback: None,
            title: None,
            subtitle: None,
            caption: None,
            natural: None,
            preview: None,
        });
    });
    settle(&mut rt);

    let open = |s: &AppUiState| {
        [
            s.lightbox.is_some(),
            s.context_menu.is_some(),
            s.quick_switcher_open,
            s.settings_open,
            s.info_drawer_open,
        ]
    };
    assert_eq!(open(&rt.state), [true; 5]);
    for closed in 1..=5 {
        press(&mut rt, Key::Escape, Mods::default());
        let expected: [bool; 5] = std::array::from_fn(|i| i >= closed);
        assert_eq!(open(&rt.state), expected, "after {closed} Escape presses");
    }
    assert_eq!(rt.state.active_chat, Some(ChatId::new(ADA)));
}

#[test]
fn reaction_details_filter_and_remove_own_and_full_picker_reacts() {
    const BOB: &str = "15551230002@s.whatsapp.net";
    const ME: &str = "15550000000@s.whatsapp.net";
    let mut item = message(
        ADA,
        "react-msg",
        1_700_000_150,
        MessageKind::Text("nice".into()),
    );
    item.reactions = vec![
        Reaction {
            emoji: "👍".into(),
            sender_id: UserId::new(ADA),
            sender_name: Some("Ada".into()),
        },
        Reaction {
            emoji: "👍".into(),
            sender_id: UserId::new(BOB),
            sender_name: Some("Bob".into()),
        },
        Reaction {
            emoji: "❤️".into(),
            sender_id: UserId::new(ME),
            sender_name: Some("You".into()),
        },
    ];
    let mut s = linked(vec![item]);
    s.own_user_id = Some(UserId::new(ME));
    s.select_chat(ChatId::new(ADA));
    let mut rt = runtime(s);
    commands(&mut rt);

    click(&mut rt, "reaction/react-msg/👍");
    assert_eq!(
        rt.state.reaction_details_for,
        Some((
            ChatId::new(ADA),
            MessageId::new("react-msg"),
            Some("👍".into())
        ))
    );
    assert!(has(&rt, "reaction-details"));
    assert!(has(&rt, "reaction-filter/all"));
    let visible_rows = |rt: &Runtime<AppUiState>| {
        rt.elements()
            .iter()
            .filter(|e| !e.exiting)
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("reaction-detail/"))
            })
            .count()
    };
    assert_eq!(visible_rows(&rt), 2);

    click(&mut rt, "reaction-filter/all");
    assert_eq!(
        rt.state.reaction_details_for.as_ref().map(|(_, _, emoji)| emoji.clone()),
        Some(None)
    );
    assert_eq!(visible_rows(&rt), 3);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.reaction_details_for.is_none());
    click(&mut rt, "reaction/react-msg/👍");
    click(&mut rt, "reaction-filter/all");
    click(
        &mut rt,
        &format!("reaction-detail/react-msg/{ME}/❤️"),
    );
    assert_eq!(
        commands(&mut rt),
        [UiCommand::React {
            chat: ChatId::new(ADA),
            message_id: MessageId::new("react-msg"),
            emoji: String::new(),
        }]
    );
    assert!(rt.state.reaction_details_for.is_none());

    rt.update(|s, _| s.open_reaction_picker(ChatId::new(ADA), MessageId::new("react-msg")));
    settle(&mut rt);
    click(&mut rt, "react-more");
    assert!(rt.state.reaction_picker_expanded);
    assert!(has(&rt, "reaction/emoji-grid"));
    assert!(has(&rt, "reaction/emoji-search"));
    let emoji_key = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .find(|k| k.starts_with("reaction/emoji/"))
        .expect("emoji grid cell");
    click(&mut rt, &emoji_key);
    assert!(rt.state.reaction_picker_for.is_none());
    let picked = commands(&mut rt);
    assert!(matches!(
        picked.as_slice(),
        [UiCommand::React { emoji, .. }] if !emoji.is_empty()
    ));
}

#[test]
fn lightbox_gallery_navigates_saves_and_copies_photos() {
    let dir = TempDir::new();
    let first_path = dir.file("first.png", PNG_2X2);
    let second_path = dir.file("second.png", PNG_2X2);
    let first = message(
        ADA,
        "img-1",
        1_700_000_150,
        MessageKind::Image {
            media: ready_media(&first_path),
            caption: Some("First".into()),
        },
    );
    let second = message(
        ADA,
        "img-2",
        1_700_000_170,
        MessageKind::Image {
            media: ready_media(&second_path),
            caption: Some("Second".into()),
        },
    );
    let between = text(ADA, "mid", 1_700_000_160, "between");
    let mut s = linked(vec![first, between, second]);
    s.select_chat(ChatId::new(ADA));
    let cache = rune::ImageCache::new(Arc::new(|| {}));
    let first_image = cache.file_scaled(&first_path, 1600.0, 2.0);
    assert!(first_image.wait().is_ok());
    s.pin_image(&first_image);
    let second_image = cache.file_scaled(&second_path, 1600.0, 2.0);
    assert!(second_image.wait().is_ok());
    s.pin_image(&second_image);
    s.image_cache = Some(cache);
    let mut rt = runtime(s);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    click(&mut rt, "media/img-1");
    assert_eq!(
        rt.state
            .lightbox
            .as_ref()
            .and_then(|lb| lb.message_id.clone()),
        Some(MessageId::new("img-1"))
    );
    assert!(has(&rt, "lightbox-counter"));
    assert!(has(&rt, "lightbox-prev") && has(&rt, "lightbox-next"));

    click(&mut rt, "lightbox-next");
    assert_eq!(
        rt.state
            .lightbox
            .as_ref()
            .and_then(|lb| lb.message_id.clone()),
        Some(MessageId::new("img-2"))
    );
    assert_eq!(
        rt.state.lightbox.as_ref().map(|lb| lb.path.clone()),
        Some(second_path.clone())
    );
    assert_eq!(
        rt.state.lightbox.as_ref().and_then(|lb| lb.caption.clone()),
        Some("Second".into())
    );

    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert_eq!(
        rt.state
            .lightbox
            .as_ref()
            .and_then(|lb| lb.message_id.clone()),
        Some(MessageId::new("img-1"))
    );
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert_eq!(
        rt.state
            .lightbox
            .as_ref()
            .and_then(|lb| lb.message_id.clone()),
        Some(MessageId::new("img-2"))
    );

    let save_dest = dir.0.join("saved-copy.png");
    click(&mut rt, "lightbox-save");
    assert_eq!(
        rt.file_dialog().map(|(kind, _)| kind),
        Some(rune::FileDialogKind::Save)
    );
    rt.resolve_file_dialog(Some(save_dest.clone())).unwrap();
    settle(&mut rt);
    assert_eq!(std::fs::read(&save_dest).unwrap(), PNG_2X2);
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|toast| !toast.is_error && toast.message.contains("saved"))
    );

    rt.state.toasts.clear();
    click(&mut rt, "lightbox-copy");
    settle(&mut rt);
    let copied = clipboard
        .content()
        .and_then(|content| content.image().map(|image| image.png().to_vec()));
    assert!(copied.is_some_and(|png| !png.is_empty()));
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|toast| !toast.is_error && toast.message.contains("copied"))
    );
}

#[test]
fn gif_and_video_bubbles_play_toggle_lightbox_and_escape_stops_playback() {
    let dir = TempDir::new();
    let gif_path = dir.0.join("clip.gif");
    let video_path = dir.0.join("clip.mp4");
    let poster_path = dir.file("poster.png", PNG_2X2);
    let gif = message(
        ADA,
        "gif",
        1_700_000_150,
        MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                width: Some(4),
                height: Some(4),
                local_path: Some(gif_path.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: Some(1),
            gif_playback: true,
        },
    );
    let video = message(
        ADA,
        "vid",
        1_700_000_170,
        MessageKind::Video {
            media: MediaMeta {
                mime_type: "video/mp4".into(),
                width: Some(640),
                height: Some(360),
                local_path: Some(video_path.clone()),
                thumbnail_path: Some(poster_path),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some("Demo clip".into()),
            duration_secs: Some(18),
            gif_playback: false,
        },
    );
    let mut s = linked(vec![gif, video]);
    s.select_chat(ChatId::new(ADA));
    let gif_frames = vec![
        DecodedFrame {
            width: 2,
            height: 2,
            rgba: [255, 0, 0, 255].repeat(4),
            delay_secs: 0.5,
        },
        DecodedFrame {
            width: 2,
            height: 2,
            rgba: [0, 0, 255, 255].repeat(4),
            delay_secs: 0.5,
        },
    ];
    let animation = DecodedAnimation {
        width: 2,
        height: 2,
        frames: gif_frames,
        total_duration_secs: 1.0,
    };
    let first = s.video_playback.image_for_frame(&animation.frames[0]);
    s.inline_gif_cache
        .insert(ChatId::new(ADA), MessageId::new("gif"), animation, first);
    let mut rt = runtime(s);
    assert!(has(&rt, "media/gif"));
    assert!(has(&rt, "media/vid"));
    assert!(has(&rt, "gif-badge/gif"));
    assert!(has(&rt, "video-play-gif"));
    assert!(has(&rt, "video-expand-gif"));
    assert!(has(&rt, "video-external-gif"));
    assert!(has(&rt, "video-play-vid"));
    assert!(has(&rt, "video-expand-vid"));
    assert!(has(&rt, "video-external-vid"));

    click(&mut rt, "video-play-gif");
    assert!(
        rt.state
            .video_playback
            .is_active_for(&ChatId::new(ADA), &MessageId::new("gif"))
    );
    assert!(rt.state.video_playback.is_playing());
    assert!(rt.state.video_playback.muted());
    click(&mut rt, "video-play-gif");
    assert!(!rt.state.video_playback.is_playing());

    let video_frames = vec![
        DecodedFrame {
            width: 2,
            height: 2,
            rgba: [10, 120, 240, 255].repeat(4),
            delay_secs: 0.5,
        },
        DecodedFrame {
            width: 2,
            height: 2,
            rgba: [240, 120, 10, 255].repeat(4),
            delay_secs: 0.5,
        },
    ];
    rt.update(|s, _| {
        s.video_playback
            .load_decoded(
                ChatId::new(ADA),
                MessageId::new("vid"),
                video_path.clone(),
                false,
                video_frames.clone(),
                None,
            )
            .unwrap();
        s.video_playback.set_muted(false);
    });
    settle(&mut rt);
    assert!(has(&rt, "video-mute-vid"));
    click(&mut rt, "video-play-vid");
    assert!(
        rt.state
            .video_playback
            .is_active_for(&ChatId::new(ADA), &MessageId::new("vid"))
    );
    assert!(rt.state.video_playback.is_playing());
    click(&mut rt, "video-mute-vid");
    assert!(rt.state.video_playback.muted());
    click(&mut rt, "video-mute-vid");
    assert!(!rt.state.video_playback.muted());

    click(&mut rt, "video-expand-vid");
    assert!(rt.state.video_lightbox.is_some());
    assert!(rt.state.video_playback.is_playing());
    for key in [
        "video-lightbox",
        "video-lb-toggle",
        "video-lb-seek",
        "video-lb-mute",
        "video-lb-save",
        "video-lb-open",
        "video-lb-close",
    ] {
        assert!(has(&rt, key), "missing {key}");
    }
    click(&mut rt, "video-lb-toggle");
    assert!(!rt.state.video_playback.is_playing());
    click(&mut rt, "video-lb-toggle");
    assert!(rt.state.video_playback.is_playing());
    let muted_before = rt.state.video_playback.muted();
    click(&mut rt, "video-lb-mute");
    assert_eq!(rt.state.video_playback.muted(), !muted_before);
    let playing_before = rt.state.video_playback.is_playing();
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.video_playback.is_playing(), !playing_before);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.video_lightbox.is_none());
    assert!(!has(&rt, "video-lightbox"));
    assert_eq!(rt.state.video_playback.status(), None);
}

#[test]
fn dropped_files_are_classified_and_sent() {
    let dir = TempDir::new();
    let files = vec![
        dir.file("a.png", b"png"),
        dir.file("b.mp4", b"mp4"),
        dir.file("c.pdf", b"pdf"),
        dir.0.clone(),
    ];
    let kinds: Vec<_> = classify_dropped_files(&files)
        .into_iter()
        .map(|(_, kind)| kind)
        .collect();
    use OutgoingMediaKind::{Document, Image, Video};
    assert_eq!(kinds, [Image, Video, Document], "directories are skipped");

    let mut s = linked(Vec::new());
    s.select_chat(ChatId::new(ADA));
    let mut rt = runtime(s);
    commands(&mut rt);
    let at = rt.find(DROP_ZONE_KEY);
    rt.drop_files(files, at);
    settle(&mut rt);
    assert!(commands(&mut rt).is_empty());
    assert_eq!(rt.state.pending_attachments.len(), 3);
    click(&mut rt, whatsapp_rune::ui::composer::SEND_BUTTON_KEY);
    let sent: Vec<_> = commands(&mut rt)
        .into_iter()
        .filter_map(|c| match c {
            UiCommand::SendMedia { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [Image, Video, Document]);
}

#[test]
fn multi_select_forward_and_message_info_workflows() {
    let mut outgoing = text(ADA, "a3", 1_700_000_250, "mine");
    outgoing.outgoing = true;
    outgoing.receipt = ReceiptState::Read;
    let mut rt = runtime(linked(vec![
        text(ADA, "a1", 1_700_000_100, "first"),
        text(ADA, "a2", 1_700_000_200, "second"),
        outgoing,
    ]));
    click(&mut rt, &format!("chat-{ADA}"));
    assert!(has(&rt, "bubble/a1"));

    right_click(&mut rt, "bubble/a1");
    click_suffix(&mut rt, "ctx-select");
    assert!(rt.state.selected_messages.is_some());
    assert!(has(&rt, "bulk-actions"));
    assert!(!has(&rt, "composer"));
    assert!(has(&rt, "select/a1"));
    assert!(!has(&rt, "composer/input"));

    click(&mut rt, "select/a2");
    assert_eq!(rt.state.selected_messages.as_ref().unwrap().1.len(), 2);
    click(&mut rt, "bulk-forward");
    assert!(has(&rt, "forward-dialog-dialog"));
    let fd = rt.state.forward_dialog.as_ref().expect("forward dialog");
    assert_eq!(
        fd.message_ids,
        vec![MessageId::new("a1"), MessageId::new("a2")]
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "forward-dialog-dialog"));
    assert!(rt.state.selected_messages.is_some());
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.selected_messages.is_none());
    assert!(has(&rt, "composer"));

    right_click(&mut rt, "bubble/a3");
    click_suffix(&mut rt, "ctx-message-info");
    assert!(has(&rt, "message-info-dialog"));
    let info = rt.state.message_info.as_ref().expect("message info");
    assert!(!info.loaded);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.message_info.is_none());
    assert!(!has(&rt, "message-info-dialog"));
}

#[test]
fn runnable_attachments_are_never_opened() {
    let dir = TempDir::new();
    for name in ["x.sh", "x.desktop", "x.AppImage", "x.jar"] {
        let path = dir.file(name, b"#!/bin/sh\n");
        assert!(
            matches!(open_externally(&path), Err(MediaError::UnsafeToOpen)),
            "{name}"
        );
    }

    let script = dir.file("invoice.sh", b"#!/bin/sh\n");
    let document = message(
        ADA,
        "doc",
        1_700_000_150,
        MessageKind::Document {
            media: ready_media(&script),
            file_name: "invoice.sh".into(),
            caption: None,
        },
    );
    let mut s = linked(vec![document]);
    s.select_chat(ChatId::new(ADA));
    let mut rt = runtime(s);
    click(&mut rt, "document/doc");
    let toast = rt.state.toasts.last().expect("refusal is shown");
    assert!(toast.is_error && toast.message.contains("could run as a program"));
}

#[test]
fn gallery_search_filter_and_jump_to_date_round_trip_worker() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start(&mut s);
    pump_until(&mut s, "chats", |s| s.chats.len() == 2);
    let ada = ChatId::new(ADA);
    let photo = message(
        ADA,
        "g-photo",
        1_700_000_300,
        MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        },
    );
    let doc = message(
        ADA,
        "g-doc",
        1_700_000_400,
        MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "notes.pdf".into(),
            caption: None,
        },
    );
    let link = text(ADA, "g-link", 1_700_000_500, "read https://example.com/x");
    backend
        .store
        .upsert_messages(&[photo.clone(), doc.clone(), link.clone()])
        .unwrap();

    s.dispatch(UiCommand::LoadChatGallery {
        chat: ada.clone(),
        limit: 200,
    });
    pump_until(&mut s, "gallery loaded", |s| {
        s.gallery_cache.get(&ada).is_some_and(|messages| messages.len() == 3)
    });
    assert_eq!(
        s.gallery_cache
            .get(&ada)
            .unwrap()
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["g-link", "g-doc", "g-photo"]
    );

    s.select_chat(ada.clone());
    pump_until(&mut s, "timeline", |s| s.active_messages().len() >= 5);
    s.toggle_search_filter(SearchMediaFilter::Photos);
    pump_until(&mut s, "filtered search", |s| {
        s.search_hits.len() == 1 && s.search_hits[0].message_id == MessageId::new("g-photo")
    });
    assert_eq!(s.search_hits[0].chat_id, ada);
    s.toggle_search_filter(SearchMediaFilter::Photos);
    assert!(!s.search_active);

    s.request_jump_to_date(ada.clone(), 1_700_000_350);
    pump_until(&mut s, "jump to date", |s| {
        s.highlighted_message == Some(MessageId::new("g-doc"))
    });
    assert_eq!(s.pending_reveal, Some((ada.clone(), MessageId::new("g-doc"))));

    s.request_jump_to_date(ada.clone(), 9_999_999_999);
    pump_until(&mut s, "jump to latest", |s| {
        s.highlighted_message == Some(MessageId::new("g-link"))
    });

    s.request_jump_to_date(ChatId::new("empty@s.whatsapp.net"), 1_700_000_000);
    pump_until(&mut s, "date toast", |s| {
        s.toasts
            .iter()
            .any(|toast| toast.message.contains("No messages on or after that date"))
    });

    s.dispatch(UiCommand::Shutdown);
    backend.join();
}

#[test]
fn gallery_security_and_contact_modals_render_through_root() {
    let mut s = linked(vec![text(
        ADA,
        "link-msg",
        1_700_000_150,
        "see https://example.com/post",
    )]);
    let ada = ChatId::new(ADA);
    s.select_chat(ada.clone());
    s.apply_event(BackendEvent::ChatGalleryLoaded {
        chat: ada.clone(),
        messages: vec![text(
            ADA,
            "link-msg",
            1_700_000_150,
            "see https://example.com/post",
        )],
    });
    s.open_gallery(ada.clone());
    let mut rt = runtime(s);
    assert!(has(&rt, "gallery-dialog"));
    assert!(has(&rt, "gallery-tab-media"));
    click(&mut rt, "gallery-tab-links");
    assert!(has(&rt, "gallery-link-link-msg-0"));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.gallery.is_none());

    rt.update(|s, _| {
        s.open_security_code(UserId::new(ADA), "Ada".into());
        s.apply_event(BackendEvent::SecurityCodeLoaded {
            user: UserId::new(ADA),
            digits: "123456789012345678901234567890123456789012345678901234567890".into(),
            qr_data: None,
        });
    });
    settle(&mut rt);
    assert!(has(&rt, "verify-security-code-dialog"));
    assert!(has(&rt, "security-group-11"));
    click(&mut rt, "security-close");
    assert!(rt.state.security_code.is_none());

    rt.update(|s, _| {
        s.open_report_dialog(ada.clone(), None, "Ada".into());
    });
    settle(&mut rt);
    assert!(has(&rt, "report-spam-dialog"));
    assert!(has(&rt, "report-block-toggle"));
    click(&mut rt, "report-spam-submit");
    assert!(rt.state.report_dialog.is_none());
    assert!(commands(&mut rt).contains(&UiCommand::ReportSpam {
        chat: ada.clone(),
        message_id: None,
        block_after: false,
    }));

    rt.update(|s, _| {
        s.request_block_contact(UserId::new(ADA));
    });
    settle(&mut rt);
    assert!(has(&rt, "confirm-block-dialog"));
    click(&mut rt, "confirm-block-cancel");
    assert!(rt.state.confirm_block_user.is_none());
}

#[test]
fn group_creation_and_admin_workflows_dispatch_commands() {
    const ME: &str = "15550000000@s.whatsapp.net";
    const BOB: &str = "15550000002@s.whatsapp.net";
    const MIA: &str = "15550000009@s.whatsapp.net";
    let mut s = linked(vec![text(TEAM, "t1", 1_700_000_100, "hello")]);
    s.own_user_id = Some(UserId::new(ME));
    let ada = ContactInfo {
        id: UserId::new(ADA),
        name: Some("Ada Lovelace".into()),
        push_name: Some("Ada".into()),
        phone: Some("15551230001".into()),
        about: None,
        avatar_path: None,
    };
    let bob = ContactInfo {
        id: UserId::new(BOB),
        name: Some("Bob".into()),
        push_name: None,
        phone: Some("15550000002".into()),
        about: None,
        avatar_path: None,
    };
    s.contacts.insert(ada.id.clone(), ada.clone());
    s.contacts.insert(bob.id.clone(), bob.clone());
    s.contact_directory = vec![ada.clone(), bob.clone()];
    let chat = ChatId::new(TEAM);
    s.group_info.insert(
        chat.clone(),
        GroupInfo {
            id: chat.clone(),
            subject: "Team".into(),
            description: Some("Old description".into()),
            owner: Some(UserId::new(ME)),
            created_at: None,
            participants: vec![
                GroupParticipant {
                    id: UserId::new(ME),
                    name: Some("You".into()),
                    is_admin: true,
                    is_super_admin: false,
                    wire: None,
                },
                GroupParticipant {
                    id: UserId::new(ADA),
                    name: Some("Ada Lovelace".into()),
                    is_admin: false,
                    is_super_admin: false,
                    wire: None,
                },
            ],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        },
    );
    s.active_chat = Some(chat.clone());
    s.info_drawer_open = true;
    s.has_more.insert(chat.clone(), false);
    let mut rt = runtime(s);
    commands(&mut rt);

    assert!(has(&rt, "group-settings"));
    assert!(has(&rt, "group-invite-fetch"));
    assert!(has(&rt, "group-join-refresh"));
    assert!(has(&rt, "group-add-participant"));
    assert!(has(&rt, "group-leave"));

    press(&mut rt, Key::Text("n".into()), ctrl());
    assert!(has(&rt, "new-chat-new-group"));
    assert!(has(&rt, "new-chat-join-group"));
    click(&mut rt, "new-chat-new-group");
    assert!(!rt.state.new_chat_open);
    assert!(has(&rt, "create-group-dialog"));
    rt.update(|s, _| {
        if let Some(dialog) = s.create_group_dialog.as_mut() {
            dialog.name = TextEdit::new("Launch crew");
        }
    });
    settle(&mut rt);
    click(&mut rt, &format!("create-group-contact-{ADA}"));
    assert!(has(&rt, "create-group-chips"));
    click(&mut rt, "create-group-submit");
    assert!(commands(&mut rt).contains(&UiCommand::CreateGroup {
        subject: "Launch crew".into(),
        participants: vec![UserId::new(ADA)],
        avatar_path: None,
    }));

    press(&mut rt, Key::Text("n".into()), ctrl());
    click(&mut rt, "new-chat-join-group");
    assert!(has(&rt, "join-group-dialog"));
    rt.update(|s, _| {
        if let Some(dialog) = s.join_group_dialog.as_mut() {
            dialog.input = TextEdit::new("https://chat.whatsapp.com/AbCdEfGh");
        }
    });
    settle(&mut rt);
    click(&mut rt, "join-group-submit");
    assert!(commands(&mut rt).contains(&UiCommand::JoinGroupByLink {
        code_or_url: "https://chat.whatsapp.com/AbCdEfGh".into(),
    }));

    click(&mut rt, "group-subject-edit");
    assert!(has(&rt, "group-subject-input"));
    rt.update(|s, _| s.group_subject_input = TextEdit::new("Renamed Team"));
    settle(&mut rt);
    click(&mut rt, "group-subject-save");
    assert!(commands(&mut rt).contains(&UiCommand::SetGroupSubject {
        chat: chat.clone(),
        subject: "Renamed Team".into(),
    }));
    assert_eq!(rt.state.group_info[&chat].subject, "Renamed Team");

    click(&mut rt, "group-description-edit");
    assert!(has(&rt, "group-description-input"));
    rt.update(|s, _| s.group_description_input = TextEdit::new("New notes"));
    settle(&mut rt);
    click(&mut rt, "group-description-save");
    assert!(commands(&mut rt).contains(&UiCommand::SetGroupDescription {
        chat: chat.clone(),
        description: Some("New notes".into()),
    }));

    scroll_to(&mut rt, &format!("participant-{ADA}"));
    click(&mut rt, &format!("participant-{ADA}"));
    assert!(has(&rt, "participant-action-message"));
    assert!(has(&rt, "participant-action-admin"));
    assert!(has(&rt, "participant-action-remove"));
    click(&mut rt, "participant-action-admin");
    assert!(commands(&mut rt).contains(&UiCommand::UpdateGroupParticipants {
        chat: chat.clone(),
        action: GroupParticipantAction::Promote,
        users: vec![UserId::new(ADA)],
    }));
    assert!(
        rt.state.group_info[&chat]
            .participants
            .iter()
            .any(|p| p.id == UserId::new(ADA) && p.is_admin)
    );

    scroll_to(&mut rt, "group-add-participant");
    click(&mut rt, "group-add-participant");
    assert!(has(&rt, "add-participants-dialog"));
    assert!(!has(&rt, &format!("add-participants-contact-{ADA}")));
    assert!(has(&rt, &format!("add-participants-contact-{BOB}")));
    click(&mut rt, &format!("add-participants-contact-{BOB}"));
    click(&mut rt, "add-participants-submit");
    assert!(commands(&mut rt).contains(&UiCommand::UpdateGroupParticipants {
        chat: chat.clone(),
        action: GroupParticipantAction::Add,
        users: vec![UserId::new(BOB)],
    }));
    assert_eq!(rt.state.group_info[&chat].participants.len(), 3);

    scroll_to(&mut rt, "group-invite-fetch");
    click(&mut rt, "group-invite-fetch");
    assert!(commands(&mut rt).contains(&UiCommand::FetchGroupInviteLink {
        chat: chat.clone(),
        reset: false,
    }));
    rt.update(|s, _| {
        s.apply_event(BackendEvent::GroupInviteLinkLoaded {
            chat: ChatId::new(TEAM),
            link: "https://chat.whatsapp.com/Invite123".into(),
        });
    });
    settle(&mut rt);
    assert!(has(&rt, "group-invite-copy"));
    click(&mut rt, "group-invite-reset");
    assert!(commands(&mut rt).contains(&UiCommand::FetchGroupInviteLink {
        chat: chat.clone(),
        reset: true,
    }));

    let request = GroupJoinRequest {
        user_id: UserId::new(MIA),
        name: Some("Mia Chen".into()),
        requested_at: 1_700_000_000,
    };
    rt.update(|s, _| {
        s.apply_event(BackendEvent::GroupJoinRequestsLoaded {
            chat: ChatId::new(TEAM),
            requests: vec![request],
        });
    });
    settle(&mut rt);
    assert!(has(&rt, &format!("group-join-request-{MIA}")));
    scroll_to(&mut rt, &format!("group-join-approve-{MIA}"));
    click(&mut rt, &format!("group-join-approve-{MIA}"));
    assert!(commands(&mut rt).contains(&UiCommand::HandleGroupJoinRequest {
        chat: chat.clone(),
        user: UserId::new(MIA),
        approve: true,
    }));

    scroll_to(&mut rt, "group-leave");
    click(&mut rt, "group-leave");
    assert!(has(&rt, "leave-group-dialog"));
    click(&mut rt, "leave-group-confirm");
    assert!(commands(&mut rt).contains(&UiCommand::LeaveGroup { chat }));
    assert!(!rt.state.info_drawer_open);
}

#[test]
fn communities_and_announcement_comments_work_end_to_end() {
    const ME: &str = "15550000000@s.whatsapp.net";
    const COMMUNITY: &str = "120363300000000001@g.us";
    const JOINABLE: &str = "120363300000000003@g.us";
    let mut s = linked(Vec::new());
    let announcement = ChatId::new(TEAM);
    s.own_user_id = Some(UserId::new(ME));
    s.messages.insert(
        announcement.clone(),
        vec![text(TEAM, "post-1", 1_700_000_100, "Welcome everyone")],
    );
    s.has_more.insert(announcement.clone(), false);
    s.group_info.insert(
        announcement.clone(),
        GroupInfo {
            id: announcement.clone(),
            subject: "Announcements".into(),
            description: Some("Community news".into()),
            owner: Some(UserId::new(ME)),
            created_at: None,
            participants: vec![
                GroupParticipant {
                    id: UserId::new(ME),
                    name: Some("You".into()),
                    is_admin: true,
                    is_super_admin: false,
                    wire: None,
                },
                GroupParticipant {
                    id: UserId::new(ADA),
                    name: Some("Ada".into()),
                    is_admin: false,
                    is_super_admin: false,
                    wire: None,
                },
            ],
            admins_only: true,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: true,
            linked_parent_id: Some(ChatId::new(COMMUNITY)),
        },
    );
    let mut rt = runtime(s);
    commands(&mut rt);

    assert!(has(&rt, "nav-communities"));
    click(&mut rt, "nav-communities");
    assert_eq!(rt.state.nav_section, NavSection::Communities);
    assert!(commands(&mut rt).contains(&UiCommand::LoadCommunities));
    assert!(has(&rt, "communities-sidebar"));
    assert!(has(&rt, "community-empty"));

    click(&mut rt, "communities-new");
    assert!(has(&rt, "create-community-dialog"));
    rt.update(|s, _| {
        if let Some(dialog) = s.create_community_dialog.as_mut() {
            dialog.name = TextEdit::new("Design Community");
            dialog.description = TextEdit::new("Crits and meetups");
            dialog.create_general_chat = false;
        }
    });
    settle(&mut rt);
    click(&mut rt, "create-community-submit");
    assert!(!has(&rt, "create-community-dialog"));
    assert!(commands(&mut rt).contains(&UiCommand::CreateCommunity {
        name: "Design Community".into(),
        description: Some("Crits and meetups".into()),
        create_general_chat: false,
    }));

    let community = CommunitySummary {
        id: ChatId::new(COMMUNITY),
        subject: "Design Community".into(),
        description: Some("Crits and meetups".into()),
        avatar_path: None,
        announcement_chat_id: Some(announcement.clone()),
        is_admin: true,
        subgroups: vec![
            CommunitySubgroup {
                id: announcement.clone(),
                subject: "Announcements".into(),
                description: Some("Community news".into()),
                is_announcement: true,
                is_general: false,
                is_member: true,
                participant_count: Some(12),
            },
            CommunitySubgroup {
                id: ChatId::new(JOINABLE),
                subject: "Meetups".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: false,
                participant_count: Some(8),
            },
        ],
    };
    let subgroups = community.subgroups.clone();
    rt.update(|s, _| {
        s.apply_event(BackendEvent::CommunitiesLoaded(vec![community.clone()]));
        s.apply_event(BackendEvent::CommunitySubgroupsLoaded {
            community: ChatId::new(COMMUNITY),
            subgroups: subgroups.clone(),
        });
    });
    settle(&mut rt);
    assert!(has(&rt, &format!("community-row-{COMMUNITY}")));
    click(&mut rt, &format!("community-row-{COMMUNITY}"));
    assert!(commands(&mut rt).contains(&UiCommand::LoadCommunitySubgroups {
        community: ChatId::new(COMMUNITY),
    }));
    assert!(has(&rt, "community-detail"));
    assert!(has(&rt, "community-announcement"));
    assert!(has(&rt, "community-deactivate"));
    assert!(has(&rt, "community-create-group"));
    assert!(has(&rt, "community-link-group"));
    assert!(has(&rt, &format!("community-join-{JOINABLE}")));
    click(&mut rt, &format!("community-join-{JOINABLE}"));
    assert!(commands(&mut rt).contains(&UiCommand::JoinCommunitySubgroup {
        community: ChatId::new(COMMUNITY),
        subgroup: ChatId::new(JOINABLE),
    }));

    click(&mut rt, "community-announcement");
    assert_eq!(rt.state.nav_section, NavSection::Chats);
    assert_eq!(rt.state.active_chat, Some(announcement.clone()));
    assert!(has(&rt, "bubble/post-1"));
    assert!(has(&rt, "comments-open/post-1"));
    click(&mut rt, "comments-open/post-1");
    assert!(has(&rt, "comments-dialog"));
    assert!(has(&rt, "comments-parent"));
    assert!(commands(&mut rt).contains(&UiCommand::LoadMessageComments {
        chat: announcement.clone(),
        parent_message_id: MessageId::new("post-1"),
    }));
    rt.update(|s, _| {
        s.apply_event(BackendEvent::MessageCommentsLoaded {
            chat: announcement.clone(),
            parent_message_id: MessageId::new("post-1"),
            comments: vec![CommentItem {
                id: MessageId::new("comment-1"),
                chat_id: announcement.clone(),
                parent_message_id: MessageId::new("post-1"),
                sender_id: UserId::new(ADA),
                sender_name: "Ada".into(),
                outgoing: false,
                timestamp: 1_700_000_200,
                text: "So glad to be here!".into(),
            }],
        });
    });
    settle(&mut rt);
    assert!(has(&rt, "comment-comment-1"));
    rt.update(|s, _| {
        if let Some(dialog) = s.comments_dialog.as_mut() {
            dialog.input = TextEdit::new("Thanks for sharing");
        }
    });
    settle(&mut rt);
    click(&mut rt, "comment-send");
    assert!(commands(&mut rt).contains(&UiCommand::SendMessageComment {
        chat: announcement.clone(),
        parent_message_id: MessageId::new("post-1"),
        text: "Thanks for sharing".into(),
    }));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.comments_dialog.is_none());
    assert!(!has(&rt, "comments-dialog"));
    assert_eq!(rt.state.active_chat, Some(announcement));
}

#[test]
fn nav_rail_and_own_profile_editor_work_end_to_end() {
    let me = "15550000000@s.whatsapp.net";
    let mut s = linked(vec![text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?")]);
    s.chats[0].unread_count = 5;
    s.own_user_id = Some(UserId::new(me));
    s.own_profile = Some(OwnProfile {
        user_id: Some(UserId::new(me)),
        push_name: "Alex Rivera".into(),
        about: Some("Building calm software".into()),
        about_emoji: Some("✨".into()),
        about_expires_at: None,
        username: Some("alexrivera".into()),
        phone: Some("15550000000".into()),
        avatar_path: None,
    });
    let mut rt = runtime(s);
    commands(&mut rt);
    assert!(has(&rt, "nav-rail"));
    assert!(has(&rt, "nav-chats"));
    assert!(has(&rt, "sidebar"));
    click(&mut rt, "nav-calls");
    assert_eq!(rt.state.nav_section, NavSection::Calls);
    assert!(has(&rt, "calls-sidebar"));
    assert!(has(&rt, "calls-detail"));
    assert!(commands(&mut rt).contains(&UiCommand::LoadCallLogs));
    click(&mut rt, "nav-chats");
    assert_eq!(rt.state.nav_section, NavSection::Chats);
    assert!(has(&rt, "sidebar"));
    click(&mut rt, "nav-archived");
    assert_eq!(rt.state.filter, ChatFilter::Archived);
    assert!(commands(&mut rt).contains(&UiCommand::LoadChats {
        filter: ChatFilter::Archived,
    }));
    click(&mut rt, "nav-chats");
    assert_eq!(rt.state.filter, ChatFilter::All);
    assert!(commands(&mut rt).contains(&UiCommand::LoadChats {
        filter: ChatFilter::All,
    }));

    click(&mut rt, "nav-profile");
    assert!(rt.state.own_profile_open && has(&rt, "profile-dialog"));
    assert!(commands(&mut rt).contains(&UiCommand::LoadOwnProfile));
    assert!(has(&rt, "profile-phone"));
    assert!(has(&rt, "profile-username"));
    rt.update(|s, _| {
        s.apply_event(BackendEvent::OwnProfileLoaded(OwnProfile {
            user_id: Some(UserId::new(me)),
            push_name: "Server Updated".into(),
            about: Some("Fresh status".into()),
            about_emoji: Some("🔥".into()),
            about_expires_at: Some(123),
            username: Some("alexrivera".into()),
            phone: Some("15550000000".into()),
            avatar_path: None,
        }));
    });
    settle(&mut rt);
    assert_eq!(rt.state.own_profile_name_input.text, "Server Updated");
    assert_eq!(rt.state.own_profile_about_input.text, "Fresh status");
    assert_eq!(rt.state.own_profile_emoji_input.text, "🔥");
    rt.update(|s, _| {
        s.own_profile_name_input = TextEdit::new("  Alex Updated  ");
        s.own_profile_about_input = TextEdit::new("Shipping today");
        s.own_profile_emoji_input = TextEdit::new("🚀");
    });
    settle(&mut rt);
    click(&mut rt, "profile-name-save");
    assert!(commands(&mut rt).contains(&UiCommand::SetOwnPushName {
        name: "Alex Updated".into(),
    }));
    click(&mut rt, "profile-duration/segment2");
    assert_eq!(rt.state.own_profile_duration, TextStatusDuration::Days3);
    click(&mut rt, "profile-about-save");
    assert!(commands(&mut rt).contains(&UiCommand::SetOwnTextStatus {
        text: "Shipping today".into(),
        emoji: Some("🚀".into()),
        duration_secs: Some(259_200),
    }));
    click(&mut rt, "profile-about-clear");
    assert!(commands(&mut rt).contains(&UiCommand::ClearOwnTextStatus));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.own_profile_open && !has(&rt, "profile-dialog"));
    assert!(!rt.state.has_blocking_modal());
}

#[test]
fn favorites_labels_and_locked_chats_work_end_to_end() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start_with(&mut s, |store| {
        store
            .upsert_label(&ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 2,
                order_index: 0,
            })
            .unwrap();
        store
            .set_chat_label(&ChatId::new(ADA), "work", true)
            .unwrap();
    });
    let ada = ChatId::new(ADA);
    let team = ChatId::new(TEAM);
    pump_until(&mut s, "seeded chats labels and memberships", |s| {
        s.labels.len() == 1
            && s.chats.len() == 2
            && s.chats
                .iter()
                .find(|c| c.id == ada)
                .is_some_and(|c| c.label_ids == ["work"])
    });
    assert!(s.labels_loaded);
    assert_eq!(s.labels[0].name, "Work");
    s.filter = ChatFilter::Label("work".into());
    assert_eq!(
        s.filtered_chats()
            .into_iter()
            .map(|c| c.id.clone())
            .collect::<Vec<_>>(),
        vec![ada.clone()]
    );
    s.filter = ChatFilter::All;

    s.dispatch(UiCommand::SetFavorite {
        chat: ada.clone(),
        favorite: true,
    });
    pump_until(&mut s, "favorite chat", |s| {
        s.chats
            .iter()
            .find(|c| c.id == ada)
            .is_some_and(|c| c.favorite)
    });
    assert_eq!(s.filtered_chats().len(), 2);

    s.dispatch(UiCommand::SetChatLocked {
        chat: team.clone(),
        locked: true,
    });
    pump_until(&mut s, "locked chat", |s| {
        s.chats
            .iter()
            .find(|c| c.id == team)
            .is_some_and(|c| c.locked)
    });
    assert!(ChatFilter::Locked.matches(
        s.chats.iter().find(|c| c.id == team).unwrap()
    ));
    assert!(!ChatFilter::All.matches(
        s.chats.iter().find(|c| c.id == team).unwrap()
    ));

    s.dispatch(UiCommand::Shutdown);
    backend.join();

    let reopened = SqliteChatStore::open(backend.dir.0.join("app.db")).unwrap();
    assert!(reopened.get_chat(&ada).unwrap().unwrap().favorite);
    assert_eq!(
        reopened.get_chat(&ada).unwrap().unwrap().label_ids,
        vec!["work".to_owned()]
    );
    assert!(reopened.get_chat(&team).unwrap().unwrap().locked);
    assert_eq!(reopened.list_labels().unwrap().len(), 1);
    assert!(reopened.list_chats(ChatFilter::Favorites).unwrap().iter().any(|c| c.id == ada));
    assert!(reopened.list_chats(ChatFilter::Locked).unwrap().iter().any(|c| c.id == team));
    assert!(reopened.list_chats(ChatFilter::Label("work".into())).unwrap().iter().any(|c| c.id == ada));
    assert!(
        reopened
            .list_chats(ChatFilter::Label("work".into()))
            .unwrap()
            .iter()
            .all(|c| c.id != team)
    );
}

#[test]
fn chat_lock_passcode_gate_and_label_dialogs_work_in_the_ui() {
    let mut s = linked(vec![text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?")]);
    s.labels = vec![ChatLabel {
        id: "work".into(),
        name: "Work".into(),
        color: 2,
        order_index: 0,
    }];
    s.labels_loaded = true;
    let ada = ChatId::new(ADA);
    let team = ChatId::new(TEAM);
    s.chats[0].label_ids = vec!["work".into()];
    s.chats[1].locked = true;
    let mut rt = runtime(s);
    commands(&mut rt);

    assert!(has(&rt, "locked-entry"));
    assert_eq!(rt.state.chats.iter().filter(|c| c.locked).count(), 1);
    click(&mut rt, "locked-entry");
    assert_eq!(rt.state.filter, ChatFilter::Locked);
    assert!(has(&rt, "locked-header"));
    assert!(has(&rt, &format!("chat-{TEAM}")));
    assert!(!has(&rt, "locked-lock-again"));
    click(&mut rt, "locked-passcode");
    assert!(has(&rt, "passcode-dialog"));
    rt.update(|s, _| {
        let dialog = s.passcode_dialog.as_mut().unwrap();
        dialog.next = TextEdit::new("4321");
        dialog.confirm = TextEdit::new("4321");
    });
    settle(&mut rt);
    click(&mut rt, "passcode-save");
    assert!(!has(&rt, "passcode-dialog"));
    assert!(rt.state.has_chat_lock_passcode());
    assert!(rt.state.locked_chats_unlocked);
    assert!(has(&rt, "locked-lock-again"));

    click(&mut rt, "locked-lock-again");
    assert!(!rt.state.locked_chats_unlocked);
    assert!(has(&rt, "locked-gate"));
    assert!(!has(&rt, &format!("chat-{TEAM}")));
    rt.update(|s, _| s.lock_gate_input = TextEdit::new("0000"));
    settle(&mut rt);
    click(&mut rt, "locked-gate-unlock");
    assert!(has(&rt, "locked-gate"));
    assert!(has(&rt, "locked-gate-error"));
    assert!(!has(&rt, &format!("chat-{TEAM}")));
    rt.update(|s, _| s.lock_gate_input = TextEdit::new("4321"));
    settle(&mut rt);
    click(&mut rt, "locked-gate-unlock");
    assert!(!has(&rt, "locked-gate"));
    assert!(has(&rt, &format!("chat-{TEAM}")));

    click(&mut rt, "locked-back");
    assert_eq!(rt.state.filter, ChatFilter::All);
    assert!(!has(&rt, &format!("chat-{TEAM}")));
    assert!(!rt.state.filtered_chats().iter().any(|c| c.id == team));
    click(&mut rt, "filter-favorites");
    assert!(has(&rt, "chat-list-empty"));
    click(&mut rt, "filter-label-work");
    assert_eq!(rt.state.filter, ChatFilter::Label("work".into()));
    assert!(has(&rt, &format!("chat-{ADA}")));
    assert!(!has(&rt, &format!("chat-{TEAM}")));

    click(&mut rt, "manage-labels");
    assert!(has(&rt, "manage-labels-dialog"));
    assert!(has(&rt, "label-row-work"));
    rt.update(|s, _| {
        s.label_name_input = TextEdit::new("Family");
        s.label_editor_color = 4;
    });
    settle(&mut rt);
    click(&mut rt, "label-save");
    assert!(commands(&mut rt).contains(&UiCommand::SaveLabel {
        id: None,
        name: "Family".into(),
        color: 4,
    }));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "manage-labels-dialog"));

    click(&mut rt, "filter-all");
    right_click(&mut rt, &format!("chat-{ADA}"));
    click(&mut rt, "ctx-favorite");
    assert!(commands(&mut rt).contains(&UiCommand::SetFavorite {
        chat: ada.clone(),
        favorite: true,
    }));
    right_click(&mut rt, &format!("chat-{ADA}"));
    click(&mut rt, "ctx-labels");
    assert!(has(&rt, "chat-labels-dialog"));
    assert!(has(&rt, "chat-label-row-work"));
    assert!(has(&rt, "chat-label-new-input"));
    click(&mut rt, "chat-labels-close");
    assert!(!has(&rt, "chat-labels-dialog"));
}

fn e2e_status_group(
    author: &str,
    name: &str,
    is_own: bool,
    muted: bool,
    items: Vec<StatusItem>,
) -> StatusAuthorGroup {
    let unviewed_count = if is_own {
        0
    } else {
        items.iter().filter(|item| !item.viewed).count()
    };
    let latest_timestamp = items.iter().map(|item| item.timestamp).max().unwrap_or(0);
    StatusAuthorGroup {
        author: UserId::new(author),
        author_name: name.into(),
        avatar_path: None,
        is_own,
        muted,
        items,
        latest_timestamp,
        unviewed_count,
    }
}

fn e2e_status_item(
    id: &str,
    author: &str,
    name: &str,
    outgoing: bool,
    timestamp: i64,
    viewed: bool,
    content: StatusContent,
) -> StatusItem {
    StatusItem {
        id: MessageId::new(id),
        author: UserId::new(author),
        author_name: name.into(),
        wire_author: Some(author.into()),
        outgoing,
        timestamp,
        content,
        viewed,
        raw_proto: None,
    }
}

#[test]
fn status_sidebar_viewer_react_reply_and_post_dialog_work_end_to_end() {
    use whatsapp_rune::ui::status::STATUS_COLORS;
    const OWN: &str = "15550000000@s.whatsapp.net";
    const BOB: &str = "15551230002@s.whatsapp.net";
    const MIA: &str = "15551230003@s.whatsapp.net";
    let now = 1_700_000_100i64;
    let mut s = linked(vec![]);
    s.own_user_id = Some(UserId::new(OWN));
    s.contacts.insert(
        UserId::new(ADA),
        ContactInfo {
            id: UserId::new(ADA),
            name: Some("Ada Lovelace".into()),
            push_name: None,
            phone: Some("15551230001".into()),
            about: None,
            avatar_path: None,
        },
    );
    s.statuses = vec![
        e2e_status_group(
            OWN,
            "You",
            true,
            false,
            vec![e2e_status_item(
                "own-1",
                OWN,
                "You",
                true,
                now - 600,
                true,
                StatusContent::Text {
                    text: "My update".into(),
                    background_argb: STATUS_COLORS[0],
                    font: 0,
                },
            )],
        ),
        e2e_status_group(
            ADA,
            "Ada Lovelace",
            false,
            false,
            vec![
                e2e_status_item(
                    "ada-1",
                    ADA,
                    "Ada Lovelace",
                    false,
                    now - 300,
                    false,
                    StatusContent::Text {
                        text: "First story".into(),
                        background_argb: STATUS_COLORS[1],
                        font: 2,
                    },
                ),
                e2e_status_item(
                    "ada-2",
                    ADA,
                    "Ada Lovelace",
                    false,
                    now - 120,
                    true,
                    StatusContent::Text {
                        text: "Second story".into(),
                        background_argb: STATUS_COLORS[2],
                        font: 0,
                    },
                ),
            ],
        ),
        e2e_status_group(
            BOB,
            "Bob Martínez",
            false,
            false,
            vec![e2e_status_item(
                "bob-1",
                BOB,
                "Bob Martínez",
                false,
                now - 60,
                false,
                StatusContent::Image {
                    media: MediaMeta {
                        mime_type: "image/jpeg".into(),
                        status: MediaStatus::NotDownloaded,
                        ..MediaMeta::default()
                    },
                    caption: Some("Sunset".into()),
                },
            )],
        ),
        e2e_status_group(
            MIA,
            "Mia Chen",
            false,
            true,
            vec![e2e_status_item(
                "mia-1",
                MIA,
                "Mia Chen",
                false,
                now - 500,
                false,
                StatusContent::Text {
                    text: "Muted story".into(),
                    background_argb: STATUS_COLORS[3],
                    font: 0,
                },
            )],
        ),
    ];
    s.statuses_loaded = true;
    let mut rt = runtime(s);
    assert!(has(&rt, "nav-status-dot"));
    click(&mut rt, "nav-status");
    assert!(has(&rt, "status-sidebar"));
    assert!(has(&rt, "status-center"));
    assert!(has(&rt, "status-own"));
    assert!(has(&rt, "status-section-recent"));
    assert!(has(&rt, &format!("status-row-{ADA}")));
    assert!(has(&rt, &format!("status-row-{BOB}")));
    assert!(!has(&rt, &format!("status-row-{MIA}")));
    click(&mut rt, "status-muted-toggle");
    assert!(has(&rt, &format!("status-row-{MIA}")));
    assert!(has(&rt, &format!("status-unmute-{MIA}")));
    click(&mut rt, &format!("status-unmute-{MIA}"));
    assert!(commands(&mut rt).contains(&UiCommand::SetStatusMuted {
        user: UserId::new(MIA),
        muted: false,
    }));

    click(&mut rt, "status-center-post");
    assert!(has(&rt, "status-post-dialog"));
    rt.update(|s, _| {
        s.status_post_dialog.as_mut().unwrap().text_input = TextEdit::new("Hello from status");
    });
    settle(&mut rt);
    click(&mut rt, "status-color-4");
    click(&mut rt, "status-font-2");
    click(&mut rt, "status-post-submit");
    assert!(commands(&mut rt).contains(&UiCommand::PostTextStatus {
        text: "Hello from status".into(),
        background_argb: STATUS_COLORS[4],
        font: 2,
    }));
    assert!(!has(&rt, "status-post-dialog"));

    click(&mut rt, "status-center-post");
    click(&mut rt, "status-tab-media");
    rt.update(|s, _| {
        let dialog = s.status_post_dialog.as_mut().unwrap();
        dialog.media_path = Some(PathBuf::from("/tmp/status-video.mp4"));
        dialog.caption_input = TextEdit::new("Clip");
    });
    settle(&mut rt);
    click(&mut rt, "status-post-submit");
    assert!(commands(&mut rt).contains(&UiCommand::PostMediaStatus {
        path: PathBuf::from("/tmp/status-video.mp4"),
        caption: Some("Clip".into()),
    }));

    rt.state.dispatched_commands.clear();
    click(&mut rt, &format!("status-row-{ADA}"));
    assert!(has(&rt, "status-viewer"));
    assert!(has(&rt, "status-progress"));
    assert!(has(&rt, "status-text-body"));
    assert_eq!(rt.state.status_viewer.as_ref().unwrap().item_index, 0);
    assert!(commands(&mut rt).contains(&UiCommand::MarkStatusViewed {
        id: MessageId::new("ada-1"),
        author: UserId::new(ADA),
    }));
    click(&mut rt, "status-react-2");
    assert!(commands(&mut rt).contains(&UiCommand::ReactToStatus {
        id: MessageId::new("ada-1"),
        author: UserId::new(ADA),
        emoji: "😮".into(),
    }));
    rt.update(|s, _| {
        s.status_viewer.as_mut().unwrap().reply_input = TextEdit::new("Love this!");
    });
    settle(&mut rt);
    click(&mut rt, "status-reply-send");
    assert!(commands(&mut rt).contains(&UiCommand::ReplyToStatus {
        id: MessageId::new("ada-1"),
        author: UserId::new(ADA),
        text: "Love this!".into(),
    }));
    press(&mut rt, Key::Right, Mods::default());
    assert_eq!(rt.state.status_viewer.as_ref().unwrap().item_index, 1);
    press(&mut rt, Key::Right, Mods::default());
    assert_eq!(
        rt.state.status_viewer.as_ref().unwrap().author,
        UserId::new(BOB)
    );
    assert!(has(&rt, "status-image"));
    let next_commands = commands(&mut rt);
    assert!(next_commands.contains(&UiCommand::DownloadStatusMedia {
        id: MessageId::new("bob-1"),
    }));
    assert!(next_commands.contains(&UiCommand::MarkStatusViewed {
        id: MessageId::new("bob-1"),
        author: UserId::new(BOB),
    }));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "status-viewer"));
    assert!(!has(&rt, "nav-status-dot"));

    click(&mut rt, "status-own");
    assert!(has(&rt, "status-viewer"));
    assert!(has(&rt, "status-delete"));
    click(&mut rt, "status-delete");
    assert!(commands(&mut rt).contains(&UiCommand::DeleteOwnStatus {
        id: MessageId::new("own-1"),
    }));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "status-viewer"));
}

#[test]
fn channels_sidebar_feed_reactions_polls_and_dialogs_work_end_to_end() {
    let mut s = linked(vec![]);
    let channel = ChatId::new("120363000000000900@newsletter");
    s.channels = vec![ChannelSummary {
        id: channel.clone(),
        name: "Design Weekly".into(),
        description: Some("Product updates".into()),
        invite_code: Some("AbCd1234".into()),
        subscriber_count: 1200,
        verified: true,
        muted: false,
        role: ChannelRole::Owner,
        avatar_path: None,
        preview_text: Some("Welcome to the channel".into()),
        last_post_at: Some(1_700_000_100),
    }];
    s.channels_loaded = true;
    s.channel_posts.insert(
        channel.clone(),
        vec![
            ChannelPost {
                server_id: 10,
                message_id: "POST10".into(),
                timestamp: 1_700_000_000,
                views_count: 12,
                kind: ChannelPostKind::Text("*Hello* _channel_".into()),
                reactions: vec![ChannelReactionCount {
                    emoji: "👍".into(),
                    count: 2,
                }],
                my_reaction: None,
                edited: false,
            },
            ChannelPost {
                server_id: 11,
                message_id: "POST11".into(),
                timestamp: 1_700_000_100,
                views_count: 4,
                kind: ChannelPostKind::Poll {
                    question: "Ready?".into(),
                    options: vec![
                        ChannelPollOption {
                            name: "Yes".into(),
                            vote_count: 2,
                        },
                        ChannelPollOption {
                            name: "No".into(),
                            vote_count: 1,
                        },
                    ],
                    my_votes: Vec::new(),
                },
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
            },
        ],
    );
    let mut rt = runtime(s);
    commands(&mut rt);

    click(&mut rt, "nav-channels");
    assert_eq!(rt.state.nav_section, NavSection::Channels);
    assert!(has(&rt, "channels-sidebar"));
    assert!(has(&rt, &format!("channel-row-{channel}")));
    assert!(has(&rt, &format!("channel-verified-{channel}")));
    assert!(has(&rt, &format!("channel-role-{channel}")));

    click(&mut rt, &format!("channel-row-{channel}"));
    let dispatched = commands(&mut rt);
    assert!(dispatched.contains(&UiCommand::LoadChannelPosts {
        channel: channel.clone(),
        before_server_id: None,
    }));
    assert!(dispatched.contains(&UiCommand::SubscribeChannelLive {
        channel: channel.clone(),
    }));
    assert!(has(&rt, "channel-feed"));
    assert!(has(&rt, "channel-header"));
    assert!(has(&rt, "channel-mute"));
    assert!(has(&rt, "channel-copy-invite"));
    assert!(has(&rt, "channel-edit"));
    assert!(has(&rt, "channel-delete"));
    assert!(has(&rt, "channel-post-10"));
    assert!(has(&rt, "channel-post-11"));
    assert!(has(&rt, "channel-load-older"));
    assert!(has(&rt, "channel-composer"));
    assert!(has(&rt, "channel-new-poll"));
    assert!(has(&rt, "channel-send"));

    click(&mut rt, "channel-quick-react-10-0");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::ReactToChannelPost {
            channel: channel.clone(),
            server_id: 10,
            emoji: "👍".into(),
        })
    );
    assert_eq!(
        rt.state.channel_posts[&channel][0].my_reaction.as_deref(),
        Some("👍")
    );

    click(&mut rt, "channel-poll-option-11-1");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::VoteChannelPoll {
            channel: channel.clone(),
            server_id: 11,
            option_names: vec!["No".into()],
        })
    );

    click(&mut rt, "channel-follow-link");
    assert!(has(&rt, "channel-join-dialog"));
    assert!(has(&rt, "channel-join-hint"));
    rt.update(|s, _| {
        s.channel_join_dialog.as_mut().unwrap().input =
            TextEdit::new("https://whatsapp.com/channel/AbCd1234");
    });
    settle(&mut rt);
    click(&mut rt, "channel-join-submit");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::JoinChannelByInvite {
            invite: "https://whatsapp.com/channel/AbCd1234".into(),
        })
    );

    click(&mut rt, "channel-new");
    assert!(has(&rt, "channel-editor-dialog"));
    rt.update(|s, _| {
        let dialog = s.channel_editor_dialog.as_mut().unwrap();
        dialog.name = TextEdit::new("Launch News");
        dialog.description = TextEdit::new("Release updates");
    });
    settle(&mut rt);
    click(&mut rt, "channel-editor-submit");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::CreateChannel {
            name: "Launch News".into(),
            description: Some("Release updates".into()),
        })
    );

    rt.update(|s, _| s.channel_draft = TextEdit::new("Big release today"));
    settle(&mut rt);
    click(&mut rt, "channel-send");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::SendChannelText {
            channel: channel.clone(),
            text: "Big release today".into(),
        })
    );

    click(&mut rt, "channel-new-poll");
    assert!(has(&rt, "channel-poll-dialog"));
    rt.update(|s, _| {
        let dialog = s.channel_poll_dialog.as_mut().unwrap();
        dialog.question = TextEdit::new("Ship it?");
        dialog.options[0] = TextEdit::new("Yes");
        dialog.options[1] = TextEdit::new("No");
    });
    settle(&mut rt);
    click(&mut rt, "channel-poll-submit");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::SendChannelPoll {
            channel: channel.clone(),
            question: "Ship it?".into(),
            options: vec!["Yes".into(), "No".into()],
            max_selections: 1,
        })
    );

    click(&mut rt, "channel-delete");
    assert!(has(&rt, "channel-delete-dialog"));
    click(&mut rt, "channel-delete-cancel");
    assert!(!has(&rt, "channel-delete-dialog"));
    click(&mut rt, "channel-edit");
    assert!(has(&rt, "channel-editor-dialog"));
    rt.update(|s, _| {
        s.channel_editor_dialog.as_mut().unwrap().name = TextEdit::new("Design Weekly Updated");
    });
    settle(&mut rt);
    click(&mut rt, "channel-editor-submit");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::UpdateChannel {
            channel: channel.clone(),
            name: Some("Design Weekly Updated".into()),
            description: Some("Product updates".into()),
        })
    );
}

#[test]
fn channel_subscriber_has_unfollow_but_no_composer() {
    let mut s = linked(vec![]);
    let channel = ChatId::new("120363000000000901@newsletter");
    s.channels = vec![ChannelSummary {
        id: channel.clone(),
        name: "Public Updates".into(),
        description: None,
        invite_code: None,
        subscriber_count: 10,
        verified: false,
        muted: true,
        role: ChannelRole::Subscriber,
        avatar_path: None,
        preview_text: None,
        last_post_at: None,
    }];
    s.channels_loaded = true;
    s.nav_section = NavSection::Channels;
    s.selected_channel = Some(channel.clone());
    s.channel_posts.insert(channel.clone(), Vec::new());
    let mut rt = runtime(s);
    commands(&mut rt);
    assert!(has(&rt, "channel-feed"));
    assert!(has(&rt, "channel-unfollow"));
    assert!(!has(&rt, "channel-composer"));
    assert!(!has(&rt, "channel-edit"));
    assert!(!has(&rt, "channel-delete"));
    click(&mut rt, "channel-unfollow");
    assert!(has(&rt, "channel-leave-dialog"));
    click(&mut rt, "channel-leave-confirm");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::LeaveChannel { channel })
    );
}

#[test]
fn calls_tab_and_incoming_call_alert_work_end_to_end() {
    let mut s = linked(vec![text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?")]);
    let ada_call = CallRecord {
        call_id: "call-ada".into(),
        peer_id: UserId::new(ADA),
        peer_name: "Ada".into(),
        chat_id: Some(ChatId::new(ADA)),
        direction: CallDirection::Outgoing,
        is_video: true,
        is_group: false,
        outcome: CallOutcome::Connected,
        started_at: 1_700_000_200,
        duration_secs: Some(135),
        participants: vec![UserId::new(ADA), UserId::new("15550000000@s.whatsapp.net")],
    };
    let missed_call = CallRecord {
        call_id: "call-missed".into(),
        peer_id: UserId::new(TEAM),
        peer_name: "Team".into(),
        chat_id: Some(ChatId::new(TEAM)),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: true,
        outcome: CallOutcome::Missed,
        started_at: 1_700_000_100,
        duration_secs: None,
        participants: vec![UserId::new(ADA)],
    };
    s.calls = vec![ada_call.clone(), missed_call.clone()];
    s.calls_loaded = true;
    let mut rt = runtime(s);

    click(&mut rt, "nav-calls");
    assert_eq!(rt.state.nav_section, NavSection::Calls);
    assert!(has(&rt, "calls-sidebar"));
    assert!(has(&rt, "calls-detail"));
    assert!(has(&rt, "calls-empty-detail"));
    assert!(has(&rt, "call-row-call-ada"));
    assert!(has(&rt, "call-row-call-missed"));
    assert!(commands(&mut rt).contains(&UiCommand::LoadCallLogs));

    click(&mut rt, "calls-filter-missed");
    assert_eq!(rt.state.call_filter, whatsapp_rune::ui::state::CallFilter::Missed);
    assert!(!has(&rt, "call-row-call-ada"));
    assert!(has(&rt, "call-row-call-missed"));
    click(&mut rt, "calls-filter-all");
    assert!(has(&rt, "call-row-call-ada"));

    click(&mut rt, "call-row-call-ada");
    assert_eq!(rt.state.selected_call.as_deref(), Some("call-ada"));
    assert!(has(&rt, "call-detail"));
    assert!(has(&rt, "call-message"));
    assert!(has(&rt, "call-remove"));
    assert!(!has(&rt, "calls-empty-detail"));

    click(&mut rt, "call-message");
    assert_eq!(rt.state.nav_section, NavSection::Chats);
    assert_eq!(rt.state.active_chat, Some(ChatId::new(ADA)));
    assert!(has(&rt, "sidebar"));
    assert!(commands(&mut rt).iter().any(|command| matches!(
        command,
        UiCommand::OpenChat { chat } if chat == &ChatId::new(ADA)
    )));

    click(&mut rt, "nav-calls");
    click(&mut rt, "call-row-call-ada");
    click(&mut rt, "call-remove");
    assert_eq!(rt.state.selected_call, None);
    assert!(commands(&mut rt).contains(&UiCommand::DeleteCallLog {
        call_id: "call-ada".into(),
    }));
    rt.update(|s, _| {
        s.apply_event(BackendEvent::CallLogsLoaded(vec![missed_call.clone()]));
    });
    settle(&mut rt);
    assert_eq!(rt.state.calls.len(), 1);
    assert!(!has(&rt, "call-row-call-ada"));
    assert!(has(&rt, "call-row-call-missed"));

    click(&mut rt, "calls-clear");
    assert!(rt.state.confirm_clear_calls);
    assert!(has(&rt, "calls-clear-confirm"));
    click(&mut rt, "calls-clear-cancel");
    assert!(!rt.state.confirm_clear_calls);
    click(&mut rt, "calls-clear");
    click(&mut rt, "calls-clear-confirm");
    assert!(commands(&mut rt).contains(&UiCommand::ClearCallLogs));
    assert!(!rt.state.confirm_clear_calls);

    let alert = IncomingCallAlert {
        call_id: "ring-1".into(),
        caller: UserId::new(ADA),
        caller_name: "Ada".into(),
        caller_avatar: None,
        group_jid: None,
        is_video: true,
        is_group: false,
        received_at: 1_700_000_300,
    };
    rt.update(|s, _| {
        s.apply_event(BackendEvent::IncomingCallRinging(alert.clone()));
    });
    settle(&mut rt);
    assert!(has(&rt, "incoming-call-overlay"));
    assert!(has(&rt, "incoming-call-silence"));
    assert!(has(&rt, "incoming-call-decline"));
    commands(&mut rt);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.incoming_call.is_none());
    assert!(!has(&rt, "incoming-call-overlay"));
    assert!(commands(&mut rt).contains(&UiCommand::SilenceIncomingCall {
        call_id: "ring-1".into(),
    }));

    rt.update(|s, _| {
        s.apply_event(BackendEvent::IncomingCallRinging(alert));
    });
    settle(&mut rt);
    assert!(has(&rt, "incoming-call-overlay"));
    click(&mut rt, "incoming-call-decline");
    assert!(rt.state.incoming_call.is_none());
    assert!(!has(&rt, "incoming-call-overlay"));
    assert!(commands(&mut rt).contains(&UiCommand::DeclineIncomingCall {
        call_id: "ring-1".into(),
    }));
}

#[test]
fn worker_call_logs_load_resolve_delete_and_clear_end_to_end() {
    let mut s = AppUiState::default();
    let mut backend = Backend::start_with(&mut s, |store| {
        store
            .upsert_call_log(&CallRecord {
                call_id: "c1".into(),
                peer_id: UserId::new(ADA),
                peer_name: "Old Name".into(),
                chat_id: Some(ChatId::new(ADA)),
                direction: CallDirection::Outgoing,
                is_video: false,
                is_group: false,
                outcome: CallOutcome::Connected,
                started_at: 1_700_000_000,
                duration_secs: Some(60),
                participants: vec![UserId::new(ADA)],
            })
            .unwrap();
    });
    pump_until(&mut s, "call log hydration", |s| {
        s.calls_loaded && s.calls.len() == 1
    });
    assert_eq!(s.calls[0].call_id, "c1");
    assert_eq!(s.calls[0].peer_name, "Ada");

    s.dispatch(UiCommand::DeleteCallLog {
        call_id: "c1".into(),
    });
    pump_until(&mut s, "call log deleted", |s| {
        s.calls_loaded && s.calls.is_empty()
    });
    assert!(backend.store.list_call_logs(10).unwrap().is_empty());

    backend
        .store
        .upsert_call_log(&CallRecord {
            call_id: "c2".into(),
            peer_id: UserId::new(ADA),
            peer_name: "Ada".into(),
            chat_id: Some(ChatId::new(ADA)),
            direction: CallDirection::Incoming,
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Missed,
            started_at: 1_700_000_100,
            duration_secs: None,
            participants: vec![UserId::new(ADA)],
        })
        .unwrap();
    s.dispatch(UiCommand::LoadCallLogs);
    pump_until(&mut s, "call log reloaded", |s| {
        s.calls.iter().any(|record| record.call_id == "c2")
    });
    s.dispatch(UiCommand::ClearCallLogs);
    pump_until(&mut s, "call log cleared", |s| {
        s.calls_loaded && s.calls.is_empty()
    });
    assert!(backend.store.list_call_logs(10).unwrap().is_empty());

    s.dispatch(UiCommand::Shutdown);
    backend.join();
}

#[test]
fn voice_call_and_call_link_flows_work_end_to_end() {
    let mut s = linked(vec![text(ADA, "a1", 1_700_000_150, "Lunch tomorrow?")]);
    s.select_chat(ChatId::new(ADA));
    let mut rt = runtime(s);
    commands(&mut rt);

    assert!(has(&rt, "chat-voice-call"));
    click(&mut rt, "chat-voice-call");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::StartVoiceCall {
            chat: ChatId::new(ADA),
        })
    );

    let call = ActiveCallState {
        call_id: "CALL1".into(),
        peer_chat: Some(ChatId::new(ADA)),
        title: "Ada".into(),
        is_group: false,
        is_video: false,
        phase: CallPhaseUi::Dialing,
        connected_at: None,
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        call_link_url: None,
    };
    rt.update(|s, _| {
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(call.clone()))));
    });
    settle(&mut rt);
    assert!(has(&rt, "active-call-overlay"));
    assert!(has(&rt, "active-call-expanded"));
    assert!(has(&rt, "call-status"));
    assert!(has(&rt, "call-toggle-mute"));
    assert!(has(&rt, "call-toggle-speaker"));
    assert!(has(&rt, "call-hangup"));

    click(&mut rt, "call-toggle-mute");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::SetCallMuted(true))
    );
    let mut muted = call.clone();
    muted.muted = true;
    rt.update(|s, _| {
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(muted.clone()))));
    });
    settle(&mut rt);
    click(&mut rt, "call-toggle-speaker");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::SetCallSpeakerMuted(true))
    );
    let mut connected = muted.clone();
    connected.speaker_muted = true;
    connected.phase = CallPhaseUi::Connected;
    connected.connected_at = Some(1_700_000_000);
    rt.update(|s, _| {
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(connected.clone()))));
    });
    settle(&mut rt);
    click(&mut rt, "call-toggle-expand");
    assert!(!rt.state.call_expanded);
    assert!(has(&rt, "active-call-compact"));
    assert!(has(&rt, "call-toggle-mute"));
    click(&mut rt, "call-toggle-expand");
    assert!(rt.state.call_expanded);
    assert!(has(&rt, "active-call-expanded"));

    press(&mut rt, Key::Text("n".into()), ctrl());
    assert!(has(&rt, "new-chat-dialog"));
    assert!(has(&rt, "new-chat-call-link"));
    click(&mut rt, "new-chat-call-link");
    assert!(has(&rt, "call-link-dialog"));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "call-link-dialog"));
    assert!(rt.state.active_call.is_some());
    assert!(has(&rt, "active-call-overlay"));

    assert!(has(&rt, "active-call-link"));
    click(&mut rt, "active-call-link");
    assert!(has(&rt, "call-link-dialog"));
    click(&mut rt, "call-link-create-voice");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::CreateCallLink { is_video: false })
    );
    let url = "https://call.whatsapp.com/voice/Token123".to_owned();
    rt.update(|s, _| {
        assert!(s.apply_event(BackendEvent::CallLinkCreated {
            url: url.clone(),
            is_video: false,
        }));
    });
    settle(&mut rt);
    assert!(has(&rt, "call-link-created-url"));
    rt.update(|s, _| {
        s.call_link_dialog.as_mut().unwrap().input = TextEdit::new(url.clone());
    });
    settle(&mut rt);
    click(&mut rt, "call-link-join");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::JoinCallLink {
            url_or_token: url,
        })
    );
    assert!(!has(&rt, "call-link-dialog"));

    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.call_expanded);
    assert!(rt.state.active_call.is_some());
    assert!(has(&rt, "active-call-compact"));
    assert!(!commands(&mut rt).contains(&UiCommand::HangUpCall));

    click(&mut rt, "call-hangup");
    assert_eq!(
        commands(&mut rt).last(),
        Some(&UiCommand::HangUpCall)
    );
    rt.update(|s, _| {
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(None)));
    });
    settle(&mut rt);
    assert!(rt.state.active_call.is_none());
    assert!(!has(&rt, "active-call-overlay"));
}
