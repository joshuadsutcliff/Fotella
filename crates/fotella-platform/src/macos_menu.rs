//! Native macOS `NSMenu` bar (`Fotella`, `File`, `Edit`, `View`, `Folder`,
//! `Picture`, `Create`, `Tools`, `Window`, `Help`) wired via `objc2 0.6`.
//!
//! Because `winit 0.30` installs its default menu inside
//! `applicationDidFinishLaunching:`, [`install_macos_menu`] must be called
//! after launch (for example inside the first `iced::window::run` callback on
//! the main thread).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

/// Semantic action dispatched by a native macOS menu bar item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(isize)]
pub enum NativeMenuAction {
    About = 1,
    Settings = 2,
    NewAlbum = 3,
    AddFolder = 4,
    AddFile = 5,
    ImportFrom = 6,
    Export = 7,
    Print = 8,
    Email = 9,
    Close = 10,
    Quit = 11,
    Undo = 12,
    Redo = 13,
    SelectAll = 14,
    InvertSelection = 15,
    ToggleSidebar = 16,
    ToggleInspector = 17,
    FocusSearch = 18,
    Slideshow = 19,
    Timeline = 20,
    TreeView = 21,
    FlatList = 22,
    FullScreen = 23,
    RotateCw = 24,
    RotateCcw = 25,
    ToggleStar = 26,
    ToggleHold = 27,
    FolderManager = 28,
    Shortcuts = 29,
    CheckUpdates = 30,
}

impl NativeMenuAction {
    #[cfg(target_os = "macos")]
    fn from_tag(tag: isize) -> Option<Self> {
        match tag {
            1 => Some(Self::About),
            2 => Some(Self::Settings),
            3 => Some(Self::NewAlbum),
            4 => Some(Self::AddFolder),
            5 => Some(Self::AddFile),
            6 => Some(Self::ImportFrom),
            7 => Some(Self::Export),
            8 => Some(Self::Print),
            9 => Some(Self::Email),
            10 => Some(Self::Close),
            11 => Some(Self::Quit),
            12 => Some(Self::Undo),
            13 => Some(Self::Redo),
            14 => Some(Self::SelectAll),
            15 => Some(Self::InvertSelection),
            16 => Some(Self::ToggleSidebar),
            17 => Some(Self::ToggleInspector),
            18 => Some(Self::FocusSearch),
            19 => Some(Self::Slideshow),
            20 => Some(Self::Timeline),
            21 => Some(Self::TreeView),
            22 => Some(Self::FlatList),
            23 => Some(Self::FullScreen),
            24 => Some(Self::RotateCw),
            25 => Some(Self::RotateCcw),
            26 => Some(Self::ToggleStar),
            27 => Some(Self::ToggleHold),
            28 => Some(Self::FolderManager),
            29 => Some(Self::Shortcuts),
            30 => Some(Self::CheckUpdates),
            _ => None,
        }
    }
}

static QUEUE: OnceLock<Mutex<VecDeque<NativeMenuAction>>> = OnceLock::new();
type ActionSink = Arc<dyn Fn(NativeMenuAction) + Send + Sync>;
static SINK: OnceLock<Mutex<Option<ActionSink>>> = OnceLock::new();

fn queue() -> &'static Mutex<VecDeque<NativeMenuAction>> {
    QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn sink() -> &'static Mutex<Option<ActionSink>> {
    SINK.get_or_init(|| Mutex::new(None))
}

/// Register a callback invoked immediately whenever a native macOS menu item
/// fires, draining any already-queued actions after installing the sink.
pub fn set_action_sink(callback: impl Fn(NativeMenuAction) + Send + Sync + 'static) {
    let cb: ActionSink = Arc::new(callback);
    if let Ok(mut s) = sink().lock() {
        *s = Some(Arc::clone(&cb));
    }
    for action in take_pending_actions() {
        cb(action);
    }
}

#[cfg(target_os = "macos")]
fn push_action(action: NativeMenuAction) {
    let cb = sink().lock().ok().and_then(|s| s.clone());
    if let Some(cb) = cb {
        cb(action);
        return;
    }
    if let Ok(mut q) = queue().lock() {
        q.push_back(action);
    }
}

/// Drain any queued native menu actions.
pub fn take_pending_actions() -> Vec<NativeMenuAction> {
    if let Ok(mut q) = queue().lock() {
        q.drain(..).collect()
    } else {
        Vec::new()
    }
}

/// Install the native macOS `NSMenu` bar once on the main thread. No-op off macOS.
pub fn install_macos_menu() {
    #[cfg(target_os = "macos")]
    macos::install_once();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::Once;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Sel};
    use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

    use super::{push_action, NativeMenuAction};

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "FotellaNativeMenuTarget"]
        struct MenuTarget;

        unsafe impl NSObjectProtocol for MenuTarget {}

        impl MenuTarget {
            #[unsafe(method(fotellaMenuAction:))]
            fn handle_action(&self, sender: &NSMenuItem) {
                let tag = sender.tag();
                if let Some(action) = NativeMenuAction::from_tag(tag) {
                    push_action(action);
                }
            }
        }
    );

    impl MenuTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc::<Self>();
            // SAFETY: `init` on an NSObject subclass.
            unsafe { msg_send![this, init] }
        }
    }

    // Retain the target for the lifetime of the process so AppKit's weak
    // target pointer on NSMenuItem never dangles.
    thread_local! {
        static TARGET: std::cell::OnceCell<Retained<MenuTarget>> = const { std::cell::OnceCell::new() };
    }

    pub(super) fn install_once() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            install(mtm);
        });
    }

    fn item_action(
        mtm: MainThreadMarker,
        target: &MenuTarget,
        title: &str,
        key: &str,
        mods: Option<NSEventModifierFlags>,
        action: NativeMenuAction,
    ) -> Retained<NSMenuItem> {
        let ns_title = NSString::from_str(title);
        let ns_key = NSString::from_str(key);
        // SAFETY: valid selector on `MenuTarget` and non-null NSString arguments.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &ns_title,
                Some(sel!(fotellaMenuAction:)),
                &ns_key,
            )
        };
        item.setTag(action as isize);
        // SAFETY: `target` is retained for the process lifetime in `TARGET`.
        unsafe {
            let obj: &AnyObject = &*(target as *const MenuTarget).cast::<AnyObject>();
            item.setTarget(Some(obj));
        }
        if let Some(m) = mods {
            item.setKeyEquivalentModifierMask(m);
        }
        item
    }

    fn item_selector(
        mtm: MainThreadMarker,
        title: &str,
        selector: Sel,
        key: &str,
        mods: Option<NSEventModifierFlags>,
    ) -> Retained<NSMenuItem> {
        let ns_title = NSString::from_str(title);
        let ns_key = NSString::from_str(key);
        // SAFETY: standard responder chain selector and valid NSString arguments.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &ns_title,
                Some(selector),
                &ns_key,
            )
        };
        if let Some(m) = mods {
            item.setKeyEquivalentModifierMask(m);
        }
        item
    }

    fn add_submenu(mtm: MainThreadMarker, bar: &NSMenu, title: &str, menu: &NSMenu) {
        let holder = NSMenuItem::new(mtm);
        holder.setTitle(&NSString::from_str(title));
        holder.setSubmenu(Some(menu));
        bar.addItem(&holder);
    }

    fn install(mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        let target = TARGET.with(|cell| cell.get_or_init(|| MenuTarget::new(mtm)).clone());
        let cmd = NSEventModifierFlags::Command;
        let cmd_shift = NSEventModifierFlags::Command | NSEventModifierFlags::Shift;
        let cmd_opt = NSEventModifierFlags::Command | NSEventModifierFlags::Option;

        let menubar = NSMenu::new(mtm);

        // 1. Fotella (App menu)
        let app_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Fotella"));
        app_menu.addItem(&item_action(
            mtm,
            &target,
            "About Fotella",
            "",
            None,
            NativeMenuAction::About,
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&item_action(
            mtm,
            &target,
            "Settings\u{2026}",
            ",",
            Some(cmd),
            NativeMenuAction::Settings,
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&item_selector(
            mtm,
            "Hide Fotella",
            sel!(hide:),
            "h",
            Some(cmd),
        ));
        app_menu.addItem(&item_selector(
            mtm,
            "Hide Others",
            sel!(hideOtherApplications:),
            "h",
            Some(cmd_opt),
        ));
        app_menu.addItem(&item_selector(
            mtm,
            "Show All",
            sel!(unhideAllApplications:),
            "",
            None,
        ));
        app_menu.addItem(&NSMenuItem::separatorItem(mtm));
        app_menu.addItem(&item_action(
            mtm,
            &target,
            "Quit Fotella",
            "q",
            Some(cmd),
            NativeMenuAction::Quit,
        ));
        add_submenu(mtm, &menubar, "Fotella", &app_menu);

        // 2. File
        let file_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("File"));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "New Album\u{2026}",
            "n",
            Some(cmd),
            NativeMenuAction::NewAlbum,
        ));
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Add Folder to Library\u{2026}",
            "",
            None,
            NativeMenuAction::AddFolder,
        ));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Add File to Library\u{2026}",
            "o",
            Some(cmd),
            NativeMenuAction::AddFile,
        ));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Import From\u{2026}",
            "m",
            Some(cmd),
            NativeMenuAction::ImportFrom,
        ));
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Export Picture to Folder\u{2026}",
            "",
            None,
            NativeMenuAction::Export,
        ));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Print\u{2026}",
            "p",
            Some(cmd),
            NativeMenuAction::Print,
        ));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "E-Mail\u{2026}",
            "e",
            Some(cmd),
            NativeMenuAction::Email,
        ));
        file_menu.addItem(&NSMenuItem::separatorItem(mtm));
        file_menu.addItem(&item_action(
            mtm,
            &target,
            "Close",
            "w",
            Some(cmd),
            NativeMenuAction::Close,
        ));
        add_submenu(mtm, &menubar, "File", &file_menu);

        // 3. Edit
        let edit_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Edit"));
        edit_menu.addItem(&item_action(
            mtm,
            &target,
            "Undo",
            "z",
            Some(cmd),
            NativeMenuAction::Undo,
        ));
        edit_menu.addItem(&item_action(
            mtm,
            &target,
            "Redo",
            "z",
            Some(cmd_shift),
            NativeMenuAction::Redo,
        ));
        edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
        edit_menu.addItem(&item_action(
            mtm,
            &target,
            "Select All",
            "a",
            Some(cmd),
            NativeMenuAction::SelectAll,
        ));
        edit_menu.addItem(&item_action(
            mtm,
            &target,
            "Invert Selection",
            "i",
            Some(cmd_shift),
            NativeMenuAction::InvertSelection,
        ));
        add_submenu(mtm, &menubar, "Edit", &edit_menu);

        // 4. View
        let view_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("View"));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Toggle Sidebar",
            "s",
            Some(cmd_opt),
            NativeMenuAction::ToggleSidebar,
        ));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Inspector",
            "i",
            Some(cmd),
            NativeMenuAction::ToggleInspector,
        ));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Search",
            "f",
            Some(cmd),
            NativeMenuAction::FocusSearch,
        ));
        view_menu.addItem(&NSMenuItem::separatorItem(mtm));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Slideshow",
            "4",
            Some(cmd),
            NativeMenuAction::Slideshow,
        ));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Timeline",
            "5",
            Some(cmd),
            NativeMenuAction::Timeline,
        ));
        view_menu.addItem(&NSMenuItem::separatorItem(mtm));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Folder View: Tree View",
            "t",
            Some(cmd_shift),
            NativeMenuAction::TreeView,
        ));
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Folder View: Flat List",
            "l",
            Some(cmd_shift),
            NativeMenuAction::FlatList,
        ));
        view_menu.addItem(&NSMenuItem::separatorItem(mtm));
        let cmd_ctrl = NSEventModifierFlags::Command | NSEventModifierFlags::Control;
        view_menu.addItem(&item_action(
            mtm,
            &target,
            "Toggle Full Screen",
            "f",
            Some(cmd_ctrl),
            NativeMenuAction::FullScreen,
        ));
        add_submenu(mtm, &menubar, "View", &view_menu);

        // 5. Picture (omit unmodified single-key equivalents so text inputs keep them)
        let picture_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Picture"));
        picture_menu.addItem(&item_action(
            mtm,
            &target,
            "Rotate Clockwise",
            "",
            None,
            NativeMenuAction::RotateCw,
        ));
        picture_menu.addItem(&item_action(
            mtm,
            &target,
            "Rotate Counter-Clockwise",
            "",
            None,
            NativeMenuAction::RotateCcw,
        ));
        picture_menu.addItem(&NSMenuItem::separatorItem(mtm));
        picture_menu.addItem(&item_action(
            mtm,
            &target,
            "Star",
            "",
            None,
            NativeMenuAction::ToggleStar,
        ));
        picture_menu.addItem(&item_action(
            mtm,
            &target,
            "Hold in Tray",
            "",
            None,
            NativeMenuAction::ToggleHold,
        ));
        add_submenu(mtm, &menubar, "Picture", &picture_menu);

        // 6. Tools
        let tools_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Tools"));
        tools_menu.addItem(&item_action(
            mtm,
            &target,
            "Folder Manager\u{2026}",
            "",
            None,
            NativeMenuAction::FolderManager,
        ));
        add_submenu(mtm, &menubar, "Tools", &tools_menu);

        // 7. Window
        let window_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Window"));
        window_menu.addItem(&item_selector(
            mtm,
            "Minimize",
            sel!(performMiniaturize:),
            "",
            None,
        ));
        window_menu.addItem(&item_selector(mtm, "Zoom", sel!(performZoom:), "", None));
        app.setWindowsMenu(Some(&window_menu));
        add_submenu(mtm, &menubar, "Window", &window_menu);

        // 8. Help
        let help_menu = NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str("Help"));
        help_menu.addItem(&item_action(
            mtm,
            &target,
            "Keyboard Shortcuts",
            "",
            None,
            NativeMenuAction::Shortcuts,
        ));
        help_menu.addItem(&item_action(
            mtm,
            &target,
            "Check for Updates\u{2026}",
            "",
            None,
            NativeMenuAction::CheckUpdates,
        ));
        app.setHelpMenu(Some(&help_menu));
        add_submenu(mtm, &menubar, "Help", &help_menu);

        app.setMainMenu(Some(&menubar));
    }
}
