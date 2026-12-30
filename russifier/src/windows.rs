//! Everything that depends on Windows. The parts below need no Win32 calls and build on every
//! system, so their tests run on macOS too; the system calls are in `native` and `menu`.
use crate::Result;
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
pub mod menu;
#[cfg(target_os = "windows")]
mod native;
#[cfg(target_os = "windows")]
pub use native::*;

pub const ARENA_EXE: &str = "MTGA.exe";
// Unity keeps Arena's PlayerPrefs, macOS `com.wizards.mtga`, under this key of HKEY_CURRENT_USER.
pub const PREFS_KEY: &str = r"Software\Wizards Of The Coast\MTGA";

/// UTF-16 with a terminating zero, as the Win32 wide string calls expect.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Registry value name of a Unity PlayerPrefs key: the key, "_h" and its djb2-xor hash.
pub fn prefs_value(key: &str) -> String {
    let hash = key.bytes().fold(5381u32, |hash, byte| {
        hash.wrapping_mul(33) ^ u32::from(byte)
    });
    format!("{key}_h{hash}")
}

/// A Unity string value: UTF-8 bytes with a terminating zero. Anything that does not look like
/// a language, such as "en-US", gives `None`.
pub fn language(value: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(value.strip_suffix(&[0]).unwrap_or(value)).ok()?;
    let valid = !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    valid.then(|| text.into())
}

/// Library folders from Steam's libraryfolders.vdf: lines like `"path"  "D:\\Steam"`.
pub fn steam_libraries(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let mut parts = line.split('"').skip(1).step_by(2);
            (parts.next()? == "path").then(|| parts.next())?
        })
        .map(|path| path.replace(r"\\", r"\").into())
        .collect()
}

/// `Downloads` of the only installed Arena, or of the one that MTGA_DIR names.
pub fn find_downloads(explicit: Option<PathBuf>, candidates: Vec<PathBuf>) -> Result<PathBuf> {
    let downloads = |arena: &Path| arena.join("MTGA_Data").join("Downloads");
    if let Some(arena) = explicit {
        return Ok(downloads(&arena));
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for arena in candidates {
        // The same folder may be listed twice, for example with another letter case.
        if let Ok(path) = downloads(&arena).canonicalize()
            && !found.iter().any(|known| {
                downloads(known)
                    .canonicalize()
                    .is_ok_and(|known| known == path)
            })
        {
            found.push(arena);
        }
    }
    match found.as_slice() {
        [arena] => Ok(downloads(arena)),
        [] => Err("MTG Arena не найдена. Укажите папку с MTGA.exe в переменной MTGA_DIR".into()),
        several => {
            let list: Vec<String> = several
                .iter()
                .map(|arena| arena.display().to_string())
                .collect();
            Err(format!(
                "Найдено несколько MTG Arena. Укажите нужную папку в переменной MTGA_DIR:\n{}",
                list.join("\n")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn unity_prefs() {
        // Value names Unity writes for its own keys in every game's registry folder.
        assert_eq!(
            prefs_value("UnityGraphicsQuality"),
            "UnityGraphicsQuality_h1669003810"
        );
        assert_eq!(language(b"en-US\0").as_deref(), Some("en-US"));
        assert_eq!(language(b"de-DE").as_deref(), Some("de-DE"));
        for value in [&b""[..], b"\0", b"e\0n\0", b"\xff\xfe\0", b"en US\0"] {
            assert_eq!(language(value), None, "{value:?}");
        }
    }

    #[test]
    fn steam_library_folders() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\
                   \t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\
                   \t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\
                   \t\t\"path\"\t\t\"D:\\\\Games\"\n\t}\n}\n";
        assert_eq!(
            steam_libraries(vdf),
            [r"C:\Program Files (x86)\Steam", r"D:\Games"].map(PathBuf::from)
        );
    }

    #[test]
    fn only_one_installation_is_accepted() {
        let root = std::env::temp_dir().join(format!("mtga-ru-find-{}", std::process::id()));
        let [first, second, absent] = ["first", "second", "absent"].map(|name| root.join(name));
        for arena in [&first, &second] {
            fs::create_dir_all(arena.join("MTGA_Data").join("Downloads")).unwrap();
        }
        let expected = first.join("MTGA_Data").join("Downloads");
        let one = vec![first.clone(), absent.clone(), root.join("second/../first")];
        let one = find_downloads(None, one);
        let several = find_downloads(None, vec![first.clone(), second.clone()]);
        let none = find_downloads(None, vec![absent]);
        let explicit = find_downloads(Some(first.clone()), vec![first, second.clone()]);
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(one.as_ref(), Ok(&expected));
        assert_eq!(explicit.as_ref(), Ok(&expected));
        assert!(several.unwrap_err().contains(second.to_str().unwrap()));
        assert!(none.unwrap_err().contains("не найдена"));
    }
}
