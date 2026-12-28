use engine::hold::{Command, Hold, Input};
use engine::*;
use serde_json::json;

fn card(instance_id: u64, grp_id: u64) -> CardRef {
    CardRef {
        instance_id,
        grp_id,
    }
}

fn snapshot(session: u64, card: Option<CardRef>) -> Snapshot {
    Snapshot {
        session,
        active: true,
        card,
    }
}

fn text(lang: Lang) -> Text {
    Text {
        name: "Synthetic Card".into(),
        cost: "{2}{U}".into(),
        type_line: "Creature — Wizard".into(),
        rules: "Synthetic rules.".into(),
        characteristics: "2/3".into(),
        lang,
        source: "official".into(),
        flavor: None,
    }
}

fn lookup_ticket(commands: Vec<Command>) -> engine::hold::Ticket {
    match commands.as_slice() {
        [Command::Lookup(ticket)] => ticket.clone(),
        other => panic!("expected one lookup, got {other:?}"),
    }
}

#[test]
fn both_orders() {
    let card = card(1, 100);
    let body = text(Lang::Ru);

    for hover_first in [true, false] {
        let mut hold = Hold::new(Lang::Ru);
        assert!(hold.update(Input::Focus(true)).is_empty());

        let mut commands = Vec::new();
        if hover_first {
            commands.extend(hold.update(Input::Snapshot(snapshot(7, Some(card.clone())))));
            commands.extend(hold.update(Input::Option(true)));
        } else {
            commands.extend(hold.update(Input::Option(true)));
            commands.extend(hold.update(Input::Snapshot(snapshot(7, Some(card.clone())))));
        }
        let ticket = lookup_ticket(commands);
        assert_eq!(ticket.session, 7);
        assert_eq!(ticket.card, card);
        assert_eq!(ticket.lang, Lang::Ru);

        let commands = hold.update(Input::Reply {
            ticket,
            text: Some(body.clone()),
        });
        assert_eq!(commands, vec![Command::Show(body.clone())]);

        let release = hold.update(Input::Option(false));
        assert_eq!(release, vec![Command::Hide]);
    }
}

#[test]
fn stale_reply() {
    let a = card(1, 100);
    let b = card(2, 200);

    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    let ticket_a = lookup_ticket(hold.update(Input::Snapshot(snapshot(1, Some(a.clone())))));
    assert_eq!(
        hold.update(Input::Reply {
            ticket: ticket_a.clone(),
            text: Some(text(Lang::Ru)),
        }),
        vec![Command::Show(text(Lang::Ru))]
    );

    let switch = hold.update(Input::Snapshot(snapshot(1, Some(b.clone()))));
    assert_eq!(switch.first(), Some(&Command::Hide));
    assert!(matches!(switch.get(1), Some(Command::Lookup(_))));

    let ticket_a_again = lookup_ticket(hold.update(Input::Snapshot(snapshot(1, Some(a.clone())))));
    let late = hold.update(Input::Reply {
        ticket: ticket_a.clone(),
        text: Some(text(Lang::Ru)),
    });
    assert!(late.is_empty());
    assert_ne!(ticket_a.generation, ticket_a_again.generation);

    hold.update(Input::Reply {
        ticket: ticket_a_again.clone(),
        text: Some(text(Lang::Ru)),
    });
    let lang_switch = hold.update(Input::Lang(Lang::En));
    assert_eq!(lang_switch.first(), Some(&Command::Hide));
    let late = hold.update(Input::Reply {
        ticket: ticket_a_again,
        text: Some(text(Lang::En)),
    });
    assert!(late.is_empty());

    let en_ticket = lookup_ticket(lang_switch.into_iter().skip(1).collect());
    hold.update(Input::Reply {
        ticket: en_ticket.clone(),
        text: Some(text(Lang::En)),
    });
    let lost = hold.update(Input::Focus(false));
    assert_eq!(lost, vec![Command::Hide]);
    hold.update(Input::Focus(true));
    let late = hold.update(Input::Reply {
        ticket: en_ticket,
        text: Some(text(Lang::En)),
    });
    assert!(late.is_empty());

    let session_one = lookup_ticket(hold.update(Input::Snapshot(snapshot(1, Some(a.clone())))));
    hold.update(Input::Reply {
        ticket: session_one.clone(),
        text: Some(text(Lang::En)),
    });
    let next_match = hold.update(Input::Snapshot(snapshot(2, Some(a.clone()))));
    assert_eq!(next_match.first(), Some(&Command::Hide));
    let late = hold.update(Input::Reply {
        ticket: session_one,
        text: Some(text(Lang::En)),
    });
    assert!(late.is_empty());
}

#[test]
fn focus_return_needs_fresh_hover() {
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    let full = json!({
        "zones": [{"zoneId": 2, "type": "ZoneType_Battlefield"}],
        "gameObjects": [{
            "instanceId": 1,
            "grpId": 100,
            "zoneId": 2,
            "type": "GameObjectType_Card",
            "visibility": "Visibility_Public"
        }]
    });
    assert!(hold.event(Event::Full(full, Some(1))).is_empty());
    let first = lookup_ticket(hold.event(Event::Hover(Some(1))));
    assert_eq!(first.card, card(1, 100));
    let shown = hold.update(Input::Reply {
        ticket: first.clone(),
        text: Some(text(Lang::Ru)),
    });
    assert_eq!(shown, vec![Command::Show(text(Lang::Ru))]);

    assert_eq!(hold.update(Input::Focus(false)), vec![Command::Hide]);
    assert!(hold.event(Event::Hover(Some(1))).is_empty());
    assert!(hold.update(Input::Focus(true)).is_empty());
    assert!(
        hold.event(Event::Diff(json!({
            "gameObjects": [{
                "instanceId": 1,
                "grpId": 100,
                "zoneId": 2,
                "type": "GameObjectType_Card",
                "visibility": "Visibility_Public"
            }]
        })))
        .is_empty()
    );

    let fresh = lookup_ticket(hold.event(Event::Hover(Some(1))));
    assert_eq!(fresh.card, first.card);
    assert_ne!(fresh.generation, first.generation);
}
