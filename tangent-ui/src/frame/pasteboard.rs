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
/// `NSPasteboardTypeFileURL`.
#[cfg(not(test))]
const FILE_URL: &str = "public.file-url";
/// Direct image pasteboard UTIs (checked via `[NSPasteboard types]`, which
/// never forces lazy data rendering).
#[cfg(not(test))]
const IMAGE_TYPES: &[&str] = &[
    "public.png",
    "public.tiff",
    "public.jpeg",
    "com.compuserve.gif",
    "org.webmproject.webp",
];

/// Whether a `file://` URL string points to a supported raster image file.
fn url_is_image_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif"
    )
}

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

/// Whether the system pasteboard holds an image payload suitable for visual
/// search (a copied image/screenshot without ordinary text, or a single copied
/// image file from Finder).
#[cfg(not(test))]
pub(super) fn has_image() -> bool {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;

    let Some(class) = AnyClass::get(c"NSPasteboard") else {
        return false;
    };
    // Safety: `generalPasteboard`, `pasteboardItems`, `stringForType:`,
    // `types` and `containsObject:` are AppKit/Foundation's documented
    // signatures, called on the UI thread.
    unsafe {
        let board: *mut AnyObject = msg_send![class, generalPasteboard];
        if board.is_null() {
            return false;
        }
        let file_url_type = NSString::from_str(FILE_URL);
        let file_url: Option<Retained<NSString>> = msg_send![board, stringForType: &*file_url_type];
        if let Some(file_url) = file_url {
            let items: *mut AnyObject = msg_send![board, pasteboardItems];
            let count: usize = if items.is_null() {
                0
            } else {
                msg_send![items, count]
            };
            return count <= 1 && url_is_image_file(&file_url.to_string());
        }
        let plain_text_type = NSString::from_str(PLAIN_TEXT);
        let text: Option<Retained<NSString>> = msg_send![board, stringForType: &*plain_text_type];
        if text.is_some_and(|t| !t.to_string().trim().is_empty()) {
            return false;
        }
        let types: *mut AnyObject = msg_send![board, types];
        if types.is_null() {
            return false;
        }
        IMAGE_TYPES.iter().any(|uti| {
            let key = NSString::from_str(uti);
            let found: bool = msg_send![types, containsObject: &*key];
            found
        })
    }
}

#[cfg(test)]
thread_local! {
    static TEST_BOARD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static TEST_IMAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn write(text: &str) {
    TEST_IMAGE.with(|img| img.set(false));
    TEST_BOARD.with(|board| *board.borrow_mut() = Some(text.to_string()));
}

#[cfg(test)]
pub(super) fn read() -> Option<String> {
    TEST_BOARD.with(|board| board.borrow().clone())
}

#[cfg(test)]
pub(super) fn has_image() -> bool {
    TEST_IMAGE.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn set_test_image(present: bool) {
    if present {
        TEST_BOARD.with(|board| *board.borrow_mut() = None);
    }
    TEST_IMAGE.with(|img| img.set(present));
}

#[cfg(test)]
mod tests {
    use super::url_is_image_file;

    #[test]
    fn image_file_url_detection() {
        assert!(url_is_image_file("file:///Users/test/Desktop/shot.png"));
        assert!(url_is_image_file("file:///Users/test/Photo%201.JPEG"));
        assert!(url_is_image_file("file:///tmp/frame.webp"));
        assert!(url_is_image_file("file:///tmp/photo.heic"));
        assert!(!url_is_image_file("file:///Users/test/notes.txt"));
        assert!(!url_is_image_file("file:///Users/test/report.pdf"));
        assert!(!url_is_image_file("file:///Users/test/folder/"));
    }
}
