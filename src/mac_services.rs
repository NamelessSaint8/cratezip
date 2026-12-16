use super::ShellAction;
use dioxus::desktop::tao::window::Window;
use futures_channel::mpsc::UnboundedSender;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardTypeFileURL};
use objc2_foundation::{MainThreadMarker, NSArray, NSObject, NSString, NSURL, ns_string};
use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;

struct Ivars {
    sender: UnboundedSender<ShellAction>,
    window: Arc<Window>,
}

define_class!(
    // NSObject permits subclassing and AppKit calls services on the main thread.
    #[unsafe(super = NSObject)]
    #[name = "SevenArchiveServices"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct ArchiveServices;

    impl ArchiveServices {
        #[unsafe(method(handleArchive:userData:error:))]
        fn handle_archive(
            &self,
            pasteboard: &NSPasteboard,
            command: Option<&NSString>,
            error: *mut *mut NSString,
        ) {
            let result = single_file(pasteboard)
                .ok_or("Select one archive or one numbered volume.")
                .and_then(|path| {
                    let command = command.map(ToString::to_string).unwrap_or_default();
                    ShellAction::from_command(&command, path).ok_or("Unknown archive action.")
                })
                .and_then(|action| {
                    self.ivars().sender.unbounded_send(action)
                        .map_err(|_| "CrateZip is closing. Try again.")
                });

            match result {
                Ok(()) => self.ivars().window.set_focus(),
                Err(message) if !error.is_null() => {
                    // AppKit provides an NSString** out parameter and expects autoreleased text.
                    unsafe { error.write(Retained::autorelease_ptr(NSString::from_str(message))) };
                }
                Err(_) => {}
            }
        }
    }
);

pub(super) fn register(sender: UnboundedSender<ShellAction>, window: Arc<Window>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let provider = ArchiveServices::alloc(mtm).set_ivars(Ivars { sender, window });
    // NSObject's initializer does not impose extra initialization requirements.
    let provider: Retained<ArchiveServices> = unsafe { msg_send![super(provider), init] };
    let application = NSApplication::sharedApplication(mtm);
    // The provider implements the selector listed in CrateZip's NSServices manifest.
    unsafe { application.setServicesProvider(Some(&provider)) };
}

fn single_file(pasteboard: &NSPasteboard) -> Option<PathBuf> {
    if let Some(items) = pasteboard.pasteboardItems() {
        if items.count() != 1 {
            return None;
        }
        let item = items.objectAtIndex(0);
        // The pasteboard type is an immutable AppKit string constant.
        if let Some(value) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) {
            let url = NSURL::URLWithString(&value)?;
            if !url.isFileURL() {
                return None;
            }
            // The URL owns this NUL-terminated representation until copied to PathBuf.
            let bytes = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) };
            return Some(PathBuf::from(OsStr::from_bytes(bytes.to_bytes())));
        }
    }

    let legacy_type = ns_string!("NSFilenamesPboardType");
    let files = pasteboard
        .propertyListForType(legacy_type)?
        .downcast::<NSArray>()
        .ok()?;
    if files.count() != 1 {
        return None;
    }
    let file = files.objectAtIndex(0).downcast::<NSString>().ok()?;
    Some(PathBuf::from(file.to_string()))
}
