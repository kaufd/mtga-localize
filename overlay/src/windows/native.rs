// Win32 side of the adapter: the same functions as `macos`, in the coordinates of `logical`.
use super::{PREFS_KEY, PRESSED, button_poll, is_arena, logical, physical, prefs_value, wide};
use crate::{Modifiers, PlatformError, Point, Rect, Sample};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_LMENU, VK_RBUTTON, VK_RMENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, LWA_ALPHA,
    SM_SWAPBUTTON, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowPos, WM_PAINT, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP,
};

pub struct Platform {
    clicks: Cell<u32>,
    down: Cell<bool>,
}

impl Platform {
    pub fn new() -> Self {
        Self {
            clicks: Cell::new(0),
            down: Cell::new(false),
        }
    }

    pub fn sample(&self) -> Result<Sample, PlatformError> {
        let cursor = cursor().ok_or(PlatformError::Unavailable)?;
        let monitor = monitor(cursor).ok_or(PlatformError::Unavailable)?;
        let at = logical(
            Rect::new(cursor.x as f64, cursor.y as f64, 0., 0.),
            monitor.dpi,
        );
        let pressed = self.left_button();
        Ok(Sample {
            arena_focused: arena_window().is_some(),
            option: modifiers().held(),
            cursor: Point { x: at.x, y: at.y },
            visible: logical(monitor.work, monitor.dpi),
            clicks: self.clicks.get(),
            scrolls: 0,
            pressed,
        })
    }

    fn left_button(&self) -> bool {
        // The key state is physical: with swapped buttons the primary one is VK_RBUTTON.
        let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        let state = unsafe { GetAsyncKeyState(key as i32) } as u16;
        let (pressed, press) = button_poll(state, self.down.get());
        if press {
            self.clicks.set(self.clicks.get().wrapping_add(1));
        }
        self.down.set(pressed);
        pressed
    }
}

// Before any window: GPUI scales by the monitor's DPI only in a per-monitor aware process. Fails
// harmlessly when a manifest already set the awareness.
pub fn dpi_aware() {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn cursor() -> Option<POINT> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

// Both Alt keys, like both Option keys on macOS. AltGr is the right Alt.
fn modifiers() -> Modifiers {
    let down = |key: u16| unsafe { GetAsyncKeyState(key as i32) } as u16 & PRESSED != 0;
    Modifiers {
        left: down(VK_LMENU),
        right: down(VK_RMENU),
    }
}

fn rect(rect: RECT) -> Rect {
    Rect::new(
        rect.left as f64,
        rect.top as f64,
        (rect.right - rect.left) as f64,
        (rect.bottom - rect.top) as f64,
    )
}

struct Monitor {
    handle: HMONITOR,
    frame: Rect,
    work: Rect,
    dpi: u32,
}

// Monitor under a point, in physical pixels.
fn monitor(point: POINT) -> Option<Monitor> {
    unsafe {
        let handle = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let (mut dpi, mut unused) = (0, 0);
        (!handle.is_null()
            && GetMonitorInfoW(handle, &mut info) != 0
            && GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) >= 0
            && dpi > 0)
            .then(|| Monitor {
                handle,
                frame: rect(info.rcMonitor),
                work: rect(info.rcWork),
                dpi,
            })
    }
}

fn process_is_arena(pid: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name.as_mut_ptr(), &mut len)
                != 0;
        CloseHandle(process);
        ok && is_arena(&String::from_utf16_lossy(&name[..len as usize]))
    }
}

// The foreground window while it belongs to MTGA.exe.
fn arena_window() -> Option<HWND> {
    let window = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    let found = !window.is_null()
        && unsafe { GetWindowThreadProcessId(window, &mut pid) } != 0
        && process_is_arena(pid);
    found.then_some(window)
}

// Client area of the focused Arena window, without its title bar and frame. None when Arena is on
// another monitor than the cursor: its rectangle would be in another scale.
pub fn arena_frame() -> Option<Rect> {
    let window = arena_window()?;
    let monitor = monitor(cursor()?)?;
    unsafe {
        let mut client: RECT = zeroed();
        let mut origin = POINT { x: 0, y: 0 };
        (IsIconic(window) == 0
            && MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) == monitor.handle
            && GetClientRect(window, &mut client) != 0
            && ClientToScreen(window, &mut origin) != 0)
            .then(|| {
                let area = Rect::new(
                    origin.x as f64,
                    origin.y as f64,
                    client.right as f64,
                    client.bottom as f64,
                );
                logical(area, monitor.dpi)
            })
    }
}

// Whether the Arena client area covers the whole monitor, as in full screen.
pub fn fills_display(window: Rect) -> bool {
    cursor()
        .and_then(monitor)
        .is_some_and(|monitor| logical(monitor.frame, monitor.dpi) == window)
}

// Arena's draft layout for the account, from its Unity PlayerPrefs: 1 with the deck at the bottom,
// 0 with it on the right.
pub fn column_view(account: &str) -> Option<i64> {
    let key = wide(PREFS_KEY);
    let name = wide(&prefs_value(&format!("{account}.DeckBuilder.ColumnView")));
    // A DWORD fills the low half of the zeroed little-endian buffer.
    let mut value = 0u64;
    let mut size = size_of::<u64>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD | RRF_RT_REG_QWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(value as i64)
}

// The hint window GPUI draws into, taken from this precise GPUI window.
#[derive(Clone, Copy)]
pub struct Native(HWND);

pub fn native(window: &gpui::Window) -> Option<Native> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(Native(handle.hwnd.get() as HWND))
}

// Click-through topmost tool window that never activates. GPUI opens it hidden and with a system
// frame it leaves to Windows; the frame goes here, so the client area is the whole window. Call
// outside `WindowHandle::update`: the style change resizes the client area synchronously.
pub fn configure(native: &Native) {
    unsafe {
        SetWindowLongPtrW(native.0, GWL_STYLE, WS_POPUP as isize);
        let extended = GetWindowLongPtrW(native.0, GWL_EXSTYLE) as u32;
        let extended =
            extended | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        SetWindowLongPtrW(native.0, GWL_EXSTYLE, extended as isize);
        // A layered window stays invisible until its opacity is set.
        SetLayeredWindowAttributes(native.0, 0, 255, LWA_ALPHA);
        SetWindowPos(
            native.0,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

// Places the window in `logical` coordinates. GPUI handles the resize synchronously, so never call
// this inside `WindowHandle::update`.
// simplicity: converts with the monitor under the cursor now, not at the sample; a move to another
// monitor between them misplaces the hint until its bounds change.
pub fn position(native: &Native, bounds: Rect) {
    let Some(monitor) = cursor().and_then(monitor) else {
        return;
    };
    let pixels = physical(bounds, monitor.dpi);
    let place = || unsafe {
        SetWindowPos(
            native.0,
            HWND_TOPMOST,
            pixels.x as i32,
            pixels.y as i32,
            pixels.width as i32,
            pixels.height as i32,
            SWP_NOACTIVATE,
        );
    };
    place();
    // On a monitor of another DPI, GPUI's WM_DPICHANGED handler moves the window to the rectangle
    // Windows suggests, inside the call above. The DPI is settled now, so this placement stays.
    let mut now: RECT = unsafe { zeroed() };
    if unsafe { GetWindowRect(native.0, &mut now) } != 0 && rect(now) != pixels {
        place();
    }
}

pub fn show(native: &Native) {
    unsafe {
        SetWindowPos(
            native.0,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

pub fn hide(native: &Native) {
    unsafe {
        SetWindowPos(
            native.0,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW,
        );
    }
}

// DirectComposition commits each present at once; there is no pending transaction to flush.
pub fn flush() {}

// Draws a pending frame now. Windows sends no WM_PAINT to a hidden window, so the frame shown by
// `show` is drawn here. GPUI updates the window from it: never call inside `WindowHandle::update`.
pub fn display(native: &Native) {
    unsafe { SendMessageW(native.0, WM_PAINT, 0, 0) };
}

// The poll runs on GPUI's timers; Windows has no App Nap to hold off.
pub fn latency_critical() {}

pub fn pass<R>(run: impl FnOnce() -> R) -> R {
    run()
}
