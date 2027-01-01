//! The History page (`tangent://history`), over its tab's pane. Search and
//! selection controls stay put as the dated groups scroll. The host owns
//! results, paging and removal.
use std::rc::Rc;

use secant::prelude::*;
use secant::text::Span;
use secant::vector::{Icon, Path};
use secant_kit::chrome::{Glyph, glyph, loader};

use super::history::{
    HISTORY_LABEL, HISTORY_PAGE_LABEL, HISTORY_SEARCH_PLACEHOLDER, HISTORY_SHOW_MORE, HistoryItem,
    HistoryPress, HistoryProjection,
};
use super::secant_about::{Craft, Weight, button_label, push_button, raised, recessed};
use super::secant_settings::{glass, page_craft, page_radii, page_rim, pane_hover, pane_press};
use super::secant_sidebar::{Host, RootRequest};
use crate::state::HistoryView;

pub(crate) const PANEL: &str = "history-page";
pub(crate) const FIELD: &str = "history-search";
/// Where the list begins, above its first heading.
const TOP: &str = "history-top";
/// The strip across the page's top that moves the window.
pub(crate) const DRAG_STRIP_KEY: &str = "history-drag";
const DRAG_STRIP: f32 = 14.0;

/// A History page and where it is: its pane, which has a bar over it in a
/// split.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryModel {
    pub history: HistoryProjection,
    pub island: [f32; 4],
    pub has_top_bar: bool,
}

/// Narrower than this, what stands side by side stands in a column: half of a
/// split in a small window.
const NARROW: f32 = 280.;

/// The list of the query `generation`.
pub(crate) fn list_key(generation: u64) -> String {
    format!("history-list-{generation}")
}

fn send(host: &Rc<Host>, press: HistoryPress) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(RootRequest::History(press.clone()))
}

/// By what the row stands for: one that visits arriving above it move keeps
/// its focus, and a press that began on it can't end on another.
pub(crate) fn row_key(id: u64) -> String {
    format!("history-row-{id:x}")
}

fn button(c: &Craft, host: &Rc<Host>, label: &str, press: HistoryPress, weight: Weight) -> El {
    push_button(c, weight, 31., button_label(label))
        .label(label)
        .focusable()
        .press_keeps_focus()
        .on_press(send(host, press))
}

fn search(cx: &mut Cx, c: &Craft, h: &HistoryProjection, host: &Rc<Host>, wide: bool) -> El {
    let query = cx.state(&format!("history-query-{}", h.field), || h.input.clone());
    let edit = host.clone();
    let rows: Vec<_> = h
        .items
        .iter()
        .filter_map(|item| match item {
            HistoryItem::Row { id, armed, .. } => Some((*id, *armed)),
            HistoryItem::Header { .. } => None,
        })
        .collect();
    let armed = rows.iter().position(|(_, armed)| *armed);
    let arrow = |step: isize, next: usize| {
        let press = send(host, HistoryPress::Arm(step));
        // Back at the first row, the whole top is in view.
        let next = if step < 0 && next == 0 {
            Some(TOP.to_owned())
        } else {
            rows.get(next.min(rows.len().saturating_sub(1)))
                .map(|(id, _)| row_key(*id))
        };
        move |act: &mut Act| {
            press(act);
            if let Some(next) = &next {
                act.scroll_to(next);
            }
        }
    };
    // One step back at a time: the picking, then the search, then the field.
    let escape = {
        let (picking, searching) = (h.selecting, !h.input.is_empty());
        let (stop, clear) = (
            send(host, HistoryPress::Escape),
            send(host, HistoryPress::Search(String::new())),
        );
        move |act: &mut Act| {
            if picking {
                stop(act);
            } else if searching {
                query.set(act, String::new());
                clear(act);
            } else {
                act.blur();
            }
        }
    };
    let input = field(query)
        .key(FIELD)
        .grow()
        .min_width(0.)
        .font_size(15.)
        .focus_ring(false)
        .placeholder(HISTORY_SEARCH_PLACEHOLDER)
        .label(HISTORY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| {
            edit.request(RootRequest::History(HistoryPress::Search(value.into())))
        })
        .on_submit(send(host, HistoryPress::OpenArmed))
        .shortcut("escape", escape)
        .shortcut(
            "up",
            arrow(-1, armed.map_or(0, |row| row.saturating_sub(1))),
        )
        .shortcut("down", arrow(1, armed.map_or(0, |row| row + 1)));
    let mut bar = row()
        .fill_width()
        .height(46.)
        .padding_xy(15., 0.)
        .gap(10.)
        .align(Align::Center)
        .radius(13.)
        .squircle()
        .fill(c.plate)
        .hairline(c.card_rim)
        .on_press(|act| act.focus_key(FIELD))
        .child(
            icon(&glyph(Glyph::Search))
                .size(18., 18.)
                .ink(Ink::Quiet)
                .decorative(),
        )
        .child(input);
    if h.input.is_empty() {
        if wide {
            bar = bar.child(
                text("⌘ F")
                    .font_size(12.)
                    .weight(500.)
                    .ink(Ink::Quiet)
                    .decorative(),
            );
        }
    } else {
        let clear = send(host, HistoryPress::Search(String::new()));
        let (hover, press) = (c.wash.hover, c.wash.press);
        bar = bar.child(
            row()
                .key("history-clear")
                .size(25., 25.)
                .radius(8.)
                .align(Align::Center)
                .justify(Justify::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label("Clear search")
                .press_keeps_focus()
                .focusable()
                .hover(move |s| s.fill(hover))
                .press_scale(0.94)
                .pressed(move |s| s.fill(press))
                .on_press(move |act| {
                    query.set(act, String::new());
                    clear(act);
                    act.focus_key(FIELD);
                })
                .child(icon(&glyph(Glyph::Close)).size(14., 14.).ink(Ink::Quiet)),
        );
    }
    bar
}

fn heading(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, width: f32) -> El {
    let title = text(HISTORY_LABEL)
        .font_size(if width < 460. { 23. } else { 30. })
        .weight(650.)
        .ink(Ink::Primary);
    let mut header = if width < NARROW && h.selecting {
        column()
            .fill_width()
            .gap(8.)
            .align(Align::Start)
            .child(title)
    } else {
        row()
            .fill_width()
            .height(40.)
            .gap(8.)
            .align(Align::Center)
            .child(title.grow())
    };
    if h.confirm.is_none() {
        if h.selecting {
            header = header.child(button(
                c,
                host,
                "Cancel",
                HistoryPress::Select,
                Weight::Quiet,
            ));
            let n = h.selected;
            let remove = button(
                c,
                host,
                &format!("Remove ({n})"),
                HistoryPress::RemoveSelected,
                Weight::Raised,
            );
            header = header.child(if n == 0 {
                remove.disabled(true).opacity(0.45)
            } else {
                remove
            });
        } else if !h.items.is_empty() {
            header = header.child(button(
                c,
                host,
                "Select",
                HistoryPress::Select,
                Weight::Quiet,
            ));
        }
    }
    header
}

/// All of history, or only the tabs that were archived.
fn views(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, width: f32) -> El {
    let wash = c.wash;
    let narrow = width < NARROW;
    let mut bar = recessed(
        if narrow {
            row().fill_width()
        } else {
            row().shrink(0.)
        }
        .padding(4.)
        .gap(2.)
        .radius(13.)
        .squircle()
        .align(Align::Center),
        c,
    )
    .role(Role::RadioGroup)
    .label("Show");
    for (view, label) in [
        (HistoryView::All, "All"),
        (HistoryView::Archived, "Archived"),
    ] {
        let chosen = view == h.view;
        let pill = row()
            .key(format!("history-view-{}", label.to_lowercase()))
            .height(38.)
            .padding_xy(if narrow { 4. } else { 14. }, 0.)
            .justify(Justify::Center)
            .radius(9.5)
            .squircle()
            .align(Align::Center)
            .role(Role::Radio)
            .label(label)
            .selected(chosen)
            .focusable()
            .press_keeps_focus()
            .child(
                text(label)
                    .font_size(13.)
                    .weight(if chosen { 600. } else { 500. })
                    .ink(if chosen { Ink::Primary } else { Ink::Quiet })
                    .decorative(),
            );
        let pill = if narrow { pill.grow() } else { pill };
        bar = bar.child(if chosen {
            raised(pill, c)
        } else {
            pill.cursor(Cursor::Pointer)
                .hover(move |s| s.fill(wash.rest))
                .press_scale(0.97)
                .pressed(move |s| s.fill(wash.hover))
                .on_press(send(host, HistoryPress::View(view)))
        });
    }
    bar
}

fn confirm(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, count: usize, width: f32) -> El {
    let label = match (h.view, count) {
        (HistoryView::All, 1) => "Remove all visits to this page?".into(),
        (HistoryView::All, _) => format!("Remove all visits to these {count} pages?"),
        (HistoryView::Archived, 1) => "Remove this tab and all visits to its pages?".into(),
        (HistoryView::Archived, _) => {
            format!("Remove these {count} tabs and all visits to their pages?")
        }
    };
    let label = text(label)
        .font_size(13.)
        .weight(550.)
        .ink(Ink::Primary)
        .wrap();
    let cancel = button(c, host, "Cancel", HistoryPress::Cancel, Weight::Quiet);
    let remove = button(c, host, "Remove", HistoryPress::Confirm, Weight::Raised);
    let bar = if width < 460. {
        // The question gets the whole width, and the answers their own line.
        let answers = if width < NARROW {
            column().align(Align::End)
        } else {
            row().align(Align::Center)
        };
        column()
            .gap(10.)
            .align(Align::End)
            .child(label.fill_width())
            .child(answers.gap(8.).child(cancel).child(remove))
    } else {
        row()
            .gap(8.)
            .align(Align::Center)
            .child(label.grow().min_width(0.))
            .child(cancel)
            .child(remove)
    };
    bar.key("history-confirm")
        .fill_width()
        .min_height(46.)
        .padding_xy(10., 8.)
        .radius(13.)
        .fill(c.plate)
}

fn highlighted(value: &str, query: &str, size: f32, ink: Ink, weight: f32) -> El {
    let q = query.trim().to_ascii_lowercase();
    let mut spans = Vec::new();
    if !q.is_empty() {
        for (i, _) in value.to_ascii_lowercase().match_indices(&q) {
            spans.push(Span::new(i..i + q.len()).ink(Ink::Accent).weight(650.));
        }
    }
    rich_text(value.to_owned(), spans)
        .font_size(size)
        .weight(weight)
        .ink(ink)
        .truncate()
}

/// Use locally available icons only. Looking at History must never contact
/// the sites it lists. Otherwise give each host a consistent initial.
fn site_mark(c: &Craft, domain: &str, png: Option<&crate::state::Png>) -> El {
    let tile = row()
        .size(32., 32.)
        .shrink(0.)
        .radius(9.)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center);
    if let Some(bitmap) = png.and_then(super::secant_favicons::bitmap) {
        return tile
            .fill(c.plate)
            .child(image(&bitmap).size(19., 19.).radius(4.));
    }
    let name = domain.strip_prefix("www.").unwrap_or(domain);
    let Some(initial) = name.chars().next() else {
        return tile
            .fill(c.plate)
            .child(icon(&glyph(Glyph::Globe)).size(16., 16.).ink(Ink::Quiet));
    };
    let hue = name
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32))
        % 360;
    let color = |light, chroma, alpha| Paint::Raw(Oklch::new(light, chroma, hue as f32), alpha);
    tile.fill(color(if c.dark { 0.74 } else { 0.50 }, 0.13, 0.16))
        .child(
            text(initial.to_uppercase().to_string())
                .font_size(15.)
                .weight(650.)
                .ink(color(if c.dark { 0.87 } else { 0.36 }, 0.09, 1.)),
        )
}

fn trash() -> Icon {
    Icon::new([0., 0., 24., 24.], vec![
        Path::parse("M3.5 6.5H20.5 M9 6V4Q9 3 10 3H14Q15 3 15 4V6 M5.5 7L6.5 19Q6.6 21 8.5 21H15.5Q17.4 21 17.5 19L18.5 7 M10 10V17 M14 10V17")
            .expect("history trash icon").stroke(1.7),
    ])
}

fn visit_row(
    c: &Craft,
    h: &HistoryProjection,
    host: &Rc<Host>,
    item: &HistoryItem,
    compact: bool,
    narrow: bool,
) -> El {
    let HistoryItem::Row {
        id,
        title,
        target,
        host: domain,
        icon: png,
        time,
        archived,
        checked,
        armed,
    } = item
    else {
        unreachable!()
    };
    let hover = pane_hover(c);
    let mut line = row()
        .key(row_key(*id))
        .fill_width()
        .height(53.)
        .padding_xy(9., 0.)
        .gap(10.)
        .align(Align::Center)
        .radius(10.)
        .squircle()
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(title.clone())
        .selected(if h.selecting { *checked } else { *armed })
        .focusable()
        .press_keeps_focus()
        .on_press(send(host, HistoryPress::Open(target.clone())));
    if let Some(archived) = archived {
        line = line.description(archived.clone());
    }
    if h.selecting {
        let mut box_mark = row()
            .size(16., 16.)
            .radius(5.)
            .hairline(c.wash.rim)
            .align(Align::Center)
            .justify(Justify::Center);
        if *checked {
            box_mark = box_mark
                .fill(c.plate)
                .child(icon(&glyph(Glyph::Check)).size(14., 14.).ink(Ink::Accent));
        }
        line = line.child(box_mark);
    }
    if !compact {
        line = line.child(site_mark(c, domain, png.as_ref()).decorative());
    }
    let label = domain.strip_prefix("www.").unwrap_or(domain);
    let mut labels = column().grow().min_width(0.).gap(2.).child(highlighted(
        title,
        &h.input,
        13.5,
        Ink::Primary,
        510.,
    ));
    let site = (!label.is_empty()).then(|| highlighted(label, &h.input, 12., Ink::Quiet, 400.));
    if narrow {
        // No room beside the title: what tells its visits apart goes below.
        let when = archived.as_ref().unwrap_or(time);
        labels = labels.child(text(when.clone()).font_size(12.).ink(Ink::Quiet).truncate());
    } else if let Some(archived) = archived {
        // The site gives way first: when the tab went is what the mark is for.
        labels = labels.child(
            row()
                .fill_width()
                .min_width(0.)
                .gap(6.)
                .align(Align::Center)
                .children(site.map(|site| site.min_width(0.)))
                .child(
                    row()
                        .shrink(0.)
                        .height(17.)
                        .padding_xy(6., 0.)
                        .radius(5.)
                        .align(Align::Center)
                        .fill(c.wash.rest)
                        .child(
                            text(archived.clone())
                                .font_size(11.)
                                .weight(500.)
                                .ink(Ink::Quiet),
                        )
                        .decorative(),
                ),
        );
    } else {
        labels = labels.children(site);
    }
    line = line.child(labels);
    if !narrow {
        line = line.child(text(time.clone()).font_size(12.).ink(Ink::Quiet));
    }
    if !h.selecting {
        let (wash, press) = (c.wash.hover, c.wash.press);
        line = line.child(
            row()
                .key(format!("history-delete-{id:x}"))
                .size(29., 29.)
                .radius(8.)
                .align(Align::Center)
                .justify(Justify::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(format!("Delete {title}"))
                .focusable()
                .press_keeps_focus()
                .local_states()
                .hover(move |s| s.fill(wash))
                .press_scale(0.94)
                .pressed(move |s| s.fill(press))
                .on_press(send(host, HistoryPress::Delete(target.key.clone())))
                .child(icon(&trash()).size(15., 15.).ink(Ink::Quiet)),
        );
    }
    let press = pane_press(c);
    let line = line.pressed(move |s| s.fill(press));
    if *checked || *armed {
        line.fill(c.glaze.row_selected)
    } else {
        line.hover(move |s| s.fill(hover))
    }
}

pub(crate) fn element(cx: &mut Cx, model: &HistoryModel, host: &Rc<Host>) -> El {
    let h = &model.history;
    let c = page_craft(cx.theme());
    let [x, y, page_width, page_height] = model.island;
    let compact = page_width < 540.;
    let two_columns = page_width >= 850.;
    let width = (page_width - if compact { 28. } else { 80. }).clamp(1., 938.);
    let mut header = column()
        .width(width)
        .gap(18.)
        .child(heading(&c, h, host, width));
    header = header.child(match h.confirm {
        Some(count) => confirm(&c, h, host, count, width),
        None if compact => column()
            .fill_width()
            .gap(10.)
            .align(Align::Start)
            .child(search(cx, &c, h, host, false))
            .child(views(&c, h, host, width)),
        None => row()
            .fill_width()
            .gap(10.)
            .align(Align::Center)
            .child(search(cx, &c, h, host, true).grow().min_width(0.))
            .child(views(&c, h, host, width)),
    });
    if h.selecting && h.confirm.is_none() {
        let all = h
            .items
            .iter()
            .all(|item| !matches!(item, HistoryItem::Row { checked: false, .. }));
        let toggle = if all {
            "Deselect all"
        } else {
            "Select all shown"
        };
        let line = if width < NARROW {
            column().align(Align::Start)
        } else {
            row().align(Align::Center)
        };
        header = header.child(
            line.fill_width()
                .gap(12.)
                .child(button(
                    &c,
                    host,
                    toggle,
                    HistoryPress::ToggleAll,
                    Weight::Quiet,
                ))
                .child(
                    text(match h.view {
                        HistoryView::All => "Selections include all visits to each address.",
                        HistoryView::Archived => {
                            "Removing a tab also removes all visits to its pages."
                        }
                    })
                    .grow()
                    .min_width(0.)
                    .wrap()
                    .font_size(12.)
                    .ink(Ink::Quiet),
                ),
        );
    }
    let list_key = list_key(h.generation);
    if let Some(at_top) = cx.scroll_edges(&list_key).map(|edges| !edges.before)
        && at_top != h.following
    {
        host.request(RootRequest::History(HistoryPress::Follow(at_top)));
    }
    let mut list = column()
        .key(list_key.clone())
        .fill_width()
        .grow()
        .min_height(0.)
        .padding_xy(0., 20.)
        .align(Align::Center)
        .gap(22.)
        .scroll()
        .scroll_from(h.scrolled.0.get())
        .child(el().key(TOP).top(0.).left(0.).size(1., 1.).decorative());
    let mut remaining = h.items.as_slice();
    while let Some((HistoryItem::Header { day, date }, rest)) = remaining.split_first() {
        let n = rest
            .iter()
            .take_while(|row| matches!(row, HistoryItem::Row { .. }))
            .count();
        let (rows, tail) = rest.split_at(n);
        remaining = tail;
        let mut group = if two_columns {
            row().gap(20.)
        } else {
            column().gap(10.)
        };
        let date_cell = if two_columns {
            column().width(149.).gap(4.).padding_xy(0., 11.)
        } else {
            row().fill_width().gap(9.).align(Align::Center)
        };
        group = group.width(width).shrink(0.).child(
            date_cell
                .child(
                    text(day.clone())
                        .font_size(15.)
                        .weight(620.)
                        .ink(Ink::Primary),
                )
                .child(
                    text(date.clone())
                        .font_size(12.)
                        .ink(Ink::Quiet)
                        .min_width(0.)
                        .truncate(),
                ),
        );
        let visits = if two_columns {
            column().grow().min_width(0.)
        } else {
            column().fill_width()
        };
        let card = glass(visits.radius(15.).squircle().padding(5.), &c).children(
            rows.iter()
                .map(|item| visit_row(&c, h, host, item, compact, width < NARROW)),
        );
        list = list.child(group.child(card));
    }
    if h.loading {
        list = list.child(row().padding_xy(0., 20.).child(loader(19.)));
    } else if h.items.is_empty() {
        list = list.child(
            column()
                .align(Align::Center)
                .gap(13.)
                .padding_xy(0., 54.)
                .child(icon(&glyph(Glyph::History)).size(34., 34.).ink(Ink::Quiet))
                .child(
                    text(h.empty.title)
                        .font_size(17.)
                        .weight(550.)
                        .ink(Ink::Primary),
                )
                .children(h.empty.body.map(|body| {
                    text(body)
                        .font_size(13.)
                        .ink(Ink::Quiet)
                        .wrap()
                        .text_align(TextAlign::Center)
                        .max_width(300.)
                })),
        );
    } else if h.has_more {
        list = list.child(button(
            &c,
            host,
            HISTORY_SHOW_MORE,
            HistoryPress::ShowMore,
            Weight::Quiet,
        ));
    }
    let radii = page_radii(model.has_top_bar);
    let rim = el()
        .key("rim")
        .inset(0.0)
        .radii(radii)
        .squircle()
        .border_place(BorderPlace::Inside)
        .decorative()
        .pass_through();
    let rim = if model.has_top_bar {
        rim.hairline_sides(
            [false, true, true, true],
            if c.dark {
                Paint::white(0.05)
            } else {
                Paint::white(0.45)
            },
        )
    } else {
        rim.hairline(page_rim(c.dark))
    };
    let drag = (!model.has_top_bar).then(|| {
        el().key(DRAG_STRIP_KEY)
            .left(0.0)
            .top(0.0)
            .right(0.0)
            .height(DRAG_STRIP)
            .window_drag()
    });
    column()
        .key(PANEL)
        .left(x)
        .top(y)
        .size(page_width, page_height)
        .radii(radii)
        .squircle()
        .clip()
        .fill(Paint::Clear)
        .role(Role::Group)
        .label(HISTORY_PAGE_LABEL)
        .page_keys(list_key)
        .align(Align::Center)
        .child(el().fill_width().height(if compact { 18. } else { 28. }))
        .child(header)
        .child(if h.confirm.is_some() {
            list.disabled(true).opacity(0.55)
        } else {
            list
        })
        .child(rim)
        .children(drag)
}
