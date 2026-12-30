//! Everything that depends on macOS: where Arena is, whether it runs, its language, the menu.
pub mod menu;

use crate::Result;
use crate::install::Env;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSDictionary, NSFileManager, NSFileSystemFreeSize, NSNumber, NSString};
use std::ffi::{c_int, c_void};
use std::path::{Path, PathBuf};

const LAUNCHD: c_int = 1;
// `struct proc_bsdshortinfo` from <sys/proc_info.h>: the only record that the kernel gives
// for processes of every user.
const PROC_PIDT_SHORTBSDINFO: c_int = 13;
const SHORT_INFO_SIZE: usize = 64;
const SHORT_INFO_NAME: std::ops::Range<usize> = 16..32;

unsafe extern "C" {
    fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut c_void, size: c_int)
    -> c_int;
}

pub fn env() -> Result<Env> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or("Не задана домашняя папка HOME")?;
    let library = PathBuf::from(home).join("Library");
    let support = library.join("Application Support");
    let preferences = library.join("Preferences/com.wizards.mtga.plist");
    Ok(Env {
        downloads: support.join("com.wizards.mtga/Downloads"),
        state: support.join("MTGA Russifier"),
        arena_running: Box::new(arena_running),
        client_language: Box::new(move || client_language(&preferences)),
        free_space: Box::new(free_space),
    })
}

/// The package inside the application bundle.
pub fn bundled_package() -> Result<PathBuf> {
    let program = std::env::current_exe().map_err(|_| "Не найдена папка приложения")?;
    let contents = program.parent().and_then(Path::parent);
    Ok(contents
        .ok_or("Не найдена папка приложения")?
        .join("Resources/package.db"))
}

/// Asks the kernel directly: the menu checks this every second, without starting processes.
pub fn arena_running() -> Result<bool> {
    let mut pids: Vec<c_int> = vec![0; 1 << 16];
    let count = unsafe {
        proc_listallpids(
            pids.as_mut_ptr().cast(),
            size_of_val(pids.as_slice()) as c_int,
        )
    };
    // A sandbox hides other processes. Then launchd has no name and the answer is unknown.
    if count <= 0 || name(LAUNCHD) != b"launchd" {
        return Err("Не удалось проверить, закрыта ли MTG Arena".into());
    }
    pids.truncate(count as usize);
    Ok(pids.into_iter().any(|pid| name(pid) == b"MTGA"))
}

/// The first 15 bytes of the process name, empty when the process is not visible.
fn name(pid: c_int) -> Vec<u8> {
    let mut info = [0u8; SHORT_INFO_SIZE];
    unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDT_SHORTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            info.len() as c_int,
        )
    };
    let name = info[SHORT_INFO_NAME].split(|byte| *byte == 0).next();
    name.unwrap_or_default().to_vec()
}

/// Reads the file and not the `defaults` domain, so that a substituted HOME works.
fn client_language(preferences: &Path) -> Result<String> {
    let path = NSString::from_str(&preferences.to_string_lossy());
    let values: Option<Retained<NSDictionary<NSString, AnyObject>>> =
        unsafe { msg_send![class!(NSDictionary), dictionaryWithContentsOfFile: &*path] };
    values
        .and_then(|values| values.objectForKey(&NSString::from_str("ClientLanguage")))
        .and_then(|value| value.downcast::<NSString>().ok())
        .map(|language| language.to_string())
        .ok_or_else(|| "Не удалось определить язык Arena".into())
}

fn free_space(path: &Path) -> Result<u64> {
    let path = NSString::from_str(&path.to_string_lossy());
    NSFileManager::defaultManager()
        .attributesOfFileSystemForPath_error(&path)
        .ok()
        .and_then(|values| values.objectForKey(unsafe { NSFileSystemFreeSize }))
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .map(|size| size.as_u64())
        .ok_or_else(|| "Не удалось узнать свободное место на диске".into())
}
