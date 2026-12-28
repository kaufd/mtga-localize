use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_dir() -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mtga-translations-{}-{id}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn base_db(dir: &Path) -> PathBuf {
    let path = dir.join("cards.db");
    assert!(!path.exists());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../../catalog/schema.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../../fixtures/cards.sql"))
        .unwrap();
    path
}

fn prepare_with(db: &Path, out: &Path, extra: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("prepare")
        .arg(db)
        .arg(out)
        .args(extra)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "prepare failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&fs::read_to_string(out).unwrap()).unwrap()
}

fn prepare(db: &Path, out: &Path) -> Value {
    prepare_with(db, out, &[])
}

fn prepare_unique(db: &Path, out: &Path) -> Value {
    prepare_with(db, out, &["--unique"])
}

fn apply(db: &Path, answers: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("apply")
        .arg(db)
        .arg(answers)
        .args(extra)
        .output()
        .unwrap()
}

fn write_answers(dir: &Path, name: &str, answers: &Value) -> PathBuf {
    let path = dir.join(name);
    assert!(!path.exists());
    fs::write(&path, serde_json::to_vec_pretty(answers).unwrap()).unwrap();
    path
}

fn item_keys(batch: &Value) -> Vec<String> {
    let mut keys: Vec<String> = batch["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["key"].as_str().unwrap().to_owned())
        .collect();
    keys.sort();
    keys
}

fn db_with_duplicate_rules(dir: &Path) -> PathBuf {
    let db = base_db(dir);
    let conn = Connection::open(&db).unwrap();
    for (grp_id, version) in [(402, "digital-2"), (403, "paper")] {
        conn.execute(
            "INSERT INTO cards
                (id, grp_id, version, face, rules_revision, original_name,
                 original_type_line, original_rules, cost, characteristics, draft_order)
             SELECT (SELECT MAX(id) + 1 FROM cards), ?1, ?2, face, rules_revision,
                    original_name, original_type_line, original_rules, cost, characteristics,
                    draft_order
             FROM cards WHERE grp_id = 401",
            params![grp_id, version],
        )
        .unwrap();
    }
    db
}

fn ru_rules(db: &Path, grp_id: i64) -> Vec<(String, String, String)> {
    let conn = Connection::open(db).unwrap();
    conn.prepare(
        "SELECT source, original_revision, rules FROM card_translations
         WHERE card_id = (SELECT id FROM cards WHERE grp_id = ?1)
           AND lang = 'ru' AND status = 'accepted'
           AND original_revision = (SELECT rules_revision FROM cards WHERE grp_id = ?1)
         ORDER BY source, original_revision",
    )
    .unwrap()
    .query_map([grp_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap()
}

fn rules_answer(key: &str, revision: &str, name: &str, type_line: &str, rules: &str) -> Value {
    json!({
        "key": key,
        "revision": revision,
        "provenance": "synthetic-test",
        "name": name,
        "type_line": type_line,
        "rules": rules,
    })
}

fn flavor_answer(key: &str, revision: &str, text: &str, attribution: &str) -> Value {
    json!({
        "key": key,
        "revision": revision,
        "provenance": "synthetic-test",
        "text": text,
        "attribution": attribution,
    })
}

#[test]
fn prepare_includes_glossary_and_current_keys() {
    let dir = temp_dir();
    let db = base_db(&dir);
    let batch = prepare(&db, &dir.join("batch.json"));

    assert_eq!(batch["glossary"]["version"], json!("3"));
    let terms = batch["glossary"]["terms"].as_array().unwrap();
    assert!(
        terms
            .iter()
            .any(|term| term["term"] == "battlefield" && term["translation"] == "поле битвы")
    );
    assert!(
        batch["instructions"]["rules"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert!(
        batch["instructions"]["flavor"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert!(
        batch["answer_format"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert_eq!(batch["glossary_changes"], json!([]));

    // Current accepted Russian rules for other cards are not requested again.
    assert_eq!(
        item_keys(&batch),
        vec![
            "flavor:100",
            "flavor:200",
            "flavor:500",
            "flavor:700",
            "flavor:800",
            "rules:401",
            "rules:501",
        ]
    );
}

#[test]
fn prepare_reports_changed_glossary_and_affected_cards() {
    let dir = temp_dir();
    let db = base_db(&dir);
    let glossary: Value = serde_json::from_str(include_str!("../resources/glossary.json")).unwrap();
    let version = glossary["version"].as_str().unwrap();
    let conn = Connection::open(&db).unwrap();
    for term in glossary["terms"].as_array().unwrap() {
        conn.execute(
            "INSERT INTO glossary (term, lang, translation, context, version)
             VALUES (?1, 'ru', ?2, ?3, ?4)",
            params![
                term["term"].as_str().unwrap(),
                term["translation"].as_str().unwrap(),
                term["context"].as_str().unwrap(),
                version,
            ],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO metadata (key, value) VALUES ('glossary_version', ?1)",
        [version],
    )
    .unwrap();
    conn.execute(
        "UPDATE glossary SET translation = 'устаревшее волшебство'
         WHERE lang = 'ru' AND term = 'sorcery'",
        [],
    )
    .unwrap();
    drop(conn);

    let batch = prepare(&db, &dir.join("changed.json"));
    assert_eq!(batch["glossary_snapshot"], json!(version));
    assert_eq!(batch["glossary"], glossary);
    assert_eq!(batch["glossary_changes"], json!(["sorcery"]));
    assert!(
        batch["glossary_review"]
            .as_array()
            .unwrap()
            .contains(&json!("rules:300"))
    );
}

#[test]
fn apply_rules_and_flavor_removes_them_from_next_prepare() {
    let dir = temp_dir();
    let db = base_db(&dir);
    let answers = json!([
        rules_answer(
            "rules:401",
            "d2",
            "Цифровая карта",
            "Мгновенное заклинание",
            "Цифровые правила версии 2.",
        ),
        flavor_answer("flavor:200", "m1", "Синтетическая цитата.", "Автор"),
    ]);
    let output = apply(&db, &write_answers(&dir, "answers.json", &answers), &[]);
    assert!(
        output.status.success(),
        "apply failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );

    let conn = Connection::open(&db).unwrap();
    let status: String = conn
        .query_row(
            "SELECT status FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 401)
               AND lang = 'ru' AND source = 'ai' AND original_revision = 'd2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "accepted");
    let flavor_source: String = conn
        .query_row(
            "SELECT source FROM flavor_texts
             WHERE edition_id = 2 AND lang = 'ru' AND original_revision = 'm1'
               AND status = 'accepted'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(flavor_source, "ai");
    drop(conn);

    let next = prepare(&db, &dir.join("next.json"));
    let keys = item_keys(&next);
    assert!(!keys.contains(&"rules:401".to_owned()));
    assert!(!keys.contains(&"flavor:200".to_owned()));
    assert!(keys.contains(&"rules:501".to_owned()));
}

#[test]
fn stale_revision_rolls_back_and_reapply_skips_without_losing_valid_answer() {
    let dir = temp_dir();
    let db = base_db(&dir);
    let answers = json!([
        rules_answer(
            "rules:501",
            "f2",
            "Двуликая",
            "Существо",
            "Правила обратной стороны.",
        ),
        rules_answer(
            "rules:401",
            "old",
            "Цифровая карта",
            "Мгновенное заклинание",
            "Старые правила.",
        ),
    ]);
    let path = write_answers(&dir, "answers.json", &answers);

    let failed = apply(&db, &path, &[]);
    assert!(!failed.status.success());
    let conn = Connection::open(&db).unwrap();
    let valid_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 501) AND lang = 'ru'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(valid_rows, 0);
    let stale_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 401)
               AND original_revision = 'old'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale_rows, 0);
    drop(conn);

    let reapplied = apply(&db, &path, &["--reapply"]);
    assert!(
        reapplied.status.success(),
        "reapply failed: {}",
        String::from_utf8_lossy(&reapplied.stdout)
    );
    assert!(
        String::from_utf8_lossy(&reapplied.stdout).contains("skipped rules:401"),
        "stdout: {}",
        String::from_utf8_lossy(&reapplied.stdout)
    );
    let conn = Connection::open(&db).unwrap();
    let (source, status): (String, String) = conn
        .query_row(
            "SELECT source, status FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 501)
               AND lang = 'ru' AND original_revision = 'f2'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((source.as_str(), status.as_str()), ("ai", "accepted"));
    let stale_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 401)
               AND original_revision = 'old'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale_rows, 0);
}

#[test]
fn source_is_operator_controlled_and_manual_is_protected() {
    let dir = temp_dir();
    let db = base_db(&dir);

    let mut spoof = rules_answer(
        "rules:501",
        "f2",
        "Двуликая",
        "Существо",
        "Правила обратной стороны.",
    );
    spoof["source"] = json!("manual");
    let output = apply(
        &db,
        &write_answers(&dir, "spoof.json", &json!([spoof])),
        &[],
    );
    assert!(!output.status.success(), "source spoof must be rejected");
    let conn = Connection::open(&db).unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 501) AND lang = 'ru'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    drop(conn);

    let ai = json!([rules_answer(
        "rules:100",
        "r1",
        "Машинный перевод",
        "Мгновенное заклинание",
        "Правила от ИИ.",
    )]);
    let output = apply(&db, &write_answers(&dir, "ai.json", &ai), &[]);
    assert!(
        output.status.success(),
        "apply failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let conn = Connection::open(&db).unwrap();
    let manual: (String, String, String) = conn
        .query_row(
            "SELECT name, type_line, rules FROM card_translations
             WHERE card_id = 1 AND lang = 'ru' AND source = 'manual'
               AND original_revision = 'r1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        manual,
        (
            "Приоритет (вручную)".to_owned(),
            "Мгновенное заклинание".to_owned(),
            "Русские правила: ручная правка.".to_owned(),
        )
    );
    let ai_row: (String, String) = conn
        .query_row(
            "SELECT name, rules FROM card_translations
             WHERE card_id = 1 AND lang = 'ru' AND source = 'ai'
               AND original_revision = 'r1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        ai_row,
        ("Машинный перевод".to_owned(), "Правила от ИИ.".to_owned(),)
    );
    drop(conn);

    let manual_answer = json!([rules_answer(
        "rules:100",
        "r1",
        "Ручная правка",
        "Мгновенное заклинание",
        "Обновлённые русские правила.",
    )]);
    let output = apply(
        &db,
        &write_answers(&dir, "manual.json", &manual_answer),
        &["--source", "manual"],
    );
    assert!(
        output.status.success(),
        "manual apply failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let conn = Connection::open(&db).unwrap();
    let row: (String, String) = conn
        .query_row(
            "SELECT name, rules FROM card_translations
             WHERE card_id = 1 AND lang = 'ru' AND source = 'manual'
               AND original_revision = 'r1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "Ручная правка".to_owned(),
            "Обновлённые русские правила.".to_owned(),
        )
    );
    let ai_row: (String, String) = conn
        .query_row(
            "SELECT name, rules FROM card_translations
             WHERE card_id = 1 AND lang = 'ru' AND source = 'ai'
               AND original_revision = 'r1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        ai_row,
        ("Машинный перевод".to_owned(), "Правила от ИИ.".to_owned(),)
    );
}

#[test]
fn broken_mana_and_numbers_are_rejected() {
    let dir = temp_dir();
    let db = base_db(&dir);
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE cards SET original_rules = 'Add {G} and draw 2 cards.'
         WHERE grp_id = 501",
        [],
    )
    .unwrap();
    drop(conn);

    let bad_mana = json!([rules_answer(
        "rules:501",
        "f2",
        "Двуликая",
        "Существо",
        "Добавьте {U} и возьмите 2 карты.",
    )]);
    let output = apply(&db, &write_answers(&dir, "mana.json", &bad_mana), &[]);
    assert!(
        !output.status.success(),
        "changed mana symbol must be rejected"
    );
    let conn = Connection::open(&db).unwrap();
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 501) AND lang = 'ru'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    drop(conn);

    let bad_numbers = json!([rules_answer(
        "rules:401",
        "d2",
        "Цифровая карта",
        "Мгновенное заклинание",
        "Цифровые правила версии 3.",
    )]);
    let output = apply(&db, &write_answers(&dir, "numbers.json", &bad_numbers), &[]);
    assert!(!output.status.success(), "changed number must be rejected");
    let conn = Connection::open(&db).unwrap();
    let status: String = conn
        .query_row(
            "SELECT status FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 401)
               AND lang = 'ru' AND source = 'ai' AND original_revision = 'd2'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "pending");
}

#[test]
fn unique_batch_applies_duplicate_pair_without_touching_other_version() {
    let dir = temp_dir();
    let db = db_with_duplicate_rules(&dir);
    let batch_path = dir.join("unique-batch.json");
    let batch = prepare_unique(&db, &batch_path);
    let keys = item_keys(&batch);
    assert_eq!(
        keys.iter()
            .filter(|key| key.as_str() == "rules:401")
            .count(),
        1
    );
    assert!(!keys.contains(&"rules:402".to_owned()));
    assert_eq!(
        keys.iter()
            .filter(|key| key.as_str() == "rules:403")
            .count(),
        1
    );

    let answers = json!([rules_answer(
        "rules:401",
        "d2",
        "Цифровая карта",
        "Мгновенное заклинание",
        "Цифровые правила версии 2.",
    )]);
    let answer_path = write_answers(&dir, "unique-answers.json", &answers);
    let batch_arg = batch_path.to_str().unwrap();

    let refused = apply(
        &db,
        &answer_path,
        &["--source", "manual", "--batch", batch_arg],
    );
    assert!(!refused.status.success(), "--batch must be AI only");
    assert!(ru_rules(&db, 401).is_empty());
    assert!(ru_rules(&db, 402).is_empty());
    assert!(ru_rules(&db, 403).is_empty());

    let applied = apply(&db, &answer_path, &["--batch", batch_arg]);
    assert!(
        applied.status.success(),
        "batch apply failed: {}",
        String::from_utf8_lossy(&applied.stdout)
    );
    let expected = vec![(
        "ai".to_owned(),
        "d2".to_owned(),
        "Цифровые правила версии 2.".to_owned(),
    )];
    assert_eq!(ru_rules(&db, 401), expected);
    assert_eq!(ru_rules(&db, 402), expected);
    assert!(ru_rules(&db, 403).is_empty());

    let repeated = apply(&db, &answer_path, &["--batch", batch_arg]);
    assert!(
        repeated.status.success(),
        "repeated batch apply failed: {}",
        String::from_utf8_lossy(&repeated.stdout)
    );
    assert_eq!(ru_rules(&db, 401), expected);
    assert_eq!(ru_rules(&db, 402), expected);
    assert!(ru_rules(&db, 403).is_empty());
}

#[test]
fn batch_apply_rejects_duplicate_changed_after_prepare() {
    let dir = temp_dir();
    let db = db_with_duplicate_rules(&dir);
    let batch_path = dir.join("unique-batch.json");
    prepare_unique(&db, &batch_path);
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE cards SET rules_revision = 'changed' WHERE grp_id = 402",
        [],
    )
    .unwrap();
    drop(conn);

    let answers = json!([rules_answer(
        "rules:401",
        "d2",
        "Цифровая карта",
        "Мгновенное заклинание",
        "Цифровые правила версии 2.",
    )]);
    let answer_path = write_answers(&dir, "changed-answers.json", &answers);
    let output = apply(
        &db,
        &answer_path,
        &["--batch", batch_path.to_str().unwrap()],
    );
    assert!(
        !output.status.success(),
        "changed duplicate must block apply"
    );
    assert!(ru_rules(&db, 401).is_empty());
    assert!(ru_rules(&db, 402).is_empty());
    assert!(ru_rules(&db, 403).is_empty());
}

#[test]
fn batch_apply_preserves_manual_translation_added_after_prepare() {
    let dir = temp_dir();
    let db = db_with_duplicate_rules(&dir);
    let batch_path = dir.join("unique-batch.json");
    prepare_unique(&db, &batch_path);
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO card_translations
            (card_id, lang, name, type_line, rules, source, original_revision, status, provenance)
         SELECT id, 'ru', 'Ручной перевод', 'Мгновенное заклинание',
                'Ручные правила версии 2.', 'manual', 'd2', 'accepted', 'synthetic manual'
         FROM cards WHERE grp_id = 402",
        [],
    )
    .unwrap();
    drop(conn);

    let answers = json!([rules_answer(
        "rules:401",
        "d2",
        "Цифровая карта",
        "Мгновенное заклинание",
        "Цифровые правила версии 2.",
    )]);
    let answer_path = write_answers(&dir, "manual-answers.json", &answers);
    let output = apply(
        &db,
        &answer_path,
        &["--batch", batch_path.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "batch apply failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        ru_rules(&db, 401),
        vec![(
            "ai".to_owned(),
            "d2".to_owned(),
            "Цифровые правила версии 2.".to_owned(),
        )]
    );
    assert_eq!(
        ru_rules(&db, 402),
        vec![(
            "manual".to_owned(),
            "d2".to_owned(),
            "Ручные правила версии 2.".to_owned(),
        )]
    );
    assert!(ru_rules(&db, 403).is_empty());
    let manual_name: String = Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT name FROM card_translations
             WHERE card_id = (SELECT id FROM cards WHERE grp_id = 402)
               AND lang = 'ru' AND source = 'manual'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(manual_name, "Ручной перевод");
}
