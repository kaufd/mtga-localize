use super::{arena_running, env};
use crate::Result;
use crate::menu::{Action, Menu, RESTORE_TEXT, RESTORE_TITLE, Row, notice};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
    NSCellImagePosition, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{NSData, NSObject, NSSize, NSString, NSTimer};
use std::cell::RefCell;
use std::path::PathBuf;

const ICON: &[u8] = include_bytes!("../../resources/menu.png");
const VARIABLE_LENGTH: f64 = -1.0;
const TICK_SECONDS: f64 = 1.0;

struct State {
    item: Retained<NSStatusItem>,
    // Not borrowed while an alert is open: its loop may call back into the controller.
    menu: RefCell<Menu>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Controller does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MTGARussifierMenu"]
    #[ivars = State]
    struct Controller;

    impl Controller {
        #[unsafe(method(tick:))]
        fn tick(&self, _timer: &AnyObject) {
            let (changed, finished) = self.ivars().menu.borrow_mut().update();
            if changed {
                self.render();
            }
            for result in finished {
                let (title, text) = notice(result);
                self.alert(title, &text, &["OK"]);
            }
        }

        #[unsafe(method(install:))]
        fn install(&self, _sender: &AnyObject) {
            self.ivars().menu.borrow_mut().install();
            self.render();
        }

        #[unsafe(method(restore:))]
        fn restore(&self, _sender: &AnyObject) {
            if self.alert(RESTORE_TITLE, RESTORE_TEXT, &["Вернуть", "Отмена"]) {
                self.ivars().menu.borrow_mut().restore();
                self.render();
            }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: &AnyObject) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

/// Shows the status bar item until the user quits.
pub fn run(package: PathBuf) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("Меню можно открыть только из главного потока")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let controller = Controller::alloc(mtm).set_ivars(State {
        item: NSStatusBar::systemStatusBar().statusItemWithLength(VARIABLE_LENGTH),
        menu: RefCell::new(Menu::new(package, env, arena_running)),
    });
    let controller: Retained<Controller> = unsafe { msg_send![super(controller), init] };
    if let Some(button) = controller.ivars().item.button(mtm)
        && let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICON))
    {
        image.setSize(NSSize::new(18.0, 18.0));
        // macOS recolours a template image for light, dark and highlighted menu bars.
        image.setTemplate(true);
        button.setImage(Some(&image));
        button.setImagePosition(NSCellImagePosition::ImageLeft);
        button.setToolTip(Some(&NSString::from_str("MTGA Russifier")));
    }
    controller.render();
    let _timer = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            TICK_SECONDS,
            &controller,
            sel!(tick:),
            None,
            true,
        )
    };
    app.run();
    Ok(())
}

impl Controller {
    fn render(&self) {
        let state = self.ivars();
        let mtm = self.mtm();
        let model = state.menu.borrow();
        if let Some(button) = state.item.button(mtm) {
            let title = if model.busy() { "…" } else { "" };
            button.setTitle(&NSString::from_str(title));
        }
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        for row in model.rows() {
            match row {
                Row::Text(text) => self.add(&menu, &text, None),
                Row::Separator => menu.addItem(&NSMenuItem::separatorItem(mtm)),
                Row::Button {
                    title,
                    action,
                    enabled,
                } => {
                    let selector = match action {
                        Action::Install => sel!(install:),
                        Action::Restore => sel!(restore:),
                        Action::Quit => sel!(quit:),
                    };
                    self.add(&menu, title, enabled.then_some(selector));
                }
            }
        }
        state.item.setMenu(Some(&menu));
    }

    /// An item without an action is shown disabled.
    fn add(&self, menu: &NSMenu, title: &str, action: Option<Sel>) {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                action,
                &NSString::new(),
            )
        };
        unsafe { item.setTarget(Some(self)) };
        item.setEnabled(action.is_some());
        menu.addItem(&item);
    }

    /// Returns whether the first button was pressed.
    fn alert(&self, title: &str, text: &str, buttons: &[&str]) -> bool {
        let mtm = self.mtm();
        NSApplication::sharedApplication(mtm).activate();
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(text));
        for button in buttons {
            alert.addButtonWithTitle(&NSString::from_str(button));
        }
        alert.runModal() == NSAlertFirstButtonReturn
    }
}
