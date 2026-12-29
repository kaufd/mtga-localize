use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;

use catalog::Catalog;
use engine::{CardRef, Lang};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

type Error = Box<dyn std::error::Error>;

#[derive(Default)]
pub struct Audit {
    database_version: String,
    source_date: String,
    build_date: String,
    inventory: usize,
    tokens: usize,
    // Tokens Arena names no type for: not imported, so not a missing translation.
    untyped_tokens: usize,
    with_rules: usize,
    translated: BTreeMap<String, usize>,
    missing: BTreeMap<String, usize>,
    without_rules: usize,
    flavors: usize,
    flavors_shown: usize,
    flavors_ru: usize,
}

impl Audit {
    /// Release needs a non-empty rules set with current ru for every card that has rules.
    pub fn passed(&self) -> bool {
        self.with_rules > 0 && self.missing.is_empty()
    }
}

impl fmt::Display for Audit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let translated: usize = self.translated.values().sum();
        writeln!(f, "database: {}", self.database_version)?;
        writeln!(f, "source date: {}", self.source_date)?;
        writeln!(f, "build date: {}", self.build_date)?;
        writeln!(f, "inventory: {}", self.inventory)?;
        writeln!(f, "tokens: {}", self.tokens)?;
        writeln!(
            f,
            "tokens without a type, not imported: {}",
            self.untyped_tokens
        )?;
        writeln!(f, "cards with rules: {}", self.with_rules)?;
        writeln!(f, "ru rules: {translated}/{}", self.with_rules)?;
        for (source, count) in &self.translated {
            writeln!(f, "  source {source}: {count}")?;
        }
        for (status, count) in &self.missing {
            writeln!(f, "missing ru rules, {status}: {count}")?;
        }
        writeln!(f, "cards without rules: {}", self.without_rules)?;
        writeln!(f, "flavors en: {}", self.flavors)?;
        writeln!(f, "flavors shown: {}", self.flavors_shown)?;
        writeln!(f, "flavors ru: {}", self.flavors_ru)?;
        writeln!(f, "result: {}", if self.passed() { "PASS" } else { "FAIL" })
    }
}

pub fn audit(path: &Path) -> Result<Audit, Error> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(format!("integrity_check: {integrity}").into());
    }
    if conn.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err("foreign_key_check reports violations".into());
    }
    let meta = |key: &str| -> Result<String, Error> {
        conn.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?
        .ok_or_else(|| format!("metadata {key} missing: rebuild with current import").into())
    };
    let catalog = Catalog::open(path)?;
    let mut audit = Audit {
        database_version: meta("database_version")?,
        source_date: meta("source_date")?,
        build_date: meta("build_date")?,
        inventory: meta("inventory_size")?.parse()?,
        ..Audit::default()
    };

    let cards: HashSet<i64> = conn
        .prepare("SELECT grp_id FROM cards")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let payloads: Vec<String> = conn
        .prepare("SELECT payload FROM raw_inventory")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if payloads.len() != audit.inventory {
        return Err(format!(
            "raw_inventory has {} rows, metadata inventory_size is {}",
            payloads.len(),
            audit.inventory
        )
        .into());
    }

    let mut seen = HashSet::new();
    for payload in &payloads {
        let item: Value = serde_json::from_str(payload)?;
        let (Some(grp_id), Some(token), Some(has_rules), Some(has_flavor), Some(status)) = (
            item["grpId"].as_i64(),
            item["token"].as_bool(),
            item["hasRules"].as_bool(),
            item["hasFlavor"].as_bool(),
            item["status"].as_str(),
        ) else {
            return Err("inventory lacks grpId/token/hasRules/hasFlavor/status: rebuild with current import".into());
        };
        if !seen.insert(grp_id) {
            return Err(format!("duplicate grpId {grp_id} in raw_inventory").into());
        }
        let imported = status == "imported";
        if imported != cards.contains(&grp_id) {
            return Err(format!("grpId {grp_id}: status {status} disagrees with cards").into());
        }
        audit.tokens += usize::from(token);
        if status == "token_missing_type" {
            audit.untyped_tokens += 1;
            continue;
        }
        audit.flavors += usize::from(has_flavor);
        let text = if imported {
            let card = CardRef {
                instance_id: 0,
                grp_id: u64::try_from(grp_id)?,
            };
            catalog.lookup(&card, Lang::Ru)?
        } else {
            None
        };
        if let Some(flavor) = text.as_ref().and_then(|text| text.flavor.as_ref()) {
            audit.flavors_shown += 1;
            audit.flavors_ru += usize::from(flavor.lang == Lang::Ru);
        }
        if !has_rules {
            audit.without_rules += 1;
            continue;
        }
        audit.with_rules += 1;
        match text {
            Some(text)
                if text.lang == Lang::Ru
                    && (crate::translate::untranslated(&text.type_line)
                        || crate::translate::untranslated(&text.rules)) =>
            {
                *audit.missing.entry("english_text".into()).or_default() += 1
            }
            Some(text) if text.lang == Lang::Ru => {
                *audit.translated.entry(text.source).or_default() += 1
            }
            Some(_) => *audit.missing.entry("untranslated".into()).or_default() += 1,
            None => *audit.missing.entry(status.to_owned()).or_default() += 1,
        }
    }
    if !cards.is_subset(&seen) {
        return Err("cards contain grpId missing from raw_inventory".into());
    }
    Ok(audit)
}
