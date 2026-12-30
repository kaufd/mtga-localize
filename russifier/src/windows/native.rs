//! Win32 side: the same functions as in `macos`.
use super::{ARENA_EXE, PREFS_KEY, find_downloads, language, prefs_value, steam_libraries, wide};
use crate::Result;
use crate::install::Env;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW,
};

pub fn env() -> Result<Env> {
    let local = folder("LOCALAPPDATA").ok_or("Не задана папка LOCALAPPDATA")?;
    Ok(Env {
        downloads: find_downloads(folder("MTGA_DIR"), candidates())?,
        state: local.join("MTGA Russifier"),
        arena_running: Box::new(arena_running),
        client_language: Box::new(client_language),
        free_space: Box::new(free_space),
    })
}

fn folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Folders where the Wizards installer, Epic Games and Steam put Arena.
fn candidates() -> Vec<PathBuf> {
    let programs = folder("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    let mut candidates = vec![
        programs.join(r"Wizards of the Coast\MTGA"),
        programs.join(r"Epic Games\MagicTheGathering"),
    ];
    let steam = registry(r"Software\Valve\Steam", "SteamPath", RRF_RT_REG_SZ)
        .map(|value| {
            let units: Vec<u16> = value
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|unit| *unit != 0)
                .collect();
            PathBuf::from(String::from_utf16_lossy(&units))
        })
        .unwrap_or_else(|| r"C:\Program Files (x86)\Steam".into());
    let libraries = std::fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf"));
    let mut libraries = steam_libraries(&libraries.unwrap_or_default());
    libraries.push(steam);
    candidates.extend(
        libraries
            .iter()
            .map(|library| library.join(r"steamapps\common\MTGA")),
    );
    candidates
}

/// The portable folder keeps the package next to the programs.
pub fn bundled_package() -> Result<PathBuf> {
    let program = std::env::current_exe().map_err(|_| "Не найдена папка программы")?;
    Ok(program.with_file_name("package.db"))
}

pub fn arena_running() -> Result<bool> {
    let unknown = || "Не удалось проверить, закрыта ли MTG Arena".to_string();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(unknown());
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // The list is never empty, so a failed first step means that it could not be read.
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        let listed = more;
        let mut found = false;
        while more && !found {
            let length = entry.szExeFile.iter().position(|&unit| unit == 0);
            let name = &entry.szExeFile[..length.unwrap_or(entry.szExeFile.len())];
            found = String::from_utf16_lossy(name).eq_ignore_ascii_case(ARENA_EXE);
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        if listed { Ok(found) } else { Err(unknown()) }
    }
}

fn client_language() -> Result<String> {
    registry(PREFS_KEY, &prefs_value("ClientLanguage"), RRF_RT_REG_BINARY)
        .and_then(|value| language(&value))
        .ok_or_else(|| "Не удалось определить язык Arena".into())
}

/// A value of HKEY_CURRENT_USER that has the given type and fits into 1 KB.
fn registry(key: &str, name: &str, kind: u32) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(name));
    let mut value = vec![0u8; 1024];
    let mut size = value.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            kind,
            null_mut(),
            value.as_mut_ptr().cast::<c_void>(),
            &mut size,
        )
    };
    value.truncate(size as usize);
    (status == ERROR_SUCCESS).then_some(value)
}

fn free_space(path: &Path) -> Result<u64> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    let done =
        unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut available, null_mut(), null_mut()) };
    if done == 0 {
        return Err("Не удалось узнать свободное место на диске".into());
    }
    Ok(available)
}
