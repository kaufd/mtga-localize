use mtga_ru::files;
use mtga_ru::install::{Env, Translation, install, restore, status};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

const CARD: &str = "Raw_CardDatabase_0123.mtga";
const CLIENT: &str = "Raw_ClientLocalization_4567.mtga";
const CARD_SCHEMA: &str = "(LocId INT, Formatted INT, Loc TEXT, PRIMARY KEY (LocId, Formatted))";
const CLIENT_SCHEMA: &str = "(Key TEXT PRIMARY KEY, enUS TEXT)";

/// A synthetic HOME, on Windows also MTGA_DIR and LOCALAPPDATA, with official databases,
/// a manifest and a fake system.
struct Fixture {
    home: PathBuf,
    env: Env,
    originals: [Vec<u8>; 2],
    /// Calls of the "is Arena running" check that answer yes.
    running: Rc<Cell<(u32, u32)>>,
    calls: Rc<Cell<u32>>,
    language: Rc<Cell<&'static str>>,
    space: Rc<Cell<u64>>,
}

const NEVER: (u32, u32) = (0, 0);

fn sql(path: &Path, text: &str) {
    Connection::open(path).unwrap().execute_batch(text).unwrap();
}

fn base64(hex: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits: String = hex
        .chars()
        .map(|digit| format!("{:04b}", digit.to_digit(16).unwrap()))
        .collect();
    let mut text: String = format!("{bits}00")
        .as_bytes()
        .chunks(6)
        .map(|chunk| {
            let index = usize::from_str_radix(std::str::from_utf8(chunk).unwrap(), 2).unwrap();
            ALPHABET[index] as char
        })
        .collect();
    text.push('=');
    text
}

impl Fixture {
    fn new() -> Self {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let home = std::env::temp_dir().join(format!(
            "mtga-ru-{}-{}",
            std::process::id(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        ));
        let (support, downloads) = if cfg!(windows) {
            (home.clone(), home.join("MTGA_Data").join("Downloads"))
        } else {
            let support = home.join("Library/Application Support");
            let downloads = support.join("com.wizards.mtga/Downloads");
            (support, downloads)
        };
        let raw = downloads.join("Raw");
        fs::create_dir_all(&raw).unwrap();
        sql(
            &raw.join(CARD),
            &format!(
                "CREATE TABLE Localizations_enUS{CARD_SCHEMA};
                 INSERT INTO Localizations_enUS VALUES (1, 1, 'Flash'), (2, 1, 'Flying');"
            ),
        );
        sql(
            &raw.join(CLIENT),
            &format!("CREATE TABLE Loc{CLIENT_SCHEMA}; INSERT INTO Loc VALUES ('A', 'Alpha');"),
        );
        #[cfg(unix)]
        fs::set_permissions(raw.join(CARD), fs::Permissions::from_mode(0o640)).unwrap();
        let assets: Vec<Value> = [CARD, CLIENT]
            .iter()
            .map(|name| {
                json!({
                    "Name": name,
                    "AssetType": "Raw",
                    "Length": raw.join(name).metadata().unwrap().len(),
                    "sha256": base64(&files::sha256(&raw.join(name)).unwrap()),
                })
            })
            .collect();
        // Arena describes the two databases in different manifests.
        for (index, asset) in assets.iter().enumerate() {
            fs::write(
                downloads.join(format!("Manifest_{index}.mtga")),
                json!({"Assets": [asset]}).to_string(),
            )
            .unwrap();
        }

        let running = Rc::new(Cell::new(NEVER));
        let calls = Rc::new(Cell::new(0));
        let language = Rc::new(Cell::new("en-US"));
        let space = Rc::new(Cell::new(u64::MAX));
        let env = Env {
            downloads,
            state: support.join("MTGA Russifier"),
            arena_running: {
                let (running, calls) = (running.clone(), calls.clone());
                Box::new(move || {
                    calls.set(calls.get() + 1);
                    let (from, to) = running.get();
                    Ok((from..to).contains(&calls.get()))
                })
            },
            client_language: {
                let language = language.clone();
                Box::new(move || Ok(language.get().into()))
            },
            free_space: {
                let space = space.clone();
                Box::new(move |_| Ok(space.get()))
            },
        };
        let originals = [CARD, CLIENT].map(|name| fs::read(raw.join(name)).unwrap());
        Self {
            home,
            env,
            originals,
            running,
            calls,
            language,
            space,
        }
    }

    fn target(&self, name: &str) -> PathBuf {
        self.env.downloads.join("Raw").join(name)
    }

    fn contents(&self) -> [Vec<u8>; 2] {
        [CARD, CLIENT].map(|name| fs::read(self.target(name)).unwrap())
    }

    fn package(&self, version: &str) -> PathBuf {
        let path = self.home.join(format!("package {version}.db"));
        let hash = |name| files::sha256(&self.env.state.join(name));
        // After an installation the official files are in the backups.
        let hash = |name| {
            hash(name)
                .or_else(|_| files::sha256(&self.target(name)))
                .unwrap()
        };
        sql(
            &path,
            &format!(
                r#"CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
                INSERT INTO meta VALUES ('version', '{version}'),
                    ('card_sha256', '{}'), ('card_length', '{}'),
                    ('client_sha256', '{}'), ('client_length', '{}');
                CREATE TABLE "card.Localizations_enUS"{CARD_SCHEMA};
                INSERT INTO "card.Localizations_enUS" VALUES
                    (2, 1, 'Полёт {version}'), (2, 3, 'Flying');
                CREATE TABLE "client.Loc"{CLIENT_SCHEMA};
                INSERT INTO "client.Loc" VALUES ('A', 'Альфа {version}');"#,
                hash(CARD),
                self.originals[0].len(),
                hash(CLIENT),
                self.originals[1].len(),
            ),
        );
        path
    }

    fn translation(&self) -> Translation {
        status(&self.env, Path::new("")).unwrap().translation
    }

    fn assert_translated(&self, version: &str) {
        let card = Connection::open(self.target(CARD)).unwrap();
        let rows: Vec<(i64, i64, String)> = card
            .prepare("SELECT * FROM Localizations_enUS ORDER BY LocId, Formatted")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                (1, 1, "Flash".into()),
                (2, 1, format!("Полёт {version}")),
                (2, 3, "Flying".into()),
            ]
        );
        let client = Connection::open(self.target(CLIENT)).unwrap();
        let text: String = client
            .query_row("SELECT enUS FROM Loc WHERE Key = 'A'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(text, format!("Альфа {version}"));
        assert_eq!(self.translation(), Translation::Installed(version.into()));
        self.assert_clean();
    }

    fn assert_original(&self) {
        assert!(self.contents() == self.originals);
        assert_eq!(self.translation(), Translation::Original);
        self.assert_clean();
    }

    /// Only the two databases remain and there is no journal.
    fn assert_clean(&self) {
        let mut names: Vec<_> = fs::read_dir(self.env.downloads.join("Raw"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [CARD, CLIENT]);
        assert!(!self.env.state.join("journal.json").exists());
    }

    /// Arena counts as running during the given checks of the next operation.
    fn run_arena(&self, from: u32, to: u32) {
        self.calls.set(0);
        self.running.set((from, to));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn assert_error(result: mtga_ru::Result<String>, text: &str) {
    let error = result.unwrap_err();
    assert!(error.contains(text), "{error}");
}

#[test]
fn installs_repeats_and_restores() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    assert_eq!(
        restore(&fixture.env).unwrap(),
        "В Arena уже оригинальные файлы"
    );

    assert_eq!(
        install(&fixture.env, &package).unwrap(),
        "Перевод 1 установлен"
    );
    fixture.assert_translated("1");
    #[cfg(unix)]
    {
        let permissions = fixture.target(CARD).metadata().unwrap().permissions();
        assert_eq!(permissions.mode() & 0o777, 0o640);
    }

    let installed = fixture.contents();
    assert_eq!(
        install(&fixture.env, &package).unwrap(),
        "Перевод 1 уже установлен"
    );
    assert!(fixture.contents() == installed);

    restore(&fixture.env).unwrap();
    fixture.assert_original();
    install(&fixture.env, &package).unwrap();
    assert!(fixture.contents() == installed);
}

#[test]
fn another_version_is_built_from_the_backup() {
    let fixture = Fixture::new();
    install(&fixture.env, &fixture.package("1")).unwrap();
    install(&fixture.env, &fixture.package("2")).unwrap();
    fixture.assert_translated("2");
    // A restore needs room for the prepared files only, less than an installation.
    let size: usize = fixture.originals.iter().map(Vec::len).sum();
    fixture.space.set(size as u64 + (64 << 20));
    restore(&fixture.env).unwrap();
    fixture.assert_original();
}

#[test]
fn install_refuses_without_changes() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    let refused = |package: &Path, text: &str| {
        assert_error(install(&fixture.env, package), text);
        fixture.assert_original();
    };

    fixture.run_arena(1, 2);
    refused(&package, "Закройте MTG Arena");
    fixture.running.set(NEVER);

    fixture.language.set("de-DE");
    refused(&package, "сейчас de-DE");
    fixture.language.set("en-US");

    fixture.space.set(1 << 20);
    refused(&package, "Не хватает места");
    fixture.space.set(u64::MAX);

    refused(&fixture.home.join("none.db"), "не найден");
    let damaged = fixture.home.join("damaged.db");
    fs::write(&damaged, "not a database, just some text").unwrap();
    refused(&damaged, "повреждён");

    let other = fixture.package("other");
    sql(
        &other,
        "UPDATE meta SET value = 'ff' WHERE key = 'client_sha256'",
    );
    refused(&other, "для другой версии Arena");
    let columns = fixture.package("columns");
    sql(
        &columns,
        r#"ALTER TABLE "client.Loc" RENAME COLUMN enUS TO deDE"#,
    );
    refused(&columns, "не подходит к таблице Loc");
    let table = fixture.package("table");
    sql(
        &table,
        r#"ALTER TABLE "card.Localizations_enUS" RENAME TO "card.Unknown""#,
    );
    refused(&table, "не подходит к таблице Unknown");

    let sidecar = fixture.target(&format!("{CLIENT}-wal"));
    fs::write(&sidecar, "").unwrap();
    assert_error(install(&fixture.env, &package), "База Arena занята");
    fs::remove_file(&sidecar).unwrap();
    fixture.assert_original();

    let manifest = fixture.env.downloads.join("Manifest_2.mtga");
    fs::copy(fixture.env.downloads.join("Manifest_0.mtga"), &manifest).unwrap();
    assert_error(
        install(&fixture.env, &package),
        "ровно один файл Raw_CardDatabase_",
    );
    fs::remove_file(&manifest).unwrap();

    install(&fixture.env, &package).unwrap();
    fixture.assert_translated("1");
}

#[cfg(unix)]
#[test]
fn missing_rights_are_explained() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    let raw = fixture.env.downloads.join("Raw");
    fs::set_permissions(&raw, fs::Permissions::from_mode(0o555)).unwrap();
    let result = install(&fixture.env, &package);
    fs::set_permissions(&raw, fs::Permissions::from_mode(0o755)).unwrap();
    assert_error(result, "нет прав на чтение или запись (код 13)");
    fixture.assert_original();
}

#[test]
fn unknown_files_are_replaced_only_from_a_valid_backup() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    install(&fixture.env, &package).unwrap();
    let can_restore = || {
        status(&fixture.env, &package)
            .map(|status| status.can_restore() && !status.can_install())
            .unwrap()
    };

    // Without the record even the own translation is unknown.
    fs::remove_file(fixture.env.state.join("state.json")).unwrap();
    assert_eq!(fixture.translation(), Translation::Unknown);
    assert!(can_restore());
    assert_error(install(&fixture.env, &package), "Сначала верните оригинал");
    restore(&fixture.env).unwrap();
    fixture.assert_original();

    fs::write(fixture.target(CLIENT), "changed by someone").unwrap();
    let before = fixture.contents();
    let backup = fixture.env.state.join(CLIENT);
    fs::write(&backup, "damaged").unwrap();
    assert!(can_restore());
    let target = fixture.target(CLIENT);
    assert_error(
        install(&fixture.env, &package),
        "годной резервной копии нет",
    );
    assert_error(restore(&fixture.env), target.to_str().unwrap());
    assert!(fixture.contents() == before);

    fs::write(&backup, &fixture.originals[1]).unwrap();
    restore(&fixture.env).unwrap();
    fixture.assert_original();
}

#[test]
fn restore_needs_a_valid_backup_and_replaces_a_missing_file() {
    let fixture = Fixture::new();
    install(&fixture.env, &fixture.package("1")).unwrap();
    fs::remove_file(fixture.target(CARD)).unwrap();
    assert_eq!(fixture.translation(), Translation::Missing);

    let backup = fixture.env.state.join(CLIENT);
    fs::write(&backup, "damaged").unwrap();
    assert_error(restore(&fixture.env), "Резервная копия");
    assert!(!fixture.target(CARD).exists());

    fs::write(&backup, &fixture.originals[1]).unwrap();
    restore(&fixture.env).unwrap();
    assert!(fixture.contents() == fixture.originals);
    fixture.assert_clean();
}

// Checks of an operation: 1 at the start, 2 and 3 before each replacement, 4 before a rollback.
#[test]
fn failure_between_replacements_returns_the_previous_files() {
    let fixture = Fixture::new();
    fixture.run_arena(3, 4);
    assert_error(
        install(&fixture.env, &fixture.package("1")),
        "Закройте MTG Arena",
    );
    fixture.assert_original();

    fixture.running.set(NEVER);
    install(&fixture.env, &fixture.package("2")).unwrap();
    fixture.run_arena(3, 4);
    assert_error(
        install(&fixture.env, &fixture.package("3")),
        "Закройте MTG Arena",
    );
    fixture.assert_translated("2");
}

#[test]
fn interrupted_operation_is_recovered_by_the_next_one() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    fixture.run_arena(3, u32::MAX);
    assert_error(
        install(&fixture.env, &package),
        "Заменена только часть файлов",
    );
    let [card, client] = fixture.contents();
    assert!(card != fixture.originals[0] && client == fixture.originals[1]);
    assert_eq!(fixture.translation(), Translation::Partial);

    fixture.running.set(NEVER);
    restore(&fixture.env).unwrap();
    fixture.assert_original();

    // The same for a restore: the next install starts from the returned translation.
    install(&fixture.env, &package).unwrap();
    fixture.run_arena(3, u32::MAX);
    assert_error(restore(&fixture.env), "Заменена только часть файлов");
    fixture.running.set(NEVER);
    assert_eq!(
        install(&fixture.env, &package).unwrap(),
        "Перевод 1 уже установлен"
    );
    fixture.assert_translated("1");
}

#[test]
fn lost_link_is_replaced_by_the_backup() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    fixture.run_arena(3, u32::MAX);
    assert_error(
        install(&fixture.env, &package),
        "Заменена только часть файлов",
    );
    fixture.running.set(NEVER);
    fs::remove_file(fixture.target(&format!(".{CARD}.mtga-ru-old"))).unwrap();

    let backup = fixture.env.state.join(CARD);
    fs::write(&backup, "damaged").unwrap();
    assert_error(restore(&fixture.env), "Резервная копия");
    assert_eq!(fixture.translation(), Translation::Partial);

    fs::write(&backup, &fixture.originals[0]).unwrap();
    restore(&fixture.env).unwrap();
    fixture.assert_original();
}

#[test]
fn crash_after_both_replacements_is_completed() {
    let fixture = Fixture::new();
    let package = fixture.package("1");
    install(&fixture.env, &package).unwrap();
    // As if the program stopped before it wrote state.json and removed the journal.
    let record_path = fixture.env.state.join("state.json");
    let record = files::read_json(&record_path).unwrap();
    let journal = json!({
        "record": record,
        "files": [
            {"name": CARD, "previous": "aa", "new": record["sha256"][0]},
            {"name": CLIENT, "previous": "bb", "new": record["sha256"][1]},
        ],
    });
    files::write_json(&fixture.env.state.join("journal.json"), &journal).unwrap();
    fs::remove_file(&record_path).unwrap();

    assert_eq!(
        install(&fixture.env, &package).unwrap(),
        "Перевод 1 уже установлен"
    );
    fixture.assert_translated("1");
}

#[test]
fn command_line_uses_home_and_exit_codes() {
    let fixture = Fixture::new();
    let run = |home: &Path, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_mtga-ru"))
            .args(args)
            .env("HOME", home)
            .env("MTGA_DIR", home)
            .env("LOCALAPPDATA", home)
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        (output.status.code(), text)
    };
    let preferences = fixture.home.join("Library/Preferences");
    fs::create_dir_all(&preferences).unwrap();
    fs::write(
        preferences.join("com.wizards.mtga.plist"),
        "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
         <key>ClientLanguage</key><string>fr-FR</string></dict></plist>",
    )
    .unwrap();
    let package = fixture.package("1");
    let (code, text) = run(
        &fixture.home,
        &["status", "--package", package.to_str().unwrap()],
    );
    assert_eq!(code, Some(0), "{text}");
    for line in ["Перевод не установлен", "Пакет 1 подходит"] {
        assert!(text.contains(line), "{text}");
    }
    // Windows keeps the language in the registry, which the test does not change.
    if cfg!(target_os = "macos") {
        assert!(text.contains("сейчас fr-FR"), "{text}");
    }

    let (code, text) = run(&fixture.home.join("empty"), &["status"]);
    assert_eq!(
        (code, text.contains("MTG Arena не найдена")),
        (Some(1), true)
    );
    let (code, text) = run(&fixture.home, &["remove"]);
    assert_eq!((code, text.contains("Использование")), (Some(1), true));
}
