//! Document lifecycle: tabs, files, persistence, external changes and printing.

use super::{App, Message, EDITOR};
use crate::document::Document;
use iced::{
    widget::{operation, text_editor},
    window, Task,
};
use rustxt_core::{
    config, files,
    storage::{DocumentState, LineEnding},
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const INBOX_INTERVAL: Duration = Duration::from_secs(1);
/// Settle time before a burst of zoom notches or resize events hits disk.
const DEBOUNCE: Duration = Duration::from_millis(400);
const PRINT_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const SAVE_NAME_MAX_CHARS: usize = 32;
pub(super) const TOP_TAB_WIDTH: f32 = 216.0;
pub(super) const TOP_TAB_SPACING: f32 = 4.0;

pub(super) fn top_tabs_layout(
    tab_count: usize,
    window_width: f32,
    show_menu_button: bool,
) -> (bool, f32, f32) {
    let right_controls = if show_menu_button {
        36.0 + 4.0 + 30.0 + 4.0 + 30.0
    } else {
        36.0 + 4.0 + 30.0
    };
    let base_viewport = (window_width - 12.0 - right_controls - 4.0).max(1.0);
    let content_width =
        tab_count as f32 * TOP_TAB_WIDTH + tab_count.saturating_sub(1) as f32 * TOP_TAB_SPACING;
    let overflows = content_width > base_viewport + 1.0;
    let viewport_width = if overflows {
        (base_viewport - 2.0 * (28.0 + 4.0)).max(1.0)
    } else {
        base_viewport
    };
    let max_scroll_x = (content_width - viewport_width).max(0.0);
    (overflows, viewport_width, max_scroll_x)
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(super) fn suggested_save_name(state: &DocumentState) -> String {
    if state.file_path.is_some() {
        return state.title.clone();
    }
    let sanitized: String = state
        .display_title()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();

    let mut out = String::new();
    let mut out_chars = 0usize;
    for word in sanitized.split_whitespace() {
        let word_chars = word.chars().count();
        if out.is_empty() {
            if word_chars > SAVE_NAME_MAX_CHARS {
                out = word.chars().take(SAVE_NAME_MAX_CHARS).collect();
            } else {
                out.push_str(word);
            }
            out_chars = out.chars().count();
        } else if out_chars + 1 + word_chars <= SAVE_NAME_MAX_CHARS {
            out.push(' ');
            out.push_str(word);
            out_chars += 1 + word_chars;
        } else {
            break;
        }
    }

    let trimmed = out
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end_matches(|c: char| {
            c == '.' || c.is_whitespace() || matches!(c, ',' | ';' | '-' | '\u{2013}' | '\u{2014}')
        });

    if trimmed.is_empty() || is_windows_reserved_name(trimmed) {
        state.title.clone()
    } else {
        trimmed.to_string()
    }
}

impl App {
    pub(super) fn persist(&mut self) -> Result<(), String> {
        let Self {
            docs,
            storage,
            active,
            closed,
            ..
        } = self;
        storage.with_transaction(|| {
            for doc in docs.iter_mut() {
                if doc.content_dirty {
                    doc.persist(storage)?;
                } else if doc.view_dirty {
                    doc.persist_view(storage)?;
                }
            }
            let order: Vec<_> = docs.iter().map(|d| d.state.id.clone()).collect();
            let active_id = order.get(*active).map(String::as_str).unwrap_or("");
            storage.update_layout(&order, active_id)
        })?;
        *closed = storage.closed_documents()?;
        self.sync_macos_recent();
        Ok(())
    }
    /// Write what changed since the last tick inside a single transaction:
    /// a full snapshot for edited text, or only cursor and scroll when just the view moved.
    fn flush(&mut self) -> Result<(), String> {
        let Self { docs, storage, .. } = self;
        if !docs.iter().any(|d| d.content_dirty || d.view_dirty) {
            return Ok(());
        }
        storage.with_transaction(|| {
            for doc in docs.iter_mut() {
                if doc.content_dirty {
                    doc.persist(storage)?;
                } else if doc.view_dirty {
                    doc.persist_view(storage)?;
                }
            }
            Ok(())
        })
    }
    /// Debounced config and window-size writes; `force` flushes them now.
    pub(super) fn flush_deferred(&mut self, force: bool) -> Result<(), String> {
        let due = |since: Option<Instant>| since.is_some_and(|t| force || t.elapsed() >= DEBOUNCE);
        if due(self.settings_dirty) {
            self.settings_dirty = None;
            config::save(&self.paths, &self.config)?;
            self.written_config = Some(self.config.clone());
        }
        if due(self.layout_dirty) {
            self.layout_dirty = None;
            self.storage.set_state(
                "window",
                &format!(
                    "{} {} 0",
                    self.window_size.width as u32, self.window_size.height as u32
                ),
            )?;
            self.storage.set_state(
                "sidebar_width",
                &format!("{}", self.sidebar_width.round() as u32),
            )?;
        }
        Ok(())
    }
    pub(super) fn new_document(&mut self) {
        let state = DocumentState::untitled(
            self.docs.iter().map(|d| d.state.title.as_str()),
            LineEnding::Lf,
        );
        let mut doc = Document::new(state);
        doc.content_dirty = true;
        self.docs.push(doc);
        self.active = self.docs.len() - 1;
    }
    pub(super) fn reorder_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.docs.len() || to >= self.docs.len() {
            return;
        }
        let doc = self.docs.remove(from);
        self.docs.insert(to, doc);
        if self.active == from {
            self.active = to;
        } else if from < self.active && self.active <= to {
            self.active -= 1;
        } else if to <= self.active && self.active < from {
            self.active += 1;
        }
    }
    fn is_lone_blank_untitled(&self) -> bool {
        self.docs.len() == 1
            && self.docs[0].state.file_path.is_none()
            && !self.docs[0].state.dirty
            && self.docs[0].state.content.is_empty()
    }
    fn open_tab_for(&self, path: &Path) -> Option<usize> {
        self.docs.iter().position(|d| {
            d.state
                .file_path
                .as_ref()
                .is_some_and(|p| files::same_file(Path::new(p), path))
        })
    }
    pub(super) fn open_path(&mut self, path: PathBuf) {
        if let Some(index) = self.open_tab_for(&path) {
            self.activate(index);
            return;
        }
        match files::read_document(&path.to_string_lossy()) {
            Ok(state) => {
                let mut doc = Document::new(state);
                doc.content_dirty = true;
                if self.is_lone_blank_untitled() {
                    let _ = self.storage.close_document(&self.docs[0].state.id, true);
                    self.docs[0] = doc;
                    self.active = 0;
                } else {
                    self.docs.push(doc);
                    self.active = self.docs.len() - 1;
                }
            }
            Err(error) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let error = if error.contains(&name) {
                    error
                } else {
                    format!("{name}: {error}")
                };
                self.report(Err(error));
            }
        }
    }
    fn open_external_paths(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        for path in paths {
            self.open_path(path);
        }
        let result = self.persist();
        self.report(result);
        self.refresh_search();
        crate::macos_open::activate_app();
        Task::batch([
            window::oldest()
                .and_then(|id| Task::batch([window::minimize(id, false), window::gain_focus(id)])),
            operation::focus(EDITOR),
        ])
    }
    fn write(&mut self, id: &str, path: PathBuf) -> Result<(), String> {
        let Some(index) = self.docs.iter().position(|d| d.state.id == id) else {
            return Ok(());
        };
        let mut state = self.docs[index].state.clone();
        if state
            .file_path
            .as_ref()
            .is_some_and(|p| files::same_file(std::path::Path::new(p), &path))
            && files::changed_on_disk(&state, &path)?
        {
            return Err("This file changed on disk. Use Save As to preserve both versions.".into());
        }
        if self.docs.iter().enumerate().any(|(i, d)| {
            i != index
                && d.state
                    .file_path
                    .as_ref()
                    .is_some_and(|p| files::same_file(std::path::Path::new(p), &path))
        }) {
            return Err("This file is already open in another tab.".into());
        }
        files::save_document(&mut state, &path)?;
        self.docs[index].mark_saved(state);
        self.flush()
    }
    fn save(&mut self, index: usize, picker: bool) -> Task<Message> {
        let doc = &self.docs[index];
        let id = doc.state.id.clone();
        if !picker {
            if let Some(path) = &doc.state.file_path {
                let path = PathBuf::from(path);
                let result = self.write(&id, path);
                self.report(result);
                return Task::none();
            }
        }
        let name = suggested_save_name(&doc.state);
        window::oldest().and_then(move |window_id| {
            let id = id.clone();
            let name = name.clone();
            window::run(window_id, move |window| {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_title("Save as")
                    .set_file_name(name)
                    .set_parent(&window);
                async move {
                    Message::SavePicked(id, dialog.save_file().await.map(|f| f.path().to_owned()))
                }
            })
            .then(Task::future)
        })
    }
    pub(super) fn update_documents(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CloseActive => return self.update(Message::Close(self.active)),
            Message::NextTab(backwards) => {
                let count = self.docs.len();
                if count == 0 {
                    return Task::none();
                }
                let reverse = self.config.window.tab_position == config::TabPosition::Left;
                let step_back = backwards ^ reverse;
                return self.update(Message::Select(if step_back {
                    (self.active + count - 1) % count
                } else {
                    (self.active + 1) % count
                }));
            }
            Message::Tick => {
                if let Some(doc) = self.docs.get_mut(self.active) {
                    doc.restore_viewport(self.config.editor.word_wrap);
                }
                if self
                    .search_dirty
                    .is_some_and(|t| t.elapsed() >= super::SEARCH_DEBOUNCE)
                {
                    self.rebuild_search();
                }
                match self.flush() {
                    Ok(()) => self.last_error = None,
                    Err(error) => {
                        if self.last_error.as_ref() != Some(&error) {
                            self.report(Err(format!(
                                "Your drafts could not be stored: {error}. Editing continues, \
                                 but changes are not recoverable until storing works again; \
                                 save important text to a file."
                            )));
                            self.last_error = Some(error);
                        }
                    }
                }
                let result = self.flush_deferred(false);
                self.report(result);
                if self.reload.swap(false, Ordering::Relaxed) {
                    self.reload_config();
                }
                if !self.inbox_watched && self.last_inbox_poll.elapsed() >= INBOX_INTERVAL {
                    self.last_inbox_poll = Instant::now();
                    match self.instance.receive() {
                        Ok(messages) if !messages.is_empty() => {
                            let paths: Vec<PathBuf> = messages.into_iter().flatten().collect();
                            return self.open_external_paths(paths);
                        }
                        Err(error) => self.error = Some(error),
                        _ => {}
                    }
                }
            }
            Message::InboxReady => match self.instance.receive() {
                Ok(messages) if !messages.is_empty() => {
                    let paths: Vec<PathBuf> = messages.into_iter().flatten().collect();
                    return self.open_external_paths(paths);
                }
                Err(error) => self.error = Some(error),
                _ => {}
            },
            Message::ConfigChanged => {
                self.reload.store(false, Ordering::Relaxed);
                self.reload_config();
            }
            Message::New => {
                self.close_menus();
                self.new_document();
                let result = self.persist();
                self.report(result);
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Open => {
                self.close_menus();
                return window::oldest().and_then(|id| {
                    window::run(id, |window| {
                        let dialog = rfd::AsyncFileDialog::new()
                            .set_title("Open text files")
                            .set_parent(&window);
                        async move {
                            Message::Opened(dialog.pick_files().await.map(|files| {
                                files.into_iter().map(|f| f.path().to_owned()).collect()
                            }))
                        }
                    })
                    .then(Task::future)
                });
            }
            Message::Opened(paths) => {
                if let Some(paths) = paths {
                    for path in paths {
                        self.open_path(path);
                    }
                }
                let result = self.persist();
                self.report(result);
                self.refresh_search();
                return operation::focus(EDITOR);
            }
            Message::OpenExternal(paths) => return self.open_external_paths(paths),
            Message::Save(picker) => {
                self.close_menus();
                return self.save(self.active, picker);
            }
            Message::SaveAll => {
                self.close_menus();
                self.save_queue = self
                    .docs
                    .iter()
                    .filter(|d| d.state.dirty || d.state.file_path.is_none())
                    .map(|d| d.state.id.clone())
                    .collect();
                return self.update(Message::SaveNext);
            }
            Message::SaveNext => {
                while let Some(id) = self.save_queue.pop_front() {
                    let Some(index) = self.docs.iter().position(|d| d.state.id == id) else {
                        continue;
                    };
                    if let Some(path) = self.docs[index].state.file_path.clone() {
                        if let Err(error) = self.write(&id, PathBuf::from(path)) {
                            self.error = Some(error);
                            self.save_queue.clear();
                            break;
                        }
                    } else {
                        return self.save(index, true);
                    }
                }
            }
            Message::SavePicked(id, path) => {
                match path {
                    Some(path) => {
                        if let Err(error) = self.write(&id, path) {
                            self.error = Some(error);
                            self.save_queue.clear();
                        } else if !self.save_queue.is_empty() {
                            return self.update(Message::SaveNext);
                        }
                    }
                    None => self.save_queue.clear(),
                }
                return operation::focus(EDITOR);
            }
            Message::Select(index) => {
                if index < self.docs.len() {
                    self.switch_tab(index);
                }
                self.close_menus();
                self.refresh_search();
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::ReorderTab(from, to) => {
                self.reorder_tab(from, to);
                let result = self.persist();
                self.report(result);
                return operation::focus(EDITOR);
            }
            Message::TabDragActive(active) => {
                self.tab_dragging = active;
            }
            Message::TabScrollBy(delta) => {
                let (id, offset) = match self.config.window.tab_position {
                    config::TabPosition::Top => (
                        super::TOP_TABS_SCROLL,
                        operation::AbsoluteOffset { x: delta, y: 0.0 },
                    ),
                    config::TabPosition::Left => (
                        super::LEFT_TABS_SCROLL,
                        operation::AbsoluteOffset { x: 0.0, y: delta },
                    ),
                };
                return operation::scroll_by(id, offset);
            }
            Message::TopTabsScroll(x) => self.top_tabs_scroll_x = x,
            Message::TopTabsScrollStep(dir) => {
                let (_, _, max_scroll_x) = top_tabs_layout(
                    self.docs.len(),
                    self.window_size.width,
                    self.shows_root_menu_button(),
                );
                let step = TOP_TAB_WIDTH + TOP_TAB_SPACING;
                let next = (self.top_tabs_scroll_x + dir as f32 * step).clamp(0.0, max_scroll_x);
                self.top_tabs_scroll_x = next;
                return operation::scroll_to(
                    super::TOP_TABS_SCROLL,
                    operation::AbsoluteOffset { x: next, y: 0.0 },
                );
            }
            Message::Close(index) => {
                if index >= self.docs.len() {
                    return Task::none();
                }
                if self.docs[index].content_dirty || self.docs[index].view_dirty {
                    let result = if self.docs[index].content_dirty {
                        self.docs[index].persist(&self.storage)
                    } else {
                        self.docs[index].persist_view(&self.storage)
                    };
                    if let Err(error) = result {
                        self.error = Some(error);
                        return Task::none();
                    }
                }
                if let Err(error) = self
                    .storage
                    .close_document(&self.docs[index].state.id, false)
                {
                    self.error = Some(error);
                    return Task::none();
                }
                self.docs.remove(index);
                if self.active > index {
                    self.active -= 1;
                }
                self.active = self.active.min(self.docs.len().saturating_sub(1));
                if !self.docs.is_empty() {
                    self.activate(self.active);
                }
                let result = self.persist();
                self.report(result);
                if self.docs.is_empty() {
                    let _ = self.flush_deferred(true);
                    return iced::exit();
                }
                self.refresh_search();
                return operation::focus(EDITOR);
            }
            Message::Quit => {
                if self.quit_pending {
                    return iced::exit();
                }
                match self.persist().and_then(|_| self.flush_deferred(true)) {
                    Ok(()) => return iced::exit(),
                    Err(error) => {
                        self.quit_pending = true;
                        self.error = Some(format!(
                            "{error}\n\nYour unsaved drafts could not be stored, so they may \
                             not be recovered next time. Save them to files first, or choose \
                             Exit again to quit anyway."
                        ));
                    }
                }
            }
            Message::ReopenLast => {
                if let Some(doc) = self.closed.first() {
                    return self.update(Message::Reopen(doc.id.clone()));
                }
            }
            Message::Reopen(id) => {
                self.close_menus();
                match self.storage.reopen_document(&id) {
                    Ok(Some(mut state)) => {
                        if let Some(existing) = state
                            .file_path
                            .as_deref()
                            .and_then(|p| self.open_tab_for(Path::new(p)))
                        {
                            self.activate(existing);
                            if state.dirty {
                                let _ = self.storage.close_document(&state.id, false);
                                let result = self
                                    .storage
                                    .closed_documents()
                                    .map(|closed| self.closed = closed);
                                self.sync_macos_recent();
                                self.report(result);
                                self.report(Err(format!(
                                    "{} is already open in another tab. Close it first to reopen the unsaved draft.",
                                    state.title
                                )));
                                return Task::none();
                            }
                            let _ = self.storage.close_document(&state.id, true);
                            let result = self.persist();
                            self.report(result);
                            self.refresh_search();
                            return operation::focus(EDITOR);
                        }
                        state.ensure_unique_title(self.docs.iter().map(|d| d.state.title.as_str()));
                        let mut states = vec![state];
                        for problem in files::refresh_from_disk(&mut states) {
                            self.report(Err(problem));
                        }
                        for state in states {
                            let mut doc = Document::new(state);
                            doc.content_dirty = true;
                            let result = doc.restore_history(&self.storage);
                            self.report(result);
                            self.docs.push(doc);
                            self.active = self.docs.len() - 1;
                        }
                        let result = self.persist();
                        self.report(result);
                        self.refresh_search();
                    }
                    Err(error) => self.error = Some(error),
                    _ => {}
                }
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Discard => {
                self.close_menus();
                self.discard_id = Some(self.doc().state.id.clone());
            }
            Message::ConfirmDiscard(id) => {
                if let Some(index) = self.docs.iter().position(|d| d.state.id == id) {
                    if let Err(error) = self.storage.close_document(&id, true) {
                        self.error = Some(error);
                        return Task::none();
                    }
                    self.docs.remove(index);
                    if self.active > index {
                        self.active -= 1;
                    }
                    self.active = self.active.min(self.docs.len().saturating_sub(1));
                    if !self.docs.is_empty() {
                        self.activate(self.active);
                    }
                    self.discard_id = None;
                    let result = self.persist();
                    self.report(result);
                    if self.docs.is_empty() {
                        let _ = self.flush_deferred(true);
                        return iced::exit();
                    }
                    self.refresh_search();
                    return operation::focus(EDITOR);
                }
            }
            Message::Print => {
                self.close_menus();
                let html = print_html(&self.doc().state.content);
                let result = write_print_file(&self.paths.cache_dir, &html).and_then(|path| {
                    webbrowser::open(&path.to_string_lossy()).map_err(|e| e.to_string())
                });
                self.report(result);
            }
            Message::SidebarResizeStart => self.sidebar_dragging = true,
            Message::SidebarResize(x) => {
                if self.sidebar_dragging {
                    self.sidebar_width = super::clamped_sidebar_width(x, self.window_size.width);
                    self.layout_dirty = Some(Instant::now());
                }
            }
            Message::SidebarResizeEnd => self.sidebar_dragging = false,
            Message::SidebarResizeReset => {
                self.sidebar_dragging = false;
                self.sidebar_width = super::DEFAULT_SIDEBAR_WIDTH;
                self.layout_dirty = Some(Instant::now());
            }
            Message::SidebarScroll(y) => self.sidebar_scroll_y = y,
            Message::Window(window::Event::Resized(size)) => {
                self.window_size = size;
                self.layout_dirty = Some(Instant::now());
            }
            Message::Window(window::Event::Unfocused) => {
                self.sidebar_dragging = false;
                self.tab_dragging = false;
            }
            Message::Window(window::Event::CloseRequested) => return self.update(Message::Quit),
            Message::Window(window::Event::FileDropped(path)) => {
                self.open_path(path);
                let result = self.persist();
                self.report(result);
            }
            Message::Window(_) => {}
            _ => unreachable!("not a document message"),
        }
        Task::none()
    }
    pub(super) fn update_editing(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Modifiers(modifiers) => self.modifiers = modifiers,
            Message::Action(action) => {
                if self.modifiers.command() {
                    if let text_editor::Action::Scroll { lines } = action {
                        return self.update(Message::ZoomBy(-lines.signum() * 10));
                    }
                }
                if self.modifiers.shift() && !self.config.editor.word_wrap {
                    if let text_editor::Action::Scroll { lines } = action {
                        self.doc_mut().scroll_horizontal_by(lines as f32 * 24.0);
                        return Task::none();
                    }
                }
                let reveal_tab = !matches!(action, text_editor::Action::Scroll { .. });
                let edits = action.is_edit();
                self.doc_mut().action(action);
                if edits {
                    self.refresh_search();
                }
                if reveal_tab {
                    return self.scroll_active_tab_into_view();
                }
            }
            Message::ScrollVertical(fraction) => {
                self.doc_mut().scroll_to_vertical_fraction(fraction);
            }
            Message::ScrollHorizontal(fraction) => {
                if !self.config.editor.word_wrap {
                    self.doc_mut().scroll_to_horizontal_fraction(fraction);
                }
            }
            Message::ScrollHorizontalBy(delta_px) => {
                if !self.config.editor.word_wrap {
                    self.doc_mut().scroll_horizontal_by(delta_px);
                }
            }
            Message::Undo(redo) => {
                self.close_menus();
                self.doc_mut().undo(redo);
                self.refresh_search();
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Copy(cut) => {
                self.close_menus();
                if let Some(value) = self.doc().content().selection() {
                    if cut {
                        let range = self.doc().selected_range();
                        self.doc_mut().replace(range, "");
                        self.refresh_search();
                    }
                    return iced::clipboard::write(value);
                }
            }
            Message::Paste => {
                self.close_menus();
                return iced::clipboard::read().map(Message::Pasted);
            }
            Message::Pasted(value) => {
                if let Some(value) = value {
                    let range = self.doc().selected_range();
                    self.doc_mut().replace(range, &files::normalize(&value));
                    self.refresh_search();
                }
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::SelectAll => {
                self.close_menus();
                self.doc_mut().action(text_editor::Action::SelectAll);
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Delete => {
                self.close_menus();
                self.doc_mut()
                    .action(text_editor::Action::Edit(text_editor::Edit::Delete));
                self.refresh_search();
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Date => {
                self.close_menus();
                let value = chrono::Local::now().format("%H:%M %Y-%m-%d").to_string();
                let range = self.doc().selected_range();
                self.doc_mut().replace(range, &value);
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::ToggleLineEnding => {
                self.doc_mut().toggle_line_ending();
                return operation::focus(EDITOR);
            }
            _ => unreachable!("not an editing message"),
        }
        Task::none()
    }

    pub(super) fn switch_tab(&mut self, index: usize) {
        self.activate(index);
        let result = self.flush().and_then(|_| {
            self.docs
                .get(self.active)
                .map_or(Ok(()), |d| self.storage.set_active_id(&d.state.id))
        });
        self.report(result);
    }

    pub(super) fn scroll_active_tab_into_view(&mut self) -> Task<Message> {
        if self.docs.is_empty() {
            return Task::none();
        }
        match self.config.window.tab_position {
            config::TabPosition::Top => {
                let (overflows, viewport_w, max_scroll_x) = top_tabs_layout(
                    self.docs.len(),
                    self.window_size.width,
                    self.shows_root_menu_button(),
                );
                if !overflows {
                    self.top_tabs_scroll_x = 0.0;
                    return Task::none();
                }
                let tab_left = self.active as f32 * (TOP_TAB_WIDTH + TOP_TAB_SPACING);
                let tab_right = tab_left + TOP_TAB_WIDTH;
                let current = self.top_tabs_scroll_x.clamp(0.0, max_scroll_x);
                let next = if tab_left < current {
                    tab_left.clamp(0.0, max_scroll_x)
                } else if tab_right > current + viewport_w {
                    (tab_right - viewport_w).clamp(0.0, max_scroll_x)
                } else {
                    return Task::none();
                };
                self.top_tabs_scroll_x = next;
                operation::scroll_to(
                    super::TOP_TABS_SCROLL,
                    operation::AbsoluteOffset { x: next, y: 0.0 },
                )
            }
            config::TabPosition::Left => {
                let slot = self
                    .docs
                    .len()
                    .saturating_sub(1)
                    .saturating_sub(self.active);
                let tab_top = 6.0 + slot as f32 * 38.0;
                let tab_bottom = tab_top + 34.0;
                let viewport_h = (self.window_size.height - 47.0).max(0.0);
                if viewport_h <= 0.0 {
                    return Task::none();
                }
                let content_h = 12.0
                    + self.docs.len() as f32 * 34.0
                    + self.docs.len().saturating_sub(1) as f32 * 4.0;
                let max_y = (content_h - viewport_h).max(0.0);
                let current = self.sidebar_scroll_y.clamp(0.0, max_y);
                let next = if tab_top < current {
                    (tab_top - 6.0).clamp(0.0, max_y)
                } else if tab_bottom > current + viewport_h {
                    (tab_bottom + 6.0 - viewport_h).clamp(0.0, max_y)
                } else {
                    return Task::none();
                };
                self.sidebar_scroll_y = next;
                operation::scroll_to(
                    super::LEFT_TABS_SCROLL,
                    operation::AbsoluteOffset { x: 0.0, y: next },
                )
            }
        }
    }

    fn reload_config(&mut self) {
        let loaded = config::load(&self.paths);
        if let Some(error) = loaded.error {
            self.report(Err(error));
        } else if self.written_config.as_ref() == Some(&loaded.config) {
            // Our own save coming back through the watcher; the
            // in-memory settings may already be ahead of it.
        } else {
            self.config = loaded.config;
            self.apply_appearance();
        }
        if self.settings_open {
            self.custom_themes = config::list_custom_themes(&self.paths);
        }
    }
}

fn print_html(content: &str) -> String {
    let escaped = content
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<!doctype html><meta charset=utf-8><title>RusTXT print</title><style>body{{font:12pt monospace}}pre{{white-space:pre-wrap;overflow-wrap:anywhere;unicode-bidi:plaintext}}@page{{margin:20mm}}</style><pre>{escaped}</pre><script>onload=()=>print()</script>")
}

/// Write the print page under a fresh random name, private to the user
/// (`atomic_save_private` writes a `0o600` temporary file before persisting),
/// after clearing out pages older than `PRINT_MAX_AGE`.
fn write_print_file(cache_dir: &Path, html: &str) -> Result<PathBuf, String> {
    use std::hash::{BuildHasher, Hasher};
    files::create_private_dir(cache_dir)?;
    prune_print_files(cache_dir, PRINT_MAX_AGE);
    let nonce = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let path = cache_dir.join(format!("print-{}-{nonce:016x}.html", std::process::id()));
    files::atomic_save_private(&path, html.as_bytes())?;
    Ok(path)
}

fn prune_print_files(dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("print-") && name.ends_with(".html")) {
            continue;
        }
        let expired = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > max_age);
        if expired {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
pub(in crate::app) mod tests {
    use super::*;

    #[test]
    fn print_files_are_private_random_and_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let first = write_print_file(&cache, &print_html("<a&b>")).unwrap();
        let second = write_print_file(&cache, "x").unwrap();
        assert_ne!(first, second);
        assert!(first.starts_with(&cache));
        assert!(std::fs::read_to_string(&first)
            .unwrap()
            .contains("&lt;a&amp;b&gt;"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&cache).unwrap().permissions().mode();
            assert_eq!(dir_mode & 0o777, 0o700, "dir mode {dir_mode:o}");
            let mode = std::fs::metadata(&first).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
        }
        let stale = std::time::SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(&first)
            .unwrap()
            .set_modified(stale)
            .unwrap();
        std::fs::write(cache.join("other.html"), "keep").unwrap();
        let third = write_print_file(&cache, "y").unwrap();
        assert!(!first.exists(), "hour-old print page should be pruned");
        assert!(second.exists() && third.exists());
        assert!(cache.join("other.html").exists());
    }

    pub(in crate::app) fn test_app(root: &Path) -> App {
        let paths = config::Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            omarchy_theme_dir: root.join("omarchy"),
        };
        let instance = crate::instance::Instance::acquire(&paths.data_dir, &[])
            .unwrap()
            .unwrap();
        App::new(paths, Vec::new(), instance).unwrap()
    }

    #[test]
    fn reopening_a_file_already_open_focuses_it_instead_of_duplicating() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.doc_mut().replace(0..0, "keep tab");
        let file_path = dir.path().join("note.txt");
        std::fs::write(&file_path, "saved on disk").unwrap();

        // Open the file, close it cleanly, then re-open it via open_path (new id).
        app.open_path(file_path.clone());
        let closed_id = app.doc().state.id.clone();
        let _ = app.update(Message::Close(app.active));
        assert!(app.closed.iter().any(|c| c.id == closed_id));

        app.open_path(file_path.clone());
        let open_id = app.doc().state.id.clone();
        let count_before = app.docs.len();
        let _ = app.update(Message::Select(0));

        let _ = app.update(Message::Reopen(closed_id.clone()));
        assert_eq!(
            app.docs.len(),
            count_before,
            "clean reopen must not duplicate"
        );
        assert_eq!(app.doc().state.id, open_id, "existing tab is focused");
        assert!(!app.closed.iter().any(|c| c.id == closed_id));
        assert!(app.error.is_none());

        // Now close a dirty draft of the same file, reopen the file via open_path,
        // and verify reopening the closed dirty draft refuses without losing it.
        app.doc_mut().replace(0..0, "unsaved ");
        assert!(app.doc().state.dirty);
        let dirty_id = app.doc().state.id.clone();
        let _ = app.update(Message::Close(app.active));
        assert!(app.closed.iter().any(|c| c.id == dirty_id));

        app.open_path(file_path);
        let count_before_dirty = app.docs.len();
        let _ = app.update(Message::Select(0));

        let _ = app.update(Message::Reopen(dirty_id.clone()));
        assert_eq!(app.docs.len(), count_before_dirty);
        assert!(
            app.closed.iter().any(|c| c.id == dirty_id),
            "dirty draft stays recoverable"
        );
        assert!(app.error.take().is_some());
    }

    #[test]
    fn confirm_discard_keeps_active_tab_aligned_when_discarding_earlier_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _ = app.update(Message::New);
        let _ = app.update(Message::New);
        assert_eq!(app.docs.len(), 3);
        let active_id = app.docs[2].state.id.clone();
        let first_id = app.docs[0].state.id.clone();
        assert_eq!(app.active, 2);

        let _ = app.update(Message::ConfirmDiscard(first_id));
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert_eq!(app.doc().state.id, active_id);
    }

    #[test]
    fn tab_cycling_follows_visual_order_for_top_and_left_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _ = app.update(Message::New);
        let _ = app.update(Message::New);
        assert_eq!(app.docs.len(), 3);
        assert_eq!(app.config.window.tab_position, config::TabPosition::Left);

        let _ = app.update(Message::TabPosition("top".into()));
        assert_eq!(app.config.window.tab_position, config::TabPosition::Top);
        let _ = app.update(Message::Select(0));
        assert_eq!(app.active, 0);
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 1);
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 2);
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 0);
        let _ = app.update(Message::NextTab(true));
        assert_eq!(app.active, 2);

        let _ = app.update(Message::TabPosition("left".into()));
        assert_eq!(app.config.window.tab_position, config::TabPosition::Left);
        let _ = app.update(Message::Select(2));
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 1);
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 0);
        let _ = app.update(Message::NextTab(false));
        assert_eq!(app.active, 2);
        let _ = app.update(Message::NextTab(true));
        assert_eq!(app.active, 0);
    }

    #[test]
    fn sidebar_resize_clamps_persists_and_resets() {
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
            assert_eq!(app.sidebar_width, crate::app::DEFAULT_SIDEBAR_WIDTH);

            // Resize events without an active drag are ignored.
            let _ = app.update(Message::SidebarResize(310.0));
            assert_eq!(app.sidebar_width, crate::app::DEFAULT_SIDEBAR_WIDTH);

            let _ = app.update(Message::SidebarResizeStart);
            let _ = app.update(Message::SidebarResize(100.0));
            assert_eq!(app.sidebar_width, crate::app::MIN_SIDEBAR_WIDTH);

            let _ = app.update(Message::SidebarResize(900.0));
            assert_eq!(
                app.sidebar_width,
                crate::app::clamped_sidebar_width(900.0, app.window_size.width)
            );
            let _ = app.update(Message::Window(window::Event::Resized(iced::Size::new(
                1000.0, 700.0,
            ))));
            let _ = app.update(Message::SidebarResize(900.0));
            assert_eq!(app.sidebar_width, crate::app::MAX_SIDEBAR_WIDTH);

            let _ = app.update(Message::SidebarResize(310.0));
            assert_eq!(app.sidebar_width, 310.0);
            let _ = app.update(Message::SidebarResizeEnd);
            assert!(!app.sidebar_dragging);

            assert!(
                crate::app::view::sidebar_max_chars(310.0)
                    > crate::app::view::sidebar_max_chars(crate::app::DEFAULT_SIDEBAR_WIDTH)
            );

            app.flush_deferred(true).unwrap();
        }

        // A fresh session restores the saved sidebar width.
        let instance = crate::instance::Instance::acquire(&paths.data_dir, &[])
            .unwrap()
            .unwrap();
        let mut restored = App::new(paths, Vec::new(), instance).unwrap();
        assert_eq!(restored.sidebar_width, 310.0);

        let _ = restored.update(Message::SidebarResizeReset);
        assert_eq!(restored.sidebar_width, crate::app::DEFAULT_SIDEBAR_WIDTH);
    }

    #[test]
    fn suggested_save_name_truncates_by_word_and_sanitizes() {
        // Saved files preserve their filename including extension.
        let saved = DocumentState {
            file_path: Some("/tmp/notes.md".into()),
            title: "notes.md".into(),
            content: "Different first line".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(suggested_save_name(&saved), "notes.md");

        // Empty untitled note falls back to Untitled N.
        let empty = DocumentState::untitled(std::iter::empty(), LineEnding::Lf);
        assert_eq!(suggested_save_name(&empty), "Untitled 1");

        // Short first line stays intact.
        let short = DocumentState {
            content: "Shopping list".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(suggested_save_name(&short), "Shopping list");

        // Long first line strips illegal chars, truncates cleanly by word, and has no ellipsis.
        let long = DocumentState {
            content: "MYMP \u{2013} Especially for You : OPM, 2000s, slow".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        let suggested = suggested_save_name(&long);
        assert_eq!(suggested, "MYMP \u{2013} Especially for You OPM");
        assert!(!suggested.contains("..."));
        assert!(!suggested.contains('\u{2026}'));
        assert!(suggested.chars().count() <= SAVE_NAME_MAX_CHARS);

        // Single overlong word truncates at max length without ellipsis.
        let single_long = DocumentState {
            content: "a".repeat(50),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(
            suggested_save_name(&single_long),
            "a".repeat(SAVE_NAME_MAX_CHARS)
        );

        // Illegal-only / leading-dot-only / reserved names fall back safely.
        let illegal_only = DocumentState {
            content: ":*?\"<>|/. ".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(suggested_save_name(&illegal_only), "Untitled 1");

        let leading_dot = DocumentState {
            content: "...secret plan".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(suggested_save_name(&leading_dot), "secret plan");

        let reserved = DocumentState {
            content: "CON".into(),
            ..DocumentState::untitled(std::iter::empty(), LineEnding::Lf)
        };
        assert_eq!(suggested_save_name(&reserved), "Untitled 1");
    }

    #[test]
    fn opening_a_file_replaces_lone_blank_untitled_tab_without_recently_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        assert_eq!(app.docs.len(), 1);
        assert!(app.is_lone_blank_untitled());

        let file_path = dir.path().join("opened.txt");
        std::fs::write(&file_path, "hello world").unwrap();
        let _ = app.update(Message::OpenExternal(vec![file_path.clone()]));

        assert_eq!(app.docs.len(), 1);
        assert_eq!(app.active, 0);
        assert_eq!(
            app.doc().state.file_path.as_deref(),
            Some(file_path.to_string_lossy().as_ref())
        );
        assert_eq!(app.doc().state.content, "hello world");
        assert!(app.closed.is_empty());
    }

    #[test]
    fn opening_a_file_keeps_dirty_lone_untitled_and_multi_tab_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.doc_mut().replace(0..0, "unsaved note");

        let first = dir.path().join("first.txt");
        std::fs::write(&first, "one").unwrap();
        let _ = app.update(Message::OpenExternal(vec![first]));

        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert_eq!(app.docs[0].state.content, "unsaved note");

        let mut multi = test_app(&dir.path().join("multi"));
        let _ = multi.update(Message::New);
        assert_eq!(multi.docs.len(), 2);
        let second = dir.path().join("second.txt");
        std::fs::write(&second, "two").unwrap();
        let _ = multi.update(Message::OpenExternal(vec![second]));
        assert_eq!(multi.docs.len(), 3);
        assert_eq!(multi.active, 2);
    }

    #[test]
    fn failed_open_keeps_lone_blank_untitled_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let missing = dir.path().join("missing.txt");
        let _ = app.update(Message::OpenExternal(vec![missing]));

        assert_eq!(app.docs.len(), 1);
        assert!(app.is_lone_blank_untitled());
        assert!(app.error.is_some());
    }

    #[test]
    fn reorder_tab_updates_order_keeps_active_aligned_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let _ = app.update(Message::New);
        let _ = app.update(Message::New);
        let _ = app.update(Message::New);
        assert_eq!(app.docs.len(), 4);

        let ids: Vec<String> = app.docs.iter().map(|d| d.state.id.clone()).collect();
        let _ = app.update(Message::Select(1));
        assert_eq!(app.active, 1);

        // Move active tab forward (1 -> 3).
        let _ = app.update(Message::ReorderTab(1, 3));
        assert_eq!(
            app.docs
                .iter()
                .map(|d| d.state.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                ids[0].as_str(),
                ids[2].as_str(),
                ids[3].as_str(),
                ids[1].as_str()
            ]
        );
        assert_eq!(app.active, 3);
        assert_eq!(app.doc().state.id, ids[1]);

        // Move an earlier tab forward across active (0 -> 3): active shifts left to 2.
        let _ = app.update(Message::ReorderTab(0, 3));
        assert_eq!(
            app.docs
                .iter()
                .map(|d| d.state.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                ids[2].as_str(),
                ids[3].as_str(),
                ids[1].as_str(),
                ids[0].as_str()
            ]
        );
        assert_eq!(app.active, 2);
        assert_eq!(app.doc().state.id, ids[1]);

        // Move a later tab backward across active (3 -> 1): active shifts right to 3.
        let _ = app.update(Message::ReorderTab(3, 1));
        assert_eq!(
            app.docs
                .iter()
                .map(|d| d.state.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                ids[2].as_str(),
                ids[0].as_str(),
                ids[3].as_str(),
                ids[1].as_str()
            ]
        );
        assert_eq!(app.active, 3);
        assert_eq!(app.doc().state.id, ids[1]);

        // No-op and out-of-bounds reorders leave state untouched.
        let _ = app.update(Message::ReorderTab(2, 2));
        let _ = app.update(Message::ReorderTab(0, 99));
        let _ = app.update(Message::ReorderTab(99, 0));
        assert_eq!(
            app.docs
                .iter()
                .map(|d| d.state.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                ids[2].as_str(),
                ids[0].as_str(),
                ids[3].as_str(),
                ids[1].as_str()
            ]
        );
        assert_eq!(app.active, 3);

        // Verify SQLite persistence across restore_session.
        let session = app.storage.restore_session().unwrap();
        assert_eq!(
            session
                .documents
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                ids[2].as_str(),
                ids[0].as_str(),
                ids[3].as_str(),
                ids[1].as_str()
            ]
        );
        assert_eq!(session.active_id.as_deref(), Some(ids[1].as_str()));
    }

    #[test]
    fn dismiss_during_tab_drag_cancels_drag_without_closing_find_bar() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.find_open = true;
        let _ = app.update(Message::TabDragActive(true));
        assert!(app.tab_dragging);

        let _ = app.update(Message::Dismiss);
        assert!(!app.tab_dragging);
        assert!(app.find_open, "first Escape only cancels the tab drag");

        let _ = app.update(Message::Dismiss);
        assert!(!app.find_open, "second Escape closes the find bar");
    }

    #[test]
    fn top_tabs_layout_detects_overflow_and_scroll_bounds() {
        let (overflows, _, max_scroll) = top_tabs_layout(3, 780.0, false);
        assert!(!overflows);
        assert_eq!(max_scroll, 0.0);

        let (overflows, viewport_w, max_scroll) = top_tabs_layout(6, 780.0, false);
        assert!(overflows);
        assert!(viewport_w > 500.0);
        assert!(max_scroll > 500.0);

        let (_, with_menu_btn, _) = top_tabs_layout(6, 780.0, true);
        assert!(with_menu_btn < viewport_w);
    }

    #[test]
    fn editor_click_and_typing_reveal_scrolled_away_active_tab_but_scroll_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        for _ in 0..7 {
            let _ = app.update(Message::New);
        }
        let _ = app.update(Message::TabPosition("top".into()));
        let _ = app.update(Message::Select(0));
        let _ = app.update(Message::TopTabsScroll(500.0));
        assert_eq!(app.top_tabs_scroll_x, 500.0);

        let _ = app.update(Message::Action(text_editor::Action::Scroll { lines: 3 }));
        assert_eq!(app.top_tabs_scroll_x, 500.0);

        let _ = app.update(Message::Action(text_editor::Action::Click(
            iced::Point::new(10.0, 10.0),
        )));
        assert_eq!(app.top_tabs_scroll_x, 0.0);

        for _ in 0..12 {
            let _ = app.update(Message::New);
        }
        let _ = app.update(Message::TabPosition("left".into()));
        let _ = app.update(Message::Select(0));
        let _ = app.update(Message::SidebarScroll(0.0));
        assert_eq!(app.sidebar_scroll_y, 0.0);

        let _ = app.update(Message::Action(text_editor::Action::Edit(
            text_editor::Edit::Insert('a'),
        )));
        assert!(app.sidebar_scroll_y > 0.0);
    }
}
