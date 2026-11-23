//! Library · Spaces: every space at once, as a row of full-height columns
//! tinted with each space's own colours, over the whole window.
//!
//! The overview is a root-level layer ([`SpacesOverview`], a child entity),
//! drawn ABOVE the page. The page itself never moves or resizes (a relayout
//! of a live page to make room would be slow and visibly reflow it); the
//! layer's opaque stage grows over it from the Library's rail on the shared
//! spring and draws back the same way, so switching sections mid-flight
//! turns the motion around with its momentum. While it covers the page the
//! layer claims that rect for input (the owned-surface claim cell).
//!
//! Columns show what the sidebar shows for that space — favourites, saved
//! rows, open tabs — in the space's colours. Pressing a row goes to it;
//! pressing a column's header goes to the space. A tab dragged onto another
//! column of its profile moves there; any other column simply doesn't light
//! (a page cannot change profiles).
//!
//! Keyboard: ←→ pick a column, ↑↓ a row in it, Enter goes, ⎋ closes.

use super::anim::{LAYOUT_SPRING, Spring, SpringConfig};
use super::*;
use crate::state::{LibrarySection, SavedTarget, Space, TabTarget};
use gpui::{Bounds, Pixels, Point};
use uuid::Uuid;

/// What the overview asks of its parent frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OverviewEvent {
    /// Go to `space` and show `item` there, then close the Library.
    Go { space: Uuid, item: Option<OverviewItem> },
    /// Move a live tab to another space of its profile.
    MoveTab { target: TabTarget, space: Uuid },
    /// Start the create-space draft (the bottom bar's + path).
    NewSpace,
}

impl gpui::EventEmitter<OverviewEvent> for SpacesOverview {}

/// A row the overview can open.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OverviewItem {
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
    clock: AnimClock,
    /// Keyboard cursor: (column, row); row 0 is the column's header.
    cursor: Option<(usize, usize)>,
    drag: Option<TabDrag>,
    /// Column rects from the last paint, for the drag's hit test.
    column_bounds: ColumnBounds,
    scroll: gpui::ScrollHandle,
}

/// A press on a tab row, and the drag it becomes past a few pixels.
#[derive(Clone)]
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

/// Each column's painted rect, written by its paint probe.
type ColumnBounds = Rc<RefCell<Vec<(Uuid, Bounds<Pixels>)>>>;

/// The stage's accessible name.
pub(super) const OVERVIEW_LABEL: &str = "Spaces";

/// Pointer travel before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 4.0;
const COLUMN_GAP: f32 = 12.0;
/// The strip's leading pad: with the rail plate's own inset it makes the
/// plate-to-column gap one `COLUMN_GAP`.
const STRIP_PAD: f32 = COLUMN_GAP - library::RAIL_INSET;
const COLUMN_RADIUS: f32 = 14.0;
/// The width one `components::grain_overlay` grid covers (6 tiles of 100pt).
const GRAIN_SPAN: f32 = 600.0;
/// The space header's height: a sidebar row plus the grid's 8.
const HEADER_H: f32 = 36.0;
/// `reveal` is a 0..1 fraction, so it rests much closer in than pixels do.
const REVEAL_SPRING: SpringConfig = SpringConfig { rest: 0.002, ..LAYOUT_SPRING };

struct ColumnData {
    space: Space,
    current: bool,
    /// Favourites and saved rows (the first `saved_count`), then open tabs.
    rows: Vec<Entry>,
    saved_count: usize,
}

struct Entry {
    title: String,
    favicon: Option<crate::state::Png>,
    item: Option<OverviewItem>,
    folder: bool,
    active: bool,
}

/// The overview as a chrome draws it: while it is wanted or still leaving.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewProjection {
    /// It grows in (or draws back).
    pub wanted: bool,
    /// The Library's arrows and Enter are the overview's now.
    pub takes_keys: bool,
    /// The panel's width: where the stage's right edge starts.
    pub panel_width: f32,
    /// The active space's theme, opaque: the stage.
    pub stage: secant::theme::ThemeSpec,
    pub columns: Vec<OverviewColumnProjection>,
}

#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewColumnProjection {
    pub id: Uuid,
    pub name: String,
    /// An emoji; none for a Phosphor icon (the kit draws text marks only).
    pub icon: Option<String>,
    pub profile: String,
    pub current: bool,
    pub theme: secant::theme::ThemeSpec,
    /// Favourites and saved rows (the first `saved_count`), then open tabs.
    pub rows: Vec<OverviewRowProjection>,
    pub saved_count: usize,
}

#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewRowProjection {
    pub title: String,
    pub favicon: Option<crate::state::Png>,
    pub item: Option<OverviewItem>,
    pub folder: bool,
    pub active: bool,
}

/// A space's icon value, its default face when it has none.
fn column_icon(space: &Space) -> String {
    if space.icon.trim().is_empty() {
        crate::space_icon::default_emoji(&space.id).to_string()
    } else {
        space.icon.clone()
    }
}

impl SpacesOverview {
    /// The overview for the root. `keys`: the Library has the keyboard.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn projection(&self, keys: bool) -> Option<OverviewProjection> {
        let (wanted, stage, panel_width) = {
            let state = self.state.borrow();
            let wanted = state.library.as_ref().is_some_and(|lib| lib.section == LibrarySection::Spaces && lib.closing.is_none());
            let active = state.active_space_id.and_then(|id| state.presented_space(id)).map(|space| space.theme).unwrap_or_default();
            (wanted, super::secant_overlay::theme_spec(&opaque(&active)), f32::from(state.effective_sidebar_width()))
        };
        if !wanted && !self.is_visible() {
            return None;
        }
        let columns = self
            .columns()
            .into_iter()
            .map(|column| {
                let icon = column_icon(&column.space);
                let icon = matches!(crate::space_icon::parse(&icon), crate::space_icon::SpaceIconValue::Emoji(_)).then_some(icon);
                OverviewColumnProjection {
                    id: column.space.id,
                    name: column.space.name.clone(),
                    icon,
                    profile: column.space.profile_id.clone(),
                    current: column.current,
                    theme: super::secant_overlay::theme_spec(&opaque(&column.space.theme)),
                    saved_count: column.saved_count,
                    rows: column
                        .rows
                        .into_iter()
                        .map(|row| OverviewRowProjection { title: row.title, favicon: row.favicon, item: row.item, folder: row.folder, active: row.active })
                        .collect(),
                }
            })
            .collect();
        Some(OverviewProjection { wanted, takes_keys: keys && wanted, panel_width, stage, columns })
    }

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
            cursor: None,
            drag: None,
            column_bounds: Rc::new(RefCell::new(Vec::new())),
            scroll: gpui::ScrollHandle::new(),
        }
    }

    /// Whether any of the overview is on screen.
    pub(super) fn is_visible(&self) -> bool {
        self.reveal.value() > 0.0 || self.reveal_target > 0.0
    }

    /// The stage's opacity: it is fully in by a third of the reveal.
    pub(super) fn stage_opacity(&self) -> f32 {
        (self.reveal.value() / 0.35).clamp(0.0, 1.0)
    }

    /// Follow the Library: aim the spring at the stage's wanted state, and
    /// start each visit from a fresh cursor and scroll.
    pub(super) fn follow(&mut self, cx: &mut Context<Self>) {
        let wanted = self.state.borrow().library.as_ref().is_some_and(|lib| {
            lib.section == LibrarySection::Spaces && lib.closing.is_none()
        });
        let target = if wanted { 1.0 } else { 0.0 };
        if target == self.reveal_target {
            return;
        }
        if wanted && self.reveal.value() <= 0.0 {
            self.cursor = None;
            self.scroll = gpui::ScrollHandle::new();
        }
        if !wanted {
            self.drag = None;
        }
        self.reveal_target = target;
        // Reduce Motion: the first frame shows the end state.
        if cx.reduce_motion() {
            self.reveal = Spring::at(target);
            return;
        }
        self.reveal.set_target(target);
        self.clock.start(cx, |view| {
            let reduced = view.clock.reduced();
            view.reveal.step(std::time::Instant::now(), REVEAL_SPRING, reduced)
        });
    }

    /// The spaces in rail order with what each column lists, read once.
    fn columns(&self) -> Vec<ColumnData> {
        let state = self.state.borrow();
        let active_tab = state.active_tab_id.as_ref();
        let saved_entry = |saved: &crate::state::SavedTab, folder: bool| Entry {
            title: saved.title.clone(),
            favicon: saved.favicon_png.clone(),
            item: (!folder).then(|| OverviewItem::Saved(saved.target())),
            folder,
            active: crate::state::saved_row_is_active(saved, active_tab),
        };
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
                let mut rows: Vec<Entry> = favorites.into_iter().map(|s| saved_entry(s, false)).collect();
                if !state.seal.refuses_durable() {
                    rows.extend(
                        state
                            .visible_saved_rows(space.id)
                            .into_iter()
                            .filter(|row| row.depth == 0)
                            .map(|row| saved_entry(&state.saved_tabs[row.index], row.is_folder)),
                    );
                }
                let saved_count = rows.len();
                rows.extend(state.today_tabs(space.id).map(|tab| Entry {
                    title: if tab.title.is_empty() { tab.url.clone() } else { tab.title.clone() },
                    favicon: tab.favicon_png.clone(),
                    item: Some(OverviewItem::Tab(tab.key.clone())),
                    folder: false,
                    active: active_tab == Some(&tab.key),
                }));
                ColumnData {
                    current: state.active_space_id == Some(space.id),
                    space,
                    rows,
                    saved_count,
                }
            })
            .collect()
    }

    /// Keystrokes while the overview has the Library's keys. The first
    /// arrow lands on the current space's header.
    pub(super) fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let columns = self.columns();
        let key = event.keystroke.key.as_str();
        let rows_in = |c: usize| columns.get(c).map_or(0, |c| c.rows.len());
        let home = (columns.iter().position(|c| c.current).unwrap_or(0), 0);
        let next = match (self.cursor, key) {
            (_, "enter") => {
                let (col, row) = self.cursor.unwrap_or(home);
                match columns.get(col) {
                    Some(column) => {
                        let item = row.checked_sub(1).and_then(|r| column.rows.get(r)?.item.clone());
                        self.go(column.space.id, item, cx);
                    }
                    None => cx.emit(OverviewEvent::NewSpace),
                }
                return;
            }
            (None, "left" | "right" | "up" | "down") => home,
            (Some((col, row)), "right") => {
                let c = (col + 1).min(columns.len());
                (c, row.min(rows_in(c)))
            }
            (Some((col, row)), "left") => (col.saturating_sub(1), row.min(rows_in(col.saturating_sub(1)))),
            (Some((col, row)), "down") => (col, (row + 1).min(rows_in(col))),
            (Some((col, row)), "up") => (col, row.saturating_sub(1)),
            _ => return,
        };
        if self.cursor.is_none_or(|(col, _)| col != next.0) {
            self.scroll.scroll_to_item(next.0);
        }
        self.cursor = Some(next);
        cx.notify();
    }

    fn go(&mut self, space: Uuid, item: Option<OverviewItem>, cx: &mut Context<Self>) {
        self.drag = None;
        cx.emit(OverviewEvent::Go { space, item });
    }

    fn pointer_moved(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        drag.pointer = position;
        let d = position - drag.origin;
        if drag.active || f32::from(d.x).hypot(f32::from(d.y)) >= DRAG_THRESHOLD {
            drag.active = true;
            cx.notify();
        }
    }

    fn pointer_released(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.active {
            // A press that never travelled: a click on the row.
            self.go(drag.from_space, Some(OverviewItem::Tab(drag.target)), cx);
        } else if let Some(space) = self.drop_target(&drag) {
            cx.emit(OverviewEvent::MoveTab { target: drag.target, space });
        }
        cx.notify();
    }

    /// The column a dragged tab would move to: another space of its own
    /// profile, under the pointer.
    fn drop_target(&self, drag: &TabDrag) -> Option<Uuid> {
        let over = self
            .column_bounds
            .borrow()
            .iter()
            .find(|(_, b)| (b.left()..b.right()).contains(&drag.pointer.x))
            .map(|(id, _)| *id)?;
        let state = self.state.borrow();
        state
            .presented_space(over)
            .filter(|space| over != drag.from_space && space.profile_id == drag.profile)
            .map(|space| space.id)
    }
}

impl Render for SpacesOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(cx);
        let p = self.reveal.value();
        if !self.is_visible() {
            self.column_bounds.borrow_mut().clear();
            return div().into_any_element();
        }
        let viewport = window.viewport_size();
        let (win_w, win_h) = (f32::from(viewport.width), f32::from(viewport.height));
        let (panel_w, stage) = {
            let state = self.state.borrow();
            let active = state
                .active_space_id
                .and_then(|id| state.presented_space(id))
                .map(|space| space.theme)
                .unwrap_or_default();
            let mut stage = opaque(&active);
            stage.grain = stage.grain.max(0.25);
            (f32::from(state.effective_sidebar_width()), stage)
        };
        let left = library::LIBRARY_RAIL_W;
        let full_w = (win_w - left).max(0.0);
        // The stage's right edge travels from the panel's edge to the
        // window's: it grows out of the Library itself.
        let start_w = (panel_w - left).max(0.0);
        let visible_w = start_w + (full_w - start_w) * p.max(0.0);
        // Every column (and the New Space slot) fits the stage when it can;
        // past that the strip scrolls whole columns.
        let data = self.columns();
        let slots = data.len() as f32 + 1.0;
        let column_w = ((full_w - STRIP_PAD - COLUMN_GAP * slots) / slots).clamp(232.0, 288.0);
        let drop_over = self.drag.as_ref().filter(|d| d.active).and_then(|d| self.drop_target(d));
        let bounds_cell = self.column_bounds.clone();
        bounds_cell.borrow_mut().clear();
        let mut columns: Vec<gpui::AnyElement> = data
            .iter()
            .enumerate()
            .map(|(ci, column)| {
                let cursor_row = self.cursor.filter(|(c, _)| *c == ci).map(|(_, r)| r);
                let lit = drop_over == Some(column.space.id);
                self.render_column(column, column_w, win_h, lit, cursor_row, bounds_cell.clone(), cx)
            })
            .collect();
        columns.push(self.render_new_space(column_w, self.cursor == Some((data.len(), 0)), cx));
        let ghost = self.drag.as_ref().filter(|d| d.active).map(|d| {
            { let t = self.theme.borrow(); components::card_surface(&t, t.radius.md) }
                .absolute()
                .left(d.pointer.x - px(left) + px(10.0))
                .top(d.pointer.y + px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(32.0))
                .max_w(px(240.0))
                .px(px(10.0))
                .text_size(stage.text.sidebar_row)
                .text_color(stage.text_primary)
                .child(favicon(d.favicon.clone(), 15.0, &stage))
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(d.title.clone()))
        });
        div()
            .id("spaces-overview")
            .role(gpui::Role::Group)
            .aria_label(OVERVIEW_LABEL)
            .absolute()
            .top_0()
            .left(px(left))
            .w(px(visible_w))
            .h(px(win_h))
            .overflow_hidden()
            .opacity(self.stage_opacity())
            // Every button: a secondary press must not reach the Library
            // panel under the stage.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                this.pointer_moved(e.position, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.pointer_released(cx)))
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
                    // One grain grid spans GRAIN_SPAN: repeat it across the window.
                    .children((0..(win_w / GRAIN_SPAN).ceil() as usize).map(|i| {
                        let at = div().absolute().top_0().bottom_0().left(px(i as f32 * GRAIN_SPAN));
                        at.w(px(GRAIN_SPAN)).child(components::grain_overlay(&stage))
                    })),
            )
            .child(
                div()
                    .id("spaces-overview-strip")
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(full_w))
                    .h(px(win_h))
                    .flex()
                    .items_start()
                    .gap(px(COLUMN_GAP))
                    .pt(px(library::TRAFFIC_LIGHTS_CLEAR))
                    .pb(px(COLUMN_GAP))
                    .pl(px(STRIP_PAD))
                    .pr(px(COLUMN_GAP))
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(columns),
            )
            .children(ghost)
            // Claim the covered page for input (painted before the
            // surface layer's claim assembler, which reads this frame).
            .child(surfaces::card_probe(self.surfaces_ui.clone()))
            .into_any_element()
    }
}

impl SpacesOverview {
    /// One space's column: its slice of the space's window gradient, then
    /// the header, saved rows, a hairline, open tabs. The current space
    /// casts a deeper shadow, with a brighter top edge; a column that would
    /// take the dragged tab lights.
    #[allow(clippy::too_many_arguments)]
    fn render_column(
        &self,
        column: &ColumnData,
        width: f32,
        win_h: f32,
        lit: bool,
        cursor_row: Option<usize>,
        bounds_cell: ColumnBounds,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let space = &column.space;
        let space_id = space.id;
        let t = opaque(&space.theme);
        let dark = t.appearance.is_dark();
        let edge = if dark { gpui::white().opacity(0.08) } else { gpui::black().opacity(0.08) };
        let icon = column_icon(space);
        let count = column.rows.len() - column.saved_count;
        let header = components::sidebar_row(ElementId::Name(format!("ov-head-{space_id}").into()), &t, cursor_row == Some(0))
            .role(gpui::Role::Button)
            .aria_label(space.name.clone())
            .relative()
            .flex_none()
            .gap(t.space.md)
            .h(px(HEADER_H))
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
                    .text_size(t.text.space_title)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.text_primary)
                    .child(space.name.clone()),
            );

        let mut list: Vec<gpui::AnyElement> = column
            .rows
            .iter()
            .enumerate()
            .map(|(ri, entry)| {
                let id = ElementId::Name(format!("ov-row-{space_id}-{ri}").into());
                let row = components::sidebar_row(id, &t, entry.active || cursor_row == Some(ri + 1))
                    .role(gpui::Role::Button)
                    .aria_label(entry.title.clone())
                    .relative()
                    .flex_none()
                    .gap(t.space.md);
                let row = match &entry.item {
                    // A live tab: press arms a drag; release without travel
                    // is the click (pointer_released).
                    Some(OverviewItem::Tab(target)) => {
                        let drag = TabDrag {
                            target: target.clone(),
                            from_space: space_id,
                            profile: space.profile_id.clone(),
                            title: entry.title.clone(),
                            favicon: entry.favicon.clone(),
                            origin: Point::default(),
                            pointer: Point::default(),
                            active: false,
                        };
                        row.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                let at = e.position;
                                this.drag = Some(TabDrag { origin: at, pointer: at, ..drag.clone() });
                            }),
                        )
                    }
                    item => {
                        let item = item.clone();
                        row.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.go(space_id, item.clone(), cx);
                            }),
                        )
                    }
                };
                row.child(if entry.folder {
                    crate::icons::space_icon("folder-open", px(16.0), t.text_secondary).into_any_element()
                } else {
                    favicon(entry.favicon.clone(), 16.0, &t)
                })
                .child(div().flex_1().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(entry.title.clone()))
                .into_any_element()
            })
            .collect();
        if column.saved_count > 0 && count > 0 {
            list.insert(
                column.saved_count,
                div().flex_none().h(px(1.0)).mx(t.space.md).my(t.space.sm).bg(t.border).into_any_element(),
            );
        }
        let empty = list.is_empty();

        div()
            .id(ElementId::Name(format!("ov-col-{space_id}").into()))
            .role(gpui::Role::Group)
            .aria_label(space.name.clone())
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .w(px(width))
            .max_h(px(win_h - library::TRAFFIC_LIGHTS_CLEAR - COLUMN_GAP))
            .rounded(px(COLUMN_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(edge)
            .shadow(column_shadow(column.current, t.frame_base))
            // Its slice of the space's own window gradient: each column is
            // that space's sidebar, as it would look. A little of the stage
            // and its grain shows through, so neighbours share one ground.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .opacity(if dark { 0.84 } else { 0.92 })
                    // GPUI clips to the rectangle: the end slices round
                    // themselves, inside the hairline.
                    .children({
                        let fill: Vec<_> = super::frame_fill_children(
                            &t,
                            px(library::TRAFFIC_LIGHTS_CLEAR),
                            px(win_h - COLUMN_GAP),
                            px(win_h),
                        )
                        .collect();
                        let (last, inner) = (fill.len().saturating_sub(1), px(COLUMN_RADIUS - 1.0));
                        fill.into_iter().enumerate().map(move |(i, slice)| {
                            slice.when(i == 0, |s| s.rounded_t(inner)).when(i == last, |s| s.rounded_b(inner))
                        })
                    }),
            )
            // Light from above, falling off toward the foot: a slab, not a swatch.
            .child(div().absolute().inset_0().rounded(px(COLUMN_RADIUS - 1.0)).bg(gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(gpui::white().opacity(if dark { 0.09 } else { 0.28 }), 0.0),
                gpui::linear_color_stop(gpui::black().opacity(if dark { 0.28 } else { 0.04 }), 1.0),
            )))
            .child(
                div()
                    .relative()
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .px(t.space.sm)
                    .pt(t.space.sm)
                    .text_color(t.text_primary)
                    .child(header)
                    .child(
                        div()
                            .id(ElementId::Name(format!("ov-list-{space_id}").into()))
                            .min_h(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .pb(t.space.md)
                            .overflow_y_scroll()
                            .children(list)
                            .when(empty, |l| {
                                l.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .h(t.metrics.sidebar_row_height)
                                        .px(t.space.md)
                                        .text_size(t.text.sidebar_row)
                                        .text_color(t.text_muted)
                                        .child("No open tabs"),
                                )
                            }),
                    ),
            )
            .when(lit, |el| el.child(div().absolute().inset_0().rounded(px(COLUMN_RADIUS)).bg(t.surface_hover)))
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

    /// The slot after the last column: a ghost the height of a header that
    /// opens the create-space draft, the bottom bar's + path.
    fn render_new_space(&self, width: f32, armed: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = self.theme.borrow();
        div()
            .flex_none()
            .w(px(width))
            .p(t.space.sm)
            .rounded(px(COLUMN_RADIUS))
            .border_1()
            .border_color(t.border)
            .child(
                components::sidebar_row("ov-new-space", &t, armed)
                    .role(gpui::Role::Button)
                    .aria_label("New Space")
                    .gap(t.space.md)
                    .h(px(HEADER_H))
                    .text_size(t.text.space_title)
                    .text_color(t.text_secondary)
                    .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(OverviewEvent::NewSpace);
                    }))
                    .child(crate::icons::icon(crate::icons::PLUS, px(16.0), t.text_secondary))
                    .child("New Space"),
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

fn favicon(png: Option<crate::state::Png>, size: f32, t: &Theme) -> gpui::AnyElement {
    match png {
        Some(png) => img(png).size(px(size)).rounded(t.radius.xs).into_any_element(),
        None => crate::icons::icon(crate::icons::GLOBE, px(size - 1.0), t.text_muted).into_any_element(),
    }
}

/// A column's elevation: a crisp contact edge, a soft lift, and a lit top
/// edge, so the column reads as a slab standing on the stage, and a wide
/// glow of its own colour, so neighbours bleed into one another on the
/// stage instead of butting edges; it pools within a header's reach. The
/// current space's lift is deeper and catches more light.
fn column_shadow(current: bool, glow: gpui::Hsla) -> Vec<gpui::BoxShadow> {
    let shadow = |alpha: f32, y: f32, blur: f32, spread: f32, inset: bool, white: bool| gpui::BoxShadow {
        color: if white { gpui::white() } else { gpui::black() }.opacity(alpha),
        offset: gpui::point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset,
    };
    let lift = if current { 1.6 } else { 1.0 };
    vec![
        shadow(0.16, 1.0, 2.0, 0.0, false, false),
        shadow(0.20 * lift, 12.0 * lift, 32.0 * lift, -8.0, false, false),
        shadow(if current { 0.16 } else { 0.07 }, 1.0, 0.0, 0.0, true, true),
        gpui::BoxShadow { color: glow.opacity(0.35), ..shadow(0.0, 12.0, 36.0, -6.0, false, false) },
    ]
}
