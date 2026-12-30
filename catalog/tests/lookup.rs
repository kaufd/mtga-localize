use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use catalog::{Catalog, HandKey};
use engine::{CardRef, Lang};
use rusqlite::Connection;

static NEXT_DB: AtomicU64 = AtomicU64::new(0);

struct TestDb {
    path: PathBuf,
}

impl TestDb {
    fn new() -> Self {
        let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "mtga-catalog-{}-{}-{}.db",
            std::process::id(),
            id,
            nanos
        ));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        conn.execute_batch(include_str!("../../fixtures/cards.sql"))
            .unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn card(grp_id: u64) -> CardRef {
    CardRef {
        instance_id: 1,
        grp_id,
    }
}

#[test]
fn priority() {
    let db = TestDb::new();
    let card = card(100);
    let expected = ["manual", "official", "community", "ai", "en"];
    let mut sources = Vec::new();
    for source in expected {
        let catalog = Catalog::open(db.path()).unwrap();
        let text = catalog.lookup(&card, Lang::Ru).unwrap().unwrap();
        sources.push(text.source);
        drop(catalog);
        let conn = Connection::open(db.path()).unwrap();
        conn.execute(
            "UPDATE card_translations SET status = 'rejected' \
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 100) \
               AND lang = 'ru' AND source = ?1",
            [source],
        )
        .unwrap();
    }
    assert_eq!(sources, expected);
}

#[test]
fn mixed_language() {
    let db = TestDb::new();
    let catalog = Catalog::open(db.path()).unwrap();
    let text = catalog.lookup(&card(200), Lang::Ru).unwrap().unwrap();
    let flavor = text.flavor.as_ref().unwrap();
    assert_eq!((text.lang, flavor.lang), (Lang::Ru, Lang::En));
    assert_eq!(text.source, "official");
    assert_eq!(flavor.source, "en");
    assert_eq!(flavor.text, "English flavor quote.");
    assert_eq!(flavor.attribution.as_deref(), Some("Flavor Author"));
}

#[test]
fn revision_keeps_original_flavor() {
    let db = TestDb::new();
    let conn = Connection::open(db.path()).unwrap();
    conn.execute(
        "UPDATE cards SET rules_revision = 'm2' WHERE grp_id = 200",
        [],
    )
    .unwrap();
    drop(conn);

    let catalog = Catalog::open(db.path()).unwrap();
    let text = catalog.lookup(&card(200), Lang::Ru).unwrap().unwrap();
    assert_eq!(text.source, "en");
    assert_eq!(text.lang, Lang::En);
    assert_eq!(text.rules, "Original rules with (reminder).");
    let flavor = text.flavor.as_ref().unwrap();
    assert_eq!(flavor.source, "en");
    assert_eq!(flavor.lang, Lang::En);
    assert_eq!(flavor.text, "English flavor quote.");
    assert_eq!(flavor.attribution.as_deref(), Some("Flavor Author"));
}

#[test]
fn hand_keys_skip_cards_without_rank() {
    let db = TestDb::new();
    let catalog = Catalog::open(db.path()).unwrap();
    let keys = catalog.hand_keys().unwrap();
    let blue = HandKey {
        frame: Some(12),
        rank: 2,
    };
    let land = HandKey {
        frame: None,
        rank: 1,
    };
    assert_eq!(keys, [(100, blue), (700, land)].into_iter().collect());
}

#[test]
fn editions() {
    let db = TestDb::new();
    let catalog = Catalog::open(db.path()).unwrap();
    let text = catalog.lookup(&card(300), Lang::Ru).unwrap().unwrap();
    assert_eq!(text.rules, "Общие правила.");
    assert_eq!(text.source, "official");
    assert!(text.flavor.is_none());
}

#[test]
fn revisions() {
    let db = TestDb::new();
    let catalog = Catalog::open(db.path()).unwrap();

    assert!(catalog.lookup(&card(999_999), Lang::Ru).unwrap().is_none());

    let front = catalog.lookup(&card(500), Lang::Ru).unwrap().unwrap();
    assert_eq!(front.rules, "Правила лицевой стороны.");
    assert_eq!(front.source, "official");
    let back = catalog.lookup(&card(501), Lang::Ru).unwrap().unwrap();
    assert_eq!(back.rules, "Back rules.");
    assert_eq!(back.source, "en");
    assert_eq!(back.lang, Lang::En);

    let old = catalog.lookup(&card(400), Lang::Ru).unwrap().unwrap();
    assert_eq!(old.source, "official");
    assert_eq!(old.rules, "Цифровые правила v1.");
    let fresh = catalog.lookup(&card(401), Lang::Ru).unwrap().unwrap();
    assert_eq!(fresh.source, "en");
    assert_eq!(fresh.lang, Lang::En);
    assert_eq!(fresh.rules, "Digital rules v2.");
    assert!(!fresh.rules.contains("Устаревшие"));

    let no_rules = catalog.lookup(&card(700), Lang::Ru).unwrap().unwrap();
    assert_eq!(no_rules.name, "Карта земли");
    assert!(no_rules.rules.is_empty());
}

#[test]
fn recognition_names_choose_editions_and_distinguish_types() {
    let db = TestDb::new();
    let conn = Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "INSERT INTO cards
         (id, grp_id, version, face, rules_revision, original_name, original_type_line,
          original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
         VALUES
         (20, 900, 'v1', '', 's1', 'Split Rules', 'Creature — Cat', 'One.', '{1}', '', 20, NULL, NULL),
         (21, 901, 'v1', '', 's2', 'Split Rules', 'Creature — Zombie', 'Two.', '{1}', '', 21, NULL, NULL),
         (22, 902, 'v1', '', 't1', 'Same Rules', 'Instant', 'Same.', '{1}', '', 22, NULL, NULL),
         (23, 903, 'v1', '', 't2', 'Same Rules', 'Instant', 'Same.', '{1}', '', 23, NULL, NULL);
         INSERT INTO card_translations
         (id, card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
         VALUES
         (20, 22, 'ru', 'Общие', 'Мгновенное', 'Общие.', 'ai', 't1', 'accepted', 'synthetic'),
         (21, 23, 'ru', 'Общие', 'Мгновенное', 'Общие.', 'manual', 't2', 'accepted', 'synthetic');",
    )
    .unwrap();
    drop(conn);
    let catalog = Catalog::open(db.path()).unwrap();
    let names = catalog.recognition_names().unwrap();
    let split: Vec<_> = names.iter().filter(|n| n.name == "Split Rules").collect();
    assert_eq!(split.len(), 2);
    assert_eq!(
        split
            .iter()
            .map(|n| (n.grp_id, n.type_line.as_str()))
            .collect::<Vec<_>>(),
        [(900, "Creature — Cat"), (901, "Creature — Zombie")]
            .into_iter()
            .collect::<Vec<_>>()
    );
    let same: Vec<_> = names.iter().filter(|n| n.name == "Same Rules").collect();
    assert_eq!(same.len(), 1);
    assert_eq!(same[0].grp_id, 903);
    assert!(!names.iter().any(|n| n.name == "Digital Card"));
    assert!(!names.iter().any(|n| n.name == "Two Faced"));
    assert!(
        names
            .iter()
            .any(|n| n.name == "Priority Card" && n.grp_id == 100)
    );
}

#[test]
fn recognition_names_drop_name_with_indistinguishable_version() {
    let db = TestDb::new();
    let conn = Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "INSERT INTO cards
         (id, grp_id, version, face, rules_revision, original_name, original_type_line,
          original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
         VALUES
         (30, 930, 'v1', '', 'u1', 'Ambiguous Versions', 'Creature — Human', 'Old.', '{1}', '', 30, NULL, NULL),
         (31, 931, 'v1', '', 'u2', 'Ambiguous Versions', 'Creature — Human', 'Other.', '{1}', '', 31, NULL, NULL),
         (32, 932, 'v1', '', 'u3', 'Ambiguous Versions', 'Creature — Human Soldier', 'Third.', '{1}', '', 32, NULL, NULL);",
    )
    .unwrap();
    drop(conn);
    let catalog = Catalog::open(db.path()).unwrap();
    let names = catalog.recognition_names().unwrap();
    assert!(!names.iter().any(|n| n.name == "Ambiguous Versions"));
}

#[test]
fn recognition_names_resolve_rule_reprints_and_offspring() {
    let db = TestDb::new();
    let conn = Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "INSERT INTO cards
         (id, grp_id, version, face, rules_revision, original_name, original_type_line,
          original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
         VALUES
         (40, 940, 'v1', '', 'r40', 'Lightning Bolt', 'Instant', 'Lightning Bolt deals 3 damage to any target.', '{R}', '', 40, NULL, NULL),
         (41, 941, 'v1', '', 'r41', 'Lightning Bolt', 'Instant', 'Thrum of the Vestige deals 3 damage to any target.', '{R}', '', 41, NULL, NULL),
         (42, 942, 'v1', '', 'r42', 'Smuggler', 'Artifact', 'Flying\nCrew 1', '{2}', '', 42, NULL, NULL),
         (43, 943, 'v1', '', 'r43', 'Smuggler', 'Artifact', 'Flying\u{200e}\nCrew 1', '{2}', '', 43, NULL, NULL),
         (44, 944, 'v1', '', 'r44', 'Hare', 'Creature — Rabbit', 'When this creature enters, draw a card.', '{1}{W}', '', 44, NULL, NULL),
         (45, 945, 'v1', '', 'r45', 'Hare', 'Creature — Rabbit', 'Offspring {2}\nWhen this creature enters, draw a card.', '{1}{W}', '', 45, NULL, NULL),
         (46, 946, 'v1', '', 'r46', 'Mystery', 'Creature — Human', 'One wording.', '{1}', '', 46, NULL, NULL),
         (47, 947, 'v1', '', 'r47', 'Mystery', 'Creature — Human', 'Another wording.', '{1}', '', 47, NULL, NULL);",
    )
    .unwrap();
    drop(conn);
    let catalog = Catalog::open(db.path()).unwrap();
    let names = catalog.recognition_names().unwrap();
    let lightning: Vec<_> = names
        .iter()
        .filter(|n| n.name == "Lightning Bolt")
        .collect();
    assert_eq!(lightning.len(), 1);
    assert_eq!(lightning[0].grp_id, 940);
    let smuggler: Vec<_> = names.iter().filter(|n| n.name == "Smuggler").collect();
    assert_eq!(smuggler.len(), 1);
    assert_eq!(smuggler[0].grp_id, 942);
    let hare: Vec<_> = names.iter().filter(|n| n.name == "Hare").collect();
    assert_eq!(hare.len(), 1);
    assert_eq!(hare[0].grp_id, 945);
    assert!(!names.iter().any(|n| n.name == "Mystery"));
}

#[test]
fn linked_faces_show_only_for_screen_cards_and_only_two_visible_sides() {
    let db = TestDb::new();
    let conn = Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "INSERT INTO raw_inventory (id, source, source_version, source_date, payload, checksum) VALUES
         (100, 'synthetic', 't', 'd', '{\"grpId\":1001,\"linkedFaces\":\"1001,1002,1002,1004,1003,1005\"}', 'c'),
         (101, 'synthetic', 't', 'd', '{\"grpId\":1002,\"linkedFaces\":\"1001\"}', 'c'),
         (102, 'synthetic', 't', 'd', '{\"grpId\":1003,\"linkedFaces\":\"1001\"}', 'c'),
         (103, 'synthetic', 't', 'd', '{\"grpId\":1004,\"linkedFaces\":\"1001\"}', 'c'),
         (104, 'synthetic', 't', 'd', '{\"grpId\":1005,\"linkedFaces\":\"1001\"}', 'c'),
         (105, 'synthetic', 't', 'd', '{\"grpId\":1006,\"linkedFaces\":\"1007\"}', 'c'),
         (106, 'synthetic', 't', 'd', '{\"grpId\":1007,\"linkedFaces\":\"1006\"}', 'c');
         INSERT INTO cards
         (id, grp_id, version, face, rules_revision, original_name, original_type_line,
          original_rules, cost, characteristics, draft_order, hand_frame, hand_rank)
         VALUES
         (50, 1001, 'v1', '', 'm1', 'Main Card', 'Sorcery', 'Main rules.', '{1}', '', 50, NULL, NULL),
         (51, 1002, 'v1', '', 's1', 'Side One', 'Land', 'Side rules.', '', '', 51, NULL, NULL),
         (52, 1003, 'v1', '', 's2', 'Side Two', 'Instant', 'Second rules.', '{U}', '', 52, NULL, NULL),
         (53, 1004, 'v1', '', 'm1', 'Main Card', 'Sorcery', 'Main rules.', '{1}', '', 53, NULL, NULL),
         (54, 1005, 'v1', '', 't1', 'Third Face', 'Creature', 'Third rules.', '', '', 54, NULL, NULL),
         (55, 1006, 'v1', '', 'u1', 'Same Name', 'Instant', 'Same rules.', '', '', 55, NULL, NULL),
         (56, 1007, 'v1', '', 'u2', 'Same Name', 'Instant', 'Same rules.', '', '', 56, NULL, NULL);
         INSERT INTO card_translations
         (id, card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
         VALUES
         (100, 50, 'ru', 'Основная', 'Волшебство', 'Правила основной.', 'ai', 'm1', 'accepted', 'synthetic'),
         (101, 51, 'ru', 'Сторона 1', 'Земля', 'Правила стороны 1.', 'community', 's1', 'accepted', 'synthetic'),
         (102, 52, 'ru', 'Сторона 2', 'Мгновенное', 'Правила стороны 2.', 'ai', 's2', 'accepted', 'synthetic');
         INSERT INTO card_editions
         (id, card_id, edition, external_id, flavor_text, flavor_attribution, flavor_revision, provenance)
         VALUES (100, 51, 's1ed', 'ext-side', 'Side quote.', 'A', 's1', 'synthetic');
         INSERT INTO flavor_texts
         (id, edition_id, lang, text, attribution, source, original_revision, status, provenance)
         VALUES (100, 100, 'ru', 'Цитата стороны.', NULL, 'community', 's1', 'accepted', 'synthetic');",
    )
    .unwrap();
    drop(conn);
    let catalog = Catalog::open(db.path()).unwrap();

    let screen = CardRef {
        instance_id: 0,
        grp_id: 1001,
    };
    let text = catalog.lookup(&screen, Lang::Ru).unwrap().unwrap();
    assert_eq!(text.name, "Основная");
    assert_eq!(text.rules, "Правила основной.");
    assert_eq!(text.faces.len(), 2);
    assert_eq!(text.faces[0].name, "Сторона 1");
    assert_eq!(text.faces[0].type_line, "Земля");
    assert_eq!(text.faces[0].rules, "Правила стороны 1.");
    assert_eq!(text.faces[0].source, "community");
    assert!(text.faces[0].flavor.is_none());
    assert_eq!(text.faces[1].name, "Сторона 2");
    assert_eq!(text.faces[1].rules, "Правила стороны 2.");
    assert!(text.faces.iter().all(|face| face.faces.is_empty()));

    let in_match = CardRef {
        instance_id: 1,
        grp_id: 1001,
    };
    let match_text = catalog.lookup(&in_match, Lang::Ru).unwrap().unwrap();
    assert!(match_text.faces.is_empty());

    let same_name = CardRef {
        instance_id: 0,
        grp_id: 1006,
    };
    let same_text = catalog.lookup(&same_name, Lang::Ru).unwrap().unwrap();
    assert!(same_text.faces.is_empty());
}

#[test]
fn log_to_translation() {
    use engine::{
        Decoder,
        hold::{Command, Hold, Input},
    };
    let db = TestDb::new();
    let catalog = Catalog::open(db.path()).unwrap();
    let mut hold = Hold::new(Lang::Ru);
    hold.update(Input::Focus(true));
    hold.update(Input::Option(true));
    let log = include_str!("../../fixtures/match.log").replace("98588", "200");
    let mut actions = vec![];
    for event in Decoder::default().push(log.as_bytes()) {
        for command in hold.event(event) {
            match command {
                Command::Lookup(ticket) => {
                    let text = catalog.lookup(&ticket.card, ticket.lang).unwrap();
                    actions.extend(hold.update(Input::Reply { ticket, text }));
                }
                other => actions.push(other),
            }
        }
    }
    // Hide вызывает уход карты из руки, а такты паузы этот тест не шлёт.
    assert!(matches!(
        actions.as_slice(),
        [Command::Show(_), Command::Hide, Command::Show(_)]
    ));
    for action in actions {
        if let Command::Show(text) = action {
            assert_eq!(text.name, "Смешанная карта");
            assert_eq!(text.flavor.unwrap().lang, Lang::En);
        }
    }
}
