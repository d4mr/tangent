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
    /// The first button destroys something (`hasDestructiveAction`).
    pub destructive: bool,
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
        destructive: false,
    }
}

/// The user chose "Delete folder and N items…" for a saved folder: its
/// title and how many rows it holds, read from this window's saved
/// projection. Delete (index 0) is the only answer that deletes.
pub fn delete_folder_with_contents(title: &str, items: usize) -> Alert {
    let items = match items {
        1 => "1 item".to_string(),
        n => format!("{n} items"),
    };
    Alert {
        style: AlertStyle::Warning,
        title: format!("Delete “{title}” and the {items} inside it?"),
        message: "This can’t be undone.".into(),
        buttons: vec!["Delete".into(), "Cancel".into()],
        destructive: true,
    }
}

/// Presents `alert` as a sheet on the window holding `ns_view`, queued
/// behind any sheet already there. `on_answer` runs once after the sheet
/// closes, outside every borrow of the window's state, with the chosen button's index, or
/// `None` when the sheet ended without a button (its window went away).
/// False, presenting nothing, off the main thread or when the view has no
/// window.
///
/// # Safety
/// `ns_view` must be a live NSView.
#[cfg(target_os = "macos")]
pub unsafe fn present_sheet(
    ns_view: std::ptr::NonNull<std::ffi::c_void>,
    alert: &Alert,
    on_answer: impl FnOnce(Option<usize>) + 'static,
) -> bool {
    // SAFETY: forwarded from the caller.
    unsafe { begin_sheet(ns_view, alert, on_answer) }.is_some()
}

/// A sheet [`begin_sheet`] put up, for an owner that may have to take it
/// down before the user answers. Main thread only, like the sheet.
#[cfg(target_os = "macos")]
pub struct Sheet {
    alert: objc2::rc::Retained<objc2_app_kit::NSAlert>,
    window: objc2::rc::Retained<objc2_app_kit::NSWindow>,
}

#[cfg(target_os = "macos")]
impl Sheet {
    /// Takes the sheet down unanswered. Its `on_answer` still runs, with
    /// `None`, possibly before this returns: an owner that withdraws forgets
    /// the sheet first and ignores that answer.
    pub fn end(&self) {
        self.window
            .endSheet_returnCode(&self.alert.window(), objc2_app_kit::NSModalResponseAbort);
    }
}

/// [`present_sheet`], keeping the sheet so its owner can [`Sheet::end`] it.
/// `None` where `present_sheet` is false.
///
/// # Safety
/// `ns_view` must be a live NSView.
#[cfg(target_os = "macos")]
pub unsafe fn begin_sheet(
    ns_view: std::ptr::NonNull<std::ffi::c_void>,
    alert: &Alert,
    on_answer: impl FnOnce(Option<usize>) + 'static,
) -> Option<Sheet> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse, NSView,
    };
    use objc2_foundation::NSString;

    let mtm = MainThreadMarker::new()?;
    // SAFETY: the caller guarantees a live NSView.
    let view: &NSView = unsafe { ns_view.cast::<NSView>().as_ref() };
    let window = view.window()?;
    let ns_alert = NSAlert::new(mtm);
    ns_alert.setAlertStyle(match alert.style {
        AlertStyle::Informational => NSAlertStyle::Informational,
        AlertStyle::Warning => NSAlertStyle::Warning,
        AlertStyle::Critical => NSAlertStyle::Critical,
    });
    ns_alert.setMessageText(&NSString::from_str(&alert.title));
    ns_alert.setInformativeText(&NSString::from_str(&alert.message));
    for (index, button) in alert.buttons.iter().enumerate() {
        let button = ns_alert.addButtonWithTitle(&NSString::from_str(button));
        if index == 0 && alert.destructive {
            button.setHasDestructiveAction(true);
        }
    }
    let buttons = alert.buttons.len();
    let on_answer = std::cell::Cell::new(Some(on_answer));
    let handler = block2::RcBlock::new(move |response: NSModalResponse| {
        if let Some(on_answer) = on_answer.take() {
            on_answer(button_index(response - NSAlertFirstButtonReturn, buttons));
        }
    });
    ns_alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
    Some(Sheet { alert: ns_alert, window })
}

/// The button an NSAlert response names. Stop and abort responses, which a
/// sheet gets when its window closes under it, name none: an alert whose
/// first button destroys something must never read them as that button.
fn button_index(offset: isize, buttons: usize) -> Option<usize> {
    usize::try_from(offset).ok().filter(|index| *index < buttons)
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
        assert!(!alert.destructive);
    }

    #[test]
    fn deleting_a_folder_names_it_counts_its_items_and_can_be_cancelled() {
        let alert = delete_folder_with_contents("Recipes", 3);
        assert_eq!(alert.title, "Delete “Recipes” and the 3 items inside it?");
        assert_eq!(alert.buttons, ["Delete", "Cancel"]);
        assert!(alert.destructive);
        assert_eq!(
            delete_folder_with_contents("Recipes", 1).title,
            "Delete “Recipes” and the 1 item inside it?"
        );
    }

    #[test]
    fn only_a_pressed_button_is_an_answer() {
        // NSAlertFirstButtonReturn = 1000, NSModalResponseStop = -1000,
        // NSModalResponseAbort = -1001: offsets 0, -2000 and -2001.
        assert_eq!(button_index(0, 2), Some(0));
        assert_eq!(button_index(1, 2), Some(1));
        assert_eq!(button_index(2, 2), None);
        assert_eq!(button_index(-2000, 2), None);
        assert_eq!(button_index(-2001, 2), None);
    }
}
