//! The Create a Profile sheet: a modal over the whole window, opened from a
//! space's draft or to rebind a space.
//!
//! The controller and the name are the frame's
//! ([`super::space_ftux::ProfileCreationController`] and its input): an edit is
//! written there and Create and Cancel run its own gateways, which decide
//! whether there is anything to do.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::{Finish, Kit, Themed};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::space_ftux::{PROFILE_CANCEL_LABEL, PROFILE_CREATE_LABEL, PROFILE_CREATING_LABEL, PROFILE_NAME_LABEL, PROFILE_SHEET_NOTE, PROFILE_SHEET_TITLE, ProfilePress, ProfileSheetProjection};
use crate::components::BUTTON_HEIGHT;
use crate::theme::Theme;

/// The sheet's name field.
pub(crate) const FIELD: &str = "profile-sheet-name";
/// The layer over the window.
const LAYER: &str = "profile-sheet-layer";

/// The sheet, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileSheetModel {
    pub sheet: ProfileSheetProjection,
    pub width: f32,
    pub padding: f32,
    pub gap: f32,
    pub section: f32,
    pub radius: f32,
    pub field_radius: f32,
    pub title: f32,
    pub text: f32,
    pub caption: f32,
    pub scrim: Hsla,
    pub fill: Hsla,
    pub field: Hsla,
    pub error: Hsla,
}

impl ProfileSheetModel {
    pub(crate) fn capture(sheet: ProfileSheetProjection, theme: &Theme) -> Self {
        Self {
            sheet,
            width: f32::from(theme.space.xl) * 24.0,
            padding: f32::from(theme.space.xl) + f32::from(theme.space.md),
            gap: theme.space.md.into(),
            section: f32::from(theme.space.lg) * 2.0,
            radius: theme.radius.panel.into(),
            field_radius: theme.radius.md.into(),
            title: theme.text.greeting.into(),
            text: theme.text.sidebar_row.into(),
            caption: theme.text.caption.into(),
            scrim: theme.overlay,
            fill: theme.palette_bg,
            field: theme.surface_active,
            error: theme.badge_bg,
        }
    }
}

/// A push button: acts as the button goes down and, like a macOS button,
/// leaves the keyboard in the field.
fn button(cx: &Cx, label: &str, primary: bool, enabled: bool, press: ProfilePress, host: &Rc<Host>) -> El {
    let theme = cx.kit_theme().clone();
    let base = row()
        .height(BUTTON_HEIGHT)
        .padding_xy(16.0, 0.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(BUTTON_HEIGHT * 0.32)
        .squircle()
        .role(Role::Button)
        .label(label.to_string());
    let base = if primary && enabled { base.finish_elevated(cx, Finish::Sheen, theme.accent, 0) } else { secant_kit::in_surface(base, &theme) };
    let base = base.child(text(label.to_string()).font_size(13.0).weight(600.0).ink(Ink::Primary).decorative());
    if !enabled {
        return base.disabled(true).opacity(0.45);
    }
    let host = host.clone();
    base.cursor(Cursor::Pointer).on_press_down(move |_| host.request(RootRequest::Profile(press.clone())))
}

pub(crate) fn element(cx: &mut Cx, model: &ProfileSheetModel, host: &Rc<Host>) -> El {
    let sheet = &model.sheet;
    let name = cx.state(&format!("profile-name-{}", sheet.generation), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let name_field = field(name)
        .key(FIELD)
        .fill_width()
        .font_size(model.text)
        .focus_ring(false)
        .placeholder(PROFILE_NAME_LABEL)
        .label(PROFILE_NAME_LABEL)
        .disabled(sheet.creating)
        .on_edit(move |_, value| edit.request(RootRequest::Profile(ProfilePress::Name(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::Profile(ProfilePress::Submit)));
    let name_row = row()
        .fill_width()
        .height(BUTTON_HEIGHT)
        .padding_xy(12.0, 0.0)
        .align(Align::Center)
        .radius(model.field_radius)
        .fill(paint(model.field))
        .child(name_field);
    let create_label = if sheet.creating { PROFILE_CREATING_LABEL } else { PROFILE_CREATE_LABEL };
    let actions = row()
        .fill_width()
        .gap(model.gap)
        .justify(Justify::End)
        .child(button(cx, PROFILE_CANCEL_LABEL, false, !sheet.creating, ProfilePress::Cancel, host))
        .child(button(cx, create_label, true, !sheet.creating && !sheet.name_empty, ProfilePress::Submit, host));
    let mut panel = column()
        .role(Role::Dialog)
        .label(PROFILE_SHEET_TITLE)
        .width(model.width)
        .padding(model.padding)
        .radius(model.radius)
        .squircle()
        .fill(paint(model.fill))
        .elevation(cx, 3)
        .child(text(PROFILE_SHEET_TITLE).font_size(model.title).weight(700.0).ink(Ink::Primary).decorative())
        .child(el().height(model.gap).decorative())
        .child(text(PROFILE_SHEET_NOTE).font_size(model.text).ink(Ink::Quiet).decorative())
        .child(el().height(model.section).decorative())
        .child(name_row);
    if let Some(error) = &sheet.error {
        panel = panel.child(el().height(model.gap).decorative()).child(text(error.clone()).font_size(model.caption).ink(paint(model.error)));
    }
    panel = panel.child(el().height(model.section).decorative()).child(actions);
    column()
        .key(LAYER)
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(paint(model.scrim))
        // Modal: a left press anywhere is the sheet's, and nothing under it
        // is reachable; it leaves the keyboard where it is.
        .press_keeps_focus()
        .on_press_down(|_| {})
        .child(panel)
}
