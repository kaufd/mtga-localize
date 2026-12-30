use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use catalog::{Catalog, SCHEMA_VERSION};
use engine::{CardRef, Lang};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

type Error = Box<dyn std::error::Error>;
type GlossaryRows = Vec<(String, String, String)>;
type ApplyIssues = Vec<String>;
type ApplyResult = Result<(usize, ApplyIssues), ApplyIssues>;

const GLOSSARY: &str = include_str!("../resources/glossary.json");
const RULES_INSTRUCTION: &str = "Переведи название, строку типа и правила карты на русский. \
Точность формулировок важнее стиля. Сохрани игровые символы {…} в том же порядке, все числа, \
знаки (+, −, /), переменные X, пояснения в скобках и деление на строки. Используй глоссарий. \
Не добавляй текст, которого нет в оригинале.";
const FLAVOR_INSTRUCTION: &str = "Переведи художественный текст на русский литературно. \
Сохрани стиль, имена собственные, атрибуцию, числа и деление на строки. \
Не добавляй текст, которого нет в оригинале.";
const ANSWER_FORMAT: &str = "JSON array; rules: {key, revision, provenance, name, type_line, \
rules}; flavor: {key, revision, provenance, text, attribution}";

/// Source block of a card's rules; equal blocks can share one AI translation.
#[derive(PartialEq, Eq, Hash)]
struct RulesBlock {
    revision: String,
    version: String,
    name: String,
    type_line: String,
    rules: String,
    cost: String,
    characteristics: String,
}

const BLOCK_COLUMNS: &str = "rules_revision, version, original_name, original_type_line, \
original_rules, cost, characteristics";

fn read_block(row: &rusqlite::Row, start: usize) -> rusqlite::Result<RulesBlock> {
    Ok(RulesBlock {
        revision: row.get(start)?,
        version: row.get(start + 1)?,
        name: row.get(start + 2)?,
        type_line: row.get(start + 3)?,
        rules: row.get(start + 4)?,
        cost: row.get(start + 5)?,
        characteristics: row.get(start + 6)?,
    })
}

fn rules_block(tx: &Connection, grp_id: i64) -> Result<Option<(i64, RulesBlock)>, Error> {
    Ok(tx
        .query_row(
            &format!("SELECT id, {BLOCK_COLUMNS} FROM cards WHERE grp_id = ?1"),
            [grp_id],
            |row| Ok((row.get(0)?, read_block(row, 1)?)),
        )
        .optional()?)
}

/// Glossary version and (term, ru translation, context) rows from the single JSON source.
pub fn glossary() -> Result<(String, GlossaryRows), Error> {
    let value: Value = serde_json::from_str(GLOSSARY)?;
    let field = |item: &Value, key: &str| {
        item[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("glossary.json: {key} missing"))
    };
    let terms = value["terms"]
        .as_array()
        .ok_or("glossary.json: terms missing")?
        .iter()
        .map(|item| -> Result<_, Error> {
            Ok((
                field(item, "term")?,
                field(item, "translation")?,
                field(item, "context")?,
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok((field(&value, "version")?, terms))
}

/// Writes a batch of cards and quotes for which the catalog currently shows no ru text,
/// plus keys of translated cards that use glossary terms changed since import.
/// With `unique`, cards with an identical rules block share one item; the rest are listed
/// in `duplicates` for `apply --batch`.
pub fn prepare(db: &Path, out: &Path, unique: bool) -> Result<usize, Error> {
    let catalog = Catalog::open(db)?;
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let meta = |key: &str| -> Result<Option<String>, Error> {
        Ok(conn
            .query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    };
    let database_version = meta("database_version")?.ok_or("metadata database_version missing")?;
    let snapshot = meta("glossary_version")?;
    let (glossary_version, current) = glossary()?;
    let mut changed = Vec::new();
    if snapshot.is_some() {
        let stored: HashMap<String, String> = conn
            .prepare("SELECT term, translation FROM glossary WHERE lang = 'ru'")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let current: HashMap<&str, &str> = current
            .iter()
            .map(|(term, translation, _)| (term.as_str(), translation.as_str()))
            .collect();
        for (term, translation) in &stored {
            if current.get(term.as_str()) != Some(&translation.as_str()) {
                changed.push(term.clone());
            }
        }
        for term in current.keys().filter(|term| !stored.contains_key(**term)) {
            changed.push(term.to_string());
        }
        changed.sort();
    }
    // lookup shows a quote only for a single edition, so this subquery then has exactly one row.
    let rows = conn
        .prepare(&format!(
            "SELECT grp_id, {BLOCK_COLUMNS},
             (SELECT flavor_revision FROM card_editions WHERE card_id = cards.id)
             FROM cards ORDER BY grp_id"
        ))?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                read_block(row, 1)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut items = Vec::new();
    let mut review = Vec::new();
    let mut canonical: HashMap<RulesBlock, String> = HashMap::new();
    let mut duplicates: HashMap<String, Vec<String>> = HashMap::new();
    for (grp_id, block, flavor_revision) in rows {
        let card = CardRef {
            instance_id: 0,
            grp_id: u64::try_from(grp_id)?,
        };
        let Some(text) = catalog.lookup(&card, Lang::Ru)? else {
            continue;
        };
        let translated = usable_ru(&text);
        let key = format!("rules:{grp_id}");
        if translated {
            if !changed.is_empty() {
                let words = words(&format!("{}\n{}", block.type_line, block.rules));
                if changed.iter().any(|term| uses(&words, term)) {
                    review.push(key);
                }
            }
        } else if let Some(first) = unique.then(|| canonical.get(&block)).flatten() {
            duplicates.entry(first.clone()).or_default().push(key);
        } else {
            items.push(json!({
                "key": &key,
                "revision": &block.revision,
                "name": &block.name,
                "type_line": &block.type_line,
                "rules": &block.rules,
            }));
            if unique {
                canonical.insert(block, key);
            }
        }
        if let (Some(flavor), Some(flavor_revision)) = (&text.flavor, flavor_revision)
            && flavor.lang != Lang::Ru
        {
            items.push(json!({
                "key": format!("flavor:{grp_id}"),
                "revision": flavor_revision,
                "text": flavor.text,
                "attribution": flavor.attribution,
            }));
        }
    }
    let count = items.len();
    let mut batch = json!({
        "database_version": database_version,
        "instructions": { "rules": RULES_INSTRUCTION, "flavor": FLAVOR_INSTRUCTION },
        "answer_format": ANSWER_FORMAT,
        "glossary": serde_json::from_str::<Value>(GLOSSARY)?,
        "glossary_version": glossary_version,
        "glossary_snapshot": snapshot.unwrap_or_else(|| "missing".into()),
        "glossary_changes": changed,
        "glossary_review": review,
        "items": items,
    });
    if unique {
        batch["duplicates"] = json!(duplicates);
    }
    serde_json::to_writer_pretty(File::create_new(out)?, &batch)?;
    Ok(count)
}

/// Same check as audit's english_text: a chosen ru that is still English is not usable.
fn usable_ru(text: &engine::Text) -> bool {
    text.lang == Lang::Ru && !untranslated(&text.type_line) && !untranslated(&text.rules)
}

fn translated(catalog: &Catalog, grp_id: u64) -> Result<bool, Error> {
    let card = CardRef {
        instance_id: 0,
        grp_id,
    };
    Ok(catalog
        .lookup(&card, Lang::Ru)?
        .is_some_and(|text| usable_ru(&text)))
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whole-word, case-insensitive match of any `/`-separated variant, e.g. `tap / untap`.
fn uses(words: &[String], term: &str) -> bool {
    term.split('/').any(|variant| {
        let variant = self::words(variant);
        !variant.is_empty() && words.windows(variant.len()).any(|window| window == variant)
    })
}

enum Outcome {
    Applied,
    /// The card or its revision is gone or changed; `--reapply` may skip it.
    Stale(String),
    Rejected(Vec<String>),
}

/// Applies all answers in one transaction, or nothing if any answer has an issue.
/// The source comes only from the operator; with `reapply` stale answers are skipped and reported.
/// With `batch` (ai only, no reapply) each applied canonical answer is copied to its duplicates.
pub fn apply(
    db: &Path,
    answers: &Path,
    source: &str,
    reapply: bool,
    batch: Option<&Path>,
) -> Result<ApplyResult, Error> {
    let answers: Value = serde_json::from_reader(BufReader::new(File::open(answers)?))?;
    let answers = answers.as_array().ok_or("answers JSON must be an array")?;
    let mut conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let version: String = conn.query_row(
        "SELECT value FROM metadata WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    )?;
    if version != SCHEMA_VERSION {
        return Err(catalog::CatalogError::UnsupportedSchema(version).into());
    }
    let mut batch_keys = HashSet::new();
    let mut duplicates: HashMap<String, Vec<String>> = HashMap::new();
    // Keys from `duplicates` whose card already shows a usable ru, checked before writing.
    let mut has_ru = HashSet::new();
    if let Some(path) = batch {
        if source != "ai" || reapply {
            return Err("--batch is only for --source ai without --reapply".into());
        }
        let batch: Value = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        let items = batch["items"].as_array().ok_or("batch has no items")?;
        batch_keys.extend(
            items
                .iter()
                .filter_map(|item| item["key"].as_str().map(str::to_owned)),
        );
        duplicates = serde_json::from_value(batch["duplicates"].clone())
            .map_err(|_| "batch was not prepared with --unique")?;
        let catalog = Catalog::open(db)?;
        for key in duplicates.values().flatten() {
            if let Some(grp_id) = key.strip_prefix("rules:").and_then(|id| id.parse().ok())
                && translated(&catalog, grp_id)?
            {
                has_ru.insert(key.clone());
            }
        }
    }
    let tx = conn.transaction()?;
    let mut issues = Vec::new();
    let mut skipped = Vec::new();
    let mut applied = 0;
    let mut seen = HashSet::new();
    for answer in answers {
        let key = answer["key"].as_str().unwrap_or("<no key>");
        if !seen.insert(key) {
            issues.push(format!("{key}: duplicate answer"));
            continue;
        }
        if batch.is_some() && !batch_keys.contains(key) {
            issues.push(format!("{key}: key is not an item of the batch"));
            continue;
        }
        if answer
            .get("source")
            .is_some_and(|value| value.as_str() != Some(source))
        {
            issues.push(format!(
                "{key}: source in JSON differs from --source {source}"
            ));
            continue;
        }
        match apply_one(&tx, answer, source)? {
            Outcome::Applied => {
                applied += 1;
                for other in duplicates.get(key).into_iter().flatten() {
                    match copy_rules(&tx, &has_ru, answer, key, other)? {
                        Ok(None) => applied += 1,
                        Ok(Some(note)) => skipped.push(note),
                        Err(issue) => issues.push(issue),
                    }
                }
            }
            Outcome::Stale(reason) if reapply => skipped.push(format!("{key}: {reason}")),
            Outcome::Stale(reason) => issues.push(format!("{key}: {reason}")),
            Outcome::Rejected(reasons) => {
                issues.extend(reasons.into_iter().map(|reason| format!("{key}: {reason}")))
            }
        }
    }
    if !issues.is_empty() {
        return Ok(Err(issues));
    }
    tx.commit()?;
    Ok(Ok((applied, skipped)))
}

/// Upserts the ru rules row of one source; rows of other sources are never touched.
fn insert_rules(
    tx: &Transaction,
    card_id: i64,
    answer: &Value,
    source: &str,
    revision: &str,
    provenance: &str,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO card_translations (card_id, lang, name, type_line, rules, source,
         original_revision, status, provenance)
         VALUES (?1, 'ru', ?2, ?3, ?4, ?5, ?6, 'accepted', ?7)
         ON CONFLICT (card_id, lang, source, original_revision) DO UPDATE SET
         name = excluded.name, type_line = excluded.type_line, rules = excluded.rules,
         status = excluded.status, provenance = excluded.provenance",
        params![
            card_id,
            answer["name"].as_str(),
            answer["type_line"].as_str(),
            answer["rules"].as_str(),
            source,
            revision,
            provenance
        ],
    )?;
    Ok(())
}

/// Copies an applied canonical ai answer to a card listed in the batch `duplicates`.
/// Returns an issue, or a skip note when the card already shows a usable ru text.
fn copy_rules(
    tx: &Transaction,
    has_ru: &HashSet<String>,
    answer: &Value,
    canonical: &str,
    other: &str,
) -> Result<Result<Option<String>, String>, Error> {
    let grp_id = |key: &str| key.strip_prefix("rules:")?.parse::<i64>().ok();
    let (Some(canonical_id), Some(other_id)) = (grp_id(canonical), grp_id(other)) else {
        return Ok(Err(format!("{other}: not a rules key")));
    };
    let (Some((_, expected)), Some((card_id, block))) =
        (rules_block(tx, canonical_id)?, rules_block(tx, other_id)?)
    else {
        return Ok(Err(format!("{other}: card is missing")));
    };
    if block != expected {
        return Ok(Err(format!(
            "{other}: source block differs from {canonical}"
        )));
    }
    if has_ru.contains(other) {
        return Ok(Ok(Some(format!("{other}: already has ru"))));
    }
    let provenance = format!(
        "{}; copied from {canonical}",
        answer["provenance"].as_str().unwrap_or_default()
    );
    insert_rules(tx, card_id, answer, "ai", &block.revision, &provenance)?;
    Ok(Ok(None))
}

fn apply_one(tx: &Transaction, answer: &Value, source: &str) -> Result<Outcome, Error> {
    let field = |name: &str| answer[name].as_str();
    let rejected = |reason: &str| Ok(Outcome::Rejected(vec![reason.to_owned()]));
    let (Some(key), Some(revision), Some(provenance)) =
        (field("key"), field("revision"), field("provenance"))
    else {
        return rejected("key, revision and provenance are required");
    };
    let Some((kind, grp_id)) = key
        .split_once(':')
        .and_then(|(kind, id)| Some((kind, id.parse::<i64>().ok()?)))
    else {
        return rejected("key must be rules:<grpId> or flavor:<grpId>");
    };
    let mut issues = Vec::new();
    match kind {
        "rules" => {
            let Some((card_id, block)) = rules_block(tx, grp_id)? else {
                return Ok(Outcome::Stale("card is missing".into()));
            };
            if revision != block.revision {
                return Ok(Outcome::Stale(format!(
                    "stale revision {revision}, current {}",
                    block.revision
                )));
            }
            let (Some(t_name), Some(t_type), Some(t_rules)) =
                (field("name"), field("type_line"), field("rules"))
            else {
                return rejected("name, type_line and rules are required");
            };
            for (part, original, translated) in [
                ("name", &block.name, t_name),
                ("type_line", &block.type_line, t_type),
                ("rules", &block.rules, t_rules),
            ] {
                issues.extend(
                    validate(original, translated)
                        .into_iter()
                        .map(|issue| format!("{part}: {issue}")),
                );
            }
            if untranslated(t_type) || untranslated(t_rules) {
                issues.push("type_line or rules left in English".into());
            }
            if !issues.is_empty() {
                return Ok(Outcome::Rejected(issues));
            }
            insert_rules(tx, card_id, answer, source, revision, provenance)?;
        }
        "flavor" => {
            let editions = tx
                .prepare(
                    "SELECT e.id, e.flavor_text, e.flavor_attribution, e.flavor_revision
                     FROM card_editions e JOIN cards c ON c.id = e.card_id WHERE c.grp_id = ?1",
                )?
                .query_map([grp_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let [(edition_id, Some(original), attribution, Some(current))] = editions.as_slice()
            else {
                return Ok(Outcome::Stale(
                    "card has no single edition with an English quote".into(),
                ));
            };
            if revision != current.as_str() {
                return Ok(Outcome::Stale(format!(
                    "stale revision {revision}, current {current}"
                )));
            }
            let Some(t_text) = field("text") else {
                return rejected("text is required");
            };
            let t_attribution = field("attribution");
            issues.extend(validate(original, t_text));
            if attribution.is_some() != t_attribution.is_some() {
                issues.push("attribution presence differs".into());
            }
            if !issues.is_empty() {
                return Ok(Outcome::Rejected(issues));
            }
            tx.execute(
                "INSERT INTO flavor_texts (edition_id, lang, text, attribution, source,
                 original_revision, status, provenance)
                 VALUES (?1, 'ru', ?2, ?3, ?4, ?5, 'accepted', ?6)
                 ON CONFLICT (edition_id, lang, source, original_revision) DO UPDATE SET
                 text = excluded.text, attribution = excluded.attribution,
                 status = excluded.status, provenance = excluded.provenance",
                params![
                    edition_id,
                    t_text,
                    t_attribution,
                    source,
                    revision,
                    provenance
                ],
            )?;
        }
        _ => return rejected("unknown kind"),
    }
    Ok(Outcome::Applied)
}

/// True when the text has Latin words but no Cyrillic, ignoring {symbols}, X/Y/Z and digits.
pub fn untranslated(text: &str) -> bool {
    let mut latin = false;
    for word in text
        .split('{')
        .map(|part| part.split_once('}').map_or(part, |(_, rest)| rest))
        .flat_map(|part| part.split(|c: char| !c.is_alphabetic()))
    {
        if word
            .chars()
            .any(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
        {
            return false;
        }
        latin |= !matches!(word, "" | "X" | "Y" | "Z");
    }
    latin
}

/// Mechanical checks only; they cannot confirm that the meaning is right.
pub fn validate(original: &str, translated: &str) -> Vec<String> {
    let mut issues = Vec::new();
    if original.trim().is_empty() != translated.trim().is_empty() {
        issues.push("empty text differs".into());
    }
    if symbols(original) != symbols(translated) {
        issues.push("game symbols differ or are reordered".into());
    }
    if numbers(original) != numbers(translated) {
        issues.push("numbers or signs differ".into());
    }
    if variables(original) != variables(translated) {
        issues.push("variables X/Y/Z differ".into());
    }
    if original.matches('(').count() != translated.matches('(').count() {
        issues.push("parenthesized reminders differ".into());
    }
    if original.lines().count() != translated.lines().count() {
        issues.push("paragraph count differs".into());
    }
    issues
}

fn variables(text: &str) -> Vec<&str> {
    let mut found: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| matches!(*word, "X" | "Y" | "Z"))
        .collect();
    found.sort();
    found
}

fn symbols(text: &str) -> Vec<&str> {
    text.split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}').map(|(symbol, _)| symbol))
        .collect()
}

/// Signed numbers as a sorted list: word order may change in translation, values may not.
fn numbers(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        let sign = match start.checked_sub(1).map(|p| chars[p]) {
            Some('+') => "+",
            Some('-' | '−') => "-",
            _ => "",
        };
        found.push(format!(
            "{sign}{}",
            chars[start..i].iter().collect::<String>()
        ));
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_changed_symbols_and_numbers() {
        let issues = validate("{2}{U} +2/+1", "{2}{R} +1/+1");
        assert_eq!(issues.len(), 2);
    }

    #[test]
    fn accepts_reordered_words_with_same_values() {
        let original = "{T}: Add {B}.\nYou may pay 2 life.";
        let translated = "{T}: добавьте {B}.\nВы можете заплатить 2 жизни.";
        assert!(validate(original, translated).is_empty());
    }

    #[test]
    fn matches_glossary_terms_as_whole_words() {
        let text = words("Untap target creature. It gains Flying.");
        assert!(uses(&text, "tap / untap"));
        assert!(uses(&text, "flying"));
        assert!(!uses(&text, "land"));
    }

    #[test]
    fn detects_english_left_untranslated() {
        assert!(untranslated("{T}: Add {B}. X is 2."));
        assert!(!untranslated("{T}: добавьте {B}. X равно 2."));
        assert!(!untranslated("{X}{R} 2/2"));
    }
}
