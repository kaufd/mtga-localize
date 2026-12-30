// System menu: the macOS status bar item or the Windows tray icon. A pick is only recorded by the
// native menu and handled by the GPUI loop.
use engine::Lang;
use std::sync::atomic::{AtomicIsize, Ordering};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

const NONE: isize = -1;
// Enabled without an action: a disabled item is grey and reads as unavailable.
const STATUS: isize = -2;
const QUIT: isize = 0;
const CARD_EN: isize = 1;
const CARD_RU: isize = 2;
const UI_EN: isize = 3;
const UI_RU: isize = 4;
const SCREEN: isize = 5;

static PICKED: AtomicIsize = AtomicIsize::new(NONE);

#[derive(Clone, Copy)]
pub enum Pick {
    Quit,
    Card(Lang),
    Ui(Lang),
    EnableScreen,
}

pub fn take() -> Option<Pick> {
    match PICKED.swap(NONE, Ordering::Relaxed) {
        QUIT => Some(Pick::Quit),
        CARD_EN => Some(Pick::Card(Lang::En)),
        CARD_RU => Some(Pick::Card(Lang::Ru)),
        UI_EN => Some(Pick::Ui(Lang::En)),
        UI_RU => Some(Pick::Ui(Lang::Ru)),
        SCREEN => Some(Pick::EnableScreen),
        _ => None,
    }
}
