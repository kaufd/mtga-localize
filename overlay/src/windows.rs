// Windows adapter. The parts below need no Win32 calls and build on every platform, so their tests
// run on macOS too; the system calls are in `native`.
use crate::Rect;
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
mod native;
#[cfg(target_os = "windows")]
pub use native::*;

pub const ARENA_EXE: &str = "MTGA.exe";
// Unity keeps Arena's PlayerPrefs, macOS `com.wizards.mtga`, under this key of HKEY_CURRENT_USER.
pub const PREFS_KEY: &str = r"Software\Wizards Of The Coast\MTGA";
const DEFAULT_DPI: f64 = 96.;
pub(crate) const PRESSED: u16 = 0x8000;

// UTF-16 with a terminating zero, as the Win32 wide string calls expect.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// Whether a process image path or file name is Arena's executable.
pub fn is_arena(image: &str) -> bool {
    image
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(ARENA_EXE))
}

// The coordinates the Windows adapter reports: physical screen pixels divided by the scale of the
// monitor under the cursor. Within that monitor they are GPUI's logical pixels, so the shared
// `place`, `area` and layouts work unchanged; across monitors of different scale they are not
// continuous, and every rectangle compared with the cursor comes from the cursor's monitor.
pub fn logical(physical: Rect, dpi: u32) -> Rect {
    let scale = dpi as f64 / DEFAULT_DPI;
    Rect::new(
        physical.x / scale,
        physical.y / scale,
        physical.width / scale,
        physical.height / scale,
    )
}

// Inverse of `logical`, rounded to whole pixels.
pub fn physical(logical: Rect, dpi: u32) -> Rect {
    let scale = dpi as f64 / DEFAULT_DPI;
    Rect::new(
        (logical.x * scale).round(),
        (logical.y * scale).round(),
        (logical.width * scale).round(),
        (logical.height * scale).round(),
    )
}

// One poll of the primary button from GetAsyncKeyState: whether it is down, and whether it went
// down since the previous poll, also when it is already up again. Windows has no system press
// counter, so presses are counted between polls.
pub fn button_poll(state: u16, was_down: bool) -> (bool, bool) {
    // Set when the key went down after the previous call; Windows calls it unreliable, a hint.
    const DOWN_SINCE: u16 = 1;
    let down = state & PRESSED != 0;
    (down, (down && !was_down) || state & DOWN_SINCE != 0)
}

// Registry value name of a Unity PlayerPrefs key: the key, "_h" and its djb2-xor hash.
pub fn prefs_value(key: &str) -> String {
    let hash = key
        .bytes()
        .fold(5381u32, |hash, byte| hash.wrapping_mul(33) ^ byte as u32);
    format!("{key}_h{hash}")
}

// Player.log and the settings file from %USERPROFILE% and %APPDATA%.
pub fn locations(profile: &Path, appdata: &Path) -> (PathBuf, PathBuf) {
    let logs: PathBuf = ["AppData", "LocalLow", "Wizards Of The Coast", "MTGA"]
        .iter()
        .collect();
    (
        profile.join(logs).join("Player.log"),
        appdata.join("MTGA Overlay").join("settings.conf"),
    )
}

// The portable build keeps the card database next to overlay.exe.
pub fn bundled_db(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("cards.db"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_process_name() {
        assert!(is_arena(
            r"C:\Program Files\Wizards of the Coast\MTGA\MTGA.exe"
        ));
        assert!(is_arena("mtga.EXE"));
        assert!(!is_arena(r"C:\Games\MTGA\MTGALauncher.exe"));
        assert!(!is_arena(r"C:\MTGA.exe\other.exe"));
        assert!(!is_arena(""));
    }

    #[test]
    fn scale_round_trip_keeps_negative_origins() {
        // A 150% monitor left of and above the primary one.
        let work = Rect::new(-2880., -240., 2880., 1620.);
        let scaled = logical(work, 144);
        assert_eq!(scaled, Rect::new(-1920., -160., 1920., 1080.));
        assert_eq!(physical(scaled, 144), work);
        assert_eq!(logical(work, 96), work);
    }

    #[test]
    fn placed_hint_stays_on_the_cursor_monitor() {
        let work = logical(Rect::new(-2880., -240., 2880., 1580.), 144);
        let cursor = logical(Rect::new(-1., 1339., 0., 0.), 144);
        let size = crate::Size {
            width: 420.,
            height: 300.,
        };
        let hint = crate::place(
            crate::Point {
                x: cursor.x,
                y: cursor.y,
            },
            size,
            work,
        );
        assert!(work.contains_rect(hint));
        let pixels = physical(hint, 144);
        assert!(pixels.right() <= 0. && pixels.bottom() <= 1340.);
    }

    #[test]
    fn presses_between_polls() {
        assert_eq!(button_poll(0x8000, false), (true, true));
        assert_eq!(button_poll(0x8001, false), (true, true));
        assert_eq!(button_poll(0x8000, true), (true, false));
        // Pressed and released between two polls.
        assert_eq!(button_poll(0x0001, false), (false, true));
        // Released and pressed again between two polls.
        assert_eq!(button_poll(0x8001, true), (true, true));
        assert_eq!(button_poll(0, true), (false, false));
    }

    #[test]
    fn unity_prefs_names() {
        // Value names Unity writes for its own keys in every game's registry folder.
        assert_eq!(
            prefs_value("UnityGraphicsQuality"),
            "UnityGraphicsQuality_h1669003810"
        );
        assert_eq!(
            prefs_value("Screenmanager Resolution Width"),
            "Screenmanager Resolution Width_h182942802"
        );
    }

    #[test]
    fn paths() {
        let profile = Path::new("Users").join("player");
        let (log, config) = locations(&profile, Path::new("Roaming"));
        let parts: Vec<_> = log.strip_prefix(&profile).unwrap().iter().collect();
        let expected = [
            "AppData",
            "LocalLow",
            "Wizards Of The Coast",
            "MTGA",
            "Player.log",
        ];
        assert_eq!(parts, expected.map(std::ffi::OsStr::new));
        assert_eq!(
            config,
            Path::new("Roaming")
                .join("MTGA Overlay")
                .join("settings.conf")
        );
        let db = bundled_db(&Path::new("portable").join("overlay.exe")).unwrap();
        assert_eq!(db, Path::new("portable").join("cards.db"));
    }
}
