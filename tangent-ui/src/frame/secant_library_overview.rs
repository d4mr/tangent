//! Library · Spaces: the kit's overview over the facts of
//! `library_overview.rs`. The columns and what a press means are the
//! app's; the reveal, the keyboard cursor and the drag's light are the
//! kit's. What it asks goes to the root's one overview gateway.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use secant::prelude::*;
use secant::theme::Theme;
use secant_kit::chrome::{OverviewPick, overview_column, overview_row, spaces_overview};

use super::library::LibraryPress;
use super::library_overview::{OverviewColumnProjection, OverviewEvent, OverviewItem, OverviewProjection};
use super::secant_sidebar::{Host, RootRequest};
use crate::state::Png;

/// The kit's stage: its key is the rect the overview claims from the page.
pub(crate) const STAGE: &str = "overview";

/// The row a press in `column` picked; a folder has none.
fn picked(column: &OverviewColumnProjection, pick: Option<OverviewPick>) -> Option<OverviewItem> {
    let index = match pick? {
        OverviewPick::Saved(row) => row,
        OverviewPick::Tab(tab) => column.saved_count + tab,
    };
    column.rows.get(index)?.item.clone()
}

/// Decoded favicons by the host's PNG, kept for the rows on screen.
type Favicons = Rc<RefCell<HashMap<usize, (Png, Option<Bitmap>)>>>;

fn favicon(cache: &Favicons, png: &Png) -> Option<Bitmap> {
    let key = std::sync::Arc::as_ptr(png) as usize;
    let mut cache = cache.borrow_mut();
    if let Some((held, bitmap)) = cache.get(&key)
        && std::sync::Arc::ptr_eq(held, png)
    {
        return bitmap.clone();
    }
    let bitmap = Bitmap::from_png(png.bytes()).map_err(|error| log::warn!("overview favicon did not decode: {error}")).ok();
    cache.insert(key, (png.clone(), bitmap.clone()));
    bitmap
}

/// The overview at `width` by `height` (the window's), from the rail's edge.
pub(crate) fn element(cx: &mut Cx, model: &OverviewProjection, host: &Rc<Host>, width: f32, height: f32) -> El {
    let stage = Theme::resolve(model.stage);
    let columns = Rc::new(model.columns.clone());
    let favicons: Favicons = cx.state("overview-favicons", || Favicons::default()).get(cx);
    {
        let live: Vec<_> = columns.iter().flat_map(|column| &column.rows).filter_map(|row| row.favicon.as_ref()).map(std::sync::Arc::as_ptr).collect();
        favicons.borrow_mut().retain(|_, (png, _)| live.contains(&std::sync::Arc::as_ptr(png)));
    }
    let mut overview = spaces_overview(&stage, "spaces-overview")
        .open(model.wanted)
        .area((width - LIBRARY_RAIL_W).max(0.0), height)
        .from_width((model.panel_width - LIBRARY_RAIL_W).max(0.0));
    for spec in columns.iter() {
        let theme = Theme::resolve(spec.theme);
        let mut column = overview_column(&theme, spec.name.clone()).profile(spec.profile.clone()).current(spec.current);
        if let Some(icon) = &spec.icon {
            column = column.icon(icon.clone());
        }
        for (index, entry) in spec.rows.iter().enumerate() {
            let mut row = overview_row(entry.title.clone()).folder(entry.folder).active(entry.active);
            if let Some(bitmap) = entry.favicon.as_ref().and_then(|png| favicon(&favicons, png)) {
                row = row.favicon(&bitmap);
            }
            column = if index < spec.saved_count { column.saved(row) } else { column.tab(row) };
        }
        overview = overview.column(column);
    }
    let ask = |event: OverviewEvent, host: &Rc<Host>| host.request(RootRequest::Overview(event));
    let (go, go_columns) = (host.clone(), columns.clone());
    let (moved, moved_columns) = (host.clone(), columns);
    let (new_space, close) = (host.clone(), host.clone());
    overview
        .on_go(move |_, index, pick| {
            if let Some(column) = go_columns.get(index) {
                ask(OverviewEvent::Go { space: column.id, item: picked(column, pick) }, &go);
            }
        })
        .on_move(move |_, from, tab, to| {
            let (Some(column), Some(target)) = (moved_columns.get(from), moved_columns.get(to)) else {
                return;
            };
            if let Some(OverviewItem::Tab(tab)) = picked(column, Some(OverviewPick::Tab(tab))) {
                ask(OverviewEvent::MoveTab { target: tab, space: target.id }, &moved);
            }
        })
        .on_new_space(move |_| ask(OverviewEvent::NewSpace, &new_space))
        .on_close(move |_| close.request(RootRequest::Library(LibraryPress::Key("escape".to_string(), false))))
        .build(cx)
        .left(LIBRARY_RAIL_W)
        .top(0.0)
        // A press on the stage leaves the keyboard where it is.
        .press_keeps_focus()
}
