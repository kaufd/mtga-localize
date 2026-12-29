use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("fixtures")
}

#[test]
fn imports_fixture_and_preserves_inventory() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mtga-builder-import-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("arena.db");
    let db_path = dir.join("catalog.db");
    assert!(!source_path.exists());
    assert!(!db_path.exists());
    let source = Connection::open(&source_path).unwrap();
    source
        .execute_batch(include_str!("../../fixtures/arena.sql"))
        .unwrap();
    // Rarity comes first, then creatures, then the title; equal cards keep the grpId order.
    source
        .execute_batch(
            "UPDATE Cards SET Order_MythicToCommon = 1, Order_LandLast = 0, Order_ColorOrder = 0,
                Order_CreaturesFirst = 0, Order_CMCWithXLast = 0, Order_Title = 'a';
             UPDATE Cards SET Order_MythicToCommon = 0 WHERE GrpId = 900005;
             UPDATE Cards SET Order_CreaturesFirst = 1 WHERE GrpId = 900001;
             UPDATE Cards SET Order_Title = 'b' WHERE GrpId = 900003;
             UPDATE Cards SET Order_MythicToCommon = 2, Order_LandLast = NULL,
                 Order_CMCWithXLast = NULL WHERE GrpId = 900006;
             INSERT INTO Cards
                (GrpId, TitleId, TypeTextId, ExpansionCode, IsToken, CollectorNumber)
             VALUES (900008, 1001, 9999, 'tfix', 1, '2');",
        )
        .unwrap();
    drop(source);

    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("import")
        .arg(&source_path)
        .arg(&db_path)
        .arg(fixtures().join("scryfall.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "builder import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let conn = Connection::open(&db_path).unwrap();

    let schema_version: String = conn
        .query_row(
            "SELECT value FROM metadata WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(schema_version, "4");
    let order: Vec<i64> = conn
        .prepare("SELECT grp_id FROM cards ORDER BY draft_order")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(order, vec![900005, 900004, 900003, 900001, 900006]);

    let mut statuses = BTreeMap::new();
    let mut stmt = conn
        .prepare("SELECT payload FROM raw_inventory ORDER BY id")
        .unwrap();
    let payloads = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        payloads.len(),
        8,
        "every Arena row must stay in raw_inventory"
    );
    for payload in payloads {
        let value: Value = serde_json::from_str(&payload).unwrap();
        let grp_id = value["grpId"].as_i64().unwrap();
        statuses.insert(grp_id, value["status"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        statuses.keys().copied().collect::<Vec<_>>(),
        vec![
            900001, 900002, 900003, 900004, 900005, 900006, 900007, 900008
        ]
    );
    for imported in [900001, 900003, 900004, 900005, 900006] {
        assert_eq!(statuses[&imported], "imported", "grpId {imported}");
    }
    assert_ne!(statuses[&900002], "imported");
    assert_eq!(statuses[&900008], "token_missing_type");
    assert_ne!(statuses[&900007], "imported");

    let mut cards = BTreeMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT grp_id, version, face, original_name, original_type_line,
                    original_rules, characteristics, rules_revision, hand_frame, hand_rank
             FROM cards ORDER BY grp_id",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    row.get::<_, Option<i64>>(9)?,
                ),
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for (grp_id, row) in rows {
        cards.insert(grp_id, row);
    }
    assert_eq!(
        cards.keys().copied().collect::<Vec<_>>(),
        vec![900001, 900003, 900004, 900005, 900006]
    );

    let archive = &cards[&900001];
    assert_eq!(archive.0, "paper");
    assert_eq!(archive.2, "Fixture Archive");
    assert_eq!(archive.3, "Artifact");
    assert_eq!(archive.4, "When Fixture Archive enters, draw a card.");

    let digital = &cards[&900003];
    assert_eq!(digital.0, "digital");
    assert_eq!(digital.2, "Decimal Seedling");
    assert_eq!(
        digital.4,
        "Create a 1/1 colorless Construct artifact creature token."
    );
    assert_ne!(digital.6, archive.6);

    let front = &cards[&900004];
    assert_eq!(front.2, "Split Front");
    assert_eq!(front.3, "Creature — Knight");
    assert_eq!(front.4, "Front side rules.");
    assert_eq!(front.5, "2/2");
    let back = &cards[&900005];
    assert_eq!(back.2, "Split Back");
    assert_eq!(back.3, "Creature — Spirit");
    assert_eq!(back.4, "Back side rules.");
    assert_eq!(back.5, "3/1");
    let token = &cards[&900006];
    assert_eq!(token.2, "Fixture Token");
    assert_eq!(token.3, "Token Creature — Construct");
    assert_eq!(token.4, "");
    assert_eq!(token.5, "1/1");
    assert_eq!(token.7, None);
    assert_eq!(token.8, None);

    assert!(
        !cards.contains_key(&900002),
        "conflicting edition must not be imported"
    );
    assert!(
        !cards.contains_key(&900007),
        "missing localization must be excluded"
    );
    assert!(
        !cards.contains_key(&900008),
        "token without type must be excluded"
    );

    let editions: Vec<(i64, String, String, Option<String>)> = conn
        .prepare(
            "SELECT c.grp_id, e.edition, e.external_id, e.flavor_text
             FROM card_editions e JOIN cards c ON c.id = e.card_id
             ORDER BY c.grp_id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        editions,
        vec![
            (
                900001,
                "fix".to_owned(),
                "fix-1".to_owned(),
                Some("Every archive keeps a secret.".to_owned())
            ),
            (900003, "fixd".to_owned(), "fixd-3".to_owned(), None),
            (900004, "fix".to_owned(), "fix-4".to_owned(), None),
            (900005, "fix".to_owned(), "fix-4".to_owned(), None),
            (900006, "tfix".to_owned(), "tfix-1".to_owned(), None),
        ]
    );
}

#[test]
fn imports_active_rules_and_normalizes_title() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mtga-builder-active-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("arena.db");
    let db_path = dir.join("catalog.db");
    let source = Connection::open(&source_path).unwrap();
    source
        .execute_batch(include_str!("../../fixtures/arena.sql"))
        .unwrap();
    source
        .execute_batch(
            r#"
            INSERT INTO Localizations_enUS VALUES
                (3001, 1, '<sprite="SpriteSheet_MiscIcons" name="arena_a"><nobr>Active</nobr> <i>Frame</i>'),
                (3002, 1, 'Artifact'),
                (3003, 1, 'Active rules from pair.'),
                (3004, 1, 'Old hidden rules.');
            INSERT INTO Cards
                (GrpId, TitleId, FlavorTextId, TypeTextId, SubtypeTextId, ExpansionCode,
                 CollectorNumber, OldSchoolManaText, AbilityIds, HiddenAbilityIds, TextChangeData)
            VALUES
                (900008, 3001, 0, 3002, 0, 'fix', '8', 'o2',
                 '700:3003', '701:3004', '701:100:700');
            "#,
        )
        .unwrap();
    drop(source);

    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("import")
        .arg(&source_path)
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "builder import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let conn = Connection::open(&db_path).unwrap();
    let (name, rules): (String, String) = conn
        .query_row(
            "SELECT original_name, original_rules FROM cards WHERE grp_id = 900008",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(name, "A-Active Frame");
    assert_eq!(rules, "Active rules from pair.");
    let status: String = conn
        .query_row(
            "SELECT json_extract(payload, '$.status') FROM raw_inventory
             WHERE json_extract(payload, '$.grpId') = 900008",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "imported");
}

#[test]
fn strips_arena_markup_and_ability_level_lines() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mtga-builder-markup-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("arena.db");
    let db_path = dir.join("catalog.db");
    let source = Connection::open(&source_path).unwrap();
    source
        .execute_batch(include_str!("../../fixtures/arena.sql"))
        .unwrap();
    source
        .execute_batch(
            r#"
            INSERT INTO Localizations_enUS VALUES
                (3101, 1, 'Markup Fixture'),
                (3102, 1, 'Artifact Creature — <nobr>Assembly-Worker</nobr>'),
                (3103, 1, 'CLASSLEVEL [2+] [] [Repeated ability text.]'),
                (3104, 1, '{o3}{oW}: Level 2'),
                (3105, 1, 'STATIONLEVEL [12+] [3/5] [Flying] [Lifelink]'),
                (3106, 1, 'STATIONLEVEL [2+] [] [Flying]'),
                (3107, 1, 'LEVEL [3-7] [4/4] [Ability.]'),
                (3108, 1, 'LEVEL [8+] [] [Ability.]');
            INSERT INTO Cards
                (GrpId, TitleId, FlavorTextId, TypeTextId, SubtypeTextId, ExpansionCode,
                 CollectorNumber, OldSchoolManaText, AbilityIds, HiddenAbilityIds, TextChangeData)
            VALUES
                (900009, 3101, 0, 3102, 0, 'fix', '9', 'o2',
                 '710:3103,711:3104,712:3105,713:3106,714:3107,715:3108', '', '');
            "#,
        )
        .unwrap();
    drop(source);

    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("import")
        .arg(&source_path)
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "builder import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let conn = Connection::open(&db_path).unwrap();
    let (type_line, rules): (String, String) = conn
        .query_row(
            "SELECT original_type_line, original_rules FROM cards WHERE grp_id = 900009",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(type_line, "Artifact Creature — Assembly-Worker");
    assert_eq!(
        rules,
        "{3}{W}: Level 2\n12+ — 3/5\n2+\nLEVEL 3-7 — 4/4\nLEVEL 8+"
    );
}

#[test]
fn keys_hand_order_by_frame_cost_and_title() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("mtga-builder-hand-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source_path = dir.join("arena.db");
    let db_path = dir.join("catalog.db");
    let source = Connection::open(&source_path).unwrap();
    source
        .execute_batch(include_str!("../../fixtures/arena.sql"))
        .unwrap();
    // FrameColors: 0 colourless, 1-5 WUBRG, 7 artifact. Order_CMCWithXLast adds 1000 for an X.
    source
        .execute_batch(
            "INSERT INTO Localizations_enUS VALUES
                (4001, 1, 'Apple'), (4002, 1, 'Banana'),
                (4003, 1, '<nobr>Zed-Kin</nobr>'), (4004, 1, 'apple');
             INSERT INTO Cards
                (GrpId, TitleId, TypeTextId, ExpansionCode, FrameColors, Colors,
                 Order_LandLast, Order_CMCWithXLast)
             VALUES
                (910001, 4001, 1002, 'fix', '0', '', 0, 2),
                (910002, 4001, 1002, 'fix', '1', '1', 0, 2),
                (910003, 4001, 1002, 'fix', '5', '5', 0, 2),
                (910004, 4001, 1002, 'fix', '7', '', 0, 2),
                (910005, 4001, 1002, 'fix', '4,5,1', '4,5,1', 0, 2),
                (910006, 4001, 1002, 'fix', '1,2,3,4,5', '2,3,4', 0, 2),
                (910007, 4001, 1002, 'fix', '5', '5', 1, 0),
                (910008, 4002, 1002, 'fix', '2', '2', 0, 1000),
                (910009, 4001, 1002, 'fix', '2', '2', 0, 1),
                (910010, 4003, 1002, 'fix', '2', '2', 0, 1),
                (910011, 4004, 1002, 'fix', '', '', 0, 1),
                (910012, 4001, 1002, 'fix', '2', '2', NULL, 1),
                (910013, 4001, 1002, 'fix', '2', '2', 0, NULL);",
        )
        .unwrap();
    drop(source);

    let output = Command::new(env!("CARGO_BIN_EXE_builder"))
        .arg("import")
        .arg(&source_path)
        .arg(&db_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "builder import failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let conn = Connection::open(&db_path).unwrap();
    let keys: BTreeMap<i64, (Option<i64>, Option<i64>)> = conn
        .prepare("SELECT grp_id, hand_frame, hand_rank FROM cards WHERE grp_id >= 910001")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let frame = |grp_id: i64| keys[&grp_id].0.unwrap();
    let rank = |grp_id: i64| keys[&grp_id].1.unwrap();
    // A colourless frame comes before white, an artifact after green.
    assert!(frame(910001) < frame(910002));
    assert!(frame(910003) < frame(910004));
    // The first colour of the frame counts; a five-colour frame takes the card's lowest colour.
    assert_eq!(frame(910005), 14);
    assert_eq!(frame(910006), 12);
    // A land with a green frame comes before a non-land with a colourless one.
    assert!(frame(910007) < frame(910001));
    assert!(rank(910007) < rank(910009));
    // X counts as zero, so a cost of X comes before 1 whatever the title.
    assert!(rank(910008) < rank(910009));
    // The title keeps its markup and ignores case: `<nobr>` sorts before letters.
    assert!(rank(910010) < rank(910009));
    assert_eq!(rank(910011), rank(910009));
    // A blank frame has no frame but still a rank; a missing order has no rank.
    assert_eq!(keys[&910011].0, None);
    assert_eq!(keys[&910012].1, None);
    assert_eq!(keys[&910013].1, None);
}
