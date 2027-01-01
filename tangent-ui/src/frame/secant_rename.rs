//! The sidebar's inline rename: a field over the row being renamed, or over the
//! top of the sidebar for a space.
//!
//! The open rename and its text are [`WindowState`]'s: an edit is written
//! there, and a commit or a cancel runs `end_rename`, which reads it. So what
//! reaches the host is decided in one place.
//!
//! [`WindowState`]: crate::state::WindowState

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::chrome::spacing::{ICON, ICON_GAP, INDENT, ROW_HEIGHT, ROW_LEAD, ROW_TRAIL};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::sidebar::{RENAME_LABEL, RenamePress};
use crate::host_event::HostEvent;
use crate::state::Rename;
use crate::theme::Theme;

/// The field's key.
pub(crate) const FIELD: &str = "rename-field";

/// The open rename, with the opening it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RenameModel {
    pub rename: Rename,
    /// Counted by the overlay's root: a new opening is a new field.
    pub serial: u64,
    pub plate: Hsla,
    pub radius: f32,
    pub text: f32,
}

impl RenameModel {
    pub(crate) fn capture(rename: Rename, theme: &Theme) -> Self {
        Self {
            rename,
            serial: 0,
            plate: theme.input_bg,
            radius: theme.radius.sm.into(),
            text: theme.text.sidebar_row.into(),
        }
    }
}

/// The field itself, its text starting from the rename's seed.
fn editor(cx: &mut Cx, model: &RenameModel, on_enter: Option<HostEvent>, host: &Rc<Host>) -> El {
    let seed = model.rename.seed.clone();
    let value = cx.state(&format!("rename-{}", model.serial), move || seed);
    let (edit, commit, cancel) = (host.clone(), host.clone(), host.clone());
    // Single-line field text draws from the top of its content box; pad
    // vertically so the 12-13pt glyphs sit centered inside the 28pt box
    // (`ROW_HEIGHT - 8.0`) on the exact baseline of the row title.
    let vpad = ((ROW_HEIGHT - 8.0 - model.text * 1.25) * 0.5).max(3.0);
    field(value)
        .key(FIELD)
        .label(RENAME_LABEL)
        .font_size(model.text)
        .weight(500.0)
        .focus_ring(false)
        .padding_xy(6.0, vpad)
        .radius(model.radius)
        .squircle()
        .fill(paint(model.plate))
        .hairline(Ink::Focus)
        .border_place(secant::paint::BorderPlace::Inside)
        .on_edit(move |_, text| {
            edit.request(RootRequest::Rename(RenamePress::Edit(text.to_string())))
        })
        .on_submit(move |act| {
            if let Some(event) = &on_enter {
                commit.emit(event.clone());
            }
            // The keyboard goes with the field.
            act.blur();
            commit.request(RootRequest::Rename(RenamePress::Commit));
        })
        .shortcut_through("escape", move |act| {
            act.blur();
            cancel.request(RootRequest::Rename(RenamePress::Cancel));
        })
}

/// `row` with the field over its title, `depth` levels in. `on_enter` is what
/// Enter also tells the host first: a Today row is a focusable tab, and Enter
/// activates it on the way to the commit.
pub(crate) fn over_row(
    cx: &mut Cx,
    row: El,
    depth: u8,
    model: &RenameModel,
    on_enter: Option<HostEvent>,
    host: &Rc<Host>,
) -> El {
    let left = ROW_LEAD + f32::from(depth) * INDENT + ICON + ICON_GAP;
    row.child(
        editor(cx, model, on_enter, host)
            .left(left)
            .right(ROW_TRAIL)
            .top(4.0)
            .height(ROW_HEIGHT - 8.0),
    )
}

/// The space's name being edited, over its place in the space header.
pub(crate) fn over_header(cx: &mut Cx, model: &RenameModel, host: &Rc<Host>) -> El {
    editor(cx, model, None, host)
        .left(ROW_LEAD + ICON + ICON_GAP)
        .right(ROW_TRAIL)
        .top(4.0)
        .height(ROW_HEIGHT - 8.0)
}
