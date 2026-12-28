use engine::hold::{Command, Hold, Input, PAUSE};
use engine::*;
use serde_json::json;
use std::time::{Duration, Instant};

fn card(instance_id: u64, grp_id: u64) -> CardRef {
    CardRef {
        instance_id,
        grp_id,
    }
}

fn full(ids: &[u64]) -> Event {
    let objects: Vec<_> = ids
        .iter()
        .map(|&id| {
            json!({
                "instanceId": id,
                "grpId": id * 100,
                "zoneId": 2,
                "type": "GameObjectType_Card",
                "visibility": "Visibility_Public"
            })
        })
        .collect();
    Event::Full(
        json!({
            "zones": [{"zoneId": 2, "type": "ZoneType_Battlefield"}],
            "gameObjects": objects
        }),
        None,
    )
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
    let t = Instant::now();

    for hover_first in [true, false] {
        let mut hold = Hold::new(Lang::Ru);
        assert!(hold.update(Input::Focus(true)).is_empty());

        let mut commands = Vec::new();
        if hover_first {
            commands.extend(hold.event_at(full(&[1]), t));
            commands.extend(hold.event_at(Event::Hover(Some(1)), t));
            commands.extend(hold.update(Input::Option(true)));
        } else {
            commands.extend(hold.update(Input::Option(true)));
            commands.extend(hold.event_at(full(&[1]), t));
            commands.extend(hold.event_at(Event::Hover(Some(1)), t));
        }
        let ticket = lookup_ticket(commands);
        assert_eq!(ticket.session, 1);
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
    let t = Instant::now();

    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    assert!(hold.event_at(full(&[1, 2]), t).is_empty());
    let ticket_a = lookup_ticket(hold.event_at(Event::Hover(Some(1)), t));
    assert_eq!(ticket_a.card, a);
    assert_eq!(
        hold.update(Input::Reply {
            ticket: ticket_a.clone(),
            text: Some(text(Lang::Ru)),
        }),
        vec![Command::Show(text(Lang::Ru))]
    );

    // Another card keeps the shown text until its own text arrives.
    let ticket_b = lookup_ticket(hold.event_at(Event::Hover(Some(2)), t));
    assert_eq!(ticket_b.card, b);

    let ticket_a_again = lookup_ticket(hold.event_at(Event::Hover(Some(1)), t));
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
    let en_ticket = lookup_ticket(hold.update(Input::Lang(Lang::En)));
    let late = hold.update(Input::Reply {
        ticket: ticket_a_again,
        text: Some(text(Lang::En)),
    });
    assert!(late.is_empty());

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

    let session_one = lookup_ticket(hold.event_at(Event::Hover(Some(1)), t));
    hold.update(Input::Reply {
        ticket: session_one.clone(),
        text: Some(text(Lang::En)),
    });
    let next_match = hold.event_at(full(&[1]), t);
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

#[test]
fn empty_hover_pause() {
    let ms = Duration::from_millis;
    let t = Instant::now();
    let object = |id: u64| {
        json!({
            "instanceId": id,
            "grpId": id * 100,
            "zoneId": 2,
            "type": "GameObjectType_Card",
            "visibility": "Visibility_Public"
        })
    };
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    let full = json!({
        "zones": [{"zoneId": 2, "type": "ZoneType_Battlefield"}],
        "gameObjects": [object(1), object(2)]
    });
    hold.event_at(Event::Full(full, Some(1)), t);
    let show = |hold: &mut Hold, id: u64, at: Instant| {
        let ticket = lookup_ticket(hold.event_at(Event::Hover(Some(id)), at));
        assert_eq!(ticket.card, card(id, id * 100));
        hold.update(Input::Reply {
            ticket,
            text: Some(text(Lang::Ru)),
        });
    };

    // A new card during the pause replaces the old one without hiding it.
    show(&mut hold, 1, t);
    assert!(hold.event_at(Event::Hover(None), t + ms(10)).is_empty());
    assert!(hold.update(Input::Tick(t + ms(100))).is_empty());
    show(&mut hold, 2, t + ms(120));

    // Without a new card the text hides once the pause ends.
    assert!(hold.event_at(Event::Hover(None), t + ms(200)).is_empty());
    assert!(
        hold.update(Input::Tick(t + ms(200) + PAUSE - ms(1)))
            .is_empty()
    );
    assert_eq!(
        hold.update(Input::Tick(t + ms(200) + PAUSE)),
        vec![Command::Hide]
    );

    // Releasing Option during the pause hides at once and ends the pause.
    show(&mut hold, 1, t + ms(400));
    hold.event_at(Event::Hover(None), t + ms(410));
    assert_eq!(hold.update(Input::Option(false)), vec![Command::Hide]);
    assert!(hold.update(Input::Option(true)).is_empty());

    // Removing the kept card hides at once.
    show(&mut hold, 2, t + ms(600));
    hold.event_at(Event::Hover(None), t + ms(610));
    let removed = hold.event_at(
        Event::Diff(json!({"diffDeletedInstanceIds": [2]})),
        t + ms(620),
    );
    assert_eq!(removed, vec![Command::Hide]);
}
