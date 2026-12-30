// Native macOS status bar menu. Clicks are only recorded here and handled by the GPUI loop.
use super::{CARD_EN, CARD_RU, NONE, PICKED, QUIT, SCREEN, STATUS, UI_EN, UI_RU};
use crate::tr;
use engine::Lang;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{ClassType, class, define_class, msg_send, sel};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use overlay::settings::Settings;
use std::sync::atomic::Ordering;

const VARIABLE_LENGTH: f64 = -1.0;
// Twice the shown size, for Retina displays. Source: resources/menu.svg.
const ICON: &[u8] = include_bytes!("../../resources/menu.png");
const IMAGE_LEFT: usize = 2;
// NSPopoverBehaviorTransient: a click elsewhere closes the bubble.
const TRANSIENT: isize = 1;
const MIN_Y_EDGE: usize = 1;

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Target does not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "MTGAOverlayMenuTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            PICKED.store(tag, Ordering::Relaxed);
        }
    }
);

pub struct Menu {
    item: Retained<AnyObject>,
    target: Retained<Target>,
}

pub struct Bubble(Retained<AnyObject>);

impl Drop for Bubble {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&*self.0, close];
        }
    }
}

impl Menu {
    pub fn new() -> Self {
        unsafe {
            let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
            let item: Retained<AnyObject> = msg_send![bar, statusItemWithLength: VARIABLE_LENGTH];
            let image: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
            let image: Retained<AnyObject> =
                msg_send![image, initWithData: &*NSData::with_bytes(ICON)];
            let _: () = msg_send![&*image, setSize: NSSize::new(18., 18.)];
            // macOS recolours a template image for light, dark and highlighted menu bars.
            let _: () = msg_send![&*image, setTemplate: Bool::YES];
            let button: *mut AnyObject = msg_send![&*item, button];
            let _: () = msg_send![button, setImage: &*image];
            let _: () = msg_send![button, setImagePosition: IMAGE_LEFT];
            let name = NSString::from_str("MTGA Overlay");
            let _: () = msg_send![button, setToolTip: &*name];
            let _: () = msg_send![button, setAccessibilityLabel: &*name];
            Self {
                item,
                target: msg_send![Target::class(), new],
            }
        }
    }

    // Rebuilt only when status or settings change.
    pub fn update(
        &self,
        alert: bool,
        status: &[&str],
        settings: Settings,
        screen_missing: bool,
        preparing: bool,
    ) {
        let ui = settings.ui;
        unsafe {
            let button: *mut AnyObject = msg_send![&*self.item, button];
            let title = NSString::from_str(if alert { "⚠︎" } else { "" });
            let _: () = msg_send![button, setTitle: &*title];
            let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            let _: () = msg_send![&*menu, setAutoenablesItems: Bool::NO];
            for key in status {
                self.add(&menu, tr(ui, key), STATUS, false, 0);
            }
            if preparing {
                self.add(&menu, tr(ui, "screen-preparing"), STATUS, false, 0);
            }
            if screen_missing {
                self.add(&menu, tr(ui, "screen-enable"), SCREEN, false, 0);
            }
            self.separator(&menu);
            self.add(&menu, tr(ui, "card-lang"), NONE, false, 0);
            self.add(&menu, "English", CARD_EN, settings.card == Lang::En, 1);
            self.add(&menu, "Русский", CARD_RU, settings.card == Lang::Ru, 1);
            self.add(&menu, tr(ui, "ui-lang"), NONE, false, 0);
            self.add(&menu, "English", UI_EN, ui == Lang::En, 1);
            self.add(&menu, "Русский", UI_RU, ui == Lang::Ru, 1);
            self.separator(&menu);
            self.add(&menu, tr(ui, "quit"), QUIT, false, 0);
            let _: () = msg_send![&*self.item, setMenu: &*menu];
        }
    }

    // Bubble under the menu bar icon. The app has no window or Dock icon, so this is the only sign
    // that it has started. Needs no notification permission and takes no focus.
    pub fn announce(&self, text: &str) -> Bubble {
        const WIDTH: f64 = 320.;
        const PADDING: f64 = 14.;
        unsafe {
            let label: Retained<AnyObject> = msg_send![
                class!(NSTextField),
                wrappingLabelWithString: &*NSString::from_str(text)
            ];
            let _: () = msg_send![&*label, setSelectable: Bool::NO];
            let _: () = msg_send![&*label, setPreferredMaxLayoutWidth: WIDTH];
            let size: NSSize = msg_send![&*label, fittingSize];
            let frame = NSRect::new(NSPoint::new(PADDING, PADDING), size);
            let _: () = msg_send![&*label, setFrame: frame];
            let outer = NSSize::new(size.width + 2. * PADDING, size.height + 2. * PADDING);
            let view: Allocated<AnyObject> = msg_send![class!(NSView), alloc];
            let view: Retained<AnyObject> =
                msg_send![view, initWithFrame: NSRect::new(NSPoint::new(0., 0.), outer)];
            let _: () = msg_send![&*view, addSubview: &*label];
            let controller: Retained<AnyObject> = msg_send![class!(NSViewController), new];
            let _: () = msg_send![&*controller, setView: &*view];
            let popover: Retained<AnyObject> = msg_send![class!(NSPopover), new];
            let _: () = msg_send![&*popover, setContentViewController: &*controller];
            let _: () = msg_send![&*popover, setContentSize: outer];
            let _: () = msg_send![&*popover, setBehavior: TRANSIENT];
            let button: *mut AnyObject = msg_send![&*self.item, button];
            let bounds: NSRect = msg_send![button, bounds];
            let _: () = msg_send![
                &*popover,
                showRelativeToRect: bounds,
                ofView: button,
                preferredEdge: MIN_Y_EDGE
            ];
            Bubble(popover)
        }
    }

    unsafe fn add(&self, menu: &AnyObject, title: &str, tag: isize, checked: bool, indent: isize) {
        unsafe {
            let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
            let _: () = msg_send![&*item, setTitle: &*NSString::from_str(title)];
            let _: () = msg_send![&*item, setIndentationLevel: indent];
            let _: () = msg_send![&*item, setState: (checked as isize)];
            if tag == NONE {
                let _: () = msg_send![&*item, setEnabled: Bool::NO];
            } else if tag != STATUS {
                let _: () = msg_send![&*item, setTag: tag];
                let _: () = msg_send![&*item, setTarget: &*self.target];
                let _: () = msg_send![&*item, setAction: sel!(pick:)];
            }
            let _: () = msg_send![menu, addItem: &*item];
        }
    }

    unsafe fn separator(&self, menu: &AnyObject) {
        unsafe {
            let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), separatorItem];
            let _: () = msg_send![menu, addItem: &*item];
        }
    }
}

pub fn arena_running() -> bool {
    unsafe {
        let id = NSString::from_str(overlay::macos::ARENA_BUNDLE_ID);
        let apps: *mut AnyObject = msg_send![
            class!(NSRunningApplication),
            runningApplicationsWithBundleIdentifier: &*id
        ];
        let count: usize = msg_send![apps, count];
        count > 0
    }
}

pub fn locale() -> String {
    unsafe {
        let languages: *mut AnyObject = msg_send![class!(NSLocale), preferredLanguages];
        let first: Option<Retained<NSString>> = msg_send![languages, firstObject];
        first
            .map(|language| language.to_string())
            .unwrap_or_default()
    }
}
