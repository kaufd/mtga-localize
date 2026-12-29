use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_dir() -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("mtga-coverage-{}-{id}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn source_db(dir: &Path, complete_localizations: bool) -> PathBuf {
    let path = dir.join("arena.db");
    assert!(!path.exists());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../../fixtures/arena.sql"))
        .unwrap();
    if complete_localizations {
        conn.execute_batch(
            "INSERT INTO Localizations_enUS (LocId, Formatted, Loc) VALUES
             (1099, 1, 'Unlocalized Relic'),
             (1100, 1, 'Artifact'),
             (1101, 1, 'Unlocalized rules text.')",
        )
        .unwrap();
    }
    path
}

fn import(source: &Path, db: &Path) {
    assert!(!db.exists());
    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("import")
        .arg(source)
        .arg(db)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn insert_ru(db: &Path, grp_id: Option<i64>) -> usize {
    let conn = Connection::open(db).unwrap();
    conn.execute(
        "INSERT INTO card_translations
            (card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
         SELECT id, 'ru',
                CASE WHEN original_name = '' THEN '' ELSE 'Синтетическое имя ' || grp_id END,
                CASE WHEN original_type_line = '' THEN '' ELSE 'Синтетический тип' END,
                CASE WHEN original_rules = '' THEN '' ELSE 'Синтетические правила.' END,
                'manual', rules_revision, 'accepted', 'synthetic test'
         FROM cards
         WHERE ?1 IS NULL OR grp_id = ?1",
        [grp_id],
    )
    .unwrap()
}

fn accept_all_ru(db: &Path) -> usize {
    insert_ru(db, None)
}

fn accept_ru(db: &Path, grp_id: i64) {
    assert_eq!(insert_ru(db, Some(grp_id)), 1);
}

fn audit_code(db: &Path) -> i32 {
    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("audit")
        .arg(db)
        .output()
        .unwrap();
    output
        .status
        .code()
        .expect("builder audit terminated by signal")
}

#[test]
fn missing_localization_with_rules_blocks_even_with_all_imported_translated() {
    let dir = temp_dir();
    let source = source_db(&dir, false);
    let db = dir.join("catalog.db");
    import(&source, &db);
    assert_eq!(accept_all_ru(&db), 6);
    assert_ne!(audit_code(&db), 0);
}

#[test]
fn english_copy_under_ru_is_rejected() {
    let dir = temp_dir();
    let source = source_db(&dir, true);
    let db = dir.join("catalog.db");
    import(&source, &db);

    let conn = Connection::open(&db).unwrap();
    let copied = conn
        .execute(
            "INSERT INTO card_translations
                (card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
             SELECT id, 'ru', original_name, original_type_line, original_rules,
                    'manual', rules_revision, 'accepted', 'synthetic english copy'
             FROM cards",
            [],
        )
        .unwrap();
    assert_eq!(copied, 7);
    drop(conn);
    assert_ne!(audit_code(&db), 0);
}

#[test]
fn audit_requires_complete_accepted_current_ru_rules() {
    let dir = temp_dir();
    let source = source_db(&dir, true);
    let db = dir.join("catalog.db");
    import(&source, &db);
    assert_eq!(accept_all_ru(&db), 7);

    // Accepted main blocks only: there are no Russian flavor translations.
    assert_eq!(audit_code(&db), 0);

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "DELETE FROM card_translations
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = 900005) AND lang = 'ru'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_ne!(audit_code(&db), 0);

    accept_ru(&db, 900005);
    assert_eq!(audit_code(&db), 0);

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE card_translations SET status = 'pending'
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = 900005) AND lang = 'ru'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_ne!(audit_code(&db), 0);

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE card_translations SET status = 'accepted', original_revision = 'stale'
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = 900005) AND lang = 'ru'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_ne!(audit_code(&db), 0);

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE card_translations SET original_revision =
            (SELECT rules_revision FROM cards WHERE grp_id = 900005)
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = 900005) AND lang = 'ru'",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM raw_inventory", []).unwrap();
    drop(conn);
    assert_ne!(audit_code(&db), 0);
}

#[test]
fn token_with_rules_is_part_of_coverage_and_counted_separately() {
    let dir = temp_dir();
    let source = source_db(&dir, true);
    let conn = Connection::open(&source).unwrap();
    conn.execute(
        "UPDATE Cards SET AbilityIds = '606:1101' WHERE GrpId = 900006",
        [],
    )
    .unwrap();
    drop(conn);
    let db = dir.join("catalog.db");
    import(&source, &db);
    assert_eq!(accept_all_ru(&db), 7);

    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("audit")
        .arg(&db)
        .output()
        .unwrap();
    assert!(output.status.success());
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("tokens: 1"), "{report}");
    assert!(report.contains("cards with rules: 7"), "{report}");

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "DELETE FROM card_translations
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = 900006) AND lang = 'ru'",
        [],
    )
    .unwrap();
    drop(conn);
    assert_ne!(audit_code(&db), 0);
}

#[test]
fn token_without_a_type_does_not_block_the_release() {
    let dir = temp_dir();
    let source = source_db(&dir, true);
    let conn = Connection::open(&source).unwrap();
    conn.execute_batch(
        "UPDATE Cards SET TypeTextId = 9999, AbilityIds = '606:1101' WHERE IsToken = 1",
    )
    .unwrap();
    drop(conn);
    let db = dir.join("cards.db");
    import(&source, &db);
    accept_all_ru(&db);
    assert_eq!(audit_code(&db), 0);
    fs::remove_dir_all(dir).unwrap();
}
