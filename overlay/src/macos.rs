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

// Use the NSWindow belonging to this precise GPUI view, never a global window list.
fn native_window(window: &gpui::Window) -> Option<&AnyObject> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    unsafe {
        let view = handle.ns_view.cast::<AnyObject>().as_ref();
        let native: *mut AnyObject = msg_send![view, window];
        native.as_ref()
    }
}

pub fn configure(window: &gpui::Window) {
    let Some(native) = native_window(window) else {
        return;
    };
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: Bool = msg_send![app,setActivationPolicy:1isize];
        let _: () = msg_send![native,setIgnoresMouseEvents:Bool::YES];
        let _: () = msg_send![native,setHidesOnDeactivate:Bool::NO];
        let _: () = msg_send![native,setHasShadow:Bool::NO];
    }
}

// Keeps our NSWindow on the main thread so it can be resized outside a GPUI window update.
pub fn native(window: &gpui::Window) -> Option<Retained<AnyObject>> {
    let native = native_window(window)?;
    unsafe { Retained::retain(native as *const AnyObject as *mut AnyObject) }
}

// Sets the frame in top-left logical coordinates. AppKit resizes synchronously and GPUI then
// updates the same window, so never call this inside `WindowHandle::update`.
pub fn position(native: &AnyObject, bounds: Rect) {
    unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let first: *mut AnyObject = msg_send![screens, firstObject];
        let frame: NSRect = msg_send![first, frame];
        let rect = NSRect::new(
            NSPoint::new(bounds.x, frame.size.height - bounds.y - bounds.height),
            NSSize::new(bounds.width, bounds.height),
        );
        let _: () = msg_send![native, setFrame: rect, display: Bool::YES];
    }
}
