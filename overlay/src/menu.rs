// Native macOS status bar menu. Clicks are only recorded here and handled by the GPUI loop.
use crate::tr;
use engine::Lang;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{ClassType, class, define_class, msg_send, sel};
use objc2_foundation::NSString;
use overlay::settings::Settings;
use std::sync::atomic::{AtomicIsize, Ordering};

const NONE: isize = -1;
const QUIT: isize = 0;
const CARD_EN: isize = 1;
const CARD_RU: isize = 2;
const UI_EN: isize = 3;
const UI_RU: isize = 4;
const VARIABLE_LENGTH: f64 = -1.0;

static PICKED: AtomicIsize = AtomicIsize::new(NONE);

#[derive(Clone, Copy)]
pub enum Pick {
    Quit,
    Card(Lang),
    Ui(Lang),
}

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

impl Menu {
    pub fn new() -> Self {
        unsafe {
            let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
            Self {
                item: msg_send![bar, statusItemWithLength: VARIABLE_LENGTH],
                target: msg_send![Target::class(), new],
            }
        }
    }

    // Rebuilt only when status or settings change.
    pub fn update(&self, alert: bool, status: &[&str], settings: Settings) {
        let ui = settings.ui;
        unsafe {
            let button: *mut AnyObject = msg_send![&*self.item, button];
            let title = NSString::from_str(if alert { "MTGA ⚠︎" } else { "MTGA" });
            let _: () = msg_send![button, setTitle: &*title];
            let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            let _: () = msg_send![&*menu, setAutoenablesItems: Bool::NO];
            for key in status {
                self.add(&menu, tr(ui, key), NONE, false, 0);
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

    unsafe fn add(&self, menu: &AnyObject, title: &str, tag: isize, checked: bool, indent: isize) {
        unsafe {
            let item: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
            let _: () = msg_send![&*item, setTitle: &*NSString::from_str(title)];
            let _: () = msg_send![&*item, setIndentationLevel: indent];
            let _: () = msg_send![&*item, setState: (checked as isize)];
            if tag == NONE {
                let _: () = msg_send![&*item, setEnabled: Bool::NO];
            } else {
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

pub fn take() -> Option<Pick> {
    match PICKED.swap(NONE, Ordering::Relaxed) {
        QUIT => Some(Pick::Quit),
        CARD_EN => Some(Pick::Card(Lang::En)),
        CARD_RU => Some(Pick::Card(Lang::Ru)),
        UI_EN => Some(Pick::Ui(Lang::En)),
        UI_RU => Some(Pick::Ui(Lang::Ru)),
        _ => None,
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
