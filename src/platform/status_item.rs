//! Menu-bar status item with lazy `NSMenuDelegate::menuNeedsUpdate:` refresh.
//!
//! Captures and settings mutations only flip a lightweight dirty flag (`O(1)`,
//! zero Objective-C allocations). The menu items are rebuilt on demand right
//! when the user actually clicks the status bar icon.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusItem,
};
use objc2_foundation::NSString;

use crate::history::CaptureEntry;
use crate::i18n;
use crate::settings::AppSettings;

#[derive(Debug, Clone)]
pub enum MenuCommand {
    CaptureText,
    CaptureQr,
    CapturePrevious,
    OpenImage,
    ToggleKeepLineBreaks,
    ToggleLanguageCorrection,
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

type MenuStateProvider = Box<dyn Fn() -> (AppSettings, Vec<CaptureEntry>)>;

struct MenuIvars {
    tx: RefCell<Option<async_channel::Sender<MenuCommand>>>,
    provider: RefCell<Option<MenuStateProvider>>,
    dirty: Cell<bool>,
}

define_class!(
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GtsnMenuTarget"]
    #[ivars = MenuIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(itemClicked:))]
        fn item_clicked(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            COMMANDS.with(|c| {
                if let Some(cmd) = c.borrow().get(tag as usize).cloned()
                    && let Some(tx) = self.ivars().tx.borrow().as_ref()
                {
                    let _ = tx.try_send(cmd);
                }
            });
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}

    unsafe impl NSMenuDelegate for MenuTarget {
        #[allow(non_snake_case)]
        #[unsafe(method(menuNeedsUpdate:))]
        fn menuNeedsUpdate(&self, menu: &NSMenu) {
            let needs_rebuild = self.ivars().dirty.get() || menu.numberOfItems() == 0;
            if !needs_rebuild {
                return;
            }
            if let Some(provider) = self.ivars().provider.borrow().as_ref() {
                let (settings, recent) = provider();
                populate_menu(self.mtm(), menu, self, &settings, &recent);
                self.ivars().dirty.set(false);
            }
        }
    }
);

thread_local! {
    static COMMANDS: RefCell<Vec<MenuCommand>> = const { RefCell::new(Vec::new()) };
    static STATUS: RefCell<Option<StatusItem>> = const { RefCell::new(None) };
}

pub struct StatusItem {
    _item: Retained<NSStatusItem>,
    _menu: Retained<NSMenu>,
    target: Retained<MenuTarget>,
}

impl StatusItem {
    /// Install the menu-bar icon with a lazy state provider queried only when
    /// the menu opens after changes (`menuNeedsUpdate:`).
    pub fn install(
        provider: impl Fn() -> (AppSettings, Vec<CaptureEntry>) + 'static,
    ) -> async_channel::Receiver<MenuCommand> {
        let mtm = MainThreadMarker::new().expect("status item on main thread");
        let (tx, rx) = async_channel::unbounded();

        let (initial_settings, initial_recent) = provider();
        let target = MenuTarget::alloc(mtm).set_ivars(MenuIvars {
            tx: RefCell::new(Some(tx)),
            provider: RefCell::new(Some(Box::new(provider))),
            dirty: Cell::new(false),
        });
        let target: Retained<MenuTarget> = unsafe { msg_send![super(target), init] };

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        if let Some(button) = item.button(mtm) {
            let name = NSString::from_str("text.viewfinder");
            let desc = NSString::from_str("GPUI TextSniper");
            if let Some(image) =
                NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, Some(&desc))
            {
                image.setTemplate(true);
                button.setImage(Some(&image));
            } else {
                button.setTitle(&NSString::from_str("OCR"));
            }
        }

        let menu =
            NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("GPUI TextSniper"));
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        populate_menu(mtm, &menu, &target, &initial_settings, &initial_recent);
        item.setMenu(Some(&menu));

        let status = Self {
            _item: item,
            _menu: menu,
            target,
        };
        STATUS.with(|s| *s.borrow_mut() = Some(status));
        rx
    }

    /// Mark the menu dirty so it rebuilds lazily on the next `menuNeedsUpdate:`
    /// without doing any AppKit work during normal captures.
    pub fn mark_dirty() {
        STATUS.with(|s| {
            if let Some(status) = s.borrow().as_ref() {
                status.target.ivars().dirty.set(true);
            }
        });
    }
}

fn populate_menu(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &MenuTarget,
    settings: &AppSettings,
    recent: &[CaptureEntry],
) {
    menu.removeAllItems();
    COMMANDS.with(|c| c.borrow_mut().clear());

    let t = i18n::resolve_locale(settings.ui_language);

    add_item(
        mtm,
        menu,
        target,
        t.menu_capture_text(),
        MenuCommand::CaptureText,
        Some(&settings.hotkeys.capture_text.display()),
        true,
    );
    add_item(
        mtm,
        menu,
        target,
        t.menu_capture_qr(),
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
        menu,
        target,
        t.menu_capture_previous(),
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
        menu,
        target,
        t.menu_open_image(),
        MenuCommand::OpenImage,
        None,
        true,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));

    add_toggle(
        mtm,
        menu,
        target,
        t.menu_keep_line_breaks(),
        MenuCommand::ToggleKeepLineBreaks,
        settings.keep_line_breaks,
    );
    add_toggle(
        mtm,
        menu,
        target,
        t.menu_language_correction(),
        MenuCommand::ToggleLanguageCorrection,
        settings.uses_language_correction,
    );
    add_toggle(
        mtm,
        menu,
        target,
        t.menu_additive_clipboard(),
        MenuCommand::ToggleAdditive,
        settings.additive_clipboard,
    );
    add_toggle(
        mtm,
        menu,
        target,
        t.menu_text_to_speech(),
        MenuCommand::ToggleSpeech,
        settings.text_to_speech,
    );
    add_toggle(
        mtm,
        menu,
        target,
        t.menu_play_sound(),
        MenuCommand::ToggleSound,
        settings.play_sound,
    );
    add_item(
        mtm,
        menu,
        target,
        t.menu_clear_additive(),
        MenuCommand::ClearAdditive,
        None,
        settings.additive_clipboard,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));

    if recent.is_empty() {
        let empty = NSMenuItem::new(mtm);
        empty.setTitle(&NSString::from_str(t.menu_no_recent()));
        empty.setEnabled(false);
        menu.addItem(&empty);
    } else {
        let header = NSMenuItem::new(mtm);
        header.setTitle(&NSString::from_str(t.menu_recent()));
        header.setEnabled(false);
        menu.addItem(&header);
        for entry in recent.iter().take(8) {
            let preview = preview_text(&entry.text, t.empty_preview());
            add_item(
                mtm,
                menu,
                target,
                &preview,
                MenuCommand::CopyRecent(entry.id),
                None,
                true,
            );
        }
        add_item(
            mtm,
            menu,
            target,
            t.menu_clear_history(),
            MenuCommand::ClearHistory,
            None,
            true,
        );
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(
        mtm,
        menu,
        target,
        t.menu_screen_recording_settings(),
        MenuCommand::OpenScreenRecordingSettings,
        None,
        true,
    );
    add_item(
        mtm,
        menu,
        target,
        t.menu_settings(),
        MenuCommand::OpenSettings,
        Some(","),
        true,
    );
    add_item(
        mtm,
        menu,
        target,
        t.menu_quit(),
        MenuCommand::Quit,
        Some("q"),
        true,
    );
}

fn preview_text(text: &str, empty_label: &str) -> String {
    let one_line = text.lines().next().unwrap_or("").trim();
    let mut s: String = one_line.chars().take(40).collect();
    if one_line.chars().count() > 40 {
        s.push('…');
    }
    if s.is_empty() {
        empty_label.into()
    } else {
        s
    }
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
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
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
