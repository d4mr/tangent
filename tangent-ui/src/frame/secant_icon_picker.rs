//! The space icon picker: a popover over the rail with an Icon and an Emoji
//! tab, a search field and a grid of results.
//!
//! The picker's state is the frame's: its target and tab are [`WindowState`]'s,
//! its query and its filtered results the picker state's
//! ([`IconPickerProjection`]). A press goes to the root's one gateway. The grid
//! is virtual: only the rows in view exist here.
//!
//! [`WindowState`]: crate::state::WindowState

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::list::{VirtualList, virtual_list};
use secant::prelude::*;
use secant::vector::{Icon, Path};
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph, phosphor};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::spaces::{EMOJI_CATEGORIES, ICON_PICKER_CLEAR_LABEL, ICON_PICKER_RESULTS, ICON_PICKER_TITLE, ICON_PICKER_WIDTH, IconCell, IconPickerProjection, IconPress};
use crate::components::{GlassWeight, MENU_ROW_TEXT, menu_glass};
use crate::state::IconPickerTab;
use crate::theme::Theme;

/// The search field.
pub(crate) const FIELD: &str = "icon-picker-search";
/// The panel: the overlay publishes its rect as panel glass.
pub(crate) const PANEL: &str = "icon-picker-panel";
const LAYER: &str = "icon-picker-layer";
const PAD: f32 = 14.0;
const CELL: f32 = 34.0;
const GAP: f32 = 4.0;
/// Held for the scrollbar, so the last column never sits under it.
const GUTTER: f32 = 10.0;

/// The picker, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IconPickerModel {
    pub picker: IconPickerProjection,
    pub radius: f32,
    pub radius_md: f32,
    pub radius_xs: f32,
    pub text: f32,
    pub accent: Hsla,
    pub well: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub caret: Hsla,
}

impl IconPickerModel {
    pub(crate) fn capture(picker: IconPickerProjection, theme: &Theme) -> Self {
        Self {
            picker,
            radius: theme.radius.panel.into(),
            radius_md: theme.radius.md.into(),
            radius_xs: theme.radius.xs.into(),
            text: theme.text.sidebar_row.into(),
            accent: theme.accent,
            well: theme.input_bg,
            hover: theme.surface_hover,
            active: theme.surface_active,
            caret: menu_glass(theme, GlassWeight::Regular).over(theme.frame_base.alpha(1.0)),
        }
    }
}

fn ask(el: El, press: IconPress, host: &Rc<Host>) -> El {
    let host = host.clone();
    el.cursor(Cursor::Pointer)
        .press_scale(0.95)
        .pressed(|s| s.opacity(0.76))
        .on_press_down(move |_| host.request(RootRequest::IconPicker(press.clone())))
}

fn segment(model: &IconPickerModel, tab: IconPickerTab, label: &str, host: &Rc<Host>) -> El {
    let active = model.picker.tab == tab;
    let hover = paint(model.hover);
    let mut button = row()
        .size(82.0, 28.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(model.radius_xs)
        .squircle()
        .role(Role::Button)
        .label(label.to_string())
        .selected(active)
        .child(text(label.to_string()).font_size(model.text).ink(if active { Ink::Primary } else { Ink::Faint }).decorative());
    button = if active { button.fill(paint(model.accent)) } else { button.hover(move |s| s.fill(hover.clone())) };
    ask(button, IconPress::Tab(tab), host)
}

fn cell(model: &IconPickerModel, item: &IconCell, host: &Rc<Host>) -> El {
    let selected = item.value == model.picker.selected;
    let hover = paint(if selected { model.active } else { model.hover });
    let mut button = column()
        .size(CELL, CELL)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(model.radius_md)
        .squircle()
        .role(Role::Button)
        .label(item.name.to_string())
        .selected(selected)
        .hover(move |s| s.fill(hover.clone()));
    if selected {
        button = button.fill(paint(model.active));
    }
    let shown = match item.value.strip_prefix("phosphor:") {
        Some(name) => phosphor(name).map_or_else(el, |glyph| icon(&glyph).size(19.0, 19.0).ink(if selected { Ink::Primary } else { Ink::Quiet }).decorative()),
        None => text(item.value.clone()).font_size(20.0).decorative(),
    };
    ask(button.child(shown), IconPress::Choose(item.value.clone()), host)
}

/// The results, in rows of as many cells as the panel holds.
fn grid(cx: &mut Cx, model: &IconPickerModel, host: &Rc<Host>) -> El {
    let cells = model.picker.cells.clone();
    if cells.is_empty() {
        let empty = if model.picker.tab == IconPickerTab::Icons { "No icons found" } else { "No emoji found" };
        return column()
            .grow()
            .fill_width()
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::List)
            .label(ICON_PICKER_RESULTS)
            .child(text(empty).font_size(model.text).ink(Ink::Faint));
    }
    let width = ICON_PICKER_WIDTH - 2.0 * PAD - GUTTER;
    let columns = (((width + GAP) / (CELL + GAP)).floor() as usize).max(1);
    let rows = cells.len().div_ceil(columns);
    let key = format!("icon-picker-grid-{:?}-{}-{}", model.picker.tab, model.picker.group, model.picker.reset);
    let list = VirtualList::uniform(rows, CELL + GAP).key(|i| i as u64);
    let body = virtual_list(cx, key, list, |_, index| {
        let from = index * columns;
        let to = (from + columns).min(cells.len());
        row().gap(GAP).children(cells[from..to].iter().map(|item| cell(model, item, host)))
    });
    column().grow().fill_width().role(Role::List).label(ICON_PICKER_RESULTS).child(body.fill_width().fill_height())
}

/// The caret under the panel, pointing at the rail's icon.
fn caret(model: &IconPickerModel) -> El {
    let shape = Path::parse("M0 0 L20 0 L10 10 Z").map(|path| Icon::new([0.0, 0.0, 20.0, 10.0], vec![path.fill()]));
    match shape {
        Ok(shape) => icon(&shape)
            .left(model.picker.panel_left + model.picker.pointer_left)
            .bottom(30.0)
            .size(20.0, 10.0)
            .ink(paint(model.caret))
            .pass_through()
            .decorative(),
        Err(_) => el().decorative(),
    }
}

pub(crate) fn element(cx: &mut Cx, model: &IconPickerModel, host: &Rc<Host>) -> El {
    let picker = &model.picker;
    let query = cx.state(&format!("icon-picker-query-{}", picker.reset), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let search = field(query)
        .key(FIELD)
        .grow()
        .font_size(MENU_ROW_TEXT)
        .focus_ring(false)
        .placeholder(picker.placeholder)
        .label(picker.placeholder)
        .on_edit(move |_, value| edit.request(RootRequest::IconPicker(IconPress::Query(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::IconPicker(IconPress::Submit)));
    let search = row()
        .fill_width()
        .height(crate::components::BUTTON_HEIGHT)
        .padding_xy(12.0, 0.0)
        .gap(8.0)
        .align(Align::Center)
        .radius(model.radius_md)
        .squircle()
        .fill(paint(model.well))
        .child(icon(&glyph(Glyph::Search)).size(MENU_ROW_TEXT, MENU_ROW_TEXT).ink(Ink::Faint).decorative())
        .child(search);
    let tabs = row()
        .height(34.0)
        .padding(3.0)
        .align(Align::Center)
        .radius(model.radius_md)
        .squircle()
        .fill(paint(model.well))
        .child(segment(model, IconPickerTab::Icons, "Icon", host))
        .child(segment(model, IconPickerTab::Emoji, "Emoji", host));
    let clear_hover = paint(model.hover);
    let mut clear = column()
        .right(0.0)
        .top(2.0)
        .size(30.0, 30.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(model.radius_md)
        .role(Role::Button)
        .label(ICON_PICKER_CLEAR_LABEL)
        .hover(move |s| s.fill(clear_hover.clone()));
    if let Some(trash) = phosphor("trash") {
        clear = clear.child(icon(&trash).size(18.0, 18.0).ink(Ink::Quiet).decorative());
    }
    let header = stack()
        .fill_width()
        .height(34.0)
        .child(row().fill_width().height(34.0).justify(Justify::Center).child(tabs))
        .child(ask(clear, IconPress::Clear, host));
    let height = if picker.tab == IconPickerTab::Emoji { 452.0 } else { 418.0 };
    let mut panel = column()
        .key(PANEL)
        .role(Role::Dialog)
        .label(ICON_PICKER_TITLE)
        .left(picker.panel_left)
        .bottom(40.0 - super::anim::PANEL_RISE * (1.0 - picker.visibility))
        .size(ICON_PICKER_WIDTH, height)
        .padding(PAD)
        .gap(9.0)
        .clip()
        .radius(model.radius)
        .squircle()
        .material(cx, secant_kit::Material::Thick)
        .floating(cx, 3)
        .opacity(picker.visibility)
        .child(header)
        .child(search)
        .child(grid(cx, model, host));
    if picker.tab == IconPickerTab::Emoji {
        let hover = paint(model.hover);
        let categories = EMOJI_CATEGORIES.iter().map(|(name, group, label)| {
            let active = picker.group == *group;
            let hover = hover.clone();
            let mut button = column()
                .size(29.0, 29.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radius(model.radius_md)
                .role(Role::Button)
                .label(label.to_string())
                .selected(active)
                .hover(move |s| s.fill(hover.clone()));
            if active {
                button = button.fill(paint(model.active));
            }
            if let Some(mark) = phosphor(name) {
                button = button.child(icon(&mark).size(16.0, 16.0).ink(if active { Ink::Primary } else { Ink::Faint }).decorative());
            }
            ask(button, IconPress::Group(*group), host)
        });
        panel = panel.child(row().fill_width().justify(Justify::Between).align(Align::Center).children(categories));
    }
    let layer = stack().key(LAYER).fill_width().fill_height();
    if !picker.interactive {
        // Leaving: a picture of itself, as GPUI's.
        return layer.pass_through().child(panel).child(caret(model).opacity(picker.visibility));
    }
    let menu = host.clone();
    let panel = panel
        // A left press in the panel is the panel's and leaves the keyboard
        // in the search; the right button dismisses.
        .press_keeps_focus()
        .on_press_down(|_| {})
        .on_context_menu(move |act, _| {
            menu.request(RootRequest::IconPicker(IconPress::Dismiss));
            act.blur();
        })
        .menu_press(MenuPress::TakenDown);
    // No backdrop, so a press outside the panel still lands on the row under
    // it. The overlay's root dismisses at the window's level
    // (`OverlayRoot::handle_mouse`).
    layer.child(panel).child(caret(model).opacity(picker.visibility))
}
