use crate::whatsapp::test_support::*;

#[test]
fn live_messages_in_same_second_keep_arrival_order() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    rig.receive_at(dm("t-b"), base, wa::Message::text("first"));
    rig.receive_at(dm("t-a"), base, wa::Message::text("second"));
    rig.receive_at(dm("t-c"), base, wa::Message::text("third"));
    let page = rig
        .store
        .list_messages(&ChatId::new(ANA), None, 10)
        .unwrap();
    assert_eq!(
        page.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["t-b", "t-a", "t-c"]
    );
    let seqs: Vec<i64> = page.iter().map(|m| m.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn saved_messages_carry_real_seq_and_same_second_sent_message_goes_last() {
    let rig = Rig::new();
    let base = 1_700_000_000i64;
    rig.receive_at(dm("in-1"), base, wa::Message::text("one"));
    rig.receive_at(dm("in-2"), base, wa::Message::text("two"));
    let _ = rig.events();
    rig.receive_at(
        Incoming {
            id: "out-1",
            chat: ANA,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        base,
        wa::Message::text("mine"),
    );
    let stored = rig.stored(ANA, "out-1").unwrap();
    assert_eq!(stored.seq, 3);
    let upserted = rig
        .events()
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::MessageUpserted(message) if message.id.as_str() == "out-1" => {
                Some(message)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(upserted.seq, 3);
    let page = rig
        .store
        .list_messages(&ChatId::new(ANA), None, 10)
        .unwrap();
    assert_eq!(
        page.iter().map(|m| (m.id.as_str(), m.seq)).collect::<Vec<_>>(),
        vec![("in-1", 1), ("in-2", 2), ("out-1", 3)]
    );
}
