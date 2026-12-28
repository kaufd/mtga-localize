use crate::{Modifiers, PlatformError, Point, Rect, Sample};
use objc2::class;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::Bool;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::CStr;
use std::os::raw::{c_char, c_void};

pub const ARENA_BUNDLE_ID: &str = "com.wizards.mtga";
const LEFT_OPTION_KEY: u16 = 58;
const RIGHT_OPTION_KEY: u16 = 61;
const COMBINED_SESSION_STATE: i32 = 0;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> NSPoint;
    fn CGEventSourceKeyState(state: i32, key: u16) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
}

pub struct Platform;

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

fn visible_area(cursor: Point) -> Option<Rect> {
    let screens = unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        if screens.is_null() {
            return None;
        }
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return None;
        }
        let mut pairs = Vec::with_capacity(count);
        for index in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
            let frame: NSRect = msg_send![screen, frame];
            let visible: NSRect = msg_send![screen, visibleFrame];
            pairs.push((frame, visible));
        }
        pairs
    };
    let primary_height = screens[0].0.size.height;
    let convert = |rect: NSRect| {
        Rect::new(
            rect.origin.x,
            primary_height - rect.origin.y - rect.size.height,
            rect.size.width,
            rect.size.height,
        )
    };
    for (frame, visible) in &screens {
        let frame = convert(*frame);
        if cursor.x >= frame.x
            && cursor.x < frame.right()
            && cursor.y >= frame.y
            && cursor.y < frame.bottom()
        {
            return Some(convert(*visible));
        }
    }
    Some(convert(screens[0].1))
}

fn arena_focused() -> bool {
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return false;
        }
        let bundle_id: *mut AnyObject = msg_send![application, bundleIdentifier];
        if bundle_id.is_null() {
            return false;
        }
        let value: *const c_char = msg_send![bundle_id, UTF8String];
        if value.is_null() {
            return false;
        }
        CStr::from_ptr(value).to_str() == Ok(ARENA_BUNDLE_ID)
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
