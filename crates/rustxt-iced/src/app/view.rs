//! The top-level view: tab bar, menu bar, editor, status bar and dialogs.

use super::{menus::shortcut, App, Menu, Message, CAPTION, EDITOR, UI};
use crate::{
    document,
    icons::{icon, icon_soft, Icon},
    platform::bold_font,
    scrollbar,
    tab_strip::{self, TabStrip},
};
use iced::{
    widget::{
        self, button, column, container, operation, row, scrollable, space, text, text_editor,
        text_input,
    },
    Element, Fill, Task, Theme,
};
use rustxt_core::{config::TabPosition, desktop, storage::LineEnding};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const HANDLE_WIDTH: f32 = 5.0;

pub(super) fn sidebar_max_chars(sidebar_width: f32) -> usize {
    ((sidebar_width - 89.0).max(40.0) / 7.3).floor() as usize
}

fn clamp_menu_top(top: f32, natural_h: f32, window_h: f32, min_top: f32) -> (f32, f32) {
    let min_top = min_top.max(6.0);
    let max_bottom = (window_h - 8.0).max(min_top + 96.0);
    let clamped_top = if top + natural_h > max_bottom {
        (max_bottom - natural_h).max(min_top)
    } else {
        top
    };
    let max_height = (window_h - clamped_top - 8.0).max(96.0);
    (clamped_top, max_height)
}

pub(super) const EDITOR_TOP_INSET: f32 = 12.0;

pub(super) fn editor_top_offset(scroll_line: usize, scroll_vertical: f32) -> f32 {
    if scroll_line == 0 {
        (EDITOR_TOP_INSET - scroll_vertical.max(0.0)).max(0.0)
    } else {
        0.0
    }
}

pub(super) fn has_more_below(metrics: text_editor::ScrollMetrics) -> bool {
    metrics.visible_lines > 0.0
        && metrics.total_lines > metrics.visible_lines + 0.5
        && metrics.scroll_lines + metrics.visible_lines < metrics.total_lines - 0.25
}

fn left_tabs_has_more_below(tab_count: usize, viewport_height: f32, scroll_y: f32) -> bool {
    if viewport_height <= 0.0 || tab_count == 0 {
        return false;
    }
    // 6 px top + 6 px bottom padding, 34 px tab height, 4 px vertical spacing.
    let content_height = 12.0 + tab_count as f32 * 34.0 + tab_count.saturating_sub(1) as f32 * 4.0;
    content_height > viewport_height + 1.0 && scroll_y + viewport_height < content_height - 2.0
}

fn bottom_fade<'a>(
    colors: crate::style::Resolver<'a>,
    pick_bg: fn(crate::style::Colors) -> iced::Color,
) -> Element<'a, Message> {
    let fade = container(space::horizontal().width(Fill).height(8))
        .width(Fill)
        .style(move |theme| {
            let bg = pick_bg(colors.get(theme));
            let gradient = iced::gradient::Linear::new(iced::Radians(std::f32::consts::PI))
                .add_stop(0.0, bg.scale_alpha(0.0))
                .add_stop(0.5, bg.scale_alpha(0.45))
                .add_stop(0.75, bg)
                .add_stop(1.0, bg);
            container::Style {
                background: Some(iced::Background::Gradient(gradient.into())),
                ..Default::default()
            }
        });
    container(fade)
        .align_bottom(Fill)
        .width(Fill)
        .height(Fill)
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StatusBarItems {
    zoom: bool,
    chars: bool,
    words: bool,
    ending: bool,
    encoding: bool,
}

fn status_bar_items(
    available_width: f32,
    left_width: f32,
    zoom_chars: usize,
    chars_chars: usize,
    words_chars: usize,
    ending_chars: usize,
    encoding_chars: usize,
) -> StatusBarItems {
    let char_w = CAPTION * 0.58;
    let sep_w = 17.0; // 1 px divider + 2 * 8 px row spacing
    let mut remaining = available_width - 20.0 - left_width - 12.0; // padding [2, 10] + min gap

    let mut take = |cost: f32| {
        if remaining >= cost {
            remaining -= cost;
            true
        } else {
            false
        }
    };

    // Priority order (kept first; dropped in reverse when tight:
    // UTF-8 -> line ending -> words -> characters -> zoom).
    let zoom = take(sep_w + zoom_chars as f32 * char_w + 12.0);
    let chars = zoom && take(sep_w + chars_chars as f32 * char_w);
    let words = chars && take(sep_w + words_chars as f32 * char_w);
    let ending = words && take(sep_w + ending_chars as f32 * char_w + 12.0);
    let encoding = ending && take(sep_w + encoding_chars as f32 * char_w);

    StatusBarItems {
        zoom,
        chars,
        words,
        ending,
        encoding,
    }
}

impl App {
    pub(super) fn titlebar_height(&self) -> f32 {
        if cfg!(target_os = "macos")
            && self
                .config
                .window
                .title_bar
                .decorated(desktop::running_on_tiling_compositor())
        {
            29.0
        } else {
            0.0
        }
    }
    pub(super) fn update_dialogs(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Dismiss => {
                if self.tab_dragging {
                    self.tab_dragging = false;
                    return Task::none();
                }
                if self.font_picker {
                    self.font_picker = false;
                    self.font_draft = self.config.editor.font.clone();
                    return Task::none();
                }
                self.close_menus();
                self.sidebar_dragging = false;
                if self.settings_open && self.font_draft != self.config.editor.font {
                    self.config.editor.font = self.font_draft.clone();
                    let _ = self.save_settings();
                }
                self.settings_open = false;
                self.about_open = false;
                self.go_open = false;
                self.discard_id = None;
                self.error = None;
                self.quit_pending = false;
                self.find_open = false;
                return operation::focus(EDITOR);
            }
            Message::About => {
                self.close_menus();
                self.about_open = true;
            }
            Message::GoTo => {
                self.close_menus();
                self.go_open = true;
                self.go_line.clear();
                return operation::focus("go-line");
            }
            Message::GoLine(value) => self.go_line = value,
            Message::Go => {
                if let Ok(line) = self.go_line.parse::<usize>() {
                    let line = line
                        .saturating_sub(1)
                        .min(self.doc().content().line_count().saturating_sub(1));
                    let offset = document::byte_offset(
                        &self.doc().state.content,
                        text_editor::Position { line, column: 0 },
                    );
                    self.doc_mut().select(offset..offset);
                    self.go_open = false;
                    return operation::focus(EDITOR);
                }
            }
            Message::OpenLink(url) => {
                let result = webbrowser::open(&url).map_err(|e| e.to_string());
                self.report(result);
            }
            _ => unreachable!("not a dialog message"),
        }
        Task::none()
    }
    pub(super) fn view(&self) -> Element<'_, Message> {
        if self.docs.is_empty() {
            return container(text("Closing…")).into();
        }
        let colors = self.colors();
        let flat = move |theme: &Theme, status| colors.get(theme).flat(status, false);
        let menus = [
            ("File", Menu::File),
            ("Edit", Menu::Edit),
            ("View", Menu::View),
            ("Settings", Menu::Settings),
        ]
        .into_iter()
        .fold(row![].spacing(0), |menus, (label, menu)| {
            let selected = self.menu == Some(menu);
            menus.push(
                button(text(label).size(UI))
                    .padding([5, 10])
                    .on_press(Message::Menu(menu))
                    .style(move |theme, status| colors.get(theme).flat(status, selected)),
            )
        });
        let menus = container(menus)
            .padding([0, 4])
            .width(Fill)
            .height(31)
            .style(move |theme| colors.get(theme).bar());
        let doc = self.doc();
        let metrics = doc.scroll_metrics();
        let (scroll_line, scroll_vertical, _) = doc.content().scroll_position();
        let top_offset = editor_top_offset(scroll_line, scroll_vertical);
        let editor = text_editor(doc.content())
            .id(EDITOR)
            .height(Fill)
            .padding(iced::Padding {
                top: 0.0,
                right: 12.0,
                bottom: 2.0,
                left: 12.0,
            })
            .top_offset(top_offset)
            .font(self.editor_font)
            .size(self.editor_size * self.config.appearance.zoom as f32 / 100.0)
            .wrapping(if self.config.editor.word_wrap {
                text::Wrapping::WordOrGlyph
            } else {
                text::Wrapping::None
            })
            .on_action(Message::Action)
            .on_horizontal_scroll(Message::ScrollHorizontalBy)
            .style(move |theme, status| {
                let colors = colors.get(theme);
                let mut style = text_editor::default(theme, status);
                style.border = iced::Border::default();
                style.background = colors.background.into();
                style.value = colors.foreground;
                style.selection = colors.selection;
                style
            })
            .key_binding(|press| {
                shortcut(press.key.as_ref(), press.modifiers)
                    .map(text_editor::Binding::Custom)
                    .or_else(|| super::menus::editor_binding(press.key.as_ref(), press.modifiers))
                    .or_else(|| text_editor::Binding::from_key_press(press))
            });
        // Keep TextEditor inside a stable Stack + Column slot so focus state is never reset
        // across layout frames or when overlays / the horizontal scrollbar toggle.
        let mut layers = widget::stack![editor].width(Fill).height(Fill);
        if has_more_below(metrics) {
            layers = layers.push(bottom_fade(colors, |c| c.background));
        }
        if self.find_open {
            let at_bottom = self.find_bar_should_dock_bottom();
            let find_layer = container(widget::opaque(self.find_bar(at_bottom)))
                .align_right(Fill)
                .padding([8, 18]);
            let find_layer = if at_bottom {
                find_layer.align_bottom(Fill)
            } else {
                find_layer
            };
            layers = layers.push(find_layer);
        }
        let v_scrollbar = scrollbar::EditorScrollbar::new(
            scrollbar::Axis::Vertical,
            metrics.scroll_lines,
            metrics.visible_lines,
            metrics.total_lines,
            colors,
            Message::ScrollVertical,
            |lines| {
                Message::Action(text_editor::Action::Scroll {
                    lines: lines as i32,
                })
            },
        );
        let editor_with_v = row![layers, v_scrollbar].width(Fill).height(Fill);
        let mut editor_pane = column![editor_with_v].width(Fill).height(Fill);
        if !self.config.editor.word_wrap {
            let h_scrollbar = scrollbar::EditorScrollbar::new(
                scrollbar::Axis::Horizontal,
                metrics.scroll_x,
                metrics.viewport_width,
                metrics.content_width,
                colors,
                Message::ScrollHorizontal,
                Message::ScrollHorizontalBy,
            );
            let corner = container(space::horizontal())
                .width(scrollbar::TRACK_THICKNESS)
                .height(scrollbar::TRACK_THICKNESS)
                .style(move |theme| scrollbar::corner_style(colors.get(theme)));
            editor_pane = editor_pane.push(row![h_scrollbar, corner].width(Fill));
        }
        let editor: Element<'_, Message> = editor_pane.into();
        let separator = || {
            container(space::horizontal().height(1))
                .width(Fill)
                .style(move |theme| container::Style {
                    background: Some(colors.get(theme).border.scale_alpha(0.5).into()),
                    ..Default::default()
                })
        };
        let dark = self.is_dark();
        let theme_icon = if dark { Icon::Sun } else { Icon::Moon };
        let theme_hint = if dark {
            "Switch to light theme"
        } else {
            "Switch to dark theme"
        };
        let titlebar_height = self.titlebar_height();
        let custom_titlebar = titlebar_height > 0.0;
        let sidebar_width =
            super::clamped_sidebar_width(self.sidebar_width, self.window_size.width);
        let status_bar_width = match self.config.window.tab_position {
            TabPosition::Left => (self.window_size.width - sidebar_width).max(200.0),
            TabPosition::Top => self.window_size.width,
        };
        let status_bar: Option<Element<'_, Message>> = if self.config.window.status_bar {
            let cursor = doc.content().cursor().position;
            let column = doc
                .content()
                .line(cursor.line)
                .map(|l| {
                    let mut end = cursor.column.min(l.text.len());
                    while !l.text.is_char_boundary(end) {
                        end -= 1;
                    }
                    l.text[..end].chars().count()
                })
                .unwrap_or(0);
            let divider = || {
                container(space::horizontal().width(1).height(10)).style(move |theme| {
                    container::Style {
                        background: Some(colors.get(theme).border.into()),
                        ..Default::default()
                    }
                })
            };
            let status_btn = |label: String, tip: &'static str, msg: Message| {
                hint_at(
                    button(text(label).size(CAPTION).wrapping(text::Wrapping::None))
                        .padding([2, 6])
                        .style(move |theme, status| {
                            let mut style = colors.get(theme).flat(status, false);
                            if status == button::Status::Active {
                                style.text_color = colors.get(theme).foreground.scale_alpha(0.75);
                            }
                            style
                        })
                        .on_press(msg),
                    tip,
                    colors,
                    widget::tooltip::Position::Top,
                )
            };
            let ending = match doc.state.line_ending {
                LineEnding::Lf => "Unix (LF)",
                LineEnding::Crlf => "Windows (CRLF)",
            };
            let goto_tip = if cfg!(target_os = "macos") {
                "Go to line (Cmd+G)"
            } else {
                "Go to line (Ctrl+G)"
            };
            let ln_col_label = format!("Ln {}, Col {}", cursor.line + 1, column + 1);
            let words = doc.word_count();
            let chars = doc.char_count();
            let words_label = if words == 1 {
                "1 word".to_owned()
            } else {
                format!("{words} words")
            };
            let chars_label = if chars == 1 {
                "1 character".to_owned()
            } else {
                format!("{chars} characters")
            };
            let zoom_label = format!("{}%", self.config.appearance.zoom);
            let char_w = CAPTION * 0.58;
            let mut left_width = ln_col_label.chars().count() as f32 * char_w + 12.0;
            let mut left_info = row![status_btn(ln_col_label, goto_tip, Message::GoTo)]
                .spacing(6)
                .align_y(iced::Center);
            if !self.selection.is_empty() {
                if let Some(selected) = doc.state.content.get(self.selection.clone()) {
                    let sel_label = format!("({} selected)", selected.chars().count());
                    left_width += 6.0 + sel_label.chars().count() as f32 * char_w;
                    left_info = left_info
                        .push(text(sel_label).size(CAPTION).wrapping(text::Wrapping::None));
                }
            }
            let visible = status_bar_items(
                status_bar_width,
                left_width,
                zoom_label.chars().count(),
                chars_label.chars().count(),
                words_label.chars().count(),
                ending.chars().count(),
                "UTF-8".len(),
            );
            let mut status_row = row![left_info, space::horizontal()]
                .spacing(8)
                .align_y(iced::Center);
            if visible.words {
                status_row = status_row.push(divider()).push(
                    text(words_label)
                        .size(CAPTION)
                        .wrapping(text::Wrapping::None),
                );
            }
            if visible.chars {
                status_row = status_row.push(divider()).push(
                    text(chars_label)
                        .size(CAPTION)
                        .wrapping(text::Wrapping::None),
                );
            }
            if visible.zoom {
                status_row = status_row.push(divider()).push(status_btn(
                    zoom_label,
                    "Reset zoom to 100%",
                    Message::Zoom(100),
                ));
            }
            if visible.ending {
                status_row = status_row.push(divider()).push(status_btn(
                    ending.to_owned(),
                    "Click to switch line endings (LF / CRLF)",
                    Message::ToggleLineEnding,
                ));
            }
            if visible.encoding {
                status_row = status_row
                    .push(divider())
                    .push(text("UTF-8").size(CAPTION).wrapping(text::Wrapping::None));
            }
            Some(
                container(status_row)
                    .padding([2, 10])
                    .width(Fill)
                    .style(move |theme| {
                        let colors = colors.get(theme);
                        container::Style {
                            text_color: Some(colors.foreground.scale_alpha(0.75)),
                            ..colors.bar()
                        }
                    })
                    .into(),
            )
        } else {
            None
        };
        let header_btn = |svg, width: f32, height: f32, active: bool, msg: Message| {
            header_button(colors, svg, width, height, active, msg)
        };
        let mut body = match self.config.window.tab_position {
            TabPosition::Top => {
                let tabs = (0..self.docs.len()).fold(
                    TabStrip::new(
                        tab_strip::Axis::Horizontal,
                        colors,
                        Message::Select,
                        Message::ReorderTab,
                        Message::TabDragActive,
                        Message::TabScrollBy,
                    )
                    .menu_bar(self.config.window.menu_bar)
                    .spacing(4.0),
                    |tabs, index| {
                        tabs.push(
                            self.docs[index].state.id.clone(),
                            index,
                            index == self.active,
                            self.tab_item(
                                index,
                                23,
                                iced::Center.into(),
                                iced::Length::Fixed(super::documents::TOP_TAB_WIDTH),
                                37.0,
                            ),
                        )
                    },
                );
                let (overflows, _, max_scroll_x) = super::documents::top_tabs_layout(
                    self.docs.len(),
                    self.window_size.width,
                    self.config.window.menu_bar,
                );
                let tab_scroll = scrollable(tabs)
                    .id(super::TOP_TABS_SCROLL)
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::hidden(),
                    ))
                    .on_scroll(|viewport| Message::TopTabsScroll(viewport.absolute_offset().x))
                    .width(Fill)
                    .height(37);
                let scroll_btn = |kind: Icon, enabled: bool, tip: &'static str, step: i32| {
                    let svg = if enabled {
                        icon_soft(kind, 14.0, 0.55, 0.90)
                    } else {
                        icon_soft(kind, 14.0, 0.22, 0.22)
                    };
                    hint(
                        strip_button(
                            colors,
                            svg,
                            28.0,
                            false,
                            enabled.then_some(Message::TopTabsScrollStep(step)),
                        ),
                        tip,
                        colors,
                    )
                };
                let mut bar_row = row![].align_y(iced::Center).spacing(4);
                if overflows {
                    bar_row = bar_row.push(scroll_btn(
                        Icon::Left,
                        self.top_tabs_scroll_x > 1.0,
                        "Scroll tabs left",
                        -1,
                    ));
                }
                bar_row = bar_row.push(tab_scroll);
                if overflows {
                    bar_row = bar_row.push(scroll_btn(
                        Icon::Right,
                        self.top_tabs_scroll_x < max_scroll_x - 1.0,
                        "Scroll tabs right",
                        1,
                    ));
                }
                bar_row = bar_row
                    .push(hint(
                        strip_button(colors, icon(Icon::Plus), 36.0, false, Some(Message::New)),
                        "New tab",
                        colors,
                    ))
                    .push(hint(
                        strip_button(
                            colors,
                            icon_soft(theme_icon, 15.0, 0.40, 0.82),
                            30.0,
                            false,
                            Some(Message::ToggleTheme),
                        ),
                        theme_hint,
                        colors,
                    ));
                if !self.config.window.menu_bar {
                    bar_row = bar_row.push(hint(
                        strip_button(
                            colors,
                            icon_soft(
                                Icon::DotsVertical,
                                15.0,
                                if self.root_menu { 0.82 } else { 0.40 },
                                0.82,
                            ),
                            30.0,
                            self.root_menu,
                            Some(Message::RootMenu),
                        ),
                        "Menu",
                        colors,
                    ));
                }
                let tabs_layer = container(bar_row)
                    .padding(iced::Padding {
                        top: 11.0,
                        bottom: 0.0,
                        left: 6.0,
                        right: 6.0,
                    })
                    .width(Fill)
                    .height(Fill);
                let tabs = container(widget::stack![
                    container(separator())
                        .align_bottom(Fill)
                        .width(Fill)
                        .height(Fill),
                    tabs_layer
                ])
                .height(48)
                .width(Fill)
                .style(move |theme| {
                    let colors = colors.get(theme);
                    container::Style {
                        background: Some(colors.top_tab_strip_bg().into()),
                        text_color: Some(colors.foreground),
                        ..Default::default()
                    }
                });
                let mut top_body = if self.config.window.menu_bar {
                    column![tabs, menus, editor]
                } else {
                    column![tabs, editor]
                };
                if let Some(status) = status_bar {
                    top_body = top_body.push(separator()).push(status);
                }
                top_body
            }
            TabPosition::Left => {
                let reserved_right = if self.config.window.menu_bar {
                    28.0
                } else {
                    54.0
                };
                let new_tab_base = button(
                    row![
                        icon_soft(Icon::Plus, 14.0, 0.68, 0.88),
                        text("New tab")
                            .size(UI)
                            .width(Fill)
                            .align_x(iced::Left)
                            .wrapping(text::Wrapping::None),
                        space::horizontal().width(reserved_right)
                    ]
                    .height(Fill)
                    .align_y(iced::Center)
                    .spacing(8),
                )
                .width(Fill)
                .height(34)
                .padding([0, 10])
                .style(flat)
                .on_press(Message::New);
                let mut controls = row![hint(
                    header_btn(
                        icon_soft(theme_icon, 15.0, 0.40, 0.82),
                        24.0,
                        24.0,
                        false,
                        Message::ToggleTheme
                    ),
                    theme_hint,
                    colors,
                )]
                .spacing(2)
                .align_y(iced::Center);
                if !self.config.window.menu_bar {
                    controls = controls.push(hint(
                        header_btn(
                            icon_soft(
                                Icon::DotsVertical,
                                15.0,
                                if self.root_menu { 0.82 } else { 0.40 },
                                0.82,
                            ),
                            24.0,
                            24.0,
                            self.root_menu,
                            Message::RootMenu,
                        ),
                        "Menu",
                        colors,
                    ));
                }
                let right_controls = container(controls)
                    .align_right(Fill)
                    .center_y(Fill)
                    .padding([0, 6]);
                let new_tab = container(widget::stack![new_tab_base, right_controls])
                    .padding([6, 6])
                    .width(Fill);
                let max_chars = sidebar_max_chars(sidebar_width);
                let tab_list = (0..self.docs.len()).rev().fold(
                    TabStrip::new(
                        tab_strip::Axis::Vertical,
                        colors,
                        Message::Select,
                        Message::ReorderTab,
                        Message::TabDragActive,
                        Message::TabScrollBy,
                    )
                    .spacing(4.0)
                    .padding([6, 6]),
                    |tabs, index| {
                        tabs.push(
                            self.docs[index].state.id.clone(),
                            index,
                            index == self.active,
                            self.tab_item(index, max_chars, iced::Left, Fill, 34.0),
                        )
                    },
                );
                let list = scrollable(tab_list)
                    .id(super::LEFT_TABS_SCROLL)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(2).scroller_width(2),
                    ))
                    .on_scroll(|viewport| Message::SidebarScroll(viewport.absolute_offset().y))
                    .width(Fill)
                    .height(Fill);
                let list_viewport_height =
                    (self.window_size.height - titlebar_height - 47.0).max(0.0);
                let mut list_layers = widget::stack![list].width(Fill).height(Fill);
                if left_tabs_has_more_below(
                    self.docs.len(),
                    list_viewport_height,
                    self.sidebar_scroll_y,
                ) {
                    list_layers = list_layers.push(bottom_fade(colors, |c| c.chrome));
                }
                let sidebar = container(column![new_tab, separator(), list_layers])
                    .width((sidebar_width - HANDLE_WIDTH).max(1.0))
                    .height(Fill)
                    .style(move |theme| colors.get(theme).bar());
                let dragging = self.sidebar_dragging;
                let line = container(space::vertical().width(1))
                    .height(Fill)
                    .style(move |theme| {
                        let colors = colors.get(theme);
                        container::Style {
                            background: Some(
                                if dragging {
                                    colors.foreground.scale_alpha(0.35)
                                } else {
                                    colors.border.scale_alpha(0.5)
                                }
                                .into(),
                            ),
                            ..Default::default()
                        }
                    });
                let resize_handle = widget::mouse_area(
                    container(line)
                        .align_right(HANDLE_WIDTH)
                        .height(Fill)
                        .style(move |theme| colors.get(theme).bar()),
                )
                .on_press(Message::SidebarResizeStart)
                .on_double_click(Message::SidebarResizeReset)
                .interaction(iced::mouse::Interaction::ResizingHorizontally);
                let mut right_pane = if self.config.window.menu_bar {
                    column![menus, editor]
                } else {
                    column![editor]
                }
                .width(Fill)
                .height(Fill);
                if let Some(status) = status_bar {
                    right_pane = right_pane.push(separator()).push(status);
                }
                column![row![sidebar, resize_handle, right_pane]
                    .width(Fill)
                    .height(Fill)]
            }
        };
        if custom_titlebar {
            let titlebar = widget::mouse_area(
                container(
                    row![
                        text("RusTXT — ")
                            .size(13.0)
                            .font(bold_font())
                            .style(move |theme| text::Style {
                                color: Some(colors.get(theme).foreground.scale_alpha(0.88)),
                            }),
                        text(self.document_title())
                            .size(13.0)
                            .wrapping(text::Wrapping::None)
                            .style(move |theme| text::Style {
                                color: Some(colors.get(theme).foreground.scale_alpha(0.72)),
                            }),
                    ]
                    .height(Fill)
                    .align_y(iced::Center),
                )
                .padding(iced::Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 78.0,
                })
                .width(Fill)
                .height(28)
                .style(move |theme| colors.get(theme).bar()),
            )
            .on_press(Message::DragWindow)
            .on_double_click(Message::MaximizeWindow);
            body = column![titlebar, separator(), body.height(Fill).width(Fill)];
        }
        let base: Element<'_, Message> = container(body).height(Fill).width(Fill).into();
        // Always keep `base` as child 0 of a permanent root `Stack` so opening/closing
        // menus or modals never changes the widget tree shape and resets scrollables.
        let mut root = widget::stack![base].width(Fill).height(Fill);
        if let Some(error) = &self.error {
            let mut actions = row![button("Close").on_press(Message::Dismiss)].spacing(12);
            if self.quit_pending {
                actions = actions.push(
                    button("Exit anyway")
                        .on_press(Message::Quit)
                        .style(button::danger),
                );
            }
            return root
                .push(modal_overlay(
                    colors,
                    column![
                        text("Could not complete the action").size(20),
                        text(error),
                        actions
                    ]
                    .spacing(16),
                ))
                .into();
        }
        if let Some(id) = &self.discard_id {
            return root
                .push(modal_overlay(
                    colors,
                    column![
                        text("Discard this tab permanently?").size(20),
                        text("Its recovery copy will be deleted. This cannot be undone."),
                        row![
                            button("Cancel").on_press(Message::Dismiss),
                            button("Discard")
                                .on_press(Message::ConfirmDiscard(id.clone()))
                                .style(button::danger)
                        ]
                        .spacing(12)
                    ]
                    .spacing(16),
                ))
                .into();
        }
        if self.go_open {
            return root
                .push(modal_overlay(
                    colors,
                    column![
                        text("Go to line").size(20),
                        text_input("Line number", &self.go_line)
                            .id("go-line")
                            .on_input(Message::GoLine)
                            .on_submit(Message::Go),
                        row![
                            button("Cancel").on_press(Message::Dismiss),
                            button("Go").on_press(Message::Go)
                        ]
                        .spacing(12)
                    ]
                    .spacing(16),
                ))
                .into();
        }
        if self.settings_open {
            return root
                .push(widget::opaque(
                    container(self.settings_panel())
                        .padding(24)
                        .center(Fill)
                        .style(|_| container::Style {
                            background: Some(iced::Color::BLACK.scale_alpha(0.4).into()),
                            ..Default::default()
                        }),
                ))
                .into();
        }

        if self.about_open {
            return root
                .push(modal_overlay(
                    colors,
                    column![
                        text("RusTXT fork by Gabs").size(30),
                        text(format!("Version {VERSION}")),
                        text("A dead simple, recoverable plain text editor."),
                        text("Built with Rust and Iced. MIT license."),
                        row![
                            button("GitHub repository").on_press(Message::OpenLink(
                                rustxt_core::update::REPOSITORY.into(),
                            )),
                            button("View latest release").on_press(Message::OpenLink(format!(
                                "{}/releases/latest",
                                rustxt_core::update::REPOSITORY
                            ))),
                        ]
                        .spacing(12),
                        button("Close").on_press(Message::Dismiss)
                    ]
                    .spacing(16),
                ))
                .into();
        }
        if self.root_menu || self.menu.is_some() {
            root = root.push(widget::opaque(
                widget::mouse_area(container(space::vertical()).width(Fill).height(Fill))
                    .on_press(Message::CloseMenu),
            ));
            if self.root_menu {
                let (root_left, root_top) = match self.config.window.tab_position {
                    TabPosition::Left => (
                        (sidebar_width - super::menus::ROOT_MENU_WIDTH - 6.0).max(6.0),
                        titlebar_height + 42.0,
                    ),
                    TabPosition::Top => (
                        (self.window_size.width - super::menus::ROOT_MENU_WIDTH - 6.0).max(6.0),
                        titlebar_height + 46.0,
                    ),
                };
                root = root.push(container(widget::opaque(self.root_menu_panel())).padding(
                    iced::Padding {
                        top: root_top,
                        left: root_left,
                        right: 0.0,
                        bottom: 0.0,
                    },
                ));
                if let Some(menu) = self.menu {
                    let row_offset = match menu {
                        Menu::File => 0.0,
                        Menu::Edit => 32.0,
                        Menu::View => 64.0,
                        _ => 96.0,
                    };
                    let (menu_top, menu_max_h) = clamp_menu_top(
                        root_top + row_offset,
                        self.menu_natural_height(menu),
                        self.window_size.height,
                        titlebar_height + 6.0,
                    );
                    let menu_w = super::menus::menu_width(menu);
                    let menu_left = match self.config.window.tab_position {
                        TabPosition::Left => root_left + super::menus::ROOT_MENU_WIDTH - 2.0,
                        TabPosition::Top => (root_left - menu_w + 2.0).max(6.0),
                    };
                    root = root.push(
                        container(widget::opaque(self.menu_panel(menu, menu_max_h))).padding(
                            iced::Padding {
                                top: menu_top,
                                left: menu_left,
                                right: 0.0,
                                bottom: 0.0,
                            },
                        ),
                    );
                    if let Some(submenu) = self.submenu {
                        let sub_top = match submenu {
                            Menu::Recent => menu_top + 70.0,
                            _ => menu_top,
                        };
                        let (sub_y, sub_max_h) = clamp_menu_top(
                            sub_top,
                            self.menu_natural_height(submenu),
                            self.window_size.height,
                            titlebar_height + 6.0,
                        );
                        let sub_w = super::menus::menu_width(submenu);
                        let sub_x = match self.config.window.tab_position {
                            TabPosition::Left => menu_left + menu_w - 2.0,
                            TabPosition::Top => (menu_left - sub_w + 2.0).max(6.0),
                        };
                        root = root.push(
                            container(widget::opaque(self.menu_panel(submenu, sub_max_h))).padding(
                                iced::Padding {
                                    top: sub_y,
                                    left: sub_x,
                                    right: 0.0,
                                    bottom: 0.0,
                                },
                            ),
                        );
                    }
                }
            } else if let Some(menu) = self.menu {
                let (menu_left_offset, menu_top) = match self.config.window.tab_position {
                    TabPosition::Top => (0.0, titlebar_height + 79.0),
                    TabPosition::Left => (sidebar_width, titlebar_height + 31.0),
                };
                let left = menu_left_offset
                    + match menu {
                        Menu::File => 4.0,
                        Menu::Edit => 50.0,
                        Menu::View => 97.0,
                        _ => 151.0,
                    };
                let menu_max_h = (self.window_size.height - menu_top - 8.0).max(96.0);
                root = root.push(
                    container(widget::opaque(self.menu_panel(menu, menu_max_h))).padding(
                        iced::Padding {
                            top: menu_top,
                            left,
                            right: 0.0,
                            bottom: 0.0,
                        },
                    ),
                );
                if let Some(submenu) = self.submenu {
                    let x = left + super::menus::menu_width(menu) - 2.0;
                    let sub_top = match submenu {
                        Menu::Recent => menu_top + 70.0,
                        _ => menu_top,
                    };
                    let (y, sub_max_h) = clamp_menu_top(
                        sub_top,
                        self.menu_natural_height(submenu),
                        self.window_size.height,
                        titlebar_height + 6.0,
                    );
                    root = root.push(
                        container(widget::opaque(self.menu_panel(submenu, sub_max_h))).padding(
                            iced::Padding {
                                top: y,
                                left: x,
                                right: 0.0,
                                bottom: 0.0,
                            },
                        ),
                    );
                }
            }
        }

        root.into()
    }
    fn tab_item(
        &self,
        index: usize,
        max_chars: usize,
        align: iced::alignment::Horizontal,
        width: iced::Length,
        height: f32,
    ) -> Element<'_, Message> {
        const SLOT_SIZE: f32 = 14.0;
        const DOT_SIZE: f32 = 8.0;
        let colors = self.colors();
        let flat = move |theme: &Theme, status| colors.get(theme).flat(status, false);
        let doc = &self.docs[index];
        let selected = index == self.active;
        let dot = container(
            container(space::horizontal().width(DOT_SIZE).height(DOT_SIZE)).style(move |theme| {
                container::Style {
                    background: doc.state.dirty.then(|| colors.get(theme).foreground.into()),
                    border: iced::Border {
                        radius: (DOT_SIZE / 2.0).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }),
        )
        .width(SLOT_SIZE)
        .height(SLOT_SIZE)
        .center(SLOT_SIZE);
        let label = doc.state.display_title();
        let title = super::truncate_label(label, max_chars);
        let tooltip = if doc.state.file_path.is_some() {
            doc.state.title.clone()
        } else {
            super::truncate_label(label, 60)
        };
        let base = container(
            row![
                dot,
                text(title)
                    .size(UI)
                    .width(Fill)
                    .align_x(align)
                    .wrapping(text::Wrapping::None),
                space::horizontal().width(22)
            ]
            .height(Fill)
            .align_y(iced::Center)
            .spacing(8),
        )
        .padding([0, 10])
        .width(width)
        .height(height);
        let close = container(
            button(container(icon(Icon::Close)).center(Fill))
                .width(24)
                .height(24)
                .padding(0)
                .style(flat)
                .on_press(Message::Close(index)),
        )
        .align_right(Fill)
        .center_y(Fill)
        .padding([0, 6]);
        let tab: Element<'_, Message> = if selected {
            widget::stack![base, close].into()
        } else {
            widget::hover(base, close)
        };
        hint(
            widget::mouse_area(tab).on_middle_press(Message::Close(index)),
            tooltip,
            colors,
        )
    }
}

fn header_button<'a>(
    colors: crate::style::Resolver<'a>,
    svg: iced::widget::Svg<'a>,
    width: f32,
    height: f32,
    active: bool,
    msg: Message,
) -> Element<'a, Message> {
    button(container(svg).center(Fill))
        .width(width)
        .height(height)
        .padding(0)
        .style(move |theme, status| colors.get(theme).flat(status, active))
        .on_press(msg)
        .into()
}

fn strip_button<'a>(
    colors: crate::style::Resolver<'a>,
    svg: iced::widget::Svg<'a>,
    width: f32,
    active: bool,
    msg: Option<Message>,
) -> Element<'a, Message> {
    button(container(svg).center(Fill))
        .width(width)
        .height(34)
        .padding(0)
        .style(move |theme, status| colors.get(theme).strip_button(status, active))
        .on_press_maybe(msg)
        .into()
}

pub(super) fn hint<'a>(
    control: impl Into<Element<'a, Message>>,
    description: impl text::IntoFragment<'a>,
    colors: crate::style::Resolver<'a>,
) -> Element<'a, Message> {
    hint_at(
        control,
        description,
        colors,
        widget::tooltip::Position::Bottom,
    )
}

pub(super) fn hint_at<'a>(
    control: impl Into<Element<'a, Message>>,
    description: impl text::IntoFragment<'a>,
    colors: crate::style::Resolver<'a>,
    position: widget::tooltip::Position,
) -> Element<'a, Message> {
    widget::tooltip(control, text(description).size(UI), position)
        .delay(Duration::from_millis(450))
        .gap(6)
        .padding(8)
        .style(move |theme| colors.get(theme).tooltip())
        .into()
}

fn modal_overlay<'a>(
    colors: crate::style::Resolver<'a>,
    contents: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    widget::opaque(
        container(
            container(contents)
                .padding(24)
                .width(520)
                .style(move |theme| colors.get(theme).panel()),
        )
        .center(Fill)
        .style(|_| container::Style {
            background: Some(iced::Color::BLACK.scale_alpha(0.4).into()),
            ..Default::default()
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottom_fade_only_shows_when_more_content_lies_below() {
        let pre_layout = text_editor::ScrollMetrics {
            scroll_lines: 0.0,
            total_lines: 1.0,
            visible_lines: 0.0,
            ..Default::default()
        };
        assert!(!has_more_below(pre_layout));

        let short = text_editor::ScrollMetrics {
            scroll_lines: 0.0,
            total_lines: 10.0,
            visible_lines: 30.0,
            ..Default::default()
        };
        assert!(!has_more_below(short));

        let top = text_editor::ScrollMetrics {
            scroll_lines: 0.0,
            total_lines: 100.0,
            visible_lines: 30.0,
            ..Default::default()
        };
        assert!(has_more_below(top));

        let bottom = text_editor::ScrollMetrics {
            scroll_lines: 70.0,
            total_lines: 100.0,
            visible_lines: 30.0,
            ..Default::default()
        };
        assert!(!has_more_below(bottom));
    }

    #[test]
    fn status_bar_progressively_hides_lower_priority_items_when_narrow() {
        let all = status_bar_items(560.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            all,
            StatusBarItems {
                zoom: true,
                chars: true,
                words: true,
                ending: true,
                encoding: true,
            }
        );

        let no_encoding = status_bar_items(485.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            no_encoding,
            StatusBarItems {
                zoom: true,
                chars: true,
                words: true,
                ending: true,
                encoding: false,
            }
        );

        let no_ending = status_bar_items(400.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            no_ending,
            StatusBarItems {
                zoom: true,
                chars: true,
                words: true,
                ending: false,
                encoding: false,
            }
        );

        let no_words = status_bar_items(310.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            no_words,
            StatusBarItems {
                zoom: true,
                chars: true,
                words: false,
                ending: false,
                encoding: false,
            }
        );

        let zoom_only = status_bar_items(190.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            zoom_only,
            StatusBarItems {
                zoom: true,
                chars: false,
                words: false,
                ending: false,
                encoding: false,
            }
        );

        let minimal = status_bar_items(140.0, 90.0, 4, 14, 9, 9, 5);
        assert_eq!(
            minimal,
            StatusBarItems {
                zoom: false,
                chars: false,
                words: false,
                ending: false,
                encoding: false,
            }
        );
    }

    #[test]
    fn left_tabs_bottom_fade_tracks_overflow_and_scroll_position() {
        assert!(!left_tabs_has_more_below(4, 400.0, 0.0));
        assert!(!left_tabs_has_more_below(20, 0.0, 0.0));
        assert!(left_tabs_has_more_below(20, 400.0, 0.0));
        // 12 + 20 * 34 + 19 * 4 = 768.0 content height; scrolled to bottom at 368.0.
        assert!(!left_tabs_has_more_below(20, 400.0, 368.0));
    }

    #[test]
    fn clamp_menu_top_keeps_menus_inside_short_window() {
        assert_eq!(clamp_menu_top(46.0, 200.0, 540.0, 6.0), (46.0, 486.0));
        // Short 300 px window shifts a 240 px submenu upward to keep items visible.
        let (top, max_h) = clamp_menu_top(140.0, 240.0, 300.0, 6.0);
        assert_eq!(top, 52.0);
        assert_eq!(max_h, 240.0);
        // Very short 180 px window clamps top at min_top and caps max_height to fit.
        let (top, max_h) = clamp_menu_top(100.0, 300.0, 180.0, 6.0);
        assert_eq!(top, 6.0);
        assert_eq!(max_h, 166.0);
    }

    #[test]
    fn editor_top_offset_applies_at_top_and_collapses_when_scrolled() {
        assert_eq!(editor_top_offset(0, -76.0), EDITOR_TOP_INSET);
        assert_eq!(editor_top_offset(0, 0.0), EDITOR_TOP_INSET);
        assert_eq!(editor_top_offset(0, 5.0), EDITOR_TOP_INSET - 5.0);
        assert_eq!(editor_top_offset(0, 12.0), 0.0);
        assert_eq!(editor_top_offset(1, 0.0), 0.0);
    }
}
