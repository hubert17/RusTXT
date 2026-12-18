//! Menu bar panels, their entry tables and keyboard shortcuts.

use super::{App, Menu, Message, EDITOR, UI};
use crate::icons::{icon, Icon};
use iced::{
    keyboard::{self, key::Named, Key},
    widget::{self, button, column, container, operation, row, space, text},
    Element, Fill, Task,
};

pub(super) const ROOT_MENU_WIDTH: f32 = 152.0;

pub(super) fn menu_width(menu: Menu) -> f32 {
    match menu {
        Menu::File => 284.0,
        Menu::Edit => 224.0,
        Menu::View => 176.0,
        Menu::Settings => 212.0,
        _ => 300.0,
    }
}

impl App {
    pub(super) fn update_menus(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CloseMenu => {
                self.close_menus();
                return operation::focus(EDITOR);
            }
            Message::Submenu(menu) => self.submenu = menu,
            Message::RootMenu => {
                if self.root_menu {
                    self.close_menus();
                } else {
                    self.root_menu = true;
                    self.menu = None;
                    self.submenu = None;
                }
            }
            Message::HoverMenu(menu) => {
                if self.root_menu && self.menu != Some(menu) {
                    self.menu = Some(menu);
                    self.submenu = None;
                }
            }
            Message::Menu(menu) => {
                if self.menu == Some(menu) {
                    self.close_menus();
                } else {
                    self.root_menu = !self.config.window.menu_bar;
                    self.menu = Some(menu);
                    self.submenu = None;
                }
            }
            _ => unreachable!("not a menu message"),
        }
        Task::none()
    }
    pub(super) fn root_menu_panel(&self) -> Element<'_, Message> {
        let colors = self.colors();
        let sections = [
            ("File", Menu::File),
            ("Edit", Menu::Edit),
            ("View", Menu::View),
            ("Settings", Menu::Settings),
        ];
        let mut items = column![];
        for (label, section) in sections {
            let selected = self.menu == Some(section);
            let item = button(
                row![
                    text(label)
                        .size(UI)
                        .line_height(iced::Pixels(18.0))
                        .wrapping(text::Wrapping::None),
                    space::horizontal(),
                    icon(Icon::Right)
                ]
                .spacing(8)
                .align_y(iced::Center),
            )
            .width(Fill)
            .height(32)
            .padding([7, 12])
            .on_press(Message::HoverMenu(section))
            .style(move |theme, status| {
                let mut style = colors.get(theme).flat(status, selected);
                style.border.radius = 4.0.into();
                style
            });
            items = items.push(widget::mouse_area(item).on_enter(Message::HoverMenu(section)));
        }
        container(items)
            .padding(6)
            .width(ROOT_MENU_WIDTH)
            .style(move |theme| {
                let colors = colors.get(theme);
                container::Style {
                    border: iced::Border {
                        color: colors.foreground.scale_alpha(0.2),
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..colors.panel()
                }
            })
            .into()
    }
    fn menu_entries(&self, menu: Menu) -> Vec<(&str, &'static str, Message)> {
        match menu {
            Menu::File => vec![
                ("New tab", "Ctrl+N", Message::New),
                ("Open…", "Ctrl+O", Message::Open),
                ("Recently closed", "", Message::Submenu(Some(Menu::Recent))),
                ("", "", Message::CloseMenu),
                ("Save", "Ctrl+S", Message::Save(false)),
                ("Save as…", "Shift+Ctrl+S", Message::Save(true)),
                ("Save all", "Ctrl+Alt+S", Message::SaveAll),
                ("", "", Message::CloseMenu),
                ("Print…", "Ctrl+P", Message::Print),
                ("", "", Message::CloseMenu),
                ("Close tab", "Ctrl+W", Message::Close(self.active)),
                ("Discard changes and close", "", Message::Discard),
                ("Reopen closed tab", "Shift+Ctrl+T", Message::ReopenLast),
                ("", "", Message::CloseMenu),
                ("Exit", "Shift+Ctrl+W", Message::Quit),
            ],
            Menu::Edit => vec![
                ("Undo", "Ctrl+Z", Message::Undo(false)),
                ("Redo", "Ctrl+Y", Message::Undo(true)),
                ("", "", Message::CloseMenu),
                ("Cut", "Ctrl+X", Message::Copy(true)),
                ("Copy", "Ctrl+C", Message::Copy(false)),
                ("Paste", "Ctrl+V", Message::Paste),
                ("Delete", "Delete", Message::Delete),
                ("", "", Message::CloseMenu),
                ("Find…", "Ctrl+F", Message::Find(false)),
                ("Find next", "F3", Message::FindNext(false)),
                ("Find previous", "Shift+F3", Message::FindNext(true)),
                ("Replace…", "Ctrl+H", Message::Find(true)),
                ("Go to…", "Ctrl+G", Message::GoTo),
                ("", "", Message::CloseMenu),
                ("Select all", "Ctrl+A", Message::SelectAll),
                ("Time/Date", "F5", Message::Date),
            ],
            Menu::View => vec![
                ("Zoom", "", Message::Submenu(Some(Menu::Zoom))),
                ("", "", Message::CloseMenu),
                (
                    "Status bar",
                    "",
                    Message::Status(!self.config.window.status_bar),
                ),
                (
                    "Word wrap",
                    "",
                    Message::Wrap(!self.config.editor.word_wrap),
                ),
            ],
            Menu::Settings => vec![
                ("Settings…", "Ctrl+,", Message::Settings),
                ("", "", Message::CloseMenu),
                ("About RusTXT", "", Message::About),
            ],
            Menu::Zoom => vec![
                ("Zoom in", "Ctrl++", Message::ZoomBy(10)),
                ("Zoom out", "Ctrl+-", Message::ZoomBy(-10)),
                ("Restore default zoom", "Ctrl+0", Message::Zoom(100)),
            ],
            Menu::Recent => self
                .closed
                .iter()
                .map(|closed| {
                    (
                        closed.title.as_str(),
                        "",
                        Message::Reopen(closed.id.clone()),
                    )
                })
                .collect(),
        }
    }
    pub(super) fn menu_natural_height(&self, menu: Menu) -> f32 {
        match menu {
            Menu::File => 12.0 + 11.0 * 32.0 + 4.0 * 13.0,
            Menu::Edit => 12.0 + 13.0 * 32.0 + 3.0 * 13.0,
            Menu::View => 12.0 + 3.0 * 32.0 + 1.0 * 13.0,
            Menu::Settings => 12.0 + 2.0 * 32.0 + 1.0 * 13.0,
            Menu::Zoom => 12.0 + 3.0 * 32.0,
            Menu::Recent => {
                if self.closed.is_empty() {
                    36.0
                } else {
                    12.0 + self.closed.len() as f32 * 32.0
                }
            }
        }
    }
    pub(super) fn menu_panel(&self, menu: Menu, max_height: f32) -> Element<'_, Message> {
        let colors = self.colors();
        let doc = self.doc();
        let entries = self.menu_entries(menu);
        let mut items = column![];
        for (name, shortcut, message) in entries {
            if name.is_empty() {
                items = items.push(
                    container(container(space::horizontal().height(1)).width(Fill).style(
                        move |theme| container::Style {
                            background: Some(colors.get(theme).foreground.scale_alpha(0.15).into()),
                            ..Default::default()
                        },
                    ))
                    .padding([6, 0]),
                );
                continue;
            }
            let enabled = match &message {
                Message::Undo(false) => doc.can_undo(),
                Message::Undo(true) => doc.can_redo(),
                Message::Copy(_) | Message::Delete => !self.selection.is_empty(),
                Message::ReopenLast | Message::Submenu(Some(Menu::Recent)) => {
                    !self.closed.is_empty()
                }
                _ => true,
            };
            let mut contents = row![].spacing(8).align_y(iced::Center);
            if menu == Menu::View {
                let checked = match message {
                    Message::Status(_) => self.config.window.status_bar,
                    Message::Wrap(_) => self.config.editor.word_wrap,
                    _ => false,
                };
                let check: Element<'_, Message> = if checked {
                    icon(Icon::Check).into()
                } else {
                    space::horizontal().width(16).into()
                };
                contents = contents.push(check);
            }
            let label = if menu == Menu::Recent {
                super::truncate_label(name, 34)
            } else {
                name.to_owned()
            };
            contents = contents
                .push(
                    text(label)
                        .size(UI)
                        .line_height(iced::Pixels(18.0))
                        .wrapping(text::Wrapping::None),
                )
                .push(space::horizontal());
            if matches!(message, Message::Submenu(_)) {
                contents = contents.push(icon(Icon::Right));
            } else if !shortcut.is_empty() {
                contents = contents.push(
                    text(if cfg!(target_os = "macos") {
                        shortcut.replace("Ctrl", "Cmd").replace("Alt", "Option")
                    } else {
                        shortcut.into()
                    })
                    .size(UI)
                    .line_height(iced::Pixels(18.0))
                    .wrapping(text::Wrapping::None)
                    .style(move |theme| text::Style {
                        color: Some(colors.get(theme).foreground.scale_alpha(0.55)),
                    }),
                );
            }
            let submenu = if let Message::Submenu(value) = message {
                value
            } else {
                None
            };
            let selected = submenu.is_some() && self.submenu == submenu;
            let item = button(contents)
                .width(Fill)
                .height(32)
                .padding([7, 12])
                .on_press_maybe(enabled.then_some(message))
                .style(move |theme, status| {
                    let mut style = colors.get(theme).flat(status, selected);
                    if status == button::Status::Disabled {
                        style.text_color = colors.get(theme).foreground.scale_alpha(0.5);
                    }
                    style.border.radius = 4.0.into();
                    style
                });
            let item: Element<'_, Message> = if matches!(menu, Menu::Zoom | Menu::Recent) {
                item.into()
            } else {
                widget::mouse_area(item)
                    .on_enter(Message::Submenu(if enabled { submenu } else { None }))
                    .into()
            };
            items = items.push(item);
        }
        if menu == Menu::Recent && self.closed.is_empty() {
            items = items.push(text("No recently closed tabs").size(UI));
        }
        let list = widget::scrollable(items)
            .direction(widget::scrollable::Direction::Vertical(
                widget::scrollable::Scrollbar::new()
                    .width(4)
                    .scroller_width(4),
            ))
            .height(iced::Length::Shrink);
        container(list)
            .padding(6)
            .width(menu_width(menu))
            .max_height(max_height)
            .style(move |theme| {
                let colors = colors.get(theme);
                container::Style {
                    border: iced::Border {
                        color: colors.foreground.scale_alpha(0.2),
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..colors.panel()
                }
            })
            .into()
    }
}

/// Editor-level bindings that Iced does not provide by default: Tab inserts a
/// tab character instead of moving keyboard focus, as in any plain text editor.
pub(super) fn editor_binding(
    key: Key<&str>,
    modifiers: keyboard::Modifiers,
) -> Option<iced::widget::text_editor::Binding<Message>> {
    match key {
        Key::Named(Named::Tab) if !modifiers.command() && !modifiers.alt() => {
            Some(iced::widget::text_editor::Binding::Insert('\t'))
        }
        _ => None,
    }
}

pub(super) fn shortcut(key: Key<&str>, modifiers: keyboard::Modifiers) -> Option<Message> {
    if modifiers.command() {
        if let Key::Character(character) = key {
            let lower = character.to_lowercase();
            if modifiers.alt() {
                return (lower == "s").then_some(Message::SaveAll);
            }
            return match lower.as_str() {
                "n" => Some(Message::New),
                "t" => Some(if modifiers.shift() {
                    Message::ReopenLast
                } else {
                    Message::New
                }),
                "o" => Some(Message::Open),
                "s" => Some(Message::Save(modifiers.shift())),
                "w" => Some(if modifiers.shift() {
                    Message::Quit
                } else {
                    Message::CloseActive
                }),
                "q" => Some(Message::Quit),
                "f" => Some(Message::Find(false)),
                "h" => Some(Message::Find(true)),
                "g" => Some(Message::GoTo),
                "z" => Some(Message::Undo(modifiers.shift())),
                "y" => Some(Message::Undo(true)),
                "p" => Some(Message::Print),
                "," => Some(Message::Settings),
                "+" | "=" => Some(Message::ZoomBy(10)),
                "-" => Some(Message::ZoomBy(-10)),
                "0" => Some(Message::Zoom(100)),
                _ => None,
            };
        }
    }
    match key {
        Key::Named(Named::F3) => Some(Message::FindNext(modifiers.shift())),
        Key::Named(Named::F5) => Some(Message::Date),
        Key::Named(Named::F10) if !cfg!(target_os = "macos") => Some(Message::Menu(Menu::File)),
        Key::Named(Named::Tab) if modifiers.control() => Some(Message::NextTab(modifiers.shift())),
        Key::Named(Named::PageUp) if modifiers.control() => Some(Message::NextTab(true)),
        Key::Named(Named::PageDown) if modifiers.control() => Some(Message::NextTab(false)),
        Key::Character(character)
            if !cfg!(target_os = "macos")
                && modifiers.alt()
                && !modifiers.command()
                && !modifiers.control() =>
        {
            match character.to_lowercase().as_str() {
                "f" => Some(Message::Menu(Menu::File)),
                "e" => Some(Message::Menu(Menu::Edit)),
                "v" => Some(Message::Menu(Menu::View)),
                "s" => Some(Message::Menu(Menu::Settings)),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_inserts_a_tab_character() {
        use iced::widget::text_editor::Binding;
        assert!(matches!(
            editor_binding(Key::Named(Named::Tab), keyboard::Modifiers::empty()),
            Some(Binding::Insert('\t'))
        ));
        assert!(matches!(
            editor_binding(Key::Named(Named::Tab), keyboard::Modifiers::SHIFT),
            Some(Binding::Insert('\t'))
        ));
        assert!(editor_binding(Key::Named(Named::Tab), keyboard::Modifiers::COMMAND).is_none());
    }

    #[test]
    fn shortcuts_map_quit_and_find_next() {
        assert!(matches!(
            shortcut(Key::Character("q"), keyboard::Modifiers::COMMAND),
            Some(Message::Quit)
        ));
        assert!(matches!(
            shortcut(Key::Named(Named::F3), keyboard::Modifiers::SHIFT),
            Some(Message::FindNext(true))
        ));
        assert!(matches!(
            shortcut(Key::Named(Named::PageUp), keyboard::Modifiers::CTRL),
            Some(Message::NextTab(true))
        ));
        assert!(matches!(
            shortcut(Key::Named(Named::PageDown), keyboard::Modifiers::CTRL),
            Some(Message::NextTab(false))
        ));
        assert!(shortcut(Key::Character("q"), keyboard::Modifiers::empty()).is_none());
    }

    #[test]
    fn alt_menu_shortcuts_work_with_caps_lock_and_reject_extra_modifiers() {
        #[cfg(not(target_os = "macos"))]
        {
            assert!(matches!(
                shortcut(Key::Character("f"), keyboard::Modifiers::ALT),
                Some(Message::Menu(Menu::File))
            ));
            assert!(matches!(
                shortcut(Key::Character("F"), keyboard::Modifiers::ALT),
                Some(Message::Menu(Menu::File))
            ));
            assert!(matches!(
                shortcut(Key::Character("S"), keyboard::Modifiers::ALT),
                Some(Message::Menu(Menu::Settings))
            ));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(shortcut(Key::Character("f"), keyboard::Modifiers::ALT).is_none());
            assert!(shortcut(Key::Named(Named::F10), keyboard::Modifiers::empty()).is_none());
            assert!(matches!(
                shortcut(Key::Character("h"), keyboard::Modifiers::COMMAND),
                Some(Message::Find(true))
            ));
        }
        assert!(shortcut(
            Key::Character("f"),
            keyboard::Modifiers::ALT | keyboard::Modifiers::CTRL
        )
        .is_none());
        assert!(shortcut(
            Key::Character("f"),
            keyboard::Modifiers::ALT | keyboard::Modifiers::COMMAND
        )
        .is_none());
        assert!(matches!(
            shortcut(
                Key::Character("s"),
                keyboard::Modifiers::ALT | keyboard::Modifiers::COMMAND
            ),
            Some(Message::SaveAll)
        ));
    }

    #[test]
    fn menu_widths_leave_room_for_labels_and_shortcuts() {
        assert!(menu_width(Menu::View) >= 170.0);
        assert!(menu_width(Menu::File) >= 280.0);
        assert!(menu_width(Menu::Edit) >= 220.0);
    }

    #[test]
    fn menu_natural_height_matches_menu_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::documents::tests::test_app(dir.path());
        let expected_from_entries = |app: &App, menu: Menu| {
            let entries = app.menu_entries(menu);
            if entries.is_empty() && menu == Menu::Recent {
                return 36.0;
            }
            12.0 + entries
                .iter()
                .map(|(name, _, _)| if name.is_empty() { 13.0 } else { 32.0 })
                .sum::<f32>()
        };
        for menu in [
            Menu::File,
            Menu::Edit,
            Menu::View,
            Menu::Settings,
            Menu::Zoom,
            Menu::Recent,
        ] {
            assert_eq!(
                app.menu_natural_height(menu),
                expected_from_entries(&app, menu)
            );
        }

        // Verify non-empty Recent closed tabs as well.
        app.doc_mut().replace(0..0, "closed note");
        let _ = app.update(Message::New);
        let _ = app.update(Message::Close(0));
        assert!(!app.closed.is_empty());
        assert_eq!(
            app.menu_natural_height(Menu::Recent),
            expected_from_entries(&app, Menu::Recent)
        );
    }
}
