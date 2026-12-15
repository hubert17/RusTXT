//! Native plain-text (`.txt` / `text/plain`) file association status and registration.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AssociationStatus {
    Default,
    Available,
    Unavailable(String),
    NotRegistered,
    Registered,
    RegisteredElsewhere(String),
}

pub fn initial_status() -> AssociationStatus {
    if cfg!(target_os = "windows") {
        AssociationStatus::NotRegistered
    } else {
        AssociationStatus::Available
    }
}

pub fn status() -> AssociationStatus {
    imp::status()
}

pub fn register_async() -> iced::Task<Result<(), String>> {
    imp::register_async()
}

pub fn unregister() -> Result<(), String> {
    imp::unregister()
}

pub fn open_os_default_apps() -> Result<(), String> {
    imp::open_os_default_apps()
}

#[allow(dead_code)]
fn parse_xdg_default(stdout: &str, desktop_id: &str) -> bool {
    stdout.trim() == desktop_id
}

#[allow(dead_code)]
fn desktop_entry_in_dirs<'a>(dirs: impl IntoIterator<Item = &'a Path>, desktop_id: &str) -> bool {
    dirs.into_iter()
        .any(|dir| dir.join("applications").join(desktop_id).is_file())
}

#[allow(dead_code)]
fn format_open_command(exe: &str) -> String {
    format!("\"{exe}\" \"%1\"")
}

#[allow(dead_code)]
fn parse_open_command_exe(command: &str) -> Option<&str> {
    let trimmed = command.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(&rest[..end])
    } else {
        trimmed.split_whitespace().next()
    }
}

#[allow(dead_code)]
fn paths_equal_windows(left: &str, right: &str) -> bool {
    let normalize = |s: &str| s.trim().trim_start_matches(r"\\?\").to_ascii_lowercase();
    normalize(left) == normalize(right)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::AssociationStatus;
    use block2::RcBlock;
    use iced::futures::channel::oneshot;
    use objc2::{msg_send, rc::Retained, runtime::AnyClass, runtime::AnyObject};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSError, NSString, NSURL};
    use std::{fs, path::PathBuf, sync::Mutex};

    const BUNDLE_ID: &str = "com.tsubaie.rustxt";
    const PLAIN_TEXT_UTI: &str = "public.plain-text";

    #[link(name = "UniformTypeIdentifiers", kind = "framework")]
    unsafe extern "C" {}

    fn current_bundle_url() -> Result<(Retained<NSURL>, PathBuf), String> {
        let bundle = NSBundle::mainBundle();
        let identifier = bundle
            .bundleIdentifier()
            .map(|id| id.to_string())
            .unwrap_or_default();
        let url = bundle.bundleURL();
        let path = url.path().map(|p| PathBuf::from(p.to_string()));
        match path {
            Some(path)
                if identifier == BUNDLE_ID
                    && path.extension().and_then(|e| e.to_str()) == Some("app")
                    && path.exists() =>
            {
                Ok((url, path))
            }
            _ => Err("Install RusTXT.app in Applications to set it as the default editor.".into()),
        }
    }

    fn plain_text_uttype() -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"UTType")?;
        let identifier = NSString::from_str(PLAIN_TEXT_UTI);
        unsafe { msg_send![cls, typeWithIdentifier: &*identifier] }
    }

    fn same_bundle_path(left: &PathBuf, right: &PathBuf) -> bool {
        match (fs::canonicalize(left), fs::canonicalize(right)) {
            (Ok(l), Ok(r)) => l == r,
            _ => left == right,
        }
    }

    pub fn status() -> AssociationStatus {
        let (_, bundle_path) = match current_bundle_url() {
            Ok(info) => info,
            Err(reason) => return AssociationStatus::Unavailable(reason),
        };
        let Some(uttype) = plain_text_uttype() else {
            return AssociationStatus::Unavailable(
                "Plain text type information is unavailable on this macOS version.".into(),
            );
        };
        let workspace = NSWorkspace::sharedWorkspace();
        let default_url: Option<Retained<NSURL>> =
            unsafe { msg_send![&workspace, URLForApplicationToOpenContentType: &*uttype] };
        let is_default = default_url
            .and_then(|url| url.path().map(|p| PathBuf::from(p.to_string())))
            .is_some_and(|default_path| same_bundle_path(&default_path, &bundle_path));
        if is_default {
            AssociationStatus::Default
        } else {
            AssociationStatus::Available
        }
    }

    pub fn register_async() -> iced::Task<Result<(), String>> {
        let (bundle_url, _) = match current_bundle_url() {
            Ok(info) => info,
            Err(reason) => return iced::Task::done(Err(reason)),
        };
        let Some(uttype) = plain_text_uttype() else {
            return iced::Task::done(Err(
                "Plain text type information is unavailable on this macOS version.".into(),
            ));
        };
        let (tx, rx) = oneshot::channel();
        let sender = Mutex::new(Some(tx));
        let block = RcBlock::new(move |error: *mut NSError| {
            let result = if error.is_null() {
                Ok(())
            } else {
                // SAFETY: AppKit passes either null or a valid `NSError` pointer.
                let description = unsafe { &*error }.localizedDescription().to_string();
                Err(description)
            };
            if let Some(tx) = sender.lock().expect("completion sender lock").take() {
                let _ = tx.send(result);
            }
        });
        let workspace = NSWorkspace::sharedWorkspace();
        unsafe {
            let _: () = msg_send![
                &workspace,
                setDefaultApplicationAtURL: &*bundle_url,
                toOpenContentType: &*uttype,
                completionHandler: &*block
            ];
        }
        iced::Task::future(async move {
            rx.await
                .unwrap_or_else(|_| Err("Default application update was cancelled.".into()))
        })
    }

    pub fn unregister() -> Result<(), String> {
        Ok(())
    }

    pub fn open_os_default_apps() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{desktop_entry_in_dirs, parse_xdg_default, AssociationStatus};
    use std::{env, io, path::PathBuf, process::Command};

    const DESKTOP_ID: &str = "com.tsubaie.rustxt.desktop";
    const MIME_TYPE: &str = "text/plain";

    fn xdg_data_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(home_data) = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        {
            dirs.push(home_data);
        }
        let system = env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        for entry in system.split(':').filter(|s| !s.is_empty()) {
            dirs.push(PathBuf::from(entry));
        }
        dirs
    }

    pub fn status() -> AssociationStatus {
        let dirs = xdg_data_dirs();
        if !desktop_entry_in_dirs(dirs.iter().map(PathBuf::as_path), DESKTOP_ID) {
            return AssociationStatus::Unavailable(
                "Install the RusTXT desktop entry to set it as the default editor.".into(),
            );
        }
        match Command::new("xdg-mime")
            .args(["query", "default", MIME_TYPE])
            .output()
        {
            Ok(output) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if parse_xdg_default(&stdout, DESKTOP_ID) {
                    AssociationStatus::Default
                } else {
                    AssociationStatus::Available
                }
            }
            Ok(_) => AssociationStatus::Available,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                AssociationStatus::Unavailable("xdg-mime is not installed on this system.".into())
            }
            Err(error) => AssociationStatus::Unavailable(error.to_string()),
        }
    }

    pub fn register_async() -> iced::Task<Result<(), String>> {
        let result = Command::new("xdg-mime")
            .args(["default", DESKTOP_ID, MIME_TYPE])
            .output()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    "xdg-mime is not installed on this system.".into()
                } else {
                    error.to_string()
                }
            })
            .and_then(|output| {
                if output.status.success() {
                    Ok(())
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    Err(if stderr.is_empty() {
                        format!("xdg-mime exited with {}", output.status)
                    } else {
                        stderr
                    })
                }
            });
        iced::Task::done(result)
    }

    pub fn unregister() -> Result<(), String> {
        Ok(())
    }

    pub fn open_os_default_apps() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        format_open_command, parse_open_command_exe, paths_equal_windows, AssociationStatus,
    };
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW,
            RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE,
            REG_EXPAND_SZ, REG_NONE, REG_SZ, RRF_RT_REG_SZ,
        },
        UI::Shell::{SHChangeNotify, ShellExecuteW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST},
    };

    const PROGID: &str = "RusTXT.txt";
    const APP_NAME: &str = "RusTXT";
    const APP_EXE_NAME: &str = "rustxt.exe";
    const TYPE_FRIENDLY_NAME: &str = "Plain Text Document";
    const DEFAULT_TXT_ICON: &str = r"%SystemRoot%\System32\imageres.dll,-102";
    const CAPABILITIES_PATH: &str = r"Software\RusTXT\Capabilities";
    const SW_SHOWNORMAL: i32 = 1;

    fn to_wide(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn current_exe_clean() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let raw = exe.to_string_lossy();
        Ok(raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned())
    }

    fn notify_shell() {
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
    }

    fn reg_read_sz(subkey: &str, value_name: Option<&str>) -> Option<String> {
        let subkey_w = to_wide(subkey);
        let value_w = value_name.map(to_wide);
        let value_ptr = value_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut size: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                value_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS || size < 2 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        let mut bytes = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                value_ptr,
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    struct HkeyGuard(HKEY);
    impl Drop for HkeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn reg_create(subkey: &str) -> Result<HkeyGuard, String> {
        let subkey_w = to_wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Registry write failed for {subkey} (error {status})"
            ));
        }
        Ok(HkeyGuard(hkey))
    }

    fn reg_set_string(
        hkey: &HkeyGuard,
        name: Option<&str>,
        value: &str,
        kind: u32,
    ) -> Result<(), String> {
        let name_w = name.map(to_wide);
        let name_ptr = name_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let data_w = to_wide(value);
        let bytes = (data_w.len() * 2) as u32;
        let status =
            unsafe { RegSetValueExW(hkey.0, name_ptr, 0, kind, data_w.as_ptr().cast(), bytes) };
        if status != ERROR_SUCCESS {
            return Err(format!("Registry value write failed (error {status})"));
        }
        Ok(())
    }

    fn reg_set_none(hkey: &HkeyGuard, name: &str) -> Result<(), String> {
        let name_w = to_wide(name);
        let status =
            unsafe { RegSetValueExW(hkey.0, name_w.as_ptr(), 0, REG_NONE, std::ptr::null(), 0) };
        if status != ERROR_SUCCESS {
            return Err(format!("Registry value write failed (error {status})"));
        }
        Ok(())
    }

    fn reg_delete_tree(subkey: &str) -> Result<(), String> {
        let subkey_w = to_wide(subkey);
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr()) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Registry delete failed for {subkey} (error {status})"
            ));
        }
        Ok(())
    }

    fn reg_delete_value(subkey: &str, value_name: &str) -> Result<(), String> {
        let subkey_w = to_wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_READ | KEY_WRITE,
                &mut hkey,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Registry open failed for {subkey} (error {status})"
            ));
        }
        let _guard = HkeyGuard(hkey);
        let name_w = to_wide(value_name);
        let status = unsafe { RegDeleteValueW(hkey, name_w.as_ptr()) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Registry value delete failed for {subkey}\\{value_name} (error {status})"
            ));
        }
        Ok(())
    }

    pub fn status() -> AssociationStatus {
        let Some(command) = reg_read_sz(r"Software\Classes\RusTXT.txt\shell\open\command", None)
        else {
            return AssociationStatus::NotRegistered;
        };
        let Some(registered_exe) = parse_open_command_exe(&command) else {
            return AssociationStatus::RegisteredElsewhere(command);
        };
        match current_exe_clean() {
            Ok(current) if paths_equal_windows(registered_exe, &current) => {
                AssociationStatus::Registered
            }
            Ok(_) => AssociationStatus::RegisteredElsewhere(registered_exe.to_owned()),
            Err(_) => AssociationStatus::RegisteredElsewhere(registered_exe.to_owned()),
        }
    }

    pub fn register_async() -> iced::Task<Result<(), String>> {
        iced::Task::done(register_sync())
    }

    fn register_sync() -> Result<(), String> {
        let exe = current_exe_clean()?;
        let open_cmd = format_open_command(&exe);
        let exe_icon = format!("{exe},0");

        let app_root = format!(r"Software\Classes\Applications\{APP_EXE_NAME}");
        let app_key = reg_create(&app_root)?;
        reg_set_string(&app_key, Some("FriendlyAppName"), APP_NAME, REG_SZ)?;
        let app_icon = reg_create(&format!(r"{app_root}\DefaultIcon"))?;
        reg_set_string(&app_icon, None, &exe_icon, REG_SZ)?;
        let app_types = reg_create(&format!(r"{app_root}\SupportedTypes"))?;
        reg_set_string(&app_types, Some(".txt"), "", REG_SZ)?;
        let app_cmd = reg_create(&format!(r"{app_root}\shell\open\command"))?;
        reg_set_string(&app_cmd, None, &open_cmd, REG_SZ)?;

        let progid_root = format!(r"Software\Classes\{PROGID}");
        let progid_key = reg_create(&progid_root)?;
        reg_set_string(&progid_key, None, TYPE_FRIENDLY_NAME, REG_SZ)?;
        reg_set_string(
            &progid_key,
            Some("FriendlyTypeName"),
            TYPE_FRIENDLY_NAME,
            REG_SZ,
        )?;
        let progid_icon = reg_create(&format!(r"{progid_root}\DefaultIcon"))?;
        reg_set_string(&progid_icon, None, DEFAULT_TXT_ICON, REG_EXPAND_SZ)?;
        let progid_cmd = reg_create(&format!(r"{progid_root}\shell\open\command"))?;
        reg_set_string(&progid_cmd, None, &open_cmd, REG_SZ)?;

        let open_with = reg_create(r"Software\Classes\.txt\OpenWithProgids")?;
        reg_set_none(&open_with, PROGID)?;

        let caps = reg_create(CAPABILITIES_PATH)?;
        reg_set_string(&caps, Some("ApplicationName"), APP_NAME, REG_SZ)?;
        reg_set_string(
            &caps,
            Some("ApplicationDescription"),
            "A dead simple, recoverable plain text editor",
            REG_SZ,
        )?;
        reg_set_string(&caps, Some("ApplicationIcon"), &exe_icon, REG_SZ)?;
        let cap_assoc = reg_create(&format!(r"{CAPABILITIES_PATH}\FileAssociations"))?;
        reg_set_string(&cap_assoc, Some(".txt"), PROGID, REG_SZ)?;

        let registered = reg_create(r"Software\RegisteredApplications")?;
        reg_set_string(&registered, Some(APP_NAME), CAPABILITIES_PATH, REG_SZ)?;

        notify_shell();
        Ok(())
    }

    pub fn unregister() -> Result<(), String> {
        reg_delete_value(r"Software\RegisteredApplications", APP_NAME)?;
        reg_delete_value(r"Software\Classes\.txt\OpenWithProgids", PROGID)?;
        reg_delete_tree(r"Software\RusTXT")?;
        reg_delete_tree(&format!(r"Software\Classes\{PROGID}"))?;
        reg_delete_tree(&format!(r"Software\Classes\Applications\{APP_EXE_NAME}"))?;
        notify_shell();
        Ok(())
    }

    pub fn open_os_default_apps() -> Result<(), String> {
        let open_verb = to_wide("open");
        let deep = to_wide("ms-settings:defaultapps?registeredAppUser=RusTXT");
        let fallback = to_wide("ms-settings:defaultapps");
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                open_verb.as_ptr(),
                deep.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) > 32 {
            return Ok(());
        }
        let fallback_result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                open_verb.as_ptr(),
                fallback.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (fallback_result as isize) > 32 {
            Ok(())
        } else {
            Err("Could not open Windows Default Apps settings.".into())
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod imp {
    use super::AssociationStatus;

    pub fn status() -> AssociationStatus {
        AssociationStatus::Unavailable(
            "File associations are not supported on this platform.".into(),
        )
    }

    pub fn register_async() -> iced::Task<Result<(), String>> {
        iced::Task::done(Err(
            "File associations are not supported on this platform.".into()
        ))
    }

    pub fn unregister() -> Result<(), String> {
        Ok(())
    }

    pub fn open_os_default_apps() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn xdg_default_parser_matches_exact_desktop_id() {
        assert!(parse_xdg_default(
            "com.tsubaie.rustxt.desktop\n",
            "com.tsubaie.rustxt.desktop"
        ));
        assert!(!parse_xdg_default(
            "org.gnome.TextEditor.desktop\n",
            "com.tsubaie.rustxt.desktop"
        ));
        assert!(!parse_xdg_default("", "com.tsubaie.rustxt.desktop"));
    }

    #[test]
    fn desktop_entry_lookup_checks_applications_subdirs() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        fs::create_dir_all(first.join("applications")).unwrap();
        fs::create_dir_all(second.join("applications")).unwrap();

        assert!(!desktop_entry_in_dirs(
            [first.as_path(), second.as_path()],
            "com.tsubaie.rustxt.desktop"
        ));

        fs::write(
            second.join("applications/com.tsubaie.rustxt.desktop"),
            "[Desktop Entry]\nName=RusTXT\n",
        )
        .unwrap();
        assert!(desktop_entry_in_dirs(
            [first.as_path(), second.as_path()],
            "com.tsubaie.rustxt.desktop"
        ));
    }

    #[test]
    fn windows_command_formatting_and_parsing_round_trips() {
        let exe = r"C:\Program Files\RusTXT\rustxt.exe";
        let cmd = format_open_command(exe);
        assert_eq!(cmd, r#""C:\Program Files\RusTXT\rustxt.exe" "%1""#);
        assert_eq!(parse_open_command_exe(&cmd), Some(exe));
        assert_eq!(
            parse_open_command_exe(r"D:\Tools\rustxt.exe %1"),
            Some(r"D:\Tools\rustxt.exe")
        );
        assert!(paths_equal_windows(
            r"\\?\C:\Tools\RusTXT.exe",
            r"c:\tools\rustxt.exe"
        ));
        assert!(!paths_equal_windows(
            r"C:\Old\rustxt.exe",
            r"C:\New\rustxt.exe"
        ));
    }
}
