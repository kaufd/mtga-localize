use engine::hold::{Command, Hold, Input, PAUSE, Ticket};
use engine::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

// Two copies of grpId 100 sit at the first and fourth places of the hand.
const HAND: [(u64, u64); 7] = [
    (17, 100),
    (11, 200),
    (12, 300),
    (13, 100),
    (14, 400),
    (15, 500),
    (16, 600),
];

fn state(kind: &str, hand: &[(u64, u64)]) -> Value {
    let objects: Vec<_> = hand
        .iter()
        .map(|&(id, grp_id)| {
            json!({"instanceId": id, "grpId": grp_id, "zoneId": 31, "type": "GameObjectType_Card"})
        })
        .collect();
    let ids: Vec<_> = hand.iter().map(|&(id, _)| id).collect();
    json!({
        "type": kind,
        "gameInfo": {"stage": "GameStage_Start"},
        "zones": [
            {"zoneId": 31, "type": "ZoneType_Hand", "ownerSeatId": 1, "objectInstanceIds": ids},
            {"zoneId": 35, "type": "ZoneType_Hand", "ownerSeatId": 2, "objectInstanceIds": []}
        ],
        "gameObjects": objects
    })
}

fn keep() -> Value {
    json!({"type": "GREMessageType_MulliganReq", "systemSeatIds": [1]})
}

fn group(context: &str) -> Value {
    json!({
        "type": "GREMessageType_GroupReq",
        "systemSeatIds": [1],
        "groupReq": {"context": context, "instanceIds": [17, 11]}
    })
}

// One log record: the game state message followed by the request, as Arena writes them.
fn record(state: Value, request: Value) -> Vec<Event> {
    let record = json!({"greToClientEvent": {"greToClientMessages": [
        {"type": "GREMessageType_GameStateMessage", "systemSeatIds": [1], "gameStateMessage": state},
        request
    ]}});
    Decoder::default().push(format!("{record}\n").as_bytes())
}

fn hold(focus: bool) -> Hold {
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(focus));
    hold.update(Input::Option(true));
    hold
}

fn feed(hold: &mut Hold, events: Vec<Event>) -> Vec<Command> {
    events.into_iter().flat_map(|e| hold.event(e)).collect()
}

fn keeping() -> Hold {
    let mut hold = hold(true);
    feed(
        &mut hold,
        record(state("GameStateType_Full", &HAND), keep()),
    );
    hold
}

fn lookup(commands: Vec<Command>) -> Ticket {
    match commands.as_slice() {
        [Command::Lookup(ticket)] => ticket.clone(),
        other => panic!("expected one lookup, got {other:?}"),
    }
}

fn shown(hold: &mut Hold, instance_id: u64, at: Instant) {
    let ticket = lookup(hold.cell(Some(instance_id), at));
    assert_eq!(ticket.card.instance_id, instance_id);
    answer(hold, ticket);
}

fn answer(hold: &mut Hold, ticket: Ticket) {
    let text = Text {
        name: "Synthetic".into(),
        cost: String::new(),
        type_line: String::new(),
        rules: String::new(),
        characteristics: String::new(),
        lang: Lang::Ru,
        source: "ai".into(),
        flavor: None,
        faces: Vec::new(),
    };
    let reply = hold.update(Input::Reply {
        ticket,
        text: Some(text),
    });
    assert!(matches!(reply.as_slice(), [Command::Show(_)]));
}

fn grp_ids(hold: &Hold) -> Option<(Fan, Vec<u64>)> {
    hold.fan()
        .map(|(fan, cards)| (fan, cards.iter().map(|c| c.grp_id).collect()))
}

#[test]
fn requests_follow_the_state_of_their_record() {
    let events = record(state("GameStateType_Full", &HAND), keep());
    assert!(matches!(events[0], Event::Full(..)));
    assert_eq!(events[1], Event::Mulligan(Fan::Keep));
    let events = record(
        state("GameStateType_Diff", &HAND),
        group("GroupingContext_LondonMulligan"),
    );
    assert_eq!(events[1..], [Event::Mulligan(Fan::Return)]);
}

#[test]
fn duplicate_cards_keep_the_zone_order() {
    let mut hold = keeping();
    let (fan, cards) = hold.fan().unwrap();
    assert_eq!(fan, Fan::Keep);
    let ids: Vec<_> = cards.iter().map(|c| (c.instance_id, c.grp_id)).collect();
    assert_eq!(ids, HAND);
    // Each copy is its own instance under the cursor.
    shown(&mut hold, 17, Instant::now());
    let ticket = lookup(hold.cell(Some(13), Instant::now()));
    assert_eq!((ticket.card.instance_id, ticket.card.grp_id), (13, 100));
}

#[test]
fn return_screen_uses_the_same_hand() {
    let mut hold = keeping();
    hold.update(Input::Click(false));
    feed(
        &mut hold,
        record(
            state("GameStateType_Diff", &HAND),
            group("GroupingContext_LondonMulligan"),
        ),
    );
    assert_eq!(hold.fan().unwrap().0, Fan::Return);
}

#[test]
fn click_hides_until_the_next_request() {
    let mut hold = keeping();
    let t = Instant::now();
    shown(&mut hold, 11, t);
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    // The cursor stays over the same card.
    assert_eq!(hold.cell(Some(11), t + Duration::from_millis(12)), vec![]);
    assert_eq!(hold.update(Input::Tick(t + PAUSE * 2)), vec![]);
    assert_eq!(hold.fan(), None);
    // A click outside the mulligan changes nothing.
    assert_eq!(hold.update(Input::Click(false)), vec![]);
}

#[test]
fn new_hand_after_mulligan() {
    let mut hold = keeping();
    hold.update(Input::Click(false));
    let next: Vec<_> = (21..28).map(|id| (id, id * 10)).collect();
    feed(
        &mut hold,
        record(state("GameStateType_Diff", &next), keep()),
    );
    assert_eq!(
        grp_ids(&hold),
        Some((Fan::Keep, vec![210, 220, 230, 240, 250, 260, 270]))
    );
}

#[test]
fn request_while_arena_is_in_the_background() {
    let mut hold = hold(false);
    feed(
        &mut hold,
        record(state("GameStateType_Full", &HAND), keep()),
    );
    assert_eq!(hold.cell(Some(11), Instant::now()), vec![]);
    hold.update(Input::Focus(true));
    shown(&mut hold, 11, Instant::now());
}

#[test]
fn empty_log_hover_keeps_the_card_under_the_cursor() {
    let mut hold = keeping();
    let t = Instant::now();
    shown(&mut hold, 11, t);
    assert_eq!(hold.event_at(Event::Hover(None), t), vec![]);
    // The next poll reports the same card before the pause ends.
    assert_eq!(hold.cell(Some(11), t + Duration::from_millis(12)), vec![]);
    assert_eq!(hold.update(Input::Tick(t + PAUSE * 2)), vec![]);
}

#[test]
fn game_start_closes_the_screen() {
    let mut hold = keeping();
    shown(&mut hold, 11, Instant::now());
    let play =
        Event::Diff(json!({"type": "GameStateType_Diff", "gameInfo": {"stage": "GameStage_Play"}}));
    assert_eq!(hold.event(play), vec![Command::Hide]);
    assert_eq!(hold.fan(), None);
}

#[test]
fn match_end_reset_new_match_and_pack_close_the_screen() {
    for event in [
        Event::End,
        Event::Reset,
        Event::Pack(vec![100]),
        Event::Full(state("GameStateType_Full", &HAND), Some(1)),
    ] {
        let mut hold = keeping();
        hold.event(event.clone());
        assert_eq!(hold.fan(), None, "{event:?}");
    }
}

#[test]
fn hand_of_six_has_no_fan() {
    let mut hold = hold(true);
    feed(
        &mut hold,
        record(state("GameStateType_Full", &HAND[..6]), keep()),
    );
    assert_eq!(hold.fan(), None);
    assert_eq!(hold.cell(Some(11), Instant::now()), vec![]);
}

#[test]
fn group_request_in_play_is_not_a_mulligan() {
    let events = record(
        state("GameStateType_Full", &HAND),
        group("GroupingContext_Scry"),
    );
    assert!(!events.iter().any(|e| matches!(e, Event::Mulligan(_))));
    let mut hold = hold(true);
    feed(&mut hold, events);
    assert_eq!(hold.fan(), None);
}

#[test]
fn view_battlefield_and_view_browser_fold_and_unfold_both_screens() {
    for request in [keep(), group("GroupingContext_LondonMulligan")] {
        let mut hold = hold(true);
        feed(
            &mut hold,
            record(state("GameStateType_Full", &HAND), request),
        );
        let fan = hold.fan().unwrap().0;
        let t = Instant::now();
        shown(&mut hold, 11, t);
        assert_eq!(hold.update(Input::Click(true)), vec![Command::Hide]);
        assert_eq!(hold.fan(), None);
        // Folded, the log names the hovered hand card, as in a match.
        let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
        assert_eq!(ticket.card.instance_id, 12);
        answer(&mut hold, ticket);
        // Unfolded, the card hovered in the folded view is gone at once and does not come back.
        assert_eq!(hold.update(Input::Click(true)), vec![Command::Hide]);
        assert_eq!(hold.fan().unwrap().0, fan);
        assert_eq!(
            hold.event(Event::Diff(state("GameStateType_Diff", &HAND))),
            vec![]
        );
        shown(&mut hold, 13, t);
    }
}

#[test]
fn unrecognised_press_on_the_folded_screen_drops_its_hover() {
    let mut hold = keeping();
    let t = Instant::now();
    hold.update(Input::Click(true));
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
    answer(&mut hold, ticket);
    // View Browser not recognised: a plain click. The fan may be back over the hand, so the card
    // hovered in the folded view goes at once and empty hovers bring nothing back.
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.fan(), None);
    assert_eq!(hold.event_at(Event::Hover(None), t), vec![]);
    assert_eq!(hold.update(Input::Tick(t + PAUSE * 2)), vec![]);
    // Hovers from the log still name the card, as in a match.
    let ticket = lookup(hold.event_at(Event::Hover(Some(13)), t + PAUSE * 2));
    assert_eq!(ticket.card.instance_id, 13);

    // The same with the pause after an empty hover already running: the held card goes too.
    let mut hold = keeping();
    hold.update(Input::Click(true));
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
    answer(&mut hold, ticket);
    assert_eq!(hold.event_at(Event::Hover(None), t), vec![]);
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.update(Input::Tick(t + PAUSE * 2)), vec![]);
}

#[test]
fn another_press_forgets_the_folded_screen() {
    let mut hold = keeping();
    hold.update(Input::Click(true));
    hold.update(Input::Click(false));
    assert_eq!(hold.update(Input::Click(true)), vec![]);
    assert_eq!(hold.fan(), None);
}

#[test]
fn log_hover_after_unrecognised_fold_shows_card_and_confirm_opens_fan() {
    let mut hold = keeping();
    let fan = hold.fan().unwrap().0;
    let t = Instant::now();
    shown(&mut hold, 11, t);
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.fan(), None);
    assert!(hold.mulligan());
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t + Duration::from_millis(12)));
    assert_eq!(ticket.card.instance_id, 12);
    answer(&mut hold, ticket);
    assert_eq!(hold.update(Input::Click(true)), vec![Command::Hide]);
    assert_eq!(hold.fan().unwrap().0, fan);
    assert_eq!(
        hold.event_at(Event::Hover(None), t + Duration::from_millis(24)),
        vec![]
    );
}

#[test]
fn log_hover_after_second_unrecognised_press_fills_folded() {
    let mut hold = keeping();
    let fan = hold.fan().unwrap().0;
    let t = Instant::now();
    hold.update(Input::Click(true));
    assert_eq!(hold.fan(), None);
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
    answer(&mut hold, ticket);
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.fan(), None);
    assert!(hold.mulligan());
    let ticket = lookup(hold.event_at(Event::Hover(Some(13)), t + PAUSE * 2));
    answer(&mut hold, ticket);
    assert_eq!(hold.update(Input::Click(true)), vec![Command::Hide]);
    assert_eq!(hold.fan().unwrap().0, fan);
}

#[test]
fn log_hover_closes_an_open_fan_but_cell_and_foreign_ids_do_not() {
    let mut st = state("GameStateType_Full", &HAND);
    st["zones"][1]["objectInstanceIds"] = json!([99]);
    st["gameObjects"].as_array_mut().unwrap().push(json!({
        "instanceId": 99,
        "grpId": 900,
        "zoneId": 35,
        "type": "GameObjectType_Card",
        "visibility": "Visibility_Public"
    }));
    let mut hold = hold(true);
    feed(&mut hold, record(st, keep()));
    let fan = hold.fan().unwrap().0;
    let t = Instant::now();
    shown(&mut hold, 11, t);
    assert_eq!(hold.fan().unwrap().0, fan);
    let ticket = lookup(hold.event_at(Event::Hover(Some(99)), t + Duration::from_millis(12)));
    assert_eq!(ticket.card.instance_id, 99);
    answer(&mut hold, ticket);
    assert_eq!(hold.fan().unwrap().0, fan);
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t + Duration::from_millis(24)));
    assert_eq!(ticket.card.instance_id, 12);
    answer(&mut hold, ticket);
    assert_eq!(hold.fan(), None);
    assert!(hold.mulligan());
    assert_eq!(hold.cell(Some(13), t + Duration::from_millis(36)), vec![]);
}

#[test]
fn toggle_in_the_unknown_view_does_not_open_the_fan() {
    let mut hold = keeping();
    let t = Instant::now();
    shown(&mut hold, 11, t);
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.fan(), None);
    assert_eq!(hold.update(Input::Click(true)), vec![]);
    assert_eq!(hold.fan(), None);
    assert!(hold.mulligan());
}

#[test]
fn diff_clears_doubtful_clicks_but_not_confirmed_folded() {
    let next = state("GameStateType_Diff", &HAND);
    // Right after the doubtful click.
    let mut hold = keeping();
    hold.update(Input::Click(false));
    assert!(hold.mulligan());
    hold.event(Event::Diff(next.clone()));
    assert!(!hold.mulligan());
    hold.update(Input::Click(true));
    assert_eq!(hold.fan(), None);
    // After a log hover filled the folded view.
    let mut hold = keeping();
    let t = Instant::now();
    hold.update(Input::Click(false));
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
    answer(&mut hold, ticket);
    assert!(hold.mulligan());
    hold.event(Event::Diff(next.clone()));
    assert!(!hold.mulligan());
    hold.update(Input::Click(true));
    assert_eq!(hold.fan(), None);
    // Confirmed folded survives Diff, and so does folded by a hover on an open fan.
    let mut hold = keeping();
    hold.update(Input::Click(true));
    hold.event(Event::Diff(next.clone()));
    assert!(hold.mulligan());
    hold.update(Input::Click(true));
    assert!(hold.fan().is_some());
    let mut hold = keeping();
    let ticket = lookup(hold.event_at(Event::Hover(Some(12)), t));
    answer(&mut hold, ticket);
    hold.event(Event::Diff(next));
    assert!(hold.mulligan());
    hold.update(Input::Click(true));
    assert!(hold.fan().is_some());
}

#[test]
fn changed_hand_game_start_and_match_end_keep_the_screen_closed() {
    let next: Vec<_> = (21..28).map(|id| (id, id * 10)).collect();
    let play =
        Event::Diff(json!({"type": "GameStateType_Diff", "gameInfo": {"stage": "GameStage_Play"}}));
    for event in [
        Event::Diff(state("GameStateType_Diff", &next)),
        play,
        Event::End,
    ] {
        let mut hold = keeping();
        hold.update(Input::Click(true));
        hold.event(event.clone());
        hold.update(Input::Click(true));
        assert_eq!(hold.fan(), None, "{event:?}");
    }
}
