use engine::*;
#[test]
fn split_record() {
    let data = include_bytes!("../../fixtures/events.log");
    for i in 0..=data.len() {
        let mut d = Decoder::default();
        let mut events = d.push(&data[..i]);
        events.extend(d.push(&data[i..]));
        assert_eq!(events, vec![Event::Hover(Some(279))]);
    }
}
#[test]
fn direction_and_damage() {
    let events = Decoder::default().push(
        br#"{"greToClientEvent":{"greToClientMessages":[{"uiMessage":{"onHover":{"objectId":5}}}]}}
{"payload":{"type":"ClientMessageType_UIMessage","uiMessage":{"onHover":{}}}}
{"gameStateMessage":bad}
"#,
    );
    assert_eq!(events, vec![Event::Hover(None), Event::Reset]);
}
