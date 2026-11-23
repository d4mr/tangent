//! The new space's draft: "Create a Space" in the sidebar's sheet, over the
//! draft's projection ([`DraftProjection`]).
//!
//! The draft controller stays the authority on what the draft holds, whether it
//! may be created and when it closes. Every edit and press goes back to it
//! ([`DraftPress`]): the name field's text and Enter, the icon, profile and
//! theme rows, the profile menu, Create Space, Cancel and the root's Escape.
//!
//! Parts the kit does not have yet are built here from kit primitives in
//! its style, for the kit to absorb: the field row (an icon button and a
//! bare field on one hairline row), the lead glyphs (Lucide's user-round
//! and palette), a menu row with a check, and the hover note.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant::vector::{Icon, Path};
use secant_kit::chrome::{Glyph, glyph};
use secant_kit::{Finish, Kit, Themed};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::space_ftux::{self as ftux, DraftPress, DraftProjection};
use crate::theme::Theme;

/// The name field's key: focus follows it.
pub(crate) const FIELD: &str = "space-draft-name";
/// The profile row: the menu hangs under it.
pub(crate) const PROFILE_ROW: &str = "space-draft-profile";
/// The profile menu's panel: the glass the overlay publishes for it.
pub(crate) const MENU: &str = "space-draft-menu";
/// The hover group the profile row's note shows in.
const INFO_GROUP: &str = "space-draft-info";

/// The draft for one window, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraftModel {
    pub draft: DraftProjection,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub row_height: f32,
    pub row_radius: f32,
    pub small_radius: f32,
    pub panel_radius: f32,
    /// The title's size, the rows' text size, the caption's and the
    /// space icon's.
    pub title: f32,
    pub text: f32,
    pub caption: f32,
    pub glyph: f32,
    pub edge: Hsla,
    pub edge_strong: Hsla,
    pub hover: Hsla,
    pub press: Hsla,
    pub error_ink: Hsla,
    /// The profile row in the last layout (window points): where the menu
    /// hangs. Filled in by the overlay, not the capture.
    pub anchor: Option<[f32; 4]>,
}

impl DraftModel {
    pub(crate) fn capture(draft: DraftProjection, theme: &Theme) -> Self {
        Self {
            draft,
            xs: theme.space.xs.into(),
            sm: theme.space.sm.into(),
            md: theme.space.md.into(),
            lg: theme.space.lg.into(),
            xl: theme.space.xl.into(),
            row_height: crate::components::MENU_ROW_HEIGHT,
            row_radius: theme.radius.md.into(),
            small_radius: theme.radius.sm.into(),
            panel_radius: theme.radius.panel.into(),
            title: theme.text.greeting.into(),
            text: theme.text.sidebar_row.into(),
            caption: theme.text.caption.into(),
            glyph: theme.text.space_title.into(),
            edge: theme.border,
            edge_strong: theme.border_strong,
            hover: theme.surface_hover,
            press: theme.surface_active,
            error_ink: theme.badge_bg,
            anchor: None,
        }
    }
}

/// Lucide's user-round and palette, on the kit glyphs' 24-unit box and stroke.
fn lead_glyph(which: &str) -> Icon {
    const STROKE: f32 = 1.7;
    let stroke = |d: &str| Path::parse(d).expect("a valid glyph path").stroke(STROKE);
    let dot = |x: f32, y: f32| Path::circle(x, y, 1.1).fill();
    let shapes = match which {
        crate::icons::USER_ROUND => vec![Path::circle(12.0, 8.0, 5.0).stroke(STROKE), stroke("M20 21a8 8 0 0 0-16 0")],
        _ => vec![
            stroke("M12 22a1 1 0 0 1 0-20 10 9 0 0 1 10 9 5 5 0 0 1-5 5h-2.25a1.75 1.75 0 0 0-1.4 2.8l.3.4a1.75 1.75 0 0 1-1.4 2.8z"),
            dot(13.5, 6.5),
            dot(17.5, 10.5),
            dot(6.5, 12.5),
            dot(8.5, 7.5),
        ],
    };
    Icon::new([0.0, 0.0, 24.0, 24.0], shapes)
}

/// The space's icon: an emoji as itself. Tangent's Phosphor presets have
/// no kit glyph yet, so they show the kit's globe (as the rail's flag).
fn space_icon(value: &str, size: f32) -> El {
    match crate::space_icon::parse(value) {
        crate::space_icon::SpaceIconValue::Emoji(emoji) => text(emoji.to_string()).font_size(size).decorative(),
        _ => icon(&glyph(Glyph::Globe)).size(size, size).ink(Ink::Primary).decorative(),
    }
}

/// Act as the primary button goes down, without taking the press from the host.
fn on_pointer(el: El, handler: Rc<dyn Fn(&mut Act)>) -> El {
    el.on_pointer_down(move |act, p| {
        if p.button == secant::Button::Primary && !p.modifiers.ctrl {
            handler(act);
        }
    })
}

/// Assistive technology's press (and Enter or Space, were it focused),
/// not taken from the host either; the pointer's acted going down.
fn on_activate(el: El, handler: Rc<dyn Fn(&mut Act)>) -> El {
    el.on_press_through(move |act| {
        if !act.by_pointer() {
            handler(act);
        }
    })
}

/// [`on_pointer`] and [`on_activate`] on one control.
fn on_down(el: El, handler: impl Fn(&mut Act) + 'static) -> El {
    let handler: Rc<dyn Fn(&mut Act)> = Rc::new(handler);
    on_activate(on_pointer(el, handler.clone()), handler)
}

/// The sheet's push button, in the kit button's look (a sheen for the primary,
/// the surface wash for the other) but, like a macOS button, not focused by a
/// press: the kit button is.
fn sheet_button(cx: &Cx, label: &str, primary: bool, enabled: bool, handler: impl Fn(&mut Act) + 'static) -> El {
    let height = crate::components::BUTTON_HEIGHT;
    let theme = cx.kit_theme().clone();
    let el = row()
        .fill_width()
        .height(height)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(height * 0.32)
        .squircle()
        .role(Role::Button)
        .label(label.to_string());
    let el = if primary { el.finish_elevated(cx, Finish::Sheen, theme.accent, 0) } else { secant_kit::in_surface(el, &theme) };
    let el = el.child(text(label.to_string()).font_size(13.0).weight(600.0).ink(Ink::Primary));
    if enabled { on_down(el.cursor(Cursor::Pointer), handler) } else { el.disabled(true).opacity(0.45) }
}

/// The sheet: the draft's column, in the sidebar's room above the rail.
pub(crate) fn element(cx: &mut Cx, model: &DraftModel, host: &Rc<Host>) -> El {
    let draft = &model.draft;
    let editable = draft.interactive && !draft.submitting;
    let menu_open = draft.menu.is_some_and(|(open, _)| open);
    let ask = |press: DraftPress| {
        let host = host.clone();
        move |_: &mut Act| host.request(RootRequest::Draft(press.clone()))
    };
    let (hover, press, edge, edge_strong) = (paint(model.hover), paint(model.press), paint(model.edge), paint(model.edge_strong));
    // The sidebar's row language: a hairline at rest that fills under the
    // pointer, and firms and fills while it holds focus.
    let field_row = |key: &str| {
        row()
            .key(key)
            .fill_width()
            .height(model.row_height)
            .padding_xy(model.md, 0.0)
            .gap(model.md)
            .align(Align::Center)
            .radius(model.row_radius)
            .squircle()
            .border(1.0, edge.clone())
            .border_place(BorderPlace::Inside)
    };
    let lift = {
        let (hover, edge_strong) = (hover.clone(), edge_strong.clone());
        move |row: El| row.fill(hover.clone()).border(1.0, edge_strong.clone())
    };
    let hovers = |row: El| {
        let hover = hover.clone();
        if editable { row.hover(move |s| s.fill(hover.clone())) } else { row }
    };
    let lead = |which: &str| {
        icon(&lead_glyph(which))
            .size(model.glyph, model.glyph)
            .ink(Ink::Quiet)
            .decorative()
    };

    // The name row: the icon button, then the bare field.
    let name = cx.state(&format!("space-draft-name-{}", draft.generation), String::new);
    let (edit, submit, discard) = (host.clone(), host.clone(), host.clone());
    let name_field = field(name)
        .key(FIELD)
        .grow()
        .font_size(model.text)
        .focus_ring(false)
        .placeholder(ftux::DRAFT_NAME_PLACEHOLDER)
        .label(ftux::DRAFT_NAME_PLACEHOLDER)
        .disabled(draft.submitting)
        .on_edit(move |_, value| edit.request(RootRequest::Draft(DraftPress::Name(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::Draft(DraftPress::Submit)))
        // Escape discards the draft, as the root's does (the nearest shortcut
        // wins), and the keyboard goes with the field.
        .shortcut_through("escape", move |act| {
            act.blur();
            discard.request(RootRequest::Draft(DraftPress::Cancel));
        });
    let side = model.row_height - model.sm;
    let mut chooser = stack()
        .size(side, side)
        .radius(model.small_radius)
        .role(Role::Button)
        .label(ftux::DRAFT_ICON_LABEL)
        .disabled(!editable)
        .child(column().fill_width().fill_height().align(Align::Center).justify(Justify::Center).child(space_icon(&draft.icon, model.glyph)));
    if editable {
        let press = press.clone();
        chooser = on_down(chooser.cursor(Cursor::Pointer).hover(move |s| s.fill(press.clone())), ask(DraftPress::IconPicker));
    }
    let name_row = hovers(field_row("space-draft-name-row").padding_sides([model.xs, 0.0, model.md, 0.0]).gap(model.sm).cursor(Cursor::Text))
        .child(chooser)
        .child(name_field);

    // The profile row is the picker: the chosen profile's name is its text.
    let mut picker = row()
        .grow()
        .gap(model.sm)
        .align(Align::Center)
        .role(Role::Button)
        .label(ftux::DRAFT_PROFILE_LABEL)
        .value(draft.profile.clone())
        .expanded(menu_open)
        .disabled(!editable)
        .child(text(draft.profile.clone()).font_size(model.text).ink(Ink::Primary).truncate())
        .child(icon(&glyph(Glyph::ChevronDown)).size(model.caption, model.caption).ink(Ink::Faint).decorative());
    let mut profile_row = hovers(field_row(PROFILE_ROW)).child(lead(crate::icons::USER_ROUND));
    if editable {
        // The row takes the pointer; the picker, which is named, the press
        // from assistive technology (a pressable row would be named by its
        // words and hide the picker and the info button).
        let toggle: Rc<dyn Fn(&mut Act)> = Rc::new(ask(DraftPress::ProfileMenu(!menu_open)));
        picker = on_activate(picker.cursor(Cursor::Pointer), toggle.clone());
        profile_row = on_pointer(profile_row.cursor(Cursor::Pointer), toggle);
    }
    if menu_open {
        profile_row = lift(profile_row);
    }
    let info_side = model.row_height - model.lg;
    let mut info = stack()
        .size(info_side, info_side)
        .radius(info_side / 2.0)
        .group(INFO_GROUP)
        .role(Role::Button)
        .label(ftux::DRAFT_PROFILE_INFO_LABEL)
        .child(
            column()
                .fill_width()
                .fill_height()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(icon(&glyph(Glyph::Info)).size(model.text, model.text).ink(Ink::Faint).decorative()),
        );
    if editable {
        // Its press is its own: the row's menu does not open under it.
        let hover = hover.clone();
        info = info.cursor(Cursor::Pointer).hover(move |s| s.fill(hover.clone())).on_press_down(|_| {});
    }
    let profile_row = profile_row.child(picker).child(info);

    // The note hangs off the row, edge to edge (the menu is the root's:
    // see [`menu_layer`]).
    let mut profile = stack().fill_width().height(model.row_height).child(profile_row);
    if editable && !menu_open {
        let note = column()
            .fill_width()
            .offset(0.0, -(model.row_height + model.sm))
            .padding(model.md)
            .radius(model.panel_radius)
            .squircle()
            .material(cx, secant_kit::Material::Regular)
            .elevation(cx, 3)
            .opacity(0.0)
            .group_hover(INFO_GROUP, |s| s.opacity(1.0))
            .pass_through()
            .decorative()
            .child(text(ftux::DRAFT_PROFILE_INFO).font_size(model.caption).ink(Ink::Quiet).wrap());
        profile = profile.child(note);
    }

    let mut theme_row = hovers(field_row("space-draft-theme"))
        .role(Role::Button)
        .label(ftux::DRAFT_THEME_LABEL)
        .disabled(!editable)
        .child(lead(crate::icons::PALETTE))
        .child(text(ftux::DRAFT_THEME_LABEL).font_size(model.text).ink(Ink::Primary).truncate().grow())
        // The theme this space will wear, as a swatch of its frame.
        .child(el().size(model.glyph, model.glyph).radius(model.glyph / 2.0).fill(paint(draft.swatch)).border(1.0, edge_strong.clone()).decorative());
    if editable {
        theme_row = on_down(theme_row.cursor(Cursor::Pointer), ask(DraftPress::ThemePicker));
    }

    let can_create = draft.interactive && draft.can_submit && !draft.submitting;
    let create_label = if draft.submitting { ftux::DRAFT_CREATING_LABEL } else { ftux::DRAFT_CREATE_LABEL };
    let create = sheet_button(cx, create_label, true, can_create, ask(DraftPress::Submit));
    let cancel = sheet_button(cx, ftux::DRAFT_CANCEL_LABEL, false, editable, ask(DraftPress::Cancel));

    let mut column = column()
        .key("space-draft")
        .role(Role::Dialog)
        .label(ftux::DRAFT_TITLE)
        // A press on the sheet's bare parts (or a disabled button) is not taken
        // from the host.
        .on_press_through(|_| {})
        .fill_width()
        .fill_height()
        .scroll()
        .align(Align::Center)
        .padding_sides([0.0, model.xl * 3.0, 0.0, model.lg])
        .child(text(ftux::DRAFT_TITLE).font_size(model.title).weight(700.0).ink(Ink::Primary))
        .child(el().height(model.sm))
        .child(
            text(ftux::DRAFT_SUBTITLE)
                .font_size(model.text)
                .line_height(1.35)
                .ink(Ink::Quiet)
                .wrap()
                .text_align(TextAlign::Center)
                .max_width(model.xl * 14.0),
        )
        .child(el().height(model.xl + model.lg))
        .child(column().fill_width().gap(model.md).child(name_row).child(profile).child(theme_row));
    if let Some(error) = &draft.error {
        column = column.child(el().height(model.md)).child(text(error.clone()).font_size(model.caption).ink(paint(model.error_ink)).wrap().fill_width());
    }
    column
        .child(el().grow().min_height(model.xl))
        .child(create)
        .child(el().height(model.md))
        .child(cancel)
}

/// The profile menu, while it is on screen and the row it hangs under has been
/// laid out: on the root, over everything (and outside the sheet in what
/// assistive technology walks).
pub(crate) fn menu_layer(cx: &mut Cx, model: &DraftModel, host: &Rc<Host>) -> Option<El> {
    let (open, arrival) = model.draft.menu?;
    let [x, y, w, h] = model.anchor?;
    Some(profile_menu(cx, model, host, open, arrival).offset(x, y + h + model.sm).width(w))
}

/// The profile menu: each profile (the chosen one checked), then New
/// Profile…. Leaving, it is a picture of itself.
fn profile_menu(cx: &mut Cx, model: &DraftModel, host: &Rc<Host>, open: bool, arrival: f32) -> El {
    let hover = paint(model.hover);
    let item = |label: String, chosen: Option<bool>, press: DraftPress, ink: Ink| {
        let host = host.clone();
        let hover = hover.clone();
        let mut row = row()
            .fill_width()
            .height(crate::components::MENU_ROW_HEIGHT)
            .padding_xy(model.md, 0.0)
            .gap(model.md)
            .align(Align::Center)
            .radius(model.row_radius)
            .squircle()
            .role(Role::MenuItem)
            .label(label.clone())
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(hover.clone()))
            .on_press_down(move |_| host.request(RootRequest::Draft(press.clone())))
            .child(text(label).font_size(crate::components::MENU_ROW_TEXT).ink(ink).truncate().grow());
        if let Some(chosen) = chosen {
            row = row.selected(chosen);
            if chosen {
                row = row.child(icon(&glyph(Glyph::Check)).size(model.caption, model.caption).ink(Ink::Quiet).decorative());
            }
        }
        row
    };
    let mut menu = column()
        .key(MENU)
        .padding(model.sm)
        .radius(model.panel_radius)
        .squircle()
        .material(cx, secant_kit::Material::Regular)
        .elevation(cx, 3)
        .role(Role::Menu)
        .label(ftux::DRAFT_PROFILE_MENU_LABEL);
    for (key, name, chosen) in &model.draft.profiles {
        menu = menu.child(item(name.clone(), Some(*chosen), DraftPress::PickProfile(key.clone()), Ink::Primary));
    }
    let rule = paint(model.edge);
    menu = menu
        .child(el().fill_width().height(1.0).margin_sides([0.0, model.xs, 0.0, model.xs]).fill(rule).decorative())
        .child(item(ftux::DRAFT_NEW_PROFILE_LABEL.to_string(), None, DraftPress::NewProfile, Ink::Quiet));
    // It drops in from above the row as it arrives, as the house panels do.
    if arrival < 1.0 {
        menu = menu.opacity(arrival).translate(0.0, -model.sm * (1.0 - arrival));
    }
    if open { menu } else { menu.disabled(true).pass_through() }
}
