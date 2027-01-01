//! Presents [`crate::extension_refusals`] on macOS.
//!
//! The notice is a real native sheet ([`crate::alerts`]) on the window the
//! user is in: "<Extension> tried to open a new window" / "Tangent doesn't
//! support that yet.", [OK] (default) and [Send Feedback…]. [Send
//! Feedback…] opens the feedback form as a card in that window's surfaces
//! layer, in Tangent's own style (`frame/surfaces.rs`); it never imitates a
//! native alert. The model decides what is shown; this module only presents
//! the notice and hands its answer back.

use crate::extension_refusals::{AlertId, ExtensionRefusal, RefusalAlert, SEND_FEEDBACK};
use crate::frame;
use crate::state::BROWSER;

/// The host reported a refusal: shows a notice when the model says to.
pub fn report(refusal: ExtensionRefusal) {
    let Some(id) = BROWSER.with(|browser| browser.borrow_mut().extension_refusals.report(refusal))
    else {
        return;
    };
    let notice = BROWSER.with(|browser| {
        browser
            .borrow()
            .extension_refusals
            .alert(id)
            .map(RefusalAlert::notice)
    });
    let (Some(notice), Some((handle, entry))) = (notice, frame::alert_window()) else {
        BROWSER.with(|browser| browser.borrow_mut().extension_refusals.forget_unshown(id));
        return;
    };
    entry.state.borrow_mut().hold_extension_alert(id);
    // Presented outside every borrow: attaching a sheet moves key status,
    // which reaches the host and can call back in.
    // SAFETY: the entry is live, so its host view is.
    let presented = unsafe {
        crate::alerts::present_sheet(entry.window.ns_view(), &notice, move |answer| {
            answered(handle, id, answer)
        })
    };
    if !presented {
        entry.state.borrow_mut().drop_unshown_extension_alert(id);
    }
}

/// The notice closed with `answer` (`None` when no button was pressed).
/// [Send Feedback…] opens the form in the window the notice was on; anything
/// else, or a window that has since gone, settles the alert.
fn answered(handle: u64, id: AlertId, answer: Option<usize>) {
    let Some(entry) = frame::window_entry(handle) else {
        BROWSER.with(|browser| browser.borrow_mut().extension_refusals.dismiss(id));
        return;
    };
    if answer == Some(SEND_FEEDBACK) {
        BROWSER.with(|browser| browser.borrow_mut().extension_refusals.open_form(id));
    } else {
        entry.state.borrow_mut().settle_extension_alert(id);
    }
    frame::notify_window(&entry);
}
