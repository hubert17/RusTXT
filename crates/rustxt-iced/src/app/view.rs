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

pub(super) fn has_more_below(metrics: text_editor::ScrollMetrics) -> bool {
    metrics.visible_lines > 0.0
        && metrics.total_lines > metrics.visible_lines + 0.5
        && metrics.scroll_lines + metrics.visible_lines < metrics.total_lines - 0.25
}

impl App {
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
        let editor = text_editor(doc.content())
            .id(EDITOR)
            .height(Fill)
            .padding(iced::Padding {
                top: 8.0,
                right: 12.0,
                bottom: 2.0,
                left: 12.0,
            })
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
            let fade = container(space::horizontal().width(Fill).height(8))
                .width(Fill)
                .style(move |theme| {
                    let bg = colors.get(theme).background;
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
            layers = layers.push(container(fade).align_bottom(Fill).width(Fill).height(Fill));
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
        let sidebar_width =
            super::clamped_sidebar_width(self.sidebar_width, self.window_size.width);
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
                    .spacing(4.0),
                    |tabs, index| {
                        tabs.push(
                            self.docs[index].state.id.clone(),
                            index,
                            index == self.active,
                            self.tab_item(
                                index,
                                14.0,
                                14.0,
                                23,
                                iced::Center.into(),
                                iced::Length::Fixed(216.0),
                            ),
                        )
                    },
                );
                let mut bar_row = row![
                    scrollable(tabs)
                        .id(super::TOP_TABS_SCROLL)
                        .direction(scrollable::Direction::Horizontal(
                            scrollable::Scrollbar::new().width(2).scroller_width(2)
                        ))
                        .width(Fill)
                        .height(34),
                    hint(
                        header_btn(icon(Icon::Plus), 36.0, 34.0, false, Message::New),
                        "New tab",
                        colors,
                    ),
                    hint(
                        header_btn(
                            icon_soft(theme_icon, 15.0, 0.40, 0.82),
                            30.0,
                            34.0,
                            false,
                            Message::ToggleTheme
                        ),
                        theme_hint,
                        colors,
                    )
                ]
                .align_y(iced::Center)
                .spacing(4);
                if !self.config.window.menu_bar {
                    bar_row = bar_row.push(hint(
                        header_btn(
                            icon_soft(
                                Icon::DotsVertical,
                                15.0,
                                if self.root_menu { 0.82 } else { 0.40 },
                                0.82,
                            ),
                            30.0,
                            34.0,
                            self.root_menu,
                            Message::RootMenu,
                        ),
                        "Menu",
                        colors,
                    ));
                }
                let tabs = container(bar_row)
                    .padding(iced::Padding {
                        top: 7.0,
                        bottom: 6.0,
                        left: 6.0,
                        right: 6.0,
                    })
                    .height(47)
                    .width(Fill)
                    .style(move |theme| colors.get(theme).bar());
                if self.config.window.menu_bar {
                    column![tabs, separator(), menus, editor]
                } else {
                    column![tabs, separator(), editor]
                }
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
                            self.tab_item(index, 14.0, 8.0, max_chars, iced::Left, Fill),
                        )
                    },
                );
                let list = scrollable(tab_list)
                    .id(super::LEFT_TABS_SCROLL)
                    .direction(scrollable::Direction::Vertical(
                        scrollable::Scrollbar::new().width(2).scroller_width(2),
                    ))
                    .width(Fill)
                    .height(Fill);
                let sidebar = container(column![new_tab, separator(), list])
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
                let right_pane = if self.config.window.menu_bar {
                    column![menus, editor]
                } else {
                    column![editor]
                }
                .width(Fill)
                .height(Fill);
                column![row![sidebar, resize_handle, right_pane]
                    .width(Fill)
                    .height(Fill)]
            }
        };
        if self.config.window.status_bar {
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
            let mut left_info = row![status_btn(
                format!("Ln {}, Col {}", cursor.line + 1, column + 1),
                goto_tip,
                Message::GoTo,
            )]
            .spacing(6)
            .align_y(iced::Center);
            if !self.selection.is_empty() {
                if let Some(selected) = doc.state.content.get(self.selection.clone()) {
                    let sel_chars = selected.chars().count();
                    left_info =
                        left_info.push(text(format!("({sel_chars} selected)")).size(CAPTION));
                }
            }
            body = body.push(separator()).push(
                container(
                    row![
                        left_info,
                        space::horizontal(),
                        divider(),
                        text(words_label).size(CAPTION),
                        divider(),
                        text(chars_label).size(CAPTION),
                        divider(),
                        status_btn(
                            format!("{}%", self.config.appearance.zoom),
                            "Reset zoom to 100%",
                            Message::Zoom(100),
                        ),
                        divider(),
                        status_btn(
                            ending.to_owned(),
                            "Click to switch line endings (LF / CRLF)",
                            Message::ToggleLineEnding,
                        ),
                        divider(),
                        text("UTF-8").size(CAPTION)
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .padding([2, 10])
                .width(Fill)
                .style(move |theme| {
                    let colors = colors.get(theme);
                    container::Style {
                        text_color: Some(colors.foreground.scale_alpha(0.75)),
                        ..colors.bar()
                    }
                }),
            );
        }
        let custom_titlebar = cfg!(target_os = "macos")
            && self
                .config
                .window
                .title_bar
                .decorated(desktop::running_on_tiling_compositor());
        let titlebar_height = if custom_titlebar { 29.0 } else { 0.0 };
        if custom_titlebar {
            let titlebar = widget::mouse_area(
                container(
                    row![
                        text("RusTXT Gabs — ")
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
        if let Some(error) = &self.error {
            let mut actions = row![button("Close").on_press(Message::Dismiss)].spacing(12);
            if self.quit_pending {
                actions = actions.push(
                    button("Exit anyway")
                        .on_press(Message::Quit)
                        .style(button::danger),
                );
            }
            return modal(
                base,
                colors,
                column![
                    text("Could not complete the action").size(20),
                    text(error),
                    actions
                ]
                .spacing(16),
            );
        }
        if let Some(id) = &self.discard_id {
            return modal(
                base,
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
            );
        }
        if self.go_open {
            return modal(
                base,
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
            );
        }
        if self.settings_open {
            return widget::stack![
                base,
                widget::opaque(
                    container(self.settings_panel())
                        .padding(24)
                        .center(Fill)
                        .style(|_| {
                            container::Style {
                                background: Some(iced::Color::BLACK.scale_alpha(0.4).into()),
                                ..Default::default()
                            }
                        })
                )
            ]
            .into();
        }

        if self.about_open {
            return modal(
                base,
                colors,
                column![
                    text("RusTXT Gabs").size(30),
                    text(format!("Version {VERSION}")),
                    text("A dead simple, recoverable plain text editor."),
                    text("Built with Rust and Iced. MIT license."),
                    row![
                        button("GitHub repository")
                            .on_press(Message::OpenLink(rustxt_core::update::REPOSITORY.into())),
                        button("View latest release").on_press(Message::OpenLink(format!(
                            "{}/releases/latest",
                            rustxt_core::update::REPOSITORY
                        ))),
                    ]
                    .spacing(12),
                    button("Close").on_press(Message::Dismiss)
                ]
                .spacing(16),
            );
        }
        if self.root_menu || self.menu.is_some() {
            let mut layers = widget::stack![
                base,
                widget::opaque(
                    widget::mouse_area(container(space::vertical()).width(Fill).height(Fill))
                        .on_press(Message::CloseMenu)
                )
            ];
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
                layers = layers.push(container(widget::opaque(self.root_menu_panel())).padding(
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
                    let menu_top = root_top + row_offset;
                    let menu_w = super::menus::menu_width(menu);
                    let menu_left = match self.config.window.tab_position {
                        TabPosition::Left => root_left + super::menus::ROOT_MENU_WIDTH - 2.0,
                        TabPosition::Top => (root_left - menu_w + 2.0).max(6.0),
                    };
                    layers = layers.push(container(widget::opaque(self.menu_panel(menu))).padding(
                        iced::Padding {
                            top: menu_top,
                            left: menu_left,
                            right: 0.0,
                            bottom: 0.0,
                        },
                    ));
                    if let Some(submenu) = self.submenu {
                        let sub_y = match submenu {
                            Menu::Recent => menu_top + 70.0,
                            _ => menu_top,
                        };
                        let sub_w = super::menus::menu_width(submenu);
                        let sub_x = match self.config.window.tab_position {
                            TabPosition::Left => menu_left + menu_w - 2.0,
                            TabPosition::Top => (menu_left - sub_w + 2.0).max(6.0),
                        };
                        layers = layers.push(
                            container(widget::opaque(self.menu_panel(submenu))).padding(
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
                layers = layers.push(container(widget::opaque(self.menu_panel(menu))).padding(
                    iced::Padding {
                        top: menu_top,
                        left,
                        right: 0.0,
                        bottom: 0.0,
                    },
                ));
                if let Some(submenu) = self.submenu {
                    let x = left + super::menus::menu_width(menu) - 2.0;
                    let y = match submenu {
                        Menu::Recent => menu_top + 70.0,
                        _ => menu_top,
                    };
                    layers =
                        layers.push(container(widget::opaque(self.menu_panel(submenu))).padding(
                            iced::Padding {
                                top: y,
                                left: x,
                                right: 0.0,
                                bottom: 0.0,
                            },
                        ));
                }
            }
            return layers.into();
        }

        base
    }
    fn tab_item(
        &self,
        index: usize,
        slot_size: f32,
        dot_size: f32,
        max_chars: usize,
        align: iced::alignment::Horizontal,
        width: iced::Length,
    ) -> Element<'_, Message> {
        let colors = self.colors();
        let flat = move |theme: &Theme, status| colors.get(theme).flat(status, false);
        let doc = &self.docs[index];
        let selected = index == self.active;
        let dot = container(
            container(space::horizontal().width(dot_size).height(dot_size)).style(move |theme| {
                container::Style {
                    background: doc.state.dirty.then(|| colors.get(theme).foreground.into()),
                    border: iced::Border {
                        radius: (dot_size / 2.0).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }),
        )
        .width(slot_size)
        .height(slot_size)
        .center(slot_size);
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
        .height(34)
        .style(move |theme| container::Style {
            text_color: Some(colors.get(theme).foreground),
            ..Default::default()
        });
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

fn modal<'a>(
    base: Element<'a, Message>,
    colors: crate::style::Resolver<'a>,
    contents: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    widget::stack![
        base,
        widget::opaque(
            container(
                container(contents)
                    .padding(24)
                    .width(520)
                    .style(move |theme| colors.get(theme).panel())
            )
            .center(Fill)
            .style(|_| container::Style {
                background: Some(iced::Color::BLACK.scale_alpha(0.4).into()),
                ..Default::default()
            })
        )
    ]
    .into()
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
}
