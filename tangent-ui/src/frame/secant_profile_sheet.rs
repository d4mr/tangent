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
use secant_kit::{Finish, Kit, Material, Themed};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::secant_space_draft::{FIELD_RADIUS, name_input};
use super::secant_surfaces::{glazed, sunk};
use super::space_ftux::{
    PROFILE_CANCEL_LABEL, PROFILE_CREATE_LABEL, PROFILE_CREATING_LABEL, PROFILE_NAME_LABEL,
    PROFILE_SHEET_NOTE, PROFILE_SHEET_TITLE, ProfilePress, ProfileSheetProjection,
};
use crate::components::BUTTON_HEIGHT;
use crate::theme::Theme;

/// The sheet's name field.
pub(crate) const FIELD: &str = "profile-sheet-name";
/// The layer over the window.
const LAYER: &str = "profile-sheet-layer";
const PANEL_RADIUS: f32 = 20.0;

/// The sheet, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileSheetModel {
    pub sheet: ProfileSheetProjection,
    pub width: f32,
    pub padding: f32,
    pub gap: f32,
    pub section: f32,
    pub title: f32,
    pub text: f32,
    pub caption: f32,
    pub scrim: Hsla,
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
            title: theme.text.greeting.into(),
            text: theme.text.sidebar_row.into(),
            caption: theme.text.caption.into(),
            scrim: theme.overlay,
            error: theme.badge_bg,
        }
    }
}

/// A push button: acts as the button goes down and, like a macOS button,
/// leaves the keyboard in the field.
fn button(
    cx: &Cx,
    label: &str,
    primary: bool,
    enabled: bool,
    press: ProfilePress,
    host: &Rc<Host>,
) -> El {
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
    let base = if primary && enabled {
        base.finish_elevated(cx, Finish::Sheen, theme.accent, 0)
    } else {
        secant_kit::in_surface(base, &theme)
    };
    let base = base.child(
        text(label.to_string())
            .font_size(13.0)
            .weight(600.0)
            .ink(Ink::Primary)
            .decorative(),
    );
    if !enabled {
        return base.disabled(true).opacity(0.45);
    }
    let host = host.clone();
    base.cursor(Cursor::Pointer)
        .press_scale(0.97)
        .on_press_down(move |_| host.request(RootRequest::Profile(press.clone())))
}

pub(crate) fn element(
    cx: &mut Cx,
    model: &ProfileSheetModel,
    host: &Rc<Host>,
    over_draft: bool,
) -> El {
    let sheet = &model.sheet;
    let name = cx.state(&format!("profile-name-{}", sheet.generation), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let name_field = name_input(name, FIELD, PROFILE_NAME_LABEL, model.text, 12.0, 12.0)
        .fill_width()
        .radius(FIELD_RADIUS)
        .squircle()
        .disabled(sheet.creating)
        .on_edit(move |_, value| {
            edit.request(RootRequest::Profile(ProfilePress::Name(value.to_string())))
        })
        .on_submit(move |_| submit.request(RootRequest::Profile(ProfilePress::Submit)));
    let name_row = sunk(name_field, cx.theme());
    let create_label = if sheet.creating {
        PROFILE_CREATING_LABEL
    } else {
        PROFILE_CREATE_LABEL
    };
    let actions = row()
        .fill_width()
        .gap(model.gap)
        .justify(Justify::End)
        .child(button(
            cx,
            PROFILE_CANCEL_LABEL,
            false,
            !sheet.creating,
            ProfilePress::Cancel,
            host,
        ))
        .child(button(
            cx,
            create_label,
            true,
            !sheet.creating && !sheet.name_empty,
            ProfilePress::Submit,
            host,
        ));
    let panel = column()
        .width(model.width)
        .padding(model.padding)
        .radius(PANEL_RADIUS);
    // The space draft hides the page. A rebind may instead sit above a
    // live page with no capture, so use the prompt cards' denser frosting.
    let panel = if over_draft {
        panel
            .squircle()
            .clip()
            .material(cx, Material::Thick)
            .floating(cx, 4)
    } else {
        glazed(panel, cx, 4)
    };
    let mut panel = panel
        .role(Role::Dialog)
        .label(PROFILE_SHEET_TITLE)
        .child(
            text(PROFILE_SHEET_TITLE)
                .font_size(model.title)
                .weight(700.0)
                .ink(Ink::Primary)
                .decorative(),
        )
        .child(el().height(model.gap).decorative())
        .child(
            text(PROFILE_SHEET_NOTE)
                .font_size(model.text)
                .ink(Ink::Quiet)
                .decorative(),
        )
        .child(el().height(model.section).decorative())
        .child(name_row);
    if let Some(error) = &sheet.error {
        panel = panel.child(el().height(model.gap).decorative()).child(
            text(error.clone())
                .font_size(model.caption)
                .ink(paint(model.error)),
        );
    }
    panel = panel
        .child(el().height(model.section).decorative())
        .child(actions);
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

#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, themes};
    use super::*;

    #[test]
    fn profile_name_accepts_pointer_selection_inside_the_modal() {
        let host = host();
        let sheet = ProfileSheetProjection {
            generation: 1,
            creating: false,
            name_empty: true,
            error: None,
        };
        let model = ProfileSheetModel::capture(sheet, &Theme::default_dark());
        let (_, spec) = themes().next().unwrap();
        let mut ui = Ui::new(spec, move |cx| element(cx, &model, &host, true));
        ui.frame(900.0, 640.0, 0.0);
        assert!(ui.focus_key(FIELD));
        ui.input(Input::Commit {
            text: "Work".into(),
        });
        ui.frame(900.0, 640.0, 0.016);
        assert_eq!(ui.focused_field_selection_utf16(), Some((4, 0)));
        let [left, top, width, height] = ui.rect_of_key(FIELD).unwrap();
        let y = top + height / 2.0;
        ui.input(Input::PointerDown { x: left + 0.5, y });
        assert_eq!(
            ui.focused_field_selection_utf16(),
            Some((0, 0)),
            "press places the caret"
        );
        ui.input(Input::PointerMove {
            x: left + width - 1.0,
            y,
        });
        ui.input(Input::PointerUp {
            x: left + width - 1.0,
            y,
        });
        assert_eq!(
            ui.focused_field_selection_utf16(),
            Some((0, 4)),
            "drag selects the name"
        );
    }

    #[test]
    fn profile_sheet_has_frosted_glass_and_a_local_name_well() {
        for (_, spec) in themes().take(2) {
            for over_draft in [true, false] {
                let host = host();
                let sheet = ProfileSheetProjection {
                    generation: 1,
                    creating: false,
                    name_empty: true,
                    error: None,
                };
                let model = ProfileSheetModel::capture(sheet, &Theme::default_dark());
                let mut ui = Ui::new(spec, move |cx| element(cx, &model, &host, over_draft));
                ui.frame(900.0, 640.0, 0.0);
                let panel = ui
                    .scene()
                    .quads()
                    .find(|q| q.backdrop.is_some())
                    .expect("frosted glass");
                assert!(panel.squircle && panel.radii == [PANEL_RADIUS; 4]);
                let rect = ui.rect_of_key(FIELD).unwrap();
                let well = |ui: &Ui| {
                    let q = ui
                        .scene()
                        .quads()
                        .find(|q| q.rect == rect)
                        .expect("name well");
                    assert!(q.squircle && q.radii == [FIELD_RADIUS; 4]);
                    let dark = spec.appearance == Appearance::Dark;
                    assert_eq!(ui.scene().shadows_of(q).iter().any(|s| s.inset), dark);
                    if !dark {
                        assert!(q.border_gradient.is_none());
                    }
                    q.color
                };
                let rest = well(&ui);
                ui.input(Input::PointerMove { x: 12.0, y: 12.0 });
                ui.frame(900.0, 640.0, 0.5);
                assert_eq!(well(&ui), rest, "hovering the scrim");
                let (x, y) = ui.find_label(PROFILE_NAME_LABEL).unwrap();
                ui.input(Input::PointerMove { x, y });
                ui.frame(900.0, 640.0, 0.5);
                assert_ne!(well(&ui), rest, "hovering the field");
            }
        }
    }
}
