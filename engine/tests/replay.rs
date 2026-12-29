use engine::*;
use serde_json::json;
use std::{fs, io::Write};
const MATCH: &[u8] = include_bytes!("../../fixtures/match.log");
#[test]
fn match_history() {
    let mut game = Game::default();
    let ids: Vec<_> = Decoder::default()
        .push(MATCH)
        .into_iter()
        .map(|event| {
            game.apply(event).card.map(|card| {
                assert_eq!(card.grp_id, 98588);
                card.instance_id
            })
        })
        .skip(1)
        .collect();
    assert_eq!(ids, [Some(162), None, Some(279), None, Some(279)]);
    let partial = game.apply(Event::Diff(
        json!({"gameObjects":[{"instanceId":279,"ownerSeatId":2}]}),
    ));
    assert_eq!(partial.card.unwrap().grp_id, 98588);
    assert!(!game.apply(Event::End).active);
    assert!(game.apply(Event::Hover(Some(279))).card.is_none());
}
#[test]
fn hidden() {
    let mut game = Game::default();
    game.apply(Event::Full(json!({"zones":[{"zoneId":1,"type":"ZoneType_Stack"}],
 "gameObjects":[{"instanceId":1,"grpId":10,"zoneId":1,"type":"GameObjectType_TriggerHolder","visibility":"Visibility_Public"}]}),Some(1)));
    assert!(game.apply(Event::Hover(Some(1))).card.is_none());
    assert!(game.apply(Event::Hover(Some(777))).card.is_none());
    game.apply(Event::Full(json!({"zones":[{"zoneId":1,"type":"ZoneType_Stack"}],
 "gameObjects":[{"instanceId":1,"grpId":10,"zoneId":1,"type":"GameObjectType_Token","visibility":"Visibility_Public"}]}),Some(1)));
    assert_eq!(game.apply(Event::Hover(Some(1))).card.unwrap().grp_id, 10);
}
#[test]
fn restart_and_rotation() {
    let path = std::env::temp_dir().join(format!("mtga-{}.log", std::process::id()));
    fs::write(&path, MATCH).unwrap();
    let mut tail = Tail::new(&path);
    let mut game = Game::default();
    let mut poll = || {
        tail.poll()
            .unwrap()
            .into_iter()
            .map(|event| game.apply(event))
            .last()
            .unwrap()
    };
    assert!(poll().card.is_none());
    let hover = include_bytes!("../../fixtures/events.log");
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(hover)
        .unwrap();
    assert_eq!(poll().card.unwrap().grp_id, 98588);
    let other = path.with_extension("new");
    fs::copy(&path, &other).unwrap();
    fs::rename(other, &path).unwrap();
    assert!(poll().card.is_none());
    fs::write(&path, hover).unwrap();
    assert!(!poll().active);
    fs::remove_file(path).unwrap();
    let state = json!({"zones":[{"zoneId":2,"type":"ZoneType_Battlefield"}],"gameObjects":[{"instanceId":282,"grpId":75528,"zoneId":2,"type":"GameObjectType_Card","visibility":"Visibility_Public"}]});
    assert!(!game.apply(Event::Diff(state.clone())).active);
    game.apply(Event::Full(state, Some(2)));
    assert_eq!(
        game.apply(Event::Hover(Some(282))).card.unwrap().grp_id,
        75528
    );
}
#[test]
fn mulligan_request_already_in_the_log_opens_no_fan() {
    let path = std::env::temp_dir().join(format!("mtga-mulligan-{}.log", std::process::id()));
    let hand: Vec<_> = (11..18).collect();
    let objects: Vec<_> = hand
        .iter()
        .map(|id| json!({"instanceId": id, "grpId": id * 10, "zoneId": 31, "type": "GameObjectType_Card"}))
        .collect();
    let state = json!({
        "type": "GameStateType_Full",
        "gameInfo": {"stage": "GameStage_Start"},
        "zones": [{"zoneId": 31, "type": "ZoneType_Hand", "ownerSeatId": 1, "objectInstanceIds": hand}],
        "gameObjects": objects
    });
    let record = json!({"greToClientEvent": {"greToClientMessages": [
        {"type": "GREMessageType_GameStateMessage", "systemSeatIds": [1], "gameStateMessage": state},
        {"type": "GREMessageType_MulliganReq", "systemSeatIds": [1]}
    ]}});
    let line = format!("{record}\n");
    fs::write(&path, &line).unwrap();
    let mut tail = Tail::new(&path);
    let mut game = Game::default();
    let mut poll = |tail: &mut Tail| {
        for event in tail.poll().unwrap() {
            game.apply(event);
        }
        game.fan().map(|(fan, _)| fan)
    };
    // At start the request is history: the match is known, the fan is not.
    assert_eq!(poll(&mut tail), None);
    // A fresh request written afterwards opens it.
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    assert_eq!(poll(&mut tail), Some(Fan::Keep));
    // Rereading a rotated file treats the requests in it as history again.
    let other = path.with_extension("new");
    fs::copy(&path, &other).unwrap();
    fs::rename(other, &path).unwrap();
    assert_eq!(poll(&mut tail), None);
    fs::remove_file(path).unwrap();
}
