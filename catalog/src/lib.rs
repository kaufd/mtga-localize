use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use engine::{CardRef, Flavor, Lang, Text};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

pub const SCHEMA: &str = include_str!("../schema.sql");
pub const SCHEMA_VERSION: &str = "4";
const SOURCES: [&str; 4] = ["manual", "official", "community", "ai"];

#[derive(Debug)]
pub enum CatalogError {
    Database(rusqlite::Error),
    UnsupportedSchema(String),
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
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::UnsupportedSchema(_) => None,
        }
    }
}

impl From<rusqlite::Error> for CatalogError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

// Place of a card in Arena's mulligan order: by frame when both cards have different known frames,
// otherwise by rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandKey {
    pub frame: Option<i64>,
    pub rank: i64,
}

pub struct Catalog {
    conn: Connection,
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
            Some(SCHEMA_VERSION) => Ok(Self { conn }),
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

    pub fn lookup(&self, card: &CardRef, lang: Lang) -> Result<Option<Text>, CatalogError> {
        let Some((id, revision, mut text)) = self
            .conn
            .query_row(
                "SELECT id, rules_revision, original_name, original_type_line, original_rules,
                 cost, characteristics FROM cards WHERE grp_id = ?1",
                params![i64::try_from(card.grp_id).ok()],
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
