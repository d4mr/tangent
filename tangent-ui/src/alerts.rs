//! Tangent's own system alerts: real NSAlert sheets on macOS. The chrome owns
//! both what an alert says and its presentation; the host only reports the fact
//! that calls for it, and an answer that needs Chromium goes back as a host
//! event.

/// How severe an alert is (`NSAlertStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertStyle {
    Informational,
    Warning,
}

/// One alert's words. `buttons` are in NSAlert order: the first is the
/// default answer, and an answer is its button's index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub style: AlertStyle,
    pub title: String,
    pub message: String,
    pub buttons: Vec<String>,
    /// The button that destroys something (`hasDestructiveAction`).
    pub destructive: Option<usize>,
    /// A checkbox's title (the alert's suppression button), unchecked when
    /// shown; its state comes back with the answer.
    pub checkbox: Option<String>,
    /// A text field under the message, starting with this text; its text
    /// comes back with the answer (a JavaScript prompt).
    pub input: Option<String>,
}

/// A pressed button, with what the alert's checkbox and field held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub button: usize,
    pub checked: bool,
    pub text: Option<String>,
}

/// The saved Spaces catalog could not be established this run: the host
/// left TangentSpaces.json untouched and creates or saves no Spaces until
/// relaunch. It informs and decides nothing, so OK is its only answer.
/// TANGENT-CATALOG-UNREADABLE is the code the host's log carries for it.
pub fn catalog_unavailable(older_schema: bool) -> Alert {
    if older_schema {
        return Alert {
            style: AlertStyle::Warning,
            title: "These Spaces were made by an older Tangent".into(),
            message: "This version can’t open or save these Spaces. Tangent left \
                      TangentSpaces.json and its backup unchanged. Quit and use the \
                      previous version to open them."
                .into(),
            buttons: vec!["OK".into()],
            destructive: None,
            checkbox: None,
            input: None,
        };
    }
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
        destructive: None,
        checkbox: None,
        input: None,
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
        destructive: Some(0),
        checkbox: None,
        input: None,
    }
}

/// Remove's index in [`remove_extension`].
pub const REMOVE: usize = 1;

/// Chromium asks to confirm removing extension `name`: the user chose
/// Remove, or extension `by` asked to remove it. Remove ([`REMOVE`]) is the
/// only answer that removes; Cancel, first, is the default. `report` offers
/// a report to the Chrome Web Store, where the extension came from.
pub fn remove_extension(name: &str, by: Option<&str>, report: bool) -> Alert {
    Alert {
        style: AlertStyle::Warning,
        title: format!("Remove “{name}”?"),
        message: by
            .map(|by| format!("“{by}” wants to remove it."))
            .unwrap_or_default(),
        buttons: vec!["Cancel".into(), "Remove".into()],
        destructive: Some(REMOVE),
        checkbox: report.then(|| "Report it to the Chrome Web Store".into()),
        input: None,
    }
}

/// Reload's index in [`reload_for_extensions`].
pub const RELOAD: usize = 0;

/// Extensions `names` run on this site when clicked, and their scripts were
/// blocked until the page reloads. Reload ([`RELOAD`]), first, is the
/// default; Cancel leaves the page as it is.
pub fn reload_for_extensions(names: &[String]) -> Alert {
    let who = match names {
        [] => "Extensions".to_string(),
        [name] => format!("“{name}”"),
        [rest @ .., last] => {
            let rest: Vec<String> = rest.iter().map(|name| format!("“{name}”")).collect();
            format!("{} and “{last}”", rest.join(", "))
        }
    };
    Alert {
        style: AlertStyle::Informational,
        title: "Reload this page?".into(),
        message: format!("{who} can run on it after it reloads."),
        buttons: vec!["Reload".into(), "Cancel".into()],
        destructive: None,
        checkbox: None,
        input: None,
    }
}

/// Close Window's index in [`close_with_downloads`].
pub const CLOSE_WINDOW: usize = 1;

/// Closing this window cancels `count` downloads still in progress (the
/// last Incognito window's). Keep Downloading, first, is the default; Close
/// Window ([`CLOSE_WINDOW`]) cancels them.
pub fn close_with_downloads(count: u32) -> Alert {
    let (title, message) = match count {
        1 => (
            "A download is still in progress".to_string(),
            "Closing this window cancels it.",
        ),
        n => (
            format!("{n} downloads are still in progress"),
            "Closing this window cancels them.",
        ),
    };
    Alert {
        style: AlertStyle::Warning,
        title,
        message: message.into(),
        buttons: vec!["Keep Downloading".into(), "Close Window".into()],
        destructive: Some(CLOSE_WINDOW),
        checkbox: None,
        input: None,
    }
}

/// Delete Space's index in [`delete_space`].
pub const DELETE_SPACE: usize = 1;

/// Another device of the account deleted space `name`, and `count` of its
/// tabs are open here. Not Now, first, is the default: the space goes once
/// they're closed. Delete Space ([`DELETE_SPACE`]) closes them.
pub fn delete_space(name: &str, count: u32) -> Alert {
    let closes = match count {
        1 => "its open tab".to_string(),
        n => format!("its {n} open tabs"),
    };
    Alert {
        style: AlertStyle::Warning,
        title: format!("“{name}” was deleted on another device"),
        message: format!("Deleting it here closes {closes}."),
        buttons: vec!["Not Now".into(), "Delete Space".into()],
        destructive: Some(DELETE_SPACE),
        checkbox: None,
        input: None,
    }
}

/// OK's index in [`page_dialog`].
pub const OK: usize = 0;

/// A page's alert(), confirm() or prompt(), in the page's `message` under
/// Chromium's `title` for the alerting frame ("a.test says"). OK ([`OK`]),
/// first, is the default; Cancel follows when the page asked a question
/// (`cancel`), and a prompt has a field starting with `field`.
pub fn page_dialog(title: &str, message: &str, cancel: bool, field: Option<&str>) -> Alert {
    let mut buttons = vec!["OK".to_string()];
    buttons.extend(cancel.then(|| "Cancel".to_string()));
    Alert {
        style: AlertStyle::Informational,
        title: title.into(),
        message: message.into(),
        buttons,
        destructive: None,
        checkbox: None,
        input: field.map(Into::into),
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
    unsafe {
        begin_sheet(ns_view, alert, |reply| {
            on_answer(reply.map(|reply| reply.button))
        })
    }
    .is_some()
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

/// [`present_sheet`], keeping the sheet so its owner can [`Sheet::end`] it,
/// and answering with the checkbox and the field too. `None` where
/// `present_sheet` is false.
///
/// # Safety
/// `ns_view` must be a live NSView.
#[cfg(target_os = "macos")]
pub unsafe fn begin_sheet(
    ns_view: std::ptr::NonNull<std::ffi::c_void>,
    alert: &Alert,
    on_answer: impl FnOnce(Option<Reply>) + 'static,
) -> Option<Sheet> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSControlStateValueOn, NSModalResponse,
        NSTextField, NSView,
    };
    use objc2_foundation::{NSSize, NSString};

    let mtm = MainThreadMarker::new()?;
    // SAFETY: the caller guarantees a live NSView.
    let view: &NSView = unsafe { ns_view.cast::<NSView>().as_ref() };
    let window = view.window()?;
    let ns_alert = NSAlert::new(mtm);
    ns_alert.setAlertStyle(match alert.style {
        AlertStyle::Informational => NSAlertStyle::Informational,
        AlertStyle::Warning => NSAlertStyle::Warning,
    });
    ns_alert.setMessageText(&NSString::from_str(&alert.title));
    ns_alert.setInformativeText(&NSString::from_str(&alert.message));
    for (index, button) in alert.buttons.iter().enumerate() {
        let button = ns_alert.addButtonWithTitle(&NSString::from_str(button));
        if alert.destructive == Some(index) {
            button.setHasDestructiveAction(true);
        }
    }
    let checkbox = alert.checkbox.as_ref().and_then(|title| {
        ns_alert.setShowsSuppressionButton(true);
        let checkbox = ns_alert.suppressionButton()?;
        checkbox.setTitle(&NSString::from_str(title));
        Some(checkbox)
    });
    let field = alert.input.as_deref().map(|text| {
        let field = NSTextField::textFieldWithString(&NSString::from_str(text), mtm);
        // NSAlert's own text column.
        field.setFrameSize(NSSize::new(300.0, field.frame().size.height));
        ns_alert.setAccessoryView(Some(&field));
        // The field takes the keyboard; Return in it still presses the
        // default button.
        ns_alert.window().setInitialFirstResponder(Some(&field));
        field
    });
    let buttons = alert.buttons.len();
    let on_answer = std::cell::Cell::new(Some(on_answer));
    let handler = block2::RcBlock::new(move |response: NSModalResponse| {
        if let Some(on_answer) = on_answer.take() {
            on_answer(
                button_index(response - NSAlertFirstButtonReturn, buttons).map(|button| Reply {
                    button,
                    checked: checkbox
                        .as_ref()
                        .is_some_and(|c| c.state() == NSControlStateValueOn),
                    text: field.as_ref().map(|field| field.stringValue().to_string()),
                }),
            );
        }
    });
    ns_alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
    Some(Sheet {
        alert: ns_alert,
        window,
    })
}

/// The button an NSAlert response names. Stop and abort responses, which a
/// sheet gets when its window closes under it, name none: an alert whose
/// first button destroys something must never read them as that button.
fn button_index(offset: isize, buttons: usize) -> Option<usize> {
    usize::try_from(offset)
        .ok()
        .filter(|index| *index < buttons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_alert_informs_and_offers_only_ok() {
        let older = catalog_unavailable(true);
        assert!(older.title.contains("made by an older Tangent"));
        assert!(older.message.contains("unchanged"));
        assert!(!older.message.contains("delete"));
        let alert = catalog_unavailable(false);
        assert_eq!(alert.style, AlertStyle::Warning);
        assert_eq!(alert.title, "Saved Spaces are unavailable");
        assert!(alert.message.contains("TANGENT-CATALOG-UNREADABLE"));
        assert!(alert.message.contains("delete TangentSpaces.json"));
        assert_eq!(alert.buttons, ["OK"]);
        assert_eq!(alert.destructive, None);
    }

    #[test]
    fn deleting_a_folder_names_it_counts_its_items_and_can_be_cancelled() {
        let alert = delete_folder_with_contents("Recipes", 3);
        assert_eq!(alert.title, "Delete “Recipes” and the 3 items inside it?");
        assert_eq!(alert.buttons, ["Delete", "Cancel"]);
        assert_eq!(alert.destructive, Some(0));
        assert_eq!(
            delete_folder_with_contents("Recipes", 1).title,
            "Delete “Recipes” and the 1 item inside it?"
        );
    }

    #[test]
    fn removing_an_extension_defaults_to_cancel_and_remove_destroys() {
        let alert = remove_extension("Vault", None, false);
        assert_eq!(alert.title, "Remove “Vault”?");
        assert_eq!(alert.message, "");
        assert_eq!(alert.buttons, ["Cancel", "Remove"]);
        assert_eq!(alert.buttons[REMOVE], "Remove");
        assert_eq!(alert.destructive, Some(REMOVE));
        assert_eq!(alert.checkbox, None);
        let asked = remove_extension("Vault", Some("Cleaner"), true);
        assert_eq!(asked.message, "“Cleaner” wants to remove it.");
        assert_eq!(
            asked.checkbox.as_deref(),
            Some("Report it to the Chrome Web Store")
        );
    }

    #[test]
    fn reloading_for_extensions_names_them_and_defaults_to_reload() {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let one = reload_for_extensions(&names(&["Vault"]));
        assert_eq!(one.title, "Reload this page?");
        assert_eq!(one.message, "“Vault” can run on it after it reloads.");
        assert_eq!(one.buttons[RELOAD], "Reload");
        assert_eq!(one.destructive, None);
        assert_eq!(
            reload_for_extensions(&names(&["A", "B", "C"])).message,
            "“A”, “B” and “C” can run on it after it reloads."
        );
        assert_eq!(
            reload_for_extensions(&[]).message,
            "Extensions can run on it after it reloads."
        );
    }

    #[test]
    fn closing_with_downloads_counts_them_and_defaults_to_keeping_them() {
        let one = close_with_downloads(1);
        assert_eq!(one.title, "A download is still in progress");
        assert_eq!(one.message, "Closing this window cancels it.");
        assert_eq!(one.buttons, ["Keep Downloading", "Close Window"]);
        assert_eq!(one.destructive, Some(CLOSE_WINDOW));
        assert_eq!(
            close_with_downloads(2).title,
            "2 downloads are still in progress"
        );
    }

    #[test]
    fn a_space_deleted_elsewhere_stays_by_default() {
        let one = delete_space("School", 1);
        assert_eq!(one.title, "“School” was deleted on another device");
        assert_eq!(one.message, "Deleting it here closes its open tab.");
        assert_eq!(one.buttons, ["Not Now", "Delete Space"]);
        assert_eq!(one.destructive, Some(DELETE_SPACE));
        assert_eq!(
            delete_space("School", 3).message,
            "Deleting it here closes its 3 open tabs."
        );
    }

    #[test]
    fn a_page_dialog_says_the_pages_words_and_offers_ok_first() {
        let alert = page_dialog("a.test says", "Hi", false, None);
        assert_eq!(
            (alert.title.as_str(), alert.message.as_str()),
            ("a.test says", "Hi")
        );
        assert_eq!(alert.buttons, ["OK"]);
        assert_eq!(alert.input, None);
        let prompt = page_dialog("a.test says", "Name?", true, Some("Ada"));
        assert_eq!(prompt.buttons, ["OK", "Cancel"]);
        assert_eq!(prompt.input.as_deref(), Some("Ada"));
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
