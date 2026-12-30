use crate::{Modifiers, PlatformError, Point, Rect, Sample};
use objc2::class;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::Bool;
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::CStr;
use std::os::raw::{c_char, c_void};

pub const ARENA_BUNDLE_ID: &str = "com.wizards.mtga";
const LEFT_OPTION_KEY: u16 = 58;
const RIGHT_OPTION_KEY: u16 = 61;
const COMBINED_SESSION_STATE: i32 = 0;
const LEFT_MOUSE_DOWN: u32 = 1;
const SCROLL_WHEEL: u32 = 22;
const LEFT_BUTTON: u32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
#[allow(non_upper_case_globals)]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> NSPoint;
    fn CGEventSourceKeyState(state: i32, key: u16) -> u8;
    fn CGEventSourceCounterForEventType(state: i32, kind: u32) -> u32;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *const c_void;
    fn CGRectMakeWithDictionaryRepresentation(dict: *const c_void, rect: *mut NSRect) -> bool;
    static kCGWindowOwnerPID: *const c_void;
    static kCGWindowAlpha: *const c_void;
    static kCGWindowBounds: *const c_void;
    static kCGWindowNumber: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(value: *const c_void) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> bool;
    fn CFStringCreateWithBytes(
        allocator: *const c_void,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: bool,
    ) -> *const c_void;
    fn CFPreferencesAppSynchronize(app: *const c_void) -> bool;
    fn CFPreferencesCopyAppValue(key: *const c_void, app: *const c_void) -> *const c_void;
}

const ON_SCREEN_ONLY: u32 = 1;
const NUMBER_SINT64: isize = 4;
const NUMBER_FLOAT64: isize = 6;
const UTF8: u32 = 0x0800_0100;

pub mod screen;

pub struct Platform;

impl Default for Platform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&self) -> Result<Sample, PlatformError> {
        let cursor = cursor_position().ok_or(PlatformError::Unavailable)?;
        let visible = visible_area(cursor).ok_or(PlatformError::Unavailable)?;
        let modifiers = modifiers();
        Ok(Sample {
            arena_focused: arena_focused(),
            option: modifiers.held(),
            cursor,
            visible,
            clicks: unsafe {
                CGEventSourceCounterForEventType(COMBINED_SESSION_STATE, LEFT_MOUSE_DOWN)
            },
            scrolls: unsafe {
                CGEventSourceCounterForEventType(COMBINED_SESSION_STATE, SCROLL_WHEEL)
            },
            pressed: unsafe { CGEventSourceButtonState(COMBINED_SESSION_STATE, LEFT_BUTTON) },
        })
    }
}

fn cursor_position() -> Option<Point> {
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let location = CGEventGetLocation(event);
        CFRelease(event.cast());
        Some(Point {
            x: location.x,
            y: location.y,
        })
    }
}

fn modifiers() -> Modifiers {
    unsafe {
        Modifiers {
            left: CGEventSourceKeyState(COMBINED_SESSION_STATE, LEFT_OPTION_KEY) != 0,
            right: CGEventSourceKeyState(COMBINED_SESSION_STATE, RIGHT_OPTION_KEY) != 0,
        }
    }
}

struct Display {
    screen: *mut AnyObject,
    frame: Rect,
    visible: Rect,
}

// Displays in the cursor's coordinates: points from the top-left corner of the main display. The
// screens are autoreleased: use them within the current pass.
fn displays() -> Vec<Display> {
    let screens = unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        if screens.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![screens, count];
        let mut screens_info = Vec::with_capacity(count);
        for index in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
            let frame: NSRect = msg_send![screen, frame];
            let visible: NSRect = msg_send![screen, visibleFrame];
            screens_info.push((screen, frame, visible));
        }
        screens_info
    };
    let Some(primary_height) = screens.first().map(|(_, frame, _)| frame.size.height) else {
        return Vec::new();
    };
    let convert = |rect: NSRect| {
        Rect::new(
            rect.origin.x,
            primary_height - rect.origin.y - rect.size.height,
            rect.size.width,
            rect.size.height,
        )
    };
    screens
        .into_iter()
        .map(|(screen, frame, visible)| Display {
            screen,
            frame: convert(frame),
            visible: convert(visible),
        })
        .collect()
}

fn visible_area(cursor: Point) -> Option<Rect> {
    let displays = displays();
    let display = displays
        .iter()
        .find(|display| {
            let frame = display.frame;
            cursor.x >= frame.x
                && cursor.x < frame.right()
                && cursor.y >= frame.y
                && cursor.y < frame.bottom()
        })
        .or(displays.first())?;
    Some(display.visible)
}

// Whether the window covers a whole display, or all of it below the camera housing, as Arena's
// full screen does. On the measured notched MacBook the full-screen window sits one point below
// the `safeAreaInsets` line, so that exact area is accepted too, with the other edges strict.
fn fills(window: Rect, frame: Rect, top: f64) -> bool {
    let below = Rect::new(frame.x, frame.y + top, frame.width, frame.height - top);
    let lowered = Rect::new(
        frame.x,
        frame.y + top + 1.,
        frame.width,
        frame.height - top - 1.,
    );
    window == frame || window == below || (top > 0. && window == lowered)
}

// A titled window shifts the play area from where `area` puts it.
pub fn fills_display(window: Rect) -> bool {
    displays().iter().any(|display| {
        // `safeAreaInsets` appeared in macOS 12; older systems have no camera housing.
        let top = if objc2::available!(macos = 12.0) {
            let insets: NSEdgeInsets = unsafe { msg_send![display.screen, safeAreaInsets] };
            insets.top
        } else {
            0.
        };
        fills(window, display.frame, top)
    })
}

// Frame of Arena's largest window while Arena is the frontmost application.
pub fn arena_frame() -> Option<Rect> {
    arena_pid().and_then(arena_window)
}

fn arena_focused() -> bool {
    arena_pid().is_some()
}

// Process of Arena while it is the frontmost application.
pub fn arena_pid() -> Option<i32> {
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return None;
        }
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return None;
        }
        let bundle_id: *mut AnyObject = msg_send![application, bundleIdentifier];
        if bundle_id.is_null() {
            return None;
        }
        let value: *const c_char = msg_send![bundle_id, UTF8String];
        if value.is_null() || CStr::from_ptr(value).to_str() != Ok(ARENA_BUNDLE_ID) {
            return None;
        }
        Some(msg_send![application, processIdentifier])
    }
}

fn cf_number<T: Default>(value: *const c_void, kind: isize) -> Option<T> {
    unsafe {
        let mut out = T::default();
        (!value.is_null()
            && CFGetTypeID(value) == CFNumberGetTypeID()
            && CFNumberGetValue(value, kind, (&raw mut out).cast()))
        .then_some(out)
    }
}

fn number<T: Default>(dict: *const c_void, key: *const c_void, kind: isize) -> Option<T> {
    cf_number(unsafe { CFDictionaryGetValue(dict, key) }, kind)
}

// Frame of the largest visible opaque window of the process, in the cursor's coordinates: points
// from the top-left corner of the main display. Needs no screen recording permission.
pub fn arena_window_info(pid: i32) -> Option<(i64, Rect)> {
    unsafe {
        let windows = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0);
        if windows.is_null() {
            return None;
        }
        let mut largest: Option<(i64, Rect)> = None;
        for index in 0..CFArrayGetCount(windows) {
            let window = CFArrayGetValueAtIndex(windows, index);
            let bounds = CFDictionaryGetValue(window, kCGWindowBounds);
            let mut frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(0., 0.));
            if number::<i64>(window, kCGWindowOwnerPID, NUMBER_SINT64) == Some(pid.into())
                && number::<f64>(window, kCGWindowAlpha, NUMBER_FLOAT64) == Some(1.)
                && !bounds.is_null()
                && CGRectMakeWithDictionaryRepresentation(bounds, &mut frame)
            {
                let rect = Rect::new(
                    frame.origin.x,
                    frame.origin.y,
                    frame.size.width,
                    frame.size.height,
                );
                if largest.is_none_or(|(_, l)| l.width * l.height < rect.width * rect.height)
                    && let Some(id) = number::<i64>(window, kCGWindowNumber, NUMBER_SINT64)
                {
                    largest = Some((id, rect));
                }
            }
        }
        CFRelease(windows);
        largest
    }
}

pub fn arena_window(pid: i32) -> Option<Rect> {
    arena_window_info(pid).map(|(_, rect)| rect)
}

fn cf_string(text: &str) -> *const c_void {
    unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            text.as_ptr(),
            text.len() as isize,
            UTF8,
            false,
        )
    }
}

// Arena's draft layout for the account: 1 with the deck at the bottom, 0 with it on the right.
pub fn column_view(account: &str) -> Option<i64> {
    unsafe {
        let app = cf_string(ARENA_BUNDLE_ID);
        let key = cf_string(&format!("{account}.DeckBuilder.ColumnView"));
        // Arena writes the preferences file seconds after a switch; synchronizing drops the cache.
        CFPreferencesAppSynchronize(app);
        let value = CFPreferencesCopyAppValue(key, app);
        let layout = cf_number::<i64>(value, NUMBER_SINT64);
        if !value.is_null() {
            CFRelease(value);
        }
        CFRelease(key);
        CFRelease(app);
        layout
    }
}

// The NSView GPUI draws into, taken from this precise GPUI window, never a global window list.
fn native_view(window: &gpui::Window) -> Option<&AnyObject> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(unsafe { handle.ns_view.cast::<AnyObject>().as_ref() })
}

fn window_of(view: &AnyObject) -> *mut AnyObject {
    unsafe { msg_send![view, window] }
}

pub fn configure(window: &gpui::Window) {
    let Some(view) = native_view(window) else {
        return;
    };
    let native = window_of(view);
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: Bool = msg_send![app,setActivationPolicy:1isize];
        let _: () = msg_send![native,setIgnoresMouseEvents:Bool::YES];
        let _: () = msg_send![native,setHidesOnDeactivate:Bool::NO];
        let _: () = msg_send![native,setHasShadow:Bool::NO];
    }
}

pub type Native = Retained<AnyObject>;

// Keeps GPUI's NSView on the main thread so the window can be moved, shown and redrawn
// outside a GPUI window update.
pub fn native(window: &gpui::Window) -> Option<Retained<AnyObject>> {
    let view = native_view(window)?;
    unsafe { Retained::retain(view as *const AnyObject as *mut AnyObject) }
}

// Sets the frame in top-left logical coordinates. AppKit resizes synchronously and GPUI then
// updates the same window, so never call this inside `WindowHandle::update`.
pub fn position(view: &AnyObject, bounds: Rect) {
    unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let first: *mut AnyObject = msg_send![screens, firstObject];
        let frame: NSRect = msg_send![first, frame];
        let rect = NSRect::new(
            NSPoint::new(bounds.x, frame.size.height - bounds.y - bounds.height),
            NSSize::new(bounds.width, bounds.height),
        );
        let _: () = msg_send![window_of(view), setFrame: rect, display: Bool::YES];
    }
}

// Window opacity is applied by the window server, without a GPUI frame.
pub fn show(view: &AnyObject) {
    unsafe {
        let _: () = msg_send![window_of(view), setAlphaValue: 1.0f64];
    }
}

pub fn hide(view: &AnyObject) {
    unsafe {
        let _: () = msg_send![window_of(view), setAlphaValue: 0.0f64];
    }
    flush();
}

// Commits pending changes now instead of at the end of this run loop pass. The commit may
// call GPUI's `displayLayer:`, so never call this inside `WindowHandle::update`.
pub fn flush() {
    unsafe {
        let _: () = msg_send![class!(CATransaction), flush];
    }
}

// Keeps App Nap from stretching the 12 ms poll of this windowless agent app. Idle system
// sleep stays allowed. The activity lasts while the returned token is held.
pub fn latency_critical() -> Option<Retained<AnyObject>> {
    // NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical
    const OPTIONS: u64 = (0x00FF_FFFF & !(1 << 20)) | 0xFF_0000_0000;
    unsafe {
        let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
        let reason: *mut AnyObject =
            msg_send![class!(NSString), stringWithUTF8String: c"Card hint polling".as_ptr()];
        let token: *mut AnyObject =
            msg_send![info, beginActivityWithOptions: OPTIONS, reason: reason];
        Retained::retain(token)
    }
}

// GPUI's `displayLayer:` draws and presents a frame synchronously, without waiting for its
// display link. GPUI updates the window from it, so never call this inside `WindowHandle::update`.
pub fn display(view: &AnyObject) {
    unsafe {
        let layer: *mut AnyObject = msg_send![view, layer];
        let _: () = msg_send![layer, display];
    }
}

// AppKit objects autoreleased by one poll pass are freed at its end, not by whatever pool the
// dispatch queue happens to drain.
pub fn pass<R>(run: impl FnOnce() -> R) -> R {
    objc2::rc::autoreleasepool(|_| run())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1728.,
        height: 1117.,
    };
    const NOTCH: f64 = 32.;

    #[test]
    fn full_screen_matches_frame_and_area_below_notch() {
        assert!(fills(FRAME, FRAME, NOTCH));
        assert!(fills(FRAME, FRAME, 0.));
        assert!(fills(Rect::new(0., 32., 1728., 1085.), FRAME, NOTCH));
        // The measured full-screen window sits one point below the notch area.
        assert!(fills(Rect::new(0., 33., 1728., 1084.), FRAME, NOTCH));
    }

    #[test]
    fn lowered_area_requires_a_notch_and_stays_exact() {
        assert!(!fills(Rect::new(0., 1., 1728., 1116.), FRAME, 0.));
        assert!(!fills(Rect::new(0., 34., 1728., 1083.), FRAME, NOTCH));
        assert!(!fills(Rect::new(0., 31., 1728., 1086.), FRAME, NOTCH));
    }

    #[test]
    fn shifted_sized_and_titled_windows_are_rejected() {
        assert!(!fills(Rect::new(1., 33., 1728., 1084.), FRAME, NOTCH));
        assert!(!fills(Rect::new(0., 33., 1727., 1084.), FRAME, NOTCH));
        assert!(!fills(Rect::new(0., 33., 1728., 1083.), FRAME, NOTCH));
        // A titled window whose bottom edge meets the display's.
        assert!(!fills(Rect::new(0., 23., 1728., 1094.), FRAME, NOTCH));
        assert!(!fills(Rect::new(0., 23., 1728., 1094.), FRAME, 0.));
    }

    #[test]
    fn negative_monitor_matches_and_rejects_shifted_window() {
        let frame = Rect::new(-1920., -180., 1728., 1117.);
        assert!(fills(frame, frame, NOTCH));
        assert!(fills(
            Rect::new(-1920., -180. + 32., 1728., 1085.),
            frame,
            NOTCH
        ));
        assert!(fills(
            Rect::new(-1920., -180. + 33., 1728., 1084.),
            frame,
            NOTCH
        ));
        assert!(!fills(
            Rect::new(-1920., -180. + 34., 1728., 1083.),
            frame,
            NOTCH
        ));
        assert!(!fills(
            Rect::new(-1920. + 1., -180. + 33., 1728., 1084.),
            frame,
            NOTCH
        ));
    }
}
