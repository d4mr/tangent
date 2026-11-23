//! The History browse panel drawn by Secant: the palette's
//! sibling at its measure, with a search field, day-grouped visit rows with
//! query match highlighting, hover-revealed delete, and a dismiss scrim.
//!
//! `HistoryPanelView` (`history.rs`) stays the authority on open/closing state,
//! search query, armed selection and host events; every press, edit and key
//! routes back through [`HistoryPress`].

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant::text::Span;
use secant::vector::{Icon, Path};
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph};

use super::history::{HISTORY_LABEL, HISTORY_SEARCH_PLACEHOLDER, HISTORY_SHOW_MORE, HistoryItem, HistoryPress, HistoryProjection};
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use crate::theme::Theme;

/// The panel's key: the overlay publishes its rect as panel glass.
pub(crate) const PANEL: &str = "history-panel";
/// The search field's key: the overlay focuses it on each fresh opening.
pub(crate) const FIELD: &str = "history-search";
/// Corner radius of the History glass panel (matches `PALETTE_RADIUS`).
pub(crate) const PANEL_RADIUS: f32 = 10.0;

const TOP: f32 = 96.0;
const MAX_H: f32 = 480.0;
const SEARCH_H: f32 = 46.0;
const FOOTER_H: f32 = 28.0;
/// The list's cap: the panel's, less the search row, the footer and the two
/// hairlines between them. The panel is as tall as its content up to
/// [`MAX_H`], so the list is sized by its rows and scrolls past this.
const MAX_LIST_H: f32 = MAX_H - SEARCH_H - FOOTER_H - 2.0;
const ROW_H: f32 = 34.0;
const TEXT: f32 = crate::components::MENU_ROW_TEXT;

/// Everything the History panel needs for one frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryModel {
    pub history: HistoryProjection,
    pub overlay: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub accent: Hsla,
    pub divider: Hsla,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub radius_md: f32,
    pub caption: f32,
    pub row_text: f32,
    pub url_text: f32,
}

impl HistoryModel {
    pub(crate) fn capture(history: HistoryProjection, theme: &Theme) -> Self {
        Self {
            history,
            overlay: theme.overlay,
            hover: theme.surface_hover,
            active: theme.surface_active,
            accent: theme.accent,
            divider: theme.border,
            xs: theme.space.xs.into(),
            sm: theme.space.sm.into(),
            md: theme.space.md.into(),
            lg: theme.space.lg.into(),
            radius_md: theme.radius.md.into(),
            caption: theme.text.caption.into(),
            row_text: theme.text.sidebar_row.into(),
            url_text: theme.text.url_text.into(),
        }
    }
}

/// Lucide stroke glyphs for the footer hints (arrow-up, arrow-down,
/// corner-down-left), on the 24-unit box.
fn hint_glyph(which: &str) -> Icon {
    const STROKE: f32 = 1.8;
    let s = |d: &str| Path::parse(d).expect("a valid hint glyph path").stroke(STROKE);
    let shapes = match which {
        "up" => vec![s("M5 12l7-7 7 7"), s("M12 19V5")],
        "down" => vec![s("M12 5v14"), s("M19 12l-7 7-7-7")],
        _ => vec![s("M9 10l-5 5 5 5"), s("M20 4v7a4 4 0 0 1-4 4H4")],
    };
    Icon::new([0.0, 0.0, 24.0, 24.0], shapes)
}

/// Highlight ASCII case-insensitive occurrences of `query` in `title`.
fn highlighted_title(title: &str, query: &str, armed: bool, accent: Hsla) -> El {
    let base_ink = if armed { Ink::Primary } else { Ink::Quiet };
    let q = query.trim();
    if q.is_empty() {
        return text(title.to_string()).font_size(TEXT).weight(if armed { 500.0 } else { 400.0 }).ink(base_ink).truncate();
    }
    let hay = title.to_ascii_lowercase();
    let needle = q.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some(pos) = hay[offset..].find(&needle) {
        let start = offset + pos;
        let end = start + needle.len();
        if title.is_char_boundary(start) && title.is_char_boundary(end) {
            spans.push(Span::new(start..end).ink(paint(accent)).weight(600.0));
        }
        offset = end;
        if offset >= hay.len() {
            break;
        }
    }
    if spans.is_empty() {
        text(title.to_string()).font_size(TEXT).weight(if armed { 500.0 } else { 400.0 }).ink(base_ink).truncate()
    } else {
        rich_text(title.to_string(), spans).font_size(TEXT).ink(base_ink).truncate()
    }
}

/// The History dialog over a dismiss scrim, for `model`, acting through `host`.
pub(crate) fn element(cx: &mut Cx, model: &HistoryModel, host: &Rc<Host>, window_width: f32) -> El {
    let h = &model.history;
    let vis = h.visibility;
    let panel_w = (window_width * 0.45).clamp(500.0, 660.0);

    let query = cx.state(&format!("history-query-{}", h.opened), String::new);
    let (edit, submit) = (host.clone(), host.clone());
    let key = |name: &'static str| {
        let host = host.clone();
        move |_: &mut Act| host.request(RootRequest::History(HistoryPress::Key(name.to_string())))
    };
    let search_field = field(query)
        .key(FIELD)
        .grow()
        .font_size(15.0)
        .focus_ring(false)
        .placeholder(HISTORY_SEARCH_PLACEHOLDER)
        .label(HISTORY_SEARCH_PLACEHOLDER)
        .on_edit(move |_, value| edit.request(RootRequest::History(HistoryPress::Search(value.to_string()))))
        .on_submit(move |_| submit.request(RootRequest::History(HistoryPress::OpenArmed)))
        .shortcut_through("up", key("up"))
        .shortcut_through("down", key("down"));

    let search_row = row()
        .fill_width()
        .height(SEARCH_H)
        .padding_xy(model.md + model.lg, 0.0)
        .gap(model.md)
        .align(Align::Center)
        .child(icon(&glyph(Glyph::Search)).size(15.0, 15.0).ink(Ink::Faint).decorative())
        .child(search_field);

    let body = if h.items.is_empty() {
        column()
            .fill_width()
            .padding_xy(0.0, 48.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .child(
                text(if h.input.is_empty() { "Your history will appear here" } else { "No matching history" })
                    .font_size(model.row_text)
                    .ink(Ink::Faint),
            )
    } else {
        let mut list = column().key("history-list").fill_width().max_height(MAX_LIST_H).scroll().padding_xy(0.0, model.md);
        for item in &h.items {
            list = match item {
                HistoryItem::Header(label) => list.child(
                    row()
                        .fill_width()
                        .padding_sides([model.md + model.lg, model.sm, model.md + model.lg, model.xs])
                        .child(text(label.clone()).font_size(model.caption).weight(600.0).ink(Ink::Faint)),
                ),
                HistoryItem::Row { arm, url, title, host: domain, armed } => {
                    list.child(visit_row(model, host, *arm, url, title, domain, *armed))
                }
            };
        }
        if h.has_more {
            list = list.child(show_more(model, host));
        }
        list
    };

    let footer = row()
        .fill_width()
        .height(FOOTER_H)
        .padding_xy(model.md + model.lg, 0.0)
        .align(Align::Center)
        .justify(Justify::Between)
        .child(text(HISTORY_LABEL).font_size(model.caption).ink(Ink::Faint))
        .child(
            row()
                .gap(model.lg)
                .align(Align::Center)
                .child(
                    row()
                        .gap(model.sm)
                        .align(Align::Center)
                        .child(
                            row()
                                .gap(model.xs)
                                .align(Align::Center)
                                .child(icon(&hint_glyph("up")).size(11.0, 11.0).ink(Ink::Faint).decorative())
                                .child(icon(&hint_glyph("down")).size(11.0, 11.0).ink(Ink::Faint).decorative()),
                        )
                        .child(text("Select").font_size(model.caption).ink(Ink::Faint)),
                )
                .child(
                    row()
                        .gap(model.sm)
                        .align(Align::Center)
                        .child(icon(&hint_glyph("enter")).size(11.0, 11.0).ink(Ink::Faint).decorative())
                        .child(text("Open").font_size(model.caption).ink(Ink::Faint)),
                )
                .child(
                    row()
                        .gap(model.sm)
                        .align(Align::Center)
                        .child(text("esc").font_size(model.caption).ink(Ink::Faint))
                        .child(text("Close").font_size(model.caption).ink(Ink::Faint)),
                ),
        );

    let mut panel = column()
        .key(PANEL)
        .role(Role::Dialog)
        .label(HISTORY_LABEL)
        .width(panel_w)
        .max_height(MAX_H)
        .radius(PANEL_RADIUS)
        .squircle()
        .clip()
        .material(cx, secant_kit::Material::Thick)
        .elevation(cx, 4)
        .press_keeps_focus()
        .on_press_down(|_| {})
        .child(search_row)
        .child(el().fill_width().height(1.0).fill(paint(model.divider)).decorative())
        .child(body)
        .child(el().fill_width().height(1.0).fill(paint(model.divider)).decorative())
        .child(footer);

    if vis < 1.0 {
        panel = panel.opacity(vis).translate(0.0, 6.0 * (1.0 - vis));
    }
    if !h.interactive {
        panel = panel.disabled(true).pass_through();
    }

    let scrim_color = Hsla { a: model.overlay.a * vis, ..model.overlay };
    let mut scrim = el().fill_width().fill_height().fill(paint(scrim_color));
    if h.interactive {
        let close = host.clone();
        scrim = scrim.on_press_through(move |_| close.request(RootRequest::History(HistoryPress::Close)));
    } else {
        scrim = scrim.pass_through();
    }

    stack()
        .fill_width()
        .fill_height()
        .child(scrim)
        .child(
            column()
                .fill_width()
                .padding_sides([0.0, TOP, 0.0, 0.0])
                .align(Align::Center)
                .child(panel),
        )
}

/// "Show more" at the list's end, while the host holds older visits. It acts
/// as the button goes down and keeps that press, as the visit rows do: the
/// dismiss scrim under the panel must not hear it. Enter and Space press it
/// through `on_press`.
fn show_more(model: &HistoryModel, host: &Rc<Host>) -> El {
    let hover = paint(model.hover);
    let (down, keys) = (host.clone(), host.clone());
    row().fill_width().padding_xy(model.md, 0.0).child(
        row()
            .fill_width()
            .height(ROW_H)
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(model.radius_md)
            .squircle()
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(hover.clone()))
            .role(Role::Button)
            .label(HISTORY_SHOW_MORE)
            .focusable()
            .press_keeps_focus()
            .on_press_down(move |_| down.request(RootRequest::History(HistoryPress::ShowMore)))
            .on_press(move |_| keys.request(RootRequest::History(HistoryPress::ShowMore)))
            .child(text(HISTORY_SHOW_MORE).font_size(model.url_text).ink(Ink::Quiet).truncate()),
    )
}

/// One visit row: globe glyph, highlighted title, domain, and hover-revealed
/// delete button layered in a `stack` so delete keeps its own hitbox.
fn visit_row(model: &HistoryModel, host: &Rc<Host>, arm: usize, url: &str, title: &str, domain: &str, armed: bool) -> El {
    let group = format!("history-row-{arm}");
    let open_host = host.clone();
    let open_url = url.to_string();
    let arm_host = host.clone();
    let mut line = row()
        .fill_width()
        .height(ROW_H)
        .padding_xy(model.lg, 0.0)
        .gap(model.md)
        .align(Align::Center)
        .radius(model.radius_md)
        .squircle()
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(title.to_string())
        .selected(armed)
        .on_hover(move |_, over| {
            if over {
                arm_host.request(RootRequest::History(HistoryPress::Arm(arm)));
            }
        })
        .on_press_down(move |_| open_host.request(RootRequest::History(HistoryPress::Open(open_url.clone()))))
        .child(icon(&glyph(Glyph::Globe)).size(14.0, 14.0).ink(if armed { Ink::Primary } else { Ink::Faint }).decorative())
        .child(highlighted_title(title, &model.history.input, armed, model.accent))
        .child(text(domain.to_string()).font_size(model.url_text).ink(Ink::Faint).truncate().grow())
        // Room for the delete button laid over the trailing edge.
        .child(el().size(20.0, 20.0));
    if armed {
        line = line.fill(paint(model.active));
    } else {
        let hover = paint(model.hover);
        line = line.hover(move |s| s.fill(hover.clone()));
    }

    let del_host = host.clone();
    let del_url = url.to_string();
    let delete = column()
        .size(20.0, 20.0)
        .radius(model.radius_md)
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(format!("Delete {title}"))
        .opacity(0.0)
        .group_hover(&group, |s| s.opacity(1.0))
        .press_keeps_focus()
        .on_press_down(move |_| del_host.request(RootRequest::History(HistoryPress::Delete(del_url.clone()))))
        .child(icon(&glyph(Glyph::Close)).size(12.0, 12.0).ink(Ink::Faint).decorative());

    row()
        .fill_width()
        .padding_xy(model.md, 0.0)
        .child(
            stack()
                .fill_width()
                .height(ROW_H)
                .group(&group)
                .child(line)
                .child(delete.right(model.lg).top((ROW_H - 20.0) / 2.0)),
        )
}
