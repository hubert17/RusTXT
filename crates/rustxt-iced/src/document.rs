//! Editor state and compact undo records, independent of the window widgets.
use iced::widget::text_editor::{Action, Content, Cursor, Edit, Motion, Position, ScrollMetrics};
use rustxt_core::{files, storage::DocumentState};
use serde::{Deserialize, Serialize};
use std::{ops::Range, sync::Arc};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Change {
    start: usize,
    removed: String,
    inserted: String,
    #[serde(with = "saved_cursor")]
    before: Cursor,
    #[serde(with = "saved_cursor")]
    after: Cursor,
}

mod saved_cursor {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        cursor: &Cursor,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        (
            [cursor.position.line, cursor.position.column],
            cursor.selection.map(|p| [p.line, p.column]),
        )
            .serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Cursor, D::Error> {
        let (position, selection) = <([usize; 2], Option<[usize; 2]>)>::deserialize(deserializer)?;
        Ok(Cursor {
            position: Position {
                line: position[0],
                column: position[1],
            },
            selection: selection.map(|p| Position {
                line: p[0],
                column: p[1],
            }),
        })
    }
}

#[derive(Serialize)]
struct HistoryRef<'a> {
    fingerprint: &'a str,
    clean_fingerprint: &'a str,
    undo: &'a [Change],
    redo: &'a [Change],
    scroll: Option<Scroll>,
}

#[derive(Deserialize)]
struct History {
    fingerprint: String,
    clean_fingerprint: String,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// Older builds stored the viewport here; it now lives under `iced-scroll:<id>`.
    #[serde(default)]
    scroll: Option<Scroll>,
}

/// Viewport as cosmic-text reports it: first visible line plus pixel offsets.
type Scroll = (usize, f32, f32);

/// Edits touching more lines than this bypass COSMIC's per-line editing.
const BULK_LINES: usize = 500;

fn history_key(id: &str) -> String {
    format!("iced-history:{id}")
}

fn scroll_key(id: &str) -> String {
    format!("iced-scroll:{id}")
}

fn encode_scroll((line, vertical, horizontal): Scroll) -> String {
    format!("{line} {vertical} {horizontal}")
}

fn decode_scroll(value: &str) -> Option<Scroll> {
    let mut parts = value.split_whitespace();
    let line = parts.next()?.parse().ok()?;
    let vertical = parts.next()?.parse().ok()?;
    let horizontal = parts.next()?.parse().ok()?;
    Some((line, vertical, horizontal))
}

pub struct Document {
    pub state: DocumentState,
    content: Option<Content>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    clean_fingerprint: String,
    clean_len: Option<usize>,
    /// SHA-256 of `state.content`, computed lazily for persistence and matching clean lengths.
    fingerprint: String,
    fingerprint_stale: bool,
    char_count: usize,
    word_count: usize,
    /// The text changed since the last `persist`: a full snapshot is due.
    pub content_dirty: bool,
    /// Only the cursor or viewport changed: a cheap view-state update is due.
    pub view_dirty: bool,
    history_loaded: bool,
    /// Bumped whenever the undo/redo stacks or clean baseline change; the
    /// history blob is rewritten only when it differs from `persisted_generation`.
    history_generation: u64,
    persisted_generation: u64,
    persisted_scroll: Option<Scroll>,
    restore_scroll: Option<Scroll>,
}

impl Document {
    pub fn content(&self) -> &Content {
        self.content
            .as_ref()
            .expect("document content must be loaded")
    }

    fn content_mut(&mut self) -> &mut Content {
        self.content
            .as_mut()
            .expect("document content must be loaded")
    }

    fn ensure_fingerprint(&mut self) {
        if self.fingerprint_stale || self.fingerprint.is_empty() {
            self.fingerprint = files::content_fingerprint(self.state.content.as_bytes());
            self.fingerprint_stale = false;
        }
    }

    /// Write the full recovery snapshot, plus the undo history when it changed.
    pub fn persist(&mut self, storage: &rustxt_core::storage::Storage) -> Result<(), String> {
        if self.content.is_none() && !self.content_dirty && !self.view_dirty {
            return Ok(());
        }
        if self.content.is_some() {
            self.capture_cursor();
        }
        if self.history_generation != self.persisted_generation {
            self.ensure_fingerprint();
            let history = HistoryRef {
                fingerprint: &self.fingerprint,
                clean_fingerprint: &self.clean_fingerprint,
                undo: &self.undo,
                redo: &self.redo,
                scroll: None,
            };
            storage.save_snapshot_with_state(
                &self.state,
                &history_key(&self.state.id),
                &serde_json::to_string(&history).map_err(|e| e.to_string())?,
            )?;
            self.persisted_generation = self.history_generation;
        } else {
            storage.save_snapshot(&self.state)?;
        }
        self.content_dirty = false;
        if self.content.is_some() {
            self.persist_view(storage)
        } else {
            self.view_dirty = false;
            Ok(())
        }
    }

    /// Store only the cursor and viewport; the text on record is unchanged.
    pub fn persist_view(&mut self, storage: &rustxt_core::storage::Storage) -> Result<(), String> {
        if self.content.is_none() {
            self.view_dirty = false;
            return Ok(());
        }
        self.capture_cursor();
        storage.save_view_state(
            &self.state.id,
            self.state.cursor_offset,
            self.state.scroll_top,
        )?;
        let scroll = self.scroll();
        if self.persisted_scroll != Some(scroll) {
            storage.set_state(&scroll_key(&self.state.id), &encode_scroll(scroll))?;
            self.persisted_scroll = Some(scroll);
        }
        self.view_dirty = false;
        Ok(())
    }

    fn scroll(&self) -> Scroll {
        self.restore_scroll.unwrap_or_else(|| {
            self.content
                .as_ref()
                .map_or((0, self.state.scroll_top.max(0.0) as f32, 0.0), |c| {
                    c.scroll_position()
                })
        })
    }

    pub fn restore_history(
        &mut self,
        storage: &rustxt_core::storage::Storage,
    ) -> Result<(), String> {
        self.history_loaded = true;
        self.ensure_fingerprint();
        if let Some(saved) = storage.get_state(&history_key(&self.state.id))? {
            if let Ok(history) = serde_json::from_str::<History>(&saved) {
                if history.fingerprint == self.fingerprint {
                    self.undo = history.undo;
                    self.redo = history.redo;
                    self.clean_fingerprint = history.clean_fingerprint;
                    if self.state.dirty {
                        self.clean_len = None;
                    }
                    self.history_generation += 1;
                    self.persisted_generation = self.history_generation;
                    if let Some(scroll) = history.scroll {
                        self.restore_scroll = Some(scroll);
                    }
                }
            }
        }
        if let Some(scroll) = storage
            .get_state(&scroll_key(&self.state.id))?
            .as_deref()
            .and_then(decode_scroll)
        {
            self.restore_scroll = Some(scroll);
            self.persisted_scroll = Some(scroll);
        }
        Ok(())
    }

    pub fn new(state: DocumentState) -> Self {
        let mut content = Content::with_text(&state.content);
        content.move_to(Cursor {
            position: char_position(&state.content, state.cursor_offset.max(0) as usize),
            selection: None,
        });
        let fingerprint = files::content_fingerprint(state.content.as_bytes());
        let (clean_fingerprint, clean_len) = if state.dirty {
            (String::new(), None)
        } else {
            (fingerprint.clone(), Some(state.content.len()))
        };
        let restore_scroll = Some((0, state.scroll_top.max(0.0) as f32, 0.0));
        let char_count = state.content.chars().count();
        let word_count = count_words(&state.content);
        Self {
            char_count,
            word_count,
            state,
            content: Some(content),
            undo: Vec::new(),
            redo: Vec::new(),
            clean_fingerprint,
            clean_len,
            fingerprint,
            fingerprint_stale: false,
            content_dirty: false,
            view_dirty: false,
            history_loaded: true,
            history_generation: 1,
            persisted_generation: 0,
            persisted_scroll: None,
            restore_scroll,
        }
    }

    /// Defer building the cosmic-text buffer, SHA-256 fingerprint, and undo
    /// history until this tab becomes active.
    pub fn new_lazy(state: DocumentState) -> Self {
        let clean_len = (!state.dirty).then_some(state.content.len());
        let restore_scroll = Some((0, state.scroll_top.max(0.0) as f32, 0.0));
        Self {
            state,
            content: None,
            undo: Vec::new(),
            redo: Vec::new(),
            clean_fingerprint: String::new(),
            clean_len,
            fingerprint: String::new(),
            fingerprint_stale: true,
            char_count: 0,
            word_count: 0,
            content_dirty: false,
            view_dirty: false,
            history_loaded: false,
            history_generation: 1,
            persisted_generation: 1,
            persisted_scroll: None,
            restore_scroll,
        }
    }

    pub fn ensure_loaded(&mut self, storage: &rustxt_core::storage::Storage) -> Result<(), String> {
        if self.content.is_some() {
            return Ok(());
        }
        let mut content = Content::with_text(&self.state.content);
        content.move_to(Cursor {
            position: char_position(
                &self.state.content,
                self.state.cursor_offset.max(0) as usize,
            ),
            selection: None,
        });
        self.char_count = self.state.content.chars().count();
        self.word_count = count_words(&self.state.content);
        self.ensure_fingerprint();
        if !self.state.dirty && self.clean_fingerprint.is_empty() {
            self.clean_fingerprint = self.fingerprint.clone();
            self.clean_len = Some(self.state.content.len());
        }
        self.content = Some(content);
        if !self.history_loaded {
            self.restore_history(storage)?;
        }
        Ok(())
    }

    /// Whether a viewport restore is still waiting for the first layout.
    pub fn viewport_pending(&self) -> bool {
        self.content.is_some() && self.restore_scroll.is_some()
    }

    pub fn restore_viewport(&mut self, word_wrap: bool) {
        if self.content.is_none() {
            return;
        }
        if let Some((line, vertical, horizontal)) = self.restore_scroll.take() {
            let horizontal = if word_wrap { 0.0 } else { horizontal };
            self.content_mut()
                .set_scroll_position(line, vertical, horizontal);
        }
    }

    pub fn scroll_metrics(&self) -> ScrollMetrics {
        self.content().scroll_metrics()
    }

    pub fn selection_top_y(&self) -> Option<f32> {
        self.content().selection_top_y()
    }

    pub fn scroll_to_vertical_fraction(&mut self, fraction: f32) {
        self.restore_scroll = None;
        self.view_dirty = true;
        self.content_mut().scroll_to_vertical_fraction(fraction);
    }

    pub fn scroll_to_horizontal_fraction(&mut self, fraction: f32) {
        self.restore_scroll = None;
        self.view_dirty = true;
        self.content_mut().scroll_to_horizontal_fraction(fraction);
    }

    pub fn scroll_horizontal_by(&mut self, delta_px: f32) {
        self.restore_scroll = None;
        self.view_dirty = true;
        self.content_mut().scroll_horizontal_by(delta_px);
    }

    pub fn reset_horizontal_scroll(&mut self) {
        if let Some((_, _, horizontal)) = &mut self.restore_scroll {
            *horizontal = 0.0;
        }
        if let Some(content) = self.content.as_mut() {
            content.reset_horizontal_scroll();
            self.view_dirty = true;
        }
    }

    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub fn word_count(&self) -> usize {
        self.word_count
    }

    pub fn toggle_line_ending(&mut self) {
        self.state.line_ending = match self.state.line_ending {
            rustxt_core::storage::LineEnding::Lf => rustxt_core::storage::LineEnding::Crlf,
            rustxt_core::storage::LineEnding::Crlf => rustxt_core::storage::LineEnding::Lf,
        };
        self.state.dirty = true;
        self.clean_len = None;
        self.clean_fingerprint.clear();
        self.content_dirty = true;
        self.view_dirty = true;
    }

    pub fn action(&mut self, action: Action) {
        if let Action::Scroll { lines } = action {
            let (line, vertical, _) = self.content().scroll_position();
            if lines == 0 || (lines < 0 && line == 0 && vertical <= 0.0) {
                return;
            }
        }
        self.restore_scroll = None;
        self.view_dirty = true;
        let action = normalize_action(action);
        if let Some((range, insert)) = self.bulk_edit(&action) {
            self.apply_bulk(range, &insert, None);
            return;
        }
        let edits = action.is_edit();
        let before = self.content().cursor();
        let fast_edit = if edits {
            self.fast_edit_spec(&action)
        } else {
            FastEdit::Fallback
        };
        self.content_mut().perform(action);
        if edits {
            match fast_edit {
                FastEdit::Known { range, text } => {
                    let inserted = text.as_str();
                    if &self.state.content[range.clone()] != inserted {
                        self.update_counts_for_edit(range.clone(), inserted);
                        let removed = self.state.content[range.clone()].to_owned();
                        self.state.content.replace_range(range.clone(), inserted);
                        let after = self.content().cursor();
                        self.record(Change {
                            start: range.start,
                            removed,
                            inserted: inserted.to_owned(),
                            before,
                            after,
                        });
                        self.mark_edited();
                    }
                }
                FastEdit::Noop => {}
                FastEdit::Fallback => {
                    let next = self.content().text();
                    if next != self.state.content {
                        self.record(change(
                            &self.state.content,
                            &next,
                            before,
                            self.content().cursor(),
                        ));
                        self.char_count = next.chars().count();
                        self.word_count = count_words(&next);
                        self.state.content = next;
                        self.mark_edited();
                    }
                }
            }
        }
    }

    /// Extract `(range, inserted)` for common O(1) edits before `perform`
    /// without borrowing `action` across `perform`.
    fn fast_edit_spec(&self, action: &Action) -> FastEdit {
        match action {
            Action::Edit(Edit::Insert(c)) if !c.is_control() || *c == '\t' || *c == '\n' => {
                let mut buf = [0u8; 4];
                let len = c.encode_utf8(&mut buf).len();
                FastEdit::Known {
                    range: self.selected_range(),
                    text: FastText::Char(buf, len),
                }
            }
            Action::Edit(Edit::Enter) => FastEdit::Known {
                range: self.selected_range(),
                text: FastText::Newline,
            },
            Action::Edit(Edit::Paste(text)) => FastEdit::Known {
                range: self.selected_range(),
                text: FastText::Arc(Arc::clone(text)),
            },
            Action::Edit(Edit::Backspace) => {
                let range = self.selected_range();
                if !range.is_empty() {
                    return FastEdit::Known {
                        range,
                        text: FastText::Empty,
                    };
                }
                if range.start == 0 {
                    return FastEdit::Noop;
                }
                let bytes = self.state.content.as_bytes();
                let prev_ascii = bytes[range.start - 1] < 0x80;
                let next_ascii = range.start == bytes.len() || bytes[range.start] < 0x80;
                if prev_ascii && next_ascii {
                    FastEdit::Known {
                        range: range.start - 1..range.start,
                        text: FastText::Empty,
                    }
                } else {
                    FastEdit::Fallback
                }
            }
            Action::Edit(Edit::Delete) => {
                let range = self.selected_range();
                if !range.is_empty() {
                    return FastEdit::Known {
                        range,
                        text: FastText::Empty,
                    };
                }
                let bytes = self.state.content.as_bytes();
                if range.start >= bytes.len() {
                    return FastEdit::Noop;
                }
                let cur_ascii = bytes[range.start] < 0x80;
                let next_ascii = range.start + 1 >= bytes.len() || bytes[range.start + 1] < 0x80;
                if cur_ascii && next_ascii {
                    FastEdit::Known {
                        range: range.start..range.start + 1,
                        text: FastText::Empty,
                    }
                } else {
                    FastEdit::Fallback
                }
            }
            _ => FastEdit::Fallback,
        }
    }

    fn update_counts_for_edit(&mut self, range: Range<usize>, inserted: &str) {
        let removed = &self.state.content[range.clone()];
        let prev = self.state.content[..range.start].chars().next_back();
        let next = self.state.content[range.end..].chars().next();
        let added_words = count_word_starts(prev, inserted, next);
        let removed_words = count_word_starts(prev, removed, next);
        self.word_count = self.word_count + added_words - removed_words;
        self.char_count = self.char_count + inserted.chars().count() - removed.chars().count();
    }

    /// An edit that removes or inserts more than `BULK_LINES` lines. COSMIC
    /// removes and inserts lines one at a time, which is quadratic in the
    /// number of lines, so such edits are applied to the string instead and
    /// the buffer is rebuilt from it in linear time.
    fn bulk_edit(&self, action: &Action) -> Option<(Range<usize>, String)> {
        let insert = match action {
            Action::Edit(Edit::Paste(text)) => text.to_string(),
            Action::Edit(Edit::Delete) | Action::Edit(Edit::Backspace) => String::new(),
            _ => return None,
        };
        let range = self.selected_range();
        if range.is_empty() && insert.is_empty() {
            return None;
        }
        let lines =
            self.state.content[range.clone()].matches('\n').count() + insert.matches('\n').count();
        (lines > BULK_LINES).then_some((range, insert))
    }

    /// Replace `range` with `insert` by rebuilding the editor buffer, keep the
    /// viewport, and record the change. `cursor` overrides the caret, which
    /// otherwise lands after the inserted text.
    fn apply_bulk(&mut self, range: Range<usize>, insert: &str, cursor: Option<Cursor>) {
        if &self.state.content[range.clone()] == insert {
            return;
        }
        self.update_counts_for_edit(range.clone(), insert);
        let mut next = self.state.content.clone();
        next.replace_range(range.clone(), insert);
        let before = self.content().cursor();
        let scroll = self.scroll();
        let mut rebuilt = Content::with_text(&next);
        let cursor = cursor.unwrap_or(Cursor {
            position: byte_position(&next, range.start + insert.len()),
            selection: None,
        });
        rebuilt.move_to(cursor);
        let after = rebuilt.cursor();
        self.content = Some(rebuilt);
        let removed = self.state.content[range.clone()].to_owned();
        self.record(Change {
            start: range.start,
            removed,
            inserted: insert.to_owned(),
            before,
            after,
        });
        self.state.content = next;
        self.restore_scroll = Some(scroll);
        self.mark_edited();
        self.capture_cursor();
    }

    fn record(&mut self, change: Change) {
        self.redo.clear();
        self.history_generation += 1;
        if let Some(last) = self.undo.last_mut() {
            if coalesce(last, &change) {
                return;
            }
        }
        self.undo.push(change);
        // Bound history memory, retaining at least the latest operation.
        let mut bytes = 0;
        let keep = self
            .undo
            .iter()
            .rev()
            .take_while(|change| {
                bytes +=
                    change.inserted.len() + change.removed.len() + std::mem::size_of::<Change>();
                bytes <= 8 * 1024 * 1024
            })
            .count()
            .max(1);
        self.undo.drain(..self.undo.len().saturating_sub(keep));
    }

    fn mark_edited(&mut self) {
        self.fingerprint_stale = true;
        if self.clean_len == Some(self.state.content.len()) {
            self.ensure_fingerprint();
            self.state.dirty = self.fingerprint != self.clean_fingerprint;
        } else {
            self.state.dirty = true;
        }
        self.content_dirty = true;
        self.view_dirty = true;
    }

    pub fn capture_cursor(&mut self) {
        let Some(content) = self.content.as_ref() else {
            return;
        };
        let offset = byte_offset(&self.state.content, content.cursor().position);
        let chars = self.state.content[..offset].chars().count() as i64;
        if self.state.cursor_offset != chars {
            self.state.cursor_offset = chars;
            self.view_dirty = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, redo: bool) {
        let change = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        let Some(change) = change else { return };
        self.history_generation += 1;
        let (remove, insert, cursor) = if redo {
            (&change.removed, &change.inserted, change.after)
        } else {
            (&change.inserted, &change.removed, change.before)
        };
        // A stale/corrupt history must never overwrite unrelated text.
        if self
            .state
            .content
            .get(change.start..change.start.saturating_add(remove.len()))
            != Some(remove.as_str())
        {
            self.undo.clear();
            self.redo.clear();
            return;
        }
        let range = change.start..change.start + remove.len();
        self.update_counts_for_edit(range.clone(), insert);
        if remove.matches('\n').count() + insert.matches('\n').count() > BULK_LINES {
            // Rebuilding is linear; COSMIC's line-by-line edit is quadratic.
            let scroll = self.scroll();
            let mut next = self.state.content.clone();
            next.replace_range(range, insert);
            let mut rebuilt = Content::with_text(&next);
            rebuilt.move_to(cursor);
            self.content = Some(rebuilt);
            self.state.content = next;
            self.restore_scroll = Some(scroll);
        } else {
            // Apply the inverse edit in place so the laid-out buffer and viewport survive.
            self.restore_scroll = None;
            self.select(range.clone());
            self.content_mut()
                .perform(Action::Edit(Edit::Paste(Arc::new(insert.clone()))));
            self.content_mut().move_to(cursor);
            self.state.content.replace_range(range, insert);
        }
        if redo {
            self.undo.push(change);
        } else {
            self.redo.push(change);
        }
        self.mark_edited();
        self.capture_cursor();
    }

    pub fn replace(&mut self, range: Range<usize>, replacement: &str) {
        self.select(range);
        self.action(Action::Edit(Edit::Paste(Arc::new(replacement.to_owned()))));
    }

    pub fn select(&mut self, range: Range<usize>) {
        let cursor = Cursor {
            position: byte_position(&self.state.content, range.end),
            selection: (range.start != range.end)
                .then(|| byte_position(&self.state.content, range.start)),
        };
        self.content_mut()
            .perform(Action::Move(Motion::DocumentStart));
        self.content_mut().move_to(cursor);
        self.view_dirty = true;
    }

    pub fn selected_range(&self) -> Range<usize> {
        let cursor = self.content().cursor();
        let end = byte_offset(&self.state.content, cursor.position);
        let start = cursor
            .selection
            .map(|p| byte_offset(&self.state.content, p))
            .unwrap_or(end);
        start.min(end)..start.max(end)
    }

    pub fn mark_saved(&mut self, state: DocumentState) {
        self.state = state;
        self.fingerprint_stale = true;
        self.ensure_fingerprint();
        self.clean_fingerprint = self.fingerprint.clone();
        self.clean_len = Some(self.state.content.len());
        self.char_count = self.state.content.chars().count();
        self.word_count = count_words(&self.state.content);
        self.history_generation += 1;
        self.content_dirty = true;
        self.view_dirty = true;
    }
}

fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

fn count_word_starts(prev: Option<char>, mid: &str, next: Option<char>) -> usize {
    let mut in_word = prev.is_some_and(|c| !c.is_whitespace());
    let mut starts = 0usize;
    for c in mid.chars() {
        let word_char = !c.is_whitespace();
        if word_char && !in_word {
            starts += 1;
        }
        in_word = word_char;
    }
    if let Some(c) = next {
        if !c.is_whitespace() && !in_word {
            starts += 1;
        }
    }
    starts
}

enum FastEdit {
    Known { range: Range<usize>, text: FastText },
    Noop,
    Fallback,
}

enum FastText {
    Empty,
    Newline,
    Char([u8; 4], usize),
    Arc(Arc<String>),
}

impl FastText {
    fn as_str(&self) -> &str {
        match self {
            Self::Empty => "",
            Self::Newline => "\n",
            Self::Char(buf, len) => std::str::from_utf8(&buf[..*len]).expect("valid utf8"),
            Self::Arc(text) => text.as_str(),
        }
    }
}

/// cosmic-text breaks lines on a bare `\r`, but our offsets only count `\n`.
/// Convert incoming text so the two never disagree.
fn normalize_action(action: Action) -> Action {
    match action {
        Action::Edit(Edit::Paste(text)) if text.contains('\r') => {
            Action::Edit(Edit::Paste(Arc::new(normalize_line_breaks(&text))))
        }
        Action::Edit(Edit::Insert('\r')) => Action::Edit(Edit::Enter),
        other => other,
    }
}

pub fn normalize_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Merge `next` into `last` when both are single-character typing or deleting
/// at adjacent positions, so Ctrl+Z steps back a word at a time. A run breaks
/// where a non-blank character follows blank text: "hello " and "world" are
/// separate steps, and the blank stays attached to the word before it.
fn coalesce(last: &mut Change, next: &Change) -> bool {
    fn single(text: &str) -> Option<char> {
        let mut chars = text.chars();
        let first = chars.next()?;
        chars.next().is_none().then_some(first)
    }
    fn joins(left: char, right: char) -> bool {
        !(left.is_whitespace() && !right.is_whitespace())
    }
    if last.after != next.before {
        return false;
    }
    let typed = last.removed.is_empty() && next.removed.is_empty();
    let deleted = last.inserted.is_empty() && next.inserted.is_empty();
    if typed {
        let Some(added) = single(&next.inserted) else {
            return false;
        };
        let Some(edge) = last.inserted.chars().next_back() else {
            return false;
        };
        if last.start + last.inserted.len() != next.start || !joins(edge, added) {
            return false;
        }
        last.inserted.push(added);
    } else if deleted {
        let Some(gone) = single(&next.removed) else {
            return false;
        };
        if next.start + next.removed.len() == last.start {
            // Backspace: the deleted text grows towards the start.
            let Some(edge) = last.removed.chars().next() else {
                return false;
            };
            if !joins(gone, edge) {
                return false;
            }
            last.removed.insert(0, gone);
            last.start = next.start;
        } else if next.start == last.start {
            // Delete: the deleted text grows towards the end.
            let Some(edge) = last.removed.chars().next_back() else {
                return false;
            };
            if !joins(edge, gone) {
                return false;
            }
            last.removed.push(gone);
        } else {
            return false;
        }
    } else {
        return false;
    }
    last.after = next.after;
    true
}

fn change(old: &str, new: &str, before: Cursor, after: Cursor) -> Change {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    Change {
        start,
        removed: old[start..old.len() - suffix].into(),
        inserted: new[start..new.len() - suffix].into(),
        before,
        after,
    }
}

// Iced columns are UTF-8 byte offsets. The existing recovery format uses characters.
pub fn byte_position(text: &str, offset: usize) -> Position {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &text[..offset];
    Position {
        line: prefix.bytes().filter(|&b| b == b'\n').count(),
        column: prefix.rsplit('\n').next().unwrap_or("").len(),
    }
}

pub fn char_position(text: &str, chars: usize) -> Position {
    byte_position(
        text,
        text.char_indices()
            .nth(chars)
            .map(|(i, _)| i)
            .unwrap_or(text.len()),
    )
}

pub fn byte_offset(text: &str, position: Position) -> usize {
    let mut offset = 0;
    for (line, value) in text.split('\n').enumerate() {
        if line == position.line {
            let mut column = position.column.min(value.len());
            while !value.is_char_boundary(column) {
                column -= 1;
            }
            return offset + column;
        }
        offset += value.len() + 1;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustxt_core::storage::{LineEnding, Storage};
    fn doc(text: &str) -> Document {
        let mut state = DocumentState::untitled(std::iter::empty(), LineEnding::Lf);
        state.content = text.into();
        Document::new(state)
    }
    fn type_text(doc: &mut Document, text: &str) {
        for c in text.chars() {
            doc.action(Action::Edit(if c == '\n' {
                Edit::Enter
            } else {
                Edit::Insert(c)
            }));
        }
    }
    #[test]
    fn preserves_exact_text_and_unicode_cursor() {
        for value in ["", "hello", "hello\n", "\n\n", "مرحبا\nEnglish 👋\n"] {
            let mut doc = doc(value);
            assert_eq!(doc.content().text(), value);
            doc.select(value.len()..value.len());
            doc.capture_cursor();
            assert_eq!(doc.state.cursor_offset as usize, value.chars().count());
            let restored = Document::new(doc.state);
            assert_eq!(
                byte_offset(value, restored.content().cursor().position),
                value.len()
            );
        }
    }
    #[test]
    fn replacement_undo_redo_and_clean_baseline() {
        let mut doc = doc("مرحبا world\n");
        doc.replace(0.."مرحبا".len(), "أهلا");
        assert_eq!(doc.state.content, "أهلا world\n");
        assert!(doc.state.dirty);
        doc.undo(false);
        assert_eq!(doc.state.content, "مرحبا world\n");
        assert!(!doc.state.dirty);
        doc.undo(true);
        assert_eq!(doc.state.content, "أهلا world\n");
        doc.mark_saved(doc.state.clone());
        doc.undo(false);
        assert!(doc.state.dirty);
    }
    #[test]
    fn bulk_delete_and_undo_round_trip_through_a_rebuild() {
        let text: String = (0..2000).map(|i| format!("line {i}\n")).collect();
        let mut doc = doc(&text);
        doc.select(0..text.len());
        doc.action(Action::Edit(Edit::Delete));
        assert_eq!(doc.state.content, "");
        assert_eq!(doc.content().text(), "");
        doc.undo(false);
        assert_eq!(doc.state.content, text);
        assert_eq!(doc.content().text(), text);
        doc.undo(true);
        assert_eq!(doc.state.content, "");
        let pasted: String = (0..1000).map(|i| format!("p{i}\n")).collect();
        doc.action(Action::Edit(Edit::Paste(Arc::new(pasted.clone()))));
        assert_eq!(doc.state.content, pasted);
        assert_eq!(doc.content().text(), pasted);
        assert_eq!(
            byte_offset(&doc.state.content, doc.content().cursor().position),
            pasted.len()
        );
    }

    #[test]
    fn bulk_noop_paste_does_not_dirty_or_record_undo() {
        let text: String = (0..600).map(|i| format!("line {i}\n")).collect();
        let mut doc = doc(&text);
        doc.select(0..text.len());
        doc.action(Action::Edit(Edit::Paste(Arc::new(text.clone()))));
        assert!(!doc.state.dirty);
        assert!(!doc.can_undo());
        assert!(!doc.content_dirty);
    }

    #[test]
    fn typing_coalesces_into_word_steps() {
        let mut doc = doc("");
        type_text(&mut doc, "hello world");
        assert_eq!(doc.state.content, "hello world");
        assert_eq!(doc.char_count(), 11);
        let mut steps = 0;
        while doc.can_undo() {
            doc.undo(false);
            steps += 1;
        }
        assert_eq!(doc.state.content, "");
        assert!(steps <= 2, "undo took {steps} steps");
        doc.undo(true);
        assert_eq!(doc.state.content, "hello ");
        doc.undo(true);
        assert_eq!(doc.state.content, "hello world");
        assert_eq!(doc.content().text(), doc.state.content);
    }
    #[test]
    fn deleting_coalesces_and_a_selection_edit_starts_a_new_step() {
        let mut doc = doc("");
        type_text(&mut doc, "ab cd");
        for _ in 0..5 {
            doc.action(Action::Edit(Edit::Backspace));
        }
        assert_eq!(doc.state.content, "");
        let mut steps = 0;
        while doc.state.content != "ab cd" {
            assert!(doc.can_undo());
            doc.undo(false);
            steps += 1;
        }
        assert!(steps <= 2, "backspace undo took {steps} steps");
        doc.select(0..2);
        doc.action(Action::Edit(Edit::Insert('x')));
        assert_eq!(doc.state.content, "x cd");
        doc.undo(false);
        assert_eq!(doc.state.content, "ab cd");
        doc.select(0..0);
        for _ in 0..5 {
            doc.action(Action::Edit(Edit::Delete));
        }
        assert_eq!(doc.state.content, "");
        doc.undo(false);
        assert!(!doc.state.content.is_empty());
        assert!(doc.can_undo());
    }
    #[test]
    fn undo_redo_round_trip_keeps_content_cursor_and_layout_in_sync() {
        let mut doc = doc("one\ntwo\nthree\n");
        doc.select(4..4);
        type_text(&mut doc, "مرحبا ");
        let typed_cursor = doc.content().cursor();
        doc.replace(0..3, "ONE");
        assert_eq!(doc.state.content, "ONE\nمرحبا two\nthree\n");
        doc.undo(false);
        assert_eq!(doc.state.content, "one\nمرحبا two\nthree\n");
        assert_eq!(doc.content().text(), doc.state.content);
        doc.undo(false);
        assert_eq!(doc.state.content, "one\ntwo\nthree\n");
        assert_eq!(
            doc.content().cursor().position,
            Position { line: 1, column: 0 }
        );
        doc.undo(true);
        assert_eq!(doc.state.content, "one\nمرحبا two\nthree\n");
        assert_eq!(doc.content().cursor(), typed_cursor);
        doc.undo(true);
        assert_eq!(doc.state.content, "ONE\nمرحبا two\nthree\n");
        assert_eq!(doc.content().text(), doc.state.content);
        assert_eq!(
            doc.state.cursor_offset as usize,
            doc.state.content[..doc.selected_range().end]
                .chars()
                .count()
        );
    }
    #[test]
    fn pasted_carriage_returns_keep_offsets_aligned_with_the_editor() {
        let mut doc = doc("");
        doc.action(Action::Edit(Edit::Paste(Arc::new("a\rb\r\nc".into()))));
        assert_eq!(doc.state.content, "a\nb\nc");
        assert_eq!(doc.content().text(), doc.state.content);
        assert_eq!(doc.content().line_count(), 3);
        assert_eq!(
            byte_offset(&doc.state.content, doc.content().cursor().position),
            doc.state.content.len()
        );
        doc.action(Action::Edit(Edit::Insert('\r')));
        assert_eq!(doc.state.content, "a\nb\nc\n");
        assert_eq!(
            doc.content().cursor().position,
            Position { line: 3, column: 0 }
        );
        assert_eq!(doc.selected_range(), 6..6);
    }
    #[test]
    fn cursor_moves_only_mark_the_view_dirty() {
        let mut doc = doc("hello\nworld");
        assert!(!doc.content_dirty && !doc.view_dirty);
        doc.action(Action::Move(Motion::Right));
        assert!(doc.view_dirty && !doc.content_dirty);
        doc.view_dirty = false;
        doc.action(Action::Edit(Edit::Insert('x')));
        assert!(doc.content_dirty && doc.view_dirty);
    }
    #[test]
    fn view_flush_persists_cursor_and_scroll_without_rewriting_history() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(&dir.path().join("session.db")).unwrap();
        let mut doc = doc("");
        type_text(&mut doc, "first\nsecond");
        doc.persist(&storage).unwrap();
        let generation = doc.persisted_generation;
        doc.action(Action::Move(Motion::Left));
        doc.action(Action::Move(Motion::Left));
        doc.restore_scroll = Some((1, 2.5, 0.0));
        doc.persist_view(&storage).unwrap();
        assert!(!doc.view_dirty);
        assert_eq!(doc.persisted_generation, generation);
        let state = storage.restore_session().unwrap().documents.remove(0);
        assert_eq!(state.cursor_offset, 10);
        let mut restored = Document::new(state);
        restored.restore_history(&storage).unwrap();
        assert_eq!(restored.restore_scroll, Some((1, 2.5, 0.0)));
        assert!(restored.can_undo());
        // A second full persist with no history change writes only the snapshot.
        let blob = storage.get_state(&history_key(&doc.state.id)).unwrap();
        doc.action(Action::Move(Motion::Right));
        doc.persist(&storage).unwrap();
        assert_eq!(
            storage.get_state(&history_key(&doc.state.id)).unwrap(),
            blob
        );
    }

    #[test]
    fn incremental_word_and_char_counts_match_full_scan_across_edits() {
        let mut doc = doc("hello world");
        assert_eq!(doc.char_count(), 11);
        assert_eq!(doc.word_count(), 2);

        // Split "world" into "wo rld"
        doc.select(8..8);
        doc.action(Action::Edit(Edit::Insert(' ')));
        assert_eq!(doc.word_count(), count_words(&doc.state.content));
        assert_eq!(doc.char_count(), doc.state.content.chars().count());

        // Join back with Backspace
        doc.action(Action::Edit(Edit::Backspace));
        assert_eq!(doc.word_count(), count_words(&doc.state.content));
        assert_eq!(doc.char_count(), doc.state.content.chars().count());

        // Join "hello world" -> "helloworld" via Delete
        doc.select(5..5);
        doc.action(Action::Edit(Edit::Delete));
        assert_eq!(doc.state.content, "helloworld");
        assert_eq!(doc.word_count(), 1);
        assert_eq!(doc.char_count(), 10);

        // Unicode / Arabic paste and undo/redo
        doc.replace(5..5, " مرحبا ");
        assert_eq!(doc.word_count(), count_words(&doc.state.content));
        assert_eq!(doc.char_count(), doc.state.content.chars().count());
        doc.undo(false);
        assert_eq!(doc.word_count(), count_words(&doc.state.content));
        assert_eq!(doc.char_count(), doc.state.content.chars().count());
        doc.undo(true);
        assert_eq!(doc.word_count(), count_words(&doc.state.content));
        assert_eq!(doc.char_count(), doc.state.content.chars().count());
    }

    #[test]
    fn lazy_document_defers_buffer_and_restores_history_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(&dir.path().join("session.db")).unwrap();
        let mut eager = Document::new(DocumentState::untitled(std::iter::empty(), LineEnding::Lf));
        eager.replace(0..0, "alpha beta");
        eager.persist(&storage).unwrap();

        let state = storage.restore_session().unwrap().documents.remove(0);
        let mut lazy = Document::new_lazy(state);
        assert!(lazy.content.is_none());
        assert!(!lazy.content_dirty && !lazy.view_dirty);
        lazy.persist(&storage).unwrap();

        lazy.ensure_loaded(&storage).unwrap();
        assert!(lazy.content.is_some());
        assert_eq!(lazy.word_count(), 2);
        assert_eq!(lazy.char_count(), 10);
        assert!(lazy.can_undo());
        lazy.undo(false);
        assert_eq!(lazy.state.content, "");
    }

    #[test]
    fn toggle_line_ending_switches_between_lf_and_crlf_and_marks_dirty() {
        let mut doc = doc("line\n");
        assert_eq!(doc.state.line_ending, LineEnding::Lf);
        assert!(!doc.state.dirty);
        doc.toggle_line_ending();
        assert_eq!(doc.state.line_ending, LineEnding::Crlf);
        assert!(doc.state.dirty);
        assert!(doc.content_dirty);
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use iced_core::text::{editor::Editor as _, highlighter::PlainText, LineHeight, Wrapping};
    use rustxt_core::storage::{LineEnding, Storage};

    fn laid_out(text: &str) -> iced_graphics::text::Editor {
        let mut editor = iced_graphics::text::Editor::with_text(text);
        editor.update(
            iced::Size::new(800.0, 400.0),
            iced::Font::MONOSPACE,
            iced::Pixels(16.0),
            LineHeight::default(),
            Wrapping::WordOrGlyph,
            &mut PlainText,
        );
        editor
    }

    #[test]
    fn arabic_caret_selection_and_scroll_use_layout_coordinates() {
        let mut editor = laid_out("مرحبا بالعالم\nEnglish");
        let iced_core::text::editor::Selection::Caret(start) = editor.selection() else {
            panic!("Expected caret")
        };
        assert!(
            start.x > 700.0,
            "Arabic start must be on the right: {start:?}"
        );
        editor.move_to(Cursor {
            position: Position {
                line: 0,
                column: "مرحبا".len(),
            },
            selection: Some(Position { line: 0, column: 0 }),
        });
        let iced_core::text::editor::Selection::Range(regions) = editor.selection() else {
            panic!("Expected selection")
        };
        assert!(!regions.is_empty());
        assert!(
            regions.iter().all(|r| r.x > 650.0),
            "Arabic selection must overlap its text: {regions:?}"
        );
        editor.move_to(Cursor {
            position: Position { line: 1, column: 0 },
            selection: None,
        });
        assert!(
            editor.cursor().selection.is_none(),
            "Moving to a caret clears selection"
        );

        let mut editor = laid_out(&"line\n".repeat(1000));
        editor.set_scroll_position(50, 4.0, 0.0);
        assert_eq!(editor.scroll_position(), (50, 4.0, 0.0));
    }

    #[test]
    fn opening_large_document_only_lays_out_the_viewport() {
        let content = "English and Arabic: مرحبا بالعالم\n".repeat(16000);
        let editor = iced_graphics::text::Editor::with_text(&content);
        let laid_out = editor
            .buffer()
            .lines
            .iter()
            .filter(|line| line.layout_opt().is_some())
            .count();
        assert!(
            laid_out < 100,
            "Initial layout unexpectedly shaped {laid_out} lines"
        );
    }

    #[test]
    fn undo_survives_recovery_but_stale_history_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(&dir.path().join("session.db")).unwrap();
        let mut doc = Document::new(DocumentState::untitled(std::iter::empty(), LineEnding::Lf));
        doc.replace(0..0, "مرحبا\nhello");
        doc.persist(&storage).unwrap();
        let state = storage.restore_session().unwrap().documents.remove(0);
        let mut restored = Document::new(state.clone());
        restored.restore_history(&storage).unwrap();
        restored.undo(false);
        assert_eq!(restored.state.content, "");
        restored.undo(true);
        assert_eq!(restored.state.content, "مرحبا\nhello");
        let mut changed = Document::new(DocumentState {
            content: "external change".into(),
            ..state
        });
        changed.restore_history(&storage).unwrap();
        assert!(!changed.can_undo());
    }

    #[test]
    fn vertical_and_horizontal_scroll_metrics_and_reset() {
        let long_line = "x".repeat(400);
        let text = format!("{long_line}\n{}", "line\n".repeat(120));

        let mut doc = Document::new(DocumentState::untitled(std::iter::empty(), LineEnding::Lf));
        doc.replace(0..0, &text);
        let metrics = doc.scroll_metrics();
        assert!(metrics.total_lines >= 120.0);

        doc.scroll_to_vertical_fraction(0.5);
        assert!(doc.content().scroll_position().0 > 0);
        assert!(doc.view_dirty);
        doc.reset_horizontal_scroll();
        assert_eq!(doc.content().scroll_position().2, 0.0);
    }

    #[test]
    fn word_and_line_selections_report_full_bounds_and_edit_cleanly() {
        let mut editor = laid_out("with zero interest\nsecond line");
        editor.move_to(Cursor {
            position: Position { line: 0, column: 6 },
            selection: None,
        });
        editor.perform(Action::SelectWord);
        let word_cursor = editor.cursor();
        assert_eq!(
            word_cursor,
            Cursor {
                position: Position { line: 0, column: 9 },
                selection: Some(Position { line: 0, column: 5 }),
            }
        );

        editor.perform(Action::SelectLine);
        let line_cursor = editor.cursor();
        assert_eq!(line_cursor.selection, Some(Position { line: 0, column: 0 }));
        assert!(
            line_cursor.position.line == 1
                || line_cursor.position.column >= "with zero interest".len()
        );

        let mut doc = Document::new(DocumentState::untitled(std::iter::empty(), LineEnding::Lf));
        doc.replace(0..0, "with zero interest\nsecond line");
        doc.select(6..6);
        doc.action(Action::SelectWord);
        assert_eq!(doc.selected_range(), 5..9);
        doc.action(Action::Edit(Edit::Paste(Arc::new("full".into()))));
        assert_eq!(doc.state.content, "with full interest\nsecond line");
        assert_eq!(doc.content().text(), doc.state.content);
    }

    #[test]
    fn toggling_wrap_and_highlighting_across_scrolled_viewports_never_panics() {
        use iced_core::text::{editor::Editor as _, highlighter::PlainText, LineHeight, Wrapping};

        let mut text = String::new();
        for i in 0..8 {
            text.push_str(&format!("Paragraph {i}: {}\n", "word ".repeat(60)));
        }
        for i in 0..80 {
            text.push_str(&format!("Line {i}: short line\n"));
        }

        let mut editor = iced_graphics::text::Editor::with_text(&text);
        let mut hl = PlainText;
        let size = iced_core::Pixels(11.0 * 4.0 / 3.0);

        for fraction in [0.0_f32, 0.25, 0.9] {
            editor.update(
                iced_core::Size::new(360.0, 360.0),
                iced_core::Font::MONOSPACE,
                size,
                LineHeight::default(),
                Wrapping::WordOrGlyph,
                &mut hl,
            );
            if fraction > 0.0 {
                editor.scroll_to_vertical_fraction(fraction);
            }
            editor.highlight(iced_core::Font::MONOSPACE, &mut hl, |()| Default::default());

            // Toggle WordOrGlyph -> None with horizontal scrollbar reducing height by 14 px.
            editor.update(
                iced_core::Size::new(360.0, 346.0),
                iced_core::Font::MONOSPACE,
                size,
                LineHeight::default(),
                Wrapping::None,
                &mut hl,
            );
            editor.highlight(iced_core::Font::MONOSPACE, &mut hl, |()| Default::default());
            let _ = editor.scroll_metrics();
            let _ = editor.selection();
            editor.scroll_horizontal_by(48.0);

            // Toggle None -> WordOrGlyph and restore full height.
            editor.reset_horizontal_scroll();
            editor.update(
                iced_core::Size::new(360.0, 360.0),
                iced_core::Font::MONOSPACE,
                size,
                LineHeight::default(),
                Wrapping::WordOrGlyph,
                &mut hl,
            );
            editor.highlight(iced_core::Font::MONOSPACE, &mut hl, |()| Default::default());
            let _ = editor.scroll_metrics();
            let _ = editor.selection();
        }

        for h in 320..=380 {
            let height = h as f32;
            editor.update(
                iced_core::Size::new(360.0, height),
                iced_core::Font::MONOSPACE,
                size,
                LineHeight::default(),
                Wrapping::WordOrGlyph,
                &mut hl,
            );
            editor.highlight(iced_core::Font::MONOSPACE, &mut hl, |()| Default::default());

            editor.update(
                iced_core::Size::new(360.0, (height - 14.0).max(1.0)),
                iced_core::Font::MONOSPACE,
                size,
                LineHeight::default(),
                Wrapping::None,
                &mut hl,
            );
            editor.highlight(iced_core::Font::MONOSPACE, &mut hl, |()| Default::default());
        }
    }

    #[test]
    fn scrolling_up_at_top_keeps_scroll_clamped_at_zero() {
        use iced_core::text::editor::Editor as _;

        let mut editor = laid_out(&"line\n".repeat(80));
        assert_eq!(editor.scroll_position(), (0, 0.0, 0.0));

        let before = editor.downgrade();
        editor.perform(Action::Scroll { lines: -4 });
        assert_eq!(editor.scroll_position(), (0, 0.0, 0.0));
        assert!(
            before.upgrade().is_some(),
            "no-op upward scroll at top should skip Arc rebuild and damage"
        );

        editor.perform(Action::Scroll { lines: 6 });
        assert!(editor.scroll_position().0 > 0 || editor.scroll_position().1 > 0.0);

        editor.perform(Action::Scroll { lines: -40 });
        assert_eq!(editor.scroll_position(), (0, 0.0, 0.0));

        let mut doc = Document::new(DocumentState::untitled(std::iter::empty(), LineEnding::Lf));
        doc.replace(0..0, &"line\n".repeat(10));
        doc.restore_viewport(true);
        doc.view_dirty = false;
        doc.action(Action::Scroll { lines: -4 });
        assert!(!doc.view_dirty);
    }

    #[test]
    fn vertical_scrollbar_drag_scrolls_smoothly_subline_and_estimates_wrapped_lines() {
        use iced_core::text::{editor::Editor as _, highlighter::PlainText, LineHeight, Wrapping};

        let mut unwrapped = iced_graphics::text::Editor::with_text(&"short line\n".repeat(60));
        let mut hl = PlainText;
        let size = iced_core::Pixels(14.0);
        unwrapped.update(
            iced_core::Size::new(300.0, 300.0),
            iced_core::Font::MONOSPACE,
            size,
            LineHeight::default(),
            Wrapping::None,
            &mut hl,
        );
        let saw_subline = [0.01_f32, 0.02, 0.03].into_iter().any(|fraction| {
            unwrapped.scroll_to_vertical_fraction(fraction);
            unwrapped.scroll_position().1 > 0.0
        });
        assert!(
            saw_subline,
            "small scrollbar drag steps should produce smooth sub-line pixel offsets"
        );
        unwrapped.scroll_to_vertical_fraction(0.0);
        assert_eq!(unwrapped.scroll_position(), (0, 0.0, 0.0));

        let wrapped_text = (0..40)
            .map(|i| format!("Paragraph {i}: {}", "word ".repeat(80)))
            .collect::<Vec<_>>()
            .join("\n");
        let mut wrapped = iced_graphics::text::Editor::with_text(&wrapped_text);
        wrapped.update(
            iced_core::Size::new(300.0, 300.0),
            iced_core::Font::MONOSPACE,
            size,
            LineHeight::default(),
            Wrapping::WordOrGlyph,
            &mut hl,
        );
        let (_, total_lines, _, _, _, _) = wrapped.scroll_metrics();
        assert!(
            total_lines > 100.0,
            "expected O(1) wrapped-line estimate > 100, got {total_lines}"
        );

        let mut prev_scroll = 0.0_f32;
        for step in 1..=20 {
            let fraction = step as f32 / 20.0;
            wrapped.scroll_to_vertical_fraction(fraction);
            let (scroll_lines, _, _, _, _, _) = wrapped.scroll_metrics();
            assert!(
                scroll_lines + 0.5 >= prev_scroll,
                "scroll regressed at fraction {fraction}: {scroll_lines} < {prev_scroll}"
            );
            prev_scroll = prev_scroll.max(scroll_lines);
        }
        assert!(prev_scroll > 50.0);
    }

    #[test]
    fn non_finite_scroll_and_out_of_bounds_move_to_never_panic() {
        use iced_core::text::{
            editor::{Cursor, Editor as _, Position},
            highlighter::PlainText,
            LineHeight, Wrapping,
        };

        let text = "hello café\nمرحبا\nline 3\n".repeat(10);
        let mut editor = iced_graphics::text::Editor::with_text(&text);
        let mut hl = PlainText;
        editor.update(
            iced_core::Size::new(300.0, 200.0),
            iced_core::Font::MONOSPACE,
            iced_core::Pixels(14.0),
            LineHeight::default(),
            Wrapping::None,
            &mut hl,
        );

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            editor.scroll_to_vertical_fraction(bad);
            editor.scroll_to_horizontal_fraction(bad);
            editor.scroll_horizontal_by(bad);
            editor.set_scroll_position(999_999, bad, bad);
            let (line, vertical, horizontal) = editor.scroll_position();
            assert!(vertical.is_finite());
            assert!(horizontal.is_finite());
            assert!(line < editor.line_count());
        }

        // Out-of-bounds line/column and mid-multibyte UTF-8 offsets
        editor.move_to(Cursor {
            position: Position {
                line: 999_999,
                column: 999_999,
            },
            selection: Some(Position {
                line: 0,
                column: 10,
            }), // inside 'é' (bytes 9..11)
        });
        let cursor = editor.cursor();
        assert!(cursor.position.line < editor.line_count());
        if let Some(sel) = cursor.selection {
            let line = editor.line(sel.line).unwrap();
            assert!(line.text.is_char_boundary(sel.column));
        }

        // Also inside Arabic multibyte char on line 1 (byte 1 is mid-UTF-8)
        editor.move_to(Cursor {
            position: Position { line: 1, column: 1 },
            selection: Some(Position { line: 1, column: 3 }),
        });
        let cursor = editor.cursor();
        let line = editor.line(cursor.position.line).unwrap();
        assert!(line.text.is_char_boundary(cursor.position.column));
    }

    #[test]
    fn content_width_includes_unshaped_offscreen_lines_and_wrap_toggle() {
        use iced_core::text::{editor::Editor as _, highlighter::PlainText, LineHeight, Wrapping};

        let mut text = "short\n".repeat(40);
        text.push_str(&"x".repeat(200));
        let mut editor = iced_graphics::text::Editor::with_text(&text);
        let mut hl = PlainText;

        editor.update(
            iced_core::Size::new(300.0, 120.0),
            iced_core::Font::MONOSPACE,
            iced_core::Pixels(14.0),
            LineHeight::default(),
            Wrapping::None,
            &mut hl,
        );
        let (_, _, _, _, vw, cw) = editor.scroll_metrics();
        assert_eq!(vw, 300.0);
        assert!(
            cw > vw,
            "expected off-screen wide line to expand content_width ({cw} > {vw})"
        );

        editor.update(
            iced_core::Size::new(300.0, 120.0),
            iced_core::Font::MONOSPACE,
            iced_core::Pixels(14.0),
            LineHeight::default(),
            Wrapping::WordOrGlyph,
            &mut hl,
        );
        let (_, _, _, _, vw_wrapped, cw_wrapped) = editor.scroll_metrics();
        assert_eq!(cw_wrapped, vw_wrapped);

        editor.update(
            iced_core::Size::new(300.0, 120.0),
            iced_core::Font::MONOSPACE,
            iced_core::Pixels(14.0),
            LineHeight::default(),
            Wrapping::None,
            &mut hl,
        );
        let (_, _, _, _, vw_unwrapped, cw_unwrapped) = editor.scroll_metrics();
        assert!(
            cw_unwrapped > vw_unwrapped,
            "expected toggling wrap off to immediately restore content_width ({cw_unwrapped} > {vw_unwrapped})"
        );
    }
}
