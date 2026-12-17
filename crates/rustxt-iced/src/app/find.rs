//! Find and replace: the search handlers and the find bar.

use super::{view::hint_at, App, Message, CAPTION, EDITOR, UI};
use crate::{
    icons::{icon, Icon},
    platform::bold_font,
};
use iced::{
    widget::{self, button, column, container, operation, row, space, text, text_input},
    Element, Fill, Task, Theme,
};

use std::time::Instant;

const REPLACE: &str = "replace";
const FIND: &str = "find";
const SEARCH_DEBOUNCE_THRESHOLD: usize = 64 * 1024;

impl App {
    /// Rebuild matches now if the find bar is open (debounced on large documents);
    /// otherwise just note that they are stale so the next Find Next rebuilds them first.
    pub(super) fn refresh_search(&mut self) {
        if !self.find_open {
            self.search_stale = true;
            self.search_dirty = None;
            return;
        }
        let bytes: usize = if self.search.all_tabs {
            self.docs.iter().map(|d| d.state.content.len()).sum()
        } else {
            self.docs
                .get(self.active)
                .map_or(0, |d| d.state.content.len())
        };
        if bytes >= SEARCH_DEBOUNCE_THRESHOLD {
            self.search_stale = true;
            self.search_dirty = Some(Instant::now());
        } else {
            self.rebuild_search();
        }
    }
    pub(super) fn rebuild_search(&mut self) {
        self.search_stale = false;
        self.search_dirty = None;
        if self.search.all_tabs {
            self.search.refresh_all(
                self.docs.iter().map(|d| d.state.content.as_str()),
                self.active,
            );
        } else if let Some(doc) = self.docs.get(self.active) {
            self.search.refresh(&doc.state.content);
        }
    }
    pub(super) fn update_find(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ToggleReplace => {
                self.replace_open = !self.replace_open;
                if self.replace_open {
                    if self.search.replacement.is_empty() && !self.search.query.is_empty() {
                        self.search.replacement = self.search.query.clone();
                    }
                    return Task::batch([
                        operation::focus(REPLACE),
                        operation::select_all(REPLACE),
                    ]);
                }
            }
            Message::Find(replace) => {
                self.close_menus();
                let selection = self.doc().selected_range();
                let selected = {
                    let raw = &self.doc().state.content[selection];
                    let text = raw.strip_suffix('\n').unwrap_or(raw);
                    (!text.is_empty() && !text.contains('\n')).then(|| text.to_owned())
                };
                if let Some(selected) = selected {
                    if replace {
                        self.search.replacement = selected.clone();
                    }
                    self.search.query = selected;
                }
                self.find_open = true;
                self.replace_open |= replace;
                self.rebuild_search();
                let target = if replace { REPLACE } else { FIND };
                return Task::batch([operation::focus(target), operation::select_all(target)]);
            }
            Message::Query(query) => {
                self.search.query = query;
                self.refresh_search();
            }
            Message::Replacement(value) => self.search.replacement = value,
            Message::MatchCase(value) => {
                self.search.case_sensitive = value;
                self.rebuild_search();
            }
            Message::WholeWord(value) => {
                self.search.whole_word = value;
                self.rebuild_search();
            }
            Message::Regex(value) => {
                self.search.regex = value;
                self.rebuild_search();
            }
            Message::SearchAllTabs(value) => {
                self.search.all_tabs = value;
                self.rebuild_search();
            }
            Message::FindNext(backwards) => {
                self.close_menus();
                if self.search_stale {
                    self.rebuild_search();
                }
                if self.search.all_tabs {
                    if let Some((tab, range)) = self.search.next_in_tabs(
                        self.active,
                        self.doc().selected_range(),
                        backwards,
                    ) {
                        if tab != self.active {
                            self.switch_tab(tab);
                        }
                        self.doc_mut().select(range);
                    }
                } else if let Some(range) = self.search.next(self.doc().selected_range(), backwards)
                {
                    self.doc_mut().select(range);
                }
                return Task::batch([operation::focus(EDITOR), self.scroll_active_tab_into_view()]);
            }
            Message::Replace => {
                if self.search_stale {
                    self.rebuild_search();
                }
                let range = self.doc().selected_range();
                if self.search.all_tabs {
                    self.search.locate_all(self.active, &range);
                } else {
                    self.search.locate(&range);
                }
                if self.search.current.is_some() {
                    let doc = &self.docs[self.active];
                    let replacement = self
                        .search
                        .replacement_for(&doc.state.content, range.clone());
                    self.doc_mut().replace(range, &replacement);
                    self.refresh_search();
                }
                return self.update(Message::FindNext(false));
            }
            Message::ReplaceAll => {
                if !self.search.query.is_empty() {
                    let doc = &self.docs[self.active];
                    match self.search.replace_all(&doc.state.content) {
                        Ok(next) => {
                            if next != doc.state.content {
                                let len = doc.state.content.len();
                                self.doc_mut().replace(0..len, &next);
                                self.refresh_search();
                            }
                        }
                        Err(error) => self.report(Err(error)),
                    }
                }
            }
            _ => unreachable!("not a find message"),
        }
        Task::none()
    }
    fn find_bar_editor_width(&self) -> f32 {
        let width = match self.config.window.tab_position {
            rustxt_core::config::TabPosition::Left => {
                self.window_size.width
                    - super::clamped_sidebar_width(self.sidebar_width, self.window_size.width)
                    - 1.0
            }
            rustxt_core::config::TabPosition::Top => self.window_size.width,
        };
        (width - crate::scrollbar::TRACK_THICKNESS).max(280.0)
    }
    pub(super) fn find_bar_should_dock_bottom(&self) -> bool {
        let (_, two_rows, compact_replace) = find_bar_layout(self.find_bar_editor_width());
        let doc = self.doc();
        let text_top_y = match doc.selection_top_y() {
            Some(y) => y,
            None => {
                let cursor = doc.content().cursor();
                let top_line = cursor.selection.map_or(cursor.position.line, |sel| {
                    sel.line.min(cursor.position.line)
                });
                let (scroll_line, scroll_vertical, _) = doc.content().scroll_position();
                if top_line < scroll_line {
                    return false;
                }
                let line_height =
                    self.editor_size * self.config.appearance.zoom as f32 / 100.0 * 1.3;
                ((top_line - scroll_line) as f32 * line_height - scroll_vertical).max(0.0)
            }
        };
        find_bar_overlaps_top(text_top_y, two_rows, self.replace_open, compact_replace)
    }
    pub(super) fn find_bar(&self, at_bottom: bool) -> Element<'_, Message> {
        let colors = self.colors();
        let flat = move |theme: &Theme, status| colors.get(theme).flat(status, false);
        let input_style = move |theme: &Theme, status| colors.get(theme).input(theme, status);
        let editor_width = self.find_bar_editor_width();
        let tip_pos = if at_bottom {
            widget::tooltip::Position::Top
        } else {
            widget::tooltip::Position::Bottom
        };
        let count = self.search.count_label();
        let (card_width, two_rows, compact_replace) = find_bar_layout(editor_width);
        let option_height = if two_rows { 26.0 } else { 28.0 };
        let option = |label, width, value, message| {
            let description = match label {
                "Aa" => "Match case",
                "ab" => "Match whole word",
                ".*" => "Regex",
                _ => "Search all tabs",
            };
            hint_at(
                button(
                    text(label)
                        .size(CAPTION)
                        .font(bold_font())
                        .wrapping(text::Wrapping::None)
                        .width(Fill)
                        .height(Fill)
                        .center(),
                )
                .width(width)
                .height(option_height)
                .padding(0)
                .on_press(message)
                .style(move |theme, status| colors.get(theme).flat(status, value)),
                description,
                colors,
                tip_pos,
            )
        };
        let tool = |kind, message| {
            let description = match &message {
                Message::ToggleReplace if self.replace_open => "Hide replacement controls",
                Message::ToggleReplace => {
                    if cfg!(target_os = "macos") {
                        "Show replacement controls (Cmd+H)"
                    } else {
                        "Show replacement controls (Ctrl+H)"
                    }
                }
                Message::FindNext(true) => "Find previous match (Shift+F3)",
                Message::FindNext(false) => "Find next match (F3)",
                _ => "Close Find and Replace (Esc)",
            };
            hint_at(
                button(container(icon(kind)).center(Fill))
                    .width(30)
                    .height(30)
                    .padding(0)
                    .style(flat)
                    .on_press(message),
                description,
                colors,
                tip_pos,
            )
        };
        let field = text_input("Find", &self.search.query)
            .id(FIND)
            .on_input(Message::Query)
            .on_submit(Message::FindNext(false))
            .size(UI)
            .width(Fill)
            .padding(iced::Padding {
                left: 28.0,
                right: 26.0,
                top: 4.0,
                bottom: 4.0,
            })
            .style(input_style);
        let mut field = widget::stack![
            field,
            container(icon(Icon::Search)).padding([0, 8]).center_y(Fill)
        ];
        if !self.search.query.is_empty() {
            field = field.push(
                container(hint_at(
                    button(container(icon(Icon::Close)).center(Fill))
                        .width(22)
                        .height(24)
                        .padding(0)
                        .style(flat)
                        .on_press(Message::Query(String::new())),
                    "Clear search",
                    colors,
                    tip_pos,
                ))
                .align_right(Fill)
                .center_y(Fill)
                .padding([0, 3]),
            );
        }
        let field = container(field).width(Fill).height(30);
        let option_specs = [
            (
                "Aa",
                34.0,
                self.search.case_sensitive,
                Message::MatchCase(!self.search.case_sensitive),
            ),
            (
                "ab",
                34.0,
                self.search.whole_word,
                Message::WholeWord(!self.search.whole_word),
            ),
            (
                ".*",
                34.0,
                self.search.regex,
                Message::Regex(!self.search.regex),
            ),
            (
                "All tabs",
                62.0,
                self.search.all_tabs,
                Message::SearchAllTabs(!self.search.all_tabs),
            ),
        ];
        let count_text = |value: String| {
            text(value)
                .size(CAPTION)
                .wrapping(text::Wrapping::None)
                .style(move |theme| text::Style {
                    color: Some(colors.get(theme).foreground.scale_alpha(0.75)),
                })
        };
        let toggle_icon = if self.replace_open {
            Icon::Down
        } else {
            Icon::Right
        };
        let mut find = if two_rows {
            let row_top = row![
                tool(toggle_icon, Message::ToggleReplace),
                field,
                tool(Icon::Up, Message::FindNext(true)),
                tool(Icon::Down, Message::FindNext(false)),
                tool(Icon::Close, Message::Dismiss)
            ]
            .spacing(2)
            .align_y(iced::Center);
            let mut row_options = row![].spacing(2).align_y(iced::Center);
            for (label, width, active, msg) in option_specs {
                row_options = row_options.push(option(label, width, active, msg));
            }
            row_options = row_options
                .push(space::horizontal())
                .push(count_text(count));
            column![row_top, row_options].spacing(4)
        } else {
            let mut single_row = row![tool(toggle_icon, Message::ToggleReplace), field]
                .spacing(2)
                .align_y(iced::Center);
            if !count.is_empty() {
                single_row = single_row.push(container(count_text(count)).padding([0, 4]));
            }
            single_row = single_row
                .push(tool(Icon::Up, Message::FindNext(true)))
                .push(tool(Icon::Down, Message::FindNext(false)));
            for (label, width, active, msg) in option_specs {
                single_row = single_row.push(option(label, width, active, msg));
            }
            single_row = single_row.push(tool(Icon::Close, Message::Dismiss));
            column![single_row].spacing(4)
        };
        if self.replace_open {
            let raised = move |theme: &Theme, status| {
                let colors = colors.get(theme);
                let mut style = colors.flat(status, true);
                if status == button::Status::Active {
                    style.background = Some(colors.control.into());
                }
                style
            };
            let replace_input = text_input("Replace with", &self.search.replacement)
                .id(REPLACE)
                .on_input(Message::Replacement)
                .on_submit(Message::Replace)
                .size(UI)
                .width(Fill)
                .padding([4, 8])
                .style(input_style);
            let replace_btn = hint_at(
                button(text("Replace").size(CAPTION).font(bold_font()))
                    .height(30)
                    .padding([4, 12])
                    .style(raised)
                    .on_press(Message::Replace),
                "Replace current match and find the next",
                colors,
                tip_pos,
            );
            let replace_all_btn = hint_at(
                button(text("Replace all").size(CAPTION).font(bold_font()))
                    .height(30)
                    .padding([4, 12])
                    .style(raised)
                    .on_press(Message::ReplaceAll),
                "Replace all matches in this tab",
                colors,
                tip_pos,
            );
            if compact_replace {
                find = find.push(
                    column![
                        replace_input,
                        row![space::horizontal(), replace_btn, replace_all_btn].spacing(4)
                    ]
                    .spacing(4),
                );
            } else {
                find = find.push(
                    row![replace_input, replace_btn, replace_all_btn]
                        .spacing(4)
                        .align_y(iced::Center),
                );
            }
        }
        let card = container(find)
            .width(card_width)
            .padding(6)
            .style(move |theme| colors.get(theme).panel());
        card.into()
    }
}

fn find_bar_layout(editor_width: f32) -> (f32, bool, bool) {
    // Fixed non-input width in single-row mode:
    // 4×30 tools/close + 3×34 + 62 options + 10×2 spacing + 12 card padding = 316.0.
    // Keeping `two_rows` and `card_width` independent of match-count text prevents
    // the bar from jumping between 1 and 2 rows as matches are stepped or docked.
    const SINGLE_ROW_MIN_AVAILABLE: f32 = 450.0;
    let available = (editor_width - 36.0).max(260.0);
    let two_rows = available < SINGLE_ROW_MIN_AVAILABLE;
    let card_width = if two_rows {
        available.min(416.0)
    } else {
        available.min(560.0)
    };
    let compact_replace = card_width < 360.0;
    (card_width, two_rows, compact_replace)
}

fn find_bar_top_band(two_rows: bool, replace_open: bool, compact_replace: bool) -> f32 {
    // Top overlay padding (8) + card vertical padding (12) + row 1 (30) + optional
    // row 2 (30) + optional replace rows (34 or 68) + 12 px breathing clearance.
    let mut height = 8.0 + 12.0 + 30.0 + 12.0;
    if two_rows {
        height += 30.0;
    }
    if replace_open {
        height += if compact_replace { 68.0 } else { 34.0 };
    }
    height
}

fn find_bar_overlaps_top(
    selection_top_y: f32,
    two_rows: bool,
    replace_open: bool,
    compact_replace: bool,
) -> bool {
    // Editor text area starts at y = 8.0 inside the editor stack (padding.top = 8.0).
    const EDITOR_TOP_PADDING: f32 = 8.0;
    selection_top_y + EDITOR_TOP_PADDING
        < find_bar_top_band(two_rows, replace_open, compact_replace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::documents::tests::test_app;

    #[test]
    fn zero_match_replace_all_leaves_selection_and_undo_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "hello world").unwrap();
        app.open_path(file);
        app.doc_mut().select(0..5);
        let selection_before = app.doc().selected_range();

        let _ = app.update(Message::Find(true));
        let _ = app.update(Message::Query("missing".into()));
        let _ = app.update(Message::ReplaceAll);

        assert!(!app.doc().state.dirty);
        assert!(!app.doc().can_undo());
        assert_eq!(app.doc().selected_range(), selection_before);
    }

    #[test]
    fn search_all_tabs_navigates_across_tabs_and_scopes_replace_all_to_active_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.doc_mut().replace(0..0, "alpha beta");
        let _ = app.update(Message::New);
        app.doc_mut().replace(0..0, "gamma alpha");
        let _ = app.update(Message::Select(0));
        app.doc_mut().select(0..0);

        let _ = app.update(Message::Find(true));
        let _ = app.update(Message::SearchAllTabs(true));
        let _ = app.update(Message::Query("alpha".into()));
        assert_eq!(app.search.total_matches, 2);

        let _ = app.update(Message::FindNext(false));
        assert_eq!(app.active, 0);
        assert_eq!(app.doc().selected_range(), 0..5);
        assert_eq!(app.search.count_label(), "1 of 2");

        let _ = app.update(Message::FindNext(false));
        assert_eq!(app.active, 1);
        assert_eq!(app.doc().selected_range(), 6..11);
        assert_eq!(app.search.count_label(), "2 of 2");

        let _ = app.update(Message::Replacement("OMEGA".into()));
        let _ = app.update(Message::ReplaceAll);
        assert_eq!(app.docs[1].state.content, "gamma OMEGA");
        assert_eq!(app.docs[0].state.content, "alpha beta");
    }

    #[test]
    fn find_bar_layout_stays_single_row_when_wide_and_wraps_when_tight() {
        let (wide_w, wide_two_rows, wide_compact_replace) = find_bar_layout(780.0);
        assert!(!wide_two_rows);
        assert!(!wide_compact_replace);
        assert!((500.0..=560.0).contains(&wide_w));

        let (default_w, default_two_rows, default_compact_replace) = find_bar_layout(545.0);
        assert!(!default_two_rows);
        assert!(!default_compact_replace);
        assert!((500.0..=560.0).contains(&default_w));

        let (narrow_w, narrow_two_rows, narrow_compact_replace) = find_bar_layout(380.0);
        assert!(narrow_two_rows);
        assert!(narrow_compact_replace);
        assert!(narrow_w >= 260.0);
    }

    #[test]
    fn find_and_replace_prefill_from_selection_and_toggle() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        app.doc_mut().replace(0..0, "hello\nworld");

        // Single-line selection on Ctrl+F fills query only.
        app.doc_mut().select(0..5);
        let _ = app.update(Message::Find(false));
        assert_eq!(app.search.query, "hello");
        assert_eq!(app.search.replacement, "");

        // Single-line selection with trailing newline (e.g. triple-click) strips the newline.
        app.doc_mut().select(0..6);
        let _ = app.update(Message::Find(false));
        assert_eq!(app.search.query, "hello");

        // Single-line selection on Ctrl+H fills both query and replacement.
        app.doc_mut().select(6..11);
        let _ = app.update(Message::Find(true));
        assert_eq!(app.search.query, "world");
        assert_eq!(app.search.replacement, "world");

        // Multi-line or empty selections keep previous values.
        app.doc_mut().select(0..11);
        let _ = app.update(Message::Find(true));
        assert_eq!(app.search.query, "world");
        assert_eq!(app.search.replacement, "world");

        app.doc_mut().select(0..0);
        let _ = app.update(Message::Find(false));
        assert_eq!(app.search.query, "world");
        assert_eq!(app.search.replacement, "world");

        // Expanding Replace via '>' copies query when replacement is empty, and preserves non-empty.
        app.replace_open = false;
        app.search.replacement.clear();
        let _ = app.update(Message::ToggleReplace);
        assert!(app.replace_open);
        assert_eq!(app.search.replacement, "world");

        app.replace_open = false;
        app.search.replacement = "custom".into();
        let _ = app.update(Message::ToggleReplace);
        assert_eq!(app.search.replacement, "custom");
    }

    #[test]
    fn find_bar_overlaps_top_tracks_bar_height_and_clears_below() {
        assert!(find_bar_overlaps_top(0.0, false, false, false));
        assert!(!find_bar_overlaps_top(120.0, false, false, false));
        assert!(!find_bar_overlaps_top(70.0, false, false, false));
        assert!(find_bar_overlaps_top(70.0, false, true, false));
        assert!(find_bar_overlaps_top(100.0, true, true, false));
    }

    #[test]
    fn find_bar_docks_bottom_on_top_match_and_returns_to_top_below() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path());
        let mut text = String::new();
        for i in 0..30 {
            if i > 0 {
                text.push('\n');
            }
            text.push_str("needle");
        }
        app.doc_mut().replace(0..0, &text);
        let _ = app.update(Message::Find(false));

        // Line 0 overlaps the top find bar -> dock at bottom.
        app.doc_mut().select(0..6);
        assert!(app.find_bar_should_dock_bottom());

        // Line 20 is far below the top band -> return to top.
        let line20 = 20 * "needle\n".len();
        app.doc_mut().select(line20..line20 + 6);
        assert!(!app.find_bar_should_dock_bottom());
    }
}
