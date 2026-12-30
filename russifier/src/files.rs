use crate::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

const ACCESS_DENIED: i32 = 5;
const SHARING_VIOLATION: i32 = 32;
const LOCK_VIOLATION: i32 = 33;

pub fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| {
        let code = error
            .raw_os_error()
            .map(|code| format!(" (код {code})"))
            .unwrap_or_default();
        format!("{}: {}{code}", path.display(), describe(&error))
    }
}

fn describe(error: &io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::NotFound => "файл или папка не найдены",
        // Windows gives the same code for an open file and for missing rights.
        ErrorKind::PermissionDenied if cfg!(windows) => {
            "нет доступа. Закройте программы, которые используют файл, или запустите русификатор \
             от имени администратора"
        }
        ErrorKind::PermissionDenied => "нет прав на чтение или запись",
        ErrorKind::ReadOnlyFilesystem => "папка доступна только для чтения",
        ErrorKind::StorageFull => "не хватает места на диске",
        _ if windows_code(error, &[SHARING_VIOLATION, LOCK_VIOLATION]) => {
            "файл занят другой программой"
        }
        _ => "не удалось прочитать или записать файл",
    }
}

fn windows_code(error: &io::Error, codes: &[i32]) -> bool {
    cfg!(windows)
        && error
            .raw_os_error()
            .is_some_and(|code| codes.contains(&code))
}

/// Windows refuses to rename or remove a file that another program, such as an antivirus,
/// still reads. That usually ends within a second.
fn retry(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..20 {
        match action() {
            Err(error)
                if windows_code(&error, &[ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION]) =>
            {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
    action()
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(at(path))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(at(path))?;
        if read == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..read]);
    }
}

pub fn sync(path: &Path) -> Result<()> {
    // Windows flushes only a file that is open for writing.
    OpenOptions::new()
        .read(true)
        .write(cfg!(windows))
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(at(path))
}

/// Makes renames in the directory durable. Windows has no such call for a directory.
pub fn sync_dir(path: &Path) -> Result<()> {
    if cfg!(windows) { Ok(()) } else { sync(path) }
}

pub fn sync_parent(path: &Path) -> Result<()> {
    path.parent().map_or(Ok(()), sync_dir)
}

pub fn remove(path: &Path) -> Result<()> {
    match retry(|| fs::remove_file(path)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(at(path)(error)),
        _ => Ok(()),
    }
}

/// Replaces `to` in one step.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    retry(|| fs::rename(from, to)).map_err(at(to))?;
    sync_parent(to)
}

/// Keeps the current content of `from` under the name `to`, also after `from` is replaced.
pub fn keep(from: &Path, to: &Path) -> Result<()> {
    // Not every file system has hard links, for example exFAT.
    if fs::hard_link(from, to).is_err() {
        fs::copy(from, to).map_err(at(to))?;
        sync(to)?;
    }
    Ok(())
}

pub fn sidecar(path: &Path) -> Option<PathBuf> {
    ["-wal", "-shm", "-journal"].iter().find_map(|suffix| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let sidecar = PathBuf::from(name);
        sidecar.symlink_metadata().is_ok().then_some(sidecar)
    })
}

/// Copies through a temporary file, so `to` is either absent, old or complete.
pub fn copy_verified(from: &Path, to: &Path, sha256: &str) -> Result<()> {
    let temp = to.with_extension("tmp");
    remove(&temp)?;
    fs::copy(from, &temp).map_err(at(&temp))?;
    if self::sha256(&temp)? != sha256 {
        remove(&temp)?;
        return Err(format!("Копия файла {} не совпала с ним", from.display()));
    }
    sync(&temp)?;
    rename(&temp, to)
}

/// A missing or damaged file gives `None`: the files it describes then count as unknown.
pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub fn write_json(path: &Path, value: &Value) -> Result<()> {
    let temp = path.with_extension("tmp");
    let mut file = File::create(&temp).map_err(at(&temp))?;
    file.write_all(value.to_string().as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(at(&temp))?;
    // Windows does not rename an open file.
    drop(file);
    rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_plain_russian() {
        let path = Path::new("base.mtga");
        for (kind, text) in [
            (ErrorKind::NotFound, "не найдены"),
            (ErrorKind::ReadOnlyFilesystem, "только для чтения"),
            (ErrorKind::StorageFull, "не хватает места"),
            (ErrorKind::Other, "не удалось прочитать или записать"),
        ] {
            let error = at(path)(kind.into());
            assert!(
                error.starts_with("base.mtga: ") && error.contains(text),
                "{error}"
            );
        }
        // EACCES and ERROR_ACCESS_DENIED: the code stays at the end.
        let code = if cfg!(windows) { ACCESS_DENIED } else { 13 };
        let error = at(path)(io::Error::from_raw_os_error(code));
        assert!(error.contains("base.mtga: нет "), "{error}");
        assert!(error.ends_with(&format!("(код {code})")), "{error}");
    }
}
