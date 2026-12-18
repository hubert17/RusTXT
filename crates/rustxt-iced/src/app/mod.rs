use crate::{
    document::Document,
    instance::Instance,
    platform::{system_font, system_ui_font},
    search::Search,
};
use iced::{
    keyboard::{self, key::Named, Key},
    widget::operation,
    window, Event, Font, Subscription, Task, Theme,
};
use rustxt_core::{
    config::{self, Config, Paths},
    desktop, files,
    storage::{ClosedDocument, Storage},
    watch,
};
use std::{
    cell::RefCell,
    ops::Range,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

mod documents;
mod find;
mod menus;
mod message;
mod settings;
mod view;

use menus::shortcut;
pub use message::{Menu, Message};
use settings::DEFAULT_FONT_SIZE;

const UI: f32 = 44.0 / 3.0;
const CAPTION: f32 = UI * 0.85;
/// Tick cadence while snapshots, view state or deferred writes are pending.
const FAST_TICK: Duration = Duration::from_millis(250);
/// Debounce window for re-scanning search matches in large documents while typing.
pub(super) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(80);
/// Fallback tick cadence when idle if OS inbox watching could not be started.
const SLOW_TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
enum WatchEvent {
    Config,
    Inbox,
}

static WATCH_TX: Mutex<Option<iced::futures::channel::mpsc::UnboundedSender<WatchEvent>>> =
    Mutex::new(None);

fn push_watch_event(event: WatchEvent) {
    if let Ok(mut guard) = WATCH_TX.lock() {
        if let Some(sender) = guard.as_ref() {
            if sender.unbounded_send(event).is_err() {
                *guard = None;
            }
        }
    }
}

fn watch_stream() -> impl iced::futures::Stream<Item = WatchEvent> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    if let Ok(mut guard) = WATCH_TX.lock() {
        *guard = Some(tx);
    }
    rx
}

const EDITOR: &str = "editor";
pub(super) const TOP_TABS_SCROLL: &str = "top-tabs-scroll";
pub(super) const LEFT_TABS_SCROLL: &str = "left-tabs-scroll";
pub(super) const MIN_SIDEBAR_WIDTH: f32 = 200.0;
pub(super) const DEFAULT_SIDEBAR_WIDTH: f32 = 220.0;
pub(super) const MAX_SIDEBAR_WIDTH: f32 = 420.0;

pub(super) fn clamped_sidebar_width(width: f32, window_width: f32) -> f32 {
    let max = (window_width * 0.5).clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
    width.clamp(MIN_SIDEBAR_WIDTH, max)
}

fn parse_cli_paths(args: impl IntoIterator<Item = std::ffi::OsString>) -> Vec<PathBuf> {
    args.into_iter()
        .filter(|arg| !arg.to_str().is_some_and(|s| s.starts_with("-psn_")))
        .map(PathBuf::from)
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect()
}

pub fn run() -> iced::Result {
    crate::fonts::configure(system_font("sans-serif"));
    let paths = Paths::discover();
    let arguments = parse_cli_paths(std::env::args_os().skip(1));
    let instance = match Instance::acquire(&paths.data_dir, &arguments) {
        Ok(Some(instance)) => instance,
        Ok(None) => return Ok(()),
        Err(error) => {
            eprintln!("RusTXT: {error}");
            rfd::MessageDialog::new()
                .set_title("RusTXT could not start")
                .set_description(&error)
                .set_level(rfd::MessageLevel::Error)
                .show();
            std::process::exit(1);
        }
    };
    let app = match App::new(paths, arguments, instance) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("RusTXT: {error}");
            rfd::MessageDialog::new()
                .set_title("RusTXT could not start")
                .set_description(&error)
                .set_level(rfd::MessageLevel::Error)
                .show();
            std::process::exit(1);
        }
    };
    let initial_size = app.window_size;
    let decorations = app
        .config
        .window
        .title_bar
        .decorated(desktop::running_on_tiling_compositor());
    let state = RefCell::new(Some(app));
    crate::macos_open::install();
    crate::macos_menu::install();
    iced::application(
        move || {
            (
                state
                    .borrow_mut()
                    .take()
                    .expect("application initialized once"),
                operation::focus(EDITOR),
            )
        },
        App::update,
        App::view,
    )
    .title(App::title)
    .theme(App::theme)
    .subscription(App::subscription)
    .window(window::Settings {
        size: initial_size,
        min_size: Some(iced::Size::new(540.0, 360.0)),
        icon: crate::icons::app_icon(),
        decorations,
        exit_on_close_request: false,
        ..Default::default()
    })
    .settings(iced::Settings {
        default_font: system_ui_font()
            .map(|family| Font::with_name(Box::leak(family.into_boxed_str())))
            .unwrap_or_default(),
        default_text_size: iced::Pixels(UI),
        ..Default::default()
    })
    .run()
}

pub struct App {
    docs: Vec<Document>,
    active: usize,
    storage: Storage,
    paths: Paths,
    config: Config,
    search: Search,
    find_open: bool,
    replace_open: bool,
    root_menu: bool,
    menu: Option<Menu>,
    submenu: Option<Menu>,
    settings_open: bool,
    font_picker: bool,
    font_filter: String,
    /// Family names paired with their lowercase form for filtering.
    font_families: Vec<(String, String)>,
    custom_themes: Vec<String>,
    about_open: bool,
    go_open: bool,
    go_line: String,
    discard_id: Option<String>,
    error: Option<String>,
    /// The flush error currently on screen (or dismissed); identical repeats
    /// are suppressed until a flush succeeds again.
    last_error: Option<String>,
    /// Persisting failed on Quit; the next Quit exits regardless.
    quit_pending: bool,
    /// Matches are only rebuilt while the find bar is open; this marks them
    /// stale for the next Find Next while it is closed.
    search_stale: bool,
    search_dirty: Option<Instant>,
    /// Active document selection, refreshed once per update for the view.
    selection: Range<usize>,
    settings_dirty: Option<Instant>,
    /// The configuration the app last wrote, so the watcher's echo of our own
    /// save is not mistaken for a user edit and does not revert pending changes.
    written_config: Option<config::Config>,
    layout_dirty: Option<Instant>,
    last_inbox_poll: Instant,
    color_cache: crate::style::ColorCache,
    closed: Vec<ClosedDocument>,
    instance: Instance,
    reload: Arc<AtomicBool>,
    _watcher: Option<watch::ConfigWatcher>,
    _inbox_watcher: Option<watch::ConfigWatcher>,
    inbox_watched: bool,
    editor_font: Font,
    editor_size: f32,
    font_names: Vec<&'static str>,
    font_draft: String,
    system_monospace: String,
    theme: Option<Theme>,
    ui_palette: Option<config::Palette>,
    save_queue: std::collections::VecDeque<String>,
    window_size: iced::Size,
    sidebar_width: f32,
    sidebar_dragging: bool,
    sidebar_scroll_y: f32,
    top_tabs_scroll_x: f32,
    tab_dragging: bool,
    modifiers: keyboard::Modifiers,
    association_status: crate::associations::AssociationStatus,
    #[cfg(target_os = "macos")]
    macos_menu_flags: Option<crate::macos_menu::MenuFlags>,
}

impl App {
    fn new(paths: Paths, arguments: Vec<PathBuf>, instance: Instance) -> Result<Self, String> {
        let loaded = config::load(&paths);
        if !paths.config_file().exists() {
            config::save(&paths, &loaded.config)?;
        }
        let storage = Storage::open(&paths.session_db())?;
        let mut session = storage.restore_session()?;
        let window_size = storage
            .get_state("window")?
            .and_then(|value| {
                let mut parts = value
                    .split_whitespace()
                    .filter_map(|part| part.parse::<f32>().ok());
                Some(iced::Size::new(
                    parts.next()?.clamp(540.0, 4000.0),
                    parts.next()?.clamp(360.0, 3000.0),
                ))
            })
            .unwrap_or(iced::Size::new(780.0, 540.0));
        let sidebar_width = storage
            .get_state("sidebar_width")?
            .and_then(|value| value.trim().parse::<f32>().ok())
            .map(|width| clamped_sidebar_width(width, window_size.width))
            .unwrap_or(DEFAULT_SIDEBAR_WIDTH);
        let mut notices = files::refresh_from_disk(&mut session.documents);
        if let Some(moved) = storage.recovered_from() {
            notices.insert(
                0,
                format!(
                    "The recovery database could not be opened and was replaced. \
                     The old file was kept as {} in case anything can be salvaged from it.",
                    moved.display()
                ),
            );
        }
        let active = session
            .documents
            .iter()
            .position(|d| Some(&d.id) == session.active_id.as_ref())
            .unwrap_or(0);
        let reload = Arc::new(AtomicBool::new(false));
        let changed = reload.clone();
        let watcher = watch::watch(paths.watch_dirs(), move || {
            changed.store(true, Ordering::Relaxed);
            push_watch_event(WatchEvent::Config);
        })
        .ok();
        let inbox_watcher = watch::watch_with_quiet_period(
            vec![instance.inbox_dir().to_path_buf()],
            Duration::from_millis(15),
            move || {
                push_watch_event(WatchEvent::Inbox);
            },
        )
        .ok();
        let inbox_watched = inbox_watcher.is_some();
        let docs: Vec<Document> = session
            .documents
            .into_iter()
            .enumerate()
            .map(|(i, state)| {
                if i == active {
                    Document::new(state)
                } else {
                    Document::new_lazy(state)
                }
            })
            .collect();
        let mut app = Self {
            docs,
            active,
            storage,
            paths,
            font_draft: loaded.config.editor.font.clone(),
            config: loaded.config,
            error: loaded
                .error
                .into_iter()
                .chain(notices)
                .reduce(|a, b| format!("{a}\n\n{b}")),
            search: Search::default(),
            find_open: false,
            replace_open: false,
            root_menu: false,
            menu: None,
            submenu: None,
            settings_open: false,
            font_picker: false,
            font_filter: String::new(),
            font_families: Vec::new(),
            custom_themes: Vec::new(),
            about_open: false,
            go_open: false,
            go_line: String::new(),
            discard_id: None,
            last_error: None,
            quit_pending: false,
            search_stale: true,
            search_dirty: None,
            selection: 0..0,
            settings_dirty: None,
            written_config: None,
            layout_dirty: None,
            last_inbox_poll: Instant::now(),
            color_cache: Default::default(),
            closed: Vec::new(),
            instance,
            reload,
            _watcher: watcher,
            _inbox_watcher: inbox_watcher,
            inbox_watched,
            system_monospace: system_font("monospace").unwrap_or_default(),
            editor_font: Font::MONOSPACE,
            editor_size: DEFAULT_FONT_SIZE as f32 * 4.0 / 3.0,
            font_names: Vec::new(),
            theme: None,
            ui_palette: None,
            save_queue: std::collections::VecDeque::new(),
            window_size,
            sidebar_width,
            sidebar_dragging: false,
            sidebar_scroll_y: 0.0,
            top_tabs_scroll_x: 0.0,
            tab_dragging: false,
            modifiers: keyboard::Modifiers::default(),
            association_status: crate::associations::initial_status(),
            #[cfg(target_os = "macos")]
            macos_menu_flags: None,
        };
        for path in arguments {
            app.open_path(path);
        }
        if app.docs.is_empty() {
            app.new_document();
        }
        if let Some(doc) = app.docs.get_mut(app.active) {
            doc.restore_history(&app.storage)?;
        }
        app.persist()?;
        app.apply_appearance();
        app.selection = app.doc().selected_range();
        app.sync_macos_flags();
        app.sync_macos_recent();
        Ok(app)
    }
    pub(super) fn shows_in_window_menu_bar(&self) -> bool {
        !cfg!(target_os = "macos") && self.config.window.menu_bar
    }
    pub(super) fn shows_root_menu_button(&self) -> bool {
        !cfg!(target_os = "macos") && !self.config.window.menu_bar
    }
    #[cfg(target_os = "macos")]
    fn sync_macos_flags(&mut self) {
        let Some(doc) = self.docs.get(self.active) else {
            return;
        };
        let flags = crate::macos_menu::MenuFlags {
            can_undo: doc.can_undo(),
            can_redo: doc.can_redo(),
            has_selection: !self.selection.is_empty(),
            status_bar: self.config.window.status_bar,
            word_wrap: self.config.editor.word_wrap,
        };
        if self.macos_menu_flags != Some(flags) {
            self.macos_menu_flags = Some(flags);
            crate::macos_menu::sync_flags(flags);
        }
    }
    #[cfg(not(target_os = "macos"))]
    fn sync_macos_flags(&mut self) {}
    #[cfg(target_os = "macos")]
    pub(super) fn sync_macos_recent(&self) {
        crate::macos_menu::sync_recent(&self.closed);
    }
    #[cfg(not(target_os = "macos"))]
    pub(super) fn sync_macos_recent(&self) {}
    fn colors(&self) -> crate::style::Resolver<'_> {
        crate::style::Resolver::new(&self.color_cache, self.ui_palette.as_ref())
    }
    pub(super) fn is_dark(&self) -> bool {
        if let Some(theme) = &self.theme {
            theme.palette().background.r < 0.5
        } else {
            self.color_cache
                .get()
                .is_some_and(|(palette, _)| palette.background.r < 0.5)
        }
    }
    pub(super) fn close_menus(&mut self) {
        self.root_menu = false;
        self.menu = None;
        self.submenu = None;
    }
    pub(super) fn document_title(&self) -> String {
        self.docs
            .get(self.active)
            .map(|d| {
                let label = if d.state.file_path.is_some() {
                    d.state.title.clone()
                } else {
                    truncate_label(d.state.display_title(), 48)
                };
                format!("{}{label}", if d.state.dirty { "*" } else { "" })
            })
            .unwrap_or_default()
    }
    fn title(&self) -> String {
        let doc = self.document_title();
        if doc.is_empty() {
            "RusTXT".into()
        } else {
            format!("RusTXT — {doc}")
        }
    }
    fn theme(&self) -> Option<Theme> {
        self.theme.clone()
    }
    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            window::events().map(|(_, event)| Message::Window(event)),
            crate::macos_open::subscription().map(Message::OpenExternal),
            crate::macos_menu::subscription(),
            iced::Subscription::run(watch_stream).map(|event| match event {
                WatchEvent::Config => Message::ConfigChanged,
                WatchEvent::Inbox => Message::InboxReady,
            }),
            iced::event::listen_with(|event, status, _| {
                if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
                    return Some(Message::Modifiers(modifiers));
                }
                if matches!(
                    &event,
                    Event::Keyboard(keyboard::Event::KeyPressed {
                        key: Key::Named(Named::Escape),
                        ..
                    })
                ) {
                    return Some(Message::Dismiss);
                }
                if status == iced::event::Status::Ignored {
                    if let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) =
                        event
                    {
                        return shortcut(key.as_ref(), modifiers);
                    }
                }
                None
            }),
        ];
        if let Some(period) = tick_period(
            &self.docs,
            self.active,
            self.settings_dirty.is_some() || self.layout_dirty.is_some(),
            self.reload.load(Ordering::Relaxed),
            self.search_dirty.is_some(),
            self.inbox_watched,
        ) {
            subs.push(iced::time::every(period).map(|_| Message::Tick));
        }
        if self.sidebar_dragging {
            subs.push(iced::event::listen_with(|event, _, _| match event {
                Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::SidebarResize(position.x))
                }
                Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                    Some(Message::SidebarResizeEnd)
                }
                _ => None,
            }));
        }
        Subscription::batch(subs)
    }
    pub(super) fn activate(&mut self, index: usize) {
        if index >= self.docs.len() {
            return;
        }
        self.active = index;
        let result = self.docs[index].ensure_loaded(&self.storage);
        self.report(result);
    }
    fn doc(&self) -> &Document {
        &self.docs[self.active]
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.docs[self.active]
    }
    /// Show an error. One already on screen is kept and the new one appended,
    /// so several failing files at startup do not hide each other.
    fn report(&mut self, result: Result<(), String>) {
        if let Err(error) = result {
            self.error = Some(match self.error.take() {
                Some(shown) if shown != error && shown.len() < 2000 => {
                    format!("{shown}\n\n{error}")
                }
                Some(shown) => shown,
                None => error,
            });
        }
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        if self.docs.is_empty() {
            // Only reachable between `iced::exit()` and shutdown.
            return Task::none();
        }
        let pure_scroll = matches!(
            &message,
            Message::ScrollVertical(_)
                | Message::ScrollHorizontal(_)
                | Message::ScrollHorizontalBy(_)
                | Message::SidebarScroll(_)
                | Message::TopTabsScroll(_)
                | Message::Action(iced::widget::text_editor::Action::Scroll { .. })
        );
        let task = self.handle(message);
        if !pure_scroll {
            if let Some(doc) = self.docs.get(self.active) {
                self.selection = doc.selected_range();
                if self.find_open {
                    if self.search.all_tabs {
                        self.search.locate_all(self.active, &self.selection);
                    } else {
                        self.search.locate(&self.selection);
                    }
                }
            }
            self.sync_macos_flags();
        }
        task
    }
    fn handle(&mut self, message: Message) -> Task<Message> {
        let modal_open = self.error.is_some()
            || self.settings_open
            || self.about_open
            || self.go_open
            || self.discard_id.is_some();
        if modal_open
            && (matches!(
                message,
                Message::Action(_)
                    | Message::Undo(_)
                    | Message::Copy(_)
                    | Message::Paste
                    | Message::SelectAll
                    | Message::Delete
                    | Message::Find(_)
                    | Message::FindNext(_)
                    | Message::Date
                    | Message::ToggleLineEnding
                    | Message::CloseActive
                    | Message::NextTab(_)
                    | Message::ReorderTab(..)
                    | Message::New
                    | Message::Open
                    | Message::Save(_)
                    | Message::SaveAll
                    | Message::Print
                    | Message::GoTo
                    | Message::ReopenLast
                    | Message::Menu(_)
                    | Message::RootMenu
                    | Message::HoverMenu(_)
                    | Message::Settings
                    | Message::About
                    | Message::Discard
            ) || (!self.settings_open
                && matches!(message, Message::ZoomBy(_) | Message::Zoom(_))))
        {
            return Task::none();
        }
        match message {
            Message::CloseActive
            | Message::NextTab(_)
            | Message::Tick
            | Message::InboxReady
            | Message::ConfigChanged
            | Message::New
            | Message::Open
            | Message::Opened(_)
            | Message::OpenExternal(_)
            | Message::Save(_)
            | Message::SaveAll
            | Message::SaveNext
            | Message::SavePicked(..)
            | Message::Select(_)
            | Message::ReorderTab(..)
            | Message::TabDragActive(_)
            | Message::TabScrollBy(_)
            | Message::Close(_)
            | Message::Quit
            | Message::ReopenLast
            | Message::Reopen(_)
            | Message::Discard
            | Message::ConfirmDiscard(_)
            | Message::Print
            | Message::SidebarResizeStart
            | Message::SidebarResize(_)
            | Message::SidebarResizeEnd
            | Message::SidebarResizeReset
            | Message::SidebarScroll(_)
            | Message::TopTabsScroll(_)
            | Message::TopTabsScrollStep(_)
            | Message::Window(_) => self.update_documents(message),
            Message::Modifiers(_)
            | Message::Action(_)
            | Message::ScrollVertical(_)
            | Message::ScrollHorizontal(_)
            | Message::ScrollHorizontalBy(_)
            | Message::Undo(_)
            | Message::Copy(_)
            | Message::Paste
            | Message::Pasted(_)
            | Message::SelectAll
            | Message::Delete
            | Message::Date
            | Message::ToggleLineEnding => self.update_editing(message),
            Message::ZoomBy(_)
            | Message::Settings
            | Message::Wrap(_)
            | Message::Status(_)
            | Message::Theme(_)
            | Message::ToggleTheme
            | Message::Font(_)
            | Message::ChooseFont
            | Message::FontFilter(_)
            | Message::FontChosen(_)
            | Message::ResetFont
            | Message::ApplyFont
            | Message::Zoom(_)
            | Message::Titlebar(_)
            | Message::TabPosition(_)
            | Message::MenuBar(_)
            | Message::RegisterAssociation
            | Message::UnregisterAssociation
            | Message::OpenDefaultApps
            | Message::AssociationUpdated(_) => self.update_settings(message),
            Message::ToggleReplace
            | Message::Find(_)
            | Message::Query(_)
            | Message::Replacement(_)
            | Message::MatchCase(_)
            | Message::WholeWord(_)
            | Message::Regex(_)
            | Message::SearchAllTabs(_)
            | Message::FindNext(_)
            | Message::Replace
            | Message::ReplaceAll => self.update_find(message),
            Message::CloseMenu
            | Message::Submenu(_)
            | Message::Menu(_)
            | Message::RootMenu
            | Message::HoverMenu(_) => self.update_menus(message),
            Message::Dismiss
            | Message::About
            | Message::GoTo
            | Message::GoLine(_)
            | Message::Go
            | Message::OpenLink(_) => self.update_dialogs(message),
        }
    }
}

/// Tick quickly while anything is waiting to be written, restored, or
/// re-searched; when idle and OS inbox watching is active, skip the timer
/// completely so idle CPU wakeups drop to zero.
fn tick_period(
    docs: &[Document],
    active: usize,
    deferred: bool,
    reload: bool,
    search_pending: bool,
    inbox_watched: bool,
) -> Option<Duration> {
    if search_pending {
        return Some(SEARCH_DEBOUNCE);
    }
    let busy = deferred
        || reload
        || docs.iter().any(|d| d.content_dirty || d.view_dirty)
        || docs.get(active).is_some_and(Document::viewport_pending);
    if busy {
        Some(FAST_TICK)
    } else if inbox_watched {
        None
    } else {
        Some(SLOW_TICK)
    }
}

pub(super) fn truncate_label(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::text_editor::{Action, Edit, Motion};
    use rustxt_core::storage::{DocumentState, LineEnding};

    fn doc(text: &str) -> Document {
        let mut state = DocumentState::untitled(std::iter::empty(), LineEnding::Lf);
        state.content = text.into();
        Document::new(state)
    }

    #[test]
    fn timer_only_runs_fast_while_work_is_pending() {
        let mut docs = vec![doc("a"), doc("b")];
        // A fresh document still has its viewport to restore on the first tick.
        assert_eq!(
            tick_period(&docs, 0, false, false, false, false),
            Some(FAST_TICK)
        );
        for d in &mut docs {
            d.restore_viewport(true);
        }
        assert_eq!(
            tick_period(&docs, 0, false, false, false, false),
            Some(SLOW_TICK)
        );
        assert_eq!(tick_period(&docs, 0, false, false, false, true), None);
        docs[1].action(Action::Move(Motion::Right));
        assert_eq!(
            tick_period(&docs, 0, false, false, false, true),
            Some(FAST_TICK)
        );
        docs[1].view_dirty = false;
        assert_eq!(tick_period(&docs, 0, false, false, false, true), None);
        docs[0].action(Action::Edit(Edit::Insert('x')));
        assert_eq!(
            tick_period(&docs, 0, false, false, false, true),
            Some(FAST_TICK)
        );
        docs[0].content_dirty = false;
        docs[0].view_dirty = false;
        assert_eq!(
            tick_period(&docs, 0, true, false, false, true),
            Some(FAST_TICK)
        );
        assert_eq!(
            tick_period(&docs, 0, false, true, false, true),
            Some(FAST_TICK)
        );
        assert_eq!(
            tick_period(&docs, 0, false, false, true, true),
            Some(SEARCH_DEBOUNCE)
        );
        assert_eq!(
            tick_period(&docs, 0, false, false, false, false),
            Some(SLOW_TICK)
        );
        assert_eq!(tick_period(&[], 0, false, false, false, true), None);
    }

    #[test]
    fn modal_guard_blocks_shortcuts_over_errors_but_allows_settings_zoom() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());
        app.error = Some("disk full".into());

        let _ = app.update(Message::New);
        let _ = app.update(Message::GoTo);
        let _ = app.update(Message::Menu(Menu::File));
        let _ = app.update(Message::ZoomBy(10));
        assert_eq!(app.docs.len(), 1);
        assert!(!app.go_open);
        assert!(app.menu.is_none());
        assert_eq!(app.config.appearance.zoom, 100);

        let _ = app.update(Message::Dismiss);
        assert!(app.error.is_none());

        app.settings_open = true;
        let _ = app.update(Message::ZoomBy(10));
        let _ = app.update(Message::GoTo);
        assert_eq!(app.config.appearance.zoom, 110);
        assert!(!app.go_open);
    }

    #[test]
    fn toggle_theme_switches_strictly_between_light_and_dark() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());

        let _ = app.update(Message::Theme("light".into()));
        assert!(!app.is_dark());
        let _ = app.update(Message::ToggleTheme);
        assert_eq!(app.config.appearance.theme, "dark");
        assert!(app.is_dark());
        let _ = app.update(Message::ToggleTheme);
        assert_eq!(app.config.appearance.theme, "light");
        assert!(!app.is_dark());

        // Under "auto", color_cache reflects the active system/resolved palette.
        let _ = app.update(Message::Theme("auto".into()));
        let _ = app.colors().get(&Theme::Dark);
        assert!(app.is_dark());
        let _ = app.update(Message::ToggleTheme);
        assert_eq!(app.config.appearance.theme, "light");

        let _ = app.update(Message::Theme("auto".into()));
        let _ = app.colors().get(&Theme::Light);
        assert!(!app.is_dark());
        let _ = app.update(Message::ToggleTheme);
        assert_eq!(app.config.appearance.theme, "dark");
    }

    #[test]
    fn hidden_menu_bar_context_menu_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());
        assert!(!app.config.window.menu_bar);

        let _ = app.update(Message::MenuBar(true));
        assert!(app.config.window.menu_bar);
        let _ = app.update(Message::MenuBar(false));
        assert!(!app.config.window.menu_bar);
        assert!(!app.root_menu);

        let _ = app.update(Message::RootMenu);
        assert!(app.root_menu);
        assert!(app.menu.is_none());

        let _ = app.update(Message::HoverMenu(Menu::File));
        assert!(app.root_menu);
        assert_eq!(app.menu, Some(Menu::File));

        let _ = app.update(Message::New);
        assert!(!app.root_menu);
        assert!(app.menu.is_none());
        assert!(app.submenu.is_none());

        let _ = app.update(Message::Menu(Menu::Edit));
        assert!(app.root_menu);
        assert_eq!(app.menu, Some(Menu::Edit));
        let _ = app.update(Message::CloseMenu);
        assert!(!app.root_menu);
        assert!(app.menu.is_none());
    }

    #[test]
    fn window_title_shows_app_name_prefix_dirty_marker_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());
        assert_eq!(app.title(), "RusTXT — Untitled 1");

        app.doc_mut().replace(0..0, "\n  First note line");
        assert_eq!(app.title(), "RusTXT — *First note line");

        let long = "a".repeat(60);
        let len = app.doc().state.content.len();
        app.doc_mut().replace(0..len, &long);
        assert_eq!(app.title(), format!("RusTXT — *{}…", "a".repeat(48)));

        let file = dir.path().join("readme.md");
        std::fs::write(&file, "# Hello").unwrap();
        app.open_path(file);
        assert_eq!(app.title(), "RusTXT — readme.md");

        app.doc_mut().replace(0..0, "edit ");
        assert_eq!(app.title(), "RusTXT — *readme.md");
    }

    #[test]
    fn horizontal_scroll_ignored_when_word_wrap_enabled() {
        use iced_graphics::core::text::editor::Editor as _;

        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());
        app.doc_mut().replace(0..0, &"w".repeat(400));

        // Simulate laid-out editor bounds of 200x200 with Wrap::None vs Wrap::WordOrGlyph.
        let mut editor = iced_graphics::text::Editor::with_text(&"w".repeat(400));
        let mut hl = iced::advanced::text::highlighter::PlainText;
        editor.update(
            iced::Size::new(200.0, 200.0),
            iced::Font::MONOSPACE,
            iced::Pixels(14.0),
            iced::widget::text::LineHeight::default(),
            iced::widget::text::Wrapping::None,
            &mut hl,
        );
        let (_, _, _, sx, vw, cw) = editor.scroll_metrics();
        assert_eq!(sx, 0.0);
        assert_eq!(vw, 200.0);
        assert!(cw > 200.0);

        editor.scroll_horizontal_by(50.0);
        assert!(editor.scroll_position().2 > 0.0);

        editor.update(
            iced::Size::new(200.0, 200.0),
            iced::Font::MONOSPACE,
            iced::Pixels(14.0),
            iced::widget::text::LineHeight::default(),
            iced::widget::text::Wrapping::WordOrGlyph,
            &mut hl,
        );
        assert_eq!(editor.scroll_position().2, 0.0);

        let _ = app.update(Message::Wrap(true));
        let _ = app.update(Message::ScrollHorizontal(0.5));
        assert_eq!(app.doc().content().scroll_position().2, 0.0);
    }

    #[test]
    fn toggling_word_wrap_with_lazy_inactive_tabs_does_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let paths = config::Paths {
            config_dir: dir.path().join("config"),
            data_dir: dir.path().join("data"),
            cache_dir: dir.path().join("cache"),
            omarchy_theme_dir: dir.path().join("omarchy"),
        };
        {
            let instance = crate::instance::Instance::acquire(&paths.data_dir, &[])
                .unwrap()
                .unwrap();
            let mut app = App::new(paths.clone(), Vec::new(), instance).unwrap();
            app.doc_mut().replace(0..0, "first tab line");
            let _ = app.update(Message::New);
            app.doc_mut().replace(0..0, "second tab line");
            app.persist().unwrap();
        }

        let instance = crate::instance::Instance::acquire(&paths.data_dir, &[])
            .unwrap()
            .unwrap();
        let mut app = App::new(paths, Vec::new(), instance).unwrap();
        assert_eq!(app.docs.len(), 2);

        let inactive = usize::from(app.active == 0);
        assert!(app.docs[inactive].viewport_pending() || !app.docs[inactive].content_dirty);

        for wrap in [false, true, false, true] {
            let _ = app.update(Message::Wrap(wrap));
            assert_eq!(app.config.editor.word_wrap, wrap);
        }

        let _ = app.update(Message::Select(inactive));
        let wrap = app.config.editor.word_wrap;
        app.doc_mut().restore_viewport(wrap);
        assert_eq!(app.doc().content().scroll_position().2, 0.0);
    }

    #[test]
    fn parse_cli_paths_drops_macos_psn_arguments_and_keeps_files() {
        let args = [
            std::ffi::OsString::from("-psn_0_123456"),
            std::ffi::OsString::from("note.txt"),
            std::ffi::OsString::from("مرحبا.txt"),
        ];
        let parsed = parse_cli_paths(args);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].ends_with("note.txt"));
        assert!(parsed[1].ends_with("مرحبا.txt"));
    }

    #[test]
    fn in_window_menu_visibility_matches_platform_and_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());

        let _ = app.update(Message::MenuBar(false));
        assert!(!app.shows_in_window_menu_bar());
        assert_eq!(app.shows_root_menu_button(), !cfg!(target_os = "macos"));

        let _ = app.update(Message::MenuBar(true));
        assert_eq!(app.shows_in_window_menu_bar(), !cfg!(target_os = "macos"));
        assert!(!app.shows_root_menu_button());
    }
}
