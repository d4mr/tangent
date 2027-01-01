//! A full-window history page. Search and selection controls stay put as the
//! dated groups scroll. The host owns results, paging and removal.
use std::rc::Rc;

use secant::prelude::*;
use secant::text::Span;
use secant::vector::{Icon, Path};
use secant_kit::chrome::{Glyph, frame_gradient, glyph, loader};

use super::history::{HISTORY_LABEL, HISTORY_SEARCH_PLACEHOLDER, HISTORY_SHOW_MORE, HistoryItem, HistoryPress, HistoryProjection};
use super::secant_about::{Craft, Weight, button_label, push_button, raised, recessed};
use crate::state::HistoryView;
use super::secant_settings::{glass, page_craft, pane_hover, pane_press};
use super::secant_sidebar::{Host, RootRequest};

pub(crate) const PANEL: &str = "history-page";
pub(crate) const FIELD: &str = "history-search";
/// Where the list begins, above its first heading.
const TOP: &str = "history-top";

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
        .label(label).focusable().press_keeps_focus().on_press(send(host, press))
}

fn search(cx: &mut Cx, c: &Craft, h: &HistoryProjection, host: &Rc<Host>, wide: bool) -> El {
    let query = cx.state(&format!("history-query-{}", h.opened), || h.input.clone());
    let edit = host.clone();
    let rows: Vec<_> = h.items.iter().filter_map(|item| match item {
        HistoryItem::Row { id, armed, .. } => Some((*id, *armed)),
        HistoryItem::Header { .. } => None,
    }).collect();
    let armed = rows.iter().position(|(_, armed)| *armed);
    let arrow = |key: &'static str, next: usize| {
        let press = send(host, HistoryPress::Key(key.into()));
        // Back at the first row, the whole top is in view.
        let next = if key == "up" && next == 0 {
            Some(TOP.to_owned())
        } else {
            rows.get(next.min(rows.len().saturating_sub(1))).map(|(id, _)| row_key(*id))
        };
        move |act: &mut Act| {
            press(act);
            if let Some(next) = &next {
                act.scroll_to(next);
            }
        }
    };
    let input = field(query)
        .key(FIELD)
        .grow().min_width(0.)
        .font_size(15.)
        .focus_ring(false)
        .placeholder(HISTORY_SEARCH_PLACEHOLDER)
        .label(HISTORY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| edit.request(RootRequest::History(HistoryPress::Search(value.into()))))
        .on_submit(send(host, HistoryPress::OpenArmed))
        .shortcut_through("up", arrow("up", armed.map_or(0, |row| row.saturating_sub(1))))
        .shortcut_through("down", arrow("down", armed.map_or(0, |row| row + 1)));
    let mut bar = row().fill_width().height(46.).padding_xy(15., 0.).gap(10.)
        .align(Align::Center).radius(13.).squircle().fill(c.plate).hairline(c.card_rim)
        .on_press(|act| act.focus_key(FIELD))
        .child(icon(&glyph(Glyph::Search)).size(18., 18.).ink(Ink::Quiet).decorative())
        .child(input);
    if h.input.is_empty() {
        if wide {
            bar = bar.child(text("⌘ F").font_size(12.).weight(500.).ink(Ink::Quiet).decorative());
        }
    } else {
        let clear = send(host, HistoryPress::Search(String::new()));
        let (hover, press) = (c.wash.hover, c.wash.press);
        bar = bar.child(row().key("history-clear").size(25., 25.).radius(8.)
            .align(Align::Center).justify(Justify::Center).cursor(Cursor::Pointer)
            .role(Role::Button).label("Clear search").press_keeps_focus().focusable()
            .hover(move |s| s.fill(hover)).press_scale(0.94).pressed(move |s| s.fill(press)).on_press(move |act| {
                query.set(act, String::new());
                clear(act);
                act.focus_key(FIELD);
            }).child(icon(&glyph(Glyph::Close)).size(14., 14.).ink(Ink::Quiet)));
    }
    bar
}

fn heading(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, width: f32) -> El {
    let mut header = row().fill_width().height(40.).gap(8.).align(Align::Center)
        .child(text(HISTORY_LABEL).font_size(if width < 460. { 23. } else { 30. }).weight(650.).ink(Ink::Primary).grow());
    if h.confirm.is_none() {
        if h.selecting {
            header = header.child(button(c, host, "Cancel", HistoryPress::Select, Weight::Quiet));
            let n = h.selected;
            let remove = button(c, host, &format!("Remove ({n})"), HistoryPress::RemoveSelected, Weight::Raised);
            header = header.child(if n == 0 { remove.disabled(true).opacity(0.45) } else { remove });
        } else {
            if !h.items.is_empty() {
                header = header.child(button(c, host, "Select", HistoryPress::Select, Weight::Quiet));
            }
            header = header.child(button(c, host, "Done", HistoryPress::Close, Weight::Raised));
        }
    }
    header
}

/// All of history, or only the tabs that were archived.
fn views(c: &Craft, h: &HistoryProjection, host: &Rc<Host>) -> El {
    let wash = c.wash;
    let mut bar = recessed(row().shrink(0.).padding(4.).gap(2.).radius(13.).squircle().align(Align::Center), c)
        .role(Role::RadioGroup).label("Show");
    for (view, label) in [(HistoryView::All, "All"), (HistoryView::Archived, "Archived")] {
        let chosen = view == h.view;
        let pill = row().key(format!("history-view-{}", label.to_lowercase()))
            .height(38.).padding_xy(14., 0.).radius(9.5).squircle().align(Align::Center)
            .role(Role::Radio).label(label).selected(chosen).focusable().press_keeps_focus()
            .child(text(label).font_size(13.).weight(if chosen { 600. } else { 500. })
                .ink(if chosen { Ink::Primary } else { Ink::Quiet }).decorative());
        bar = bar.child(if chosen {
            raised(pill, c)
        } else {
            pill.cursor(Cursor::Pointer).hover(move |s| s.fill(wash.rest))
                .press_scale(0.97).pressed(move |s| s.fill(wash.hover))
                .on_press(send(host, HistoryPress::View(view)))
        });
    }
    bar
}

fn confirm(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, count: usize) -> El {
    let label = match (h.view, count) {
        (HistoryView::All, 1) => "Remove all visits to this page?".into(),
        (HistoryView::All, _) => format!("Remove all visits to these {count} pages?"),
        (HistoryView::Archived, 1) => "Remove this tab and all visits to its pages?".into(),
        (HistoryView::Archived, _) => format!("Remove these {count} tabs and all visits to their pages?"),
    };
    row().key("history-confirm").fill_width().min_height(46.).padding_xy(8., 6.).gap(8.)
        .radius(13.).fill(c.plate).align(Align::Center)
        .child(text(label).font_size(13.).weight(550.).ink(Ink::Primary).grow().min_width(0.).wrap())
        .child(button(c, host, "Cancel", HistoryPress::Cancel, Weight::Quiet))
        .child(button(c, host, "Remove", HistoryPress::Confirm, Weight::Raised))
}

fn highlighted(value: &str, query: &str, size: f32, ink: Ink, weight: f32) -> El {
    let q = query.trim().to_ascii_lowercase();
    let mut spans = Vec::new();
    if !q.is_empty() {
        for (i, _) in value.to_ascii_lowercase().match_indices(&q) {
            spans.push(Span::new(i..i + q.len()).ink(Ink::Accent).weight(650.));
        }
    }
    rich_text(value.to_owned(), spans).font_size(size).weight(weight).ink(ink).truncate()
}

/// Use locally available icons only. Looking at History must never contact
/// the sites it lists. Otherwise give each host a consistent initial.
fn site_mark(c: &Craft, domain: &str, png: Option<&crate::state::Png>) -> El {
    let tile = row().size(32., 32.).shrink(0.).radius(9.).squircle().align(Align::Center).justify(Justify::Center);
    if let Some(bitmap) = png.and_then(super::secant_favicons::bitmap) {
        return tile.fill(c.plate).child(image(&bitmap).size(19., 19.).radius(4.));
    }
    let name = domain.strip_prefix("www.").unwrap_or(domain);
    let Some(initial) = name.chars().next() else {
        return tile.fill(c.plate).child(icon(&glyph(Glyph::Globe)).size(16., 16.).ink(Ink::Quiet));
    };
    let hue = name.bytes().fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32)) % 360;
    let color = |light, chroma, alpha| Paint::Raw(Oklch::new(light, chroma, hue as f32), alpha);
    tile.fill(color(if c.dark { 0.74 } else { 0.50 }, 0.13, 0.16))
        .child(text(initial.to_uppercase().to_string()).font_size(15.).weight(650.)
            .ink(color(if c.dark { 0.87 } else { 0.36 }, 0.09, 1.)))
}

fn trash() -> Icon {
    Icon::new([0., 0., 24., 24.], vec![
        Path::parse("M3.5 6.5H20.5 M9 6V4Q9 3 10 3H14Q15 3 15 4V6 M5.5 7L6.5 19Q6.6 21 8.5 21H15.5Q17.4 21 17.5 19L18.5 7 M10 10V17 M14 10V17")
            .expect("history trash icon").stroke(1.7),
    ])
}

fn visit_row(c: &Craft, h: &HistoryProjection, host: &Rc<Host>, item: &HistoryItem, compact: bool) -> El {
    let HistoryItem::Row { id, title, target, host: domain, icon: png, time, archived, checked, armed } = item else { unreachable!() };
    let hover = pane_hover(c);
    let mut line = row().key(row_key(*id)).fill_width().height(53.)
        .padding_xy(9., 0.).gap(10.).align(Align::Center).radius(10.).squircle()
        .cursor(Cursor::Pointer).role(Role::Button).label(title.clone())
        .selected(if h.selecting { *checked } else { *armed })
        .focusable().press_keeps_focus().on_press(send(host, HistoryPress::Open(target.clone())));
    if let Some(archived) = archived {
        line = line.description(archived.clone());
    }
    if h.selecting {
        let mut box_mark = row().size(16., 16.).radius(5.).hairline(c.wash.rim)
            .align(Align::Center).justify(Justify::Center);
        if *checked {
            box_mark = box_mark.fill(c.plate).child(icon(&glyph(Glyph::Check)).size(14., 14.).ink(Ink::Accent));
        }
        line = line.child(box_mark);
    }
    if !compact {
        line = line.child(site_mark(c, domain, png.as_ref()).decorative());
    }
    let label = domain.strip_prefix("www.").unwrap_or(domain);
    let mut labels = column().grow().min_width(0.).gap(2.)
        .child(highlighted(title, &h.input, 13.5, Ink::Primary, 510.));
    let site = (!label.is_empty()).then(|| highlighted(label, &h.input, 12., Ink::Quiet, 400.));
    if let Some(archived) = archived {
        // The site gives way first: when the tab went is what the mark is for.
        labels = labels.child(row().fill_width().min_width(0.).gap(6.).align(Align::Center)
            .children(site.map(|site| site.min_width(0.)))
            .child(row().shrink(0.).height(17.).padding_xy(6., 0.).radius(5.).align(Align::Center).fill(c.wash.rest)
                .child(text(archived.clone()).font_size(11.).weight(500.).ink(Ink::Quiet)).decorative()));
    } else {
        labels = labels.children(site);
    }
    line = line.child(labels).child(text(time.clone()).font_size(12.).ink(Ink::Quiet));
    if !h.selecting {
        let (wash, press) = (c.wash.hover, c.wash.press);
        line = line.child(row().key(format!("history-delete-{id:x}")).size(29., 29.).radius(8.)
            .align(Align::Center).justify(Justify::Center).cursor(Cursor::Pointer)
            .role(Role::Button).label(format!("Delete {title}")).focusable().press_keeps_focus()
            .local_states().hover(move |s| s.fill(wash))
            .press_scale(0.94).pressed(move |s| s.fill(press))
            .on_press(send(host, HistoryPress::Delete(target.key.clone())))
            .child(icon(&trash()).size(15., 15.).ink(Ink::Quiet)));
    }
    let press = pane_press(c);
    let line = line.pressed(move |s| s.fill(press));
    if *checked || *armed { line.fill(c.glaze.row_selected) } else { line.hover(move |s| s.fill(hover)) }
}

pub(crate) fn element(cx: &mut Cx, h: &HistoryProjection, host: &Rc<Host>, window_width: f32) -> El {
    let c = page_craft(cx.theme());
    let compact = window_width < 540.;
    let two_columns = window_width >= 850.;
    let width = (window_width - if compact { 28. } else { 80. }).clamp(1., 938.);
    let mut header = column().width(width).gap(18.)
        .child(heading(&c, h, host, width));
    header = header.child(match h.confirm {
        Some(count) => confirm(&c, h, host, count),
        None if compact => column().fill_width().gap(10.).align(Align::Start)
            .child(search(cx, &c, h, host, false)).child(views(&c, h, host)),
        None => row().fill_width().gap(10.).align(Align::Center)
            .child(search(cx, &c, h, host, true).grow().min_width(0.)).child(views(&c, h, host)),
    });
    if h.selecting && h.confirm.is_none() {
        let all = h.items.iter().all(|item| !matches!(item, HistoryItem::Row { checked: false, .. }));
        let toggle = if all { "Deselect all" } else { "Select all shown" };
        header = header.child(row().fill_width().align(Align::Center).gap(12.)
            .child(button(&c, host, toggle, HistoryPress::ToggleAll, Weight::Quiet))
            .child(text(match h.view {
                HistoryView::All => "Selections include all visits to each address.",
                HistoryView::Archived => "Removing a tab also removes all visits to its pages.",
            }).grow().wrap().font_size(12.).ink(Ink::Quiet)));
    }
    let list_key = format!("history-list-{}", h.generation);
    let at_top = !cx.scroll_edges(&list_key).unwrap_or_default().before;
    if h.interactive && at_top != h.following {
        host.request(RootRequest::History(HistoryPress::Follow(at_top)));
    }
    let mut list = column().key(list_key).fill_width().grow().min_height(0.)
        .padding_xy(0., 20.).align(Align::Center).gap(22.).scroll()
        .child(el().key(TOP).top(0.).left(0.).size(1., 1.).decorative());
    let mut remaining = h.items.as_slice();
    while let Some((HistoryItem::Header { day, date }, rest)) = remaining.split_first() {
        let n = rest.iter().take_while(|row| matches!(row, HistoryItem::Row { .. })).count();
        let (rows, tail) = rest.split_at(n);
        remaining = tail;
        let mut group = if two_columns { row().gap(20.) } else { column().gap(10.) };
        let date_cell = if two_columns {
            column().width(149.).gap(4.).padding_xy(0., 11.)
        } else {
            row().fill_width().gap(9.).align(Align::Center)
        };
        group = group.width(width).shrink(0.).child(date_cell
            .child(text(day.clone()).font_size(15.).weight(620.).ink(Ink::Primary))
            .child(text(date.clone()).font_size(12.).ink(Ink::Quiet)));
        let visits = if two_columns { column().grow().min_width(0.) } else { column().fill_width() };
        let card = glass(visits.radius(15.).squircle().padding(5.), &c)
            .children(rows.iter().map(|item| visit_row(&c, h, host, item, compact)));
        list = list.child(group.child(card));
    }
    if h.loading {
        list = list.child(row().padding_xy(0., 20.).child(loader(19.)));
    } else if h.items.is_empty() {
        list = list.child(column().align(Align::Center).gap(13.).padding_xy(0., 54.)
            .child(icon(&glyph(Glyph::History)).size(34., 34.).ink(Ink::Quiet))
            .child(text(h.empty.title).font_size(17.).weight(550.).ink(Ink::Primary))
            .children(h.empty.body.map(|body| text(body).font_size(13.).ink(Ink::Quiet)
                .wrap().text_align(TextAlign::Center).max_width(300.))));
    } else if h.has_more {
        list = list.child(button(&c, host, HISTORY_SHOW_MORE, HistoryPress::ShowMore, Weight::Quiet));
    }
    let mut page = column().key(PANEL).fill_width().fill_height().align(Align::Center)
        .role(Role::Dialog).label(HISTORY_LABEL).focus_scope().press_keeps_focus()
        .fill(frame_gradient(&*cx, 1.0)).clip().on_press(|_| {})
        .shortcut("cmd-f", |act| act.focus_key(FIELD))
        .child(el().fill_width().height(if compact { 38. } else { 48. }).window_drag())
        .child(header)
        .child(if h.confirm.is_some() { list.disabled(true).opacity(0.55) } else { list });
    if h.visibility < 1. { page = page.opacity(h.visibility); }
    if !h.interactive { page = page.disabled(true).pass_through(); }
    page
}
