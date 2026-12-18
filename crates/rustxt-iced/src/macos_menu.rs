//! Native macOS application menu bar (`NSApp.mainMenu`).
//!
//! Populates the system menu bar (RusTXT, File, Edit, View, Window) using
//! AppKit so macOS apps use the standard top-of-screen menu bar instead of an
//! in-window menu bar or dropdown button.

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MenuFlags {
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_selection: bool,
    pub status_bar: bool,
    pub word_wrap: bool,
}

#[cfg(target_os = "macos")]
mod imp {
    use super::MenuFlags;
    use crate::app::Message;
    use block2::RcBlock;
    use iced::futures::{channel::mpsc, Stream};
    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool, ProtocolObject, Sel},
        sel, MainThreadMarker, MainThreadOnly,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationDidFinishLaunchingNotification, NSControlStateValueOff,
        NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSMenu, NSMenuDelegate, NSMenuItem,
    };
    use objc2_foundation::{
        NSInteger, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSString,
    };
    use rustxt_core::storage::ClosedDocument;
    use std::{
        cell::RefCell,
        ffi::c_void,
        ptr::NonNull,
        sync::{Mutex, Once},
    };

    const TAG_ABOUT: NSInteger = 1;
    const TAG_SETTINGS: NSInteger = 2;
    const TAG_QUIT: NSInteger = 3;
    const TAG_NEW: NSInteger = 10;
    const TAG_OPEN: NSInteger = 11;
    const TAG_SAVE: NSInteger = 12;
    const TAG_SAVE_AS: NSInteger = 13;
    const TAG_SAVE_ALL: NSInteger = 14;
    const TAG_PRINT: NSInteger = 15;
    const TAG_CLOSE_TAB: NSInteger = 16;
    const TAG_DISCARD: NSInteger = 17;
    const TAG_REOPEN_LAST: NSInteger = 18;
    const TAG_UNDO: NSInteger = 20;
    const TAG_REDO: NSInteger = 21;
    const TAG_CUT: NSInteger = 22;
    const TAG_COPY: NSInteger = 23;
    const TAG_PASTE: NSInteger = 24;
    const TAG_DELETE: NSInteger = 25;
    const TAG_FIND: NSInteger = 26;
    const TAG_FIND_NEXT: NSInteger = 27;
    const TAG_FIND_PREV: NSInteger = 28;
    const TAG_REPLACE: NSInteger = 29;
    const TAG_GOTO: NSInteger = 30;
    const TAG_SELECT_ALL: NSInteger = 31;
    const TAG_DATE: NSInteger = 32;
    const TAG_ZOOM_IN: NSInteger = 40;
    const TAG_ZOOM_OUT: NSInteger = 41;
    const TAG_ZOOM_RESET: NSInteger = 42;
    const TAG_STATUS_BAR: NSInteger = 43;
    const TAG_WORD_WRAP: NSInteger = 44;
    const TAG_RECENT_BASE: NSInteger = 1000;

    #[derive(Default)]
    struct MenuQueue {
        pending: Vec<Message>,
        sender: Option<mpsc::UnboundedSender<Message>>,
    }

    static QUEUE: Mutex<MenuQueue> = Mutex::new(MenuQueue {
        pending: Vec::new(),
        sender: None,
    });

    static LAST_FLAGS: Mutex<Option<MenuFlags>> = Mutex::new(None);
    static LAST_RECENT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

    struct MenuHandles {
        target: Retained<MenuTarget>,
        recent_item: Retained<NSMenuItem>,
        recent_menu: Retained<NSMenu>,
        reopen_last_item: Retained<NSMenuItem>,
        undo_item: Retained<NSMenuItem>,
        redo_item: Retained<NSMenuItem>,
        cut_item: Retained<NSMenuItem>,
        copy_item: Retained<NSMenuItem>,
        delete_item: Retained<NSMenuItem>,
        status_bar_item: Retained<NSMenuItem>,
        word_wrap_item: Retained<NSMenuItem>,
    }

    thread_local! {
        static MENUS: RefCell<Option<MenuHandles>> = const { RefCell::new(None) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "RusTXTMenuTarget"]
        #[ivars = ()]
        struct MenuTarget;

        unsafe impl NSObjectProtocol for MenuTarget {}

        unsafe impl NSMenuDelegate for MenuTarget {}

        impl MenuTarget {
            #[unsafe(method(handleMenuItem:))]
            fn handle_menu_item(&self, sender: &NSMenuItem) {
                dispatch_tag(sender.tag());
            }

            // Returning NO prevents AppKit from swallowing shortcuts for File/Edit/View/Zoom
            // before WinitView/Iced sees them, so text inputs and cross-platform bindings work
            // consistently while still showing the shortcuts in the menu bar.
            #[unsafe(method(menuHasKeyEquivalent:forEvent:target:action:))]
            fn menu_has_key_equivalent(
                &self,
                _menu: &NSMenu,
                _event: &NSEvent,
                _target: *mut *mut AnyObject,
                _action: *mut c_void,
            ) -> Bool {
                Bool::NO
            }
        }
    );

    impl MenuTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
    }

    fn push_message(message: Message) {
        let mut queue = QUEUE.lock().expect("macos_menu queue lock");
        if let Some(sender) = &queue.sender {
            match sender.unbounded_send(message) {
                Ok(()) => return,
                Err(error) => {
                    queue.sender = None;
                    queue.pending.push(error.into_inner());
                    return;
                }
            }
        }
        queue.pending.push(message);
    }

    fn menu_stream() -> impl Stream<Item = Message> {
        let (tx, rx) = mpsc::unbounded();
        let drained = {
            let mut queue = QUEUE.lock().expect("macos_menu queue lock");
            queue.sender = Some(tx.clone());
            std::mem::take(&mut queue.pending)
        };
        for message in drained {
            let _ = tx.unbounded_send(message);
        }
        rx
    }

    fn dispatch_tag(tag: NSInteger) {
        let message = match tag {
            TAG_ABOUT => Some(Message::About),
            TAG_SETTINGS => Some(Message::Settings),
            TAG_QUIT => Some(Message::Quit),
            TAG_NEW => Some(Message::New),
            TAG_OPEN => Some(Message::Open),
            TAG_SAVE => Some(Message::Save(false)),
            TAG_SAVE_AS => Some(Message::Save(true)),
            TAG_SAVE_ALL => Some(Message::SaveAll),
            TAG_PRINT => Some(Message::Print),
            TAG_CLOSE_TAB => Some(Message::CloseActive),
            TAG_DISCARD => Some(Message::Discard),
            TAG_REOPEN_LAST => Some(Message::ReopenLast),
            TAG_UNDO => Some(Message::Undo(false)),
            TAG_REDO => Some(Message::Undo(true)),
            TAG_CUT => Some(Message::Copy(true)),
            TAG_COPY => Some(Message::Copy(false)),
            TAG_PASTE => Some(Message::Paste),
            TAG_DELETE => Some(Message::Delete),
            TAG_FIND => Some(Message::Find(false)),
            TAG_FIND_NEXT => Some(Message::FindNext(false)),
            TAG_FIND_PREV => Some(Message::FindNext(true)),
            TAG_REPLACE => Some(Message::Find(true)),
            TAG_GOTO => Some(Message::GoTo),
            TAG_SELECT_ALL => Some(Message::SelectAll),
            TAG_DATE => Some(Message::Date),
            TAG_ZOOM_IN => Some(Message::ZoomBy(10)),
            TAG_ZOOM_OUT => Some(Message::ZoomBy(-10)),
            TAG_ZOOM_RESET => Some(Message::Zoom(100)),
            TAG_STATUS_BAR => {
                let current = LAST_FLAGS
                    .lock()
                    .ok()
                    .and_then(|s| s.map(|st| st.status_bar))
                    .unwrap_or(false);
                Some(Message::Status(!current))
            }
            TAG_WORD_WRAP => {
                let current = LAST_FLAGS
                    .lock()
                    .ok()
                    .and_then(|s| s.map(|st| st.word_wrap))
                    .unwrap_or(false);
                Some(Message::Wrap(!current))
            }
            t if t >= TAG_RECENT_BASE => {
                let index = (t - TAG_RECENT_BASE) as usize;
                LAST_RECENT
                    .lock()
                    .ok()
                    .and_then(|recent| recent.get(index).map(|(id, _)| id.clone()))
                    .map(Message::Reopen)
            }
            _ => None,
        };
        if let Some(message) = message {
            push_message(message);
        }
    }

    fn action_item(
        mtm: MainThreadMarker,
        target: &MenuTarget,
        title: &str,
        key: &str,
        modifiers: NSEventModifierFlags,
        tag: NSInteger,
    ) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(sel!(handleMenuItem:)),
                &NSString::from_str(key),
            )
        };
        let target_obj: &AnyObject = target.as_ref();
        unsafe { item.setTarget(Some(target_obj)) };
        item.setTag(tag);
        if !key.is_empty() {
            item.setKeyEquivalentModifierMask(modifiers);
        }
        item
    }

    fn selector_item(
        mtm: MainThreadMarker,
        title: &str,
        selector: Sel,
        key: &str,
        modifiers: NSEventModifierFlags,
    ) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                Some(selector),
                &NSString::from_str(key),
            )
        };
        if !key.is_empty() {
            item.setKeyEquivalentModifierMask(modifiers);
        }
        item
    }

    fn submenu_item(mtm: MainThreadMarker, title: &str, submenu: &NSMenu) -> Retained<NSMenuItem> {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        };
        item.setSubmenu(Some(submenu));
        item
    }

    fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
        NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title))
    }

    fn build_main_menu() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let target = MenuTarget::new(mtm);
        let delegate = ProtocolObject::from_ref(&*target);

        let menubar = NSMenu::new(mtm);

        // RusTXT application menu (handled by AppKit for Cmd+, Cmd+Q, Option+Cmd+H)
        let app_menu = new_menu(mtm, "RusTXT");
        let services_menu = new_menu(mtm, "Services");
        let services_item = submenu_item(mtm, "Services", &services_menu);
        app_menu.addItem(&action_item(
            mtm,
            &target,
            "About RusTXT",
            "",
            NSEventModifierFlags::empty(),
            TAG_ABOUT,
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&action_item(
            mtm,
            &target,
            "Settings…",
            ",",
            NSEventModifierFlags::Command,
            TAG_SETTINGS,
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&services_item);
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&selector_item(
            mtm,
            "Hide RusTXT",
            sel!(hide:),
            "",
            NSEventModifierFlags::empty(),
        ));
        app_menu.addItem(&selector_item(
            mtm,
            "Hide Others",
            sel!(hideOtherApplications:),
            "h",
            NSEventModifierFlags::Command | NSEventModifierFlags::Option,
        ));
        app_menu.addItem(&selector_item(
            mtm,
            "Show All",
            sel!(unhideAllApplications:),
            "",
            NSEventModifierFlags::empty(),
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&action_item(
            mtm,
            &target,
            "Quit RusTXT",
            "q",
            NSEventModifierFlags::Command,
            TAG_QUIT,
        ));
        menubar.addItem(&submenu_item(mtm, "RusTXT", &app_menu));

        // File menu
        let file_menu = new_menu(mtm, "File");
        file_menu.setAutoenablesItems(false);
        file_menu.setDelegate(Some(delegate));
        let recent_menu = new_menu(mtm, "Recently Closed");
        recent_menu.setAutoenablesItems(false);
        let recent_item = submenu_item(mtm, "Recently Closed", &recent_menu);
        let reopen_last_item = action_item(
            mtm,
            &target,
            "Reopen Closed Tab",
            "t",
            NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
            TAG_REOPEN_LAST,
        );
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "New Tab",
            "n",
            NSEventModifierFlags::Command,
            TAG_NEW,
        ));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Open…",
            "o",
            NSEventModifierFlags::Command,
            TAG_OPEN,
        ));
        file_menu.addItem(&recent_item);
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Save",
            "s",
            NSEventModifierFlags::Command,
            TAG_SAVE,
        ));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Save As…",
            "s",
            NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
            TAG_SAVE_AS,
        ));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Save All",
            "s",
            NSEventModifierFlags::Command | NSEventModifierFlags::Option,
            TAG_SAVE_ALL,
        ));
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Print…",
            "p",
            NSEventModifierFlags::Command,
            TAG_PRINT,
        ));
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Close Tab",
            "w",
            NSEventModifierFlags::Command,
            TAG_CLOSE_TAB,
        ));
        file_menu.addItem(&action_item(
            mtm,
            &target,
            "Discard Changes and Close",
            "",
            NSEventModifierFlags::empty(),
            TAG_DISCARD,
        ));
        file_menu.addItem(&reopen_last_item);
        menubar.addItem(&submenu_item(mtm, "File", &file_menu));

        // Edit menu
        let edit_menu = new_menu(mtm, "Edit");
        edit_menu.setAutoenablesItems(false);
        edit_menu.setDelegate(Some(delegate));
        let undo_item = action_item(
            mtm,
            &target,
            "Undo",
            "z",
            NSEventModifierFlags::Command,
            TAG_UNDO,
        );
        let redo_item = action_item(
            mtm,
            &target,
            "Redo",
            "y",
            NSEventModifierFlags::Command,
            TAG_REDO,
        );
        let cut_item = action_item(
            mtm,
            &target,
            "Cut",
            "x",
            NSEventModifierFlags::Command,
            TAG_CUT,
        );
        let copy_item = action_item(
            mtm,
            &target,
            "Copy",
            "c",
            NSEventModifierFlags::Command,
            TAG_COPY,
        );
        let delete_item = action_item(
            mtm,
            &target,
            "Delete",
            "\u{0008}",
            NSEventModifierFlags::empty(),
            TAG_DELETE,
        );
        edit_menu.addItem(&undo_item);
        edit_menu.addItem(&redo_item);
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        edit_menu.addItem(&cut_item);
        edit_menu.addItem(&copy_item);
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Paste",
            "v",
            NSEventModifierFlags::Command,
            TAG_PASTE,
        ));
        edit_menu.addItem(&delete_item);
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Find…",
            "f",
            NSEventModifierFlags::Command,
            TAG_FIND,
        ));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Find Next",
            "\u{F706}",
            NSEventModifierFlags::empty(),
            TAG_FIND_NEXT,
        ));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Find Previous",
            "\u{F706}",
            NSEventModifierFlags::Shift,
            TAG_FIND_PREV,
        ));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Replace…",
            "h",
            NSEventModifierFlags::Command,
            TAG_REPLACE,
        ));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Go to Line…",
            "g",
            NSEventModifierFlags::Command,
            TAG_GOTO,
        ));
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Select All",
            "a",
            NSEventModifierFlags::Command,
            TAG_SELECT_ALL,
        ));
        edit_menu.addItem(&action_item(
            mtm,
            &target,
            "Time/Date",
            "\u{F708}",
            NSEventModifierFlags::empty(),
            TAG_DATE,
        ));
        menubar.addItem(&submenu_item(mtm, "Edit", &edit_menu));

        // View menu
        let view_menu = new_menu(mtm, "View");
        view_menu.setAutoenablesItems(false);
        view_menu.setDelegate(Some(delegate));
        let zoom_menu = new_menu(mtm, "Zoom");
        zoom_menu.setAutoenablesItems(false);
        zoom_menu.setDelegate(Some(delegate));
        zoom_menu.addItem(&action_item(
            mtm,
            &target,
            "Zoom In",
            "+",
            NSEventModifierFlags::Command,
            TAG_ZOOM_IN,
        ));
        zoom_menu.addItem(&action_item(
            mtm,
            &target,
            "Zoom Out",
            "-",
            NSEventModifierFlags::Command,
            TAG_ZOOM_OUT,
        ));
        zoom_menu.addItem(&action_item(
            mtm,
            &target,
            "Restore Default Zoom",
            "0",
            NSEventModifierFlags::Command,
            TAG_ZOOM_RESET,
        ));
        let status_bar_item = action_item(
            mtm,
            &target,
            "Status Bar",
            "",
            NSEventModifierFlags::empty(),
            TAG_STATUS_BAR,
        );
        let word_wrap_item = action_item(
            mtm,
            &target,
            "Word Wrap",
            "",
            NSEventModifierFlags::empty(),
            TAG_WORD_WRAP,
        );
        view_menu.addItem(&submenu_item(mtm, "Zoom", &zoom_menu));
        view_menu.addItem(&NSMenuItem::separatorItem(mtm));
        view_menu.addItem(&status_bar_item);
        view_menu.addItem(&word_wrap_item);
        menubar.addItem(&submenu_item(mtm, "View", &view_menu));

        // Window menu (handled by AppKit)
        let window_menu = new_menu(mtm, "Window");
        window_menu.addItem(&selector_item(
            mtm,
            "Minimize",
            sel!(performMiniaturize:),
            "m",
            NSEventModifierFlags::Command,
        ));
        window_menu.addItem(&selector_item(
            mtm,
            "Zoom",
            sel!(performZoom:),
            "",
            NSEventModifierFlags::empty(),
        ));
        window_menu.addItem(&selector_item(
            mtm,
            "Enter Full Screen",
            sel!(toggleFullScreen:),
            "f",
            NSEventModifierFlags::Control | NSEventModifierFlags::Command,
        ));
        window_menu.addItem(&NSMenuItem::separatorItem(mtm));
        window_menu.addItem(&selector_item(
            mtm,
            "Bring All to Front",
            sel!(arrangeInFront:),
            "",
            NSEventModifierFlags::empty(),
        ));
        menubar.addItem(&submenu_item(mtm, "Window", &window_menu));

        app.setServicesMenu(Some(&services_menu));
        app.setMainMenu(Some(&menubar));
        app.setWindowsMenu(Some(&window_menu));

        let handles = MenuHandles {
            target,
            recent_item,
            recent_menu,
            reopen_last_item,
            undo_item,
            redo_item,
            cut_item,
            copy_item,
            delete_item,
            status_bar_item,
            word_wrap_item,
        };
        if let Some(flags) = *LAST_FLAGS.lock().expect("macos_menu flags lock") {
            apply_flags(&handles, flags);
        }
        let recent = LAST_RECENT.lock().expect("macos_menu recent lock").clone();
        apply_recent(mtm, &handles, &recent);
        MENUS.with(|slot| {
            *slot.borrow_mut() = Some(handles);
        });
    }

    fn apply_flags(handles: &MenuHandles, flags: MenuFlags) {
        handles.undo_item.setEnabled(flags.can_undo);
        handles.redo_item.setEnabled(flags.can_redo);
        handles.cut_item.setEnabled(flags.has_selection);
        handles.copy_item.setEnabled(flags.has_selection);
        handles.delete_item.setEnabled(flags.has_selection);
        handles.status_bar_item.setState(if flags.status_bar {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        handles.word_wrap_item.setState(if flags.word_wrap {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }

    fn apply_recent(mtm: MainThreadMarker, handles: &MenuHandles, closed: &[(String, String)]) {
        handles.reopen_last_item.setEnabled(!closed.is_empty());
        handles.recent_item.setEnabled(!closed.is_empty());

        handles.recent_menu.removeAllItems();
        if closed.is_empty() {
            let empty = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str("No recently closed tabs"),
                    None,
                    &NSString::from_str(""),
                )
            };
            empty.setEnabled(false);
            handles.recent_menu.addItem(&empty);
        } else {
            for (index, (_, title)) in closed.iter().enumerate() {
                let label = crate::app::truncate_label(title, 34);
                let item = action_item(
                    mtm,
                    &handles.target,
                    &label,
                    "",
                    NSEventModifierFlags::empty(),
                    TAG_RECENT_BASE + index as NSInteger,
                );
                handles.recent_menu.addItem(&item);
            }
        }
    }

    pub fn install() {
        static INSTALLED: Once = Once::new();
        INSTALLED.call_once(|| {
            let center = NSNotificationCenter::defaultCenter();
            let block = RcBlock::new(|_notification: NonNull<NSNotification>| {
                build_main_menu();
            });
            // SAFETY: Posted on the main thread after `winit`'s default menu init;
            // the observer is kept alive for the lifetime of the process.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(NSApplicationDidFinishLaunchingNotification),
                    None,
                    None,
                    &block,
                )
            };
            std::mem::forget(observer);
        });
    }

    pub fn sync_flags(flags: MenuFlags) {
        {
            let mut last = LAST_FLAGS.lock().expect("macos_menu flags lock");
            if *last == Some(flags) {
                return;
            }
            *last = Some(flags);
        }
        if MainThreadMarker::new().is_none() {
            return;
        }
        MENUS.with(|slot| {
            if let Some(handles) = slot.borrow().as_ref() {
                apply_flags(handles, flags);
            }
        });
    }

    pub fn sync_recent(closed: &[ClosedDocument]) {
        let snapshot: Vec<(String, String)> = {
            let mut last = LAST_RECENT.lock().expect("macos_menu recent lock");
            if last.len() == closed.len()
                && last
                    .iter()
                    .zip(closed)
                    .all(|((id, title), doc)| id == &doc.id && title == &doc.title)
            {
                return;
            }
            *last = closed
                .iter()
                .map(|doc| (doc.id.clone(), doc.title.clone()))
                .collect();
            last.clone()
        };
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        MENUS.with(|slot| {
            if let Some(handles) = slot.borrow().as_ref() {
                apply_recent(mtm, handles, &snapshot);
            }
        });
    }

    pub fn subscription() -> iced::Subscription<Message> {
        iced::Subscription::run(menu_stream)
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use crate::app::Message;

    pub fn install() {}

    pub fn subscription() -> iced::Subscription<Message> {
        iced::Subscription::none()
    }
}

pub use imp::{install, subscription};
#[cfg(target_os = "macos")]
pub use imp::{sync_flags, sync_recent};
