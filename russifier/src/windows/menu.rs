//! Tray icon with the same items as the macOS status bar menu.
use super::{arena_running, env, wide};
use crate::Result;
use crate::menu::{Action, Menu, RESTORE_TEXT, RESTORE_TITLE, Row, notice};
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    IDOK, LR_DEFAULTCOLOR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_OKCANCEL,
    MB_SETFOREGROUND, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassW, SM_CXSMICON, SetForegroundWindow, SetTimer, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_DESTROY,
    WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

const TITLE: &str = "MTGA Russifier";
// White glyph of resources/menu.svg on a dark tile, visible on light and dark taskbars.
const ICON: &[u8] = include_bytes!("../../resources/tray.png");
// PNG resource format version for CreateIconFromResourceEx.
const ICON_VERSION: u32 = 0x0003_0000;
const CALLBACK: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
const TIMER_ID: usize = 1;
const TICK_MILLISECONDS: u32 = 1000;

thread_local! {
    // Never borrowed while a menu or a message is open: their loops call `procedure` again.
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

fn with_menu<T>(action: impl FnOnce(&mut Menu) -> T) -> Option<T> {
    MENU.with_borrow_mut(|menu| menu.as_mut().map(action))
}

/// Shows the tray icon until the user quits.
pub fn run(package: PathBuf) -> Result<()> {
    MENU.set(Some(Menu::new(package, env, arena_running)));
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("MTGARussifierTray");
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
        let mut data = icon_data(window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = CALLBACK;
        let size = GetSystemMetrics(SM_CXSMICON);
        data.hIcon = CreateIconFromResourceEx(
            ICON.as_ptr(),
            ICON.len() as u32,
            1,
            ICON_VERSION,
            size,
            size,
            LR_DEFAULTCOLOR,
        );
        copy(&mut data.szTip, TITLE);
        if window.is_null() || Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            let error = "Не удалось показать значок в области уведомлений";
            message(null_mut(), TITLE, error, MB_OK);
            return Err(error.into());
        }
        // The program has no window, so this is the only sign that it has started.
        let mut data = icon_data(window);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_NOSOUND;
        copy(&mut data.szInfoTitle, TITLE);
        copy(&mut data.szInfo, "Нажмите на значок, чтобы открыть меню");
        Shell_NotifyIconW(NIM_MODIFY, &data);

        SetTimer(window, TIMER_ID, TICK_MILLISECONDS, None);
        let mut event: MSG = zeroed();
        while GetMessageW(&mut event, null_mut(), 0, 0) > 0 {
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
    }
    Ok(())
}

unsafe extern "system" fn procedure(
    window: HWND,
    event: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match event {
        CALLBACK if matches!(lparam as u32, WM_LBUTTONUP | WM_RBUTTONUP) => {
            match unsafe { pick(window) } {
                Some(Action::Install) => {
                    with_menu(Menu::install);
                }
                Some(Action::Restore) => {
                    let flags = MB_OKCANCEL | MB_ICONQUESTION;
                    if message(window, RESTORE_TITLE, RESTORE_TEXT, flags) {
                        with_menu(Menu::restore);
                    }
                }
                Some(Action::Quit) => {
                    unsafe { DestroyWindow(window) };
                }
                None => {}
            }
            tip(window);
            0
        }
        WM_TIMER => {
            if let Some((changed, finished)) = with_menu(Menu::update) {
                if changed {
                    tip(window);
                }
                for result in finished {
                    let (title, text) = notice(result);
                    message(window, title, &text, MB_OK | MB_ICONINFORMATION);
                }
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(window, event, wparam, lparam) },
    }
}

/// Opens the menu at the cursor and returns the chosen action.
unsafe fn pick(window: HWND) -> Option<Action> {
    let rows = with_menu(|menu| menu.rows())?;
    // Command identifiers are positions from 1: TrackPopupMenuEx returns 0 for no choice.
    let mut actions = Vec::new();
    unsafe {
        let menu = CreatePopupMenu();
        for row in rows {
            match row {
                Row::Text(text) => {
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&label(&text)).as_ptr());
                }
                Row::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                Row::Button {
                    title,
                    action,
                    enabled,
                } => {
                    actions.push(action);
                    let state = if enabled { 0 } else { MF_GRAYED };
                    AppendMenuW(menu, MF_STRING | state, actions.len(), wide(title).as_ptr());
                }
            }
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without a foreground owner the menu stays open after a click elsewhere.
        SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let id = TrackPopupMenuEx(menu, flags, at.x, at.y, window, null());
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        let position = usize::try_from(id).ok()?.checked_sub(1)?;
        actions.get(position).copied()
    }
}

/// One menu line: `&` would underline a letter and a line break would be lost.
fn label(text: &str) -> String {
    text.replace('&', "&&").replace('\n', " ")
}

/// The tray has no title next to the icon: the work in progress goes into the tooltip.
fn tip(window: HWND) {
    let busy = with_menu(|menu| menu.busy()).unwrap_or(false);
    let mut data = icon_data(window);
    data.uFlags = NIF_TIP;
    let text = if busy {
        "MTGA Russifier: идёт работа…"
    } else {
        TITLE
    };
    copy(&mut data.szTip, text);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Returns whether OK was pressed.
fn message(window: HWND, title: &str, text: &str, flags: u32) -> bool {
    let (title, text) = (wide(title), wide(text));
    let flags = flags | MB_SETFOREGROUND;
    unsafe { MessageBoxW(window, text.as_ptr(), title.as_ptr(), flags) == IDOK }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

/// Copies as much of the text as fits, keeping the terminating zero.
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
