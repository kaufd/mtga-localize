use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use catalog::Catalog;
use engine::{Decoder, Event, Fan, Lang};
use overlay::app::App;
use overlay::settings::Settings;
use support::DemoDb;

mod support;

fn event(json: &[u8]) -> Event {
    let mut decoder = Decoder::default();
    let mut events = decoder.push(json);
    events.extend(decoder.push(b"\n"));
    assert_eq!(events.len(), 1);
    events.into_iter().next().unwrap()
}

fn initial_full() -> Event {
    event(
        br#"{"greToClientEvent":{"greToClientMessages":[{"systemSeatIds":[2],"gameStateMessage":{"type":"GameStateType_Full","zones":[{"zoneId":2,"type":"ZoneType_Battlefield"}],"gameObjects":[{"instanceId":279,"grpId":98588,"zoneId":2,"type":"GameObjectType_Card","visibility":"Visibility_Public"}]}}]}}"#,
    )
}

fn two_cards() -> Event {
    event(
        br#"{"greToClientEvent":{"greToClientMessages":[{"systemSeatIds":[2],"gameStateMessage":{"type":"GameStateType_Full","zones":[{"zoneId":2,"type":"ZoneType_Battlefield"}],"gameObjects":[{"instanceId":279,"grpId":98588,"zoneId":2,"type":"GameObjectType_Card","visibility":"Visibility_Public"},{"instanceId":280,"grpId":98588,"zoneId":2,"type":"GameObjectType_Card","visibility":"Visibility_Public"}]}}]}}"#,
    )
}

fn diff_without_hover() -> Event {
    event(
        br#"{"greToClientEvent":{"greToClientMessages":[{"gameStateMessage":{"type":"GameStateType_Diff","gameObjects":[{"instanceId":279,"grpId":98588,"zoneId":2,"type":"GameObjectType_Card","visibility":"Visibility_Public"}]}}]}}"#,
    )
}

fn wait_text(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        app.drain();
        if app
            .text
            .as_ref()
            .is_some_and(|text| text.name == "Заросшая гробница" && text.lang == Lang::Ru)
        {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for text");
        thread::sleep(Duration::from_millis(2));
    }
}

fn assert_hidden(app: &mut App) {
    let deadline = Instant::now() + Duration::from_millis(150);
    while Instant::now() < deadline {
        app.drain();
        assert!(app.text.is_none(), "unexpected text: {:?}", app.text);
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn release_while_lookup_pending() {
    let db = DemoDb::new();
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);

    app.sample(true, true);
    app.event(initial_full());
    app.event(Event::Hover(Some(279)));
    app.sample(true, false);
    assert_hidden(&mut app);

    app.sample(true, true);
    wait_text(&mut app);
}

#[test]
fn focus_return_needs_fresh_hover_and_handles_repeat() {
    let db = DemoDb::new();
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);

    app.sample(true, true);
    app.event(initial_full());
    app.event(Event::Hover(Some(279)));
    wait_text(&mut app);

    app.sample(false, true);
    assert!(app.text.is_none());

    app.sample(true, true);
    app.event(diff_without_hover());
    assert_hidden(&mut app);

    app.event(Event::Hover(Some(279)));
    wait_text(&mut app);

    app.event(Event::Hover(Some(279)));
    thread::sleep(Duration::from_millis(20));
    app.drain();
    assert!(app.text.is_some());

    app.event(initial_full());
    assert!(app.text.is_none());
    assert_hidden(&mut app);

    app.event(Event::Hover(Some(279)));
    wait_text(&mut app);
}

#[test]
fn empty_hover_does_not_hide_when_new_card_waits_for_next_pass() {
    let db = DemoDb::new();
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);

    app.sample(true, true);
    app.event(two_cards());
    app.event(Event::Hover(Some(279)));
    wait_text(&mut app);

    let t = Instant::now();
    app.event_at(Event::Hover(None), t);
    thread::sleep(Duration::from_millis(160));
    app.sample(true, true);
    // The new card arrived during the pause but is processed only on the next pass.
    app.event_at(Event::Hover(Some(280)), t + Duration::from_millis(100));
    app.tick(t + Duration::from_millis(160));
    assert!(app.text.is_some());
}

#[test]
fn pack_follows_catalog_order_and_drops_unknown_cards() {
    let db = DemoDb::new();
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);

    app.sample(true, true);
    // The demo catalog places 98588 before 75528, whatever the log order.
    app.event(Event::Pack(vec![75528, 98588]));
    assert_eq!(app.pack_len(), 2);
    app.cell(Some(0));
    wait_text(&mut app);

    app.event(Event::Pack(vec![98588, 12345]));
    assert_eq!(app.pack_len(), 0);
    assert_hidden(&mut app);
}

// Full state with a seven-card hand of the given grpIds and a mulligan request, as decoded events.
fn mulligan(grp_ids: [u64; 7]) -> Vec<Event> {
    let objects: Vec<_> = (0..7)
        .map(|i| {
            format!(
                r#"{{"instanceId":{},"grpId":{},"zoneId":31,"type":"GameObjectType_Card"}}"#,
                10 + i,
                grp_ids[i]
            )
        })
        .collect();
    let record = format!(
        r#"{{"greToClientEvent":{{"greToClientMessages":[{{"systemSeatIds":[1],"gameStateMessage":{{"type":"GameStateType_Full","zones":[{{"zoneId":31,"type":"ZoneType_Hand","ownerSeatId":1,"objectInstanceIds":[10,11,12,13,14,15,16]}}],"gameObjects":[{}]}}}},{{"type":"GREMessageType_MulliganReq","systemSeatIds":[1]}}]}}}}
"#,
        objects.join(",")
    );
    Decoder::default().push(record.as_bytes())
}

#[test]
fn fan_puts_lands_first_keeping_log_order_and_drops_unknown_hands() {
    let db = DemoDb::new();
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);
    app.sample(true, true);
    let (cadet, tomb) = (75528, 98588);
    for event in mulligan([cadet, tomb, cadet, tomb, cadet, cadet, tomb]) {
        app.event(event);
    }
    assert_eq!(
        app.fan(),
        Some((Fan::Keep, vec![11, 13, 16, 10, 12, 14, 15]))
    );
    app.cell(Some(11));
    wait_text(&mut app);
    app.click(false);
    assert_eq!(app.fan(), None);
    assert!(app.text.is_none());

    for event in mulligan([cadet, tomb, cadet, tomb, cadet, cadet, 12345]) {
        app.event(event);
    }
    assert_eq!(app.fan(), None);
}

// Adds synthetic cards with a grpId, frame and rank to the demo catalog, before the app opens it.
fn add_keys(db: &DemoDb, keys: &[(u64, Option<i64>, i64)]) {
    let conn = rusqlite::Connection::open(db.path()).unwrap();
    for &(grp_id, frame, rank) in keys {
        conn.execute(
            "INSERT INTO cards (grp_id, version, rules_revision, original_name, original_type_line,
             original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
             VALUES (?1, 'v', 'r', 'Synthetic', 'Instant', '', '', '', 0, ?2, ?3)",
            rusqlite::params![grp_id as i64, frame, rank],
        )
        .unwrap();
    }
}

#[test]
fn blank_frame_card_takes_its_place_by_rank() {
    let db = DemoDb::new();
    // A land, a blank-frame card of cost 0 with the lowest non-land rank, then framed cards.
    add_keys(
        &db,
        &[
            (1001, Some(3), 1),
            (1002, None, 2),
            (1003, Some(11), 3),
            (1004, Some(12), 4),
            (1005, Some(12), 5),
            (1006, Some(14), 3),
            (1007, Some(17), 3),
        ],
    );
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);
    app.sample(true, true);
    for event in mulligan([1007, 1005, 1002, 1003, 1001, 1006, 1004]) {
        app.event(event);
    }
    assert_eq!(
        app.fan(),
        Some((Fan::Keep, vec![14, 12, 13, 16, 11, 15, 10]))
    );
}

#[test]
fn contradicting_pairs_give_no_fan() {
    let db = DemoDb::new();
    // White 5 before blue 1 by frame, blank 3 before white 5 and blue 1 before blank 3 by rank.
    add_keys(
        &db,
        &[
            (1011, Some(11), 5),
            (1012, None, 3),
            (1013, Some(12), 1),
            (1014, Some(1), 0),
        ],
    );
    let mut app = App::new(Catalog::open(db.path()).unwrap(), Lang::Ru);
    app.sample(true, true);
    for event in mulligan([1011, 1012, 1013, 1014, 1014, 1014, 1014]) {
        app.event(event);
    }
    assert_eq!(app.fan(), None);
}

#[test]
fn settings_roundtrip() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mtga-overlay-settings-{}-{}",
        std::process::id(),
        nanos
    ));
    let path = dir.join("settings.conf");

    let first = Settings::load(&path, "fr-FR");
    assert_eq!((first.card, first.ui), (Lang::Ru, Lang::En));

    let saved = Settings {
        card: Lang::En,
        ui: Lang::Ru,
    };
    saved.save(&path).unwrap();
    let reloaded = Settings::load(&path, "en-US");
    assert_eq!(reloaded, saved);
}
