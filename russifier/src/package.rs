use crate::Result;
use crate::manifest::Official;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::path::{Path, PathBuf, absolute};

/// The translation: final rows of every changed table for one exact pair of databases.
#[derive(Debug)]
pub struct Package {
    pub path: PathBuf,
    pub version: String,
    official: [(String, u64); 2],
}

const PREFIXES: [&str; 2] = ["card.", "client."];

/// An error while the copy of an Arena database is being built.
fn sql(error: rusqlite::Error) -> String {
    let text = match error.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => "не хватает места на диске",
        Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => "нет прав на запись",
        Some(ErrorCode::CannotOpen) => "файл не открывается",
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "файл занят другой программой",
        Some(ErrorCode::SystemIoFailure) => "не удалось прочитать или записать файл",
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => "файл повреждён",
        _ => "данные не подходят",
    };
    format!("Не удалось собрать перевод: {text}{}", code(&error))
}

/// An error while the package itself is being read.
fn damaged(error: rusqlite::Error) -> String {
    let text = match error.sqlite_error_code() {
        Some(ErrorCode::CannotOpen | ErrorCode::PermissionDenied) => {
            "Пакет перевода не открывается: нет прав на чтение"
        }
        _ => "Пакет перевода повреждён, скачайте программу заново",
    };
    format!("{text}{}", code(&error))
}

fn code(error: &rusqlite::Error) -> String {
    error
        .sqlite_error()
        .map(|error| format!(" (код SQLite {})", error.extended_code))
        .unwrap_or_default()
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Err(format!("Пакет перевода не найден: {}", path.display()));
        }
        let db = Connection::open_with_flags(uri(path), OpenFlags::default()).map_err(damaged)?;
        let meta = |key: &str| {
            db.query_row("SELECT value FROM meta WHERE key = ?", [key], |row| {
                row.get::<_, String>(0)
            })
            .map_err(damaged)
        };
        let length = |key: &str| {
            meta(key)?
                .parse()
                .map_err(|_| "Пакет перевода повреждён, скачайте программу заново".to_string())
        };
        Ok(Self {
            path: path.into(),
            version: meta("version")?,
            official: [
                (meta("card_sha256")?, length("card_length")?),
                (meta("client_sha256")?, length("client_length")?),
            ],
        })
    }

    pub fn fits(&self, official: &[Official; 2]) -> bool {
        self.official
            .iter()
            .zip(official)
            .all(|((sha256, length), file)| *sha256 == file.sha256 && *length == file.length)
    }

    /// Writes the rows into a copy of the card (0) or the client (1) database.
    pub fn apply(&self, index: usize, copy: &Path) -> Result<()> {
        let mut db = Connection::open(copy).map_err(sql)?;
        // The copy is disposable, so no journal file is needed next to the game databases.
        db.pragma_update(None, "journal_mode", "MEMORY")
            .map_err(sql)?;
        db.execute("ATTACH ? AS package", [uri(&self.path)])
            .map_err(sql)?;
        let tables = names(
            &db,
            "SELECT name FROM package.sqlite_master WHERE type = 'table' ORDER BY name",
            [],
        )?;
        let transaction = db.transaction().map_err(sql)?;
        let mut applied = false;
        for source in &tables {
            let Some(table) = source.strip_prefix(PREFIXES[index]) else {
                continue;
            };
            let columns = "SELECT name FROM pragma_table_info(?, ?) ORDER BY cid";
            let expected = names(&transaction, columns, [table, "main"])?;
            if expected.is_empty() || expected != names(&transaction, columns, [source, "package"])?
            {
                return Err(format!("Пакет не подходит к таблице {table} в базе Arena"));
            }
            transaction
                .execute(
                    &format!(
                        "INSERT OR REPLACE INTO main.{} SELECT * FROM package.{}",
                        quoted(table),
                        quoted(source)
                    ),
                    [],
                )
                .map_err(sql)?;
            applied = true;
        }
        if !applied {
            return Err("В пакете перевода нет строк для одной из баз".into());
        }
        transaction.commit().map_err(sql)?;
        let integrity: String = db
            .query_row("PRAGMA main.integrity_check", [], |row| row.get(0))
            .map_err(sql)?;
        if integrity != "ok" {
            return Err("Собранная база повреждена, файлы игры не изменены".into());
        }
        db.close().map_err(|(_, error)| sql(error))
    }
}

fn names<P: rusqlite::Params>(db: &Connection, query: &str, params: P) -> Result<Vec<String>> {
    db.prepare(query)
        .and_then(|mut query| query.query_map(params, |row| row.get(0))?.collect())
        .map_err(sql)
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `immutable` keeps SQLite from creating files inside the signed application.
/// A Windows path becomes `file:///C%3A/…`, SQLite removes the slash before the drive.
fn uri(path: &Path) -> String {
    let path = absolute(path).unwrap_or_else(|_| path.into());
    let mut path = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        path = path.replace('\\', "/");
    }
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => {
                uri.push(byte.into())
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri + "?mode=ro&immutable=1"
}
