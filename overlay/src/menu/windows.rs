// Windows tray icon with the same items as the macOS status bar menu. Its window procedure runs
// in GPUI's message loop on the main thread.
use super::{CARD_EN, CARD_RU, NONE, PICKED, QUIT, STATUS, UI_EN, UI_RU};
use crate::tr;
use engine::Lang;
use overlay::settings::Settings;
use overlay::windows::{is_arena, wide};
use std::cell::Cell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos, GetSystemMetrics, HICON, HMENU,
    LR_DEFAULTCOLOR, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
    SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, WM_APP, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

// White glyph of resources/menu.png on the hint's background, visible on light and dark taskbars.
const ICON: &[u8] = include_bytes!("../../resources/tray.png");
const CALLBACK: u32 = WM_APP + 1;
// Command identifiers are the pick tags shifted past 0, which TrackPopupMenuEx returns for none.
const COMMAND: isize = 100;
const ICON_ID: u32 = 1;
// PNG resource format version for CreateIconFromResourceEx.
const ICON_VERSION: u32 = 0x0003_0000;

thread_local! {
    // Menu shown on a click, rebuilt by `Menu::update`.
    static POPUP: Cell<HMENU> = const { Cell::new(null_mut()) };
}

pub struct Menu {
    window: HWND,
    icon: HICON,
}

// The start notification. Dropping it removes the balloon if it is still shown.
pub struct Bubble(HWND);

impl Drop for Bubble {
    fn drop(&mut self) {
        let mut data = icon_data(self.0);
        data.uFlags = NIF_INFO;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

// Copies as much of the text as fits, keeping the terminating zero.
fn copy(target: &mut [u16], text: &str) {
    let last = target.len() - 1;
    for (slot, unit) in target[..last]
        .iter_mut()
        .zip(text.encode_utf16().chain([0]))
    {
        *slot = unit;
    }
    target[last] = 0;
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == CALLBACK && matches!(lparam as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
        unsafe {
            let menu = POPUP.replace(null_mut());
            if menu.is_null() {
                return 0;
            }
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Without a foreground owner the menu stays open after a click elsewhere.
            SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let id = TrackPopupMenuEx(menu, flags, at.x, at.y, window, null()) as isize;
            PostMessageW(window, WM_NULL, 0, 0);
            if POPUP.get().is_null() {
                POPUP.set(menu);
            } else {
                DestroyMenu(menu);
            }
            if id >= COMMAND {
                PICKED.store(id - COMMAND, Ordering::Relaxed);
            }
        }
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Menu {
    pub fn new() -> Self {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("MTGAOverlayTray");
            let mut description: WNDCLASSW = zeroed();
            description.lpfnWndProc = Some(procedure);
            description.hInstance = instance;
            description.lpszClassName = class.as_ptr();
            RegisterClassW(&description);
            // Never shown. A message-only window cannot become the foreground owner of the menu.
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            let side = GetSystemMetrics(SM_CXSMICON);
            let icon = CreateIconFromResourceEx(
                ICON.as_ptr(),
                ICON.len() as u32,
                1,
                ICON_VERSION,
                side,
                side,
                LR_DEFAULTCOLOR,
            );
            let mut data = icon_data(window);
            data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            data.uCallbackMessage = CALLBACK;
            data.hIcon = icon;
            copy(&mut data.szTip, "MTGA Overlay");
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                eprintln!("tray icon unavailable");
            }
            Self { window, icon }
        }
    }

    // Rebuilt only when status or settings change.
    pub fn update(
        &self,
        alert: bool,
        status: &[&str],
        settings: Settings,
        _screen_missing: bool,
        _preparing: bool,
    ) {
        let ui = settings.ui;
        unsafe {
            let menu = CreatePopupMenu();
            for key in status {
                add(menu, tr(ui, key), STATUS, false);
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            add(menu, tr(ui, "card-lang"), NONE, false);
            add(menu, "English", CARD_EN, settings.card == Lang::En);
            add(menu, "Русский", CARD_RU, settings.card == Lang::Ru);
            add(menu, tr(ui, "ui-lang"), NONE, false);
            add(menu, "English", UI_EN, ui == Lang::En);
            add(menu, "Русский", UI_RU, ui == Lang::Ru);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            add(menu, tr(ui, "quit"), QUIT, false);
            let old = POPUP.replace(menu);
            if !old.is_null() {
                DestroyMenu(old);
            }
            // The tray has no title next to the icon: the alert goes into the tooltip.
            let mut data = icon_data(self.window);
            data.uFlags = NIF_TIP;
            let tip = if alert {
                format!("MTGA Overlay ⚠ {}", tr(ui, status[0]))
            } else {
                "MTGA Overlay".to_string()
            };
            copy(&mut data.szTip, &tip);
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    // Balloon at the tray icon: the app has no window, so this is the only sign that it has
    // started. Takes no focus.
    pub fn announce(&self, text: &str) -> Bubble {
        let mut data = icon_data(self.window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_NOSOUND;
        copy(&mut data.szInfoTitle, "MTGA Overlay");
        copy(&mut data.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        Bubble(self.window)
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &icon_data(self.window));
            DestroyIcon(self.icon);
            DestroyWindow(self.window);
            DestroyMenu(POPUP.replace(null_mut()));
        }
    }
}

// Status lines are enabled without a command, headers are greyed, choices carry a pick tag.
unsafe fn add(menu: HMENU, title: &str, tag: isize, checked: bool) {
    let (flags, id) = match tag {
        NONE => (MF_GRAYED, 0),
        STATUS => (MF_STRING, 0),
        tag => (MF_STRING, (tag + COMMAND) as usize),
    };
    let flags = if checked { flags | MF_CHECKED } else { flags };
    unsafe { AppendMenuW(menu, flags, id, wide(title).as_ptr()) };
}

pub fn arena_running() -> bool {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more && !found {
            let len = entry.szExeFile.iter().position(|&unit| unit == 0);
            let name = &entry.szExeFile[..len.unwrap_or(entry.szExeFile.len())];
            found = is_arena(&String::from_utf16_lossy(name));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        found
    }
}

// The first preferred interface language, such as "ru-RU", like NSLocale on macOS.
pub fn locale() -> String {
    let mut count = 0;
    let mut buffer = [0u16; 256];
    let mut len = buffer.len() as u32;
    let ok = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buffer.as_mut_ptr(), &mut len)
    } != 0;
    let first = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
    if ok {
        String::from_utf16_lossy(&buffer[..first])
    } else {
        String::new()
    }
}
