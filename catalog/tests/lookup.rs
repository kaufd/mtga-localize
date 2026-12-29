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
