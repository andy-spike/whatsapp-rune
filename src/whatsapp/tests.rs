use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use whatsapp_rust::prelude::{MessageBuilderExt, wa};
use whatsapp_rust::types::events::Event;
use whatsapp_rust::types::message::{MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::MessageField;

use super::core::{ChatFlags, Core};
use super::{WorkerConfig, actions, ingest, jid, outgoing, run_worker};
use crate::bridge::{self, AppBridge, BackendEvent, UiCommand};
use crate::domain::*;
use crate::storage::{ChatStore, Result};

type Key = (ChatId, MessageId);

#[derive(Default)]
struct Data {
    chats: BTreeMap<ChatId, ChatSummary>,
    messages: BTreeMap<Key, MessageItem>,
    raw: HashMap<Key, Vec<u8>>,
    contacts: HashMap<UserId, ContactInfo>,
    groups: HashMap<ChatId, GroupInfo>,
    settings: AppSettings,
}

#[derive(Default)]
struct MemStore(Mutex<Data>);

impl MemStore {
    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.0.lock().unwrap()
    }

    fn chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary)) -> Result<bool> {
        Ok(self.data().chats.get_mut(id).map(change).is_some())
    }

    fn message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        change: impl FnOnce(&mut MessageItem),
    ) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        Ok(self.data().messages.get_mut(&key).map(change).is_some())
    }
}

impl ChatStore for MemStore {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()> {
        self.data().chats.insert(chat.id.clone(), chat.clone());
        Ok(())
    }
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
        let mut chats: Vec<_> = self
            .data()
            .chats
            .values()
            .filter(|c| filter.matches(c))
            .cloned()
            .collect();
        chats.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        Ok(chats)
    }
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>> {
        Ok(self.data().chats.get(chat).cloned())
    }
    fn delete_chat(&self, chat: &ChatId) -> Result<bool> {
        let mut data = self.data();
        data.messages.retain(|k, _| &k.0 != chat);
        Ok(data.chats.remove(chat).is_some())
    }
    fn merge_chat_atomic(&self, from: &ChatId, into: &ChatId) -> Result<Option<(ChatSummary, bool)>> {
        let mut data = self.data();
        let Some(old) = data.chats.remove(from) else {
            return Ok(None);
        };
        let keys: Vec<(ChatId, MessageId)> = data
            .messages
            .keys()
            .filter(|(c, _)| c == from)
            .cloned()
            .collect();
        let mut moved_any = false;
        let mut dup_unread: u32 = 0;
        for key in keys {
            if let Some(mut msg) = data.messages.remove(&key) {
                let raw = data.raw.remove(&key);
                msg.chat_id = into.clone();
                if msg.sender_id.as_str() == from.as_str() {
                    msg.sender_id = UserId::new(into.as_str());
                }
                for reaction in &mut msg.reactions {
                    if reaction.sender_id.as_str() == from.as_str() {
                        reaction.sender_id = UserId::new(into.as_str());
                    }
                }
                let target_key = (into.clone(), msg.id.clone());
                let mut replace_raw = None;
                if let Some(existing) = data.messages.get_mut(&target_key) {
                    if !msg.outgoing && msg.receipt != ReceiptState::Read {
                        dup_unread = dup_unread.saturating_add(1);
                    }
                    existing.starred |= msg.starred;
                    existing.deleted |= msg.deleted;
                    if msg.edited && !existing.edited && !existing.deleted {
                        existing.kind = msg.kind;
                        existing.edited = true;
                        replace_raw = raw;
                    }
                    for reaction in msg.reactions {
                        if !reaction.emoji.is_empty()
                            && !existing
                                .reactions
                                .iter()
                                .any(|r| r.sender_id == reaction.sender_id)
                        {
                            existing.reactions.push(reaction);
                        }
                    }
                    existing.receipt = existing.receipt.advance(msg.receipt);
                } else {
                    data.messages.insert(target_key.clone(), msg);
                    moved_any = true;
                    replace_raw = raw;
                }
                if let Some(raw) = replace_raw {
                    data.raw.insert(target_key, raw);
                }
            }
        }
        let merged = match data.chats.get(into).cloned() {
            Some(mut chat) => {
                if old.last_message_ts > chat.last_message_ts {
                    chat.last_message_ts = old.last_message_ts;
                    chat.last_message_preview = old.last_message_preview.clone();
                    chat.last_message_outgoing = old.last_message_outgoing;
                    chat.last_receipt = old.last_receipt;
                }
                chat.pinned |= old.pinned;
                chat.muted_until = match (chat.muted_until, old.muted_until) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                if chat.avatar_path.is_none() {
                    chat.avatar_path = old.avatar_path.clone();
                }
                chat.unread_count = chat
                    .unread_count
                    .saturating_add(old.unread_count.saturating_sub(dup_unread));
                chat
            }
            None => ChatSummary {
                id: into.clone(),
                ..old
            },
        };
        data.chats.insert(into.clone(), merged.clone());
        Ok(Some((merged, moved_any)))
    }
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        let mut data = self.data();
        let before = data.messages.len();
        data.messages.retain(|(c, _), m| {
            !(c == chat && m.timestamp <= up_to_ts && (delete_starred || !m.starred))
        });
        Ok(before - data.messages.len())
    }
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool> {
        self.chat(chat, |c| c.pinned = pinned)
    }
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool> {
        self.chat(chat, |c| c.muted_until = until)
    }
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool> {
        self.chat(chat, |c| c.archived = archived)
    }
    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        self.chat(chat, |c| c.unread_count = count)
    }
    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        let key = (message.chat_id.clone(), message.id.clone());
        self.data().messages.insert(key, message.clone());
        Ok(())
    }
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()> {
        messages.iter().try_for_each(|m| self.upsert_message(m))
    }
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let mut list: Vec<_> = self
            .data()
            .messages
            .values()
            .filter(|m| &m.chat_id == chat && before.is_none_or(|b| m.cursor() < *b))
            .cloned()
            .collect();
        list.sort_by_key(MessageItem::cursor);
        list.drain(..list.len().saturating_sub(limit));
        Ok(list)
    }
    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        let mut list: Vec<MessageItem> = self
            .data()
            .messages
            .values()
            .filter(|m| &m.chat_id == chat)
            .cloned()
            .collect();
        list.sort_by_key(MessageItem::cursor);
        let Some(pos) = list.iter().position(|m| &m.id == id) else {
            return Ok(Vec::new());
        };
        if limit == 0 {
            return Ok(Vec::new());
        }
        let half = (limit - 1) / 2;
        let newer_avail = list.len().saturating_sub(pos + 1);
        let take_older = pos.min(half.max((limit - 1).saturating_sub(newer_avail)));
        let start = pos - take_older;
        let end = (start + limit).min(list.len());
        Ok(list[start..end].to_vec())
    }
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        Ok(self
            .data()
            .messages
            .get(&(chat.clone(), id.clone()))
            .cloned())
    }
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let key = (chat.clone(), id.clone());
        Ok(self.data().messages.remove(&key).is_some())
    }
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.message(chat, id, |m| m.deleted = true)
    }
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool> {
        self.message(chat, id, |m| {
            m.kind = MessageKind::Text(body.into());
            m.edited = true;
        })
    }
    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool> {
        self.message(chat, id, |m| m.timestamp = timestamp)
    }
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool> {
        self.message(chat, id, |m| m.receipt = m.receipt.advance(receipt))
    }
    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        if let Some(msg) = data.messages.get_mut(&(chat.clone(), id.clone()))
            && msg.outgoing
            && matches!(msg.receipt, ReceiptState::Pending | ReceiptState::Sent)
        {
            msg.receipt = ReceiptState::Failed;
            return Ok(true);
        }
        Ok(false)
    }
    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize> {
        let mut count = 0;
        for ((c, _), msg) in &mut self.data().messages {
            if c == chat && !msg.outgoing && msg.receipt != ReceiptState::Read {
                msg.receipt = ReceiptState::Read;
                count += 1;
            }
        }
        Ok(count)
    }
    fn fail_all_pending_outgoing(&self) -> Result<usize> {
        let mut data = self.data();
        let mut count = 0;
        for msg in data.messages.values_mut() {
            if msg.outgoing && msg.receipt == ReceiptState::Pending {
                msg.receipt = ReceiptState::Failed;
                count += 1;
            }
        }
        for chat in data.chats.values_mut() {
            if chat.last_message_outgoing && chat.last_receipt == Some(ReceiptState::Pending) {
                chat.last_receipt = Some(ReceiptState::Failed);
            }
        }
        Ok(count)
    }
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool> {
        self.message(chat, id, |m| {
            m.reactions.retain(|r| r.sender_id != reaction.sender_id);
            if !reaction.emoji.is_empty() {
                m.reactions.push(reaction.clone());
            }
        })
    }
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool> {
        self.message(chat, id, |m| m.starred = starred)
    }
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool> {
        self.data()
            .raw
            .insert((chat.clone(), id.clone()), raw.to_vec());
        Ok(true)
    }
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self.data().raw.get(&(chat.clone(), id.clone())).cloned())
    }
    fn search_messages(&self, _: &str, _: Option<&ChatId>, _: usize) -> Result<Vec<SearchHit>> {
        Ok(Vec::new())
    }
    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()> {
        self.data()
            .contacts
            .insert(contact.id.clone(), contact.clone());
        Ok(())
    }
    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>> {
        Ok(self.data().contacts.get(id).cloned())
    }
    fn upsert_group(&self, group: &GroupInfo) -> Result<()> {
        self.data().groups.insert(group.id.clone(), group.clone());
        Ok(())
    }
    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>> {
        Ok(self.data().groups.get(id).cloned())
    }
    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        _: Option<&Path>,
    ) -> Result<bool> {
        self.message(chat, id, |m| {
            if let Some(media) = m.kind.media_mut() {
                media.status = status.clone();
                if let Some(path) = local_path {
                    media.local_path = Some(path.into());
                }
            }
        })
    }
    fn clear_media_path(&self, path: &Path) -> Result<usize> {
        let mut count = 0;
        for msg in self.data().messages.values_mut() {
            if let Some(media) = msg.kind.media_mut()
                && media.local_path.as_deref() == Some(path)
            {
                media.local_path = None;
                media.status = MediaStatus::NotDownloaded;
                count += 1;
            }
        }
        Ok(count)
    }
    fn load_settings(&self) -> Result<AppSettings> {
        Ok(self.data().settings.clone())
    }
    fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.data().settings = settings.clone();
        Ok(())
    }
    fn clear_account_data(&self) -> Result<()> {
        let mut data = self.data();
        *data = Data {
            settings: data.settings.clone(),
            ..Data::default()
        };
        Ok(())
    }
}

const ANA: &str = "15550001111@s.whatsapp.net";
const BOB: &str = "15550002222@s.whatsapp.net";
const GROUP: &str = "1203630000@g.us";

struct Rig {
    core: Arc<Core>,
    store: Arc<MemStore>,
    app: AppBridge,
}

impl Rig {
    fn new() -> Self {
        let store = Arc::new(MemStore::default());
        let (app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        Self { core, store, app }
    }

    fn events(&self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        self.app.drain_events(&mut out);
        out
    }

    fn receive(&self, from: Incoming<'_>, message: wa::Message) {
        let source = MessageSource {
            chat: jid::parse(from.chat).unwrap(),
            sender: jid::parse(from.sender).unwrap(),
            sender_alt: from.sender_alt.and_then(jid::parse),
            is_from_me: from.from_me,
            is_group: from.chat.ends_with("@g.us"),
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: from.id.into(),
            push_name: "Ana".into(),
            ..MessageInfo::default()
        };
        let event = batch(message, info);
        ingest::handle(&self.core, &event);
    }

    fn stored(&self, chat: &str, id: &str) -> Option<MessageItem> {
        self.store
            .get_message(&ChatId::new(chat), &MessageId::new(id))
            .unwrap()
    }

    fn chat(&self, id: &str) -> ChatSummary {
        self.store.get_chat(&ChatId::new(id)).unwrap().unwrap()
    }
}

fn batch(message: wa::Message, info: MessageInfo) -> Event {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};
    let inbound = InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(info))
        .build();
    Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound]))
            .origin(BatchOrigin::Live)
            .build(),
    )
}

#[derive(Clone, Copy)]
struct Incoming<'a> {
    id: &'a str,
    chat: &'a str,
    sender: &'a str,
    sender_alt: Option<&'a str>,
    from_me: bool,
}

fn dm(id: &str) -> Incoming<'_> {
    Incoming {
        id,
        chat: ANA,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    }
}

fn key(id: &str) -> MessageField<wa::MessageKey> {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    MessageField::some(key)
}

fn revoke(id: &str) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.key = key(id);
    protocol.r#type = Some(wa::message::protocol_message::Type::REVOKE);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    message
}

#[test]
fn a_new_message_updates_the_chat_and_notifies_once() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let events = rig.events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.sender_name == "Ana"))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Notify(n) if n.body == "hi" && n.title == "Ana"
    )));
    let chat = rig.chat(ANA);
    assert_eq!((chat.unread_count, chat.title.as_str()), (1, "Ana"));
    assert!(
        rig.store
            .get_raw_message(&chat.id, &MessageId::new("M1"))
            .unwrap()
            .is_some()
    );

    rig.receive(dm("M1"), wa::Message::text("hi"));
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.core.set_flags(
        &ChatId::new(ANA),
        ChatFlags {
            muted_until: Some(Some(MUTED_FOREVER)),
            ..ChatFlags::default()
        },
    );
    rig.receive(dm("M2"), wa::Message::text("again"));
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
}

#[test]
fn only_the_author_can_edit_or_revoke() {
    let rig = Rig::new();
    let from = |id, sender| Incoming {
        id,
        chat: GROUP,
        sender,
        sender_alt: None,
        from_me: false,
    };
    rig.receive(from("M1", ANA), wa::Message::text("original"));
    rig.receive(from("R1", BOB), revoke("M1"));
    assert!(!rig.stored(GROUP, "M1").unwrap().deleted);

    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key("M1");
    reaction.text = Some("👍".into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    rig.receive(from("X1", BOB), message);
    assert_eq!(rig.stored(GROUP, "M1").unwrap().reactions[0].emoji, "👍");

    let mut edit = wa::message::ProtocolMessage::default();
    edit.key = key("M1");
    edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit.edited_message = MessageField::some(wa::Message::text("edited"));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(edit);
    rig.receive(from("E1", ANA), message);
    let stored = rig.stored(GROUP, "M1").unwrap();
    assert!(stored.edited);
    assert_eq!(rig.chat(GROUP).last_message_preview, "edited");

    rig.receive(from("R2", ANA), revoke("M1"));
    assert!(rig.stored(GROUP, "M1").unwrap().deleted);
}

#[test]
fn lid_and_phone_addresses_share_one_chat() {
    let rig = Rig::new();
    let lid = "777000@lid";
    let by_lid = |id, alt| Incoming {
        id,
        chat: lid,
        sender: lid,
        sender_alt: alt,
        from_me: false,
    };
    rig.receive(by_lid("M1", None), wa::Message::text("one"));
    assert_eq!(rig.store.list_chats(ChatFilter::All).unwrap().len(), 1);
    rig.receive(by_lid("M2", Some(ANA)), wa::Message::text("two"));
    rig.receive(by_lid("M3", None), wa::Message::text("three"));
    let chats = rig.store.list_chats(ChatFilter::All).unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].id.as_str(), ANA);
    assert_eq!(chats[0].unread_count, 3);
    assert!(rig.stored(ANA, "M1").is_some() && rig.stored(ANA, "M3").is_some());
}

#[test]
fn history_sync_ingests_conversations_and_keeps_early_flags() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.core.set_flags(
        &chat,
        ChatFlags {
            pinned: Some(true),
            ..ChatFlags::default()
        },
    );
    let entry = |id: &str, ts: u64, message: wa::Message| {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = MessageField::some(key);
        info.message = MessageField::some(message);
        info.message_timestamp = Some(ts);
        let mut entry = wa::HistorySyncMsg::default();
        entry.message = MessageField::some(info);
        entry
    };
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.name = Some("Ana Pérez".into());
    conversation.unread_count = Some(2);
    conversation.mute_end_time = Some(u64::MAX);
    conversation.messages = vec![
        entry("H3", 300, revoke("H2")),
        entry("H2", 200, wa::Message::text("second")),
        entry("H1", 100, wa::Message::text("first")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    ingest::history(&rig.core, &sync);

    let summary = rig.chat(ANA);
    assert_eq!(summary.title, "Ana Pérez");
    assert_eq!(summary.unread_count, 2);
    assert_eq!(summary.last_message_ts, 200);
    assert_eq!(summary.last_message_preview, "This message was deleted");
    assert_eq!(summary.muted_until, Some(MUTED_FOREVER));
    assert!(summary.pinned);
    assert!(rig.stored(ANA, "H2").unwrap().deleted);
    assert!(
        !rig.events()
            .iter()
            .any(|e| matches!(e, BackendEvent::Notify(_)))
    );
}

#[test]
fn group_ticks_turn_blue_only_when_everyone_read() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let member = |id: &str| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin: false,
        is_super_admin: false,
    };
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "G".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![member("me"), member(ANA), member(BOB)],
            admins_only: false,
        })
        .unwrap();
    let ids = [MessageId::new("M1")];
    assert!(
        rig.core
            .group_reads(&chat, &ids, &UserId::new(ANA))
            .0
            .is_empty()
    );
    assert_eq!(rig.core.group_reads(&chat, &ids, &UserId::new(BOB)).0, ids);
}

#[test]
fn paging_around_a_message() {
    let rig = Rig::new();
    for i in 0..450 {
        rig.receive(dm(&format!("M{i:03}")), wa::Message::text("x"));
    }
    rig.events();
    actions::load_around(&rig.core, ChatId::new(ANA), MessageId::new("M100"), 11);
    let Some(BackendEvent::MessagesAroundLoaded { messages, .. }) = rig.events().pop() else {
        panic!("no page");
    };
    let ids: Vec<_> = messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids.first(), Some(&"M095"));
    assert_eq!(ids.last(), Some(&"M105"));
    assert_eq!(ids.len(), 11);

    actions::load_messages(&rig.core, ChatId::new(ANA), None, 20);
    assert!(matches!(
        rig.events().pop(),
        Some(BackendEvent::MessagesLoaded { messages, has_more: true, .. }) if messages.len() == 20
    ));
}

#[tokio::test]
async fn sending_while_offline_fails_visibly_and_can_be_deleted() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::text(&rig.core, &chat, "hello".into(), None).unwrap();
    let id = delivery.id.clone();
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Pending
    );
    outgoing::deliver(rig.core.clone(), None, delivery).await;
    assert_eq!(
        rig.stored(ANA, id.as_str()).unwrap().receipt,
        ReceiptState::Failed
    );
    assert_eq!(rig.chat(ANA).last_receipt, Some(ReceiptState::Failed));
    actions::delete_message(rig.core.clone(), None, chat, id.clone(), true).await;
    assert!(rig.stored(ANA, id.as_str()).is_none());
}

#[tokio::test]
async fn worker_hydrates_offline_then_shuts_down() {
    let store = Arc::new(MemStore::default());
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-test-media"),
    };
    let settings = AppSettings {
        notification_preview: false,
        ..AppSettings::default()
    };
    assert!(app.send(UiCommand::UpdateSettings(settings.clone())));
    assert!(app.send(UiCommand::Shutdown));
    run_worker(config, store.clone(), worker).await;

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        events,
        [
            BackendEvent::SettingsLoaded(AppSettings::default()),
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::All,
                chats: Vec::new()
            },
            BackendEvent::SettingsLoaded(settings.clone()),
        ]
    );
    assert_eq!(store.load_settings().unwrap(), settings);
}

#[test]
fn set_avatar_persists_on_chat_and_contact() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let mut summary = rig.core.blank_chat(&chat);
    summary.title = "Ana".into();
    summary.initials = "A".into();
    rig.core.store.upsert_chat(&summary).unwrap();
    let _ = rig.events();

    let path = rig.core.avatar_path(&chat, "pic-1");
    rig.core.set_avatar(&chat, Some(path.clone()));
    assert_eq!(rig.chat(ANA).avatar_path, Some(path.clone()));
    assert_eq!(
        rig.core.contact(ANA).and_then(|c| c.avatar_path),
        Some(path.clone())
    );
    let events = rig.events();
    assert!(events
        .iter()
        .any(|e| matches!(e, BackendEvent::ChatUpserted(c) if c.avatar_path == Some(path.clone()))));
    assert!(events
        .iter()
        .any(|e| matches!(e, BackendEvent::ContactInfoLoaded(c) if c.avatar_path == Some(path.clone()))));

    assert_ne!(rig.core.avatar_path(&chat, "pic-2"), path);

    rig.core.set_avatar(&chat, None);
    assert_eq!(rig.chat(ANA).avatar_path, None);
    assert_eq!(rig.core.contact(ANA).and_then(|c| c.avatar_path), None);
}
