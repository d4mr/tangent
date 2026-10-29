//! Library · Spaces: every space at once, as a row of full-height columns
//! tinted with each space's own colours, over the whole window.
//!
//! The overview is a root-level layer ([`SpacesOverview`], a child entity),
//! drawn ABOVE the page. The page itself never moves or resizes (a relayout
//! of a live page to make room would be slow and visibly reflow it); the
//! layer's opaque stage grows over it from the Library's rail on a spring
//! and draws back the same way, so switching sections mid-flight turns the
//! motion around with its momentum. While it covers the page the layer
//! claims that rect for input (the owned-surface claim cell).
//!
//! Columns show what the sidebar shows for that space — favourites, saved
//! rows, open tabs — in the space's colours. Pressing a row goes to it;
//! pressing a column's header goes to the space. A tab dragged onto another
//! column moves there when both spaces share a profile; a column of another
//! profile refuses the drop and says why (a page cannot change profiles).
//!
//! Keyboard: ←→ pick a column, ↑↓ a row in it, Enter goes, ⎋ closes.

use super::anim::{LAYOUT_SPRING, Spring};
use super::*;
use crate::state::{LibrarySection, SavedTarget, Space, TabTarget};
use gpui::{Bounds, Pixels, Point};
use uuid::Uuid;

/// What the overview asks of its parent frame.
pub(super) enum OverviewEvent {
    /// Go to `space` and show `item` there, then close the Library.
    Go { space: Uuid, item: Option<OverviewItem> },
    /// Move a live tab to another space of its profile.
    MoveTab { target: TabTarget, space: Uuid },
}

impl gpui::EventEmitter<OverviewEvent> for SpacesOverview {}

/// A row the overview can open.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum OverviewItem {
    Tab(TabTarget),
    Saved(SavedTarget),
}

pub(super) struct SpacesOverview {
    state: Rc<RefCell<WindowState>>,
    theme: Rc<RefCell<Theme>>,
    /// The owned-surface claim cell: while the stage covers the page its rect
    /// is claimed through the same probe the surface cards use.
    surfaces_ui: Rc<RefCell<surfaces::SurfacesUi>>,
    /// 0 = hidden behind the rail's edge, 1 = covering the window.
    reveal: Spring,
    /// Where `reveal` is headed.
    reveal_target: f32,
    /// Ticks `reveal`, the columns' dealing-out, and the drag ghost.
    clock: AnimClock,
    /// When the columns last began dealing out.
    dealt_at: Option<std::time::Instant>,
    /// Keyboard cursor: (column, row); row 0 is the column's header.
    cursor: Option<(usize, usize)>,
    /// The space the user picked: it stays while the others fade first.
    picked: Option<Uuid>,
    drag: Option<TabDrag>,
    /// Column rects from the last paint, for the drag's hit test.
    column_bounds: ColumnBounds,
    scroll: gpui::ScrollHandle,
}

/// A press on a tab row, and the drag it becomes past a few pixels.
struct TabDrag {
    target: TabTarget,
    from_space: Uuid,
    profile: String,
    title: String,
    favicon: Option<crate::state::Png>,
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    active: bool,
}

/// Pointer travel before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.0;
const COLUMN_GAP: f32 = 10.0;
const COLUMN_RADIUS: f32 = 14.0;
const ROW_H: f32 = 30.0;

impl SpacesOverview {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        surfaces_ui: Rc<RefCell<surfaces::SurfacesUi>>,
    ) -> Self {
        SpacesOverview {
            state,
            theme,
            surfaces_ui,
            reveal: Spring::at(0.0),
            reveal_target: 0.0,
            clock: AnimClock::new(),
            dealt_at: None,
            cursor: None,
            picked: None,
            drag: None,
            column_bounds: Rc::new(RefCell::new(Vec::new())),
            scroll: gpui::ScrollHandle::new(),
        }
    }

    /// Whether any of the overview is on screen.
    pub(super) fn is_visible(&self) -> bool {
        self.reveal.value() > 0.0 || self.reveal_target > 0.0
    }

    /// The Library is open on Spaces and not closing.
    fn wanted(&self) -> bool {
        self.state.borrow().library.as_ref().is_some_and(|lib| {
            lib.section == LibrarySection::Spaces && lib.closing.is_none()
        })
    }

    /// Follow the Library: aim the spring, and deal the columns out afresh
    /// whenever the stage starts from hidden.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let target = if self.wanted() { 1.0 } else { 0.0 };
        if target == self.reveal_target {
            return;
        }
        if target > 0.0 {
            if self.reveal.value() <= 0.0 {
                self.dealt_at = Some(std::time::Instant::now());
                self.picked = None;
                self.cursor = None;
                self.scroll = gpui::ScrollHandle::new();
            }
        } else {
            self.drag = None;
        }
        self.reveal.set_target(target);
        self.reveal_target = target;
        self.clock.stamp(cx);
        self.clock.ensure_running(cx, |view| {
            let reduced = view.clock.reduced();
            let moving = view.reveal.step(std::time::Instant::now(), LAYOUT_SPRING.rest(0.002), reduced);
            let dealing = view.dealt_at.is_some_and(|at| {
                !reduced && at.elapsed().as_secs_f32() * 1000.0 < 600.0
            });
            moving || dealing
        });
    }

    /// The spaces in rail order with what each column lists, read once.
    fn columns(&self) -> Vec<ColumnData> {
        let state = self.state.borrow();
        let active_tab = state.active_tab_id.clone();
        state
            .presented_spaces()
            .into_iter()
            .map(|space| {
                let mut favorites: Vec<&crate::state::SavedTab> = state
                    .saved_tabs
                    .iter()
                    .filter(|saved| saved.space_id() == space.id && saved.is_favorite)
                    .collect();
                favorites.sort_by_key(|saved| saved.favorite_index);
                let favorites = favorites
                    .into_iter()
                    .map(|saved| Entry {
                        title: saved.title.clone(),
                        favicon: saved.favicon_png.clone(),
                        item: Some(OverviewItem::Saved(saved.target())),
                        drag: None,
                        folder: false,
                        active: crate::state::saved_row_is_active(saved, active_tab.as_ref()),
                    })
                    .collect();
                let mut rows: Vec<Entry> = if state.seal.refuses_durable() {
                    Vec::new()
                } else {
                    state
                        .visible_saved_rows(space.id)
                        .into_iter()
                        .filter(|row| row.depth == 0)
                        .map(|row| {
                            let saved = &state.saved_tabs[row.index];
                            Entry {
                                title: saved.title.clone(),
                                favicon: saved.favicon_png.clone(),
                                item: (!row.is_folder)
                                    .then(|| OverviewItem::Saved(saved.target())),
                                drag: None,
                                folder: row.is_folder,
                                active: crate::state::saved_row_is_active(
                                    saved,
                                    active_tab.as_ref(),
                                ),
                            }
                        })
                        .collect()
                };
                let saved_count = rows.len();
                rows.extend(state.today_tabs(space.id).map(|tab| Entry {
                    title: if tab.title.is_empty() {
                        tab.url.clone()
                    } else {
                        tab.title.clone()
                    },
                    favicon: tab.favicon_png.clone(),
                    item: Some(OverviewItem::Tab(tab.key.clone())),
                    drag: Some(tab.key.clone()),
                    folder: false,
                    active: active_tab.as_ref() == Some(&tab.key),
                }));
                ColumnData {
                    current: state.active_space_id == Some(space.id),
                    space,
                    favorites,
                    rows,
                    saved_count,
                }
            })
            .collect()
    }

    /// Keystrokes while the overview has the Library's keys.
    pub(super) fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let columns = self.columns();
        if columns.is_empty() {
            return;
        }
        let current_col = columns.iter().position(|c| c.current).unwrap_or(0);
        let (col, row) = self.cursor.unwrap_or((current_col, 0));
        let fresh = self.cursor.is_none();
        let rows_in = |c: usize| columns.get(c).map_or(0, |c| c.rows.len());
        let next = match event.keystroke.key.as_str() {
            _ if fresh && matches!(event.keystroke.key.as_str(), "left" | "right" | "up" | "down") => {
                (col, 0)
            }
            "right" => {
                let c = (col + 1).min(columns.len() - 1);
                (c, row.min(rows_in(c)))
            }
            "left" => {
                let c = col.saturating_sub(1);
                (c, row.min(rows_in(c)))
            }
            "down" => (col, (row + 1).min(rows_in(col))),
            "up" => (col, row.saturating_sub(1)),
            "enter" => {
                if let Some(column) = columns.get(col) {
                    let item = row
                        .checked_sub(1)
                        .and_then(|r| column.rows.get(r))
                        .and_then(|entry| entry.item.clone());
                    self.go(column.space.id, item, cx);
                }
                return;
            }
            _ => return,
        };
        self.cursor = Some(next);
        if next.0 != col || fresh {
            self.scroll.scroll_to_item(next.0);
        }
        cx.notify();
    }

    fn go(&mut self, space: Uuid, item: Option<OverviewItem>, cx: &mut Context<Self>) {
        self.picked = Some(space);
        self.drag = None;
        cx.emit(OverviewEvent::Go { space, item });
    }

    fn pointer_moved(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        drag.pointer = position;
        if !drag.active {
            let d = position - drag.origin;
            if f32::from(d.x).hypot(f32::from(d.y)) < DRAG_THRESHOLD {
                return;
            }
            drag.active = true;
        }
        cx.notify();
    }

    fn pointer_released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.active {
            // A press that never travelled: a click on the row.
            self.go(drag.from_space, Some(OverviewItem::Tab(drag.target)), cx);
            return;
        }
        let over = self.column_at(drag.pointer);
        let columns = self.columns();
        if let Some(space) = over.filter(|space| *space != drag.from_space)
            && let Some(column) = columns.iter().find(|c| c.space.id == space)
            && column.space.profile_id == drag.profile
        {
            cx.emit(OverviewEvent::MoveTab {
                target: drag.target,
                space,
            });
        }
        cx.notify();
    }

    fn column_at(&self, point: Point<Pixels>) -> Option<Uuid> {
        self.column_bounds
            .borrow()
            .iter()
            .find(|(_, bounds)| bounds.contains(&point))
            .map(|(id, _)| *id)
    }
}

/// Each column's painted rect, written by its paint probe.
type ColumnBounds = Rc<RefCell<Vec<(Uuid, Bounds<Pixels>)>>>;

struct ColumnData {
    space: Space,
    current: bool,
    favorites: Vec<Entry>,
    /// Saved rows (the first `saved_count`), then open tabs.
    rows: Vec<Entry>,
    saved_count: usize,
}

struct Entry {
    title: String,
    favicon: Option<crate::state::Png>,
    item: Option<OverviewItem>,
    /// A live tab: draggable to another space.
    drag: Option<TabTarget>,
    folder: bool,
    active: bool,
}

impl Render for SpacesOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(cx);
        let p = self.reveal.value();
        if p <= 0.0 && self.reveal_target <= 0.0 {
            self.column_bounds.borrow_mut().clear();
            return div().into_any_element();
        }
        let theme = self.theme.borrow().clone();
        let viewport = window.viewport_size();
        let (win_w, win_h) = (f32::from(viewport.width), f32::from(viewport.height));
        let (panel_w, sidebar_w, active_theme) = {
            let state = self.state.borrow();
            let active = state
                .active_space_id
                .and_then(|id| state.presented_space(id))
                .map(|space| space.theme)
                .unwrap_or_default();
            (
                f32::from(state.effective_sidebar_width()),
                f32::from(state.sidebar_width),
                active,
            )
        };
        let left = library::LIBRARY_RAIL_W;
        let full_w = (win_w - left).max(0.0);
        // The stage's right edge travels from the panel's edge to the
        // window's: it grows out of the Library itself.
        let start_w = (panel_w - left).max(0.0);
        let visible_w = start_w + (full_w - start_w) * p.max(0.0);
        let column_w = sidebar_w.clamp(232.0, 288.0);
        let top = library::TRAFFIC_LIGHTS_CLEAR;
        let dealt_ms = self
            .dealt_at
            .map_or(f32::INFINITY, |at| at.elapsed().as_secs_f32() * 1000.0);
        let reduced = self.clock.reduced();
        let stage = opaque(&active_theme);

        let columns = self.columns();
        let drag_over = self
            .drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| self.column_at(d.pointer));
        let drag_profile = self.drag.as_ref().filter(|d| d.active).map(|d| d.profile.clone());
        let drag_from = self.drag.as_ref().map(|d| d.from_space);
        let cursor = self.cursor;
        let picked = self.picked;
        let bounds_cell = self.column_bounds.clone();
        bounds_cell.borrow_mut().clear();

        let column_elements: Vec<gpui::AnyElement> = columns
            .iter()
            .enumerate()
            .map(|(ci, column)| {
                // Dealt out from the rail, 30ms apart, ease-out.
                let dealt = if reduced {
                    1.0
                } else {
                    eased_out_cubic((dealt_ms - ci as f32 * 30.0) / 300.0)
                };
                // On the way out, the columns not picked go first.
                let leaving = if picked.is_some_and(|id| id != column.space.id) {
                    p.clamp(0.0, 1.0).powi(3)
                } else {
                    1.0
                };
                let target_state = match (drag_over, &drag_profile) {
                    (Some(over), Some(profile)) if over == column.space.id && Some(over) != drag_from => {
                        if *profile == column.space.profile_id {
                            DropState::Accepts
                        } else {
                            DropState::Refuses
                        }
                    }
                    _ => DropState::None,
                };
                let cursor_row = cursor.filter(|(c, _)| *c == ci).map(|(_, r)| r);
                self.render_column(
                    column,
                    column_w,
                    top,
                    win_h,
                    dealt * leaving,
                    24.0 * (1.0 - dealt),
                    target_state,
                    cursor_row,
                    bounds_cell.clone(),
                    cx,
                )
            })
            .collect();

        let ghost = self.drag.as_ref().filter(|d| d.active).map(|d| {
            let refused = matches!(
                (drag_over, &drag_profile),
                (Some(over), Some(profile)) if over != d.from_space
                    && columns.iter().any(|c| c.space.id == over && c.space.profile_id != *profile)
            );
            drag_ghost(d, refused, &theme)
        });

        div()
            .id("spaces-overview")
            .absolute()
            .top_0()
            .left(px(left))
            .w(px(visible_w))
            .h(px(win_h))
            .overflow_hidden()
            .opacity((p / 0.35).clamp(0.0, 1.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                this.pointer_moved(e.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.pointer_released(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            // The stage: the active space's frame, opaque (the page is
            // under it), with its grain, so the seam at the rail vanishes.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(-left))
                    .w(px(win_w))
                    .h(px(win_h))
                    .flex()
                    .flex_col()
                    .children(super::frame_fill_children(&stage, px(0.0), px(win_h), px(win_h)))
                    .when(stage.grain > 0.0, |el| el.child(components::grain_overlay(&stage))),
            )
            // The stage recedes behind the columns, darkening in from the
            // rail's edge so the seam stays invisible: the active space's
            // own column then floats on it instead of vanishing into it.
            .child({
                let depth = if stage.appearance.is_dark() { 0.5 } else { 0.16 };
                let ramp = (140.0 / full_w.max(1.0)).min(1.0);
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(full_w))
                    .h(px(win_h))
                    .bg(gpui::linear_gradient(
                        90.0,
                        gpui::linear_color_stop(gpui::black().opacity(0.0), 0.0),
                        gpui::linear_color_stop(gpui::black().opacity(depth), ramp),
                    ))
            })
            .child(
                div()
                    .id("spaces-overview-strip")
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(full_w))
                    .h(px(win_h))
                    .flex()
                    .gap(px(COLUMN_GAP))
                    .pt(px(top))
                    .pb(px(12.0))
                    .pr(px(12.0))
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(column_elements),
            )
            .children(ghost.map(|g| {
                let pointer = self.drag.as_ref().map(|d| d.pointer).unwrap_or_default();
                div()
                    .absolute()
                    .left(pointer.x - px(left) + px(10.0))
                    .top(pointer.y + px(8.0))
                    .child(g)
            }))
            // Claim the covered page for input (painted before the
            // surface layer's claim assembler, which reads this frame).
            .child(surfaces::card_probe(self.surfaces_ui.clone()))
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum DropState {
    None,
    Accepts,
    Refuses,
}

impl SpacesOverview {
    /// One space's column: its frame gradient slice, header, favourites,
    /// saved rows, a hairline, open tabs.
    #[allow(clippy::too_many_arguments)]
    fn render_column(
        &self,
        column: &ColumnData,
        width: f32,
        top: f32,
        win_h: f32,
        alpha: f32,
        shift: f32,
        drop: DropState,
        cursor_row: Option<usize>,
        bounds_cell: ColumnBounds,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let space = &column.space;
        let space_id = space.id;
        let t = opaque(&space.theme);
        let icon = if space.icon.trim().is_empty() {
            crate::space_icon::default_emoji(&space.id).to_string()
        } else {
            space.icon.clone()
        };
        let count = column.rows.len() - column.saved_count;
        let header_armed = cursor_row == Some(0);
        let ring = match drop {
            DropState::Accepts => Some(t.accent),
            DropState::Refuses => Some(t.text_muted),
            DropState::None if column.current => Some(t.accent.opacity(0.75)),
            DropState::None => None,
        };

        let header = div()
            .id(ElementId::Name(format!("ov-head-{space_id}").into()))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(44.0))
            .mx(px(6.0))
            .mt(px(6.0))
            .px(px(8.0))
            .rounded(px(9.0))
            .cursor_pointer()
            .when(header_armed, |h| h.bg(t.surface_active))
            .hover(|s| s.bg(t.surface_hover))
            .active(|s| s.bg(t.surface_active))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.go(space_id, None, cx);
                }),
            )
            .child(crate::space_icon::render(&icon, px(16.0), t.text_primary))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(space.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(t.text_muted)
                    .child(if count == 1 {
                        "1 tab".to_string()
                    } else {
                        format!("{count} tabs")
                    }),
            );

        let favorites = (!column.favorites.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .px(px(12.0))
                .pt(px(4.0))
                .pb(px(8.0))
                .children(column.favorites.iter().enumerate().map(|(fi, entry)| {
                    let item = entry.item.clone();
                    div()
                        .id(ElementId::Name(format!("ov-fav-{space_id}-{fi}").into()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(40.0))
                        .h(px(34.0))
                        .rounded(px(9.0))
                        .bg(t.tile_bg)
                        .when(entry.active, |tile| tile.border_1().border_color(t.border_strong))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.surface_hover))
                        .active(|s| s.bg(t.surface_active))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.go(space_id, item.clone(), cx);
                            }),
                        )
                        .child(favicon(entry.favicon.clone(), false, 16.0, &t))
                }))
        });

        let rows = column.rows.iter().enumerate().map(|(ri, entry)| {
            let armed = cursor_row == Some(ri + 1);
            let item = entry.item.clone();
            let drag_target = entry.drag.clone();
            let title = entry.title.clone();
            let icon = entry.favicon.clone();
            let profile = space.profile_id.clone();
            let mut row = div()
                .id(ElementId::Name(format!("ov-row-{space_id}-{ri}").into()))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(ROW_H))
                .mx(px(6.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(if entry.active {
                    t.ink(crate::theme::InkRole::RowTitleActive)
                } else {
                    t.ink(crate::theme::InkRole::RowTitleInactive)
                })
                .when(entry.active || armed, |r| r.bg(t.surface_active))
                .when(!entry.active && !armed, |r| {
                    r.hover(|s| s.bg(t.surface_hover))
                        .active(|s| s.bg(t.surface_active))
                });
            row = match drag_target {
                // A live tab: press arms a drag; release without travel is
                // the click (pointer_released).
                Some(target) => row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag = Some(TabDrag {
                            target: target.clone(),
                            from_space: space_id,
                            profile: profile.clone(),
                            title: title.clone(),
                            favicon: icon.clone(),
                            origin: e.position,
                            pointer: e.position,
                            active: false,
                        });
                    }),
                ),
                None => row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.go(space_id, item.clone(), cx);
                    }),
                ),
            };
            row.child(if entry.folder {
                crate::icons::space_icon("folder-open", px(15.0), t.text_secondary).into_any_element()
            } else {
                favicon(entry.favicon.clone(), false, 15.0, &t)
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(entry.title.clone()),
            )
            .into_any_element()
        });
        let divider = (column.saved_count > 0 && column.rows.len() > column.saved_count).then(|| {
            div()
                .flex_none()
                .h(px(1.0))
                .mx(px(14.0))
                .my(px(6.0))
                .bg(t.border)
        });
        let mut list: Vec<gpui::AnyElement> = rows.collect();
        if let Some(divider) = divider {
            list.insert(column.saved_count, divider.into_any_element());
        }
        let empty = column.rows.is_empty() && column.favorites.is_empty();

        div()
            .id(ElementId::Name(format!("ov-col-{space_id}").into()))
            .relative()
            .left(px(shift))
            .opacity(alpha)
            .flex_none()
            .w(px(width))
            .h_full()
            .rounded(px(COLUMN_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(t.border)
            .shadow(column_shadow())
            // Its slice of the space's own window gradient: each column is
            // that space's sidebar, as it would look.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .children(super::frame_fill_children(
                        &t,
                        px(top),
                        px(win_h - 12.0),
                        px(win_h),
                    )),
            )
            .when(t.grain > 0.0, |el| el.child(components::grain_overlay(&t)))
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .text_color(t.text_primary)
                    .child(header)
                    .children(favorites)
                    .child(
                        div()
                            .id(ElementId::Name(format!("ov-list-{space_id}").into()))
                            .flex_1()
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .pb(px(10.0))
                            .overflow_y_scroll()
                            .children(list)
                            .when(empty, |l| {
                                l.child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pb(px(44.0))
                                        .text_size(px(11.5))
                                        .text_color(t.text_muted)
                                        .child("Nothing open here"),
                                )
                            }),
                    ),
            )
            .when(drop == DropState::Accepts, |el| {
                el.child(div().absolute().inset_0().bg(t.surface_hover))
            })
            .when(drop == DropState::Refuses, |el| {
                el.child(refusal_veil(&t, &space.name))
            })
            .children(ring.map(|ring| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(COLUMN_RADIUS))
                    .border_2()
                    .border_color(ring)
            }))
            // Record the column's painted rect for the drag hit test.
            .child(
                gpui::canvas(
                    move |bounds, _, _| bounds_cell.borrow_mut().push((space_id, bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

/// A space's theme with its glass removed: the overview stands over the page
/// and must hide it, so it paints each frame colour at full strength.
fn opaque(space: &crate::theme::SpaceTheme) -> Theme {
    let mut solid = space.clone();
    solid.translucency = 0.0;
    Theme::resolve(&solid)
}

fn favicon(png: Option<crate::state::Png>, _active: bool, size: f32, t: &Theme) -> gpui::AnyElement {
    match png {
        Some(png) => img(png).size(px(size)).rounded(px(3.0)).into_any_element(),
        None => crate::icons::icon(crate::icons::GLOBE, px(size - 1.0), t.text_muted).into_any_element(),
    }
}

/// Layered elevation for a column: a crisp contact edge and a soft lift.
fn column_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow {
            color: gpui::black().opacity(0.16),
            offset: gpui::point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        },
        gpui::BoxShadow {
            color: gpui::black().opacity(0.20),
            offset: gpui::point(px(0.0), px(12.0)),
            blur_radius: px(32.0),
            spread_radius: px(-8.0),
            inset: false,
        },
        // A lit top edge: the column is a slab standing on the stage.
        gpui::BoxShadow {
            color: gpui::white().opacity(0.07),
            offset: gpui::point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        },
    ]
}

/// Over a column that cannot take the dragged tab: why not.
fn refusal_veil(t: &Theme, name: &str) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .px(px(24.0))
        .bg(t.frame_base.opacity(0.82))
        .child(crate::icons::icon(crate::icons::LOCK, px(18.0), t.text_secondary))
        .child(
            div()
                .text_center()
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(t.text_primary)
                .child(format!("{name} uses another profile")),
        )
        .child(
            div()
                .text_center()
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(t.text_secondary)
                .child("A page can’t change profiles; it would lose its sign-ins."),
        )
}

/// The tab under the pointer while it is dragged.
fn drag_ghost(drag: &TabDrag, refused: bool, theme: &Theme) -> impl IntoElement {
    let mut shadows = column_shadow();
    shadows.push(gpui::BoxShadow {
        color: gpui::white().opacity(0.08),
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(1.0),
        inset: true,
    });
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .max_w(px(240.0))
        .px(px(10.0))
        .rounded(px(9.0))
        .bg(theme.palette_bg)
        .shadow(shadows)
        .opacity(if refused { 0.6 } else { 1.0 })
        .text_size(px(12.5))
        .text_color(theme.text_primary)
        .child(favicon(drag.favicon.clone(), false, 15.0, theme))
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(drag.title.clone()),
        )
}
