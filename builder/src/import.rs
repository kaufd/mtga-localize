use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};

use crate::normalize;

type Error = Box<dyn std::error::Error>;

const NOTICE: &str = "local prototype only; distribution rights not verified";

#[derive(Default)]
pub struct Report {
    source_version: String,
    total: usize,
    imported: usize,
    without_rules: usize,
    flavors: usize,
    scryfall_matched: usize,
    scryfall_missing: usize,
    excluded: BTreeMap<&'static str, usize>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "source: {}", self.source_version)?;
        writeln!(f, "inventory: {}", self.total)?;
        writeln!(f, "imported: {}", self.imported)?;
        writeln!(f, "imported without rules: {}", self.without_rules)?;
        writeln!(f, "imported flavors: {}", self.flavors)?;
        writeln!(f, "scryfall matched: {}", self.scryfall_matched)?;
        writeln!(f, "scryfall missing: {}", self.scryfall_missing)?;
        for (reason, count) in &self.excluded {
            writeln!(f, "excluded {reason}: {count}")?;
        }
        writeln!(f, "notice: {NOTICE}")
    }
}

struct Row {
    grp_id: i64,
    title_id: i64,
    flavor_id: i64,
    type_id: i64,
    subtype_id: i64,
    set: Option<String>,
    digital_set: Option<String>,
    number: String,
    mana: String,
    power: String,
    toughness: String,
    abilities: String,
    linked_faces: String,
    token: bool,
    primary: bool,
    digital: bool,
    rebalanced: bool,
    draft_order: i64,
}

struct Card {
    name: String,
    type_line: String,
    cost: String,
    rules: String,
    characteristics: String,
}

/// One Scryfall card reduced to the fields compared with Arena: set, collector number, name, faces.
struct Printing {
    set: String,
    number: String,
    name: String,
    faces: Vec<String>,
}

pub fn import(source: &Path, db: &Path, scryfall: Option<&Path>) -> Result<Report, Error> {
    if db.exists() {
        return Err(format!("{} already exists", db.display()).into());
    }
    let src = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version = |kind: &str| -> Result<String, Error> {
        Ok(src.query_row(
            "SELECT Version FROM Versions WHERE Type = ?1",
            [kind],
            |row| row.get(0),
        )?)
    };
    let source_version = format!("Data {} / GRP {}", version("Data")?, version("GRP")?);
    let source_modified = std::fs::metadata(source)?.modified()?;
    let scryfall = scryfall.map(read_scryfall).transpose()?;

    let mut out = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let tx = out.transaction()?;
    tx.execute_batch(catalog::SCHEMA)?;
    let build_date = date(&tx, None)?;
    let source_date = date(&tx, Some(source_modified))?;
    tx.execute(
        "INSERT INTO metadata (key, value) VALUES ('schema_version', ?1),
         ('database_version', ?2), ('build_date', ?3), ('source_date', ?4), ('notice', ?5)",
        params![
            catalog::SCHEMA_VERSION,
            source_version,
            build_date,
            source_date,
            NOTICE
        ],
    )?;
    tx.execute(
        "INSERT INTO languages (code, name) VALUES ('en', 'English'), ('ru', 'Русский')",
        [],
    )?;
    // Snapshot lets prepare find translated cards affected by later glossary edits.
    let (glossary_version, terms) = crate::translate::glossary()?;
    tx.execute(
        "INSERT INTO metadata (key, value) VALUES ('glossary_version', ?1)",
        [&glossary_version],
    )?;
    for (term, translation, context) in &terms {
        tx.execute(
            "INSERT INTO glossary (term, lang, translation, context, version)
             VALUES (?1, 'ru', ?2, ?3, ?4)",
            params![term, translation, context, glossary_version],
        )?;
    }

    let rows = src
        .prepare(
            "SELECT GrpId, TitleId, FlavorTextId, TypeTextId, SubtypeTextId, ExpansionCode,
             DigitalReleaseSet, CollectorNumber, OldSchoolManaText, Power, Toughness, AbilityIds,
             LinkedFaceGrpIds, IsToken, IsPrimaryCard, IsDigitalOnly, IsRebalanced,
             ROW_NUMBER() OVER (ORDER BY Order_MythicToCommon, Order_LandLast, Order_ColorOrder,
             Order_CreaturesFirst, Order_CMCWithXLast, Order_Title, GrpId)
             FROM Cards ORDER BY GrpId",
        )?
        .query_map([], |row| {
            Ok(Row {
                grp_id: row.get(0)?,
                title_id: row.get(1)?,
                flavor_id: row.get(2)?,
                type_id: row.get(3)?,
                subtype_id: row.get(4)?,
                set: row.get(5)?,
                digital_set: row.get(6)?,
                number: row.get(7)?,
                mana: row.get(8)?,
                power: row.get(9)?,
                toughness: row.get(10)?,
                abilities: row.get(11)?,
                linked_faces: row.get(12)?,
                token: row.get(13)?,
                primary: row.get(14)?,
                digital: row.get(15)?,
                rebalanced: row.get(16)?,
                draft_order: row.get(17)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // The audit compares raw_inventory with this count to detect lost rows.
    tx.execute(
        "INSERT INTO metadata (key, value) VALUES ('inventory_size', ?1)",
        [rows.len().to_string()],
    )?;

    let mut loc = src.prepare(
        "SELECT Loc FROM Localizations_enUS WHERE LocId = ?1 AND Formatted = ?2 AND Loc <> ''",
    )?;
    let mut text = |id: i64, formatted: u8| -> Result<Option<String>, Error> {
        Ok(loc
            .query_row(params![id, formatted], |row| row.get(0))
            .optional()?)
    };

    let mut report = Report {
        source_version: source_version.clone(),
        total: rows.len(),
        ..Report::default()
    };
    for row in &rows {
        // Formatted=1 wraps flavor in <i> tags; Formatted=0 is the plain text.
        let flavor = text(row.flavor_id, 0)?;
        let mut status = candidate(row, &mut text)?;
        let mut conflict = false;
        if let (Ok(card), Some(scryfall)) = (&status, &scryfall) {
            let row_set = row.set.as_deref().map(str::to_lowercase);
            if row.linked_faces.trim().is_empty() {
                match scryfall.get(&row.grp_id) {
                    Some(printings)
                        if printings.iter().all(|printing| {
                            Some(printing.set.as_str()) == row_set.as_deref()
                                && printing.number == row.number
                                && printing.name == card.name
                        }) =>
                    {
                        report.scryfall_matched += 1
                    }
                    Some(_) => conflict = true,
                    None => report.scryfall_missing += 1,
                }
            } else {
                let linked = row
                    .linked_faces
                    .split(',')
                    .filter_map(|id| id.trim().parse::<i64>().ok());
                let printings: Vec<&Printing> = std::iter::once(row.grp_id)
                    .chain(linked)
                    .filter_map(|id| scryfall.get(&id))
                    .flatten()
                    .collect();
                if printings.is_empty() {
                    report.scryfall_missing += 1;
                } else if printings.iter().all(|printing| {
                    Some(printing.set.as_str()) == row_set.as_deref()
                        && printing.number == row.number
                        && printing.faces.iter().any(|face| *face == card.name)
                }) {
                    report.scryfall_matched += 1;
                } else {
                    conflict = true;
                }
            }
        }
        if conflict {
            status = Err("scryfall_conflict");
        }
        let payload = json!({
            "grpId": row.grp_id,
            "set": row.set,
            "digitalSet": row.digital_set,
            "number": row.number,
            "token": row.token,
            "primary": row.primary,
            "digital": row.digital,
            "rebalanced": row.rebalanced,
            "linkedFaces": row.linked_faces,
            "hasRules": !row.abilities.trim().is_empty(),
            "hasFlavor": flavor.is_some(),
            "status": status.as_ref().err().copied().unwrap_or("imported"),
        })
        .to_string();
        tx.execute(
            "INSERT INTO raw_inventory (source, source_version, source_date, payload, checksum)
             VALUES ('arena-local', ?1, ?2, ?3, ?4)",
            params![source_version, source_date, payload, revision(&payload)],
        )?;
        let card = match status {
            Ok(card) => card,
            Err(reason) => {
                *report.excluded.entry(reason).or_default() += 1;
                continue;
            }
        };
        let version = match (row.rebalanced, row.digital) {
            (true, _) => "rebalanced",
            (false, true) => "digital",
            _ => "paper",
        };
        let rules_revision = revision(&format!(
            "{}\0{}\0{}\0{}\0{}",
            card.name, card.type_line, card.cost, card.rules, card.characteristics
        ));
        let face = if row.linked_faces.trim().is_empty() {
            String::new()
        } else {
            row.grp_id.to_string()
        };
        tx.execute(
            "INSERT INTO cards (grp_id, version, face, rules_revision, original_name,
             original_type_line, original_rules, cost, characteristics, draft_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                row.grp_id,
                version,
                face,
                rules_revision,
                card.name,
                card.type_line,
                card.rules,
                card.cost,
                card.characteristics,
                row.draft_order
            ],
        )?;
        let card_id = tx.last_insert_rowid();
        report.imported += 1;
        report.without_rules += usize::from(card.rules.is_empty());
        // simplicity: a card without ExpansionCode gets no edition and so no flavor; add one if such cards matter.
        if let Some(set) = &row.set {
            let flavor_revision = flavor.as_deref().map(revision);
            report.flavors += usize::from(flavor.is_some());
            tx.execute(
                "INSERT INTO card_editions (card_id, edition, external_id, flavor_text,
                 flavor_attribution, flavor_revision, provenance)
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, 'arena-local')",
                params![
                    card_id,
                    set,
                    format!("{set}-{}", row.number),
                    flavor,
                    flavor_revision
                ],
            )?;
        }
    }
    tx.commit()?;
    Ok(report)
}

fn candidate(
    row: &Row,
    text: &mut impl FnMut(i64, u8) -> Result<Option<String>, Error>,
) -> Result<Result<Card, &'static str>, Error> {
    if row.token {
        return Ok(Err("token"));
    }
    if row.title_id == 0 || row.type_id == 0 {
        return Ok(Err("missing_title_or_type"));
    }
    let (Some(name), Some(mut type_line)) = (text(row.title_id, 1)?, text(row.type_id, 1)?) else {
        return Ok(Err("missing_text"));
    };
    let name = normalize::title(&name);
    if row.subtype_id != 0 {
        let Some(subtype) = text(row.subtype_id, 1)? else {
            return Ok(Err("missing_text"));
        };
        type_line = format!("{type_line} — {subtype}");
    }
    let type_line = normalize::title(&type_line);
    let Some(cost) = normalize::cost(&row.mana) else {
        return Ok(Err("complex_cost"));
    };
    let mut rules = Vec::new();
    for entry in row.abilities.split(',').filter(|entry| !entry.is_empty()) {
        let Some(loc_id) = entry.split_once(':').and_then(|(_, loc)| loc.parse().ok()) else {
            return Ok(Err("ability_format"));
        };
        let Some(rule) = text(loc_id, 1)? else {
            return Ok(Err("missing_text"));
        };
        if let Some(line) = normalize::rule_line(&rule) {
            rules.push(line);
        }
    }
    let characteristics = if row.power.is_empty() && row.toughness.is_empty() {
        String::new()
    } else {
        format!("{}/{}", row.power, row.toughness)
    };
    Ok(Ok(Card {
        name,
        type_line,
        cost,
        rules: rules.join("\n"),
        characteristics,
    }))
}

fn read_scryfall(path: &Path) -> Result<HashMap<i64, Vec<Printing>>, Error> {
    let cards: Value = serde_json::from_reader(BufReader::new(File::open(path)?))?;
    let mut map: HashMap<i64, Vec<Printing>> = HashMap::new();
    for card in cards
        .as_array()
        .ok_or("scryfall JSON must be an array of cards")?
    {
        if let Some(arena_id) = card["arena_id"].as_i64() {
            let field = |key: &str| card[key].as_str().unwrap_or_default().to_owned();
            let faces = card["card_faces"]
                .as_array()
                .map(|faces| {
                    faces
                        .iter()
                        .filter_map(|face| face["name"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            map.entry(arena_id).or_default().push(Printing {
                set: field("set").to_lowercase(),
                number: field("collector_number"),
                name: field("name"),
                faces,
            });
        }
    }
    Ok(map)
}

/// Stable FNV-1a 64; std's DefaultHasher may change between Rust releases.
fn revision(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// UTC date from SQLite: current date or a modified timestamp.
fn date(conn: &Connection, time: Option<SystemTime>) -> Result<String, Error> {
    match time {
        Some(time) => {
            let seconds = time.duration_since(UNIX_EPOCH)?.as_secs() as i64;
            Ok(conn.query_row("SELECT date(?1, 'unixepoch')", [seconds], |row| row.get(0))?)
        }
        None => Ok(conn.query_row("SELECT date('now')", [], |row| row.get(0))?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn formats_utc_date() {
        let conn = Connection::open_in_memory().unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(1_798_416_000);
        assert_eq!(date(&conn, Some(time)).unwrap(), "2026-12-28");
    }
}
