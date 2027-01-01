//! The host's `NSTextInputClient`: what the input method asks of the focused
//! field and what it does to it. The field is the one authority; the host holds
//! no copy of its text, selection or composition, and asks each time.
//!
//! Queries count in UTF-16 units of the text as shown (a composition in
//! place; a secure field's bullets, so no answer says anything about the
//! secret). Every edit is one input through the root's gateway, then the
//! same request drain and frame wake as a key.

use super::{WindowEntry, run_overlay_requests, secant_overlay};

/// `window_text_input_range`'s `which`.
const SELECTION: u32 = 0;
const MARKED: u32 = 1;
const WHOLE: u32 = 2;

/// Whether the host should make a text-input client for this window.
pub(crate) fn supported(entry: &WindowEntry) -> bool {
    entry.secant_overlay().is_some()
}

/// Ask the live tree. A busy root (a call from inside its own frame) answers
/// nothing, which an input method reads as "no text here".
fn read<R>(entry: &WindowEntry, query: impl FnOnce(&secant::Ui) -> Option<R>) -> Option<R> {
    let overlay = entry.secant_overlay()?;
    let overlay = overlay.try_borrow().ok()?;
    query(overlay.read_ui())
}

/// One edit, through the root's input gateway.
fn edit(entry: &WindowEntry, input: impl FnOnce(&mut secant_overlay::OverlayRoot) -> bool) -> bool {
    let Some(overlay) = entry.secant_overlay() else {
        return false;
    };
    let handled = secant_overlay::dispatch(&overlay, |overlay| input(overlay.root()));
    run_overlay_requests(entry, &overlay);
    handled
}

/// Where the candidate window belongs, in window points; `Some` exactly
/// while a field holds the keyboard.
pub(crate) fn rect(entry: &WindowEntry) -> Option<[f32; 4]> {
    read(entry, secant::Ui::text_input_rect)
}

/// The focused field is a password: the host gives it no input context, so
/// no input method or candidate window ever sees what is typed.
pub(crate) fn secure(entry: &WindowEntry) -> bool {
    read(entry, |ui| {
        ui.focused_key()
            .map(super::secant_surfaces::is_password_field)
    })
    .unwrap_or(false)
}

pub(crate) fn range(entry: &WindowEntry, which: u32) -> Option<(u32, u32)> {
    let (location, length) = read(entry, |ui| match which {
        SELECTION => ui.focused_field_selection_utf16(),
        MARKED => ui.focused_field_marked_utf16(),
        WHOLE => ui
            .focused_field_substring_utf16(0, usize::MAX)
            .map(|text| (0, text.encode_utf16().count())),
        _ => None,
    })?;
    Some((u32::try_from(location).ok()?, u32::try_from(length).ok()?))
}

pub(crate) fn substring(entry: &WindowEntry, location: u32, length: u32) -> Option<Vec<u16>> {
    read(entry, |ui| {
        ui.focused_field_substring_utf16(location as usize, length as usize)
    })
    .map(|text| text.encode_utf16().collect())
}

pub(crate) fn select(entry: &WindowEntry, location: u32, length: u32) -> bool {
    edit(entry, |root| {
        root.select_text(location as usize, length as usize)
    })
}

pub(crate) fn commit(entry: &WindowEntry, text: &str) -> bool {
    edit(entry, |root| root.commit_text(text))
}

pub(crate) fn compose(entry: &WindowEntry, text: &str, selection: Option<(u32, u32)>) -> bool {
    edit(entry, |root| {
        root.compose_text(
            text,
            selection.map(|(location, length)| (location as usize, length as usize)),
        )
    })
}

/// Accept the composition; its length in UTF-16 units.
pub(crate) fn confirm(entry: &WindowEntry) -> u32 {
    let mut length = 0;
    edit(entry, |root| {
        length = root.confirm_composition();
        length > 0
    });
    length
}
