//! The Library: the panel the sidebar's strip slides off to reveal, over the
//! Library's projection ([`LibraryProjection`]).
//!
//! The sidebar state stays the authority on whether the Library is open, its
//! section, the search, the kind filter, what is armed and what a press opens;
//! every press, edit and key goes back to it ([`LibraryPress`]). Spaces is the
//! root's full-window overview, not this panel's: the panel leaves it empty.
//!
//! Parts the kit does not have are built here from kit primitives in its style:
//! the section tabs, the search pill, the kind chips and badges, the download
//! row with its hover-revealed remove, the Media tile and the empty state's fan.

use std::rc::Rc;

use gpui::Hsla;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};

use super::library::{self as lib, LibraryEmpty, LibraryItem, LibraryPress, LibraryProjection, LiveDownload};
use super::secant_host::{paint, slice_fill};
use super::secant_sidebar::{Host, RootRequest};
use crate::host_event::DownloadCommand;
use crate::state::{DownloadKind, LibrarySection};
use crate::theme::Theme;

/// The search field's key: focus follows it.
pub(crate) const FIELD: &str = "library-search";
/// The kind menu's panel: the glass the overlay publishes for it.
pub(crate) const MENU: &str = "library-filter-menu";

const MEDIA_GAP: f32 = 8.0;
const TEXT: f32 = crate::components::MENU_ROW_TEXT;
const CONTROL: f32 = crate::components::ROW_CONTROL_SIZE;
const CONTROL_GAP: f32 = 2.0;
const SHOW_MORE_H: f32 = 36.0;

/// The Library for one window, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LibraryModel {
    pub lib: LibraryProjection,
    /// The strip's own width: it slides at the sidebar's width, never the
    /// panel's.
    pub strip_width: f32,
    /// The width the sidebar takes now (easing to the panel's): what shows.
    pub visible_width: f32,
    /// The frame fill behind the strip while it slides, as an opaque card
    /// (the full window-height slice, as GPUI's).
    pub card: Vec<(crate::theme::FrameSlice, f32)>,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub radius_md: f32,
    pub row_text: f32,
    pub url_text: f32,
    pub hover: Hsla,
    pub accent: Hsla,
    /// A paused download's progress.
    pub muted: Hsla,
}

impl LibraryModel {
    pub(crate) fn capture(lib: LibraryProjection, theme: &Theme, strip_width: f32, visible_width: f32, height: f32) -> Self {
        Self {
            lib,
            strip_width,
            visible_width,
            card: theme.frame_fill_slices(0.0, height, height),
            xs: theme.space.xs.into(),
            md: theme.space.md.into(),
            radius_md: theme.radius.md.into(),
            row_text: theme.text.sidebar_row.into(),
            url_text: theme.text.url_text.into(),
            hover: theme.surface_hover,
            accent: theme.accent,
            muted: theme.text_muted,
        }
    }
}

/// Act as the primary button goes down without taking the press from the host;
/// assistive technology's press too.
pub(super) fn on_down(el: El, handler: impl Fn(&mut Act) + 'static) -> El {
    let handler = Rc::new(handler);
    let keys = handler.clone();
    el.on_pointer_down(move |act, p| {
        if p.button == secant::Button::Primary && !p.modifiers.ctrl {
            handler(act);
        }
    })
    .on_press_through(move |act| {
        if !act.by_pointer() {
            keys(act);
        }
    })
}

fn ask(host: &Rc<Host>, press: LibraryPress) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(RootRequest::Library(press.clone()))
}

/// A kind's plate: a squircle in its hue with a glyph (the kit's file
/// glyph for every kind until the kit has Phosphor's).
fn kind_plate(model: &LibraryModel, kind: DownloadKind, size: f32) -> El {
    let (plate, ink) = model.kind(kind);
    column()
        .size(size, size)
        .radius(size * KIND_ROUNDING)
        .squircle()
        .fill(paint(plate))
        .align(Align::Center)
        .justify(Justify::Center)
        .child(icon(&glyph(Glyph::File)).size(size * 0.52, size * 0.52).ink(paint(ink)).decorative())
}

/// A file's thumbnail: an image's own pixels when the host sent them,
/// else its plate.
fn thumb(model: &LibraryModel, kind: DownloadKind, png: Option<&crate::state::Png>, size: f32) -> El {
    match png.and_then(super::secant_top_bar::icon) {
        Some(bitmap) => image(&bitmap).size(size, size).fit(Fit::Contain).radius(size * 0.16).decorative(),
        None => kind_plate(model, kind, size),
    }
}

/// The sidebar while the Library exists: the panel, clipped to what the
/// strip has vacated, and the strip slid right over it as an opaque card.
pub(crate) fn slide(cx: &mut Cx, model: &LibraryModel, strip: El, host: &Rc<Host>) -> El {
    let shift = model.lib.shift;
    let mut card = stack().offset(shift, 0.0).width(model.strip_width).fill_height();
    if shift > 0.0 {
        card = card.child(column().inset(0.0).decorative().children(
            model.card.iter().map(|(slice, weight)| el().fill_width().grow_by(*weight).shrink(1.0).basis(0.0).fill(slice_fill(slice))),
        ));
    }
    let mut panel = element(cx, model, host);
    if !model.lib.interactive {
        // Leaving: a picture of itself.
        panel = panel.disabled(true).pass_through();
    }
    stack()
        .width(model.visible_width.max(model.strip_width))
        .fill_height()
        .clip()
        .child(stack().width(shift).fill_height().clip().child(panel))
        .child(card.child(strip))
}

/// The panel: the section rail, the section, and Back to tabs below.
pub(crate) fn element(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let content = match l.section {
        LibrarySection::Downloads => downloads(cx, model, host),
        LibrarySection::Media => media(cx, model, host),
        LibrarySection::Spaces => el().grow(),
    };
    let back = on_down(
        column()
            .size(28.0, 28.0)
            .radius(model.radius_md)
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .hover({
                let hover = paint(model.hover);
                move |s| s.fill(hover.clone())
            })
            .role(Role::Button)
            .label(lib::LIBRARY_BACK_LABEL)
            .child(icon(&glyph(Glyph::Back)).size(16.0, 16.0).ink(Ink::Quiet).decorative()),
        ask(host, LibraryPress::Close),
    );
    column()
        .key("library")
        .role(Role::Group)
        .label(lib::LIBRARY_LABEL)
        .width(l.panel_width)
        .fill_height()
        .padding_sides([0.0, lib::TRAFFIC_LIGHTS_CLEAR, 0.0, 0.0])
        // A press on the panel's bare parts is not taken from the host.
        .on_press_through(|_| {})
        .child(
            row()
                .grow()
                .fill_width()
                .child(rail(model, host))
                .child(column().grow().fill_height().clip().padding_sides([0.0, 0.0, model.lg, 0.0]).child(content)),
        )
        .child(row().fill_width().height(40.0).padding_xy(model.lg, 0.0).align(Align::Center).child(back))
}

/// The section rail: glyph-over-caption tabs, one plate under the chosen.
fn rail(model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let items = [
        (LibrarySection::Media, "Media", Glyph::Camera),
        (LibrarySection::Downloads, "Downloads", Glyph::Download),
        (LibrarySection::Spaces, "Spaces", Glyph::Split),
    ];
    let hover = paint(model.hover);
    let mut tabs = column().fill_width().gap(RAIL_GAP).padding_xy(RAIL_INSET, 0.0).role(Role::TabList).label(lib::LIBRARY_SECTIONS_LABEL);
    for (section, label, which) in items {
        let selected = section == l.section;
        let ink = if selected { Ink::Primary } else { Ink::Faint };
        let mut tab = column()
            .fill_width()
            .height(RAIL_ITEM_H)
            .gap(model.sm)
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(model.radius_lg)
            .squircle()
            .cursor(Cursor::Pointer)
            .role(Role::Tab)
            .label(label)
            .selected(selected)
            .child(icon(&glyph(which)).size(18.0, 18.0).ink(ink).decorative())
            .child(text(label).font_size(model.caption).weight(if selected { 600.0 } else { 500.0 }).ink(ink));
        if !selected {
            let hover = hover.clone();
            tab = tab.hover(move |s| s.fill(hover.clone()));
        }
        tabs = tabs.child(on_down(tab, ask(host, LibraryPress::Section(section))));
    }
    // The plate slides between the tabs on GPUI's spring.
    let plate = el()
        .offset(RAIL_INSET, l.rail_plate * (RAIL_ITEM_H + RAIL_GAP))
        .size(RAIL_W - 2.0 * RAIL_INSET, RAIL_ITEM_H)
        .radius(model.radius_lg)
        .squircle()
        .fill(paint(model.active))
        .decorative();
    stack().width(RAIL_W).fill_height().child(plate).child(tabs)
}

/// The search pill (the field, and a clear button while it has text) and
/// what sits beside it.
fn search(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, trailing: Option<El>) -> El {
    let l = &model.lib;
    let query = cx.state(&format!("library-query-{}", l.search_fresh), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let key = |chord: &'static str, platform: bool| {
        let host = host.clone();
        let name = chord.rsplit('-').next().unwrap_or(chord).to_string();
        move |_: &mut Act| host.request(RootRequest::Library(LibraryPress::Key(name.clone(), platform)))
    };
    let armed = l.items.iter().any(|item| matches!(item, LibraryItem::Row { armed: true, .. } | LibraryItem::Tile { armed: true, .. }));
    let mut words = field(query)
        .key(FIELD)
        .grow()
        .font_size(TEXT)
        .focus_ring(false)
        .placeholder(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .label(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| edit.request(RootRequest::Library(LibraryPress::Search(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::Library(LibraryPress::OpenArmed)))
        // The arrows arm items, before the caret, as GPUI's root routes them
        // (not taken from the host).
        .shortcut_through("down", key("down", false))
        .shortcut_through("up", key("up", false));
    if l.section == LibrarySection::Media && l.input.is_empty() {
        words = words.shortcut_through("left", key("left", false)).shortcut_through("right", key("right", false));
    }
    if armed {
        words = words.shortcut("cmd-backspace", key("backspace", true));
    }
    let mut pill = row()
        .grow()
        .height(BUTTON_H)
        .padding_xy(model.md + model.xs, 0.0)
        .gap(model.md)
        .radius(model.radius_md)
        .squircle()
        .fill(paint(model.field))
        .clip()
        .align(Align::Center)
        .child(icon(&glyph(Glyph::Search)).size(TEXT, TEXT).ink(Ink::Faint).decorative())
        .child(words);
    if !l.input.is_empty() {
        let clear = host.clone();
        pill = pill.child(
            column()
                .size(18.0, 18.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(lib::LIBRARY_CLEAR_LABEL)
                // Its press is its own, as GPUI's stops it.
                .press_keeps_focus()
                .on_press_down(move |act| {
                    query.set(act, String::new());
                    clear.request(RootRequest::Library(LibraryPress::Search(String::new())));
                })
                .child(icon(&glyph(Glyph::Close)).size(12.0, 12.0).ink(Ink::Faint).decorative()),
        );
    }
    row().fill_width().gap(model.sm).child(pill).children(trailing)
}

/// Library · Downloads: search and the kind filter, then one scroll of
/// every live download, the rows under day headers and "Show more".
fn downloads(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let pill = l.filter.as_ref().map(|(_, menu)| {
        let open = menu.is_some_and(|(open, _)| open);
        let mut pill = row()
            .height(BUTTON_H)
            .padding_xy(model.md + model.xs, 0.0)
            .gap(model.sm)
            .radius(model.radius_md)
            .squircle()
            .fill(paint(if l.kind.is_some() || open { model.active } else { model.field }))
            .align(Align::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(lib::LIBRARY_FILTER_LABEL)
            .expanded(open)
            .child(icon(&glyph(Glyph::Sliders)).size(13.0, 13.0).ink(if l.kind.is_some() { Ink::Accent } else { Ink::Faint }).decorative())
            .child(text(l.kind.map_or("Filter", DownloadKind::plural)).font_size(model.row_text).weight(500.0).ink(if l.kind.is_some() { Ink::Primary } else { Ink::Quiet }));
        let host = host.clone();
        let kind = l.kind;
        // Its press is its own, as GPUI's stops it.
        pill = pill.press_keeps_focus().on_press_down(move |_| host.request(RootRequest::Library(LibraryPress::Filter(kind, !open))));
        pill
    });
    let mut column_ = column().fill_width().fill_height().child(search(cx, model, host, pill));
    // Every live download leads, inside the one scroll, so a long list of
    // them can never push the rest out of reach.
    let mut list = column().key("library-list").fill_width().grow().scroll().padding_sides([0.0, 0.0, 0.0, model.md]);
    for download in &l.live {
        list = list.child(el().height(model.md)).child(live_download(model, host, download));
    }
    for item in &l.items {
        list = match item {
            LibraryItem::Header(label, first) => list.child(
                row()
                    .fill_width()
                    .height(if *first { 28.0 } else { 36.0 })
                    .align(Align::End)
                    .padding_sides([ALIGN_X, 0.0, ALIGN_X, 5.0])
                    .child(text(label.clone()).font_size(model.row_text).weight(600.0).ink(Ink::Faint).truncate()),
            ),
            LibraryItem::Row { id, filename, subtitle, kind, armed, icon, commands, removable } => {
                list.child(download_row(model, host, *id, filename, subtitle, *kind, *armed, icon.as_ref(), commands, *removable))
            }
            LibraryItem::Tile { .. } => list,
        };
    }
    if let Some(label) = &l.show_more {
        list = list.child(show_more(model, host, label));
    }
    let body = match &l.empty {
        Some(empty) => empty_state(model, empty),
        None => list,
    };
    column_ = column_.child(body);
    // The kind menu, under the pill at the section's right edge; a press
    // anywhere else in the section closes it. Keep `column_` inside the
    // same `stack` whether or not the menu is mounted so the search field
    // and list keep their element paths (focus and scroll state) across
    // menu open/close.
    let mut layer = stack().fill_width().fill_height().child(column_);
    let Some((kinds, Some((open, arrival)))) = &l.filter else {
        return layer;
    };
    if *open {
        let close = host.clone();
        let kind = l.kind;
        layer = layer.child(el().fill_width().fill_height().on_press_down(move |_| close.request(RootRequest::Library(LibraryPress::Filter(kind, false)))));
    }
    layer.child(
        filter_menu(cx, model, host, kinds, *open, *arrival)
            .top(BUTTON_H + model.sm)
            .right(0.0),
    )
}

/// The kind menu: All, then each kind present with its count, the one in
/// force checked. Leaving, a picture of itself.
fn filter_menu(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, kinds: &[(Option<DownloadKind>, usize)], open: bool, arrival: f32) -> El {
    let hover = paint(model.hover);
    let mut menu = column()
        .key(MENU)
        .width(MENU_W)
        .padding(model.xs)
        .radius(model.radius_panel)
        .squircle()
        .material(cx, secant_kit::Material::Regular)
        .elevation(cx, 3)
        .role(Role::Menu)
        .label(lib::LIBRARY_FILTER_LABEL);
    for (pick, count) in kinds {
        let chosen = *pick == model.lib.kind;
        let plate = match pick {
            Some(kind) => kind_plate(model, *kind, 20.0),
            None => column()
                .size(20.0, 20.0)
                .radius(20.0 * KIND_ROUNDING)
                .squircle()
                .fill(paint(model.active))
                .align(Align::Center)
                .justify(Justify::Center)
                .child(icon(&glyph(Glyph::Folder)).size(10.4, 10.4).ink(Ink::Quiet).decorative()),
        };
        let label = pick.map_or(lib::LIBRARY_ALL_KINDS, DownloadKind::plural);
        let host = host.clone();
        let pick = *pick;
        let hover = hover.clone();
        let mut row = row()
            .fill_width()
            .height(crate::components::MENU_ROW_HEIGHT)
            .padding_xy(model.sm, 0.0)
            .gap(model.md)
            .align(Align::Center)
            .radius(model.radius_md)
            .squircle()
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(hover.clone()))
            .role(Role::MenuItem)
            .label(label)
            .selected(chosen)
            // Its press is its own, as GPUI's stops it.
            .press_keeps_focus()
            .on_press_down(move |_| host.request(RootRequest::Library(LibraryPress::Filter(pick, false))))
            .child(plate)
            .child(text(label).font_size(TEXT).ink(Ink::Primary).grow())
            .child(text(count.to_string()).font_size(TEXT).ink(Ink::Faint));
        let check = el().size(14.0, 14.0);
        row = row.child(if chosen { check.child(icon(&glyph(Glyph::Check)).size(13.0, 13.0).ink(Ink::Accent).decorative()) } else { check });
        menu = menu.child(row);
    }
    if arrival < 1.0 {
        menu = menu.opacity(arrival).translate(0.0, -model.sm * (1.0 - arrival));
    }
    if open { menu } else { menu.disabled(true).pass_through() }
}

/// A 3-point progress track; `None` is an indeterminate stub.
fn progress(model: &LibraryModel, fraction: Option<f32>, fill: Hsla) -> El {
    let r = 1.5;
    stack()
        .fill_width()
        .height(3.0)
        .radius(r)
        .fill(paint(model.active))
        .clip()
        .child(row().fill_width().fill_height().child(el().grow_by(fraction.unwrap_or(0.18)).fill_height().radius(r).fill(paint(fill))).child(el().grow_by(1.0 - fraction.unwrap_or(0.18))))
        .decorative()
}

/// A control's glyph: the kit's where it has one, else Phosphor's.
fn control_icon(command: DownloadCommand) -> Option<secant::vector::Icon> {
    match command {
        DownloadCommand::Pause => secant_kit::chrome::phosphor("pause"),
        DownloadCommand::Resume => secant_kit::chrome::phosphor("play"),
        DownloadCommand::Retry => Some(glyph(Glyph::Reload)),
        DownloadCommand::Cancel => Some(glyph(Glyph::Close)),
    }
}

/// A button per command the host accepts for this download right now, and
/// nothing else. Each press is its own.
fn download_controls(model: &LibraryModel, host: &Rc<Host>, id: u32, filename: &str, commands: &[DownloadCommand]) -> El {
    let mut controls = row().gap(CONTROL_GAP).align(Align::Center);
    for command in commands {
        let command = *command;
        let hover = paint(model.hover);
        let mut control = column()
            .size(CONTROL, CONTROL)
            .radius(model.radius_md)
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(hover.clone()))
            .role(Role::Button)
            .label(format!("{} {filename}", lib::download_verb(command)))
            // A Tab stop that Enter presses; a pointer press is its own and
            // leaves the keyboard where it is.
            .focusable()
            .press_keeps_focus()
            .on_press_down(ask(host, LibraryPress::Command(id, command)))
            .on_press({
                let keys = ask(host, LibraryPress::Command(id, command));
                move |act| {
                    if !act.by_pointer() {
                        keys(act);
                    }
                }
            });
        if let Some(glyph) = control_icon(command) {
            control = control.child(icon(&glyph).size(TEXT, TEXT).ink(Ink::Quiet).decorative());
        }
        controls = controls.child(control);
    }
    controls
}

/// "Show more": the host owns the page size.
fn show_more(model: &LibraryModel, host: &Rc<Host>, label: &str) -> El {
    let hover = paint(model.hover);
    on_down(
        row()
            .fill_width()
            .height(SHOW_MORE_H)
            .margin_sides([0.0, model.xs, 0.0, 0.0])
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(model.radius_md)
            .squircle()
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(hover.clone()))
            .role(Role::Button)
            .label(label.to_string())
            .focusable()
            .child(text(label.to_string()).font_size(model.url_text).ink(Ink::Quiet).truncate()),
        ask(host, LibraryPress::ShowMore),
    )
}

/// One download: thumbnail, name and how it ended or "Kind · host"; its
/// controls stay visible, hover reveals remove while it may leave the list,
/// and a press opens it and closes the Library.
#[allow(clippy::too_many_arguments)]
fn download_row(model: &LibraryModel, host: &Rc<Host>, id: u32, filename: &str, subtitle: &str, kind: DownloadKind, armed: bool, png: Option<&crate::state::Png>, commands: &[DownloadCommand], removable: bool) -> El {
    let group = format!("library-row-{id}");
    let hover = paint(model.hover);
    let remove_room = if removable { REMOVE } else { 0.0 };
    let controls_room = controls_width(commands.len());
    let between = if controls_room > 0.0 && removable { CONTROL_GAP } else { 0.0 };
    let mut line = row()
        .fill_width()
        .height(48.0)
        .padding_xy(ALIGN_X, 0.0)
        .gap(10.0)
        .align(Align::Center)
        .radius(model.radius_md)
        .squircle()
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(filename.to_string())
        .child(thumb(model, kind, png, 32.0))
        .child(
            column()
                .grow()
                .gap(2.0)
                .child(text(filename.to_string()).font_size(TEXT).ink(Ink::Primary).truncate())
                .child(text(subtitle.to_string()).font_size(model.url_text).ink(Ink::Faint).truncate()),
        )
        // Room for the controls laid over it.
        .child(el().size(controls_room + between + remove_room, REMOVE));
    line = if armed { line.fill(paint(model.active)) } else { line.hover(move |s| s.fill(hover.clone())) };
    let line = on_down(line, ask(host, LibraryPress::Open(id)));
    // The controls sit over the row, not in it: a named row is read as one
    // control, which would hide them.
    let mut over = stack().fill_width().height(48.0).group(&group).child(line);
    if !commands.is_empty() {
        over = over.child(download_controls(model, host, id, filename, commands).right(ALIGN_X + remove_room + between).top((48.0 - CONTROL) / 2.0));
    }
    if removable {
        let remove = host.clone();
        let control = column()
            .size(REMOVE, REMOVE)
            .radius(model.radius_md)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Remove {filename}"))
            .opacity(0.0)
            .group_hover(&group, |s| s.opacity(1.0))
            // Its press is its own, as GPUI's stops it.
            .press_keeps_focus()
            .on_press_down(move |_| remove.request(RootRequest::Library(LibraryPress::Remove(id))))
            .child(icon(&glyph(Glyph::Close)).size(12.0, 12.0).ink(Ink::Faint).decorative());
        over = over.child(control.right(ALIGN_X).top(14.0));
    }
    over
}

/// An empty section: what was searched, or a fan of plates and what the
/// section is for.
fn empty_state(model: &LibraryModel, empty: &LibraryEmpty) -> El {
    match empty {
        LibraryEmpty::NoMatch(words) => column()
            .fill_width()
            .grow()
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_sides([model.md, 0.0, model.md, 40.0])
            .child(text(words.clone()).font_size(model.row_text).ink(Ink::Faint).truncate()),
        LibraryEmpty::Nothing { kinds, title, body } => {
            const PLATE: f32 = 50.0;
            const PAD: f32 = 3.0;
            let mut fan = stack().size(128.0, 96.0);
            for (kind, (dx, dy)) in kinds.iter().zip([(-26.0, 10.0), (26.0, 10.0), (0.0, 0.0)]) {
                fan = fan.child(
                    column()
                        .offset(36.0 + dx, 14.0 + dy)
                        .padding(PAD)
                        .radius(PLATE * KIND_ROUNDING + PAD)
                        .squircle()
                        .fill(paint(model.kind(*kind).0))
                        .child(kind_plate(model, *kind, PLATE)),
                );
            }
            column()
                .fill_width()
                .grow()
                .align(Align::Center)
                .justify(Justify::Center)
                .gap(6.0)
                .padding_sides([model.md, 0.0, model.md, 40.0])
                .child(fan.decorative())
                .child(el().height(6.0))
                .child(text(*title).font_size(TEXT).weight(600.0).ink(Ink::Primary))
                .child(text(*body).font_size(model.url_text).line_height(16.0 / model.url_text).ink(Ink::Quiet).wrap().text_align(TextAlign::Center).max_width(190.0))
        }
    }
}

/// Library · Media: a two-column grid of thumbnails, newest first.
fn media(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let content_w = l.panel_width - RAIL_W - model.lg;
    let tile = ((content_w - MEDIA_GAP) / 2.0).floor();
    let body = match &l.empty {
        Some(empty) => empty_state(model, empty),
        None => {
            let tiles: Vec<El> = l
                .items
                .iter()
                .filter_map(|item| match item {
                    LibraryItem::Tile { id, filename, kind, armed, icon } => Some(media_tile(model, host, *id, filename, *kind, *armed, icon.as_ref(), tile)),
                    _ => None,
                })
                .collect();
            let mut grid = column().key("library-grid").fill_width().grow().scroll().gap(MEDIA_GAP).padding_sides([0.0, model.md, 0.0, model.md]);
            let mut tiles = tiles.into_iter().peekable();
            while tiles.peek().is_some() {
                grid = grid.child(row().gap(MEDIA_GAP).children(tiles.by_ref().take(2)));
            }
            if let Some(label) = &l.show_more {
                grid = grid.child(show_more(model, host, label));
            }
            grid
        }
    };
    column().fill_width().fill_height().child(search(cx, model, host, None)).child(body)
}

/// One Media tile: a photo fills it; anything else shows its plate over
/// its name. The armed tile wears an accent ring.
#[allow(clippy::too_many_arguments)]
fn media_tile(model: &LibraryModel, host: &Rc<Host>, id: u32, filename: &str, kind: DownloadKind, armed: bool, png: Option<&crate::state::Png>, size: f32) -> El {
    let active = paint(model.active);
    let content = match png.and_then(super::secant_top_bar::icon) {
        Some(bitmap) => image(&bitmap).fill_width().fill_height().fit(Fit::Cover).radius(model.radius_lg).decorative(),
        None => column()
            .fill_width()
            .fill_height()
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(8.0)
            .padding_xy(10.0, 0.0)
            .child(kind_plate(model, kind, size * 0.36))
            .child(text(filename.to_string()).font_size(model.caption).ink(Ink::Quiet).truncate()),
    };
    let mut tile = stack()
        .size(size, size)
        .radius(model.radius_lg)
        .squircle()
        .fill(paint(model.hover))
        .clip()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(active.clone()))
        .role(Role::Button)
        .label(filename.to_string())
        .child(content);
    if armed {
        tile = tile.child(el().fill_width().fill_height().radius(model.radius_lg).border(2.0, paint(model.accent)).decorative());
    }
    on_down(tile, ask(host, LibraryPress::Open(id)))
}

