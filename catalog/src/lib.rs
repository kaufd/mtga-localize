use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use engine::{CardRef, Flavor, Lang, Text};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

pub const SCHEMA: &str = include_str!("../schema.sql");
pub const SCHEMA_VERSION: &str = "4";
const SOURCES: [&str; 4] = ["manual", "official", "community", "ai"];

fn invisible(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{FEFF}'
        )
}

fn canonical_rules(rules: &str) -> String {
    rules.chars().filter(|&c| !invisible(c)).collect()
}

fn mention_text(text: &str) -> String {
    let lowered = text
        .to_lowercase()
        .replace(['\u{2019}', '\u{2018}', '`', '\u{00B4}'], "'");
    let without_s = lowered.replace("'s", "");
    let without_comma = without_s.replace(',', " ");
    without_comma
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn mentions_name(rules: &str, name: &str) -> bool {
    let rules = mention_text(rules);
    let name = mention_text(name);
    if name.is_empty() {
        return false;
    }
    if rules.contains(&name) {
        return true;
    }
    let first = name.split_whitespace().next().unwrap_or("");
    first.len() >= 2 && rules.contains(first)
}

fn without_offspring_line(rules: &str) -> Option<String> {
    let mut found = false;
    let kept: Vec<&str> = rules
        .lines()
        .filter(|line| {
            if line.trim_start().starts_with("Offspring ") {
                found = true;
                false
            } else {
                true
            }
        })
        .collect();
    found.then(|| kept.join("\n"))
}

#[derive(Debug)]
pub enum CatalogError {
    Database(rusqlite::Error),
    UnsupportedSchema(String),
    Links(serde_json::Error),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "catalog database error: {error}"),
            Self::UnsupportedSchema(version) => {
                write!(
                    f,
                    "unsupported catalog schema version {version}, expected {SCHEMA_VERSION}: \
                     rebuild the database with builder import"
                )
            }
            Self::Links(error) => write!(f, "catalog link data: {error}"),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::UnsupportedSchema(_) => None,
            Self::Links(error) => Some(error),
        }
    }
}

impl From<rusqlite::Error> for CatalogError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

impl From<serde_json::Error> for CatalogError {
    fn from(error: serde_json::Error) -> Self {
        Self::Links(error)
    }
}

// Place of a card in Arena's mulligan order: by frame when both cards have different known frames,
// otherwise by rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandKey {
    pub frame: Option<i64>,
    pub rank: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecognitionName {
    pub name: String,
    pub type_line: String,
    pub grp_id: u64,
}

// Linked faces from raw_inventory. A face repeating the card's own name is another version of
// the same card, not a visible side; self-links and duplicates are skipped, then the first two stay.
fn load_links(conn: &Connection) -> Result<HashMap<u64, Vec<u64>>, CatalogError> {
    let names: HashMap<u64, String> = conn
        .prepare("SELECT grp_id, original_name FROM cards")?
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get::<_, String>(1)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut rows = conn.prepare("SELECT payload FROM raw_inventory")?;
    let payloads = rows.query_map([], |row| row.get::<_, String>(0))?;
    let mut linked = HashMap::new();
    for payload in payloads {
        let payload = payload?;
        let value: serde_json::Value = serde_json::from_str(&payload)?;
        let Some(grp_id) = value.get("grpId").and_then(serde_json::Value::as_u64) else {
            continue;
        };
        let Some(list) = value.get("linkedFaces").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(source_name) = names.get(&grp_id) else {
            continue;
        };
        let mut faces = Vec::new();
        for part in list.split(',') {
            let Ok(id) = part.trim().parse::<u64>() else {
                continue;
            };
            if id == grp_id || faces.contains(&id) {
                continue;
            }
            let Some(target_name) = names.get(&id) else {
                continue;
            };
            if target_name == source_name {
                continue;
            }
            faces.push(id);
            if faces.len() == 2 {
                break;
            }
        }
        if !faces.is_empty() {
            linked.insert(grp_id, faces);
        }
    }
    Ok(linked)
}

pub struct Catalog {
    conn: Connection,
    // Up to two visible linked sides for each card, read from raw_inventory once at open.
    linked: HashMap<u64, Vec<u64>>,
}

impl Catalog {
    pub fn open(path: &Path) -> Result<Catalog, CatalogError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM metadata WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match version.as_deref() {
            Some(SCHEMA_VERSION) => {
                let linked = load_links(&conn)?;
                Ok(Self { conn, linked })
            }
            other => Err(CatalogError::UnsupportedSchema(
                other.unwrap_or("missing").to_owned(),
            )),
        }
    }

    // Place of every card in Arena's draft order.
    pub fn order(&self) -> Result<HashMap<u64, i64>, CatalogError> {
        let mut rows = self.conn.prepare("SELECT grp_id, draft_order FROM cards")?;
        let order = rows
            .query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(order)
    }

    // Mulligan order keys of every card that has one.
    pub fn hand_keys(&self) -> Result<HashMap<u64, HandKey>, CatalogError> {
        let mut rows = self.conn.prepare(
            "SELECT grp_id, hand_frame, hand_rank FROM cards WHERE hand_rank IS NOT NULL",
        )?;
        let keys = rows
            .query_map([], |row| {
                let key = HandKey {
                    frame: row.get(1)?,
                    rank: row.get(2)?,
                };
                Ok((row.get::<_, i64>(0)? as u64, key))
            })?
            .collect::<Result<_, _>>()?;
        Ok(keys)
    }

    // Names for recognizing a card on screens without log hover. Prints with the same rules, type
    // and cost become one entry, preferring an accepted translation from the best source. Rules
    // that mention the card's own name win over reprinted rules naming another card; a version
    // with an Offspring line wins over its token copy. Remaining rule variants stay only when
    // their type lines tell them apart.
    pub fn recognition_names(&self) -> Result<Vec<RecognitionName>, CatalogError> {
        let mut rank = HashMap::<(i64, String), usize>::new();
        let mut translations = self.conn.prepare(
            "SELECT card_id, original_revision, source FROM card_translations
             WHERE status = 'accepted'",
        )?;
        let mut rows = translations.query([])?;
        while let Some(row) = rows.next()? {
            let card_id: i64 = row.get(0)?;
            let revision: String = row.get(1)?;
            let source: String = row.get(2)?;
            let Some(position) = SOURCES.iter().position(|&s| s == source) else {
                continue;
            };
            rank.entry((card_id, revision))
                .and_modify(|old| *old = (*old).min(position))
                .or_insert(position);
        }

        struct Row {
            grp_id: u64,
            name: String,
            type_line: String,
            rules: String,
            cost: String,
            rank: usize,
        }
        let mut by_name: std::collections::BTreeMap<String, Vec<Row>> = Default::default();
        let mut cards = self.conn.prepare(
            "SELECT id, grp_id, original_name, original_type_line, original_rules,
                    cost, rules_revision FROM cards",
        )?;
        let mut rows = cards.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let revision: String = row.get(6)?;
            let entry = Row {
                grp_id: row.get::<_, i64>(1)? as u64,
                name: row.get(2)?,
                type_line: row.get(3)?,
                rules: row.get(4)?,
                cost: row.get(5)?,
                rank: rank.get(&(id, revision)).copied().unwrap_or(SOURCES.len()),
            };
            by_name.entry(entry.name.clone()).or_default().push(entry);
        }

        let mut out = Vec::new();
        for (name, rows) in by_name {
            let mut by_type: std::collections::BTreeMap<String, Vec<Row>> = Default::default();
            for row in rows {
                by_type.entry(row.type_line.clone()).or_default().push(row);
            }
            let mut groups: std::collections::BTreeMap<(String, String, String), Row> =
                Default::default();
            let mut ambiguous = false;
            for (type_line, type_rows) in by_type {
                let mut by_rules: std::collections::BTreeMap<String, Vec<Row>> = Default::default();
                for row in type_rows {
                    by_rules
                        .entry(canonical_rules(&row.rules))
                        .or_default()
                        .push(row);
                }
                // Keep rule versions that mention the card name when others name another card.
                let mentioned: Vec<String> = by_rules
                    .iter()
                    .filter(|(_, rows)| mentions_name(&rows[0].rules, &name))
                    .map(|(key, _)| key.clone())
                    .collect();
                if !mentioned.is_empty() && mentioned.len() < by_rules.len() {
                    by_rules.retain(|key, _| mentioned.contains(key));
                }
                // A version with an Offspring line is the card; the same rules without it are a token.
                let mut offspring_bases = Vec::new();
                for (key, rows) in &by_rules {
                    if let Some(stripped) = without_offspring_line(&rows[0].rules) {
                        let base = canonical_rules(&stripped);
                        if base != *key && by_rules.contains_key(&base) {
                            offspring_bases.push(base);
                        }
                    }
                }
                for base in offspring_bases {
                    by_rules.remove(&base);
                }
                if by_rules.len() > 1 {
                    ambiguous = true;
                    break;
                }
                for row in by_rules.into_values().flatten() {
                    let key = (
                        canonical_rules(&row.rules),
                        type_line.clone(),
                        row.cost.clone(),
                    );
                    match groups.get(&key) {
                        Some(old) if (old.rank, old.grp_id) <= (row.rank, row.grp_id) => {}
                        _ => {
                            groups.insert(key, row);
                        }
                    }
                }
            }
            if ambiguous {
                continue;
            }
            let mut entries: Vec<Row> = groups.into_values().collect();
            entries.sort_by_key(|r| (r.rank, r.grp_id));
            for row in entries {
                out.push(RecognitionName {
                    name: name.clone(),
                    type_line: row.type_line,
                    grp_id: row.grp_id,
                });
            }
        }
        Ok(out)
    }

    pub fn lookup(&self, card: &CardRef, lang: Lang) -> Result<Option<Text>, CatalogError> {
        let Some(mut text) = self.lookup_card(card.grp_id, lang)? else {
            return Ok(None);
        };
        if card.instance_id == 0
            && let Some(ids) = self.linked.get(&card.grp_id)
        {
            for &id in ids {
                if let Some(mut face) = self.lookup_card(id, lang)? {
                    face.flavor = None;
                    text.faces.push(face);
                }
            }
        }
        Ok(Some(text))
    }

    fn lookup_card(&self, grp_id: u64, lang: Lang) -> Result<Option<Text>, CatalogError> {
        let Some((id, revision, mut text)) = self
            .conn
            .query_row(
                "SELECT id, rules_revision, original_name, original_type_line, original_rules,
                 cost, characteristics FROM cards WHERE grp_id = ?1",
                params![i64::try_from(grp_id).ok()],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        Text {
                            name: row.get(2)?,
                            type_line: row.get(3)?,
                            rules: row.get(4)?,
                            cost: row.get(5)?,
                            characteristics: row.get(6)?,
                            lang: Lang::En,
                            source: "en".into(),
                            flavor: None,
                            faces: Vec::new(),
                        },
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut rules = self.conn.prepare(
            "SELECT name, type_line, rules FROM card_translations
             WHERE card_id = ?1 AND lang = ?2 AND source = ?3
             AND status = 'accepted' AND original_revision = ?4",
        )?;
        for source in SOURCES {
            if let Some(row) = rules
                .query(params![id, lang.code(), source, revision])?
                .next()?
            {
                text.name = row.get(0)?;
                text.type_line = row.get(1)?;
                text.rules = row.get(2)?;
                text.source = source.into();
                text.lang = lang;
                break;
            }
        }
        // Several editions share rules but not quotes, so a quote is shown only for a single edition.
        let edition: Option<(i64, String, Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT id, flavor_text, flavor_attribution, flavor_revision FROM card_editions
                 WHERE card_id = ?1 AND flavor_text IS NOT NULL
                 AND (SELECT COUNT(*) FROM card_editions WHERE card_id = ?1) = 1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        if let Some((edition_id, original, attribution, flavor_revision)) = edition {
            text.flavor = Some(
                match self.select_flavor(edition_id, lang, &flavor_revision)? {
                    Some(flavor) => flavor,
                    None => Flavor {
                        text: original,
                        attribution,
                        lang: Lang::En,
                        source: "en".into(),
                    },
                },
            );
        }
        Ok(Some(text))
    }

    fn select_flavor(
        &self,
        edition_id: i64,
        lang: Lang,
        revision: &str,
    ) -> Result<Option<Flavor>, CatalogError> {
        for source in SOURCES {
            let row: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT text, attribution FROM flavor_texts \
                     WHERE edition_id = ?1 AND lang = ?2 AND source = ?3 \
                       AND status = 'accepted' AND original_revision = ?4",
                    params![edition_id, lang.code(), source, revision],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((text, attribution)) = row {
                return Ok(Some(Flavor {
                    text,
                    attribution,
                    lang,
                    source: source.to_owned(),
                }));
            }
        }
        Ok(None)
    }
}
