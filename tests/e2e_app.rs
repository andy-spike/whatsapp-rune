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
    AppSettings, AuthPrompt, ChatId, ChatKind, ChatSummary, ConnectionState, ContactInfo, GroupInfo,
    GroupParticipant, MediaMeta, MediaStatus, Mention, MessageId, MessageItem, MessageKind,
    ReceiptState, ThemePreference, UserId,
};
use whatsapp_rune::media::{MediaError, open_externally};
use whatsapp_rune::storage::{ChatStore, SqliteChatStore};
use whatsapp_rune::theme::WhatsAppTheme;
use whatsapp_rune::ui::composer::COMPOSER_INPUT_KEY;
use whatsapp_rune::ui::root::{DROP_ZONE_KEY, handle_global_key};
use whatsapp_rune::ui::state::{ContextMenuState, ContextMenuTarget, LightboxState};
use whatsapp_rune::ui::{AppUiState, root_view};
use whatsapp_rune::whatsapp::{WorkerConfig, spawn_worker};

const ADA: &str = "15551230001@s.whatsapp.net";
const TEAM: &str = "120363025@g.us";
const TIMEOUT: Duration = Duration::from_secs(10);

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
        let dir = TempDir::new();
        let store = Arc::new(SqliteChatStore::open(dir.0.join("app.db")).unwrap());
        seed(&store);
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
            filter: s.filter,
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
