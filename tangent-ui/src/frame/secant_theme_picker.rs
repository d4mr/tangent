//! The space theme picker: the paint chip, the colour disc with its pucks, the
//! depth wave, the presets, and the two finishes.
//!
//! Every value is the [`ThemePickerView`]'s ([`ThemePickerProjection`]) and
//! every edit goes to its one gateway. A drag begins here with the control's
//! rect and is followed at the window's level ([`Host::track_theme_drag`]).
//!
//! [`ThemePickerView`]: super::theme_picker::ThemePickerView

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::paint::BorderPlace;
use secant::prelude::*;
use secant::vector::{Icon, Path};
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph as chrome_glyph, phosphor};

use super::anim::PANEL_RISE;
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::theme_picker::{
    DIAL_H, DIAL_THUMB_H, FIELD_PUCK, FIELD_SIZE, GLASS_H, GLASS_THUMB, GLASS_W, KNOB_DETENTS,
    KNOB_SIZE, KNOB_START, KNOB_SWEEP, THEME_ADD_LABEL, THEME_COLOUR_LABEL, THEME_DEPTH_LABEL,
    THEME_GLASS_LABEL, THEME_LINK_LABEL, THEME_PICKER_TITLE, THEME_REMOVE_LABEL,
    THEME_TEXTURE_LABEL, ThemeControl, ThemePickerProjection, ThemePress, WAVE_AMP,
    WAVE_LAMBDA_MAX, WAVE_LAMBDA_MIN, knob_dir, puck_label,
};
use crate::theme::{Appearance, Theme};

/// The panel: the overlay publishes its rect as panel glass.
pub(crate) const PANEL: &str = "theme-picker-panel";
const LAYER: &str = "theme-picker-layer";
/// A pointer down on the panel's bottom edge stands this far off the window.
const BOTTOM: f32 = 48.0;
const SEG: f32 = 26.0;
const PILL_PAD: f32 = 2.5;

/// The picker, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePickerModel {
    pub picker: ThemePickerProjection,
    pub left: f32,
    pub xl: f32,
    pub lg: f32,
    pub md: f32,
    pub sm: f32,
    pub radius: f32,
    pub radius_lg: f32,
    pub row_text: f32,
    pub title_text: f32,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub ink: Hsla,
    pub quiet: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
}

impl ThemePickerModel {
    pub(crate) fn capture(picker: ThemePickerProjection, theme: &Theme) -> Self {
        Self {
            picker,
            left: theme.space.md.into(),
            xl: theme.space.xl.into(),
            lg: theme.space.lg.into(),
            md: theme.space.md.into(),
            sm: theme.space.sm.into(),
            radius: theme.radius.panel.into(),
            radius_lg: theme.radius.lg.into(),
            row_text: theme.text.sidebar_row.into(),
            title_text: f32::from(theme.text.space_title) * 1.25,
            border: theme.border,
            border_strong: theme.border_strong,
            hover: theme.surface_hover,
            active: theme.surface_active,
            ink: theme.text_primary,
            quiet: theme.text_secondary,
            muted: theme.text_muted,
            accent: theme.accent,
        }
    }
}

fn ask(el: El, press: ThemePress, host: &Rc<Host>) -> El {
    let (pointer, keys) = (host.clone(), host.clone());
    el.native_cursor(Cursor::Pointer)
        .focusable()
        .on_press_down(move |_| pointer.request(RootRequest::ThemePicker(press)))
        .on_press(move |_| keys.request(RootRequest::ThemePicker(press)))
}

/// A control a drag starts on. `size` is the control's and `offset` where
/// this element stands inside it, so a puck reports the disc's rect.
fn drags(
    el: El,
    control: ThemeControl,
    size: (f32, f32),
    offset: (f32, f32),
    host: &Rc<Host>,
) -> El {
    let (host, keys, activate) = (host.clone(), host.clone(), host.clone());
    let el = if control == ThemeControl::Field(None) {
        // Each puck is a separate keyboard stop, even when two overlap.
        el
    } else {
        el.focusable()
            .on_press(move |_| {
                let press = match control {
                    ThemeControl::Field(Some(index)) => ThemePress::Select(index),
                    _ => ThemePress::Nudge(control, 1.0, 0.0),
                };
                activate.request(RootRequest::ThemePicker(press));
            })
            .on_key(move |_, key| {
                let (dx, dy) = match key.key {
                    Key::Left => (-1.0, 0.0),
                    Key::Right => (1.0, 0.0),
                    Key::Up => (0.0, 1.0),
                    Key::Down => (0.0, -1.0),
                    _ => return Handled::No,
                };
                keys.request(RootRequest::ThemePicker(ThemePress::Nudge(control, dx, dy)));
                Handled::Yes
            })
    };
    let el = match control {
        ThemeControl::Field(Some(_)) => el,
        ThemeControl::Field(None) => el.hover(|s| s.border(1.0, Paint::white(0.5))),
        _ => el.radius(10.0).hover(|s| s.fill(Tok::Hover)),
    };
    el.native_cursor(Cursor::Pointer)
        .pressed(|s| s.opacity(0.82))
        .on_press_down(|_| {})
        .on_pointer_down(move |act, p| {
            if p.button == secant::Button::Primary && !p.modifiers.ctrl {
                let rect = (
                    p.x - p.local.0 - offset.0,
                    p.y - p.local.1 - offset.1,
                    size.0,
                    size.1,
                );
                host.begin_theme_drag(control, rect, p.x, p.y);
                act.stop();
            }
        })
}

fn glyph(name: &str, size: f32, ink: Hsla) -> El {
    phosphor(name).map_or_else(el, |mark| {
        icon(&mark).size(size, size).ink(paint(ink)).decorative()
    })
}

fn chip(cx: &Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let fill = match picker.chip_stops.as_slice() {
        [(_, only)] => Fill::from(paint(*only)),
        stops => {
            let mut gradient = Gradient::vertical();
            for (at, color) in stops {
                gradient = gradient.stop(*at, paint(*color));
            }
            Fill::from(gradient)
        }
    };
    let segment = |appearance: Appearance, mark: &str, label: &'static str| {
        let chosen = appearance.is_dark() == picker.dark;
        let tip_theme = cx.theme().clone();
        let hover_tint = paint(picker.chip_ink.alpha(0.08));
        let mut button = column()
            .size(SEG, SEG)
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(SEG / 2.0)
            .role(Role::Button)
            .label(label)
            .selected(chosen)
            .tooltip(move || secant_kit::tooltip(&tip_theme, label).layer(Place::TOOLTIP))
            .child(glyph(
                mark,
                13.5,
                if chosen {
                    picker.chip_ink
                } else {
                    picker.chip_quiet.alpha(0.75)
                },
            ));
        if !chosen {
            button = button
                .hover(move |s| s.fill(hover_tint))
                .press_scale(0.94)
                .pressed(|s| s.fill(Tok::Press));
            ask(button, ThemePress::Appearance(appearance), host)
        } else {
            button
        }
    };
    let plate = el()
        .key("appearance-plate")
        .left(PILL_PAD)
        .top(PILL_PAD)
        .size(SEG, SEG)
        .radius(SEG / 2.0)
        .fill(paint(picker.chip_ink.alpha(0.16)))
        .border(1.0, paint(picker.chip_ink.alpha(0.16)))
        .border_place(BorderPlace::Inside)
        .translate(if picker.dark { SEG } else { 0.0 }, 0.0)
        .animate_look(motion::SNAPPY)
        .pass_through()
        .decorative();
    let segments = row()
        .left(PILL_PAD)
        .top(PILL_PAD)
        .child(segment(Appearance::Light, "sun", "Light"))
        .child(segment(Appearance::Dark, "moon", "Dark"));
    let toggle = stack()
        .size(2.0 * SEG + 2.0 * PILL_PAD, SEG + 2.0 * PILL_PAD)
        .radius(SEG)
        .fill(paint(picker.chip_ink.alpha(0.08)))
        .border(1.0, paint(picker.chip_ink.alpha(0.10)))
        .border_place(BorderPlace::Inside)
        .child(plate)
        .child(segments);
    let label_ink = picker.chip_ink;
    let name = row().role(Role::Status).label(picker.name).child(
        text(picker.name)
            .font_size(model.row_text + 0.5)
            .weight(500.0)
            .ink(paint(label_ink))
            .decorative(),
    );
    row()
        .fill_width()
        .height(44.0)
        .padding_xy(model.lg, 6.0)
        .align(Align::Center)
        .justify(Justify::Between)
        .radius(11.0)
        .squircle()
        .clip()
        .fill(fill)
        .hairline(paint(picker.chip_ink.alpha(0.14)))
        .border_place(BorderPlace::Inside)
        .child(name)
        .child(toggle)
}

/// The disc: full 360° hue sweep (15 rim stops + wrap = 16 GPU stops exact),
/// smoothly desaturating to neutral at the centre with a subtle specular rim.
fn disc(model: &ThemePickerModel) -> [El; 2] {
    let picker = &model.picker;
    let count = picker.disc.len().max(1);
    let mut sweep = Gradient::conic([0.5, 0.5], 90.0);
    for (index, color) in picker.disc.iter().enumerate() {
        sweep = sweep.stop(index as f32 / count as f32, paint(*color));
    }
    if let Some(first) = picker.disc.first() {
        sweep = sweep.stop(1.0, paint(*first));
    }
    let neutral = Gradient::radial([0.5, 0.5], [0.5, 0.5])
        .stop(0.0, paint(picker.disc_centre))
        .stop(0.72, paint(picker.disc_centre.alpha(0.18)))
        .stop(1.0, paint(picker.disc_centre.alpha(0.0)));
    let rim = if picker.dark {
        crate::ui_types::white().alpha(0.16)
    } else {
        crate::ui_types::black().alpha(0.12)
    };
    let layer = |fill: Gradient| {
        el().left(0.0)
            .top(0.0)
            .size(FIELD_SIZE, FIELD_SIZE)
            .radius(FIELD_SIZE / 2.0)
            .fill(fill)
            .pass_through()
            .decorative()
    };
    [
        layer(sweep),
        layer(neutral)
            .border(1.0, paint(rim))
            .border_place(BorderPlace::Inside),
    ]
}

fn field(cx: &Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;

    let square = (FIELD_SIZE, FIELD_SIZE);
    let mut surface = stack()
        .left(0.0)
        .top(0.0)
        .size(FIELD_SIZE, FIELD_SIZE)
        .radius(FIELD_SIZE / 2.0)
        .shadow(Shadow::drop(2.0, 10.0).paint(Paint::black(if picker.dark { 0.35 } else { 0.14 })))
        .role(Role::Group)
        .label(THEME_COLOUR_LABEL)
        .children(disc(model));
    surface = drags(surface, ThemeControl::Field(None), square, (0.0, 0.0), host);
    if picker.linked && picker.count > 1 {
        // Paint in stop order, independent of which puck is on top.
        let mut order: Vec<_> = picker.pucks.iter().collect();
        order.sort_by_key(|p| p.index);
        for pair in order.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let length = dx.hypot(dy);
            surface = surface.child(
                el().left((a.x + b.x - length) * 0.5)
                    .top((a.y + b.y) * 0.5 - 1.0)
                    .size(length, 2.0)
                    .rotate(dy.atan2(dx).to_degrees())
                    .fill(Paint::white(0.92))
                    .shadow(Shadow::drop(1.0, 2.0).paint(Paint::black(0.40)))
                    .pass_through()
                    .decorative(),
            );
        }
    }
    for puck in &picker.pucks {
        let size = if puck.selected {
            FIELD_PUCK
        } else {
            FIELD_PUCK * 0.78
        };
        let (left, top) = (puck.x - size / 2.0, puck.y - size / 2.0);
        let rim = if puck.selected { 2.5 } else { 2.0 };
        let dot = el()
            .key(puck_label(puck.index))
            .left(left)
            .top(top)
            .size(size, size)
            .radius(size / 2.0)
            .fill(paint(puck.paint))
            .shadow(Shadow::drop(2.0, 6.0).paint(Paint::black(0.45)))
            .border(
                rim,
                paint(crate::ui_types::white().alpha(if puck.selected { 0.96 } else { 0.78 })),
            )
            .hover(move |s| s.border(rim + 1.0, paint(crate::ui_types::white())))
            .role(Role::Button)
            .label(puck_label(puck.index))
            .description("Left and right change hue. Up and down change colour strength.")
            .selected(puck.selected);
        surface = surface.child(drags(
            dot,
            ThemeControl::Field(Some(puck.index)),
            square,
            (left, top),
            host,
        ));
    }
    let button =
        |content: El, label: &'static str, tip: &'static str, on: bool, press: ThemePress| {
            let tip_theme = cx.theme().clone();
            let fill = if on { model.active } else { model.hover };
            let highlight = paint(model.ink.alpha(if on { 0.24 } else { 0.15 }));
            let mut button = row()
                .key(label)
                .height(28.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radius(14.0)
                .fill(paint(fill))
                .hairline(paint(if on {
                    model.border_strong
                } else {
                    model.border
                }))
                .border_place(BorderPlace::Inside)
                .hover(move |s| s.fill(highlight))
                .press_scale(0.94)
                .pressed(|s| s.fill(Tok::Press))
                .role(Role::Button)
                .label(label)
                .tooltip(move || secant_kit::tooltip(&tip_theme, tip).layer(Place::TOOLTIP))
                .child(content);
            if press == ThemePress::ToggleLink {
                button = button.selected(on).description(tip);
            }
            ask(button, press, host)
        };
    let corner = |which, label, press| {
        let tip = if press == ThemePress::RemoveSeed {
            "Remove the last colour"
        } else {
            label
        };
        button(
            icon(&chrome_glyph(which))
                .size(14.0, 14.0)
                .ink(Ink::Primary)
                .decorative(),
            label,
            tip,
            false,
            press,
        )
        .width(28.0)
    };
    let caption = |label: &'static str| {
        text(label)
            .font_size(12.0)
            .weight(550.0)
            .ink(paint(model.ink))
            .decorative()
    };
    let wheel_box = stack().size(FIELD_SIZE, FIELD_SIZE).child(surface);
    let mut left = row().gap(6.0);
    if picker.count > 1 {
        let (mark, title, tip) = if picker.linked {
            (Glyph::Link, "Linked", "Unlink to move one colour at a time")
        } else {
            (
                Glyph::LinkBroken,
                "Unlinked",
                "Link to move colours together",
            )
        };
        let link = row()
            .align(Align::Center)
            .gap(5.0)
            .child(
                icon(&chrome_glyph(mark))
                    .size(15.0, 15.0)
                    .ink(paint(model.ink))
                    .decorative(),
            )
            .child(caption(title));
        left = left.child(
            button(
                link,
                THEME_LINK_LABEL,
                tip,
                picker.linked,
                ThemePress::ToggleLink,
            )
            .width(96.0),
        );
    }
    let mut right = row().gap(6.0);
    if picker.count > 1 {
        right = right.child(corner(
            Glyph::Minus,
            THEME_REMOVE_LABEL,
            ThemePress::RemoveSeed,
        ));
    }
    if picker.can_add {
        right = right.child(corner(Glyph::Plus, THEME_ADD_LABEL, ThemePress::AddSeed));
    } else {
        // Keep `+` anchored in the bottom-right slot as a disabled glassy pill
        // when the 3-colour cap is reached so `-` never jumps under the cursor.
        let tip_theme = cx.theme().clone();
        let dark = cx.theme().dark;
        let disabled_add = column()
            .size(28.0, 28.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(14.0)
            .material(cx, secant_kit::Material::Thin)
            .fill(if dark {
                Paint::white(0.06)
            } else {
                Paint::white(0.35)
            })
            .shadow(Shadow::drop(0.0, 2.0).paint(Paint::black(if dark { 0.24 } else { 0.08 })))
            .opacity(0.36)
            .cursor(Cursor::Default)
            .tooltip(move || {
                secant_kit::tooltip(&tip_theme, "Maximum 3 colours").layer(Place::TOOLTIP)
            })
            .role(Role::Button)
            .label(THEME_ADD_LABEL)
            .disabled(true)
            .child(
                icon(&chrome_glyph(Glyph::Plus))
                    .size(14.0, 14.0)
                    .ink(Ink::Quiet)
                    .decorative(),
            );
        right = right.child(disabled_add);
    }
    let controls = row()
        .fill_width()
        .height(28.0)
        .align(Align::Center)
        .justify(Justify::Between)
        .child(left)
        .child(right);

    column()
        .fill_width()
        .gap(10.0)
        .child(controls)
        .child(wheel_box)
}

/// A short stroked run of the wave, in its view box.
fn wave_run(from: f32, to: f32, phase: f32) -> Option<Icon> {
    let lambda = (WAVE_LAMBDA_MAX + WAVE_LAMBDA_MIN) * 0.5;
    let y =
        |x: f32| DIAL_H * 0.5 + WAVE_AMP * 0.7 * (std::f32::consts::TAU * x / lambda + phase).sin();
    let mut data = format!("M{} {}", from - from.floor(), y(from));
    let mut x = from + 2.0;
    while x < to {
        data.push_str(&format!("L{} {}", x - from.floor(), y(x)));
        x += 2.0;
    }
    data.push_str(&format!("L{} {}", to - from.floor(), y(to)));
    let path = Path::parse(&data).ok()?;
    Some(Icon::new(
        [0.0, 0.0, (to - from.floor()).ceil().max(1.0), DIAL_H],
        vec![path.stroke(3.0)],
    ))
}

fn dial(cx: &mut Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let width = FIELD_SIZE;
    let thumb_x = DIAL_THUMB_H * 0.5 + picker.depth * (width - DIAL_THUMB_H);
    let mut layer = stack()
        .fill_width()
        .height(DIAL_H)
        .role(Role::Group)
        .label(THEME_DEPTH_LABEL)
        .value(format!("{:.0}%", picker.depth * 100.0));
    let runs = picker.wave.len().max(1);
    for (index, color) in picker.wave.iter().enumerate() {
        let (from, to) = (
            width * index as f32 / runs as f32,
            width * (index + 1) as f32 / runs as f32,
        );
        let color = if (from + to) * 0.5 > thumb_x {
            color.alpha(0.45)
        } else {
            *color
        };
        if let Some(run) = wave_run(from, to, picker.phase) {
            let [_, _, w, h] = run.view();
            layer = layer.child(
                icon(&run)
                    .left(from.floor())
                    .top(0.0)
                    .size(w, h)
                    .ink(paint(color))
                    .pass_through()
                    .decorative(),
            );
        }
    }
    let thumb = el()
        .left(thumb_x - DIAL_THUMB_H / 2.0)
        .top((DIAL_H - DIAL_THUMB_H) / 2.0)
        .size(DIAL_THUMB_H, DIAL_THUMB_H)
        .radius(DIAL_THUMB_H / 2.0)
        .fill(paint(picker.thumb))
        .shadow(Shadow::drop(2.0, 5.0).paint(Paint::black(0.45)))
        .border(2.5, paint(crate::ui_types::white().alpha(0.96)))
        .pass_through()
        .decorative();
    let _ = cx;
    drags(
        layer.child(thumb),
        ThemeControl::Depth,
        (width, DIAL_H),
        (0.0, 0.0),
        host,
    )
}

fn presets(cx: &Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let size = model.xl * 2.0;
    let per_row = picker.presets.len().div_ceil(2).max(1);
    let rows = picker
        .presets
        .chunks(per_row)
        .enumerate()
        .map(|(line, pots)| {
            row()
                .fill_width()
                .justify(Justify::Between)
                .children(pots.iter().enumerate().map(|(at, pot)| {
                    let strong = paint(model.border_strong);
                    let tip_theme = cx.theme().clone();
                    let name = pot.name;
                    let mut ring = column()
                        .size(size, size)
                        .padding(2.0)
                        .radius(size / 2.0)
                        .border(
                            2.0,
                            if pot.active {
                                paint(model.ink)
                            } else {
                                paint(model.ink.alpha(0.0))
                            },
                        )
                        .role(Role::Button)
                        .label(name)
                        .tooltip(move || {
                            secant_kit::tooltip(&tip_theme, name).layer(Place::TOOLTIP)
                        })
                        .press_scale(0.94)
                        .pressed(|s| s.opacity(0.8))
                        .selected(pot.active)
                        .child(
                            el().fill_width()
                                .fill_height()
                                .radius(size / 2.0)
                                .fill(paint(pot.paint))
                                .border(1.0, paint(model.border))
                                .decorative(),
                        );
                    ring = if pot.active {
                        ring.hover(|s| s.fill(Tok::Hover))
                    } else {
                        ring.hover(move |s| s.border(2.0, strong))
                    };
                    ask(ring, ThemePress::Preset(line * per_row + at), host)
                }))
        });
    column().fill_width().gap(model.md).children(rows)
}

/// A polyline around the knob's centre from one angle to another.
fn knob_arc(from: f32, to: f32, radius: f32, width: f32) -> Option<Icon> {
    let center = KNOB_SIZE / 2.0;
    let steps = (((to - from).abs() / 3.0).ceil() as usize).max(1);
    let mut data = String::new();
    for step in 0..=steps {
        let (dx, dy) = knob_dir(from + (to - from) * step as f32 / steps as f32);
        data.push_str(&format!(
            "{}{} {}",
            if step == 0 { "M" } else { "L" },
            center + dx * radius,
            center + dy * radius
        ));
    }
    let path = Path::parse(&data).ok()?;
    Some(Icon::new(
        [0.0, 0.0, KNOB_SIZE, KNOB_SIZE],
        vec![path.stroke(width)],
    ))
}

fn knob(model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let ring = KNOB_SIZE / 2.0 - 5.0;
    let center = KNOB_SIZE / 2.0;
    let line = |shape: Option<Icon>, ink: Hsla| {
        shape.map_or_else(el, |shape| {
            icon(&shape)
                .left(0.0)
                .top(0.0)
                .size(KNOB_SIZE, KNOB_SIZE)
                .ink(paint(ink))
                .pass_through()
                .decorative()
        })
    };
    let (dx, dy) = knob_dir(picker.angle);
    let pointer = Path::parse(&format!(
        "M{} {}L{} {}",
        center + dx * (ring - 13.0),
        center + dy * (ring - 13.0),
        center + dx * (ring - 3.0),
        center + dy * (ring - 3.0)
    ))
    .ok()
    .map(|path| Icon::new([0.0, 0.0, KNOB_SIZE, KNOB_SIZE], vec![path.stroke(2.0)]));
    let mut layer = stack()
        .size(KNOB_SIZE, KNOB_SIZE)
        .role(Role::Group)
        .label(THEME_TEXTURE_LABEL)
        .value(format!("{:.0}%", picker.g * 100.0))
        .child(line(
            knob_arc(KNOB_START, -KNOB_START, ring, 2.0),
            model.border_strong,
        ));
    if picker.angle > KNOB_START + 0.5 {
        layer = layer.child(line(
            knob_arc(KNOB_START, picker.angle, ring, 2.0),
            model.accent,
        ));
    }
    layer = layer.child(line(pointer, model.ink));
    for detent in KNOB_DETENTS {
        let (dx, dy) = knob_dir(KNOB_START + KNOB_SWEEP * detent);
        let lit = picker.g >= detent - 1e-3;
        layer = layer.child(
            el().left(center + dx * (ring + 4.0) - 1.25)
                .top(center + dy * (ring + 4.0) - 1.25)
                .size(2.5, 2.5)
                .radius(1.25)
                .fill(paint(if lit { model.accent } else { model.border }))
                .pass_through()
                .decorative(),
        );
    }
    drags(
        layer,
        ThemeControl::Knob,
        (KNOB_SIZE, KNOB_SIZE),
        (0.0, 0.0),
        host,
    )
}

fn glass(cx: &mut Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let value = model.picker.translucency.clamp(0.0, 1.0);
    let thumb_left = value * (GLASS_W - GLASS_THUMB);
    let track_top = (GLASS_H - 4.0) / 2.0;
    let track = |width: f32, ink: Hsla| {
        el().left(0.0)
            .top(track_top)
            .size(width, 4.0)
            .radius(2.0)
            .fill(paint(ink))
            .pass_through()
            .decorative()
    };
    let thumb = el()
        .left(thumb_left)
        .top((GLASS_H - GLASS_THUMB) / 2.0)
        .size(GLASS_THUMB, GLASS_THUMB)
        .radius(GLASS_THUMB / 2.0)
        .fill(paint(crate::ui_types::white()))
        .elevation(cx, 1)
        .pass_through()
        .decorative();
    let layer = stack()
        .size(GLASS_W, GLASS_H)
        .role(Role::Group)
        .label(THEME_GLASS_LABEL)
        .value(format!("{:.0}%", value * 100.0))
        .child(track(GLASS_W, model.border_strong))
        .child(track(GLASS_THUMB / 2.0 + thumb_left, model.accent))
        .child(thumb);
    drags(
        layer,
        ThemeControl::Glass,
        (GLASS_W, GLASS_H),
        (0.0, 0.0),
        host,
    )
}

fn finish(cx: &mut Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let column_of = |label: &'static str, control: El| {
        column()
            .gap(model.sm)
            .child(
                row().height(16.0).align(Align::Center).child(
                    text(label)
                        .font_size(model.row_text)
                        .weight(600.0)
                        .ink(paint(model.muted))
                        .decorative(),
                ),
            )
            .child(row().height(KNOB_SIZE).align(Align::Center).child(control))
    };
    let texture = column_of("Texture", knob(model, host));
    let slider = column_of("Glass", glass(cx, model, host));
    column()
        .fill_width()
        .gap((model.lg - 1.0).max(0.0))
        .child(
            el().fill_width()
                .height(1.0)
                .fill(paint(model.border))
                .decorative(),
        )
        .child(
            row()
                .fill_width()
                .justify(Justify::Between)
                .child(texture)
                .child(slider),
        )
}

pub(crate) fn element(cx: &mut Cx, model: &ThemePickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let rise = PANEL_RISE * (1.0 - picker.visibility);
    let chip = chip(cx, model, host);
    let field = field(cx, model, host);
    let depth = dial(cx, model, host);
    let pots = presets(cx, model, host);
    let finish = finish(cx, model, host);
    let (parts, width, bottom) = if picker.compact {
        let wheel = column()
            .width(FIELD_SIZE)
            .gap(model.md)
            .child(field)
            .child(depth);
        let options = column()
            .width(FIELD_SIZE)
            .gap(model.xl)
            .child(chip)
            .child(pots)
            .child(finish);
        (
            row().gap(model.xl).child(wheel).child(options),
            FIELD_SIZE * 2.0 + model.xl,
            model.md,
        )
    } else {
        (
            column()
                .fill_width()
                .gap(model.xl)
                .children([chip, field, depth, pots, finish]),
            FIELD_SIZE,
            BOTTOM,
        )
    };
    let panel = column()
        .key(PANEL)
        .role(Role::Dialog)
        .label(THEME_PICKER_TITLE)
        .left(model.left)
        .bottom(bottom - rise)
        .width(width + 2.0 * model.xl)
        .padding(model.xl)
        .gap(model.xl)
        .radius(model.radius)
        .squircle()
        .material(cx, secant_kit::Material::Thick)
        .floating(cx, 3)
        .opacity(picker.visibility)
        .child(parts);
    // No backdrop, so a press outside the panel still lands on what is under
    // it. The overlay's root dismisses at the window's level
    // (`OverlayRoot::handle_mouse`).
    let layer = stack().key(LAYER).fill_width().fill_height();
    if !picker.interactive {
        return layer.pass_through().child(panel);
    }
    layer.child(
        panel
            .focus_scope()
            .press_keeps_focus()
            .on_press_down(|_| {})
            .on_context_menu(|_, _| {})
            .menu_press(MenuPress::TakenDown),
    )
}
