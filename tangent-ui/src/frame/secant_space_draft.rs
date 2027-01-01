//! The new space's draft: "Create a Space" in the sidebar's sheet, over the
//! draft's projection ([`DraftProjection`]).
//!
//! The draft controller stays the authority on what the draft holds, whether it
//! may be created and when it closes. Every edit and press goes back to it
//! ([`DraftPress`]): the name field's text and Enter, the icon, profile and
//! theme rows, the profile menu, Create Space, Cancel and the root's Escape.
//!
//! The field keeps its Escape shortcut, and the sheet lets presses through
//! beside its controls.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant::vector::{Icon, Path};
use secant_kit::chrome::{Glyph, glaze, glyph, hover_note, phosphor};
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
/// The same 34-point well and continuous corner as the sidebar address bar.
pub(super) const FIELD_RADIUS: f32 = 10.0;
const INFO_NOTE: &str = "space-draft-info";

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
    pub panel_radius: f32,
    /// The title's size, the rows' text size, the caption's and the
    /// space icon's.
    pub title: f32,
    pub text: f32,
    pub caption: f32,
    pub glyph: f32,
    pub edge_strong: Hsla,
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
            panel_radius: FIELD_RADIUS + f32::from(theme.space.sm),
            title: theme.text.greeting.into(),
            text: theme.text.sidebar_row.into(),
            caption: theme.text.caption.into(),
            glyph: theme.text.space_title.into(),
            edge_strong: theme.border_strong,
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
        crate::icons::USER_ROUND => vec![
            Path::circle(12.0, 8.0, 5.0).stroke(STROKE),
            stroke("M20 21a8 8 0 0 0-16 0"),
        ],
        _ => vec![
            stroke(
                "M12 22a1 1 0 0 1 0-20 10 9 0 0 1 10 9 5 5 0 0 1-5 5h-2.25a1.75 1.75 0 0 0-1.4 2.8l.3.4a1.75 1.75 0 0 1-1.4 2.8z",
            ),
            dot(13.5, 6.5),
            dot(17.5, 10.5),
            dot(6.5, 12.5),
            dot(8.5, 7.5),
        ],
    };
    Icon::new([0.0, 0.0, 24.0, 24.0], shapes)
}

/// Show the same vector in the draft, picker and saved space.
fn space_icon(value: &str, size: f32) -> El {
    use crate::space_icon::SpaceIconValue;
    let shape = match crate::space_icon::parse(value) {
        SpaceIconValue::Emoji(emoji) => {
            return text(emoji.to_string()).font_size(size).decorative();
        }
        SpaceIconValue::Phosphor(name) => phosphor(name),
        SpaceIconValue::Empty => None,
    };
    icon(&shape.unwrap_or_else(|| glyph(Glyph::Globe)))
        .size(size, size)
        .ink(Ink::Primary)
        .decorative()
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

/// Put the padding inside the field so a press anywhere on the visible
/// well reaches the editor. The draft leaves room for a separate icon.
pub(super) fn name_input(
    value: State<String>,
    key: &str,
    label: &str,
    size: f32,
    left: f32,
    right: f32,
) -> El {
    let height = crate::components::BUTTON_HEIGHT;
    let inset = (height - size * secant::text::LINE_HEIGHT) / 2.0;
    field(value)
        .key(key)
        .height(height)
        .padding_sides([left, inset, right, inset])
        .font_size(size)
        .focus_ring(false)
        .placeholder(label)
        .label(label)
}

/// The sheet's push button, in the kit button's look (a sheen for the primary,
/// the surface wash for the other) but, like a macOS button, not focused by a
/// press: the kit button is.
fn sheet_button(
    cx: &Cx,
    label: &str,
    primary: bool,
    enabled: bool,
    handler: impl Fn(&mut Act) + 'static,
) -> El {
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
    let el = if primary {
        el.finish_elevated(cx, Finish::Sheen, theme.accent, 0)
    } else {
        secant_kit::in_surface(el, &theme)
    };
    let el = el.child(
        text(label.to_string())
            .font_size(13.0)
            .weight(600.0)
            .ink(Ink::Primary),
    );
    if enabled {
        on_down(el.cursor(Cursor::Pointer).press_scale(0.98), handler)
    } else {
        el.disabled(true).opacity(0.45)
    }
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
    let g = glaze(cx);
    let wash = secant_kit::wash(cx.theme());
    // The draft itself takes presses, but its empty space must not light
    // every field. Each well tracks only its own padding and descendants.
    let field_row = |key: &str| {
        let well = row()
            .key(key)
            .fill_width()
            .height(model.row_height)
            .padding_xy(model.md, 0.0)
            .gap(model.md)
            .align(Align::Center)
            .radius(FIELD_RADIUS)
            .squircle()
            .fill(g.well)
            .hairline(g.rule)
            .border_place(BorderPlace::Inside)
            .local_states()
            .animate_look(motion::SNAPPY);
        if editable {
            well.hover(move |s| s.fill(g.well_hover))
        } else {
            well
        }
    };
    let lead = |which: &str| {
        row()
            .width(model.row_height - 2.0 * model.md)
            .justify(Justify::Center)
            .child(
                icon(&lead_glyph(which))
                    .size(model.glyph, model.glyph)
                    .ink(Ink::Quiet)
                    .decorative(),
            )
    };

    // The name row: the icon button, then the bare field.
    let name = cx.state(
        &format!("space-draft-name-{}", draft.generation),
        String::new,
    );
    let (edit, submit, discard) = (host.clone(), host.clone(), host.clone());
    let name_field = name_input(
        name,
        FIELD,
        ftux::DRAFT_NAME_PLACEHOLDER,
        model.text,
        model.xs,
        model.md,
    )
    .grow()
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
        .radius(FIELD_RADIUS - model.xs)
        .squircle()
        .role(Role::Button)
        .label(ftux::DRAFT_ICON_LABEL)
        .disabled(!editable)
        .child(
            column()
                .fill_width()
                .fill_height()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(space_icon(&draft.icon, model.glyph)),
        );
    if editable {
        chooser = on_down(
            chooser
                .cursor(Cursor::Pointer)
                .hover(move |s| s.fill(wash.rest))
                .pressed(move |s| s.fill(wash.press))
                .press_scale(0.95),
            ask(DraftPress::IconPicker),
        );
    }
    let name_row = field_row("space-draft-name-row")
        .padding_sides([model.xs, 0.0, 0.0, 0.0])
        .gap(0.0)
        .cursor(Cursor::Text)
        .focused(|s| s.border(1.0, Ink::Focus))
        .child(chooser)
        .child(name_field);

    // The profile row is the picker: the chosen profile's name is its text.
    let mut picker = row()
        .grow()
        .min_width(0.0)
        .gap(model.sm)
        .align(Align::Center)
        .role(Role::Button)
        .label(ftux::DRAFT_PROFILE_LABEL)
        .value(draft.profile.clone())
        .expanded(menu_open)
        .disabled(!editable)
        .child(
            text(draft.profile.clone())
                .font_size(model.text)
                .ink(Ink::Primary)
                .shrink(1.0)
                .min_width(0.0)
                .truncate(),
        )
        .child(
            icon(&glyph(Glyph::ChevronDown))
                .size(model.caption, model.caption)
                .ink(Ink::Faint)
                .rotate(if menu_open { 180.0 } else { 0.0 })
                .animate_look(motion::SNAPPY)
                .decorative(),
        );
    let mut profile_row = field_row(PROFILE_ROW).child(lead(crate::icons::USER_ROUND));
    if editable {
        // The row takes the pointer; the picker, which is named, the press
        // from assistive technology (a pressable row would be named by its
        // words and hide the picker and the info button).
        let toggle: Rc<dyn Fn(&mut Act)> = Rc::new(ask(DraftPress::ProfileMenu(!menu_open)));
        picker = on_activate(picker.cursor(Cursor::Pointer), toggle.clone());
        profile_row = on_pointer(profile_row.cursor(Cursor::Pointer), toggle);
    }
    if menu_open {
        profile_row = profile_row
            .fill(g.well_hover)
            .hairline(paint(model.edge_strong));
    }
    let info_side = model.row_height - model.lg;
    let mut info = stack()
        .size(info_side, info_side)
        .radius(info_side / 2.0)
        .role(Role::Button)
        .label(ftux::DRAFT_PROFILE_INFO_LABEL)
        .child(
            column()
                .fill_width()
                .fill_height()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(
                    icon(&glyph(Glyph::Info))
                        .size(model.text, model.text)
                        .ink(Ink::Faint)
                        .decorative(),
                ),
        );
    if editable {
        // Its press is its own: the row's menu does not open under it.
        info = info
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(wash.rest))
            .on_press_down(|_| {});
    }
    // The kit's note wraps to the row width, even in a narrow sidebar.
    let note = hover_note(
        cx,
        INFO_NOTE,
        ftux::DRAFT_PROFILE_INFO,
        model.row_height + model.sm,
    );
    let profile = stack()
        .fill_width()
        .height(model.row_height)
        .child(profile_row.child(picker).child(note.on(info)))
        .children(if editable && !menu_open {
            note.note()
        } else {
            None
        });

    let mut theme_row = field_row("space-draft-theme")
        .role(Role::Button)
        .label(ftux::DRAFT_THEME_LABEL)
        .disabled(!editable)
        .child(lead(crate::icons::PALETTE))
        .child(
            text(ftux::DRAFT_THEME_LABEL)
                .font_size(model.text)
                .ink(Ink::Primary)
                .truncate()
                .grow(),
        )
        // The theme this space will wear, as a swatch of its frame.
        .child(
            el().size(model.glyph, model.glyph)
                .radius(model.glyph / 2.0)
                .fill(paint(draft.swatch))
                .hairline(paint(model.edge_strong))
                .decorative(),
        );
    if editable {
        theme_row = on_down(
            theme_row
                .cursor(Cursor::Pointer)
                .pressed(move |s| s.fill(g.row_press))
                .press_scale(0.985),
            ask(DraftPress::ThemePicker),
        );
    }

    let can_create = draft.interactive && draft.can_submit && !draft.submitting;
    let create_label = if draft.submitting {
        ftux::DRAFT_CREATING_LABEL
    } else {
        ftux::DRAFT_CREATE_LABEL
    };
    let create = sheet_button(cx, create_label, true, can_create, ask(DraftPress::Submit));
    let cancel = sheet_button(
        cx,
        ftux::DRAFT_CANCEL_LABEL,
        false,
        editable,
        ask(DraftPress::Cancel),
    );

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
        .child(
            text(ftux::DRAFT_TITLE)
                .font_size(model.title)
                .weight(700.0)
                .ink(Ink::Primary),
        )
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
        .child(
            column()
                .fill_width()
                .gap(model.md)
                .child(name_row)
                .child(profile)
                .child(theme_row),
        );
    if let Some(error) = &draft.error {
        column = column.child(el().height(model.md)).child(
            text(error.clone())
                .font_size(model.caption)
                .ink(paint(model.error_ink))
                .wrap()
                .fill_width(),
        );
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
    Some(
        profile_menu(cx, model, host, open, arrival)
            .offset(x, y + h + model.sm)
            .width(w),
    )
}

/// The profile menu: each profile (the chosen one checked), then New
/// Profile…. Leaving, it is a picture of itself.
fn profile_menu(cx: &mut Cx, model: &DraftModel, host: &Rc<Host>, open: bool, arrival: f32) -> El {
    let wash = secant_kit::wash(cx.theme());
    let item = |label: String, chosen: Option<bool>, press: DraftPress, ink: Ink| {
        let host = host.clone();
        let mut row = row()
            .fill_width()
            .height(crate::components::MENU_ROW_HEIGHT)
            .padding_xy(model.md, 0.0)
            .gap(model.md)
            .align(Align::Center)
            .radius(FIELD_RADIUS)
            .squircle()
            .role(Role::MenuItem)
            .label(label.clone())
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(wash.hover))
            .pressed(move |s| s.fill(wash.press))
            .animate_look(motion::SNAPPY)
            .on_press_down(move |_| host.request(RootRequest::Draft(press.clone())))
            .child(
                text(label)
                    .font_size(crate::components::MENU_ROW_TEXT)
                    .ink(ink)
                    .truncate()
                    .grow(),
            );
        if let Some(chosen) = chosen {
            row = row.selected(chosen);
            if chosen {
                row = row.fill(wash.rest).child(
                    icon(&glyph(Glyph::Check))
                        .size(model.caption, model.caption)
                        .ink(Ink::Quiet)
                        .decorative(),
                );
            }
        }
        row
    };
    let mut menu = column()
        .key(MENU)
        .padding(model.sm)
        .radius(model.panel_radius)
        .squircle()
        .clip()
        .material(cx, secant_kit::Material::Thick)
        .floating(cx, 3)
        .role(Role::Menu)
        .label(ftux::DRAFT_PROFILE_MENU_LABEL);
    for (key, name, chosen) in &model.draft.profiles {
        menu = menu.child(item(
            name.clone(),
            Some(*chosen),
            DraftPress::PickProfile(key.clone()),
            Ink::Primary,
        ));
    }
    let rule = glaze(cx).rule;
    menu = menu
        .child(
            row()
                .fill_width()
                .padding_xy(model.md, model.sm)
                .child(
                    el().grow()
                        .height(1.0)
                        .hairline_sides([true, false, false, false], rule),
                )
                .decorative(),
        )
        .child(item(
            ftux::DRAFT_NEW_PROFILE_LABEL.to_string(),
            None,
            DraftPress::NewProfile,
            Ink::Quiet,
        ));
    // It drops in from above the row as it arrives, as the house panels do.
    if arrival < 1.0 {
        menu = menu
            .opacity(arrival)
            .translate(0.0, -model.sm * (1.0 - arrival));
    }
    if open {
        menu
    } else {
        menu.disabled(true).pass_through()
    }
}

#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, themes};
    use super::*;

    fn draft() -> DraftModel {
        let theme = Theme::default_dark();
        DraftModel::capture(
            DraftProjection {
                generation: 1,
                name: String::new(),
                icon: String::new(),
                profile: "Work".into(),
                profiles: vec![
                    ("work".into(), "Work".into(), true),
                    ("home".into(), "Home".into(), false),
                ],
                menu: None,
                interactive: true,
                submitting: false,
                can_submit: false,
                error: None,
                swatch: theme.frame_base,
            },
            &theme,
        )
    }

    #[test]
    fn draft_fields_light_only_under_the_pointer() {
        let keys = ["space-draft-name-row", PROFILE_ROW, "space-draft-theme"];
        for (_, spec) in themes().take(2) {
            let (model, host) = (draft(), host());
            let mut ui = Ui::new(spec, move |cx| element(cx, &model, &host));
            ui.frame(255.0, 700.0, 0.0);
            let wells = keys.map(|key| ui.rect_of_key(key).unwrap());
            let fills = |ui: &Ui| {
                wells.map(|rect| {
                    let well = ui
                        .scene()
                        .quads()
                        .find(|q| q.rect == rect)
                        .expect("field well");
                    assert!(well.squircle && well.radii == [FIELD_RADIUS; 4]);
                    well.color[3]
                })
            };
            let rest = fills(&ui);
            assert!(ui.focus_key(FIELD));
            ui.input(Input::PointerMove { x: 40.0, y: 425.0 });
            ui.frame(255.0, 700.0, 0.5);
            assert_eq!(fills(&ui), rest, "the empty sidebar is not a field");
            for (i, [x, y, w, h]) in wells.into_iter().enumerate() {
                ui.input(Input::PointerMove {
                    x: x + w / 2.0,
                    y: y + h / 2.0,
                });
                ui.frame(255.0, 700.0, 0.5);
                let hovered = fills(&ui);
                for j in 0..keys.len() {
                    assert_eq!(
                        (hovered[j] - rest[j]).abs() > 0.01,
                        i == j,
                        "hovering {} affects {}",
                        keys[i],
                        keys[j]
                    );
                }
            }
        }
    }

    #[test]
    fn draft_menu_and_info_stay_inside_a_narrow_sidebar() {
        let (mut model, host) = (draft(), host());
        model.draft.profile = "An exceptionally long profile name".into();
        let (_, spec) = themes().next().unwrap();
        let mut ui = Ui::new(spec, move |cx| {
            let mut model = model.clone();
            model.anchor = *cx.read::<Option<[f32; 4]>>();
            model.draft.menu = model.anchor.map(|_| (true, 1.0));
            stack()
                .fill_width()
                .fill_height()
                .child(element(cx, &model, &host))
                .children(menu_layer(cx, &model, &host))
        });
        // The narrowest sidebar is 160 points, with 8 points of inset on each side.
        let tick = |ui: &mut Ui| {
            ui.frame(144.0, 700.0, 0.016);
        };
        tick(&mut ui);
        let [left, top, width, height] = ui.rect_of_key(PROFILE_ROW).unwrap();
        assert_eq!((width, height), (144.0, crate::components::BUTTON_HEIGHT));
        assert_eq!(ui.rect_of_key(FIELD).unwrap()[3], height);
        let (x, y) = ui.find_label(ftux::DRAFT_PROFILE_INFO_LABEL).unwrap();
        assert!(x < left + width);
        ui.input(Input::PointerMove { x, y });
        tick(&mut ui);
        let note = ui.rect_of_key("note").unwrap();
        assert_eq!((note[0], note[2]), (left, width));
        ui.input(Input::PointerLeave);
        ui.provide(Some([left, top, width, height]));
        tick(&mut ui);
        let menu = ui.rect_of_key(MENU).unwrap();
        assert_eq!((menu[0], menu[2]), (left, width));
        assert!(menu[1] >= top + height);
        let rule = ui
            .scene()
            .quads()
            .find(|q| q.rect[1] > menu[1] && q.rect[3] == 1.0)
            .expect("menu rule");
        assert!(rule.rect[0] > left && rule.rect[0] + rule.rect[2] < left + width);
    }

    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn space_form_pngs() {
        use super::super::secant_about::tests::{over_wallpaper, snapshot};
        use super::super::secant_profile_sheet::{self, ProfileSheetModel};
        use super::super::space_ftux::ProfileSheetProjection;

        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for (name, spec) in themes().take(2) {
            let dark = spec.appearance == Appearance::Dark;
            let mut theme = crate::theme::SpaceTheme::default_dark();
            if !dark {
                theme.appearance = crate::theme::Appearance::Light;
            }
            let theme = Theme::resolve(&theme);
            let profile = ProfileSheetProjection {
                generation: 1,
                creating: false,
                name_empty: true,
                error: None,
            };
            let sheet = ProfileSheetModel::capture(profile, &theme);
            let model = DraftModel::capture(draft().draft, &theme);
            let host = host();
            let mut ui = Ui::new(spec, move |cx| {
                let mut model = model.clone();
                model.anchor = *cx.read::<Option<[f32; 4]>>();
                let show_sheet = *cx.read::<bool>();
                if !show_sheet && model.anchor.is_some() {
                    model.draft.menu = Some((true, 1.0));
                }
                let mut scene = stack()
                    .fill_width()
                    .fill_height()
                    .fill(secant_kit::chrome::frame_gradient(cx, 0.8))
                    .child(element(cx, &model, &host).left(8.0).top(0.0).width(255.0))
                    .children(menu_layer(cx, &model, &host));
                if show_sheet {
                    scene = scene.child(secant_profile_sheet::element(cx, &sheet, &host, true));
                }
                over_wallpaper(dark, scene)
            });
            let (w, h) = (900.0, 640.0);
            ui.frame(w, h, 0.0);
            ui.focus_key(FIELD);
            ui.settle(w, h, 1.0 / 60.0, 20);
            snapshot(&mut gpu, &ui, (w, h), &format!("draft-{name}"));
            ui.blur();
            ui.provide(ui.rect_of_key(PROFILE_ROW));
            ui.settle(w, h, 1.0 / 60.0, 20);
            snapshot(&mut gpu, &ui, (w, h), &format!("menu-{name}"));
            ui.provide(true);
            ui.frame(w, h, 0.0);
            ui.focus_key(secant_profile_sheet::FIELD);
            ui.settle(w, h, 1.0 / 60.0, 20);
            snapshot(&mut gpu, &ui, (w, h), &format!("profile-{name}"));
        }
    }
}
