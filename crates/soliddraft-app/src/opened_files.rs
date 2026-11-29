//! Files the operating system asks the running app to open.
//!
//! On macOS a Finder double-click, Open With and a file dropped on the Dock icon do not
//! arrive as command-line arguments. Launch Services sends the app an Open Documents
//! Apple Event instead, at launch or while the app runs. [`install`] answers that event
//! by queueing the files' paths and waking the window; the app takes one a frame with
//! [`next`] and opens it as Open recent would. Other platforms pass the file as an
//! argument, so the queue stays empty there.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static QUEUE: Queue = Queue::new();
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

/// Files waiting to open, filled on the main thread's event handler and read by the frame.
struct Queue(Mutex<Vec<PathBuf>>);

impl Queue {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn push(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).extend(paths);
    }

    fn next(&self) -> Option<PathBuf> {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (!queue.is_empty()).then(|| queue.remove(0))
    }

    fn pending(&self) -> bool {
        !self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

/// Queues files to open and wakes the window, which may be idle.
pub fn push(paths: impl IntoIterator<Item = PathBuf>) {
    QUEUE.push(paths);
    if let Some(ctx) = WINDOW.get() {
        ctx.request_repaint();
    }
}

/// The file asked for first that has not opened yet.
pub fn next() -> Option<PathBuf> {
    QUEUE.next()
}

/// Whether a file waits to open, such as the one Finder launched the app with.
pub fn pending() -> bool {
    QUEUE.pending()
}

/// The window to wake when files arrive while the app waits for input.
pub fn wake(ctx: &egui::Context) {
    let _ = WINDOW.set(ctx.clone());
}

/// Starts listening for Open Documents events. Call it once, before the event loop starts.
#[cfg(target_os = "macos")]
pub fn install() {
    macos::install();
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    //! The Open Documents handler. Cocoa installs its own handler for the event, which
    //! hands the files to a document controller SolidDraft does not have, and reports
    //! that the app cannot open them. Apple's guidance is to replace it in
    //! will-finish-launching, before the event that launched the app is dispatched.

    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol};
    use objc2::{AllocAnyThread, define_class, msg_send, sel};
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, ns_string,
    };
    use std::path::PathBuf;

    /// `aevt`: the core event class.
    pub(super) const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    /// `odoc`: Open Documents.
    pub(super) const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
    /// `----`: the event's direct object, here the list of files.
    const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and Handler does not implement Drop.
        #[unsafe(super = NSObject)]
        #[name = "SolidDraftOpenDocumentsHandler"]
        struct Handler;

        // SAFETY: NSObjectProtocol has no safety requirements.
        unsafe impl NSObjectProtocol for Handler {}

        impl Handler {
            // SAFETY: the signature matches what the notification center sends an observer.
            #[unsafe(method(applicationWillFinishLaunching:))]
            fn will_finish_launching(&self, _note: &NSNotification) {
                let manager = NSAppleEventManager::sharedAppleEventManager();
                // SAFETY: the handler lives for the rest of the process, and the selector
                // names a method it defines with the signature the manager calls.
                unsafe {
                    let _: () = msg_send![
                        &manager,
                        setEventHandler: self,
                        andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                        forEventClass: CORE_EVENT_CLASS,
                        andEventID: OPEN_DOCUMENTS,
                    ];
                }
            }

            // SAFETY: the signature matches what the Apple Event manager sends a handler.
            #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
            fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                super::push(paths(event));
            }
        }
    );

    pub(super) fn install() {
        let handler = Handler::alloc().set_ivars(());
        // SAFETY: NSObject's init takes no arguments and returns the initialized object.
        let handler: Retained<Handler> = unsafe { msg_send![super(handler), init] };
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: the selector names a method Handler defines taking one notification.
        unsafe {
            center.addObserver_selector_name_object(
                &handler,
                sel!(applicationWillFinishLaunching:),
                Some(ns_string!("NSApplicationWillFinishLaunchingNotification")),
                None,
            );
        }
        // Neither the notification center nor the event manager keeps the handler alive.
        std::mem::forget(handler);
    }

    /// The paths of the files an Open Documents event names. Finder sends a list; a
    /// single file is read too.
    pub(super) fn paths(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
        // SAFETY: paramDescriptorForKeyword: takes a four-character keyword and returns a
        // descriptor or nil.
        let direct: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
        let Some(direct) = direct else { return Vec::new() };
        let count = direct.numberOfItems();
        let items: Vec<Retained<NSAppleEventDescriptor>> =
            if count > 0 { (1..=count).filter_map(|i| direct.descriptorAtIndex(i)).collect() } else { vec![direct] };
        items.iter().filter_map(|d| d.fileURLValue()).filter_map(|url| url.to_file_path()).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use objc2::ClassType;
        use objc2_foundation::NSURL;

        fn open_documents(files: &[&str]) -> Retained<NSAppleEventDescriptor> {
            // SAFETY: the arguments are a class, an id, no target, and the default return
            // and transaction ids the constructor documents.
            let event: Retained<NSAppleEventDescriptor> = unsafe {
                msg_send![
                    NSAppleEventDescriptor::class(),
                    appleEventWithEventClass: CORE_EVENT_CLASS,
                    eventID: OPEN_DOCUMENTS,
                    targetDescriptor: None::<&NSAppleEventDescriptor>,
                    returnID: -1i16,
                    transactionID: 0i32,
                ]
            };
            let list = NSAppleEventDescriptor::listDescriptor();
            for (i, file) in files.iter().enumerate() {
                let url = NSURL::from_file_path(file).expect("an absolute path");
                list.insertDescriptor_atIndex(&NSAppleEventDescriptor::descriptorWithFileURL(&url), i as isize + 1);
            }
            // SAFETY: setParamDescriptor:forKeyword: takes a descriptor and a keyword.
            let _: () = unsafe { msg_send![&event, setParamDescriptor: &*list, forKeyword: DIRECT_OBJECT] };
            event
        }

        #[test]
        fn reads_every_file_finder_names() {
            let event = open_documents(&["/Users/someone/Bracket.dwprt", "/Users/someone/Bracket sheet.dwdrw"]);
            assert_eq!(
                paths(&event),
                vec![
                    PathBuf::from("/Users/someone/Bracket.dwprt"),
                    PathBuf::from("/Users/someone/Bracket sheet.dwdrw")
                ]
            );
        }

        #[test]
        fn an_event_without_files_opens_nothing() {
            let event = open_documents(&[]);
            assert!(paths(&event).is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_come_out_once_in_order() {
        let queue = Queue::new();
        assert!(!queue.pending());
        queue.push([PathBuf::from("/a.dwprt"), PathBuf::from("/b.dwdrw")]);
        queue.push([PathBuf::from("/c.dwprt")]);
        assert!(queue.pending());
        let opened: Vec<PathBuf> = std::iter::from_fn(|| queue.next()).collect();
        assert_eq!(opened, vec![PathBuf::from("/a.dwprt"), PathBuf::from("/b.dwdrw"), PathBuf::from("/c.dwprt")]);
        assert!(!queue.pending());
    }
}
