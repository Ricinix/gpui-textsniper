//! Menu-bar status item.

use std::cell::RefCell;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::NSString;

use crate::history::CaptureEntry;
use crate::settings::AppSettings;

#[derive(Debug, Clone)]
pub enum MenuCommand {
    CaptureText,
    CaptureQr,
    CapturePrevious,
    OpenImage,
    ToggleKeepLineBreaks,
    ToggleAdditive,
    ToggleSpeech,
    ToggleSound,
    ClearAdditive,
    CopyRecent(u64),
    ClearHistory,
    OpenSettings,
    OpenScreenRecordingSettings,
    Quit,
}

define_class!(
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GtsnMenuTarget"]
    #[ivars = RefCell<Option<async_channel::Sender<MenuCommand>>>]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(itemClicked:))]
        fn item_clicked(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            COMMANDS.with(|c| {
                if let Some(cmd) = c.borrow().get(tag as usize).cloned() {
                    if let Some(tx) = self.ivars().borrow().as_ref() {
                        let _ = tx.try_send(cmd);
                    }
                }
            });
        }
    }
);

thread_local! {
    static COMMANDS: RefCell<Vec<MenuCommand>> = const { RefCell::new(Vec::new()) };
    static STATUS: RefCell<Option<StatusItem>> = const { RefCell::new(None) };
}

pub struct StatusItem {
    _item: Retained<NSStatusItem>,
    _target: Retained<MenuTarget>,
    tx: async_channel::Sender<MenuCommand>,
}

impl StatusItem {
    pub fn install(
        settings: &AppSettings,
        recent: &[CaptureEntry],
    ) -> async_channel::Receiver<MenuCommand> {
        let mtm = MainThreadMarker::new().expect("status item on main thread");
        let (tx, rx) = async_channel::unbounded();
        let target = MenuTarget::alloc(mtm).set_ivars(RefCell::new(Some(tx.clone())));
        let target: Retained<MenuTarget> = unsafe { msg_send![super(target), init] };

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        if let Some(button) = item.button(mtm) {
            let name = NSString::from_str("text.viewfinder");
            let desc = NSString::from_str("GPUI TextSniper");
            let image: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    objc2::runtime::AnyClass::get("NSImage").unwrap(),
                    imageWithSystemSymbolName: &*name,
                    accessibilityDescription: &*desc
                ]
            };
            if let Some(image) = image {
                unsafe {
                    let _: () = msg_send![&*image, setTemplate: true];
                    let _: () = msg_send![&*button, setImage: &*image];
                }
            } else {
                button.setTitle(&NSString::from_str("OCR"));
            }
        }

        let status = Self {
            _item: item.clone(),
            _target: target.clone(),
            tx: tx.clone(),
        };
        status.rebuild_menu(mtm, &item, &target, settings, recent);
        STATUS.with(|s| *s.borrow_mut() = Some(status));
        rx
    }

    pub fn refresh(settings: &AppSettings, recent: &[CaptureEntry]) {
        STATUS.with(|s| {
            if let Some(status) = s.borrow().as_ref() {
                let mtm = MainThreadMarker::new().expect("main thread");
                status.rebuild_menu(mtm, &status._item, &status._target, settings, recent);
            }
        });
    }

    fn rebuild_menu(
        &self,
        mtm: MainThreadMarker,
        item: &NSStatusItem,
        target: &MenuTarget,
        settings: &AppSettings,
        recent: &[CaptureEntry],
    ) {
        COMMANDS.with(|c| c.borrow_mut().clear());
        let menu =
            NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("GPUI TextSniper"));
        menu.setAutoenablesItems(false);

        add_item(
            mtm,
            &menu,
            target,
            "Capture Text",
            MenuCommand::CaptureText,
            Some(&settings.hotkeys.capture_text.display()),
            true,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Capture QR / Barcode",
            MenuCommand::CaptureQr,
            settings
                .hotkeys
                .capture_qr
                .as_ref()
                .map(|h| h.display())
                .as_deref(),
            true,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Capture Previous Selection",
            MenuCommand::CapturePrevious,
            settings
                .hotkeys
                .capture_previous
                .as_ref()
                .map(|h| h.display())
                .as_deref(),
            true,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Open Image…",
            MenuCommand::OpenImage,
            None,
            true,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        add_toggle(
            mtm,
            &menu,
            target,
            "Keep Line Breaks",
            MenuCommand::ToggleKeepLineBreaks,
            settings.keep_line_breaks,
        );
        add_toggle(
            mtm,
            &menu,
            target,
            "Additive Clipboard",
            MenuCommand::ToggleAdditive,
            settings.additive_clipboard,
        );
        add_toggle(
            mtm,
            &menu,
            target,
            "Text to Speech",
            MenuCommand::ToggleSpeech,
            settings.text_to_speech,
        );
        add_toggle(
            mtm,
            &menu,
            target,
            "Play Sound",
            MenuCommand::ToggleSound,
            settings.play_sound,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Clear Additive Clipboard",
            MenuCommand::ClearAdditive,
            None,
            settings.additive_clipboard,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        if recent.is_empty() {
            let empty = NSMenuItem::new(mtm);
            empty.setTitle(&NSString::from_str("No Recent Captures"));
            empty.setEnabled(false);
            menu.addItem(&empty);
        } else {
            let header = NSMenuItem::new(mtm);
            header.setTitle(&NSString::from_str("Recent"));
            header.setEnabled(false);
            menu.addItem(&header);
            for entry in recent.iter().take(8) {
                let preview = preview_text(&entry.text);
                add_item(
                    mtm,
                    &menu,
                    target,
                    &preview,
                    MenuCommand::CopyRecent(entry.id),
                    None,
                    true,
                );
            }
            add_item(
                mtm,
                &menu,
                target,
                "Clear History",
                MenuCommand::ClearHistory,
                None,
                true,
            );
        }

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add_item(
            mtm,
            &menu,
            target,
            "Screen Recording Settings…",
            MenuCommand::OpenScreenRecordingSettings,
            None,
            true,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Settings…",
            MenuCommand::OpenSettings,
            Some(","),
            true,
        );
        add_item(
            mtm,
            &menu,
            target,
            "Quit",
            MenuCommand::Quit,
            Some("q"),
            true,
        );

        item.setMenu(Some(&menu));
        let _ = &self.tx;
    }
}

fn preview_text(text: &str) -> String {
    let one_line = text.lines().next().unwrap_or("").trim();
    let mut s: String = one_line.chars().take(40).collect();
    if one_line.chars().count() > 40 {
        s.push('…');
    }
    if s.is_empty() { "(empty)".into() } else { s }
}

fn add_toggle(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &MenuTarget,
    title: &str,
    command: MenuCommand,
    on: bool,
) {
    let item = add_item_inner(mtm, target, title, command, None, true);
    item.setState(if on {
        objc2_app_kit::NSControlStateValue::on
    } else {
        objc2_app_kit::NSControlStateValue::off
    });
    menu.addItem(&item);
}

fn add_item(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &MenuTarget,
    title: &str,
    command: MenuCommand,
    key: Option<&str>,
    enabled: bool,
) {
    let item = add_item_inner(mtm, target, title, command, key, enabled);
    menu.addItem(&item);
}

fn add_item_inner(
    mtm: MainThreadMarker,
    target: &MenuTarget,
    title: &str,
    command: MenuCommand,
    key: Option<&str>,
    enabled: bool,
) -> Retained<NSMenuItem> {
    let tag = COMMANDS.with(|c| {
        let mut c = c.borrow_mut();
        c.push(command);
        c.len() - 1
    });
    let key = key.unwrap_or("");
    // If key looks like a display string (⌘⇧2), don't set keyEquivalent.
    let key_equiv = if key.chars().count() == 1 { key } else { "" };
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(itemClicked:)),
            &NSString::from_str(key_equiv),
        )
    };
    unsafe {
        item.setTarget(Some(target));
    }
    item.setTag(tag as isize);
    item.setEnabled(enabled);
    item
}

#[allow(dead_code)]
unsafe fn _alloc_any() -> Allocated<AnyObject> {
    msg_send![objc2::runtime::AnyClass::get("NSObject").unwrap(), alloc]
}

#[allow(dead_code)]
fn _sel() -> Sel {
    sel!(itemClicked:)
}
