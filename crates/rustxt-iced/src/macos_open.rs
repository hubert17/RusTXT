//! Native macOS document-opening integration (`application:openURLs:`).
//!
//! AppKit delivers Finder "Open With", double-clicks, and Dock drops as
//! `application:openURLs:` calls on `NSApp.delegate`. Since `winit` owns that
//! delegate (`WinitApplicationDelegate`) and does not implement `openURLs:`,
//! AppKit otherwise displays "cannot open files in the 'text' format".
//! We attach `application:openURLs:` to `winit`'s delegate class right before
//! AppKit finishes launching, and forward received file URLs into Iced.

#[cfg(target_os = "macos")]
mod imp {
    use block2::RcBlock;
    use iced::futures::{channel::mpsc, Stream};
    use objc2::{
        ffi,
        rc::Retained,
        runtime::{AnyObject, Bool, Imp, Sel},
        sel, MainThreadMarker,
    };
    use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification};
    use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSURL};
    use std::{
        path::PathBuf,
        ptr::NonNull,
        sync::{Mutex, Once},
    };

    #[derive(Default)]
    struct OpenQueue {
        pending: Vec<PathBuf>,
        sender: Option<mpsc::UnboundedSender<Vec<PathBuf>>>,
    }

    static QUEUE: Mutex<OpenQueue> = Mutex::new(OpenQueue {
        pending: Vec::new(),
        sender: None,
    });

    fn push_paths(paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let mut queue = QUEUE.lock().expect("macos_open queue lock");
        if let Some(sender) = &queue.sender {
            match sender.unbounded_send(paths) {
                Ok(()) => return,
                Err(error) => {
                    queue.sender = None;
                    queue.pending.extend(error.into_inner());
                    return;
                }
            }
        }
        queue.pending.extend(paths);
    }

    fn open_files_stream() -> impl Stream<Item = Vec<PathBuf>> {
        let (tx, rx) = mpsc::unbounded();
        let drained = {
            let mut queue = QUEUE.lock().expect("macos_open queue lock");
            queue.sender = Some(tx.clone());
            std::mem::take(&mut queue.pending)
        };
        if !drained.is_empty() {
            let _ = tx.unbounded_send(drained);
        }
        rx
    }

    unsafe extern "C-unwind" fn open_urls(
        _this: &AnyObject,
        _cmd: Sel,
        _app: *const AnyObject,
        urls: *const NSArray<NSURL>,
    ) {
        let Some(urls) = (unsafe { urls.as_ref() }) else {
            return;
        };
        let mut paths = Vec::with_capacity(urls.count());
        for i in 0..urls.count() {
            let url = urls.objectAtIndex(i);
            if url.isFileURL() {
                if let Some(path) = url.path() {
                    paths.push(PathBuf::from(path.to_string()));
                }
            }
        }
        push_paths(paths);
        activate_app();
    }

    fn attach_open_urls_handler() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let Some(delegate) = app.delegate() else {
            return;
        };
        let ptr = Retained::as_ptr(&delegate) as *const AnyObject;
        // SAFETY: `ptr` is a valid Objective-C object (`NSApp.delegate`), and
        // `open_urls` matches the `v@:@@` signature of `application:openURLs:`.
        unsafe {
            let cls = ffi::object_getClass(ptr) as *mut objc2::runtime::AnyClass;
            if cls.is_null() {
                return;
            }
            let imp: Imp = std::mem::transmute::<
                unsafe extern "C-unwind" fn(
                    &AnyObject,
                    Sel,
                    *const AnyObject,
                    *const NSArray<NSURL>,
                ),
                Imp,
            >(open_urls);
            let added: Bool =
                ffi::class_addMethod(cls, sel!(application:openURLs:), imp, c"v@:@@".as_ptr());
            if added.as_bool() {
                // Re-setting the delegate flushes AppKit's cached respondsToSelector: bits.
                app.setDelegate(None);
                app.setDelegate(Some(&delegate));
            }
        }
    }

    pub fn install() {
        static INSTALLED: Once = Once::new();
        INSTALLED.call_once(|| {
            let center = NSNotificationCenter::defaultCenter();
            let block = RcBlock::new(|_notification: NonNull<NSNotification>| {
                attach_open_urls_handler();
            });
            // SAFETY: The block only touches AppKit on the main thread when
            // `NSApplicationWillFinishLaunchingNotification` is posted, and the
            // observer token is intentionally kept alive for the process lifetime.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(NSApplicationWillFinishLaunchingNotification),
                    None,
                    None,
                    &block,
                )
            };
            std::mem::forget(observer);
        });
    }

    pub fn subscription() -> iced::Subscription<Vec<PathBuf>> {
        iced::Subscription::run(open_files_stream)
    }

    pub fn activate_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            #[allow(deprecated)]
            NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::PathBuf;

    pub fn install() {}

    pub fn subscription() -> iced::Subscription<Vec<PathBuf>> {
        iced::Subscription::none()
    }

    pub fn activate_app() {}
}

pub use imp::{activate_app, install, subscription};
