use engine::*;
use serde_json::{Value, json};

fn zone(id: u64, kind: &str, owner: u64) -> Value {
    json!({"zoneId": id, "type": format!("ZoneType_{kind}"), "ownerSeatId": owner})
}

fn object(id: u64, grp: u64, zone: u64, kind: &str, visibility: &str) -> Value {
    json!({
        "instanceId": id,
        "grpId": grp,
        "zoneId": zone,
        "type": format!("GameObjectType_{kind}"),
        "visibility": format!("Visibility_{visibility}")
    })
}

fn game(zones: Value, objects: Value) -> Game {
    let mut game = Game::default();
    game.apply(Event::Full(
        json!({"zones": zones, "gameObjects": objects}),
        Some(1),
    ));
    game
}

fn card(instance_id: u64, grp_id: u64) -> Option<CardRef> {
    Some(CardRef {
        instance_id,
        grp_id,
    })
}

#[test]
fn public_card_in_exile_and_command() {
    let game = game(
        json!([zone(1, "Exile", 1), zone(2, "Command", 1),]),
        json!([
            object(10, 100, 1, "Card", "Public"),
            object(11, 200, 2, "Card", "Public"),
        ]),
    );
    assert_eq!(game.card(10), card(10, 100));
    assert_eq!(game.card(11), card(11, 200));
}

#[test]
fn private_own_hand_is_shown() {
    let game = game(
        json!([zone(1, "Hand", 1)]),
        json!([object(10, 100, 1, "Card", "Private")]),
    );
    assert_eq!(game.card(10), card(10, 100));
}

#[test]
fn public_revealed_card_in_any_zone() {
    for zone_type in ["Hand", "Exile", "Command", "Deck", "Graveyard"] {
        let game = game(
            json!([zone(1, zone_type, 2)]),
            json!([object(10, 100, 1, "RevealedCard", "Public")]),
        );
        assert_eq!(game.card(10), card(10, 100), "{zone_type}");
    }
}

#[test]
fn opponent_public_hand_card_is_shown() {
    let game = game(
        json!([zone(1, "Hand", 2)]),
        json!([object(10, 100, 1, "Card", "Public")]),
    );
    assert_eq!(game.card(10), card(10, 100));
}

#[test]
fn private_opponent_hand_card_is_hidden() {
    let game = game(
        json!([zone(1, "Hand", 2)]),
        json!([object(10, 100, 1, "Card", "Private")]),
    );
    assert_eq!(game.card(10), None);
}

#[test]
fn private_deck_card_is_hidden() {
    let game = game(
        json!([zone(1, "Deck", 1)]),
        json!([object(10, 100, 1, "Card", "Private")]),
    );
    assert_eq!(game.card(10), None);
}

#[test]
fn ability_uses_source_grp_id() {
    for zone_type in ["Stack", "Pending"] {
        let game = game(
            json!([zone(1, zone_type, 1)]),
            json!([{
                "instanceId": 10,
                "grpId": 999,
                "objectSourceGrpId": 100,
                "zoneId": 1,
                "type": "GameObjectType_Ability",
                "visibility": "Visibility_Public"
            }]),
        );
        assert_eq!(game.card(10), card(10, 100), "{zone_type}");
    }
}

#[test]
fn ability_without_source_is_hidden() {
    let game = game(
        json!([zone(1, "Stack", 1)]),
        json!([
            {
                "instanceId": 10,
                "grpId": 999,
                "zoneId": 1,
                "type": "GameObjectType_Ability",
                "visibility": "Visibility_Public"
            },
            {
                "instanceId": 11,
                "grpId": 999,
                "objectSourceGrpId": 0,
                "zoneId": 1,
                "type": "GameObjectType_Ability",
                "visibility": "Visibility_Public"
            },
        ]),
    );
    assert_eq!(game.card(10), None);
    assert_eq!(game.card(11), None);
}

#[test]
fn public_token_is_shown_in_the_same_zones_as_public_card() {
    for zone_type in [
        "Hand",
        "Battlefield",
        "Graveyard",
        "Stack",
        "Exile",
        "Command",
    ] {
        let game = game(
            json!([zone(1, zone_type, 2)]),
            json!([object(10, 100, 1, "Token", "Public")]),
        );
        assert_eq!(game.card(10), card(10, 100), "{zone_type}");
    }
}

#[test]
fn private_token_is_hidden() {
    for (zone_type, owner) in [("Hand", 1), ("Battlefield", 1), ("Deck", 1)] {
        let game = game(
            json!([zone(1, zone_type, owner)]),
            json!([object(10, 100, 1, "Token", "Private")]),
        );
        assert_eq!(game.card(10), None, "{zone_type}");
    }
}

#[test]
fn zero_grp_id_is_hidden() {
    let game = game(
        json!([zone(1, "Battlefield", 1), zone(2, "Exile", 1),]),
        json!([
            object(10, 0, 1, "Card", "Public"),
            object(11, 0, 2, "RevealedCard", "Public"),
            object(12, 0, 1, "Token", "Public"),
        ]),
    );
    assert_eq!(game.card(10), None);
    assert_eq!(game.card(11), None);
    assert_eq!(game.card(12), None);
}

#[test]
fn casting_card_on_the_stack_lasts_until_the_next_state() {
    let mut game = game(
        json!([zone(1, "Stack", 0), zone(2, "Battlefield", 0)]),
        json!([
            object(10, 100, 1, "Card", "Public"),
            object(11, 200, 2, "Card", "Public"),
        ]),
    );
    // Not on the stack: no cost choice to show.
    game.apply(Event::Casting(11));
    assert_eq!(game.casting(), None);
    // The casting card is not a hover: Hold shows it only when nothing else is.
    assert_eq!(game.apply(Event::Casting(10)).card, None);
    assert_eq!(game.casting(), card(10, 100));
    assert_eq!(game.apply(Event::Hover(Some(11))).card, card(11, 200));
    game.apply(Event::Diff(json!({})));
    assert_eq!(game.casting(), None);
}

#[test]
fn cost_choice_is_read_after_the_state_of_the_same_record() {
    let record = json!({"greToClientEvent": {"greToClientMessages": [
        {"type": "GREMessageType_GameStateMessage", "gameStateMessage": {"type": "GameStateType_Diff"}},
        {"type": "GREMessageType_CastingTimeOptionsReq", "castingTimeOptionsReq": {
            "castingTimeOptionReq": [{"affectedId": 10}, {"affectedId": 10}]}},
    ]}});
    let events = Decoder::default().push(format!("{record}\n").as_bytes());
    assert!(matches!(events[..], [Event::Diff(_), Event::Casting(10)]));
}

#[test]
fn choices_are_cards_with_several_actions() {
    let record = json!({"greToClientEvent": {"greToClientMessages": [
        {"type": "GREMessageType_GameStateMessage", "gameStateMessage": {"type": "GameStateType_Diff"}},
        {"type": "GREMessageType_ActionsAvailableReq", "actionsAvailableReq": {"actions": [
            {"actionType": "ActionType_Activate", "instanceId": 10, "abilityGrpId": 1},
            {"actionType": "ActionType_Activate", "instanceId": 10, "abilityGrpId": 2},
            {"actionType": "ActionType_Cast", "instanceId": 11},
            {"actionType": "ActionType_Pass"},
            {"actionType": "ActionType_FloatMana"}]}},
    ]}});
    let events = Decoder::default().push(format!("{record}\n").as_bytes());
    assert_eq!(events[1..], [Event::Choices(vec![10])]);
}
