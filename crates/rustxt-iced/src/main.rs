#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod associations;
mod document;
mod fonts;
mod icons;
mod instance;
mod macos_open;
mod platform;
mod scrollbar;
mod search;
mod style;
mod tab_strip;

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let paths = rustxt_core::config::Paths::discover();
            let _ = std::fs::create_dir_all(&paths.cache_dir);
            let log_path = paths.cache_dir.join("crash.log");
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path)
            {
                use std::io::Write as _;
                let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                    *s
                } else if let Some(s) = info.payload().downcast_ref::<String>() {
                    s.as_str()
                } else {
                    "Box<dyn Any>"
                };
                let location = info
                    .location()
                    .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                    .unwrap_or_else(|| "unknown".into());
                let backtrace = std::backtrace::Backtrace::force_capture();
                let timestamp = chrono::Local::now().to_rfc3339();
                let _ = writeln!(
                    file,
                    "=== RusTXT {} panic at {timestamp} ===\nlocation: {location}\nmessage: {payload}\nbacktrace:\n{backtrace}\n",
                    env!("CARGO_PKG_VERSION")
                );
            }
        }));
        previous(info);
    }));
}

fn main() -> iced::Result {
    install_panic_hook();
    app::run()
}
