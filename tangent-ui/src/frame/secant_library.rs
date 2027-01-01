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

use std::cell::RefCell;
use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::list::{VirtualList, virtual_list};
use secant::motion::{Cycle, Spring};
use secant::paint::Gradient;
use secant::prelude::*;
use secant_kit::chrome::{Glaze, Glyph, glaze, glyph, phosphor};

use super::anim::{FADE_MS, eased_out_cubic};
use super::library::{
    self as lib, LibraryEmpty, LibraryItem, LibraryPress, LibraryProjection, LiveDownload,
    RowDetail,
};
use super::secant_host::{frame_fill, paint};
use super::secant_sidebar::{Host, RootRequest};
use crate::host_event::DownloadCommand;
use crate::state::{DownloadKind, LibrarySection, MediaPicture};
use crate::theme::Theme;

/// The search field's key: focus follows it.
pub(crate) const FIELD: &str = "library-search";

const MEDIA_GAP: f32 = 8.0;
const TEXT: f32 = crate::components::MENU_ROW_TEXT;
const CONTROL: f32 = crate::components::ROW_CONTROL_SIZE;
const CONTROL_GAP: f32 = 2.0;
const SHOW_MORE_H: f32 = 36.0;
/// Around the panel's content.
const PANEL_PAD: f32 = 14.0;
/// The scrollbar's own room, between the cards and the strip that resizes the
/// sidebar: a list scrolls this much past its cards.
const SCROLL_GUTTER: f32 = PANEL_PAD - super::drag_regions::RESIZE_STRIP_HALF;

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
    pub radius_md: f32,
    pub row_text: f32,
    pub url_text: f32,
    pub hover: Hsla,
    pub accent: Hsla,
    /// A paused download's progress.
    pub muted: Hsla,
}

impl LibraryModel {
    /// A list's width: the cards', and the scrollbar's room beside them.
    fn scroll_width(&self) -> f32 {
        self.lib.panel_width - 2.0 * PANEL_PAD + SCROLL_GUTTER
    }

    pub(crate) fn capture(
        lib: LibraryProjection,
        theme: &Theme,
        strip_width: f32,
        visible_width: f32,
        height: f32,
    ) -> Self {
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
pub(super) fn download_context(
    host: &Rc<Host>,
    id: u32,
) -> impl Fn(&mut Act, secant::Pointer) + 'static {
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
    let mut card = stack()
        .offset(0.0, 0.0)
        .width(model.strip_width)
        .fill_height()
        .translate(shift, 0.0);
    if shift > 0.0 {
        // The gradient and grain stay locked to the window as the card
        // moves: a full-window fill, held still inside the sliding clip, so
        // the card shows exactly the part of the frame it lies on.
        // Only the width: the sidebar is not built again for the window's
        // other facts.
        let window_width = cx
            .select::<super::secant_overlay::OverlayPaint, _>(|paint| paint.width)
            .max(model.strip_width);
        card = card.child(
            stack().inset(0.0).clip().decorative().child(
                el().left(-shift)
                    .top(0.0)
                    .size(window_width, model.height)
                    .fill(frame_fill(&model.card))
                    .grain(model.card.grain),
            ),
        );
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

/// A control's glyph: the kit's where it has one, else Phosphor's.
fn control_icon(command: DownloadCommand) -> Option<secant::vector::Icon> {
    match command {
        DownloadCommand::Pause => secant_kit::chrome::phosphor("pause"),
        DownloadCommand::Resume => secant_kit::chrome::phosphor("play"),
        DownloadCommand::Retry => Some(glyph(Glyph::Reload)),
        DownloadCommand::Cancel => Some(glyph(Glyph::Close)),
        // Answered in words, under the row.
        DownloadCommand::Keep | DownloadCommand::Discard => None,
    }
}

/// A button per command the host accepts for this download right now, and
/// nothing else. Each press is its own.
fn download_controls(
    model: &LibraryModel,
    host: &Rc<Host>,
    id: u32,
    filename: &str,
    commands: &[DownloadCommand],
) -> El {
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
            .hover(move |s| s.fill(hover))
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
            .hover(move |s| s.fill(hover))
            .role(Role::Button)
            .label(label.to_string())
            .pressed(|s| s.fill(Tok::Press))
            .focusable()
            .child(
                text(label.to_string())
                    .font_size(model.url_text)
                    .ink(Ink::Quiet)
                    .truncate(),
            ),
        ask(host, LibraryPress::ShowMore),
    )
}

/// The Media tiles, two to a row, each `tile_h` tall, with `bottom` below the
/// last. Only the rows in view, and one beyond at each end, are built: only
/// their pictures are asked for, kept and unpacked.
fn media_grid(
    cx: &mut Cx,
    model: &LibraryModel,
    host: &Rc<Host>,
    tile_h: f32,
    bottom: f32,
    tile: impl Fn(u32, &str, DownloadKind, bool, Option<&Bitmap>) -> El,
) -> El {
    let l = &model.lib;
    let tiles: Vec<_> = l
        .items
        .iter()
        .filter_map(|item| match item {
            LibraryItem::Tile {
                id,
                filename,
                kind,
                armed,
                picture,
            } => Some((*id, filename, *kind, *armed, picture)),
            _ => None,
        })
        .collect();
    let rows = tiles.len().div_ceil(2);
    let more = usize::from(l.show_more.is_some());
    let keys: Vec<u64> = tiles.chunks(2).map(|pair| u64::from(pair[0].0)).collect();
    let row_h = tile_h + MEDIA_GAP;
    let more_h = SHOW_MORE_H + model.xs;
    // The rows, "Show more", and the space below them.
    let list = VirtualList::variable(rows + more + 1, move |i| match i {
        _ if i < rows => row_h,
        _ if i < rows + more => more_h,
        _ => bottom,
    })
    .overscan(row_h)
    .key(move |i| {
        keys.get(i)
            .copied()
            .unwrap_or(u64::MAX - i.saturating_sub(rows) as u64)
    });
    let unasked = RefCell::new(Vec::new());
    let grid =
        virtual_list(cx, "library-grid", list, |_, i| {
            if i >= rows {
                return el().children(
                    l.show_more
                        .as_ref()
                        .filter(|_| i < rows + more)
                        .map(|label| show_more(model, host, label)),
                );
            }
            row()
                .gap(MEDIA_GAP)
                .align(Align::Start)
                .children(tiles[i * 2..].iter().take(2).map(
                    |(id, filename, kind, armed, picture)| {
                        let bitmap = match picture {
                            MediaPicture::Ready(png) => super::secant_favicons::bitmap(png),
                            MediaPicture::Waiting => None,
                            MediaPicture::Unasked => {
                                unasked.borrow_mut().push(*id);
                                None
                            }
                        };
                        tile(*id, filename, *kind, *armed, bitmap.as_ref())
                    },
                ))
        });
    let unasked = unasked.into_inner();
    if !unasked.is_empty() {
        host.request(RootRequest::Library(LibraryPress::Pictures(unasked)));
    }
    // The tiles keep their width; the scrollbar gets the room beside them.
    grid.width(model.scroll_width()).grow()
}

/// A picture in a tile `width` by `height`. It fills the tile, and what is
/// left over is cut off evenly. One with fewer pixels than the tile has points
/// is whole and at its own size instead, never enlarged.
fn tile_picture(bitmap: &Bitmap, width: f32, height: f32) -> El {
    let (w, h) = (bitmap.width() as f32, bitmap.height() as f32);
    if w >= width && h >= height {
        return image(bitmap)
            .size(width, height)
            .fit(Fit::Cover)
            .decorative();
    }
    let scale = (width / w).min(height / h).min(1.0);
    column()
        .size(width, height)
        .align(Align::Center)
        .justify(Justify::Center)
        .child(
            image(bitmap)
                .size(w * scale, h * scale)
                .fit(Fit::Contain)
                .decorative(),
        )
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
        None => icon(&glyph(fallback))
            .size(size, size)
            .ink(ink)
            .decorative(),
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
    let bg = if dark {
        Paint::white(0.065)
    } else {
        Paint::black(0.045)
    };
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

fn empty_state(
    cx: &mut Cx,
    model: &LibraryModel,
    empty: &LibraryEmpty,
    g: Glaze,
    dark: bool,
) -> El {
    match empty {
        LibraryEmpty::NoMatch(words) => column()
            .fill_width()
            .grow()
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_sides([model.md, 0.0, model.md, 40.0])
            .child(
                text(words.clone())
                    .font_size(model.row_text)
                    .ink(Ink::Faint)
                    .truncate(),
            ),
        LibraryEmpty::Nothing { kinds, title, body } => {
            const PLATE: f32 = 50.0;
            let hue = cx.theme().seed().h_deg;
            const FAN: &str = "library-file-fan";
            let hover = cx.state(FAN, || false);
            let spread = hover.get(cx) && !cx.reduced_motion();
            let mut fan = stack()
                .key(FAN)
                .size(132.0, 96.0)
                .on_hover(move |act, inside| hover.set(act, inside));
            let slots = [
                (-26.0, 12.0, -7.0, false),
                (26.0, 12.0, 7.0, false),
                (0.0, 2.0, 0.0, true),
            ];
            for (kind, (dx, dy, angle, front)) in kinds.iter().zip(slots) {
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
                        kind_phosphor(*kind),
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

pub(super) fn thumb(
    kind: DownloadKind,
    png: Option<&crate::state::Png>,
    size: f32,
    dark: bool,
) -> El {
    match png.and_then(super::secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap)
            .size(size, size)
            .fit(Fit::Contain)
            .decorative(),
        None => kind_badge(kind, size, dark),
    }
}

/// What marks a row or a control on one of the panel's cards, a step each. A
/// light card is nearly white, and the frame's glaze, which lifts by adding
/// white, would not show on it: there the surface's own wash deepens it.
#[derive(Clone, Copy)]
struct OnCard {
    hover: Paint,
    selected: Paint,
    press: Paint,
    control_hover: Paint,
}

impl OnCard {
    fn of(theme: &secant::theme::Theme, g: Glaze) -> Self {
        let wash = secant_kit::wash(theme);
        if theme.dark {
            Self {
                hover: g.row_hover,
                selected: g.row_selected,
                press: wash.press,
                control_hover: g.tile_hover,
            }
        } else {
            Self {
                hover: wash.rest,
                selected: wash.hover,
                press: wash.press,
                control_hover: wash.hover,
            }
        }
    }
}

/// A round button on the frame, or with `over` for its hover and press.
fn glass_circle(
    g: Glaze,
    dark: bool,
    size: f32,
    symbol: El,
    label: String,
    [hover, press]: [Paint; 2],
) -> El {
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
        .pressed(move |s| s.fill(press))
        .hover(move |s| s.fill(hover))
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
    let weight = if selected {
        600.0 + 50.0 * amount
    } else {
        500.0 + 85.0 * amount
    };
    stack()
        .cursor(Cursor::Pointer)
        .label(label)
        .selected(selected)
        .on_hover(move |act, inside| {
            hover.set(act, (act.now(), amount, if inside { 1.0 } else { 0.0 }))
        })
        .children(plate)
        .child(
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(
                    text(label)
                        .font_size(size)
                        .weight(weight.round())
                        .ink(if selected { Ink::Primary } else { Ink::Quiet })
                        .decorative(),
                ),
        )
}

pub(crate) fn element(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>) -> El {
    let l = &model.lib;
    let dark = cx.theme().dark;
    let g = glaze(cx);

    let back_btn = on_down(
        glass_circle(
            g,
            dark,
            28.0,
            icon(&glyph(Glyph::Back))
                .size(16.0, 16.0)
                .ink(Ink::Quiet)
                .decorative(),
            lib::LIBRARY_BACK_LABEL.to_string(),
            [g.tile_hover, g.tile_press],
        )
        .focusable()
        .press_keeps_focus(),
        ask(host, LibraryPress::Close),
    );

    let sections = [
        (LibrarySection::Downloads, "Downloads"),
        (LibrarySection::Media, "Media"),
        (LibrarySection::Spaces, "Spaces"),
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
            el().key("library-seg-active")
                .shared("library-seg-pill")
                .inset(0.0)
                .radius(12.0)
                .fill(g.row_selected)
                .hairline(rim(dark, 1.0))
                .shadow(Shadow::drop(1.0, 3.0).paint(g.contact))
                .animate(Spring::new(0.22, 0.04))
                .decorative()
        });
        let tab = library_choice(cx, label, 12.0, plate)
            .grow()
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
        LibrarySection::Spaces => el().grow(),
    };

    column()
        .key("library")
        .role(Role::Group)
        .label(lib::LIBRARY_LABEL)
        .width(l.panel_width)
        .fill_height()
        .padding_sides([PANEL_PAD, lib::TRAFFIC_LIGHTS_CLEAR + 2.0, PANEL_PAD, 12.0])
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
        move |_: &mut Act| {
            host.request(RootRequest::Library(LibraryPress::Key(
                name.clone(),
                platform,
            )))
        }
    };
    let armed = l.items.iter().any(|item| {
        matches!(
            item,
            LibraryItem::Row { armed: true, .. } | LibraryItem::Tile { armed: true, .. }
        )
    });
    let mut words = field(query)
        .key(FIELD)
        .grow()
        .font_size(12.5)
        .focus_ring(false)
        .placeholder(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .label(lib::LIBRARY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| {
            edit.request(RootRequest::Library(LibraryPress::Search(
                value.to_string(),
            )))
        })
        .on_submit(move |_| submit.request(RootRequest::Library(LibraryPress::OpenArmed)))
        .shortcut_through("down", key("down", false))
        .shortcut_through("up", key("up", false));
    if l.section == LibrarySection::Media && l.input.is_empty() {
        words = words
            .shortcut_through("left", key("left", false))
            .shortcut_through("right", key("right", false));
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
        .child(
            icon(&glyph(Glyph::Search))
                .size(13.5, 13.5)
                .ink(Ink::Faint)
                .decorative(),
        )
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
                .child(
                    icon(&glyph(Glyph::Close))
                        .size(11.5, 11.5)
                        .ink(Ink::Faint)
                        .decorative(),
                ),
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
                el().key("library-filter-active")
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
            let mut list = column()
                .key("library-list")
                .width(model.scroll_width())
                .grow()
                .scroll()
                .gap(10.0)
                .padding_sides([0.0, 2.0, SCROLL_GUTTER, 10.0]);

            // Live / In-Progress downloads in elevated `glaze` cards with glint progress bar.
            if !l.live.is_empty() {
                let mut live_sec = column().fill_width().gap(6.0).child(
                    text("In Progress")
                        .font_size(11.0)
                        .weight(600.0)
                        .ink(Ink::Quiet)
                        .padding_sides([4.0, 0.0, 0.0, 0.0]),
                );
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
                let mut card = column()
                    .fill_width()
                    .radius(13.0)
                    .squircle()
                    .fill(if dark { g.tile } else { g.tile_selected })
                    .hairline(rim(dark, 0.85))
                    .shadow(Shadow::drop(1.5, 6.0).paint(g.contact))
                    .clip();
                for (ri, r) in rows.into_iter().enumerate() {
                    if ri > 0 {
                        card = card.child(
                            row()
                                .fill_width()
                                .height(1.0)
                                .padding_sides([52.0, 0.0, 10.0, 0.0])
                                .child(el().grow().height(1.0).fill(g.rule))
                                .decorative(),
                        );
                    }
                    card = card.child(r);
                }
                let mut sec = column().fill_width().gap(5.0);
                if let Some(label) = hdr {
                    sec = sec.child(
                        text(label)
                            .font_size(11.0)
                            .weight(600.0)
                            .ink(Ink::Quiet)
                            .padding_sides([4.0, 0.0, 0.0, 0.0]),
                    );
                }
                list.child(sec.child(card))
            };

            for item in &l.items {
                match item {
                    LibraryItem::Header(label, _) => {
                        let rows = std::mem::take(&mut current_rows);
                        list = flush_group(list, current_header.take(), rows);
                        current_header = Some(label.clone());
                    }
                    LibraryItem::Row {
                        id,
                        filename,
                        detail,
                        kind,
                        armed,
                        icon,
                        commands,
                        removable,
                    } => {
                        // A view of its own knows when the keyboard is in the row.
                        current_rows.push(cx.scope(format!("library-row-{id}"), |cx| {
                            download_row(
                                cx,
                                model,
                                host,
                                g,
                                dark,
                                *id,
                                filename,
                                detail,
                                *kind,
                                *armed,
                                icon.as_ref(),
                                commands,
                                *removable,
                            )
                        }));
                    }
                    LibraryItem::Tile { .. } => {}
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

fn live_card(
    cx: &mut Cx,
    model: &LibraryModel,
    host: &Rc<Host>,
    dl: &LiveDownload,
    g: Glaze,
    dark: bool,
) -> El {
    let on_card = OnCard::of(cx.theme(), g);
    let frac = dl.fraction.unwrap_or(0.24).clamp(0.05, 1.0);
    let accent = if dl.paused {
        paint(model.muted)
    } else {
        Paint::Ink(Ink::Accent)
    };
    let mut fill_bar = el()
        .key("live-fill")
        .grow_by(frac)
        .fill_height()
        .radius(2.25)
        .fill(accent);
    // Only an unknown size moves: a known one stands at what has arrived.
    if dl.fraction.is_none() && !dl.paused && !cx.reduced_motion() {
        fill_bar = fill_bar.cycle(Cycle::Glint {
            period: 1.6,
            spans: 5.0,
        });
    }
    let track = row()
        .fill_width()
        .height(4.5)
        .radius(2.25)
        // The well is as light as a light theme's card.
        .fill(if dark { g.well } else { Paint::black(0.08) })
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
            // Answered in words, under the row.
            DownloadCommand::Keep | DownloadCommand::Discard => continue,
        };
        let symbol = if command == DownloadCommand::Cancel {
            icon(&glyph(Glyph::Close))
                .size(18.0, 18.0)
                .ink(Ink::Quiet)
                .decorative()
        } else {
            ico(name, fb, 12.0, Ink::Quiet)
        };
        let over = if dark {
            [g.tile_hover, g.tile_press]
        } else {
            [on_card.control_hover, on_card.press]
        };
        let btn = glass_circle(
            g,
            dark,
            24.0,
            symbol,
            format!("{} {}", lib::download_verb(command), dl.filename),
            over,
        )
        .focusable()
        .press_keeps_focus()
        .on_press_down(ask(host, LibraryPress::Command(dl.id, command)));
        ctrls = ctrls.child(btn);
    }

    // The Library has room for the question, so it is always open here.
    let question = (!dl.answers.is_empty()).then(|| {
        let asked = cx.component(&format!("held-{}", dl.id), |cx| {
            super::secant_held::asked(cx, dl.id, &dl.reason, true)
        });
        let (host, id) = (host.clone(), dl.id);
        column()
            .fill_width()
            .gap(10.0)
            .child(super::secant_held::reason(&dl.reason, 11.5))
            .child(super::secant_held::answers(
                cx,
                &dl.filename,
                &dl.answers,
                asked,
                move |_, command| {
                    host.request(RootRequest::Library(LibraryPress::Command(id, command)));
                },
            ))
    });

    column()
        .key(format!("live-{}", dl.id))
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
                        .child(
                            text(dl.filename.clone())
                                .font_size(12.5)
                                .weight(600.0)
                                .ink(Ink::Primary)
                                .truncate(),
                        )
                        .child(
                            text(dl.status.clone())
                                .font_size(11.0)
                                .ink(Ink::Quiet)
                                .truncate(),
                        ),
                )
                .child(ctrls),
        )
        .children(dl.arriving.then_some(track))
        .children(question)
}

/// What a row's menu and Remove buttons take at its end.
const HOVER_BUTTONS: f32 = 50.0;

/// The line under a row's name. Where it is too long, the site ends in an
/// ellipsis and the size and the time stay whole.
fn detail_line(detail: &RowDetail) -> El {
    let part = |words: &str| text(words.to_string()).font_size(11.0).ink(Ink::Faint);
    if detail.rest.is_empty() {
        return part(&detail.what).truncate();
    }
    row()
        .child(row().max_width(110.0).child(part(&detail.what).truncate()))
        .child(part(&detail.site).truncate())
        .child(part(&detail.rest))
}

#[allow(clippy::too_many_arguments)]
fn download_row(
    cx: &Cx,
    model: &LibraryModel,
    host: &Rc<Host>,
    g: Glaze,
    dark: bool,
    id: u32,
    filename: &str,
    detail: &RowDetail,
    kind: DownloadKind,
    armed: bool,
    png: Option<&crate::state::Png>,
    commands: &[DownloadCommand],
    removable: bool,
) -> El {
    let group = format!("library-row-{id}");
    let on_card = OnCard::of(cx.theme(), g);
    let controls_room = if commands.is_empty() {
        0.0
    } else {
        commands.len() as f32 * 24.0 + (commands.len() - 1) as f32 * 4.0
    };
    let remove_room = if removable { HOVER_BUTTONS } else { 0.0 };
    let between = if controls_room > 0.0 && removable {
        4.0
    } else {
        0.0
    };
    // The menu and Remove show while the pointer or the keyboard is in the row.
    // Until then the words have their room; then the words fade out before
    // them, where they are. The other controls always show and keep their own.
    let keys = cx.focused();
    let gives_way = removable && commands.is_empty();
    let fade = move |strength: f32| OpacityMask::right(HOVER_BUTTONS, 16.0).strength(strength);
    let mut words = column()
        .key("library-row-words")
        .grow()
        .gap(1.5)
        .child(
            text(filename.to_string())
                .font_size(12.5)
                .weight(500.0)
                .ink(Ink::Primary)
                .truncate(),
        )
        .child(detail_line(detail));
    if gives_way {
        words = words
            .opacity_mask(fade(if keys { 1.0 } else { 0.0 }))
            .group_hover(&group, move |s| s.opacity_mask(fade(1.0)))
            .animate_look(secant::motion::SNAPPY);
    }

    let mut line = row()
        .fill_width()
        .height(50.0)
        .padding_xy(10.0, 0.0)
        .gap(10.0)
        .align(Align::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(filename.to_string())
        .pressed(move |s| s.fill(on_card.press))
        .child(thumb(kind, png, 32.0, dark))
        .child(words);
    if !gives_way {
        line = line.child(el().size(controls_room + between + remove_room, 24.0));
    }

    line = if armed {
        line.fill(on_card.selected)
    } else {
        // Also while the pointer is on one of its buttons.
        line.group_hover(&group, move |s| s.fill(on_card.hover))
    };
    let line = on_down(line, ask(host, LibraryPress::Open(id)));

    let mut over = stack().fill_width().height(50.0).group(&group).child(line);
    if !commands.is_empty() {
        over = over.child(
            download_controls(model, host, id, filename, commands)
                .right(10.0 + remove_room + between)
                .top((50.0 - CONTROL) / 2.0),
        );
    }
    // Around the button, because a group's hover replaces the element's own.
    let shown = |button: El| {
        row()
            .opacity(if keys { 1.0 } else { 0.0 })
            .group_hover(&group, |s| s.opacity(1.0))
            .child(button)
    };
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
            .hover(move |s| s.fill(on_card.control_hover))
            .pressed(move |s| s.fill(on_card.press))
            .child(
                icon(&glyph(Glyph::More))
                    .size(16.0, 16.0)
                    .ink(Ink::Quiet)
                    .decorative(),
            )
            .focusable()
            .press_keeps_focus()
            .on_press(move |_| {
                menu.emit(crate::host_event::HostEvent::DownloadsContextRequested { id })
            });
        over = over.child(shown(more).right(36.0).top(14.0));
        let control = row()
            .size(22.0, 22.0)
            .radius(11.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Remove {filename}"))
            .hover(move |s| s.fill(on_card.control_hover))
            .pressed(move |s| s.fill(on_card.press))
            .child(
                icon(&glyph(Glyph::Close))
                    .size(18.0, 18.0)
                    .ink(Ink::Quiet)
                    .decorative(),
            )
            .focusable()
            .press_keeps_focus()
            .on_press_down(ask(host, LibraryPress::Remove(id)))
            .on_press({
                let keys = ask(host, LibraryPress::Remove(id));
                move |act| {
                    if !act.by_pointer() {
                        keys(act);
                    }
                }
            });
        over = over.child(shown(control).right(10.0).top(14.0));
    }
    // Secondary clicks belong to the whole row, including its overlaid controls.
    over.on_context_menu(download_context(host, id))
}

fn media(cx: &mut Cx, model: &LibraryModel, host: &Rc<Host>, g: Glaze, dark: bool) -> El {
    let l = &model.lib;
    let search_el = search(cx, model, host, g);
    let content_w = (l.panel_width - 2.0 * PANEL_PAD).max(160.0);
    let tile_w = ((content_w - MEDIA_GAP) / 2.0).floor();
    let on_light = (!dark).then(|| OnCard::of(cx.theme(), g));

    let body = match &l.empty {
        Some(empty) => empty_state(cx, model, empty, g, dark),
        None => media_grid(
            cx,
            model,
            host,
            tile_height(tile_w),
            2.0,
            |id, filename, kind, armed, bitmap| {
                media_tile(
                    model, host, g, dark, on_light, id, filename, kind, armed, bitmap, tile_w,
                )
            },
        ),
    };

    column()
        .fill_width()
        .grow()
        .gap(10.0)
        .child(search_el)
        .child(body)
}

/// Around and between a tile's picture and its name.
const TILE_PAD: f32 = 6.0;
const TILE_NAME_H: f32 = 15.0;

fn picture_height(width: f32) -> f32 {
    (width * 0.72).clamp(76.0, 128.0)
}

fn tile_height(width: f32) -> f32 {
    picture_height(width) + TILE_NAME_H + 3.0 * TILE_PAD
}

#[allow(clippy::too_many_arguments)]
fn media_tile(
    model: &LibraryModel,
    host: &Rc<Host>,
    g: Glaze,
    dark: bool,
    on_light: Option<OnCard>,
    id: u32,
    filename: &str,
    kind: DownloadKind,
    armed: bool,
    bitmap: Option<&Bitmap>,
    width: f32,
) -> El {
    let thumb_h = picture_height(width);
    let thumb_content = match bitmap {
        Some(bitmap) => tile_picture(bitmap, width - 2.0 * TILE_PAD, thumb_h),
        None => column()
            .fill_width()
            .fill_height()
            .align(Align::Center)
            .justify(Justify::Center)
            .child(kind_badge(kind, 38.0, dark)),
    };

    let mut card = column()
        .size(width, tile_height(width))
        .padding(TILE_PAD)
        .gap(TILE_PAD)
        .radius(13.0)
        .squircle()
        .fill(if dark { g.tile } else { g.tile_selected })
        .hairline(rim(dark, 0.90))
        .shadow(Shadow::drop(1.5, 6.0).paint(g.contact))
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(filename.to_string())
        .press_scale(0.97);
    // A light tile keeps its card and is washed under its picture.
    card = match on_light {
        None => card
            .hover(move |s| s.fill(g.tile_hover))
            .pressed(move |s| s.fill(g.tile_press)),
        Some(on) => card.child(
            el().inset(0.0)
                .radius(13.0)
                .squircle()
                .decorative()
                .hover(move |s| s.fill(on.hover))
                .pressed(move |s| s.fill(on.press)),
        ),
    };
    card = card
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
                .height(TILE_NAME_H)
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
        use crate::frame::anim::PANEL_ENTER_MS;
        use crate::frame::behaviour_gate::sidebar_seed;
        use crate::frame::secant_overlay::{OverlayPaint, OverlayRoot};

        let (mut frame, state) = test_frame::mount(sidebar_seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        root.ui().set_reduced_motion(false);
        let draw = |root: &mut OverlayRoot, frame: &BrowserFrame, now| {
            let paint =
                OverlayPaint::capture(&state.borrow(), &Theme::default_dark(), &frame.root_facts());
            let shift = paint.library.as_ref().map_or(0.0, |model| model.lib.shift);
            let size = (paint.width, paint.height);
            root.layout(paint, size.0, size.1, now);
            shift
        };
        // Docs, Notes and Alpha in the sidebar fixture.
        let [favorite, saved] =
            [0, 2].map(|i| format!("saved-{}", state.borrow().saved_tabs[i].key().uuid()));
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
            let shift = draw(
                &mut root,
                &frame,
                2.0 + f64::from(t * PANEL_ENTER_MS) / 1000.0,
            );
            if t < 1.0 {
                assert!(shift > 0.0);
                assert_eq!(root.ui().rect_of_key("library").unwrap()[0], 0.0);
            } else {
                assert!(root.ui().rect_of_key("library").is_none());
            }
            for (key, x) in keys.into_iter().zip(rest) {
                let drawn = root.ui().rect_of_key(key).unwrap()[0];
                assert!(
                    (drawn - x - shift).abs() < 0.01,
                    "{key} at {t}: got {drawn}, expected {}",
                    x + shift
                );
            }
        }
    }

    /// The press that opens the Library is made with the pointer on the
    /// button, which then goes away under it.
    #[test]
    fn the_downloads_button_is_at_rest_when_the_library_closes() {
        use crate::frame::behaviour_gate::sidebar_seed;
        use crate::frame::{
            drag_regions::probe_keys,
            secant_overlay::{OverlayPaint, OverlayRoot},
        };

        let (mut frame, state) = test_frame::mount(sidebar_seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        root.ui().set_reduced_motion(false);
        let mut now = 0.0;
        let mut settle = |root: &mut OverlayRoot, frame: &BrowserFrame| {
            for _ in 0..90 {
                now += 1.0 / 60.0;
                let paint = OverlayPaint::capture(
                    &state.borrow(),
                    &Theme::default_dark(),
                    &frame.root_facts(),
                );
                let size = (paint.width, paint.height);
                root.layout(paint, size.0, size.1, now);
            }
        };
        // The bloom's opacity: 0 at rest, 1 (not listed) under the pointer.
        let glow = |root: &mut OverlayRoot| {
            let tree = root.ui().tree_json();
            let glow = tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["path"].as_str().unwrap().ends_with("/tray-glow"))
                .unwrap();
            glow["opacity"].as_f64().unwrap_or(1.0)
        };
        settle(&mut root, &frame);
        assert!(glow(&mut root) < 0.01);
        let [x, y, w, h] = root
            .ui()
            .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
            .unwrap();
        root.ui().input(Input::PointerMove {
            x: x + w / 2.0,
            y: y + h / 2.0,
        });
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
        assert!(
            glow(&mut root) < 0.01,
            "the button still looks hovered: {}",
            glow(&mut root)
        );
    }

    fn downloads() -> (Ui, Rc<Host>) {
        let (mut frame, state) = test_frame::mount(|state| {
            state.sidebar_width = 382.0.into();
            for id in [7, 14] {
                state.downloads_list.push(DownloadRow {
                    id,
                    filename: if id == 7 {
                        "Tangent-Nightly-202612191424 (2).dmg".into()
                    } else {
                        format!("report-{id}.pdf")
                    },
                    kind: if id == 7 { "DMG" } else { "pdf" }.into(),
                    host: "example.com".into(),
                    time_unix_sec: 0,
                    icon_png: None,
                    received_bytes: 4096,
                    total_bytes: Some(4096),
                    state: DownloadState::Complete,
                    actions: Default::default(),
                    reason: String::new(),
                });
            }
        });
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(
            frame.sidebar.library_projection().unwrap(),
            &Theme::default_dark(),
            382.,
            382.,
            300.,
        );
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
                ui.input(Input::PointerButton {
                    x,
                    y,
                    button,
                    down,
                    clicks: 1,
                    modifiers: Modifiers::NONE,
                });
            }
            ui.frame(382., 300., 0.016);
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"downloads_context_requested","id":7}"#]
            );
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
            for (button, modifiers) in [
                (Button::Secondary, Modifiers::NONE),
                (Button::Primary, Modifiers::CTRL),
            ] {
                for down in [true, false] {
                    ui.input(Input::PointerButton {
                        x,
                        y,
                        button,
                        down,
                        clicks: 1,
                        modifiers,
                    });
                }
                ui.frame(382., 300., 0.016);
                assert_eq!(
                    test_frame::take_events(),
                    [r#"{"type":"downloads_context_requested","id":14}"#],
                    "{label}"
                );
                assert!(host.take_requests().is_empty());
            }
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.frame(382., 300., 0.016);
            let expected = if label.starts_with("Remove") {
                LibraryPress::Remove(14)
            } else {
                LibraryPress::Open(14)
            };
            assert!(
                matches!(&host.take_requests()[..], [RootRequest::Library(press)] if *press == expected)
            );
        }
    }

    #[test]
    fn library_file_fan_spreads_and_returns_without_moving_the_text() {
        let (mut frame, state) = test_frame::mount(|_| {});
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(
            frame.sidebar.library_projection().unwrap(),
            &Theme::default_dark(),
            382.,
            382.,
            600.,
        );
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &host)
        });
        ui.frame_at(382., 600., 0.);
        let [x, y, w, h] = ui.rect_of_key("library-file-fan").unwrap();
        let title = ui.find_label("No downloads yet").unwrap();
        let rest = ui.scene().clone();
        let over = Input::PointerMove {
            x: x + w / 2.,
            y: y + h / 2.,
        };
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
        let label = |ui: &Ui| {
            ui.scene()
                .prims
                .iter()
                .find_map(|p| match p {
                    Prim::Text(t) if t.shaped.shown == "Media" => {
                        Some(t.shaped.runs[0].coords.clone())
                    }
                    _ => None,
                })
                .unwrap()
        };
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
            scene
                .prims
                .retain(|p| !matches!(p, Prim::Text(t) if t.shaped.shown == "Media"));
            scene
        };
        assert!(without_label(before) == without_label(ui.scene().clone()));
        assert!(!ui.animating());
        ui.set_reduced_motion(true);
        ui.input(Input::PointerLeave);
        ui.frame_at(382., 300., 0.21);
        assert_eq!(label(&ui), rest);
    }

    /// As wide as the sidebar can be dragged.
    const WIDEST: f32 = 420.;

    /// Downloads of a finished file in a Library `width` wide.
    fn finished_row(width: f32, site: &str) -> Ui {
        let (mut frame, state) = test_frame::mount(|state| {
            state.sidebar_width = width.into();
            state.downloads_list.push(DownloadRow {
                id: 7, filename: "A long name of a picture that reaches the end of its row in any sidebar at all, however wide.jpg".into(),
                kind: "JPEG".into(), host: site.into(),
                time_unix_sec: 0, icon_png: None, received_bytes: 880_500, total_bytes: Some(880_500),
                state: DownloadState::Complete, actions: Default::default(), reason: String::new(),
            });
        });
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(
            frame.sidebar.library_projection().unwrap(),
            &Theme::default_dark(),
            width,
            width,
            300.,
        );
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &host)
        });
        ui.frame_at(width, 300., 0.);
        ui
    }

    /// The words of the row, from its name on: what is drawn, from where to where.
    fn row_words(ui: &Ui) -> Vec<(String, f32, f32)> {
        let texts = ui.scene().prims.iter().filter_map(|p| match p {
            Prim::Text(t) => Some((
                t.shaped.shown.clone(),
                t.origin[0],
                t.origin[0] + t.shaped.width,
            )),
            _ => None,
        });
        texts
            .skip_while(|(words, ..)| !words.starts_with("A long name"))
            .take(4)
            .collect()
    }

    /// How far the row's words are faded out before its buttons.
    fn row_fade(ui: &Ui) -> f32 {
        ui.scene()
            .prims
            .iter()
            .find_map(|p| match p {
                Prim::Layer(layer) => layer.mask.map(|mask| mask.strength),
                _ => None,
            })
            .unwrap_or(0.0)
    }

    /// At rest a row's words have the room of the buttons it isn't showing.
    /// Where they still don't fit, the site is shortened, never size or time.
    #[test]
    fn a_download_keeps_its_size_and_time_at_every_width() {
        for width in [crate::state::LIBRARY_MIN_WIDTH, 382., WIDEST] {
            for site in [
                "127.0.0.1",
                "release-assets.a-very-long-name.githubusercontent.example.com",
            ] {
                let ui = finished_row(width, site);
                let words = row_words(&ui);
                let [name, what, place, rest] = &words[..] else {
                    panic!("{words:?}")
                };
                assert_eq!(what.0, "Image", "{width}: {words:?}");
                assert!(
                    rest.0.starts_with(" · 880.5 KB · ") && !rest.0.contains('…'),
                    "{width}: {words:?}"
                );
                let end = width - 24.0;
                assert!(rest.2 <= end + 0.5, "{width}: {words:?}");
                // One line without gaps, as if it were one text.
                assert!(
                    (place.1 - what.2).abs() < 1.0 && (rest.1 - place.2).abs() < 8.0,
                    "{width}: {words:?}"
                );
                let whole = place.0 == format!(" · {site}");
                assert_eq!(whole, site.len() < 20, "{width}: {words:?}");
                assert!(
                    whole || place.0.starts_with(" · release") && place.0.ends_with('…'),
                    "{width}: {words:?}"
                );
                // The name uses that room as well.
                assert!(name.2 > end - 20.0, "{width}: {words:?}");
            }
        }
    }

    /// The pointer, or the keyboard, brings the row's buttons: the words stay
    /// where they are and fade out before them, and come back afterwards.
    #[test]
    fn a_downloads_words_give_way_to_its_buttons_without_a_jump() {
        for width in [crate::state::LIBRARY_MIN_WIDTH, 382., WIDEST] {
            let mut ui = finished_row(
                width,
                "release-assets.a-very-long-name.githubusercontent.example.com",
            );
            let rest = row_words(&ui);
            assert_eq!(row_fade(&ui), 0.0);
            let (_, y) = ui.find_label("Actions for A long name of a picture that reaches the end of its row in any sidebar at all, however wide.jpg").unwrap();
            ui.input(Input::PointerMove { x: 80., y });
            // At once, with the buttons.
            ui.frame_at(width, 300., 0.016);
            assert_eq!(row_words(&ui), rest);
            assert_eq!(row_fade(&ui), 1.0);
            ui.input(Input::PointerLeave);
            let mut seen = Vec::new();
            for step in 2..=60 {
                ui.frame_at(width, 300., step as f64 * 0.016);
                assert_eq!(row_words(&ui), rest);
                seen.push(row_fade(&ui));
            }
            assert!(
                seen.iter().rev().is_sorted() && seen.iter().any(|fade| (0.1..0.9).contains(fade)),
                "{seen:?}"
            );
            assert_eq!(seen.last(), Some(&0.0));

            // Tab: past the search field, to the row's menu and Remove, and on.
            let mut held = Vec::new();
            for step in 0..9 {
                ui.input(Input::KeyDown {
                    key: Key::Tab,
                    modifiers: Modifiers::NONE,
                    repeat: false,
                });
                for frame in 0..60 {
                    ui.frame_at(width, 300., 2.0 + step as f64 + frame as f64 * 0.016);
                }
                assert_eq!(row_words(&ui), rest);
                held.push(row_fade(&ui) > 0.99);
            }
            assert_eq!(held.iter().filter(|held| **held).count(), 2, "{held:?}");
        }
    }

    /// Return on the focused Remove button removes the download.
    #[test]
    fn remove_works_from_the_keyboard() {
        let (mut ui, host) = downloads();
        for _ in 0..20 {
            ui.input(Input::KeyDown {
                key: Key::Tab,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            ui.frame_at(382., 300., 0.);
            ui.input(Input::KeyDown {
                key: Key::Enter,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            ui.frame_at(382., 300., 0.);
            for request in host.take_requests() {
                if let RootRequest::Library(LibraryPress::Remove(id)) = request {
                    assert_eq!(id, 7);
                    return;
                }
            }
        }
        panic!("Tab never reached Remove");
    }

    /// The pointer, a press and the selection each show on the panel's cards,
    /// and none looks like another, in the drawn pixels.
    #[test]
    fn hover_press_and_selection_show_on_a_card() {
        const SIZE: (f32, f32) = (382., 460.);
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            Rest,
            Hover,
            Press,
        }
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        // What is drawn beside the middle of the control `label`.
        let mut color = |light: bool,
                         section: LibrarySection,
                         label: &str,
                         beside: [f32; 2],
                         state: State,
                         armed: bool| {
            let row = |id, filename: &str, state| DownloadRow {
                id,
                filename: filename.into(),
                kind: "JPEG".into(),
                host: "example.com".into(),
                time_unix_sec: 0,
                icon_png: None,
                received_bytes: 4096,
                total_bytes: Some(8192),
                state,
                actions: crate::state::DownloadActions {
                    pause: true,
                    cancel: true,
                    ..Default::default()
                },
                reason: String::new(),
            };
            let (mut frame, window) = test_frame::mount(|window| {
                window.sidebar_width = SIZE.0.into();
                window.downloads_list.push(DownloadRow {
                    actions: Default::default(),
                    ..row(7, "a.jpg", DownloadState::Complete)
                });
                if section == LibrarySection::Downloads {
                    window
                        .active_downloads
                        .push(row(9, "live.jpg", DownloadState::InProgress));
                }
            });
            frame.open_library(section);
            let mut model = LibraryModel::capture(
                frame.sidebar.library_projection().unwrap(),
                &Theme::default_dark(),
                SIZE.0,
                SIZE.0,
                SIZE.1,
            );
            for item in &mut model.lib.items {
                if let LibraryItem::Row { armed: chosen, .. } = item {
                    *chosen = armed;
                }
            }
            let host = Host::new(window.clone(), HostBridge::for_window(window));
            let look = if light {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            let mut ui = Ui::new(PALETTES[0].spec(look), move |cx| {
                element(cx, &model, &host).fill(Tok::Surface)
            });
            ui.set_reduced_motion(true);
            ui.frame_at(SIZE.0, SIZE.1, 0.);
            let (x, y) = ui.find_label(label).unwrap_or_else(|| panic!("no {label}"));
            if state != State::Rest {
                ui.input(Input::PointerMove { x, y });
            }
            if state == State::Press {
                ui.input(Input::PointerDown { x, y });
            }
            for step in 1..=60 {
                ui.frame_at(SIZE.0, SIZE.1, step as f64 * 0.016);
            }
            let image = gpu.render(ui.scene(), SIZE.0, SIZE.1, 2.0).unwrap();
            image.pixel(
                ((x + beside[0]) * 2.0) as u32,
                ((y + beside[1]) * 2.0) as u32,
            )
        };
        let apart =
            |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        for light in [true, false] {
            let check = |what: &str, looks: Vec<[u8; 4]>, least: u8| {
                println!("light {light}, {what}: {looks:?}");
                for (i, a) in looks.iter().enumerate() {
                    for b in &looks[i + 1..] {
                        assert!(apart(*a, *b) >= least, "light {light}, {what}: {looks:?}");
                    }
                }
            };
            let states = [State::Rest, State::Hover, State::Press];
            // At the row's left end, before its picture.
            let row = [-172., 0.];
            let mut looks: Vec<_> = states
                .iter()
                .map(|state| {
                    color(
                        light,
                        LibrarySection::Downloads,
                        "a.jpg",
                        row,
                        *state,
                        false,
                    )
                })
                .collect();
            looks.push(color(
                light,
                LibrarySection::Downloads,
                "a.jpg",
                row,
                State::Rest,
                true,
            ));
            check("row", looks, 5);
            // The row stays lit under its buttons, and they stand out from it.
            let lit = color(
                light,
                LibrarySection::Downloads,
                "a.jpg",
                row,
                State::Hover,
                false,
            );
            for button in ["Remove a.jpg", "Actions for a.jpg"] {
                let mut on = |state| {
                    color(
                        light,
                        LibrarySection::Downloads,
                        button,
                        [-8., 0.],
                        state,
                        false,
                    )
                };
                check(button, vec![lit, on(State::Hover), on(State::Press)], 5);
            }
            assert_eq!(
                color(
                    light,
                    LibrarySection::Downloads,
                    "Remove a.jpg",
                    [0., 20.],
                    State::Hover,
                    false
                ),
                lit
            );
            for (what, section, label, beside) in [
                ("tile", LibrarySection::Media, "a.jpg", [0., 78.]),
                (
                    "live download's button",
                    LibrarySection::Downloads,
                    "Pause live.jpg",
                    [-8.5, 0.],
                ),
            ] {
                check(
                    what,
                    states
                        .iter()
                        .map(|state| color(light, section, label, beside, *state, false))
                        .collect(),
                    3,
                );
            }
        }
    }

    /// The Library asks about a held file in its row, and the scrollbar has
    /// the room beside the cards, clear of the strip that resizes the sidebar.
    #[test]
    fn a_held_file_is_answered_here_and_the_scrollbar_is_off_the_cards() {
        for section in [LibrarySection::Downloads, LibrarySection::Media] {
            let (mut frame, state) = test_frame::mount(|state| {
                let row = |id, state| DownloadRow {
                    id,
                    filename: format!("{id}.jpg"),
                    kind: "JPEG".into(),
                    host: "example.com".into(),
                    time_unix_sec: 0,
                    icon_png: None,
                    received_bytes: 8,
                    total_bytes: Some(8),
                    state,
                    actions: Default::default(),
                    reason: String::new(),
                };
                state.sidebar_width = 382.0.into();
                state.downloads_list = (1..40).map(|id| row(id, DownloadState::Complete)).collect();
                state.active_downloads = vec![DownloadRow {
                    actions: crate::state::DownloadActions {
                        keep: true,
                        discard: true,
                        ..Default::default()
                    },
                    reason: "It may be dangerous".into(),
                    ..row(99, DownloadState::Held)
                }];
            });
            frame.open_library(section);
            let model = LibraryModel::capture(
                frame.sidebar.library_projection().unwrap(),
                &Theme::default_dark(),
                382.,
                382.,
                400.,
            );
            let host = Host::new(state.clone(), HostBridge::for_window(state));
            let panel = host.clone();
            let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
                element(cx, &model, &panel)
            });
            ui.frame_at(382., 400., 0.);
            let list = if section == LibrarySection::Downloads {
                "library-list"
            } else {
                "library-grid"
            };
            let [x, _, w, _] = ui.rect_of_key(list).unwrap();
            let [fx, _, fw, _] = ui.rect_of_key(FIELD).unwrap();
            assert!(x <= fx && x + w > fx + fw);
            assert_eq!(x + w, 382. - super::super::drag_regions::RESIZE_STRIP_HALF);
            if section == LibrarySection::Media {
                continue;
            }
            let [cx, _, cw, _] = ui.rect_of_key("live-99").unwrap();
            // The bar is 3 wide, 2 in from the list's edge.
            assert!(cx + cw <= x + w - 5., "the scrollbar is on the cards");
            let keep = ui.find_label("Keep 99.jpg").unwrap();
            let click = |ui: &mut Ui| {
                ui.input(Input::PointerMove {
                    x: keep.0,
                    y: keep.1,
                });
                ui.input(Input::PointerDown {
                    x: keep.0,
                    y: keep.1,
                });
                ui.input(Input::PointerUp {
                    x: keep.0,
                    y: keep.1,
                });
                host.take_requests()
            };
            let press = RootRequest::Library(LibraryPress::Command(99, DownloadCommand::Keep));
            assert!(
                !click(&mut ui).contains(&press),
                "a press meant for what was here before"
            );
            ui.frame_at(382., 400., 0.6);
            assert!(click(&mut ui).contains(&press));
        }
    }

    /// The line under a running download stands at how much has arrived. It
    /// used to slide away from it, and most of the time showed nothing.
    #[test]
    fn a_running_downloads_line_stands_at_what_has_arrived() {
        let (mut frame, state) = test_frame::mount(|state| {
            state.sidebar_width = 382.0.into();
            state.active_downloads = vec![DownloadRow {
                id: 99,
                filename: "a.zip".into(),
                kind: "Archive".into(),
                host: "example.com".into(),
                time_unix_sec: 0,
                icon_png: None,
                received_bytes: 75,
                total_bytes: Some(100),
                state: DownloadState::InProgress,
                actions: Default::default(),
                reason: String::new(),
            }];
        });
        frame.open_library(LibrarySection::Downloads);
        let model = LibraryModel::capture(
            frame.sidebar.library_projection().unwrap(),
            &Theme::default_dark(),
            382.,
            382.,
            400.,
        );
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &host)
        });
        ui.frame_at(382., 400., 0.);
        let [cx, _, cw, _] = ui.rect_of_key("live-99").unwrap();
        for frame in 0..30 {
            ui.frame_at(382., 400., f64::from(frame) * 0.1);
            let [x, _, w, _] = ui.rect_of_key("live-fill").unwrap();
            assert!(
                (x - cx - 11.).abs() < 0.5 && (w - 0.75 * (cw - 22.)).abs() < 1.,
                "at {frame}: {x} {w}"
            );
        }
    }

    /// Media with 200 pictures asks for those in view, once, and for others
    /// only when they are scrolled to.
    #[test]
    fn media_asks_only_for_the_pictures_in_view() {
        let (mut frame, state) = test_frame::mount(|state| {
            state.sidebar_width = 382.0.into();
            for id in 1..=200 {
                state.downloads_list.push(DownloadRow {
                    id,
                    filename: format!("photo-{id}.jpg"),
                    kind: "JPEG".into(),
                    host: "example.com".into(),
                    time_unix_sec: 0,
                    icon_png: None,
                    received_bytes: 4096,
                    total_bytes: Some(4096),
                    state: DownloadState::Complete,
                    actions: Default::default(),
                    reason: String::new(),
                });
            }
        });
        frame.open_library(LibrarySection::Media);
        let host = Host::new(state.clone(), HostBridge::for_window(state.clone()));
        let mut at = 0.0;
        let mut show = |frame: &BrowserFrame, ui: &mut Option<Ui>| {
            let model = LibraryModel::capture(
                frame.sidebar.library_projection().unwrap(),
                &Theme::default_dark(),
                382.,
                382.,
                500.,
            );
            let panel = host.clone();
            let ui = ui.get_or_insert_with(|| {
                Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &model, &panel)
                })
            });
            for _ in 0..3 {
                at += 0.02;
                ui.frame_at(382., 500., at);
            }
            let mut asked = Vec::new();
            for request in host.take_requests() {
                if let RootRequest::Library(LibraryPress::Pictures(ids)) = request {
                    asked.extend(state.borrow_mut().media_pictures.ask(&ids));
                }
            }
            asked
        };
        let mut ui = None;
        let first = show(&frame, &mut ui);
        assert!((4..=16).contains(&first.len()), "{first:?}");
        assert_eq!(first, (1..=first.len() as u32).collect::<Vec<_>>());
        // The same tiles again, now waiting: nothing new.
        assert_eq!(show(&frame, &mut None), Vec::<u32>::new());

        let ui_ref = ui.as_mut().unwrap();
        ui_ref.input(Input::PointerMove { x: 190., y: 350. });
        ui_ref.input(Input::Scroll {
            x: 190.,
            y: 350.,
            dx: 0.,
            dy: -3000.,
            precise: true,
            phase: secant::ScrollPhase::Wheel,
        });
        let later = show(&frame, &mut ui);
        assert!(!later.is_empty() && later.len() <= 30, "{later:?}");
        assert!(later.iter().all(|id| !first.contains(id)), "{later:?}");
    }

    /// A window holds a bounded number of pictures, takes only those it asked
    /// for, and forgets them all with the Library.
    #[test]
    fn media_pictures_are_bounded_and_only_the_asked_ones_are_kept() {
        use crate::state::{MEDIA_PICTURES, MediaPictures};
        let png = std::sync::Arc::new(crate::ui_types::PngImage::from_bytes(vec![1]));
        let mut pictures = MediaPictures::default();
        assert_eq!(pictures.ask(&[1, 2]), [1, 2]);
        assert_eq!(pictures.ask(&[2, 3]), [3]);
        assert!(!pictures.answer(vec![(9, png.clone())]));
        assert_eq!(pictures.of(9), MediaPicture::Unasked);
        assert!(pictures.answer(vec![(2, png)]));
        assert!(matches!(pictures.of(2), MediaPicture::Ready(_)));
        assert_eq!(pictures.of(1), MediaPicture::Waiting);
        pictures.ask(&(100..100 + MEDIA_PICTURES as u32).collect::<Vec<_>>());
        assert_eq!(pictures.of(2), MediaPicture::Unasked);
        assert_eq!(pictures.of(100), MediaPicture::Waiting);
        assert!(pictures.forget() && !pictures.forget());
    }

    /// A tile's picture keeps its shape: a large one covers the tile and is
    /// cut evenly on both sides, a small one is whole at its own size.
    #[test]
    fn a_tile_never_squeezes_its_picture() {
        for (w, h) in [
            (384, 256),
            (360, 300),
            (300, 300),
            (40, 24),
            (600, 60),
            (20, 500),
        ] {
            let bitmap = Bitmap::from_rgba(w, h, vec![255; (w * h * 4) as usize]).unwrap();
            let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |_| {
                tile_picture(&bitmap, 160., 110.)
            });
            ui.frame_at(160., 110., 0.);
            let picture = ui
                .scene()
                .prims
                .iter()
                .find_map(|prim| match prim {
                    secant::scene::Prim::Picture(picture) => Some(picture.clone()),
                    _ => None,
                })
                .expect("a picture");
            let [x, y, width, height] = picture.dest;
            assert!(
                (width / height - w as f32 / h as f32).abs() < 0.03 * w as f32 / h as f32,
                "{w}x{h}: {:?}",
                picture.dest
            );
            assert!(
                (x + width / 2. - 80.).abs() < 0.6 && (y + height / 2. - 55.).abs() < 0.6,
                "{w}x{h}: {:?}",
                picture.dest
            );
            if w >= 160 && h >= 110 {
                assert_eq!(picture.rect, [0., 0., 160., 110.]);
                assert!(width >= 159.9 && height >= 109.9);
            } else {
                assert!(
                    width <= 160.1 && height <= 110.1 && width <= w as f32 + 0.1,
                    "{w}x{h}: {:?}",
                    picture.dest
                );
            }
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
            snapshot(
                &mut gpu,
                &ui,
                (382., 300.),
                &format!("library-plain-{name}"),
            );
            let (x, y) = ui
                .find_label("Actions for Tangent-Nightly-202612191424 (2).dmg")
                .unwrap();
            ui.input(Input::PointerMove { x, y });
            ui.frame_at(382., 300., 0.31);
            ui.frame_at(382., 300., 0.51);
            snapshot(
                &mut gpu,
                &ui,
                (382., 300.),
                &format!("library-actions-{name}"),
            );
            let (x, y) = ui.find_label("Media").unwrap();
            ui.input(Input::PointerMove { x, y });
            ui.frame_at(382., 300., 0.52);
            ui.frame_at(382., 300., 0.72);
            snapshot(&mut gpu, &ui, (382., 300.), &format!("library-over-{name}"));
        }
    }
}
