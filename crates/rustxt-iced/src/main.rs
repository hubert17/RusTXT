#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod associations;
mod document;
mod fonts;
mod icons;
mod instance;
mod macos_menu;
mod macos_open;
mod platform;
mod scrollbar;
mod search;
mod style;
mod tab_strip;

fn main() -> iced::Result {
    app::run()
}
