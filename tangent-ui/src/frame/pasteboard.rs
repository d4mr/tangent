//! The system pasteboard, for the one thing the chrome copies itself: a page's
//! address. Tests get a store of their own, so they never touch the user's.

#[cfg(not(test))]
pub(super) fn write(text: &str) {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    let Some(class) = AnyClass::get(c"NSPasteboard") else {
        log::error!("pasteboard: AppKit is not loaded; the address was not copied");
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
            let plain_text = NSString::from_str("public.utf8-plain-text");
            msg_send![board, setString: &*value, forType: &*plain_text]
        }
    };
    if !written {
        log::error!("pasteboard: the system refused the address; it was not copied");
    }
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
