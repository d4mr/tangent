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

use secant::list::{VirtualList, virtual_list};
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph, panel_above, phosphor};

use super::secant_about::{Craft, ico, raised, recessed};
use super::secant_sidebar::{Host, RootRequest};
use super::spaces::{
    EMOJI_CATEGORIES, ICON_PICKER_CLEAR_LABEL, ICON_PICKER_RESULTS, ICON_PICKER_TITLE,
    ICON_PICKER_WIDTH, IconCell, IconPickerProjection, IconPress,
};
use crate::components::MENU_ROW_TEXT;
use crate::state::IconPickerTab;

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

fn ask(el: El, press: IconPress, host: &Rc<Host>) -> El {
    let host = host.clone();
    el.cursor(Cursor::Pointer)
        .press_scale(0.95)
        .pressed(|s| s.opacity(0.76))
        .on_press_down(move |_| host.request(RootRequest::IconPicker(press.clone())))
}

fn segment(
    craft: &Craft,
    selected: IconPickerTab,
    tab: IconPickerTab,
    label: &'static str,
    host: &Rc<Host>,
) -> El {
    let active = selected == tab;
    let plate = active.then(|| {
        raised(el().inset(0.0).radius(14.0), craft)
            .shared("icon-picker-selection")
            .animate(secant::motion::Spring::new(0.22, 0.04))
            .decorative()
    });
    let hover = craft.wash.rest;
    let button = stack()
        .size(82.0, 28.0)
        .radius(14.0)
        .role(Role::Button)
        .label(label)
        .selected(active)
        .hover(move |s| s.fill(hover))
        .children(plate)
        .child(
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(
                    text(label)
                        .font_size(12.0)
                        .weight(if active { 600.0 } else { 500.0 })
                        .ink(if active { Ink::Primary } else { Ink::Quiet })
                        .decorative(),
                ),
        );
    ask(button, IconPress::Tab(tab), host)
}

fn tile(craft: &Craft, size: f32, label: &str, selected: bool) -> El {
    let button = column()
        .size(size, size)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(size * 0.29)
        .squircle()
        .role(Role::Button)
        .label(label.to_owned())
        .selected(selected);
    if selected {
        raised(button, craft)
    } else {
        let hover = craft.wash.hover;
        button.hover(move |s| s.fill(hover))
    }
}

fn cell(craft: &Craft, picker: &IconPickerProjection, item: &IconCell, host: &Rc<Host>) -> El {
    let selected = item.value == picker.selected;
    let button = tile(craft, CELL, item.name, selected);
    let shown = match item.value.strip_prefix("phosphor:") {
        Some(name) => phosphor(name).map_or_else(el, |glyph| {
            icon(&glyph)
                .size(19.0, 19.0)
                .ink(if selected { Ink::Primary } else { Ink::Quiet })
                .decorative()
        }),
        None => text(item.value.clone()).font_size(20.0).decorative(),
    };
    ask(
        button.child(shown),
        IconPress::Choose(item.value.clone()),
        host,
    )
}

/// The results, in rows of as many cells as the panel holds.
fn grid(cx: &mut Cx, craft: &Craft, picker: &IconPickerProjection, host: &Rc<Host>) -> El {
    let cells = picker.cells.clone();
    if cells.is_empty() {
        let empty = if picker.tab == IconPickerTab::Icons {
            "No icons found"
        } else {
            "No emoji found"
        };
        return column()
            .grow()
            .fill_width()
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::List)
            .label(ICON_PICKER_RESULTS)
            .child(text(empty).font_size(13.0).ink(Ink::Faint));
    }
    let width = ICON_PICKER_WIDTH - 2.0 * PAD - GUTTER;
    let columns = (((width + GAP) / (CELL + GAP)).floor() as usize).max(1);
    let inset = (width + GUTTER - (columns as f32 * (CELL + GAP) - GAP)) / 2.0;
    let rows = cells.len().div_ceil(columns);
    let key = format!(
        "icon-picker-grid-{:?}-{}-{}",
        picker.tab, picker.group, picker.reset
    );
    let list = VirtualList::uniform(rows, CELL + GAP).key(|i| i as u64);
    let body = virtual_list(cx, key, list, |_, index| {
        let from = index * columns;
        let to = (from + columns).min(cells.len());
        row().padding_xy(inset, 0.0).gap(GAP).children(
            cells[from..to]
                .iter()
                .map(|item| cell(craft, picker, item, host)),
        )
    });
    column()
        .grow()
        .fill_width()
        .role(Role::List)
        .label(ICON_PICKER_RESULTS)
        .child(body.fill_width().fill_height())
}

pub(crate) fn element(cx: &mut Cx, picker: &IconPickerProjection, host: &Rc<Host>) -> El {
    let craft = Craft::of(cx.theme());
    let query = cx.state(&format!("icon-picker-query-{}", picker.reset), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let search = field(query)
        .key(FIELD)
        .grow()
        .font_size(MENU_ROW_TEXT)
        .focus_ring(false)
        .placeholder(picker.placeholder)
        .label(picker.placeholder)
        .on_edit(move |_, value| {
            edit.request(RootRequest::IconPicker(IconPress::Query(value.to_string())))
        })
        .on_submit(move |_| submit.request(RootRequest::IconPicker(IconPress::Submit)));
    let search = recessed(
        row()
            .fill_width()
            .height(34.0)
            .padding_xy(11.0, 0.0)
            .gap(8.0)
            .align(Align::Center)
            .radius(9.0)
            .squircle(),
        &craft,
    )
    .child(
        icon(&glyph(Glyph::Search))
            .size(14.0, 14.0)
            .ink(Ink::Faint)
            .decorative(),
    )
    .child(search);
    let tabs = recessed(
        row()
            .height(34.0)
            .padding(3.0)
            .gap(2.0)
            .align(Align::Center)
            .radius(17.0),
        &craft,
    )
    .child(segment(
        &craft,
        picker.tab,
        IconPickerTab::Icons,
        "Icon",
        host,
    ))
    .child(segment(
        &craft,
        picker.tab,
        IconPickerTab::Emoji,
        "Emoji",
        host,
    ));
    let clear = tile(&craft, 30.0, ICON_PICKER_CLEAR_LABEL, false)
        .right(0.0)
        .top(2.0)
        .child(ico("trash", 16.0, Ink::Quiet));
    let header = stack()
        .fill_width()
        .height(34.0)
        .child(
            row()
                .fill_width()
                .height(34.0)
                .justify(Justify::Center)
                .child(tabs),
        )
        .child(ask(clear, IconPress::Clear, host));
    let height = if picker.tab == IconPickerTab::Emoji {
        452.0
    } else {
        418.0
    };
    let mut panel = column()
        .key(PANEL)
        .role(Role::Dialog)
        .label(ICON_PICKER_TITLE)
        .size(ICON_PICKER_WIDTH, height)
        .padding(PAD)
        .gap(9.0)
        .clip()
        .child(header)
        .child(search)
        .child(grid(cx, &craft, picker, host));
    if picker.tab == IconPickerTab::Emoji {
        let categories = EMOJI_CATEGORIES.iter().map(|(name, group, label)| {
            let active = picker.group == *group;
            let mut button = tile(&craft, 29.0, label, active);
            if let Some(mark) = phosphor(name) {
                button = button.child(
                    icon(&mark)
                        .size(16.0, 16.0)
                        .ink(if active { Ink::Primary } else { Ink::Faint })
                        .decorative(),
                );
            }
            ask(button, IconPress::Group(*group), host)
        });
        panel = panel.child(
            row()
                .fill_width()
                .justify(Justify::Between)
                .align(Align::Center)
                .children(categories),
        );
    }
    let layer = stack().key(LAYER).fill_width().fill_height();
    let popover = |body| {
        let left = (picker.anchor_x - ICON_PICKER_WIDTH / 2.0).max(12.0);
        panel_above(cx, ICON_PICKER_WIDTH, picker.anchor_x - left, body)
            .left(left)
            .bottom(31.0 - super::anim::PANEL_RISE * (1.0 - picker.visibility))
            .opacity(picker.visibility)
    };
    if !picker.interactive {
        return layer.pass_through().child(popover(panel));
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
    layer.child(popover(panel))
}
