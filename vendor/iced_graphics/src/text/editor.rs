//! Draw and edit text.
use crate::core::text::editor::{
    self, Action, Cursor, Direction, Edit, Motion, Position, Selection,
};
use crate::core::text::highlighter::{self, Highlighter};
use crate::core::text::{LineHeight, Wrapping};
use crate::core::{Font, Pixels, Point, Rectangle, Size};
use crate::text;

use cosmic_text::Edit as _;

use std::borrow::Cow;
use std::fmt;
use std::sync::{self, Arc, RwLock};

/// A multi-line text editor.
#[derive(Debug, PartialEq)]
pub struct Editor(Option<Arc<Internal>>);

struct Internal {
    editor: cosmic_text::Editor<'static>,
    selection: RwLock<Option<Selection>>,
    font: Font,
    bounds: Size,
    topmost_line_changed: Option<usize>,
    version: text::Version,
}

impl Editor {
    /// Creates a new empty [`Editor`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the buffer of the [`Editor`].
    pub fn buffer(&self) -> &cosmic_text::Buffer {
        buffer_from_editor(&self.internal().editor)
    }

    /// Returns the viewport's logical line and pixel offsets.
    pub fn scroll_position(&self) -> (usize, f32, f32) {
        let scroll = self.buffer().scroll();
        (scroll.line, scroll.vertical, scroll.horizontal)
    }

    /// Restores a viewport after the widget has received its layout bounds.
    pub fn set_scroll_position(&mut self, line: usize, vertical: f32, horizontal: f32) {
        self.with_internal_mut(|internal| {
            // Shape the cursor first, then restore the independently scrolled viewport.
            let mut fonts = text::font_system().write().expect("Write font system");
            internal.editor.shape_as_needed(fonts.raw(), false);
            let buffer = buffer_mut_from_editor(&mut internal.editor);
            let horizontal = if buffer.wrap() != cosmic_text::Wrap::None || !horizontal.is_finite() {
                0.0
            } else {
                horizontal
            };
            let vertical = if vertical.is_finite() {
                vertical
            } else {
                0.0
            };
            buffer.set_scroll(cosmic_text::Scroll { line: line.min(buffer.lines.len().saturating_sub(1)), vertical, horizontal });
            buffer.shape_until_scroll(fonts.raw(), false);
        });
    }

    /// Returns `(scroll_visual_lines, total_visual_lines, visible_lines, scroll_x, viewport_width, content_width)`
    /// using already-shaped line layouts and an O(1) wrap estimate for unshaped lines.
    pub fn scroll_metrics(&self) -> (f32, f32, f32, f32, f32, f32) {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);
        let line_height = buffer.metrics().line_height.max(1.0);
        let viewport_height = internal.bounds.height.max(0.0);
        let viewport_width = internal.bounds.width.max(0.0);
        let visible_lines = viewport_height / line_height;
        let scroll = buffer.scroll();
        let chars_per_line = chars_per_wrapped_line(buffer, viewport_width);

        let mut total_visual_lines: usize = 0;
        let mut scroll_visual_lines = 0.0_f32;
        for (i, line) in buffer.lines.iter().enumerate() {
            let visual = line_visual_count(line, chars_per_line);
            total_visual_lines += visual;
            if i < scroll.line {
                scroll_visual_lines += visual as f32;
            }
        }
        scroll_visual_lines += scroll.vertical / line_height;

        let cw = content_width(buffer, viewport_width);
        (
            scroll_visual_lines,
            total_visual_lines.max(1) as f32,
            visible_lines,
            scroll.horizontal,
            viewport_width,
            cw,
        )
    }

    /// Scrolls vertically to a normalized `0.0..=1.0` position across total visual lines.
    pub fn scroll_to_vertical_fraction(&mut self, fraction: f32) {
        if !fraction.is_finite() {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        self.with_internal_mut(|internal| {
            let mut fonts = text::font_system().write().expect("Write font system");
            let viewport_height = internal.bounds.height.max(0.0);
            let viewport_width = internal.bounds.width.max(0.0);
            let buffer = buffer_mut_from_editor(&mut internal.editor);
            let line_height = buffer.metrics().line_height.max(1.0);
            let visible_lines = viewport_height / line_height;
            let chars_per_line = chars_per_wrapped_line(buffer, viewport_width);

            let total_visual_lines: usize = buffer
                .lines
                .iter()
                .map(|line| line_visual_count(line, chars_per_line))
                .sum();
            let max_scroll_visual = (total_visual_lines as f32 - visible_lines).max(0.0);
            let mut remaining = fraction * max_scroll_visual;
            let mut target_line = 0;
            let mut remainder_visual = 0.0_f32;

            let last_index = buffer.lines.len().saturating_sub(1);
            for (i, line) in buffer.lines.iter().enumerate() {
                let visual = line_visual_count(line, chars_per_line) as f32;
                if remaining < visual || i == last_index {
                    target_line = i;
                    remainder_visual = if i == last_index && remaining >= visual {
                        (visual - 1.0).max(0.0)
                    } else {
                        remaining.max(0.0)
                    };
                    break;
                }
                remaining -= visual;
            }

            let old_scroll = buffer.scroll();
            let next_scroll = cosmic_text::Scroll {
                line: target_line,
                vertical: remainder_visual * line_height,
                horizontal: old_scroll.horizontal,
            };
            let at_edge = fraction <= 0.0 || fraction >= 1.0;
            if old_scroll.line != next_scroll.line
                || (old_scroll.vertical - next_scroll.vertical).abs() > 0.25
                || (at_edge && old_scroll != next_scroll)
            {
                buffer.set_scroll(next_scroll);
                buffer.shape_until_scroll(fonts.raw(), false);
            }
        });
    }

    /// Scrolls horizontally to a normalized `0.0..=1.0` position when wrapping is disabled.
    pub fn scroll_to_horizontal_fraction(&mut self, fraction: f32) {
        if !fraction.is_finite() {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        self.set_horizontal_scroll(|_, max_scroll_x| fraction * max_scroll_x);
    }

    /// Scrolls horizontally by `delta_px` when wrapping is disabled.
    pub fn scroll_horizontal_by(&mut self, delta_px: f32) {
        if !delta_px.is_finite() {
            return;
        }
        self.set_horizontal_scroll(|current, max_scroll_x| {
            (current + delta_px).clamp(0.0, max_scroll_x)
        });
    }

    /// Resets any horizontal scroll offset back to `0.0`.
    pub fn reset_horizontal_scroll(&mut self) {
        self.with_internal_mut(|internal| {
            let buffer = buffer_mut_from_editor(&mut internal.editor);
            let mut scroll = buffer.scroll();
            if scroll.horizontal != 0.0 {
                scroll.horizontal = 0.0;
                buffer.set_scroll(scroll);
                buffer.set_redraw(true);
            }
        });
    }

    fn set_horizontal_scroll(&mut self, next: impl FnOnce(f32, f32) -> f32) {
        self.with_internal_mut(|internal| {
            let viewport_width = internal.bounds.width.max(0.0);
            let buffer = buffer_mut_from_editor(&mut internal.editor);
            if buffer.wrap() != cosmic_text::Wrap::None {
                return;
            }
            let max_scroll_x = (content_width(buffer, viewport_width) - viewport_width).max(0.0);
            let mut scroll = buffer.scroll();
            let updated = next(scroll.horizontal, max_scroll_x);
            if (updated - scroll.horizontal).abs() > f32::EPSILON {
                scroll.horizontal = updated;
                buffer.set_scroll(scroll);
                buffer.set_redraw(true);
            }
        });
    }

    /// Creates a [`Weak`] reference to the [`Editor`].
    ///
    /// This is useful to avoid cloning the [`Editor`] when
    /// referential guarantees are unnecessary. For instance,
    /// when creating a rendering tree.
    pub fn downgrade(&self) -> Weak {
        let editor = self.internal();

        Weak {
            raw: Arc::downgrade(editor),
            bounds: editor.bounds,
        }
    }

    fn internal(&self) -> &Arc<Internal> {
        self.0
            .as_ref()
            .expect("Editor should always be initialized")
    }

    fn with_internal_mut<T>(
        &mut self,
        f: impl FnOnce(&mut Internal) -> T,
    ) -> T {
        let editor =
            self.0.take().expect("Editor should always be initialized");

        // TODO: Handle multiple strong references somehow
        let mut internal = Arc::try_unwrap(editor)
            .expect("Editor cannot have multiple strong references");

        // Clear cursor cache
        let _ = internal
            .selection
            .write()
            .expect("Write to cursor cache")
            .take();

        let result = f(&mut internal);

        self.0 = Some(Arc::new(internal));

        result
    }
}

impl editor::Editor for Editor {
    type Font = Font;

    fn with_text(text: &str) -> Self {
        let mut buffer = cosmic_text::Buffer::new_empty(cosmic_text::Metrics {
            font_size: 1.0,
            line_height: 1.0,
        });

        let mut font_system =
            text::font_system().write().expect("Write font system");

        // Bound initial layout before loading text; an unbounded height shapes the entire file.
        buffer.set_size(font_system.raw(), Some(1.0), Some(1.0));
        buffer.set_text(
            font_system.raw(),
            text,
            &cosmic_text::Attrs::new(),
            cosmic_text::Shaping::Advanced,
            None,
        );

        Editor(Some(Arc::new(Internal {
            editor: cosmic_text::Editor::new(buffer),
            version: font_system.version(),
            ..Default::default()
        })))
    }

    fn is_empty(&self) -> bool {
        let buffer = self.buffer();

        buffer.lines.is_empty()
            || (buffer.lines.len() == 1 && buffer.lines[0].text().is_empty())
    }

    fn line(&self, index: usize) -> Option<editor::Line<'_>> {
        self.buffer().lines.get(index).map(|line| editor::Line {
            text: Cow::Borrowed(line.text()),
            ending: match line.ending() {
                cosmic_text::LineEnding::Lf => editor::LineEnding::Lf,
                cosmic_text::LineEnding::CrLf => editor::LineEnding::CrLf,
                cosmic_text::LineEnding::Cr => editor::LineEnding::Cr,
                cosmic_text::LineEnding::LfCr => editor::LineEnding::LfCr,
                cosmic_text::LineEnding::None => editor::LineEnding::None,
            },
        })
    }

    fn line_count(&self) -> usize {
        self.buffer().lines.len()
    }

    fn copy(&self) -> Option<String> {
        self.internal().editor.copy_selection()
    }

    fn selection(&self) -> editor::Selection {
        let internal = self.internal();

        if let Ok(Some(cursor)) = internal.selection.read().as_deref() {
            return cursor.clone();
        }

        let buffer = buffer_from_editor(&internal.editor);
        let scroll_x = buffer.scroll().horizontal;
        let cursor = match internal.editor.selection_bounds() {
            Some((start, end)) => Selection::Range(buffer.layout_runs().filter_map(|run| {
                let (x, width) = run.highlight(start, end)?;
                (width > 0.0).then_some(Rectangle { x: x - scroll_x, y: run.line_top, width, height: run.line_height })
            }).collect()),
            None => {
                // COSMIC positions the caret using glyph coordinates and bidi levels.
                // Summing glyph widths places RTL and mixed-script carets incorrectly.
                let point = match internal.editor.cursor_position() {
                    Some((x, y)) => Point::new(x as f32 - scroll_x, y as f32),
                    None => Point::new(-1.0, -1.0),
                };
                Selection::Caret(point)
            }
        };

        *internal.selection.write().expect("Write to cursor cache") =
            Some(cursor.clone());

        cursor
    }

    fn cursor(&self) -> Cursor {
        let editor = &self.internal().editor;

        match editor.selection() {
            cosmic_text::Selection::Word(_) | cosmic_text::Selection::Line(_) => {
                if let Some((start, end)) = editor.selection_bounds() {
                    return Cursor {
                        position: Position {
                            line: end.line,
                            column: end.index,
                        },
                        selection: Some(Position {
                            line: start.line,
                            column: start.index,
                        }),
                    };
                }
            }
            _ => {}
        }

        let position = {
            let cursor = editor.cursor();

            Position {
                line: cursor.line,
                column: cursor.index,
            }
        };

        let selection = match editor.selection() {
            cosmic_text::Selection::None
            | cosmic_text::Selection::Word(_)
            | cosmic_text::Selection::Line(_) => None,
            cosmic_text::Selection::Normal(cursor) => Some(Position {
                line: cursor.line,
                column: cursor.index,
            }),
        };

        Cursor {
            position,
            selection,
        }
    }

    fn perform(&mut self, action: Action) {
        if let Action::Scroll { lines } = action {
            let scroll = self.buffer().scroll();
            if lines == 0 || (lines < 0 && scroll.line == 0 && scroll.vertical <= 0.0) {
                return;
            }
        }

        let mut font_system =
            text::font_system().write().expect("Write font system");

        self.with_internal_mut(|internal| {
            let editor = &mut internal.editor;

            match action {
                // Motion events
                Action::Move(motion) => {
                    if let Some((start, end)) = editor.selection_bounds() {
                        editor.set_selection(cosmic_text::Selection::None);

                        match motion {
                            // These motions are performed as-is even when a selection
                            // is present
                            Motion::Home
                            | Motion::End
                            | Motion::DocumentStart
                            | Motion::DocumentEnd => {
                                editor.action(
                                    font_system.raw(),
                                    cosmic_text::Action::Motion(to_motion(
                                        motion,
                                    )),
                                );
                            }
                            // Other motions simply move the cursor to one end of the selection
                            _ => editor.set_cursor(match motion.direction() {
                                Direction::Left => start,
                                Direction::Right => end,
                            }),
                        }
                    } else {
                        editor.action(
                            font_system.raw(),
                            cosmic_text::Action::Motion(to_motion(motion)),
                        );
                    }
                }

                // Selection events
                Action::Select(motion) => {
                    let cursor = editor.cursor();

                    if editor.selection_bounds().is_none() {
                        editor.set_selection(cosmic_text::Selection::Normal(
                            cursor,
                        ));
                    }

                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Motion(to_motion(motion)),
                    );

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::SelectWord => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Word(cursor));
                }
                Action::SelectLine => {
                    let cursor = editor.cursor();

                    editor.set_selection(cosmic_text::Selection::Line(cursor));
                }
                Action::SelectAll => {
                    let buffer = buffer_from_editor(editor);

                    if buffer.lines.len() > 1
                        || buffer
                            .lines
                            .first()
                            .is_some_and(|line| !line.text().is_empty())
                    {
                        let cursor = editor.cursor();

                        editor.set_selection(cosmic_text::Selection::Normal(
                            cosmic_text::Cursor {
                                line: 0,
                                index: 0,
                                ..cursor
                            },
                        ));

                        editor.action(
                            font_system.raw(),
                            cosmic_text::Action::Motion(
                                cosmic_text::Motion::BufferEnd,
                            ),
                        );
                    }
                }

                // Editing events
                Action::Edit(edit) => {
                    let topmost_line_before_edit = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or_else(|| editor.cursor())
                        .line;

                    match edit {
                        Edit::Insert(c) => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Insert(c),
                            );
                        }
                        Edit::Paste(text) => {
                            editor.insert_string(&text, None);
                        }
                        Edit::Indent => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Indent,
                            );
                        }
                        Edit::Unindent => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Unindent,
                            );
                        }
                        Edit::Enter => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Enter,
                            );
                        }
                        Edit::Backspace => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Backspace,
                            );
                        }
                        Edit::Delete => {
                            editor.action(
                                font_system.raw(),
                                cosmic_text::Action::Delete,
                            );
                        }
                    }

                    let cursor = editor.cursor();
                    let selection_start = editor
                        .selection_bounds()
                        .map(|(start, _)| start)
                        .unwrap_or(cursor);

                    internal.topmost_line_changed = Some(
                        selection_start.line.min(topmost_line_before_edit),
                    );
                }

                // Mouse events
                Action::Click(position) => {
                    let scroll_x = buffer_from_editor(editor).scroll().horizontal;
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Click {
                            x: (position.x + scroll_x) as i32,
                            y: position.y as i32,
                        },
                    );
                }
                Action::Drag(position) => {
                    let scroll_x = buffer_from_editor(editor).scroll().horizontal;
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Drag {
                            x: (position.x + scroll_x) as i32,
                            y: position.y as i32,
                        },
                    );

                    // Deselect if selection matches cursor position
                    if let Some((start, end)) = editor.selection_bounds()
                        && start.line == end.line
                        && start.index == end.index
                    {
                        editor.set_selection(cosmic_text::Selection::None);
                    }
                }
                Action::Scroll { lines } => {
                    let line_height =
                        buffer_from_editor(editor).metrics().line_height;
                    editor.action(
                        font_system.raw(),
                        cosmic_text::Action::Scroll {
                            pixels: lines as f32 * line_height,
                        },
                    );
                    if internal.bounds.width > 0.0
                        && internal.bounds.height > 0.0
                    {
                        buffer_mut_from_editor(editor)
                            .shape_until_scroll(font_system.raw(), false);
                    }
                }
            }
        });
    }

    fn move_to(&mut self, cursor: Cursor) {
        self.with_internal_mut(|internal| {
            let buffer = buffer_from_editor(&internal.editor);
            if buffer.lines.is_empty() {
                internal.editor.set_selection(cosmic_text::Selection::None);
                return;
            }
            let clamp_pos = |pos: Position| {
                let line_i = pos.line.min(buffer.lines.len() - 1);
                let text = buffer.lines[line_i].text();
                let mut col = pos.column.min(text.len());
                while !text.is_char_boundary(col) {
                    col -= 1;
                }
                cosmic_text::Cursor {
                    line: line_i,
                    index: col,
                    affinity: cosmic_text::Affinity::Before,
                }
            };
            let target = clamp_pos(cursor.position);
            let selection = cursor.selection.map(clamp_pos);

            // TODO: Expose `Affinity`
            internal.editor.set_cursor(target);

            internal.editor.set_selection(cosmic_text::Selection::None);
            if let Some(selection) = selection {
                internal
                    .editor
                    .set_selection(cosmic_text::Selection::Normal(selection));
            }
            if internal.bounds.width > 0.0 && internal.bounds.height > 0.0 {
                let mut font_system =
                    text::font_system().write().expect("Write font system");
                internal.editor.shape_as_needed(font_system.raw(), false);
            }
        });
    }

    fn bounds(&self) -> Size {
        self.internal().bounds
    }

    fn min_bounds(&self) -> Size {
        let internal = self.internal();

        let (bounds, _has_rtl) =
            text::measure(buffer_from_editor(&internal.editor));

        bounds
    }

    fn update(
        &mut self,
        new_bounds: Size,
        new_font: Font,
        new_size: Pixels,
        new_line_height: LineHeight,
        new_wrapping: Wrapping,
        new_highlighter: &mut impl Highlighter,
    ) {
        self.with_internal_mut(|internal| {
            let mut font_system =
                text::font_system().write().expect("Write font system");

            let buffer = buffer_mut_from_editor(&mut internal.editor);

            if font_system.version() != internal.version {
                log::trace!("Updating `FontSystem` of `Editor`...");

                for line in buffer.lines.iter_mut() {
                    line.reset();
                }

                internal.version = font_system.version();
                internal.topmost_line_changed = Some(0);
            }

            if new_font != internal.font {
                log::trace!("Updating font of `Editor`...");

                for line in buffer.lines.iter_mut() {
                    let _ = line.set_attrs_list(cosmic_text::AttrsList::new(
                        &text::to_attributes(new_font),
                    ));
                }

                internal.font = new_font;
                internal.topmost_line_changed = Some(0);
            }

            let metrics = buffer.metrics();
            let new_line_height = new_line_height.to_absolute(new_size);

            if new_size.0 != metrics.font_size
                || new_line_height.0 != metrics.line_height
            {
                log::trace!("Updating `Metrics` of `Editor`...");

                buffer.set_metrics(
                    font_system.raw(),
                    cosmic_text::Metrics::new(new_size.0, new_line_height.0),
                );
            }

            let new_wrap = text::to_wrap(new_wrapping);

            if new_wrap != buffer.wrap() {
                log::trace!("Updating `Wrap` strategy of `Editor`...");

                buffer.set_wrap(font_system.raw(), new_wrap);
                if new_wrap != cosmic_text::Wrap::None {
                    let mut scroll = buffer.scroll();
                    if scroll.horizontal != 0.0 {
                        scroll.horizontal = 0.0;
                        buffer.set_scroll(scroll);
                    }
                }
            }

            if new_bounds != internal.bounds {
                log::trace!("Updating size of `Editor`...");

                buffer.set_size(
                    font_system.raw(),
                    new_bounds.width.is_finite().then_some(new_bounds.width),
                    new_bounds.height.is_finite().then_some(new_bounds.height),
                );

                internal.bounds = new_bounds;
            }

            if let Some(topmost_line_changed) =
                internal.topmost_line_changed.take()
            {
                log::trace!(
                    "Notifying highlighter of line \
                    change: {topmost_line_changed}"
                );

                new_highlighter.change_line(topmost_line_changed);
            }

            internal.editor.shape_as_needed(font_system.raw(), false);
        });
    }

    fn highlight<H: Highlighter>(
        &mut self,
        font: Self::Font,
        highlighter: &mut H,
        format_highlight: impl Fn(&H::Highlight) -> highlighter::Format<Self::Font>,
    ) {
        let internal = self.internal();
        let buffer = buffer_from_editor(&internal.editor);
        if buffer.lines.is_empty() {
            return;
        }

        let scroll = buffer.scroll();
        let line_height = buffer.metrics().line_height.max(1.0);
        let mut window = (internal.bounds.height / line_height).ceil() as i32;

        let last_visible_line = buffer
            .lines
            .get(scroll.line..)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .find_map(|(i, line)| {
                let layout_opt = line.layout_opt();
                let Some(layout) = layout_opt.as_ref() else {
                    return Some(scroll.line + i.saturating_sub(1));
                };
                let visible_lines = layout.len().max(1) as i32;

                if window > visible_lines {
                    window -= visible_lines;
                    None
                } else {
                    Some(scroll.line + i)
                }
            })
            .unwrap_or(buffer.lines.len().saturating_sub(1))
            .min(buffer.lines.len().saturating_sub(1));

        let current_line = highlighter.current_line();

        if current_line > last_visible_line {
            return;
        }

        let editor =
            self.0.take().expect("Editor should always be initialized");

        let mut internal = Arc::try_unwrap(editor)
            .expect("Editor cannot have multiple strong references");

        let mut font_system =
            text::font_system().write().expect("Write font system");

        let attributes = text::to_attributes(font);

        for line in &mut buffer_mut_from_editor(&mut internal.editor).lines
            [current_line..=last_visible_line]
        {
            let mut list = cosmic_text::AttrsList::new(&attributes);

            for (range, highlight) in highlighter.highlight_line(line.text()) {
                let format = format_highlight(&highlight);

                if format.color.is_some() || format.font.is_some() {
                    list.add_span(
                        range,
                        &cosmic_text::Attrs {
                            color_opt: format.color.map(text::to_color),
                            ..if let Some(font) = format.font {
                                text::to_attributes(font)
                            } else {
                                attributes.clone()
                            }
                        },
                    );
                }
            }

            let _ = line.set_attrs_list(list);
        }

        internal.editor.shape_as_needed(font_system.raw(), false);

        self.0 = Some(Arc::new(internal));
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self(Some(Arc::new(Internal::default())))
    }
}

impl PartialEq for Internal {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font
            && self.bounds == other.bounds
            && buffer_from_editor(&self.editor).metrics()
                == buffer_from_editor(&other.editor).metrics()
    }
}

impl Default for Internal {
    fn default() -> Self {
        Self {
            editor: cosmic_text::Editor::new(cosmic_text::Buffer::new_empty(
                cosmic_text::Metrics {
                    font_size: 1.0,
                    line_height: 1.0,
                },
            )),
            selection: RwLock::new(None),
            font: Font::default(),
            bounds: Size::ZERO,
            topmost_line_changed: None,
            version: text::Version::default(),
        }
    }
}

impl fmt::Debug for Internal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Internal")
            .field("font", &self.font)
            .field("bounds", &self.bounds)
            .finish()
    }
}

/// A weak reference to an [`Editor`].
#[derive(Debug, Clone)]
pub struct Weak {
    raw: sync::Weak<Internal>,
    /// The bounds of the [`Editor`].
    pub bounds: Size,
}

impl Weak {
    /// Tries to update the reference into an [`Editor`].
    pub fn upgrade(&self) -> Option<Editor> {
        self.raw.upgrade().map(Some).map(Editor)
    }
}

impl PartialEq for Weak {
    fn eq(&self, other: &Self) -> bool {
        match (self.raw.upgrade(), other.raw.upgrade()) {
            (Some(p1), Some(p2)) => p1 == p2,
            _ => false,
        }
    }
}



fn to_motion(motion: Motion) -> cosmic_text::Motion {
    match motion {
        Motion::Left => cosmic_text::Motion::Left,
        Motion::Right => cosmic_text::Motion::Right,
        Motion::Up => cosmic_text::Motion::Up,
        Motion::Down => cosmic_text::Motion::Down,
        Motion::WordLeft => cosmic_text::Motion::LeftWord,
        Motion::WordRight => cosmic_text::Motion::RightWord,
        Motion::Home => cosmic_text::Motion::Home,
        Motion::End => cosmic_text::Motion::End,
        Motion::PageUp => cosmic_text::Motion::PageUp,
        Motion::PageDown => cosmic_text::Motion::PageDown,
        Motion::DocumentStart => cosmic_text::Motion::BufferStart,
        Motion::DocumentEnd => cosmic_text::Motion::BufferEnd,
    }
}

fn buffer_from_editor<'a, 'b>(
    editor: &'a impl cosmic_text::Edit<'b>,
) -> &'a cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(buffer) => buffer,
    }
}

fn chars_per_wrapped_line(buffer: &cosmic_text::Buffer, viewport_width: f32) -> f32 {
    if buffer.wrap() == cosmic_text::Wrap::None || viewport_width <= 0.0 {
        return 0.0;
    }
    let char_width = (buffer.metrics().font_size * 0.58).max(1.0);
    (viewport_width / char_width).max(1.0)
}

fn line_visual_count(line: &cosmic_text::BufferLine, chars_per_line: f32) -> usize {
    let layout_opt = line.layout_opt();
    if let Some(layout) = layout_opt.as_ref() {
        return layout.len().max(1);
    }
    if chars_per_line <= 0.0 {
        return 1;
    }
    let len = line.text().len();
    if len == 0 {
        return 1;
    }
    ((len as f32) / chars_per_line).ceil().max(1.0) as usize
}

fn content_width(buffer: &cosmic_text::Buffer, viewport_width: f32) -> f32 {
    if buffer.wrap() != cosmic_text::Wrap::None {
        return viewport_width;
    }
    let scroll_x = if buffer.scroll().horizontal.is_finite() {
        buffer.scroll().horizontal.max(0.0)
    } else {
        0.0
    };
    let char_width = (buffer.metrics().font_size * 0.58).max(1.0);
    let mut max_w = buffer
        .layout_runs()
        .map(|r| r.line_w)
        .filter(|w| w.is_finite())
        .fold(0.0_f32, f32::max);
    for line in &buffer.lines {
        if let Some(layout) = line.layout_opt().as_ref() {
            let w = layout
                .iter()
                .map(|ll| ll.w)
                .filter(|w| w.is_finite())
                .fold(0.0_f32, f32::max);
            max_w = max_w.max(w);
        } else if (line.text().len() as f32) * char_width > max_w {
            let est = (line.text().chars().count() as f32) * char_width;
            max_w = max_w.max(est);
        }
    }
    if max_w > viewport_width {
        (max_w + 24.0).max(scroll_x + viewport_width)
    } else {
        viewport_width.max(scroll_x + viewport_width)
    }
}

fn buffer_mut_from_editor<'a, 'b>(
    editor: &'a mut impl cosmic_text::Edit<'b>,
) -> &'a mut cosmic_text::Buffer
where
    'b: 'a,
{
    match editor.buffer_ref_mut() {
        cosmic_text::BufferRef::Owned(buffer) => buffer,
        cosmic_text::BufferRef::Borrowed(buffer) => buffer,
        cosmic_text::BufferRef::Arc(_buffer) => unreachable!(),
    }
}
