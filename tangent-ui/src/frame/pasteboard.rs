//! The system pasteboard: the page address the chrome copies, and copy, cut
//! and paste in every Secant field. Tests get a store of their own, so they
//! never touch the user's.

/// The pasteboard every chrome field reads and writes.
pub(super) struct SystemPasteboard;

impl secant::Clipboard for SystemPasteboard {
    fn read(&mut self) -> Option<String> {
        read()
    }

    fn write(&mut self, text: String) {
        write(&text);
    }
}

/// `NSPasteboardTypeString`.
#[cfg(not(test))]
const PLAIN_TEXT: &str = "public.utf8-plain-text";

#[cfg(not(test))]
pub(super) fn write(text: &str) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    let Some(class) = AnyClass::get(c"NSPasteboard") else {
        log::error!("pasteboard: AppKit is not loaded; nothing was copied");
        return;
    };
    // Safety: `generalPasteboard`, `clearContents` and `setString:forType:`
    // are AppKit's documented signatures, called on the UI thread, and both
    // strings outlive the call.
    let written: bool = unsafe {
        let board: *mut AnyObject = msg_send![class, generalPasteboard];
        if board.is_null() {
            false
        } else {
            let _: isize = msg_send![board, clearContents];
            let value = NSString::from_str(text);
            let plain_text = NSString::from_str(PLAIN_TEXT);
            msg_send![board, setString: &*value, forType: &*plain_text]
        }
    };
    if !written {
        log::error!("pasteboard: the system refused the text; it was not copied");
    }
}

#[cfg(not(test))]
pub(super) fn read() -> Option<String> {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    let Some(class) = AnyClass::get(c"NSPasteboard") else {
        log::error!("pasteboard: AppKit is not loaded; nothing was pasted");
        return None;
    };
    // Safety: `generalPasteboard` and `stringForType:` are AppKit's
    // documented signatures, called on the UI thread; the type string
    // outlives the call and the result is retained.
    let text: Option<Retained<NSString>> = unsafe {
        let board: *mut AnyObject = msg_send![class, generalPasteboard];
        if board.is_null() {
            return None;
        }
        let plain_text = NSString::from_str(PLAIN_TEXT);
        msg_send![board, stringForType: &*plain_text]
    };
    text.map(|text| text.to_string())
}

#[cfg(test)]
thread_local! {
    static TEST_BOARD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn write(text: &str) {
    TEST_BOARD.with(|board| *board.borrow_mut() = Some(text.to_string()));
}

#[cfg(test)]
pub(super) fn read() -> Option<String> {
    TEST_BOARD.with(|board| board.borrow().clone())
}
