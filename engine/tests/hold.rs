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
        faces: Vec::new(),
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
fn seen_card_shows_outside_a_match_and_clears_on_focus_or_game() {
    let t = Instant::now();
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    assert!(hold.screen_free());
    let seen = card(0, 100);
    let ticket = lookup_ticket(hold.update(Input::Seen(Some(seen.clone()))));
    assert_eq!(ticket.card, seen);
    assert_eq!(
        hold.update(Input::Reply {
            ticket,
            text: Some(text(Lang::Ru)),
        }),
        vec![Command::Show(text(Lang::Ru))]
    );
    // A game event makes the snapshot active and drops the screen card.
    assert_eq!(hold.event_at(full(&[1]), t), vec![Command::Hide]);
    assert!(!hold.screen_free());
    assert!(hold.update(Input::Option(false)).is_empty());
    hold.event_at(Event::Reset, t);
    hold.update(Input::Option(true));
    // Focus loss also drops it.
    let ticket = lookup_ticket(hold.update(Input::Seen(Some(seen.clone()))));
    assert_eq!(
        hold.update(Input::Reply {
            ticket,
            text: Some(text(Lang::Ru)),
        }),
        vec![Command::Show(text(Lang::Ru))]
    );
    assert_eq!(hold.update(Input::Focus(false)), vec![Command::Hide]);
    hold.update(Input::Focus(true));
    assert!(hold.update(Input::Seen(Some(seen))).len() == 1);
}

#[test]
fn screen_card_stays_hidden_when_focus_returns_to_a_match() {
    let t = Instant::now();
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    assert!(hold.event_at(full(&[1]), t).is_empty());
    assert!(!hold.screen_free());
    // A match keeps running in the game even though blur clears the snapshot.
    hold.update(Input::Focus(false));
    hold.update(Input::Focus(true));
    assert!(!hold.screen_free());
    let seen = card(0, 900);
    assert!(hold.update(Input::Seen(Some(seen))).is_empty());
    // A match that starts in the background also keeps the screen card hidden.
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    hold.update(Input::Focus(false));
    hold.event_at(full(&[2]), t);
    hold.update(Input::Focus(true));
    assert!(!hold.screen_free());
    assert!(hold.update(Input::Seen(Some(card(0, 100)))).is_empty());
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

#[test]
fn cost_choice_card_waits_for_the_hover_pause() {
    let ms = Duration::from_millis;
    let t = Instant::now();
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    let full = json!({
        "zones": [{"zoneId": 1, "type": "ZoneType_Stack"}, {"zoneId": 2, "type": "ZoneType_Battlefield"}],
        "gameObjects": [
            {"instanceId": 10, "grpId": 1000, "zoneId": 1, "type": "GameObjectType_Card", "visibility": "Visibility_Public"},
            {"instanceId": 1, "grpId": 100, "zoneId": 2, "type": "GameObjectType_Card", "visibility": "Visibility_Public"},
            {"instanceId": 2, "grpId": 200, "zoneId": 2, "type": "GameObjectType_Card", "visibility": "Visibility_Public"}
        ]
    });
    hold.event_at(Event::Full(full, Some(1)), t);
    let casting = card(10, 1000);
    assert_eq!(
        lookup_ticket(hold.event_at(Event::Casting(10), t)).card,
        casting
    );

    // Moving from one card to the next within the pause never falls back to the casting card.
    assert_eq!(
        lookup_ticket(hold.event_at(Event::Hover(Some(1)), t)).card,
        card(1, 100)
    );
    assert!(hold.event_at(Event::Hover(None), t + ms(10)).is_empty());
    assert!(hold.update(Input::Tick(t + ms(100))).is_empty());
    assert_eq!(
        lookup_ticket(hold.event_at(Event::Hover(Some(2)), t + ms(120))).card,
        card(2, 200)
    );

    // Once the pause after the last hover ends, the casting card is shown again.
    assert!(hold.event_at(Event::Hover(None), t + ms(200)).is_empty());
    assert_eq!(
        lookup_ticket(hold.update(Input::Tick(t + ms(200) + PAUSE))).card,
        casting
    );
}

// Card 1 has two actions, card 2 has one; card `id` is hovered at `t` and its text is shown.
fn hovered(id: u64, t: Instant) -> Hold {
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    hold.event_at(full(&[1, 2]), t);
    hold.event_at(Event::Choices(vec![1]), t);
    let ticket = lookup_ticket(hold.event_at(Event::Hover(Some(id)), t));
    hold.update(Input::Reply {
        ticket,
        text: Some(text(Lang::Ru)),
    });
    hold
}

#[test]
fn clicked_card_with_several_actions_stays_through_the_choice() {
    let ms = Duration::from_millis;
    let t = Instant::now();
    // Hovers the card, clicks it and leaves it.
    let clicked = |id: u64| {
        let mut hold = hovered(id, t);
        hold.update(Input::Click(false));
        assert_eq!(hold.note(), (id == 1).then_some("choice bound"));
        hold.event_at(Event::Hover(None), t + ms(10));
        let after_pause = hold.update(Input::Tick(t + ms(10) + PAUSE));
        (hold, after_pause)
    };
    assert_eq!(clicked(2).1, vec![Command::Hide]);

    // The shown text stays without a flicker until the next click or game state.
    let (mut hold, after_pause) = clicked(1);
    assert!(after_pause.is_empty());
    assert_eq!(hold.update(Input::Click(false)), vec![Command::Hide]);
    assert_eq!(hold.note(), Some("choice dropped: click"));
    let (mut hold, _) = clicked(1);
    assert_eq!(
        hold.event_at(Event::Diff(json!({})), t + ms(500)),
        vec![Command::Hide]
    );
    assert_eq!(hold.note(), Some("choice dropped: state"));
    let (mut hold, _) = clicked(1);
    hold.event_at(full(&[1, 2]), t + ms(500));
    assert_eq!(hold.note(), Some("choice dropped: state"));

    // Another hovered card ends the choice too.
    let (mut hold, _) = clicked(1);
    let next = lookup_ticket(hold.event_at(Event::Hover(Some(2)), t + ms(500)));
    assert_eq!(hold.note(), Some("choice dropped: other card"));
    assert_eq!(next.card, card(2, 200));
    hold.update(Input::Reply {
        ticket: next,
        text: Some(text(Lang::Ru)),
    });
    hold.event_at(Event::Hover(None), t + ms(600));
    assert_eq!(
        hold.update(Input::Tick(t + ms(600) + PAUSE)),
        vec![Command::Hide]
    );

    // So does the same card hovered again, after Esc for one: shown by its hover, gone with it.
    let (mut hold, _) = clicked(1);
    assert!(hold.event_at(Event::Hover(Some(1)), t + ms(500)).is_empty());
    assert_eq!(hold.note(), Some("choice dropped: same card"));
    hold.event_at(Event::Hover(None), t + ms(600));
    assert_eq!(
        hold.update(Input::Tick(t + ms(600) + PAUSE)),
        vec![Command::Hide]
    );
}

#[test]
fn missed_choice_notes_change_nothing_shown() {
    let ms = Duration::from_millis;
    let t = Instant::now();

    // An empty hover before the click keeps nothing; the note says so, once.
    let mut hold = hovered(1, t);
    hold.event_at(Event::Hover(None), t + ms(10));
    hold.update(Input::Click(false));
    assert_eq!(hold.note(), Some("choice missed: empty hover first"));
    assert_eq!(
        hold.update(Input::Tick(t + ms(10) + PAUSE)),
        vec![Command::Hide]
    );
    hold.update(Input::Click(false));
    assert_eq!(hold.note(), None);

    // A hover of the card that reaches the overlay right after the click keeps nothing either.
    let mut hold = hovered(2, t);
    hold.update(Input::Click(false));
    assert_eq!(hold.note(), None);
    lookup_ticket(hold.event_at(Event::Hover(Some(1)), t + ms(10)));
    assert_eq!(hold.note(), Some("choice missed: hover after click"));
    hold.event_at(Event::Hover(None), t + ms(20));
    assert_eq!(
        hold.update(Input::Tick(t + ms(20) + PAUSE)),
        vec![Command::Hide]
    );

    // A new state or lost focus ends what the hover and the click said.
    for boundary in [true, false] {
        let mut hold = hovered(1, t);
        hold.event_at(Event::Hover(None), t + ms(10));
        if boundary {
            hold.event_at(Event::Diff(json!({})), t + ms(20));
            hold.event_at(Event::Choices(vec![1]), t + ms(20));
        } else {
            hold.update(Input::Focus(false));
            hold.update(Input::Focus(true));
        }
        hold.update(Input::Click(false));
        assert_eq!(hold.note(), None, "state {boundary}");
    }
    let mut hold = hovered(2, t);
    hold.update(Input::Click(false));
    hold.event_at(Event::Diff(json!({})), t + ms(20));
    hold.event_at(Event::Choices(vec![1]), t + ms(20));
    lookup_ticket(hold.event_at(Event::Hover(Some(1)), t + ms(30)));
    assert_eq!(hold.note(), None);
}
