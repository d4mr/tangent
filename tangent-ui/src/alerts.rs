//! Tangent's own system alerts: real NSAlert sheets on macOS. The chrome owns
//! both what an alert says and its presentation; the host only reports the fact
//! that calls for it, and an answer that needs Chromium goes back as a host
//! event.

/// How severe an alert is (`NSAlertStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertStyle {
    Informational,
    Warning,
    Critical,
}

/// One alert's words. `buttons` are in NSAlert order: the first is the
/// default answer, and an answer is its button's index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub style: AlertStyle,
    pub title: String,
    pub message: String,
    pub buttons: Vec<String>,
}

/// The saved Spaces catalog could not be established this run: the host
/// left TangentSpaces.json untouched and creates or saves no Spaces until
/// relaunch. It informs and decides nothing, so OK is its only answer.
/// TANGENT-CATALOG-UNREADABLE is the code the host's log carries for it.
pub fn catalog_unavailable() -> Alert {
    Alert {
        style: AlertStyle::Warning,
        title: "Saved Spaces are unavailable".into(),
        message: "Tangent couldn’t establish the saved Spaces catalog. It has not \
                  changed TangentSpaces.json and will not create or save Spaces in \
                  this session.\n\nQuit Tangent. To preserve the catalog for \
                  diagnosis, report TANGENT-CATALOG-UNREADABLE. To start over, \
                  delete TangentSpaces.json before relaunching."
            .into(),
        buttons: vec!["OK".into()],
    }
}

/// Presents `alert` as a sheet on the window holding `ns_view`, queued
/// behind any sheet already there. `on_answer` runs once with the chosen
/// button's index, after the sheet closes and outside every GPUI borrow.
/// False, presenting nothing, off the main thread or when the view has no
/// window.
///
/// # Safety
/// `ns_view` must be a live NSView.
#[cfg(target_os = "macos")]
pub unsafe fn present_sheet(
    ns_view: std::ptr::NonNull<std::ffi::c_void>,
    alert: &Alert,
    on_answer: impl FnOnce(usize) + 'static,
) -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse, NSView};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    // SAFETY: the caller guarantees a live NSView.
    let view: &NSView = unsafe { ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else {
        return false;
    };
    let ns_alert = NSAlert::new(mtm);
    ns_alert.setAlertStyle(match alert.style {
        AlertStyle::Informational => NSAlertStyle::Informational,
        AlertStyle::Warning => NSAlertStyle::Warning,
        AlertStyle::Critical => NSAlertStyle::Critical,
    });
    ns_alert.setMessageText(&NSString::from_str(&alert.title));
    ns_alert.setInformativeText(&NSString::from_str(&alert.message));
    for button in &alert.buttons {
        ns_alert.addButtonWithTitle(&NSString::from_str(button));
    }
    let on_answer = std::cell::Cell::new(Some(on_answer));
    let handler = block2::RcBlock::new(move |response: NSModalResponse| {
        if let Some(on_answer) = on_answer.take() {
            on_answer((response - NSAlertFirstButtonReturn).max(0) as usize);
        }
    });
    ns_alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_alert_informs_and_offers_only_ok() {
        let alert = catalog_unavailable();
        assert_eq!(alert.style, AlertStyle::Warning);
        assert_eq!(alert.title, "Saved Spaces are unavailable");
        assert!(alert.message.contains("TANGENT-CATALOG-UNREADABLE"));
        assert!(alert.message.contains("delete TangentSpaces.json"));
        assert_eq!(alert.buttons, ["OK"]);
    }
}
