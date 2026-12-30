use crate::Result;
use crate::files::{self, at};
use crate::manifest::{self, Official};
use crate::package::Package;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::path::{Path, PathBuf};

/// Everything the installer needs from the operating system.
pub struct Env {
    /// The `Downloads` directory of Arena.
    pub downloads: PathBuf,
    /// Backups, `state.json` and the journal of this program.
    pub state: PathBuf,
    pub arena_running: Box<dyn Fn() -> Result<bool>>,
    pub client_language: Box<dyn Fn() -> Result<String>>,
    #[allow(clippy::type_complexity)]
    pub free_space: Box<dyn Fn(&Path) -> Result<u64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Translation {
    Original,
    Installed(String),
    /// The two databases are in different states or an operation was interrupted.
    Partial,
    /// A database is absent.
    Missing,
    /// A database was changed by something else.
    Unknown,
}

pub struct Status {
    pub translation: Translation,
    /// Version of the package and whether it fits the current Arena.
    pub package: Result<(String, bool)>,
    pub client_language: Result<String>,
    /// Whether changed files can be replaced by the official ones from the backups.
    pub backed_up: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Missing,
    Original,
    Installed,
    Unknown,
}

struct Current {
    kind: Kind,
    sha256: Option<String>,
}

struct Change<'a> {
    file: &'a Official,
    previous: Option<String>,
    new: String,
}

/// Unlocks explicitly: a process started meanwhile may still hold a copy of the open file.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

const LANGUAGE: &str = "en-US";
const SPACE_RESERVE: u64 = 64 << 20;
// Files next to the databases: the prepared one and a link to the previous one, or its copy.
const HIDDEN_MARK: &str = ".mtga-ru-";

impl Env {
    fn journal(&self) -> PathBuf {
        self.state.join("journal.json")
    }

    fn record(&self) -> PathBuf {
        self.state.join("state.json")
    }

    fn backup(&self, file: &Official) -> PathBuf {
        self.state.join(&file.name)
    }

    fn check_closed(&self, official: &[Official; 2]) -> Result<()> {
        if (self.arena_running)()? {
            return Err("Закройте MTG Arena".into());
        }
        match official.iter().find_map(|file| files::sidecar(&file.path)) {
            Some(path) => Err(format!(
                "База Arena занята: рядом есть файл {}",
                path.display()
            )),
            None => Ok(()),
        }
    }

    /// Held until dropped, so the menu and the command line do not work at the same time.
    fn lock(&self) -> Result<Lock> {
        fs::create_dir_all(&self.state).map_err(at(&self.state))?;
        let path = self.state.join("lock");
        let file = File::create(&path).map_err(at(&path))?;
        file.try_lock()
            .map_err(|_| "Установка или возврат уже выполняется".to_string())?;
        Ok(Lock(file))
    }

    fn check_space(&self, paths: &[&Path], size: u64) -> Result<()> {
        let needed = size + SPACE_RESERVE;
        for path in paths {
            if (self.free_space)(path)? < needed {
                return Err(format!(
                    "Не хватает места на диске: нужно {} МБ",
                    needed.div_ceil(1 << 20)
                ));
            }
        }
        Ok(())
    }
}

pub fn install(env: &Env, package: &Path) -> Result<String> {
    let official = manifest::official(&env.downloads)?;
    let _lock = env.lock()?;
    env.check_closed(&official)?;
    let language = (env.client_language)()?;
    if language != LANGUAGE {
        return Err(format!(
            "Перевод работает только с английским языком Arena ({LANGUAGE}), сейчас {language}"
        ));
    }
    let package = Package::open(package)?;
    if !package.fits(&official) {
        return Err("Этот перевод сделан для другой версии Arena, нужен новый пакет".into());
    }
    recover(env, &official)?;

    let record = files::read_json(&env.record());
    let current = inspect(&official, record.as_ref())?;
    if current.iter().any(|file| file.kind == Kind::Missing) {
        return Err("Нет базы Arena. Запустите Arena, дождитесь загрузки и закройте её".into());
    }
    if translation(&current, record.as_ref()) == Translation::Installed(package.version.clone()) {
        return Ok(format!("Перевод {} уже установлен", package.version));
    }
    if current.iter().any(|file| file.kind == Kind::Unknown) {
        return Err(if backed_up(env, &official, &current)? {
            "Файлы Arena изменены. Сначала верните оригинал, затем установите перевод".into()
        } else {
            unknown(&official, &current)
        });
    }

    let package_size = fs::metadata(&package.path)
        .map_err(at(&package.path))?
        .len();
    let size: u64 = official.iter().map(|file| file.length).sum();
    // Backups and prepared files are usually on the same disk, so both are counted.
    env.check_space(&[&env.downloads, &env.state], 2 * size + 2 * package_size)?;
    for (file, now) in official.iter().zip(&current) {
        if backup_valid(env, file)? {
            continue;
        }
        if now.kind != Kind::Original {
            return Err(no_backup(file));
        }
        files::copy_verified(&file.path, &env.backup(file), &file.sha256)?;
    }
    let mut changes = Vec::new();
    for (index, (file, now)) in official.iter().zip(current).enumerate() {
        let new = prepare(env, file, |copy| package.apply(index, copy));
        changes.push(Change {
            file,
            previous: now.sha256,
            new: new.inspect_err(|_| _ = clean(&official))?,
        });
    }
    let record = json!({
        "version": package.version,
        "sha256": [&changes[0].new, &changes[1].new],
    });
    commit(env, &official, &changes, record)?;
    Ok(format!("Перевод {} установлен", package.version))
}

pub fn restore(env: &Env) -> Result<String> {
    let official = manifest::official(&env.downloads)?;
    let _lock = env.lock()?;
    env.check_closed(&official)?;
    recover(env, &official)?;

    let current = inspect(&official, files::read_json(&env.record()).as_ref())?;
    // An unknown file is replaced too: the backup is exactly what the manifest asks for.
    if current.iter().any(|file| file.kind == Kind::Unknown)
        && !backed_up(env, &official, &current)?
    {
        return Err(unknown(&official, &current));
    }
    let mut changes = Vec::new();
    for (file, now) in official.iter().zip(current) {
        if now.kind == Kind::Original {
            continue;
        }
        if !backup_valid(env, file)? {
            return Err(no_backup(file));
        }
        changes.push(Change {
            file,
            previous: now.sha256,
            new: file.sha256.clone(),
        });
    }
    if changes.is_empty() {
        files::remove(&env.record())?;
        return Ok("В Arena уже оригинальные файлы".into());
    }
    let size = changes.iter().map(|change| change.file.length).sum();
    env.check_space(&[&env.downloads], size)?;
    for change in &changes {
        prepare(env, change.file, |_| Ok(())).inspect_err(|_| _ = clean(&official))?;
    }
    commit(env, &official, &changes, Value::Null)?;
    Ok("Оригинальные файлы Arena возвращены".into())
}

/// Reads only, so it is safe while Arena is running.
pub fn status(env: &Env, package: &Path) -> Result<Status> {
    let official = manifest::official(&env.downloads)?;
    let record = files::read_json(&env.record());
    let current = inspect(&official, record.as_ref())?;
    let translation = if env.journal().exists() {
        Translation::Partial
    } else {
        translation(&current, record.as_ref())
    };
    Ok(Status {
        // Hashing the backups takes time, and only this state depends on them.
        backed_up: translation == Translation::Unknown && backed_up(env, &official, &current)?,
        translation,
        package: Package::open(package).map(|package| {
            let fits = package.fits(&official);
            (package.version, fits)
        }),
        client_language: (env.client_language)(),
    })
}

impl Status {
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![match &self.translation {
            Translation::Original => "Перевод не установлен".to_string(),
            Translation::Installed(version) => format!("Перевод {version} установлен"),
            Translation::Partial => {
                "Установка прервана: повторите её или верните оригинал".to_string()
            }
            Translation::Missing => "Нет базы Arena: запустите её или верните оригинал".to_string(),
            Translation::Unknown if self.backed_up => {
                "Файлы Arena изменены: верните оригинал, затем установите перевод".to_string()
            }
            Translation::Unknown => {
                "Файлы Arena изменены другой программой, резервной копии нет".to_string()
            }
        }];
        match &self.package {
            Ok((version, true)) => lines.push(format!("Пакет {version} подходит к этой Arena")),
            Ok((version, false)) => {
                lines.push(format!("Пакет {version} сделан для другой версии Arena"))
            }
            Err(error) => lines.push(error.clone()),
        }
        match &self.client_language {
            Ok(language) if language == LANGUAGE => {}
            Ok(language) => lines.push(format!(
                "Перевод виден только при языке Arena {LANGUAGE}, сейчас {language}"
            )),
            Err(error) => lines.push(error.clone()),
        }
        lines
    }

    pub fn can_install(&self) -> bool {
        let Ok((version, true)) = &self.package else {
            return false;
        };
        match &self.translation {
            Translation::Original | Translation::Partial => true,
            Translation::Installed(installed) => installed != version,
            Translation::Missing | Translation::Unknown => false,
        }
    }

    /// Without a backup, `restore` changes nothing and says which files to delete.
    pub fn can_restore(&self) -> bool {
        self.translation != Translation::Original
    }
}

fn no_backup(file: &Official) -> String {
    format!(
        "Резервная копия {} отсутствует или повреждена. Удалите файл {} и запустите Arena: она \
         скачает официальный",
        file.name,
        file.path.display()
    )
}

fn unknown(official: &[Official; 2], current: &[Current; 2]) -> String {
    let changed: Vec<String> = official
        .iter()
        .zip(current)
        .filter(|(_, now)| now.kind == Kind::Unknown)
        .map(|(file, _)| file.path.display().to_string())
        .collect();
    format!(
        "Файлы Arena изменены другой программой, а годной резервной копии нет. Они не тронуты. \
         Чтобы вернуть официальные, удалите изменённые и запустите Arena, она скачает их \
         заново:\n{}",
        changed.join("\n")
    )
}

/// Whether every file that is not official now has a valid backup.
fn backed_up(env: &Env, official: &[Official; 2], current: &[Current; 2]) -> Result<bool> {
    for (file, now) in official.iter().zip(current) {
        if now.kind != Kind::Original && !backup_valid(env, file)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn backup_valid(env: &Env, file: &Official) -> Result<bool> {
    let path = env.backup(file);
    Ok(path.is_file() && files::sha256(&path)? == file.sha256)
}

fn hash(path: &Path) -> Result<Option<String>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => files::sha256(path).map(Some),
        Ok(_) => Err(format!("Это не обычный файл: {}", path.display())),
        Err(_) => Ok(None),
    }
}

fn inspect(official: &[Official; 2], record: Option<&Value>) -> Result<[Current; 2]> {
    let one = |index: usize| -> Result<Current> {
        let sha256 = hash(&official[index].path)?;
        let kind = match &sha256 {
            None => Kind::Missing,
            Some(sha256) if *sha256 == official[index].sha256 => Kind::Original,
            Some(sha256) if record.is_some_and(|record| record["sha256"][index] == **sha256) => {
                Kind::Installed
            }
            Some(_) => Kind::Unknown,
        };
        Ok(Current { kind, sha256 })
    };
    Ok([one(0)?, one(1)?])
}

fn translation(current: &[Current; 2], record: Option<&Value>) -> Translation {
    match [current[0].kind, current[1].kind] {
        kinds if kinds.contains(&Kind::Unknown) => Translation::Unknown,
        kinds if kinds.contains(&Kind::Missing) => Translation::Missing,
        [Kind::Original, Kind::Original] => Translation::Original,
        [Kind::Installed, Kind::Installed] => {
            let version = record.and_then(|record| record["version"].as_str());
            Translation::Installed(version.unwrap_or_default().into())
        }
        _ => Translation::Partial,
    }
}

fn hidden(file: &Official, role: &str) -> PathBuf {
    file.path
        .with_file_name(format!(".{}{HIDDEN_MARK}{role}", file.name))
}

/// Builds the new file next to the database from its backup and returns its SHA-256.
fn prepare(env: &Env, file: &Official, edit: impl FnOnce(&Path) -> Result<()>) -> Result<String> {
    let temp = hidden(file, "new");
    fs::copy(env.backup(file), &temp).map_err(at(&temp))?;
    if files::sha256(&temp)? != file.sha256 {
        return Err(no_backup(file));
    }
    edit(&temp)?;
    if let Some(path) = files::sidecar(&temp) {
        return Err(format!("SQLite оставила лишний файл {}", path.display()));
    }
    // Before the permissions: they may forbid writing, and Windows then refuses to flush.
    files::sync(&temp)?;
    if let Ok(meta) = file.path.metadata() {
        fs::set_permissions(&temp, meta.permissions()).map_err(at(&temp))?;
    }
    files::sha256(&temp)
}

/// Replaces the prepared files. `record` becomes `state.json`, null removes it.
fn commit(env: &Env, official: &[Official; 2], changes: &[Change], record: Value) -> Result<()> {
    let files: Vec<Value> = changes
        .iter()
        .map(|change| {
            json!({"name": change.file.name, "previous": change.previous, "new": change.new})
        })
        .collect();
    let journal = json!({"record": record, "files": files});
    let replaced =
        files::write_json(&env.journal(), &journal).and_then(|()| replace(env, official, changes));
    // Finishes the operation or returns the previous files, exactly as after a crash.
    let recovered = recover(env, official);
    match (replaced, recovered) {
        (Ok(()), recovered) => recovered,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(recovery)) => Err(format!(
            "{error}. Заменена только часть файлов, вернуть их не удалось: {recovery}. \
             Повторите действие при закрытой Arena"
        )),
    }
}

fn replace(env: &Env, official: &[Official; 2], changes: &[Change]) -> Result<()> {
    for change in changes {
        if change.previous.is_some() {
            files::keep(&change.file.path, &hidden(change.file, "old"))?;
        }
    }
    for change in changes {
        let path = &change.file.path;
        if hash(path)? != change.previous {
            return Err(format!(
                "Файл изменился во время работы: {}",
                path.display()
            ));
        }
        env.check_closed(official)?;
        files::rename(&hidden(change.file, "new"), path)?;
    }
    Ok(())
}

/// Ends the operation from the journal: completes it when every file is already new,
/// otherwise puts the previous files back, or the official ones when a link is lost.
fn recover(env: &Env, official: &[Official; 2]) -> Result<()> {
    let Some(journal) = files::read_json(&env.journal()) else {
        files::remove(&env.journal())?;
        return clean(official);
    };
    let mut replaced = Vec::new();
    let entries = journal["files"].as_array().map_or(&[][..], Vec::as_slice);
    for entry in entries {
        // After an Arena update the journal may name files that are no longer used.
        if let Some(file) = official.iter().find(|file| entry["name"] == *file.name)
            && let Some(sha256) = hash(&file.path)?
            && entry["new"] == *sha256
        {
            replaced.push((file, entry));
        }
    }
    if !entries.is_empty() && replaced.len() == entries.len() {
        match &journal["record"] {
            Value::Null => files::remove(&env.record())?,
            record => files::write_json(&env.record(), record)?,
        }
    } else {
        for (file, entry) in replaced {
            let mut source = hidden(file, "old");
            if hash(&source)?.is_none_or(|sha256| entry["previous"] != *sha256) {
                if entry["new"] == *file.sha256 {
                    continue;
                }
                if !backup_valid(env, file)? {
                    return Err(no_backup(file));
                }
                prepare(env, file, |_| Ok(()))?;
                source = hidden(file, "new");
            }
            env.check_closed(official)?;
            files::rename(&source, &file.path)?;
        }
    }
    files::remove(&env.journal())?;
    files::sync_dir(&env.state)?;
    clean(official)
}

/// Removes hidden files of an interrupted run, including those of older Arena versions.
fn clean(official: &[Official; 2]) -> Result<()> {
    let Some(raw) = official[0].path.parent().filter(|raw| raw.is_dir()) else {
        return Ok(());
    };
    for entry in fs::read_dir(raw).map_err(at(raw))? {
        let entry = entry.map_err(at(raw))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".Raw_") && name.contains(HIDDEN_MARK) {
            files::remove(&entry.path())?;
        }
    }
    Ok(())
}
