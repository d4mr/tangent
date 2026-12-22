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

use crate::ui_types::Hsla;
use secant::motion::{Cycle, Spring};
use secant::paint::Gradient;
use secant::prelude::*;
use secant_kit::chrome::{Glaze, Glyph, glaze, glyph, phosphor};

use super::anim::{FADE_MS, eased_out_cubic};
use super::library::{self as lib, ArchiveHeader, ClearArchive, LibraryEmpty, LibraryItem, LibraryPress, LibraryProjection, LiveDownload};
use super::secant_host::{frame_fill, paint};
use super::secant_sidebar::{Host, RootRequest};
use crate::host_event::DownloadCommand;
use crate::state::{DownloadKind, LibrarySection};
use crate::theme::Theme;

/// The search field's key: focus follows it.
pub(crate) const FIELD: &str = "library-search";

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
    /// The frame behind the strip while it slides, as a card over the frame.
    pub card: crate::theme::FramePaint,
    /// The window's height, which the card's gradient spans.
    pub height: f32,
    pub xs: f32,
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
            card: theme.frame_card_paint(),
            height,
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

/// Secant resolves secondary click and Control-click alike. Only a row
/// identity crosses the bridge. The native menu resolves its file again.
pub(super) fn download_context(host: &Rc<Host>, id: u32) -> impl Fn(&mut Act, secant::Pointer) + 'static {
    let host = host.clone();
    move |_, _| host.emit(crate::host_event::HostEvent::DownloadsContextRequested { id })
}

fn ask(host: &Rc<Host>, press: LibraryPress) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(RootRequest::Library(press.clone()))
}

/// The sidebar while the Library exists: the panel, clipped to what the
/// strip has vacated, and the strip slid right over it as an opaque card.
pub(crate) fn slide(cx: &mut Cx, model: &LibraryModel, strip: El, host: &Rc<Host>) -> El {
    let shift = model.lib.shift;
    // Move the whole strip after layout. Changing its layout origin makes
    // favourite tiles and Today rows spring toward each new position.
    let mut card = stack().offset(0.0, 0.0).width(model.strip_width).fill_height().translate(shift, 0.0);
    if shift > 0.0 {
        // The gradient and grain stay locked to the window as the card
        // moves: a full-window fill, held still inside the sliding clip, so
        // the card shows exactly the part of the frame it lies on.
        // Only the width: the sidebar is not built again for the window's
        // other facts.
        let window_width = cx.select::<super::secant_overlay::OverlayPaint, _>(|paint| paint.width).max(model.strip_width);
        card = card.child(stack().inset(0.0).clip().decorative().child(
            el().left(-shift).top(0.0).size(window_width, model.height).fill(frame_fill(&model.card)).grain(model.card.grain),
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
    // The Archive came after the "before" design and has only the one look.
    if super::secant_feedback::is_after() || l.section == LibrarySection::Archive {
        return element_after(cx, model, host);
    }
    let content = match l.section {
        LibrarySection::Downloads => downloads(cx, model, host),
        LibrarySection::Media => media(cx, model, host),
        LibrarySection::Spaces | LibrarySection::Archive => el().grow(),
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
            .pressed(|s| s.fill(Tok::Press))
            .press_scale(0.94)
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
        (LibrarySection::Archive, "Archive", Glyph::File),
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
    let armed = l.items.iter().any(|item| matches!(item, LibraryItem::Row { armed: true, .. } | LibraryItem::Tile { armed: true, .. } | LibraryItem::Archived { armed: true, .. }));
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
            .key(FILTER_BUTTON)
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
            .press_scale(0.97)
            .pressed(|s| s.fill(Tok::Press))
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
            LibraryItem::Tile { .. } | LibraryItem::Archived { .. } => list,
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
        .material(cx, secant_kit::Material::Thick)
        .floating(cx, 3)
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
            .press_scale(0.94)
            .pressed(|s| s.fill(Tok::Press))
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
            .pressed(|s| s.fill(Tok::Press))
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
        .pressed(|s| s.fill(Tok::Press))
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
    // Secondary clicks belong to the whole row, including its overlaid controls.
    over.on_context_menu(download_context(host, id))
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
        LibraryEmpty::Archive { .. } => el(), // Only the current design draws it.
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
    let content = match png.and_then(super::secant_favicons::bitmap) {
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
        .press_scale(0.97)
        .pressed(|s| s.opacity(0.82))
        .child(content);
    if armed {
        tile = tile.child(el().fill_width().fill_height().radius(model.radius_lg).border(2.0, paint(model.accent)).decorative());
    }
    on_down(tile, ask(host, LibraryPress::Open(id))).on_context_menu(download_context(host, id))
}

// ---------------------------------------------------------------------------
// Redesigned `After` Library (top segmented bar, Phosphor file-type icons,
// inline text filter strip, grouped `glaze` day cards, full-width Media grid)
// ---------------------------------------------------------------------------

fn rim(dark: bool, strength: f32) -> Gradient {
    if dark {
        Gradient::vertical()
            .stop(0.0, Paint::white((0.28 * strength).min(0.48)))
            .stop(0.35, Paint::white((0.07 * strength).min(0.16)))
            .stop(1.0, Paint::black((0.30 * strength).min(0.45)))
    } else {
        Gradient::vertical()
            .stop(0.0, Paint::white((0.92 * strength).min(0.98)))
            .stop(0.45, Paint::white((0.40 * strength).min(0.65)))
            .stop(1.0, Paint::black((0.08 * strength).min(0.14)))
    }
}

fn ico(name: &str, fallback: Glyph, size: f32, ink: impl Into<Paint>) -> El {
    match phosphor(name) {
        Some(shape) => icon(&shape).size(size, size).ink(ink).decorative(),
        None => icon(&glyph(fallback)).size(size, size).ink(ink).decorative(),
    }
}

fn kind_phosphor(kind: DownloadKind) -> &'static str {
    match kind {
        DownloadKind::Image => "image",
        DownloadKind::Video => "film-strip",
        DownloadKind::Audio => "music-notes",
        DownloadKind::Pdf => "file-pdf",
        DownloadKind::Document => "file-text",
        DownloadKind::Archive => "file-zip",
        DownloadKind::App => "package",
        DownloadKind::Other => "file",
    }
}

fn kind_badge(kind: DownloadKind, size: f32, dark: bool) -> El {
    let icon_name = kind_phosphor(kind);
    let bg = if dark { Paint::white(0.065) } else { Paint::black(0.045) };
    column()
        .size(size, size)
        .radius((size * 0.27).max(6.0))
        .squircle()
        .fill(bg)
        .hairline(rim(dark, 0.72))
        .border_place(secant::paint::BorderPlace::Inside)
        .align(Align::Center)
        .justify(Justify::Center)
        .child(ico(icon_name, Glyph::File, size * 0.54, Ink::Quiet))
}

fn empty_state(cx: &mut Cx, model: &LibraryModel, empty: &LibraryEmpty, g: Glaze, dark: bool) -> El {
    match empty {
        LibraryEmpty::NoMatch(words) => column()
            .fill_width()
            .grow()
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_sides([model.md, 0.0, model.md, 40.0])
            .child(text(words.clone()).font_size(model.row_text).ink(Ink::Faint).truncate()),
        LibraryEmpty::Nothing { .. } | LibraryEmpty::Archive { .. } => {
            let (glyphs, title, body) = match empty {
                LibraryEmpty::Nothing { kinds, title, body } => (kinds.map(kind_phosphor), title, body),
                LibraryEmpty::Archive { title, body } => (["browser", "browser", "archive"], title, body),
                LibraryEmpty::NoMatch(_) => unreachable!(),
            };
            const PLATE: f32 = 50.0;
            let hue = cx.theme().seed().h_deg;
            const FAN: &str = "library-file-fan";
            let hover = cx.state(FAN, || false);
            let spread = hover.get(cx) && !cx.reduced_motion();
            let mut fan = stack().key(FAN).size(132.0, 96.0)
                .on_hover(move |act, inside| hover.set(act, inside));
            let slots = [(-26.0, 12.0, -7.0, false), (26.0, 12.0, 7.0, false), (0.0, 2.0, 0.0, true)];
            for (name, (dx, dy, angle, front)) in glyphs.into_iter().zip(slots) {
                let bg = match (dark, front) {
                    (true, true) => Paint::Raw(Oklch::new(0.22, 0.008, hue), 0.96),
                    (true, false) => Paint::Raw(Oklch::new(0.17, 0.006, hue), 0.92),
                    (false, true) => Paint::Raw(Oklch::new(0.97, 0.004, hue), 0.98),
                    (false, false) => Paint::Raw(Oklch::new(0.92, 0.005, hue), 0.94),
                };
                let mut plate = column()
                    .offset(41.0 + dx, 14.0 + dy)
                    .size(PLATE, PLATE)
                    .radius(PLATE * 0.27)
                    .squircle()
                    .fill(bg)
                    .hairline(rim(dark, if front { 0.95 } else { 0.55 }))
                    .border_place(secant::paint::BorderPlace::Inside)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .child(ico(
                        name,
                        Glyph::File,
                        PLATE * 0.48,
                        if front { Ink::Quiet } else { Ink::Faint },
                    ));
                if front {
                    plate = plate.shadow(Shadow::drop(4.0, 12.0).paint(g.contact));
                }
                // Keep the hit region fixed and spring toward both poses.
                plate = plate.rotate(angle).animate_look(secant::motion::SNAPPY);
                if spread {
                    plate = if front {
                        plate.translate(0.0, -6.0)
                    } else {
                        plate.translate(angle, -1.0).rotate(angle * 2.0)
                    };
                }
                fan = fan.child(plate);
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
                .child(
                    text(*body)
                        .font_size(model.url_text)
                        .line_height(16.0 / model.url_text)
                        .ink(Ink::Quiet)
                        .wrap()
                        .text_align(TextAlign::Center)
                        .max_width(196.0),
                )
        }
    }
}

pub(super) fn thumb(kind: DownloadKind, png: Option<&crate::state::Png>, size: f32, dark: bool) -> El {
    match png.and_then(super::secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap).size(size, size).fit(Fit::Contain).decorative(),
        None => kind_badge(kind, size, dark),
    }
}

fn after_glass_circle(g: Glaze, dark: bool, size: f32, symbol: El, label: String) -> El {
    let hv = g.tile_hover;
    column()
        .size(size, size)
        .radius(size * 0.5)
        .fill(g.tile)
        .hairline(rim(dark, 0.90))
        .shadow(Shadow::drop(1.0, 3.0).paint(g.contact))
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(label)
        .press_scale(0.94)
        .pressed(move |s| s.fill(g.tile_press))
        .hover(move |s| s.fill(hv.clone()))
        .child(symbol)
}

/// Only selection owns a plate. The label stays out of flex measurement so
/// changing its weight cannot resize a segment or move the pointer target.
fn library_choice(cx: &mut Cx, label: &'static str, size: f32, plate: Option<El>) -> El {
    let selected = plate.is_some();
    let hover = cx.state(&format!("library-hover-{label}"), || (0.0, 0.0, 0.0));
    let (start, from, target) = hover.get(cx);
    let amount = if from == target || cx.reduced_motion() || cx.instant() {
        target
    } else {
        let t = (cx.now() - start) as f32 * 1000.0 / FADE_MS;
        cx.animate_while(t < 1.0);
        from + (target - from) * eased_out_cubic(t)
    };
    let weight = if selected { 600.0 + 50.0 * amount } else { 500.0 + 85.0 * amount };
    stack()
        .cursor(Cursor::Pointer)
        .label(label)
        .selected(selected)
        .on_hover(move |act, inside| hover.set(act, (act.now(), amount, if inside { 1.0 } else { 0.0 })))
        .children(plate)
        .child(
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(text(label).font_size(size).weight(weight.round()).ink(if selected { Ink::Primary } else { Ink::Quiet }).decorative()),
        )
}

pub(crate) fn element(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let dark = cx.theme().dark;
    let g = glaze(cx);

    let back_btn = on_down(
        glass_circle(
            g, dark, 28.0,
            icon(&glyph(Glyph::Back)).size(16.0, 16.0).ink(Ink::Quiet).decorative(),
            lib::LIBRARY_BACK_LABEL.to_string(),
        )
        .focusable()
        .press_keeps_focus(),
        ask(host, LibraryPress::Close),
    );

    let sections = [
        (LibrarySection::Downloads, "Downloads"),
        (LibrarySection::Media, "Media"),
        (LibrarySection::Spaces, "Spaces"),
        (LibrarySection::Archive, "Archive"),
    ];
    let mut seg = row()
        .grow()
        .height(30.0)
        .padding(3.0)
        .gap(2.0)
        .radius(15.0)
        .fill(g.track)
        .role(Role::TabList)
        .label(lib::LIBRARY_SECTIONS_LABEL);

    for (section, label) in sections {
        let selected = section == l.section;
        let plate = selected.then(|| {
            el()
                .key("library-seg-active")
                .shared("library-seg-pill")
                .inset(0.0)
                .radius(12.0)
                .fill(g.row_selected)
                .hairline(rim(dark, 1.0))
                .shadow(Shadow::drop(1.0, 3.0).paint(g.contact))
                .animate(Spring::new(0.22, 0.04))
                .decorative()
        });
        // Four words of different lengths share the narrowest panel.
        let tab = library_choice(cx, label, 12.0, plate)
            .grow_by(label.len() as f32 + 4.0)
            .fill_height()
            .radius(12.0)
            .role(Role::Tab)
            .focusable()
            .press_keeps_focus();
        seg = seg.child(on_down(tab, ask(host, LibraryPress::Section(section))));
    }

    let header = row()
        .fill_width()
        .gap(8.0)
        .align(Align::Center)
        .child(back_btn)
        .child(seg);

    let body = match l.section {
        LibrarySection::Downloads => downloads(cx, model, host, g, dark),
        LibrarySection::Media => media(cx, model, host, g, dark),
        LibrarySection::Archive => after_archive(cx, model, host, g, dark),
        LibrarySection::Spaces => el().grow(),
    };

    column()
        .key("library")
        .role(Role::Group)
        .label(lib::LIBRARY_LABEL)
        .width(l.panel_width)
        .fill_height()
        .padding_sides([14.0, lib::TRAFFIC_LIGHTS_CLEAR + 2.0, 14.0, 12.0])
        .gap(10.0)
        .on_press_through(|_| {})
        .child(header)
        .child(body)
}

fn search(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, g: Glaze) -> El {
    let l = &model.lib;
    let query = cx.state(&format!("library-query-{}", l.search_fresh), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let key = |chord: &'static str, platform: bool| {
        let host = host.clone();
        let name = chord.rsplit('-').next().unwrap_or(chord).to_string();
        move |_: &mut Act| host.request(RootRequest::Library(LibraryPress::Key(name.clone(), platform)))
    };
    let armed = l.items.iter().any(|item| matches!(item, LibraryItem::Row { armed: true, .. } | LibraryItem::Tile { armed: true, .. } | LibraryItem::Archived { armed: true, .. }));
    let mut words = field(query)
        .key(FIELD)
        .grow()
        .font_size(12.5)
        .focus_ring(false)
        .placeholder(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .label(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| edit.request(RootRequest::Library(LibraryPress::Search(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::Library(LibraryPress::OpenArmed)))
        .shortcut_through("down", key("down", false))
        .shortcut_through("up", key("up", false));
    if l.section == LibrarySection::Media && l.input.is_empty() {
        words = words.shortcut_through("left", key("left", false)).shortcut_through("right", key("right", false));
    }
    if armed {
        words = words.shortcut("cmd-backspace", key("backspace", true));
    }
    let mut pill = row()
        .fill_width()
        .height(34.0)
        .padding_xy(11.0, 0.0)
        .gap(8.0)
        .radius(10.5)
        .squircle()
        .fill(g.well)
        .hairline(g.rule)
        .clip()
        .align(Align::Center)
        .child(icon(&glyph(Glyph::Search)).size(13.5, 13.5).ink(Ink::Faint).decorative())
        .child(words);
    if !l.input.is_empty() {
        let clear = host.clone();
        pill = pill.child(
            column()
                .size(18.0, 18.0)
                .radius(9.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(lib::LIBRARY_CLEAR_LABEL)
                .press_keeps_focus()
                .on_press_down(move |act| {
                    query.set(act, String::new());
                    clear.request(RootRequest::Library(LibraryPress::Search(String::new())));
                })
                .child(icon(&glyph(Glyph::Close)).size(11.5, 11.5).ink(Ink::Faint).decorative()),
        );
    }
    pill
}

fn downloads(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, g: Glaze, dark: bool) -> El {
    let l = &model.lib;
    let search_el = search(cx, model, host, g);

    // Inline calm text filter strip with explicit chip widths & sliding active pill.
    let chips_el = l.filter.as_ref().map(|kinds| {
        let mut strip = row().fill_width().gap(4.0).scroll();
        for pick in kinds {
            let active = *pick == l.kind;
            let label = pick.map_or("All", DownloadKind::plural);
            let chip_w = (label.chars().count() as f32 * 6.8 + 20.0).clamp(38.0, 120.0);
            let plate = active.then(|| {
                el()
                    .key("library-filter-active")
                    .shared("library-filter-pill")
                    .inset(0.0)
                    .radius(12.5)
                    .fill(g.row_selected)
                    .hairline(rim(dark, 0.95))
                    .shadow(Shadow::drop(1.0, 3.0).paint(g.contact))
                    .animate(Spring::new(0.20, 0.04))
                    .decorative()
            });
            let chip = library_choice(cx, label, 11.5, plate)
                .size(chip_w, 25.0)
                .radius(12.5)
                .role(Role::Button)
                .press_keeps_focus()
                .on_press_down({
                    let host = host.clone();
                    let pick = *pick;
                    move |_| host.request(RootRequest::Library(LibraryPress::Filter(pick)))
                });
            strip = strip.child(chip);
        }
        strip
    });

    let body = match &l.empty {
        Some(empty) => empty_state(cx, model, empty, g, dark),
        None => {
            let mut list = column().key("library-list").fill_width().grow().scroll().gap(10.0).padding_sides([0.0, 2.0, 0.0, 10.0]);

            // Live / In-Progress downloads in elevated `glaze` cards with glint progress bar.
            if !l.live.is_empty() {
                let mut live_sec = column()
                    .fill_width()
                    .gap(6.0)
                    .child(text("In Progress").font_size(11.0).weight(600.0).ink(Ink::Quiet).padding_sides([4.0, 0.0, 0.0, 0.0]));
                for dl in &l.live {
                    live_sec = live_sec.child(live_card(cx, model, host, dl, g, dark));
                }
                list = list.child(live_sec);
            }

            // Group completed items by their day header into translucent `glaze` cards.
            let mut current_header: Option<String> = None;
            let mut current_rows: Vec<El> = Vec::new();
            let flush_group = |list: El, hdr: Option<String>, rows: Vec<El>| -> El {
                if rows.is_empty() {
                    return list;
                }
                let mut card = after_card(g, dark);
                for (ri, r) in rows.into_iter().enumerate() {
                    if ri > 0 {
                        card = card.child(after_card_rule(g));
                    }
                    card = card.child(r);
                }
                list.child(after_day(hdr.as_deref(), card))
            };

            for item in &l.items {
                match item {
                    LibraryItem::Header(label, _) => {
                        let rows = std::mem::take(&mut current_rows);
                        list = flush_group(list, current_header.take(), rows);
                        current_header = Some(label.clone());
                    }
                    LibraryItem::Row { id, filename, subtitle, kind, armed, icon, commands, removable } => {
                        current_rows.push(after_download_row(model, host, g, dark, *id, filename, subtitle, *kind, *armed, icon.as_ref(), commands, *removable));
                    }
                    LibraryItem::Tile { .. } | LibraryItem::Archived { .. } => {}
                }
            }
            let rows = std::mem::take(&mut current_rows);
            list = flush_group(list, current_header.take(), rows);

            if let Some(label) = &l.show_more {
                list = list.child(show_more(model, host, label));
            }
            list
        }
    };

    column()
        .fill_width()
        .grow()
        .gap(9.0)
        .child(search_el)
        .children(chips_el)
        .child(body)
}

/// The card a day's rows sit in, the line between two rows, and the day
/// above its card.
fn after_card(g: Glaze, dark: bool) -> El {
    column()
        .fill_width()
        .radius(13.0)
        .squircle()
        .fill(if dark { g.tile } else { g.tile_selected })
        .hairline(after_rim(dark, 0.85))
        .shadow(Shadow::drop(1.5, 6.0).paint(g.contact))
        .clip()
}

fn after_card_rule(g: Glaze) -> El {
    row()
        .fill_width()
        .height(1.0)
        .padding_sides([52.0, 0.0, 10.0, 0.0])
        .child(el().grow().height(1.0).fill(g.rule))
        .decorative()
}

fn after_day(label: Option<&str>, card: El) -> El {
    let mut day = column().fill_width().gap(5.0);
    if let Some(label) = label {
        day = day.child(text(label.to_string()).font_size(11.0).weight(600.0).ink(Ink::Quiet).padding_sides([4.0, 0.0, 0.0, 0.0]));
    }
    day.child(card)
}

fn live_card(cx: &Cx, model: &LibraryModel, host: &Rc<Host>, dl: &LiveDownload, g: Glaze, dark: bool) -> El {
    let frac = dl.fraction.unwrap_or(0.24).clamp(0.05, 1.0);
    let accent = if dl.paused { paint(model.muted) } else { Paint::Ink(Ink::Accent) };
    let mut fill_bar = el().grow_by(frac).fill_height().radius(2.25).fill(accent);
    if !dl.paused && !cx.reduced_motion() {
        fill_bar = fill_bar.cycle(Cycle::Glint { period: 1.6, spans: 5.0 });
    }
    let track = row()
        .fill_width()
        .height(4.5)
        .radius(2.25)
        .fill(g.well)
        .clip()
        .child(fill_bar)
        .child(el().grow_by((1.0 - frac).max(0.001)))
        .decorative();

    let mut ctrls = row().gap(5.0).align(Align::Center);
    for command in &dl.commands {
        let command = *command;
        let (name, fb) = match command {
            DownloadCommand::Pause => ("pause", Glyph::More),
            DownloadCommand::Resume => ("play", Glyph::More),
            DownloadCommand::Retry => ("arrow-clockwise", Glyph::Reload),
            DownloadCommand::Cancel => ("x", Glyph::Close),
        };
        let symbol = if command == DownloadCommand::Cancel {
            icon(&glyph(Glyph::Close)).size(18.0, 18.0).ink(Ink::Quiet).decorative()
        } else {
            ico(name, fb, 12.0, Ink::Quiet)
        };
        let btn = after_glass_circle(g, dark, 24.0, symbol, format!("{} {}", lib::download_verb(command), dl.filename))
            .focusable()
            .press_keeps_focus()
            .on_press_down(ask(host, LibraryPress::Command(dl.id, command)));
        ctrls = ctrls.child(btn);
    }

    column()
        .fill_width()
        .padding(11.0)
        .gap(8.0)
        .radius(13.0)
        .squircle()
        .fill(if dark { g.tile } else { g.tile_selected })
        .hairline(rim(dark, 0.95))
        .shadow(Shadow::drop(2.0, 8.0).paint(g.contact))
        .child(
            row()
                .fill_width()
                .gap(10.0)
                .align(Align::Center)
                .child(thumb(dl.kind, dl.icon.as_ref(), 34.0, dark))
                .child(
                    column()
                        .grow()
                        .gap(2.0)
                        .child(text(dl.filename.clone()).font_size(12.5).weight(600.0).ink(Ink::Primary).truncate())
                        .child(text(dl.status.clone()).font_size(11.0).ink(Ink::Quiet).truncate()),
                )
                .child(ctrls),
        )
        .child(track)
}

#[allow(clippy::too_many_arguments)]
fn download_row(
    model: &LibraryModel,
    host: &Rc<Host>,
    g: Glaze,
    dark: bool,
    id: u32,
    filename: &str,
    subtitle: &str,
    kind: DownloadKind,
    armed: bool,
    png: Option<&crate::state::Png>,
    commands: &[DownloadCommand],
    removable: bool,
) -> El {
    let group = format!("library-row-{id}");
    let hv = g.row_hover;
    let controls_room = if commands.is_empty() { 0.0 } else { commands.len() as f32 * 24.0 + (commands.len() - 1) as f32 * 4.0 };
    let remove_room = if removable { 50.0 } else { 0.0 };
    let between = if controls_room > 0.0 && removable { 4.0 } else { 0.0 };

    let mut line = row()
        .fill_width()
        .height(50.0)
        .padding_xy(10.0, 0.0)
        .gap(10.0)
        .align(Align::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(filename.to_string())
        .pressed(|s| s.fill(Tok::Press))
        .child(thumb(kind, png, 32.0, dark))
        .child(
            column()
                .grow()
                .gap(1.5)
                .child(text(filename.to_string()).font_size(12.5).weight(500.0).ink(Ink::Primary).truncate())
                .child(text(subtitle.to_string()).font_size(11.0).ink(Ink::Faint).truncate()),
        )
        .child(el().size(controls_room + between + remove_room, 24.0));

    line = if armed {
        line.fill(g.row_selected)
    } else {
        line.hover(move |s| s.fill(hv.clone()))
    };
    let line = on_down(line, ask(host, LibraryPress::Open(id)));

    let mut over = stack().fill_width().height(50.0).group(&group).child(line);
    if !commands.is_empty() {
        over = over.child(download_controls(model, host, id, filename, commands).right(10.0 + remove_room + between).top((50.0 - CONTROL) / 2.0));
    }
    if removable {
        // Keep a visible route to the same native menu as secondary click.
        let menu = host.clone();
        let more = row()
            .size(22.0, 22.0)
            .radius(11.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Actions for {filename}"))
            .hover(move |s| s.fill(g.tile_hover))
            .pressed(|s| s.fill(Tok::Press))
            .child(icon(&glyph(Glyph::More)).size(16.0, 16.0).ink(Ink::Quiet).decorative())
            .opacity(0.0)
            .group_hover(&group, |s| s.opacity(1.0))
            .press_keeps_focus()
            .on_press(move |_| menu.emit(crate::host_event::HostEvent::DownloadsContextRequested { id }));
        over = over.child(more.right(36.0).top(14.0));
        let remove = host.clone();
        let control = row()
            .size(22.0, 22.0)
            .radius(11.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Remove {filename}"))
            .hover(move |s| s.fill(g.tile_hover))
            .pressed(|s| s.fill(Tok::Press))
            .child(icon(&glyph(Glyph::Close)).size(18.0, 18.0).ink(Ink::Quiet).decorative())
            .opacity(0.0)
            .group_hover(&group, |s| s.opacity(1.0))
            .press_keeps_focus()
            .on_press_down(move |_| remove.request(RootRequest::Library(LibraryPress::Remove(id))));
        over = over.child(control.right(10.0).top(14.0));
    }
    // Secondary clicks belong to the whole row, including its overlaid controls.
    over.on_context_menu(download_context(host, id))
}

/// The Archive: the search, how many tabs there are with Clear All, and the
/// tabs by the day they were archived.
fn after_archive(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, g: Glaze, dark: bool) -> El {
    let l = &model.lib;
    let search_el = search(cx, model, host, g);
    let clear = l.clear.as_ref().map(|header| archive_header(host, header, g));
    let body = match &l.empty {
        Some(empty) => empty_state(cx, model, empty, g, dark),
        None => {
            let mut list = column().key("library-list").fill_width().grow().scroll().gap(10.0).padding_sides([0.0, 2.0, 0.0, 10.0]);
            let mut items = l.items.iter().peekable();
            while let Some(item) = items.next() {
                let LibraryItem::Header(label, _) = item else { continue };
                let mut card = after_card(g, dark);
                let mut first = true;
                while let Some(LibraryItem::Archived { id, title, subtitle, armed, icon }) =
                    items.next_if(|item| matches!(item, LibraryItem::Archived { .. }))
                {
                    if !std::mem::take(&mut first) {
                        card = card.child(after_card_rule(g));
                    }
                    card = card.child(archived_row(host, g, id, title, subtitle, *armed, icon.as_ref()));
                }
                list = list.child(after_day(Some(label), card));
            }
            if let Some(label) = &l.show_more {
                list = list.child(show_more(model, host, label));
            }
            list
        }
    };
    column().fill_width().grow().gap(9.0).child(search_el).children(clear).child(body)
}

fn archive_header(host: &Rc<Host>, header: &ArchiveHeader, g: Glaze) -> El {
    const CLEAR: &str = "library-archive-clear";
    let button = |label: &'static str, name: &'static str, ink: Ink, step: ClearArchive| {
        on_down(
            row()
                .height(24.0)
                .min_width(72.0)
                .padding_xy(9.0, 0.0)
                .radius(12.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(name)
                .focusable()
                .press_keeps_focus()
                .fill(g.tile)
                .hover(move |s| s.fill(g.tile_hover))
                .pressed(move |s| s.fill(g.tile_press))
                .child(text(label).font_size(11.5).weight(500.0).ink(ink).decorative()),
            ask(host, LibraryPress::ClearArchive(step)),
        )
    };
    let line = |words: &str, ink: Ink| text(words.to_string()).font_size(11.5).ink(ink).truncate();
    let bar = row().fill_width().height(24.0).gap(6.0).align(Align::Center).padding_sides([4.0, 0.0, 0.0, 0.0]);
    match header {
        ArchiveHeader::Count(words) => bar
            .child(row().grow().child(line(words, Ink::Quiet)))
            .child(button("Clear All", "Clear All", Ink::Quiet, ClearArchive::Ask).key(CLEAR)),
        ArchiveHeader::Confirm(words) => bar
            .child(row().grow().child(line(words, Ink::Primary).weight(500.0)))
            .child(button("Remove", "Remove all archived tabs", Ink::Primary, ClearArchive::Yes))
            // Where Clear All was, and with the focus it had: neither a
            // double-click nor a second Return on that removes anything.
            .child(button("Cancel", "Cancel", Ink::Quiet, ClearArchive::No).key(CLEAR)),
    }
}

/// One archived tab. A press brings it back and closes the Library.
fn archived_row(host: &Rc<Host>, g: Glaze, id: &str, title: &str, subtitle: &str, armed: bool, png: Option<&crate::state::Png>) -> El {
    let group = format!("library-archived-{id}");
    let hv = g.row_hover;
    let icon_el = match png.and_then(super::secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap).size(20.0, 20.0).fit(Fit::Contain).radius(4.0).decorative(),
        None => icon(&glyph(Glyph::Globe)).size(18.0, 18.0).ink(Ink::Quiet).decorative(),
    };
    let mut line = row()
        .fill_width()
        .height(50.0)
        .padding_xy(10.0, 0.0)
        .gap(10.0)
        .align(Align::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(title.to_string())
        .focusable()
        .press_keeps_focus()
        .pressed(|s| s.fill(Tok::Press))
        .child(column().size(32.0, 32.0).align(Align::Center).justify(Justify::Center).child(icon_el))
        .child(
            column()
                .grow()
                .gap(1.5)
                .child(text(title.to_string()).font_size(12.5).weight(500.0).ink(Ink::Primary).truncate())
                .child(text(subtitle.to_string()).font_size(11.0).ink(Ink::Faint).truncate()),
        )
        .child(el().size(24.0, 24.0));
    line = if armed { line.fill(g.row_selected) } else { line.hover(move |s| s.fill(hv.clone())) };
    let line = on_down(line, ask(host, LibraryPress::OpenArchived(id.to_string())));
    let remove = row()
        .size(22.0, 22.0)
        .radius(11.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(format!("Remove {title}"))
        .pressed(|s| s.fill(Tok::Press))
        .child(icon(&glyph(Glyph::Close)).size(18.0, 18.0).ink(Ink::Quiet).decorative())
        .opacity(if armed { 1.0 } else { 0.0 })
        .group_hover(&group, move |s| s.opacity(1.0).fill(g.tile_hover))
        .focused(|s| s.opacity(1.0))
        .focusable()
        .press_keeps_focus();
    let remove = on_down(remove, ask(host, LibraryPress::RemoveArchived(id.to_string())));
    stack().key(group.clone()).fill_width().height(50.0).group(&group).child(line).child(remove.right(10.0).top(14.0))
}

fn media(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, g: Glaze, dark: bool) -> El {
    let l = &model.lib;
    let search_el = search(cx, model, host, g);
    let content_w = (l.panel_width - 28.0).max(160.0);
    let tile_w = ((content_w - MEDIA_GAP) / 2.0).floor();

    let body = match &l.empty {
        Some(empty) => empty_state(cx, model, empty, g, dark),
        None => {
            let tiles: Vec<El> = l
                .items
                .iter()
                .filter_map(|item| match item {
                    LibraryItem::Tile { id, filename, kind, armed, icon } => {
                        Some(after_media_tile(model, host, g, dark, *id, filename, *kind, *armed, icon.as_ref(), tile_w))
                    }
                    _ => None,
                })
                .collect();
            let mut grid = column().key("library-grid").fill_width().grow().scroll().gap(MEDIA_GAP).padding_sides([0.0, 2.0, 0.0, 10.0]);
            let mut iter = tiles.into_iter().peekable();
            while iter.peek().is_some() {
                grid = grid.child(row().gap(MEDIA_GAP).children(iter.by_ref().take(2)));
            }
            if let Some(label) = &l.show_more {
                grid = grid.child(show_more(model, host, label));
            }
            grid
        }
    };

    column()
        .fill_width()
        .grow()
        .gap(10.0)
        .child(search_el)
        .child(body)
}

#[allow(clippy::too_many_arguments)]
fn media_tile(
    model: &LibraryModel,
    host: &Rc<Host>,
    g: Glaze,
    dark: bool,
    id: u32,
    filename: &str,
    kind: DownloadKind,
    armed: bool,
    png: Option<&crate::state::Png>,
    width: f32,
) -> El {
    let thumb_h = (width * 0.72).clamp(76.0, 128.0);
    let thumb_content = match png.and_then(super::secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap).fill_width().fill_height().fit(Fit::Cover).decorative(),
        None => column()
            .fill_width()
            .fill_height()
            .align(Align::Center)
            .justify(Justify::Center)
            .child(kind_badge(kind, 38.0, dark)),
    };

    let hv = g.tile_hover;
    let mut card = column()
        .width(width)
        .padding(6.0)
        .gap(6.0)
        .radius(13.0)
        .squircle()
        .fill(if dark { g.tile } else { g.tile_selected })
        .hairline(rim(dark, 0.90))
        .shadow(Shadow::drop(1.5, 6.0).paint(g.contact))
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(hv.clone()))
        .role(Role::Button)
        .label(filename.to_string())
        .press_scale(0.97)
        .pressed(move |s| s.fill(g.tile_press))
        .child(
            stack()
                .fill_width()
                .height(thumb_h)
                .radius(8.5)
                .squircle()
                .fill(g.well)
                .clip()
                .child(thumb_content),
        )
        .child(
            text(filename.to_string())
                .font_size(11.5)
                .weight(500.0)
                .ink(Ink::Primary)
                .truncate()
                .padding_xy(3.0, 0.0),
        );

    if armed {
        card = card.border(2.0, paint(model.accent));
    }
    on_down(card, ask(host, LibraryPress::Open(id))).on_context_menu(download_context(host, id))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{BrowserFrame, HostBridge, test_frame};
    use crate::state::{DownloadRow, DownloadState};
    use secant::{Button, Input, Modifiers, scene::Prim};
    use secant_kit::chrome::PALETTES;

    #[test]
    fn closing_library_moves_favorites_saved_and_today_as_one_strip() {
        use crate::frame::behaviour_gate::sidebar_seed;
        use crate::frame::secant_overlay::{OverlayPaint, OverlayRoot};
        use crate::frame::anim::PANEL_ENTER_MS;

        let (mut frame, state) = test_frame::mount(sidebar_seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        root.ui().set_reduced_motion(false);
        let draw = |root: &mut OverlayRoot, frame: &BrowserFrame, now| {
            let paint = OverlayPaint::capture(&state.borrow(), &Theme::default_dark(), &frame.root_facts());
            let shift = paint.library.as_ref().map_or(0.0, |model| model.lib.shift);
            let size = (paint.width, paint.height);
            root.layout(paint, size.0, size.1, now);
            shift
        };
        // Docs, Notes and Alpha in the sidebar fixture.
        let [favorite, saved] = [0, 2].map(|i| format!("saved-{}", state.borrow().saved_tabs[i].key().uuid()));
        let today = format!("tab-{}", state.borrow().tabs[0].key.uuid());
        let keys = [favorite.as_str(), saved.as_str(), today.as_str(), "new-tab"];
        draw(&mut root, &frame, 0.0);
        let rest = keys.map(|key| root.ui().rect_of_key(key).unwrap()[0]);
        frame.open_library(LibrarySection::Downloads);
        state.borrow_mut().library.as_mut().unwrap().sample_at(1.0);
        frame.drain_library_slide();
        draw(&mut root, &frame, 1.0);
        frame.sidebar.close_downloads_panel();
        // Inspect the painted positions before the rows' own springs can settle.
        for t in [0.0, 0.2, 0.5, 0.9, 1.0] {
            state.borrow_mut().library.as_mut().unwrap().sample_at(t);
            frame.drain_library_slide();
            let shift = draw(&mut root, &frame, 2.0 + f64::from(t * PANEL_ENTER_MS) / 1000.0);
            if t < 1.0 {
                assert!(shift > 0.0);
                assert_eq!(root.ui().rect_of_key("library").unwrap()[0], 0.0);
            } else {
                assert!(root.ui().rect_of_key("library").is_none());
            }
            for (key, x) in keys.into_iter().zip(rest) {
                let drawn = root.ui().rect_of_key(key).unwrap()[0];
                assert!((drawn - x - shift).abs() < 0.01, "{key} at {t}: got {drawn}, expected {}", x + shift);
            }
        }
    }

    /// The press that opens the Library is made with the pointer on the
    /// button, which then goes away under it.
    #[test]
    fn the_downloads_button_is_at_rest_when_the_library_closes() {
        use crate::frame::behaviour_gate::sidebar_seed;
        use crate::frame::{drag_regions::probe_keys, secant_overlay::{OverlayPaint, OverlayRoot}};

        let (mut frame, state) = test_frame::mount(sidebar_seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        root.ui().set_reduced_motion(false);
        let mut now = 0.0;
        let mut settle = |root: &mut OverlayRoot, frame: &BrowserFrame| {
            for _ in 0..90 {
                now += 1.0 / 60.0;
                let paint = OverlayPaint::capture(&state.borrow(), &Theme::default_dark(), &frame.root_facts());
                let size = (paint.width, paint.height);
                root.layout(paint, size.0, size.1, now);
            }
        };
        // The bloom's opacity: 0 at rest, 1 (not listed) under the pointer.
        let glow = |root: &mut OverlayRoot| {
            let tree = root.ui().tree_json();
            let glow = tree["nodes"].as_array().unwrap().iter().find(|n| n["path"].as_str().unwrap().ends_with("/tray-glow")).unwrap();
            glow["opacity"].as_f64().unwrap_or(1.0)
        };
        settle(&mut root, &frame);
        assert!(glow(&mut root) < 0.01);
        let [x, y, w, h] = root.ui().rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads").unwrap();
        root.ui().input(Input::PointerMove { x: x + w / 2.0, y: y + h / 2.0 });
        settle(&mut root, &frame);
        assert!(glow(&mut root) > 0.95);
        frame.open_library(LibrarySection::Downloads);
        state.borrow_mut().library.as_mut().unwrap().sample_at(1.0);
        frame.drain_library_slide();
        settle(&mut root, &frame);
        root.ui().input(Input::PointerMove { x: 300.0, y: 300.0 });
        settle(&mut root, &frame);
        frame.sidebar.close_downloads_panel();
        state.borrow_mut().library.as_mut().unwrap().sample_at(1.0);
        frame.drain_library_slide();
        settle(&mut root, &frame);
        assert!(root.ui().rect_of_key("library").is_none());
        assert!(glow(&mut root) < 0.01, "the button still looks hovered: {}", glow(&mut root));
    }

    fn downloads() -> (Ui, Rc<Host>) {
        let (mut frame, state) = test_frame::mount(|state| {
            state.sidebar_width = 382.0.into();
            for id in [7, 14] {
                state.downloads_list.push(DownloadRow {
                    id, filename: if id == 7 { "Tangent-Nightly-202612191424 (2).dmg".into() } else { format!("report-{id}.pdf") },
                    kind: if id == 7 { "DMG" } else { "pdf" }.into(), host: "example.com".into(),
                    time_unix_sec: 0, icon_png: None, received_bytes: 4096, total_bytes: Some(4096),
                    state: DownloadState::Complete, actions: Default::default(),
                });
            }
        });
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(frame.sidebar.library_projection().unwrap(), &Theme::default_dark(), 382., 382., 300.);
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let panel = host.clone();
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            let lightness = if cx.theme().dark { 0.13 } else { 0.94 };
            element(cx, &model, &panel).fill(Paint::Raw(Oklch::new(lightness, 0.035, 290.), 1.0))
        });
        ui.set_pixel_scale(2.);
        ui.frame_at(382., 300., 0.);
        test_frame::take_events();
        (ui, host)
    }

    #[test]
    fn disk_image_menu_is_reachable_from_the_row_and_its_actions_button() {
        let (mut ui, host) = downloads();
        let name = "Tangent-Nightly-202612191424 (2).dmg";
        let (x, y) = ui.find_label(name).unwrap();
        ui.input(Input::PointerMove { x, y });
        ui.frame(382., 300., 0.016);
        for button in [Button::Secondary, Button::Primary] {
            let (x, y) = if button == Button::Primary {
                ui.find_label(&format!("Actions for {name}")).unwrap()
            } else {
                (x, y)
            };
            ui.input(Input::PointerMove { x, y });
            for down in [true, false] {
                ui.input(Input::PointerButton { x, y, button, down, clicks: 1, modifiers: Modifiers::NONE });
            }
            ui.frame(382., 300., 0.016);
            assert_eq!(test_frame::take_events(), [r#"{"type":"downloads_context_requested","id":7}"#]);
            assert!(host.take_requests().is_empty());
        }
    }

    #[test]
    fn library_row_context_gestures_target_only_the_clicked_download() {
        let (mut ui, host) = downloads();
        for label in ["report-14.pdf", "Remove report-14.pdf"] {
            let (x, y) = ui.find_label(label).unwrap();
            ui.input(Input::PointerMove { x, y });
            ui.frame(382., 300., 0.016);
            for (button, modifiers) in [(Button::Secondary, Modifiers::NONE), (Button::Primary, Modifiers::CTRL)] {
                for down in [true, false] {
                    ui.input(Input::PointerButton { x, y, button, down, clicks: 1, modifiers });
                }
                ui.frame(382., 300., 0.016);
                assert_eq!(test_frame::take_events(), [r#"{"type":"downloads_context_requested","id":14}"#], "{label}");
                assert!(host.take_requests().is_empty());
            }
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.frame(382., 300., 0.016);
            let expected = if label.starts_with("Remove") { LibraryPress::Remove(14) } else { LibraryPress::Open(14) };
            assert!(matches!(&host.take_requests()[..], [RootRequest::Library(press)] if *press == expected));
        }
    }

    #[test]
    fn library_file_fan_spreads_and_returns_without_moving_the_text() {
        let (mut frame, state) = test_frame::mount(|_| {});
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(frame.sidebar.library_projection().unwrap(), &Theme::default_dark(), 382., 382., 600.);
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| element(cx, &model, &host));
        ui.frame_at(382., 600., 0.);
        let [x, y, w, h] = ui.rect_of_key("library-file-fan").unwrap();
        let title = ui.find_label("No downloads yet").unwrap();
        let rest = ui.scene().clone();
        let over = Input::PointerMove { x: x + w / 2., y: y + h / 2. };
        ui.input(over.clone());
        ui.frame_at(382., 600., 0.02);
        ui.frame_at(382., 600., 0.08);
        assert!(ui.scene() != &rest && ui.animating());
        assert_eq!(ui.find_label("No downloads yet"), Some(title));
        ui.input(Input::PointerLeave);
        ui.settle(382., 600., 0.016, 90);
        assert!(ui.scene() == &rest);
        ui.set_reduced_motion(true);
        ui.input(over);
        ui.frame(382., 600., 0.016);
        assert!(ui.scene() == &rest && !ui.animating());
    }

    #[test]
    fn library_hover_changes_only_the_label_and_settles() {
        let (mut ui, _) = downloads();
        let label = |ui: &Ui| ui.scene().prims.iter().find_map(|p| match p {
            Prim::Text(t) if t.shaped.shown == "Media" => Some(t.shaped.runs[0].coords.clone()),
            _ => None,
        }).unwrap();
        let (x, y) = ui.find_label("Media").unwrap();
        let rest = label(&ui);
        let plate = ui.rect_of_key("library-seg-active").unwrap();
        let before = ui.scene().clone();
        ui.input(Input::PointerMove { x, y });
        ui.frame_at(382., 300., 0.01);
        ui.frame_at(382., 300., 0.05);
        let mid = label(&ui);
        ui.frame_at(382., 300., 0.2);
        let over = label(&ui);
        assert_ne!(mid, rest);
        assert_ne!(mid, over);
        assert_ne!(rest, over);
        assert_eq!(ui.find_label("Media"), Some((x, y)));
        assert_eq!(ui.rect_of_key("library-seg-active"), Some(plate));
        let without_label = |mut scene: secant::scene::Scene| {
            scene.prims.retain(|p| !matches!(p, Prim::Text(t) if t.shaped.shown == "Media"));
            scene
        };
        assert!(without_label(before) == without_label(ui.scene().clone()));
        assert!(!ui.animating());
        ui.set_reduced_motion(true);
        ui.input(Input::PointerLeave);
        ui.frame_at(382., 300., 0.21);
        assert_eq!(label(&ui), rest);
    }

    /// What VoiceOver calls the element with the keyboard focus.
    fn focused_label(ui: &Ui) -> Option<String> {
        let tree = ui.tree_json();
        tree["nodes"].as_array()?.iter().find(|node| node["focused"] == true)?["label"].as_str().map(str::to_string)
    }

    /// The open Archive, drawn from the frame's own state after every press,
    /// as the window draws it.
    struct ArchivePanel {
        frame: BrowserFrame,
        state: Rc<std::cell::RefCell<crate::state::WindowState>>,
        host: Rc<Host>,
        model: Rc<std::cell::RefCell<LibraryModel>>,
        ui: Ui,
        width: f32,
        now: f64,
    }

    impl ArchivePanel {
        fn new(appearance: Appearance, width: f32, seed: impl FnOnce(&mut crate::state::WindowState)) -> Self {
            let (mut frame, state) = test_frame::mount(|state| {
                state.sidebar_width = width.into();
                seed(state);
            });
            frame.open_library(LibrarySection::Archive);
            let model = Rc::new(std::cell::RefCell::new(Self::capture(&frame, appearance, width)));
            let host = Host::new(state.clone(), HostBridge::for_window(state.clone()));
            let (shown, panel) = (model.clone(), host.clone());
            let mut ui = Ui::new(PALETTES[0].spec(appearance), move |cx| {
                let _ = cx.read::<u32>();
                let lightness = if cx.theme().dark { 0.13 } else { 0.94 };
                element(cx, &shown.borrow(), &panel).fill(Paint::Raw(Oklch::new(lightness, 0.035, 290.), 1.0))
            });
            ui.provide(0u32);
            let mut panel = Self { frame, state, host, model, ui, width, now: 0.0 };
            panel.draw();
            panel
        }

        fn capture(frame: &BrowserFrame, appearance: Appearance, width: f32) -> LibraryModel {
            let appearance = match appearance {
                Appearance::Dark => crate::theme::Appearance::Dark,
                Appearance::Light => crate::theme::Appearance::Light,
            };
            let theme = Theme::resolve(&crate::theme::SpaceTheme { appearance, ..crate::theme::SpaceTheme::default_dark() });
            LibraryModel::capture(frame.sidebar.library_projection().unwrap(), &theme, width, width, 560.)
        }

        /// Send what was asked for through the frame, then draw it settled.
        fn draw(&mut self) {
            self.now += 1.0 / 60.0;
            self.ui.frame_at(self.width, 560., self.now);
            for request in self.host.take_requests() {
                match request {
                    RootRequest::Library(press) => self.frame.sidebar.library_from_chrome(press),
                    other => panic!("{other:?}"),
                }
            }
            let appearance = if self.ui.theme().dark { Appearance::Dark } else { Appearance::Light };
            *self.model.borrow_mut() = Self::capture(&self.frame, appearance, self.width);
            self.ui.update::<u32>(|drawn| *drawn += 1);
            for _ in 0..30 {
                self.now += 1.0 / 60.0;
                self.ui.frame_at(self.width, 560., self.now);
            }
        }

        fn click(&mut self, label: &str) -> Vec<String> {
            let (x, y) = self.ui.find_label(label).unwrap_or_else(|| panic!("no {label:?}"));
            self.ui.input(Input::PointerMove { x, y });
            self.ui.input(Input::PointerDown { x, y });
            self.ui.input(Input::PointerUp { x, y });
            self.draw();
            test_frame::take_events()
        }

        fn key(&mut self, key: secant::Key) -> Vec<String> {
            self.ui.input(Input::KeyDown { key, modifiers: Modifiers::NONE, repeat: false });
            self.ui.input(Input::KeyUp { key, modifiers: Modifiers::NONE });
            self.draw();
            test_frame::take_events()
        }

        /// Tab until `label` holds focus.
        fn tab_to(&mut self, label: &str) {
            for _ in 0..60 {
                self.key(secant::Key::Tab);
                if focused_label(&self.ui).as_deref() == Some(label) {
                    return;
                }
            }
            panic!("Tab never reaches {label:?}");
        }
    }

    fn archived(n: i64, title: &str, site: &str) -> crate::state::ArchivedTab {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        crate::state::ArchivedTab {
            id: format!("row-{n}"),
            title: title.into(),
            site: site.into(),
            archived_unix_sec: now - n * 86_400,
            panes: if n == 1 { 2 } else { 1 },
            favicon: None,
        }
    }

    fn three_archived(state: &mut crate::state::WindowState) {
        state.archive = crate::state::Archive {
            rows: vec![
                archived(0, "How tides work", "example.com"),
                archived(1, "Compare two maps", "maps.example"),
                archived(9, "A title so long that no sidebar has the room to show all of it", "a-very-long-site-name.example"),
            ],
            total: 3,
            state: crate::state::ArchiveState::Ready,
        };
    }

    #[test]
    fn opening_and_leaving_the_archive_tells_the_host() {
        let (mut frame, _) = test_frame::mount(three_archived);
        frame.open_library(LibrarySection::Archive);
        let events = test_frame::take_events();
        assert!(events.contains(&r#"{"type":"archive_query","query":""}"#.into()), "{events:?}");
        frame.sidebar.set_library_section(LibrarySection::Media, false);
        assert_eq!(test_frame::take_events(), [r#"{"type":"archive_closed"}"#, r#"{"type":"downloads_query","query":""}"#]);
        frame.sidebar.downloads_key("4", true);
        assert_eq!(test_frame::take_events(), [r#"{"type":"archive_query","query":""}"#]);
        frame.sidebar.close_downloads_panel();
        assert_eq!(test_frame::take_events(), [r#"{"type":"archive_closed"}"#, r#"{"type":"downloads_closed"}"#]);
    }

    #[test]
    fn an_archived_tab_opens_and_leaves_by_pointer() {
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., three_archived);
        test_frame::take_events();
        assert_eq!(panel.click("Remove How tides work"), [r#"{"type":"archive_remove","id":"row-0"}"#]);
        assert_eq!(
            panel.click("Compare two maps"),
            [r#"{"type":"archive_open","id":"row-1"}"#, r#"{"type":"archive_closed"}"#, r#"{"type":"downloads_closed"}"#]
        );
    }

    #[test]
    fn an_archived_tab_opens_and_leaves_by_keyboard() {
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., three_archived);
        test_frame::take_events();
        panel.tab_to("Remove Compare two maps");
        assert_eq!(panel.key(secant::Key::Enter), [r#"{"type":"archive_remove","id":"row-1"}"#]);
        panel.tab_to("How tides work");
        assert_eq!(panel.key(secant::Key::Char(' '))[0], r#"{"type":"archive_open","id":"row-0"}"#);

        // To another section, and out of the Library, with nothing in it.
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., |_| {});
        let section = |panel: &ArchivePanel| panel.state.borrow().library.as_ref().unwrap().section;
        panel.tab_to("Media");
        panel.key(secant::Key::Enter);
        assert_eq!(section(&panel), LibrarySection::Media);
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., |_| {});
        panel.tab_to("Back to tabs");
        panel.key(secant::Key::Enter);
        assert!(!panel.state.borrow().library.as_ref().is_some_and(|library| library.is_open()));

        // The search field's own keys: arrows arm a row, Command-Delete
        // removes it and Return opens it.
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., three_archived);
        let sidebar = &mut panel.frame.sidebar;
        sidebar.downloads_key("down", false);
        sidebar.downloads_key("down", false);
        test_frame::take_events();
        sidebar.downloads_key("backspace", true);
        assert_eq!(test_frame::take_events(), [r#"{"type":"archive_remove","id":"row-1"}"#]);
        sidebar.open_armed_download();
        assert_eq!(test_frame::take_events()[0], r#"{"type":"archive_open","id":"row-1"}"#);
    }

    #[test]
    fn clear_all_asks_first() {
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., three_archived);
        test_frame::take_events();
        let clear = panel.ui.find_label("Clear All").unwrap();
        assert!(panel.click("Clear All").is_empty());
        // Both end at the right edge, so with one middle they are one place.
        assert_eq!(panel.ui.find_label("Cancel").unwrap(), clear, "a double-click's second click lands on Cancel");
        assert!(panel.click("Cancel").is_empty());
        panel.click("Clear All");
        panel.frame.sidebar.downloads_key("escape", false);
        panel.draw();
        assert!(panel.ui.find_label("Cancel").is_none(), "Escape takes the question back");
        assert!(panel.state.borrow().library.as_ref().unwrap().is_open(), "and leaves the Library open");
        panel.tab_to("Clear All");
        assert!(panel.key(secant::Key::Enter).is_empty());
        assert!(panel.ui.find_label("Cancel").is_some());
        assert!(panel.key(secant::Key::Enter).is_empty(), "a second Return takes the question back");
        assert!(panel.ui.find_label("Cancel").is_none());
        panel.key(secant::Key::Enter);
        panel.tab_to("Remove all archived tabs");
        assert_eq!(panel.key(secant::Key::Enter), [r#"{"type":"archive_clear"}"#]);
        assert!(panel.ui.find_label("Cancel").is_none());
        // While searching it would be unclear what "all" means.
        panel.frame.sidebar.downloads_search_changed("maps".into());
        panel.draw();
        assert!(panel.ui.find_label("Clear All").is_none());
    }

    #[test]
    fn the_archive_offers_the_rows_it_does_not_hold() {
        let mut panel = ArchivePanel::new(Appearance::Dark, 340., |state| {
            three_archived(state);
            state.archive.total = 103;
        });
        test_frame::take_events();
        assert_eq!(panel.click("Show more · 100 not shown"), [r#"{"type":"archive_show_more"}"#]);
    }

    #[test]
    fn an_empty_archive_says_why() {
        use crate::state::ArchiveState;
        let title = |seed: &dyn Fn(&mut crate::state::WindowState)| {
            let (mut frame, _) = test_frame::mount(|state| seed(state));
            frame.open_library(LibrarySection::Archive);
            let lib = frame.sidebar.library_projection().unwrap();
            assert!(lib.clear.is_none() && lib.items.is_empty());
            match lib.empty {
                Some(LibraryEmpty::Archive { title, .. }) => Some(title),
                None => None,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(title(&|_| {}), None, "not read yet");
        assert_eq!(title(&|state| state.archive.state = ArchiveState::Ready), Some("No archived tabs"));
        assert_eq!(title(&|state| state.archive.state = ArchiveState::Unavailable), Some("The Archive isn’t available"));
        assert_eq!(
            title(&|state| {
                state.archive.state = ArchiveState::Ready;
                state.seal = crate::state::Seal::Refusing;
            }),
            Some("No archive here")
        );
    }

    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn archive_pngs() {
        use crate::frame::secant_about::tests::snapshot;
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (name, appearance) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let mut panel = ArchivePanel::new(appearance, 340., |state| {
                three_archived(state);
                state.archive.total = 103;
            });
            let (x, y) = panel.ui.find_label("How tides work").unwrap();
            panel.ui.input(Input::PointerMove { x, y });
            panel.draw();
            snapshot(&mut gpu, &panel.ui, (340., 560.), &format!("archive-{name}"));
            panel.click("Clear All");
            panel.tab_to("Cancel");
            snapshot(&mut gpu, &panel.ui, (340., 560.), &format!("archive-clear-{name}"));
            let panel = ArchivePanel::new(appearance, 340., |state| state.archive.state = crate::state::ArchiveState::Ready);
            snapshot(&mut gpu, &panel.ui, (340., 560.), &format!("archive-empty-{name}"));
        }
    }

    #[test]
    #[ignore = "writes PNGs to TANGENT_SECANT_PNG_DIR"]
    fn library_pngs() {
        use crate::frame::secant_about::tests::snapshot;
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (name, appearance) in [("dark", Appearance::Dark), ("light", Appearance::Light)] {
            let (mut ui, _) = downloads();
            ui.set_theme(PALETTES[0].spec(appearance));
            ui.frame_at(382., 300., 0.3);
            snapshot(&mut gpu, &ui, (382., 300.), &format!("library-plain-{name}"));
            let (x, y) = ui.find_label("Actions for Tangent-Nightly-202612191424 (2).dmg").unwrap();
            ui.input(Input::PointerMove { x, y });
            ui.frame_at(382., 300., 0.31);
            ui.frame_at(382., 300., 0.51);
            snapshot(&mut gpu, &ui, (382., 300.), &format!("library-actions-{name}"));
            let (x, y) = ui.find_label("Media").unwrap();
            ui.input(Input::PointerMove { x, y });
            ui.frame_at(382., 300., 0.52);
            ui.frame_at(382., 300., 0.72);
            snapshot(&mut gpu, &ui, (382., 300.), &format!("library-over-{name}"));
        }
    }
}
