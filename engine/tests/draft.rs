use engine::hold::{Command, Hold, Input, PAUSE, Ticket};
use engine::*;
use serde_json::json;
use std::time::{Duration, Instant};

const DRAFT_LOG: &[u8] = br#"<== BotDraftDraftStatus(00000000-0000-0000-0000-000000000001)
{"CurrentModule":"BotDraft","Payload":"{\"Result\":\"Success\",\"DraftStatus\":\"PickNext\",\"PackNumber\":0,\"PickNumber\":0,\"DraftPack\":[\"300\",\"100\",\"200\"]}"}
[UnityCrossThreadLogger]Client.SceneChange {"fromSceneName":"EventLanding","toSceneName":"Draft","initiator":"System","context":"BotDraft"}
[UnityCrossThreadLogger]==> BotDraftDraftPick {"id":"1","CurrentModule":"BotDraft"}
[UnityCrossThreadLogger]Client.SceneChange {"fromSceneName":"Draft","toSceneName":"Home","initiator":"System","context":"Home"}
<== BotDraftDraftPick(00000000-0000-0000-0000-000000000002)
{"CurrentModule":"BotDraft","Payload":"{\"Result\":\"Success\",\"DraftStatus\":\"Completed\",\"DraftPack\":[]}"}
[Accounts - Login] Logged in successfully. Display Name: Synthetic#12345
{ "transactionId": "t", "requestId": 1, "authenticateResponse": { "clientId": "SYNTHETICACCOUNT0000000001", "sessionId": "s", "screenName": "Synthetic" } }
"#;

#[test]
fn decodes_draft_scene_and_account_lines() {
    let events = Decoder::default().push(DRAFT_LOG);
    assert_eq!(
        events,
        vec![
            Event::Pack(vec![300, 100, 200]),
            Event::Pack(vec![]),
            Event::Pack(vec![]),
            Event::Pack(vec![]),
            Event::Login("Synthetic".into()),
            Event::Account("SYNTHETICACCOUNT0000000001".into(), "Synthetic".into()),
        ]
    );
}

#[test]
fn login_finds_an_account_seen_earlier() {
    let mut accounts = Accounts::default();
    accounts.apply(&Event::Account("A".into(), "One".into()));
    accounts.apply(&Event::Account("B".into(), "Two".into()));
    accounts.apply(&Event::Login("One".into()));
    assert_eq!(accounts.current.as_deref(), Some("A"));
    accounts.apply(&Event::Login("Three".into()));
    assert_eq!(accounts.current, None);
}

#[test]
fn reread_log_keeps_login_before_a_match() {
    let path = std::env::temp_dir().join(format!("mtga-draft-{}.log", std::process::id()));
    std::fs::write(
        &path,
        b"[Accounts - Login] Logged in successfully. Display Name: Synthetic#1\n\
          {\"greToClientEvent\":{\"greToClientMessages\":[{\"gameStateMessage\":{\"type\":\"GameStateType_Full\"}}]}}\n",
    )
    .unwrap();
    let events = Tail::new(&path).poll().unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        events[..2],
        [Event::Reset, Event::Login("Synthetic".into())]
    );
    assert!(matches!(events[2], Event::Full(..)));
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn drafting(pack: &[u64]) -> Hold {
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    hold.event(Event::Pack(pack.to_vec()));
    hold
}

fn lookup(commands: Vec<Command>) -> Ticket {
    match commands.as_slice() {
        [Command::Lookup(ticket)] => ticket.clone(),
        other => panic!("expected one lookup, got {other:?}"),
    }
}

fn show(hold: &mut Hold, ticket: Ticket) {
    let text = Text {
        name: "Synthetic Card".into(),
        cost: String::new(),
        type_line: "Creature".into(),
        rules: String::new(),
        characteristics: String::new(),
        lang: Lang::Ru,
        source: "ai".into(),
        flavor: None,
        faces: Vec::new(),
    };
    let shown = hold.update(Input::Reply {
        ticket,
        text: Some(text),
    });
    assert!(matches!(shown.as_slice(), [Command::Show(_)]));
}

#[test]
fn pack_card_under_cursor_switches_like_a_hover() {
    let t = Instant::now();
    let mut hold = drafting(&[10, 20, 30]);
    let first = lookup(hold.cell(Some(0), t));
    assert_eq!((first.card.instance_id, first.card.grp_id), (0, 10));
    show(&mut hold, first);
    assert!(hold.cell(Some(0), t + ms(5)).is_empty());

    // A gap between cards keeps the card for the pause; the next card replaces it without hiding.
    assert!(hold.cell(None, t + ms(10)).is_empty());
    assert!(hold.update(Input::Tick(t + ms(100))).is_empty());
    let second = lookup(hold.cell(Some(1), t + ms(100)));
    assert_eq!(second.card.grp_id, 20);
    show(&mut hold, second);

    assert!(hold.cell(None, t + ms(200)).is_empty());
    assert_eq!(
        hold.update(Input::Tick(t + ms(200) + PAUSE)),
        vec![Command::Hide]
    );
    // Past the last card the overlay reports no cell, and an index outside the pack shows nothing.
    assert!(hold.cell(Some(3), t + ms(400)).is_empty());
}

#[test]
fn new_pack_while_option_is_held_hides_the_old_card() {
    let t = Instant::now();
    let mut hold = drafting(&[10, 20, 30]);
    let old = lookup(hold.cell(Some(0), t));
    show(&mut hold, old.clone());
    assert_eq!(hold.event(Event::Pack(vec![40, 50])), vec![Command::Hide]);
    // The cursor stays on the first cell, which now holds another card.
    let new = lookup(hold.cell(Some(0), t + ms(20)));
    assert_eq!(new.card.grp_id, 40);
    assert_ne!(new.session, old.session);
    // A late reply for the old pack is dropped.
    assert!(
        hold.update(Input::Reply {
            ticket: old,
            text: None
        })
        .is_empty()
    );
    // Leaving the draft scene ends the pack.
    assert!(hold.event(Event::Pack(vec![])).is_empty());
    assert!(hold.pack().is_empty());
}

#[test]
fn pick_request_hides_the_pack_until_its_answer() {
    let t = Instant::now();
    let mut hold = drafting(&[10, 20, 30]);
    let first = lookup(hold.cell(Some(0), t));
    show(&mut hold, first);
    let request = Decoder::default()
        .push(b"[UnityCrossThreadLogger]==> BotDraftDraftPick {\"id\":\"1\",\"CurrentModule\":\"BotDraft\"}\n");
    assert_eq!(request, vec![Event::Pack(vec![])]);
    let event = request.into_iter().next().unwrap();
    assert_eq!(hold.event_at(event, t + ms(10)), vec![Command::Hide]);
    assert!(hold.pack().is_empty());
    // While no pack is open the cursor and its pause show nothing.
    assert!(hold.cell(Some(0), t + ms(20)).is_empty());
    assert!(hold.update(Input::Tick(t + ms(20) + PAUSE)).is_empty());

    let reply = Decoder::default().push(
        b"<== BotDraftDraftPick(00000000-0000-0000-0000-000000000003)\n\
          {\"CurrentModule\":\"BotDraft\",\"Payload\":\"{\\\"Result\\\":\\\"Success\\\",\\\"DraftStatus\\\":\\\"PickNext\\\",\\\"DraftPack\\\":[\\\"40\\\",\\\"50\\\"]}\"}\n",
    );
    assert_eq!(reply, vec![Event::Pack(vec![40, 50])]);
    let event = reply.into_iter().next().unwrap();
    hold.event_at(event, t + ms(30));
    let next = lookup(hold.cell(Some(0), t + ms(30)));
    assert_eq!(next.card.grp_id, 40);
    show(&mut hold, next);
}

#[test]
fn match_after_draft_uses_the_log_hover() {
    let t = Instant::now();
    let mut hold = drafting(&[10, 20]);
    let drafted = lookup(hold.cell(Some(1), t));
    show(&mut hold, drafted);
    let full = json!({
        "zones": [{"zoneId": 2, "type": "ZoneType_Battlefield"}],
        "gameObjects": [{"instanceId": 1, "grpId": 100, "zoneId": 2,
            "type": "GameObjectType_Card", "visibility": "Visibility_Public"}]
    });
    assert_eq!(hold.event(Event::Full(full, Some(1))), vec![Command::Hide]);
    assert!(hold.pack().is_empty());
    assert!(hold.cell(Some(0), t + ms(10)).is_empty());
    let card = lookup(hold.event(Event::Hover(Some(1))));
    assert_eq!((card.card.instance_id, card.card.grp_id), (1, 100));
}
