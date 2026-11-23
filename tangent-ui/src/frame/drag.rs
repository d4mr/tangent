//! Tab drag state machine, drop zones, and the drag ghost.

use super::*;
use crate::host_event::{HapticPattern, HostEvent, InsertBefore};

/// The tab-drag machine's shared state (E5b): everything the gesture reads
/// and writes per frame, split out of [`WindowState`] into its own cell so
/// the root (state machine + window-level listeners + ghost) and the sidebar
/// view (drop-zone canvas probes + insert-line/zone-hover rendering) share it
/// without touching host-pushed state. Shared as `Rc<RefCell<DragUi>>`; the
/// probes write it with `try_borrow_mut` (paint can run while a render helper
/// holds the borrow), and no borrow of it may span an emit / entity update /
/// `cx.notify` — same law as every other cell.
#[derive(Default)]
pub(super) struct DragUi {
    /// A live tab drag gesture (drag-to-pin / drag-to-save), if any. `Some`
    /// keeps the root's window-level move/up listeners live (like
    /// `sidebar_resizing`).
    pub(super) tab_drag: Option<crate::state::TabDrag>,
    /// The drop zones and rows the last frame painted. The only input to
    /// drop hit-testing.
    pub(super) zones: PaintedZones,
    /// While a drag (any source) hovers the Today list: the insertion slot
    /// under the cursor (index into the regular-tab list; `len` = after the
    /// last row). Drives the room the list opens and positioned drops.
    pub(super) drag_insert_slot: Option<usize>,
    /// While a drag hovers the saved area: the insertion slot within the
    /// VISIBLE saved rows (`WindowState::visible_saved_rows`; `len` = end).
    /// Drives the room Saved opens; the drop maps it through
    /// `saved_slot_target`. Mutually exclusive with `saved_folder_target`.
    pub(super) saved_insert_slot: Option<usize>,
    /// While a Saved/SavedFavorite drag hovers the MIDDLE band of a folder
    /// row: that folder's id. The row highlights and the drop moves the row
    /// INTO the folder. Mutually exclusive with `saved_insert_slot`.
    pub(super) saved_folder_target: Option<crate::state::SavedTarget>,
    /// While a favorite-tile drag (Favorites/SavedFavorite source) hovers the
    /// favorites zone: the tile's preview position — a place-at index into
    /// the merged tile list (`WindowState::favorite_tiles`). The grid renders
    /// the live reflow preview from it; the drop emits `FavoriteReordered`.
    pub(super) favorite_insert_slot: Option<usize>,
    /// Which drop zone the drag currently hovers, from the last pointer move.
    /// Renders read this fact instead of hit-testing again; haptics fire on
    /// its transitions.
    pub(super) drag_hover_zone: DropZone,
    /// How far below the grabbed row's centre the pointer took hold, fixed
    /// when the drag arms: the ghost keeps it, so the row lifts from where
    /// it was held instead of re-centring under the cursor.
    pub(super) grab_offset: gpui::Pixels,
    /// When the drag armed: the ghost lifts off its row from here.
    pub(super) lifted_at: Option<std::time::Instant>,
    /// A Today reorder dropped and not yet applied by the host: the room
    /// and the folded seat hold, and the ghost waits where it was let go,
    /// until the pushed order shows the move (or [`LANDING_PATIENCE`]
    /// passes). Then the row springs from the ghost into its slot.
    pub(super) landing: Option<TodayLanding>,
}

/// How long a dropped reorder waits for the host before the list lets go
/// of the room it held (a refused move reopens the seat).
pub(super) const LANDING_PATIENCE: std::time::Duration = std::time::Duration::from_millis(400);

#[derive(Clone, Debug)]
pub(super) struct TodayLanding {
    /// The drag as it was let go: the ghost the hold keeps on screen.
    pub(super) drag: crate::state::TabDrag,
    pub(super) key: crate::state::TabKey,
    /// The row's index in the host's Today order at the drop; any other
    /// index means the move has been applied.
    pub(super) from: usize,
    /// The rest slot whose room the hold keeps open.
    pub(super) slot: usize,
    /// The ghost's top less the room's, at the drop: where the landed row
    /// starts its settle from.
    pub(super) offset: gpui::Pixels,
    /// The host's order shows the move: the root stops drawing the ghost
    /// and the sidebar takes the row over.
    pub(super) applied: bool,
}

/// A region a sidebar `canvas` probe records each paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ZoneProbe {
    /// The Favorites grid: the tile reorder slots' geometry. The drop
    /// region is the section's place above the space header
    /// ([`PaintedZones::hit`]), never this probe.
    Favorites,
    /// The saved rows (scroll content).
    SavedRows,
    /// The fixed space-header row: "drop under the space name saves it".
    SavedHeader,
    /// The Today tab list (scroll content).
    Today,
    /// The room a drag has opened in the Today list (for the drop settle).
    TodayRoom,
    /// The sidebar's scroll viewport, which clips the scroll-content zones.
    ScrollViewport,
}

impl ZoneProbe {
    /// Zones whose drop writes a durable row: refused in a sealed window.
    fn is_durable(self) -> bool {
        match self {
            ZoneProbe::Favorites | ZoneProbe::SavedRows | ZoneProbe::SavedHeader => true,
            ZoneProbe::Today | ZoneProbe::TodayRoom | ZoneProbe::ScrollViewport => false,
        }
    }
}

/// Which list a row probe belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowList {
    Today,
    Saved,
}

/// Window-space geometry of the drop zones and their rows, as the last frame
/// painted them. The root clears it at the start of every render and the
/// probes refill it at paint, so a zone or row that is no longer on screen
/// cannot be hit. Slots come from the painted rows, never from an
/// assumed row pitch, so padding, opened rooms, animated rows and indents
/// cannot shift them.
#[derive(Clone, Debug, Default)]
pub(super) struct PaintedZones {
    favorites: Option<Bounds<gpui::Pixels>>,
    saved_rows: Option<Bounds<gpui::Pixels>>,
    saved_header: Option<Bounds<gpui::Pixels>>,
    today: Option<Bounds<gpui::Pixels>>,
    today_room: Option<Bounds<gpui::Pixels>>,
    scroll_viewport: Option<Bounds<gpui::Pixels>>,
    /// (row index, bounds) in paint order; a split pair records both of its
    /// indices with the pair's bounds, so no slot falls between them.
    today_rows: Vec<(usize, Bounds<gpui::Pixels>)>,
    saved_row_bounds: Vec<(usize, Bounds<gpui::Pixels>)>,
    /// This frame's window refuses durable surfaces, so no durable zone is
    /// recorded however the sidebar paints.
    refuses_durable: bool,
}

/// Where a pointer is, zone by zone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ZoneHit {
    pub(super) favorites: bool,
    pub(super) saved_header: bool,
    pub(super) saved_rows: bool,
    pub(super) today: bool,
}

impl ZoneHit {
    /// The saved target is the fixed header and the rows together.
    pub(super) fn saved(self) -> bool {
        self.saved_header || self.saved_rows
    }

    pub(super) fn zone(self) -> DropZone {
        drop_zone(self.favorites, self.saved(), self.today)
    }
}

impl PaintedZones {
    /// Forget the previous frame; the coming paint records what is on screen.
    /// A window that refuses durable surfaces records none of their zones.
    pub(super) fn begin_frame(&mut self, refuses_durable: bool) {
        *self = PaintedZones {
            refuses_durable,
            ..PaintedZones::default()
        };
    }

    pub(super) fn record(&mut self, probe: ZoneProbe, bounds: Bounds<gpui::Pixels>) {
        if self.refuses_durable && probe.is_durable() {
            return;
        }
        let slot = match probe {
            ZoneProbe::Favorites => &mut self.favorites,
            ZoneProbe::SavedRows => &mut self.saved_rows,
            ZoneProbe::SavedHeader => &mut self.saved_header,
            ZoneProbe::Today => &mut self.today,
            ZoneProbe::TodayRoom => &mut self.today_room,
            ZoneProbe::ScrollViewport => &mut self.scroll_viewport,
        };
        *slot = Some(bounds);
    }

    pub(super) fn record_row(&mut self, list: RowList, ix: usize, bounds: Bounds<gpui::Pixels>) {
        if self.refuses_durable && list == RowList::Saved {
            return;
        }
        match list {
            RowList::Today => self.today_rows.push((ix, bounds)),
            RowList::Saved => self.saved_row_bounds.push((ix, bounds)),
        }
    }

    /// The one hit-test. Favourites is the section above the space header:
    /// its region is that place in the column, so an empty or collapsed
    /// section takes a drop as surely as a full grid. The space header is
    /// fixed chrome; the saved rows and Today list are scroll content,
    /// clipped by the scroll viewport. Today counts everything below its
    /// top, so a drop in the empty run beneath the last row appends.
    pub(super) fn hit(&self, position: gpui::Point<gpui::Pixels>) -> ZoneHit {
        let in_viewport = self
            .scroll_viewport
            .is_none_or(|viewport| viewport.contains(&position));
        ZoneHit {
            favorites: self.saved_header.is_some_and(|b| {
                position.y < b.top() && position.x >= b.left() && position.x <= b.right()
            }),
            saved_header: self.saved_header.is_some_and(|b| b.contains(&position)),
            saved_rows: in_viewport && self.saved_rows.is_some_and(|b| b.contains(&position)),
            today: in_viewport
                && self.today.is_some_and(|b| {
                    position.y >= b.top() && position.x >= b.left() && position.x <= b.right()
                }),
        }
    }

    /// The Today insertion slot at `y`: the number of rows whose middle lies
    /// above it.
    pub(super) fn today_slot(&self, y: gpui::Pixels, row_count: usize) -> usize {
        slot_among(&self.today_rows, y).min(row_count)
    }

    /// The saved row under `y` and how far down it `y` sits (0..1), for the
    /// folder middle band.
    pub(super) fn saved_row_at(&self, y: gpui::Pixels) -> Option<(usize, f32)> {
        self.saved_row_bounds.iter().find_map(|(ix, b)| {
            (y >= b.top() && y < b.bottom()).then(|| {
                let h = f32::from(b.size.height).max(1.0);
                (*ix, (f32::from(y - b.top()) / h).clamp(0.0, 1.0))
            })
        })
    }

    /// The saved insertion slot at `y` (see [`Self::today_slot`]).
    pub(super) fn saved_slot(&self, y: gpui::Pixels, row_count: usize) -> usize {
        slot_among(&self.saved_row_bounds, y).min(row_count)
    }

    pub(super) fn scroll_viewport_bounds(&self) -> Option<Bounds<gpui::Pixels>> {
        self.scroll_viewport
    }

    pub(super) fn today_bounds(&self) -> Option<Bounds<gpui::Pixels>> {
        self.today
    }

    pub(super) fn favorites_bounds(&self) -> Option<Bounds<gpui::Pixels>> {
        self.favorites
    }

    pub(super) fn saved_header_bounds(&self) -> Option<Bounds<gpui::Pixels>> {
        self.saved_header
    }

    fn today_room_top(&self) -> Option<gpui::Pixels> {
        self.today_room.map(|room| room.top())
    }

    /// The painted row (either list) under `y`, if any.
    fn row_at(&self, y: gpui::Pixels) -> Option<Bounds<gpui::Pixels>> {
        self.today_rows
            .iter()
            .chain(&self.saved_row_bounds)
            .map(|(_, bounds)| *bounds)
            .find(|bounds| y >= bounds.top() && y < bounds.bottom())
    }
}

fn slot_among(rows: &[(usize, Bounds<gpui::Pixels>)], y: gpui::Pixels) -> usize {
    rows.iter().filter(|(_, b)| b.center().y < y).count()
}

impl BrowserFrame {
    pub(super) fn begin_tab_drag(
        &mut self,
        identity: crate::state::DragIdentity,
        title: &str,
        favicon_png: Option<crate::state::Png>,
        source: crate::state::DragSource,
        position: gpui::Point<gpui::Pixels>,
    ) {
        let mut ui = self.drag_ui.borrow_mut();
        ui.tab_drag = Some(crate::state::TabDrag {
            identity,
            title: title.to_string(),
            favicon_png,
            source,
            started_at: position.into(),
            position: position.into(),
            active: false,
        });
        ui.drag_insert_slot = None;
        ui.saved_insert_slot = None;
        ui.saved_folder_target = None;
        ui.favorite_insert_slot = None;
        ui.drag_hover_zone = DropZone::None;
        ui.grab_offset = px(0.0);
        ui.lifted_at = None;
        ui.landing = None;
        drop(ui);
        // A favorite tile picked up inside its own zone starts as a TILE
        // ghost (no row→tile morph on pickup); the cross-zone morph machinery
        // in the root render takes it from there.
        self.prev_as_tile = matches!(
            source,
            crate::state::DragSource::Favorites | crate::state::DragSource::SavedFavorite
        );
        self.ghost_morph = None;
    }

    pub(super) fn update_tab_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.drag_ui.borrow().tab_drag.is_none() {
            return;
        }
        // Row facts for the insertion-slot math, read from the host-pushed
        // WindowState under its own scoped borrow (the drag cell and the
        // window state are separate RefCells; neither borrow may span the
        // emit below). Facts cover the ACTIVE space only — the rows the
        // sidebar actually renders (`state.tabs` is the profile-wide union,
        // space-tagged). The saved rows are the VISIBLE (folder-collapse
        // aware) list — the very list the sidebar renders — as
        // (is_folder, id) pairs; the favorites are the merged tile
        // identities the grid renders.
        let (regular_count, visible_saved, favorite_count, sidebar_width) = {
            let state = self.state.borrow();
            let visible: Vec<(bool, crate::state::SavedTarget)> = state
                .active_space_id
                .map(|id| {
                    state
                        .visible_saved_rows(id)
                        .into_iter()
                        .map(|row| (row.is_folder, state.saved_tabs[row.index].target()))
                        .collect()
                })
                .unwrap_or_default();
            (
                state
                    .active_space_id
                    .map(|id| state.today_tabs(id).count())
                    .unwrap_or(0),
                visible,
                state
                    .active_space_id
                    .map(|id| state.favorite_tiles(id).len())
                    .unwrap_or(0),
                state.sidebar_width,
            )
        };
        let saved_count = visible_saved.len();
        let mut haptic: Option<HapticPattern> = None;
        {
            let mut ui = self.drag_ui.borrow_mut();
            let Some(drag) = ui.tab_drag.clone() else {
                return;
            };
            let mut drag = drag;
            drag.position = position.into();
            if !drag.active {
                let dx: f32 = (position.x - drag.started_at.x.into()).into();
                let dy: f32 = (position.y - drag.started_at.y.into()).into();
                if dx * dx + dy * dy > 36.0 {
                    // 6px threshold: clicks stay clicks.
                    drag.active = true;
                    let grabbed_at = drag.started_at.y;
                    ui.grab_offset = ui
                        .zones
                        .row_at(grabbed_at.into())
                        .map_or(px(0.0), |row| (grabbed_at - row.center().y.into()).into());
                    ui.lifted_at = Some(std::time::Instant::now());
                    haptic = Some(HapticPattern::Generic);
                }
            }
            if drag.active {
                // Zone under the cursor (haptic on transitions only).
                let hit = ui.zones.hit(position);
                let (over_favorites, over_saved, over_saved_rows, over_today) =
                    (hit.favorites, hit.saved(), hit.saved_rows, hit.today);
                let zone = hit.zone();
                if zone != ui.drag_hover_zone {
                    ui.drag_hover_zone = zone;
                    if zone != DropZone::None && haptic.is_none() {
                        haptic = Some(HapticPattern::Alignment);
                    }
                }

                // Insertion slot within the Today list — for EVERY drag
                // source (a favorite or saved tab dragged in should show
                // exactly where it will land, same as a reorder).
                let slot = over_today.then(|| ui.zones.today_slot(position.y, regular_count));
                if slot != ui.drag_insert_slot {
                    ui.drag_insert_slot = slot;
                    if slot.is_some() && haptic.is_none() {
                        haptic = Some(HapticPattern::Alignment);
                    }
                }

                // Insertion slot / folder target within the saved rows while
                // a drag hovers the saved area (line + slot haptics,
                // mirroring the list-side feel). Every saved-capable source
                // gets slot feedback now: List (save at position), Saved
                // (folder-aware sibling reorder), SavedFavorite (unfavorite
                // into position). Hovering a FOLDER row's middle band
                // targets the folder itself (drop = move INTO it) — for the
                // sources whose drop can move a row (not List: AddRow only
                // targets the space root).
                let saved_sources = matches!(
                    drag.source,
                    crate::state::DragSource::List
                        | crate::state::DragSource::Saved
                        | crate::state::DragSource::SavedFavorite
                );
                let (saved_slot, folder_target) = if saved_sources && over_saved {
                    if over_saved_rows {
                        let into_folders = drag.source != crate::state::DragSource::List;
                        let folder = ui
                            .zones
                            .saved_row_at(position.y)
                            .filter(|(_, frac)| into_folders && (0.3..0.7).contains(frac))
                            .and_then(|(row_ix, _)| match visible_saved.get(row_ix) {
                                Some((true, folder_id)) => Some(folder_id.clone()),
                                _ => None,
                            });
                        match folder {
                            Some(folder_id) => (None, Some(folder_id)),
                            None => (Some(ui.zones.saved_slot(position.y, saved_count)), None),
                        }
                    } else {
                        // Hovering the header: insert at the top of the list.
                        (Some(0), None)
                    }
                } else {
                    (None, None)
                };
                if saved_slot != ui.saved_insert_slot || folder_target != ui.saved_folder_target {
                    let armed = saved_slot.is_some() || folder_target.is_some();
                    ui.saved_insert_slot = saved_slot;
                    ui.saved_folder_target = folder_target;
                    if armed && haptic.is_none() {
                        haptic = Some(HapticPattern::Alignment);
                    }
                }

                // Reorder preview within the favorites grid while a favorite
                // tile drags inside its own zone: the place-at tile index
                // under the cursor, from the same grid geometry the render
                // lays out (favorites_grid_rows over the persisted sidebar
                // width). The grid renders the dragged tile at this slot as
                // a dimmed placeholder — the live reflow preview.
                // SavedFavorite only: a Live (pinned-tab) tile has no
                // BookmarkModel row, so its drop can't commit a reorder — a
                // preview would promise what the drop can't do.
                let fav_slot = if over_favorites
                    && favorite_count > 0
                    && drag.source == crate::state::DragSource::SavedFavorite
                {
                    ui.zones.favorites_bounds().map(|zone_bounds| {
                        let inset = f32::from(components::sidebar_gutter_inset(&self.theme));
                        let gap = f32::from(self.theme.space.xs);
                        let available = components::favorites_grid_width(&self.theme, sidebar_width.into());
                        let rows = components::favorites_grid_rows(favorite_count, available, gap);
                        let pitch = components::FAVORITE_CELL_HEIGHT + gap;
                        let y: f32 = f32::from(position.y - zone_bounds.top()) - inset;
                        let row_ix = ((y / pitch).floor().max(0.0) as usize)
                            .min(rows.len().saturating_sub(1));
                        let row_len = rows[row_ix].max(1);
                        let cell_w = (available - (row_len as f32 - 1.0) * gap) / row_len as f32;
                        let x: f32 = f32::from(position.x - zone_bounds.left()) - inset;
                        let col = ((x / (cell_w + gap).max(1.0)).floor().max(0.0) as usize)
                            .min(row_len - 1);
                        rows[..row_ix].iter().sum::<usize>() + col
                    })
                } else {
                    None
                };
                if fav_slot != ui.favorite_insert_slot {
                    ui.favorite_insert_slot = fav_slot;
                    if fav_slot.is_some() && haptic.is_none() {
                        haptic = Some(HapticPattern::Alignment);
                    }
                }
            }
            ui.tab_drag = Some(drag);
        }
        if let Some(pattern) = haptic {
            // borrow dropped above; haptics re-enter the host synchronously.
            self.emit(HostEvent::Haptic { pattern });
        }
        cx.notify();
    }

    pub(super) fn end_tab_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        use crate::state::DragSource;
        // Decide the outcome with the borrows held (each scoped to its own
        // cell), act after both drop.
        let mut events: Vec<HostEvent> = Vec::new();
        {
            let (
                drag,
                slot,
                saved_slot,
                fav_slot,
                folder_target,
                over_favorites,
                over_saved,
                over_today,
            ) = {
                let mut ui = self.drag_ui.borrow_mut();
                let Some(drag) = ui.tab_drag.take() else {
                    return;
                };
                let slot = ui.drag_insert_slot.take();
                let saved_slot = ui.saved_insert_slot.take();
                let fav_slot = ui.favorite_insert_slot.take();
                let folder_target = ui.saved_folder_target.take();
                ui.drag_hover_zone = DropZone::None;
                // The same hit-test as the move handler, so both answer every
                // zone the same way.
                let hit = ui.zones.hit(position);
                let (over_favorites, over_saved, over_today) =
                    (hit.favorites, hit.saved(), hit.today);
                (
                    drag,
                    slot,
                    saved_slot,
                    fav_slot,
                    folder_target,
                    over_favorites,
                    over_saved,
                    over_today,
                )
            };
            // The Today rows as the list lays them out, for reorders. A drop
            // names the row it lands in front of; the host resolves that tab
            // in its own model when the move runs. An index into the
            // host model used to travel instead, and it went stale whenever
            // the model changed between this projection and the command:
            // the host pushes every live tab, so a loaded saved tab, a tab an
            // extension opened or a close all shifted it onto another tab.
            let (today_rows, cur) = {
                let state = self.state.borrow();
                let today_rows: Vec<crate::state::TabKey> = state
                    .active_space_id
                    .map(|id| state.today_tabs(id).map(|tab| tab.key.clone()).collect())
                    .unwrap_or_default();
                let cur = today_rows.iter().position(|key| {
                    matches!(&drag.identity, crate::state::DragIdentity::Live(dragged) if dragged == key)
                });
                (today_rows, cur)
            };

            if !drag.active {
                // Plain click. List/Favorites tabs already selected on the
                // mouse-down; a saved tab ACTIVATES on click-up (so a
                // drag-out doesn't also open it) — the host focuses its live
                // materialization or loads one.
                if matches!(drag.source, DragSource::Saved | DragSource::SavedFavorite) {
                    let crate::state::DragIdentity::Saved(saved_key) = &drag.identity else {
                        return;
                    };
                    events.push(HostEvent::SavedTabActivated {
                        target: saved_key.clone(),
                    });
                }
            } else {
                // Saved-tree drop resolution shared by the Saved /
                // SavedFavorite arms below: the hovered folder, or the
                // visible insertion slot mapped to its BookmarkModel
                // (parent, insert-before index) target. All reads are
                // scoped state borrows; nothing spans the emits at the end.
                let saved_move_target =
                    |for_saved: &crate::state::SavedTarget| -> Option<HostEvent> {
                        let state = self.state.borrow();
                        let space_id = state.active_space_id?;
                        if for_saved.space_uuid() != space_id {
                            return None;
                        }
                        if let Some(folder_id) = folder_target.as_ref() {
                            if folder_id.space_uuid() != space_id {
                                return None;
                            }
                            return Some(HostEvent::SavedTabMovedToFolder {
                                target: for_saved.clone(),
                                folder_id: folder_id.uuid().to_string(),
                                before_saved_id: InsertBefore::APPEND,
                            });
                        }
                        let slot = saved_slot?;
                        let target = state.saved_slot_target(space_id, slot);
                        // Dropping back onto its own position is a no-op.
                        if state.saved_drop_is_noop(space_id, &for_saved.key(), &target) {
                            return None;
                        }
                        Some(HostEvent::SavedTabMovedToFolder {
                            target: for_saved.clone(),
                            folder_id: target
                                .parent_folder
                                .map(|id| id.uuid().to_string())
                                .unwrap_or_default(),
                            before_saved_id: InsertBefore::saved(target.before.as_ref()),
                        })
                    };
                let durable_zone = drop_zone(over_favorites, over_saved, over_today);
                // Every durable arm below is guarded by these, so the
                // tested table IS the production table rather than a
                // description living alongside one.
                let durable_action = durable_drop_action(durable_zone);
                let drop_event = match drag.source {
                    DragSource::List if over_favorites => {
                        let crate::state::DragIdentity::Live(key) = &drag.identity else {
                            return;
                        };
                        Some(HostEvent::TabFavoriteSet {
                            target: key.clone(),
                            favorite: true,
                        })
                    }
                    DragSource::List if over_saved => {
                        let crate::state::DragIdentity::Live(key) = &drag.identity else {
                            return;
                        };
                        Some(HostEvent::TabSaveRequested {
                            target: key.clone(),
                            // AddRow inserts at the space folder ROOT: a
                            // root-level slot names the row it lands in front
                            // of; a slot inside an open folder degrades to
                            // append (the row can then be dragged into the
                            // folder).
                            before_saved_id: {
                                let state = self.state.borrow();
                                let anchor = state
                                    .active_space_id
                                    .zip(saved_slot)
                                    .map(|(space_id, slot)| state.saved_slot_target(space_id, slot))
                                    .filter(|target| target.parent_folder.is_none())
                                    .and_then(|target| target.before);
                                InsertBefore::saved(anchor.as_ref())
                            },
                        })
                    }
                    DragSource::List => slot.and_then(|slot| {
                        Some(HostEvent::TabReordered {
                            target: match &drag.identity {
                                crate::state::DragIdentity::Live(key) => key.clone(),
                                crate::state::DragIdentity::Saved(_) => return None,
                            },
                            before_tab_id: today_reorder_anchor(&today_rows, cur?, slot)?,
                        })
                    }),
                    DragSource::Favorites if !over_favorites => {
                        let crate::state::DragIdentity::Live(key) = &drag.identity else {
                            return;
                        };
                        // Unpin; when dropped at a specific list slot (not the
                        // end), follow with a positioned reorder so the tab
                        // lands exactly in the room the list opened.
                        events.push(HostEvent::TabFavoriteSet {
                            target: key.clone(),
                            favorite: false,
                        });
                        if let Some(anchor) = slot.and_then(|s| today_rows.get(s)) {
                            events.push(HostEvent::TabReordered {
                                target: key.clone(),
                                before_tab_id: InsertBefore::tab(Some(anchor)),
                            });
                        }
                        events.push(HostEvent::Haptic {
                            pattern: HapticPattern::LevelChange,
                        });
                        None
                    }
                    DragSource::Saved if durable_action == DurableDropAction::Favorite => {
                        let crate::state::DragIdentity::Saved(key) = &drag.identity else {
                            return;
                        };
                        // Dragging a saved row into the favorites zone
                        // promotes it (SetFavorite(true) — one observed
                        // BookmarkModel::Move into the Favorites folder).
                        // Previously this fell into the "outside saved →
                        // removed" arm, deleting the row.
                        Some(HostEvent::SavedTabFavoriteChanged {
                            target: key.clone(),
                            favorite: true,
                        })
                    }
                    DragSource::Saved if durable_action == DurableDropAction::MoveWithinSaved => {
                        match &drag.identity {
                            crate::state::DragIdentity::Saved(key) => saved_move_target(key),
                            crate::state::DragIdentity::Live(_) => None,
                        }
                    }
                    DragSource::Saved
                        if durable_action == DurableDropAction::MaterializeThenUnsave =>
                    {
                        let crate::state::DragIdentity::Saved(key) = &drag.identity else {
                            return;
                        };
                        let [first, last] = materialize_then_unsave_events(key.clone());
                        events.push(first);
                        Some(last)
                    }
                    // A drop that matched NO zone cancels. Removing durable
                    // rows was the catch-all here, so any unrecognised
                    // release destroyed data; a destructive default is the
                    // wrong shape for an ambiguous gesture, and removal
                    // belongs on an explicit affordance.
                    DragSource::Saved => None,
                    DragSource::SavedFavorite if durable_action == DurableDropAction::Favorite => {
                        // Reorder within the favorites grid: the preview slot
                        // is a place-at index into the tiles WITHOUT the
                        // dragged one, so the row lands in front of the tile
                        // at that slot, or last.
                        let state = self.state.borrow();
                        state
                            .active_space_id
                            .zip(fav_slot)
                            .and_then(|(space_id, slot)| {
                                let tiles = state.favorite_tiles(space_id);
                                let crate::state::DragIdentity::Saved(key) = &drag.identity else {
                                    return None;
                                };
                                Some(HostEvent::FavoriteReordered {
                                    target: key.clone(),
                                    before_saved_id: favorite_reorder_anchor(
                                        &tiles,
                                        &key.key(),
                                        slot,
                                    )?,
                                })
                            })
                    }
                    DragSource::SavedFavorite
                        if durable_action == DurableDropAction::MoveWithinSaved =>
                    {
                        // Tile → saved row is ONE host intent. The coordinator
                        // owns live demotion + exact requested durable
                        // parent/index atomically, including across rebind.
                        match &drag.identity {
                            crate::state::DragIdentity::Saved(key) => saved_move_target(key),
                            crate::state::DragIdentity::Live(_) => None,
                        }
                    }
                    DragSource::SavedFavorite
                        if durable_action == DurableDropAction::MaterializeThenUnsave =>
                    {
                        // Identical to the Saved arm, and that is the point:
                        // "become an ordinary tab" is ONE transition, so both
                        // sources go through the same emitter.
                        let crate::state::DragIdentity::Saved(key) = &drag.identity else {
                            return;
                        };
                        let [first, last] = materialize_then_unsave_events(key.clone());
                        events.push(first);
                        Some(last)
                    }
                    // Outside every zone: cancel. Un-favouriting here made a
                    // tile dropped anywhere ambiguous reappear under Saved,
                    // which reads as "it went to the wrong place" because the
                    // gesture asked for the tab list.
                    DragSource::SavedFavorite => None,
                    _ => None,
                };
                if let Some(event) = drop_event {
                    events.push(event);
                    events.push(HostEvent::Haptic {
                        pattern: HapticPattern::LevelChange,
                    });
                }
                // A reorder within Today lands: hold the room until the host
                // applies it, so the row never flashes back to its old seat.
                if drag.source == DragSource::List
                    && let (Some(slot), Some(from), crate::state::DragIdentity::Live(key)) =
                        (slot, cur, &drag.identity)
                    && events
                        .iter()
                        .any(|event| matches!(event, HostEvent::TabReordered { .. }))
                {
                    let mut ui = self.drag_ui.borrow_mut();
                    let ghost_top = position.y
                        - ui.grab_offset
                        - (self.theme.metrics.sidebar_row_height / 2.0).into();
                    // The landed row sits one list gap below the room's top.
                    let offset = ui
                        .zones
                        .today_room_top()
                        .map_or(px(0.0), |room| ghost_top - (room + px(1.0)));
                    ui.landing = Some(TodayLanding {
                        drag: drag.clone(),
                        key: key.clone(),
                        from,
                        slot,
                        offset,
                        applied: false,
                    });
                    drop(ui);
                    self.landing_patience = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(LANDING_PATIENCE).await;
                        let _guard = crate::frame::DispatchGuard::enter();
                        let _ = this.update(cx, |frame, cx| {
                            let mut ui = frame.drag_ui.borrow_mut();
                            if ui.landing.as_ref().is_some_and(|landing| !landing.applied) {
                                ui.landing = None;
                                drop(ui);
                                cx.notify();
                            }
                        });
                        crate::frame::wake_unseen_windows();
                    }));
                }
            }
        }
        for event in events {
            self.emit(event);
        }
        cx.notify();
    }

    pub(super) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        let mut ui = self.drag_ui.borrow_mut();
        ui.tab_drag = None;
        ui.drag_insert_slot = None;
        ui.saved_insert_slot = None;
        ui.saved_folder_target = None;
        ui.favorite_insert_slot = None;
        ui.drag_hover_zone = DropZone::None;
        drop(ui);
        cx.notify();
    }

    // --- Theme picker ------------------------------------------------------

    /// The ghost that trails the pointer during an active tab drag — thin
    /// adapter over [`components::DragGhost`]: decodes the drag payload's
    /// favicon PNG and hands the component the resolved bitmap plus the
    /// row→tile morph inputs.
    pub(super) fn render_drag_ghost(
        &self,
        drag: &crate::state::TabDrag,
        sidebar_width: gpui::Pixels,
        tile_ness: f32,
        reduce_motion: bool,
    ) -> gpui::AnyElement {
        let favicon = drag.favicon_png.as_ref().map(|png| png.clone());
        // The row form rides where it was held; the tile form centres on the
        // cursor, so the hold lets go as the ghost tiles.
        let (grab, lifted_at) = {
            let ui = self.drag_ui.borrow();
            (ui.grab_offset * (1.0 - tile_ness), ui.lifted_at)
        };
        let position = gpui::point(drag.position.x.into(), gpui::Pixels::from(drag.position.y) - grab);
        let lift = lifted_at.map_or(1.0, |at| {
            eased_out_cubic(super::motion_progress(at, super::anim::FADE_MS, reduce_motion))
        });
        components::DragGhost::new(&self.theme, drag.title.clone(), position, sidebar_width)
        .favicon(favicon)
        .tile_ness(tile_ness)
        .lift(lift)
        .into_any_element()
    }
}

/// Which zone a release landed in, for the two sources that carry a DURABLE
/// row (a saved row, or a favourite tile backed by one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum DropZone {
    Favorites,
    Saved,
    Today,
    /// Outside every zone. Cancel; never destructive.
    #[default]
    None,
}

pub(super) fn drop_zone(over_favorites: bool, over_saved: bool, over_today: bool) -> DropZone {
    // Same precedence as the hover highlight, so the zone the user was shown
    // is the zone that acts.
    if over_favorites {
        DropZone::Favorites
    } else if over_saved {
        DropZone::Saved
    } else if over_today {
        DropZone::Today
    } else {
        DropZone::None
    }
}

/// What a release of a DURABLE-row drag should do, as data.
///
/// The zone helper above only answered *where* the release landed. The second
/// bug lived in what that zone MAPS TO: `Today` resolved correctly and then
/// emitted activate-only, which opens the tab but leaves its row in Saved, so
/// nothing appears to move. Zone resolution being right is not the same as the
/// table being right, so the table is data too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DurableDropAction {
    /// Promote the row to a favourite.
    Favorite,
    /// Reorder/reparent within the saved tree.
    MoveWithinSaved,
    /// Become an ordinary tab: materialize live, THEN drop the durable row.
    /// Both halves are required -- materialize alone leaves it in Saved,
    /// remove alone orphans a live instance.
    MaterializeThenUnsave,
    /// Matched no zone. Cancel; never destructive.
    Cancel,
}

/// The Today reorder a drop at insertion `slot` asks for: in front of the row
/// the slot precedes, or after the last row. `None` when the dragged row (at
/// `cur`) lands back where it was. The anchor is the row's identity, never
/// its position.
pub(super) fn today_reorder_anchor(
    rows: &[crate::state::TabKey],
    cur: usize,
    slot: usize,
) -> Option<InsertBefore> {
    if slot == cur || slot == cur + 1 {
        return None;
    }
    Some(InsertBefore::tab(rows.get(slot)))
}

/// The favourites-grid reorder a drop asks for. `slot` is the preview's
/// place-at index into the tiles WITHOUT the dragged one, so the row lands
/// in front of the first durable tile at or after it (a live tile is not a
/// Favorites-folder child), or last. `None` when it lands where it was.
pub(super) fn favorite_reorder_anchor(
    tiles: &[crate::state::FavoriteTile],
    dragged: &crate::state::SavedKey,
    slot: usize,
) -> Option<InsertBefore> {
    let cur = tiles.iter().position(
        |tile| matches!(tile, crate::state::FavoriteTile::Saved(key) if key == dragged),
    )?;
    if slot == cur {
        return None;
    }
    let anchor = tiles
        .iter()
        .enumerate()
        .filter(|(ix, _)| *ix != cur)
        .skip(slot)
        .find_map(|(_, tile)| match tile {
            crate::state::FavoriteTile::Saved(anchor) => Some(anchor),
            crate::state::FavoriteTile::Live(_) => None,
        });
    Some(InsertBefore::saved(anchor))
}

/// The source of the drag is deliberately NOT a parameter.
///
/// It used to be: a favourite tile dropped in Today mapped to its own
/// "unfavourite, then activate" action. That is wrong, and it is wrong for a
/// reason worth stating, because it is the same reason twice. Today membership
/// is not "is live" -- it is "is live AND HAS NO DURABLE ROW"; a tab with a
/// saved row renders exclusively in Saved (`ProjectTodayTabs`, C++ side).
/// Un-favouriting only moves the row from the Favorites folder into the
/// space's, so the tile left Favourites and reappeared under Saved: the user
/// aimed at Today and hit Saved.
///
/// So there is exactly ONE way to become an ordinary tab from anywhere
/// durable: materialize the live instance, then drop the row. A favourite's
/// live demotion out of the favourites host is already part of the removal
/// transaction, so it needs no separate step.
/// The host events a [`DurableDropAction::MaterializeThenUnsave`] release
/// emits, in order.
///
/// Both durable sources call this, so "how a row becomes an ordinary tab" is
/// one sequence rather than a shape each arm re-derives. The favourite arm
/// used to have its own (un-favourite, then activate) and that is precisely
/// the bug: un-favouriting keeps the row alive, and a live row means the tab
/// renders under Saved.
///
/// ORDER IS LOAD-BEARING, both ways round:
///
/// - activate first, because that materializes the instance and marks it this
///   viewport's displayed tab, which is what makes the removal transaction
///   demote a favourite's instance into the SPACE host rather than leave it
///   parked in the favourites host;
/// - remove second, because the row is what holds the tab out of Today
///   (`WindowState::today_tabs`). Activating alone opens it and changes no
///   section, which reads as "the drag did nothing".
///
/// Removing FIRST would orphan a live instance with no row, the state
/// `tangent_invariants.cc` rejects outright.
pub(super) fn materialize_then_unsave_events(target: crate::state::SavedTarget) -> [HostEvent; 2] {
    [
        HostEvent::SavedTabActivated {
            target: target.clone(),
        },
        HostEvent::SavedTabRemoved { target },
    ]
}

pub(super) fn durable_drop_action(zone: DropZone) -> DurableDropAction {
    match zone {
        DropZone::Favorites => DurableDropAction::Favorite,
        DropZone::Saved => DurableDropAction::MoveWithinSaved,
        DropZone::Today => DurableDropAction::MaterializeThenUnsave,
        DropZone::None => DurableDropAction::Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DropZone, DurableDropAction, drop_zone, durable_drop_action, favorite_reorder_anchor,
        materialize_then_unsave_events, today_reorder_anchor,
    };
    use crate::host_event::{HostEvent, InsertBefore};
    use crate::state::{FavoriteTile, ProfileKey, SavedKey, TabKey};

    fn tab(id: u128) -> TabKey {
        TabKey::new(ProfileKey::new("Profile 1"), uuid::Uuid::from_u128(id))
    }

    fn saved(id: u128) -> SavedKey {
        SavedKey::new(ProfileKey::new("Profile 1"), uuid::Uuid::from_u128(id))
    }

    // A drop names the row it lands in front of, never the host model index of
    // a row at a position: an index points at another tab as soon as the host
    // model changes before the event runs.
    #[test]
    fn a_today_reorder_names_the_row_it_lands_in_front_of() {
        let rows = [tab(1), tab(2), tab(3)];
        // Forward: dragging 1 into the gap before 3 lands it in front of 3.
        assert_eq!(
            today_reorder_anchor(&rows, 0, 2),
            Some(InsertBefore::tab(Some(&tab(3))))
        );
        // Backward: dragging 3 to the top lands it in front of 1.
        assert_eq!(
            today_reorder_anchor(&rows, 2, 0),
            Some(InsertBefore::tab(Some(&tab(1))))
        );
        // Past the last row appends.
        assert_eq!(
            today_reorder_anchor(&rows, 0, 3),
            Some(InsertBefore::APPEND)
        );
        // Either gap beside itself is no move at all.
        assert_eq!(today_reorder_anchor(&rows, 1, 1), None);
        assert_eq!(today_reorder_anchor(&rows, 1, 2), None);
    }

    #[test]
    fn a_favorite_reorder_skips_the_dragged_tile_and_live_tiles() {
        let tiles = [
            FavoriteTile::Saved(saved(1)),
            FavoriteTile::Saved(saved(2)),
            FavoriteTile::Live(tab(9)),
            FavoriteTile::Saved(saved(3)),
        ];
        // Slots index the grid without the dragged tile: 1 at slot 1 lands
        // in front of the next durable tile after 2, which is 3.
        assert_eq!(
            favorite_reorder_anchor(&tiles, &saved(1), 1),
            Some(InsertBefore::saved(Some(&saved(3))))
        );
        assert_eq!(
            favorite_reorder_anchor(&tiles, &saved(3), 0),
            Some(InsertBefore::saved(Some(&saved(1))))
        );
        assert_eq!(
            favorite_reorder_anchor(&tiles, &saved(1), 3),
            Some(InsertBefore::APPEND)
        );
        assert_eq!(favorite_reorder_anchor(&tiles, &saved(2), 1), None);
        assert_eq!(favorite_reorder_anchor(&tiles, &saved(7), 0), None);
    }

    #[test]
    fn today_is_a_real_destination_and_no_zone_cancels() {
        // The regression: Today was not a case, so a saved row dropped in the
        // tab list matched nothing and hit the removal arm.
        assert_eq!(drop_zone(false, false, true), DropZone::Today);
        // And nothing at all must be a cancel, not a delete.
        assert_eq!(drop_zone(false, false, false), DropZone::None);
    }

    #[test]
    fn precedence_matches_the_hover_highlight() {
        // Whatever the user saw highlighted is what must happen; ambiguity
        // resolving somewhere else is how a tile "went to the wrong place".
        assert_eq!(drop_zone(true, true, true), DropZone::Favorites);
        assert_eq!(drop_zone(false, true, true), DropZone::Saved);
    }

    #[test]
    fn every_combination_resolves() {
        for f in [false, true] {
            for s in [false, true] {
                for today in [false, true] {
                    let zone = drop_zone(f, s, today);
                    // Total by construction, but pin it: a future zone added
                    // without a case would otherwise silently fall to None.
                    assert!(matches!(
                        zone,
                        DropZone::Favorites | DropZone::Saved | DropZone::Today | DropZone::None
                    ));
                    assert_eq!(zone == DropZone::None, !f && !s && !today);
                }
            }
        }
    }

    #[test]
    fn dropping_in_the_tab_list_always_leaves_the_durable_list_it_came_from() {
        // The whole complaint: it opens but "refuses to be moved back into
        // Today". Landing in the tab list has to CHANGE the row, not just
        // surface it -- and Today membership is "live AND unbound"
        // (`WindowState::today_tabs`), so leaving the row alive anywhere means
        // the tab renders under Saved no matter how it was activated.
        assert_eq!(
            durable_drop_action(DropZone::Today),
            DurableDropAction::MaterializeThenUnsave
        );
    }

    #[test]
    fn no_zone_is_the_only_outcome_that_changes_nothing() {
        for zone in [DropZone::Favorites, DropZone::Saved, DropZone::Today] {
            assert_ne!(
                durable_drop_action(zone),
                DurableDropAction::Cancel,
                "a release inside {zone:?} must do something"
            );
        }
        assert_eq!(
            durable_drop_action(DropZone::None),
            DurableDropAction::Cancel
        );
    }

    #[test]
    fn becoming_an_ordinary_tab_activates_then_removes() {
        // The sequence, pinned as data. `tangent_workspace_presentation_
        // browsertest.mm :: DroppingADurableRowInTodayLeavesALiveTabAndNoRow`
        // drives these two events against real authorities and asserts the
        // tab lands live in the space host with no durable row; this end pins
        // that they are the events the gesture actually emits, and in which
        // order. Neither half is sufficient alone -- the bug that shipped was
        // a correct-looking sequence that reached the wrong state.
        let saved_id = uuid::Uuid::from_u128(0x5A7ED);
        let target = crate::state::SavedTarget::new(
            crate::state::ProfileKey::new("Profile 1"),
            uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
            saved_id,
        );
        let events = materialize_then_unsave_events(target.clone());
        match &events {
            [
                HostEvent::SavedTabActivated { target: first },
                HostEvent::SavedTabRemoved { target: second },
            ] => {
                assert_eq!(first, &target);
                assert_eq!(second, &target);
            }
            other => panic!("activate must precede remove, got {other:?}"),
        }
    }

    #[test]
    fn every_zone_is_mapped() {
        // Exhaustive: the original table was inline guard order, so an
        // unmatched zone silently fell through to the destructive arm. A
        // missing zone must be a compile or assertion failure, not a delete.
        let mut seen = 0;
        for zone in [
            DropZone::Favorites,
            DropZone::Saved,
            DropZone::Today,
            DropZone::None,
        ] {
            let _ = durable_drop_action(zone);
            seen += 1;
        }
        assert_eq!(seen, 4);
    }

    use super::{PaintedZones, RowList, ZoneProbe};
    use gpui::{Bounds, point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// zone bounds used to survive the frame that painted them, so a
    /// drop over the place a zone used to be (a sidebar that hid) still
    /// landed in it.
    #[test]
    fn a_zone_not_painted_this_frame_cannot_be_hit() {
        let mut zones = PaintedZones::default();
        zones.record(ZoneProbe::SavedHeader, rect(0.0, 100.0, 200.0, 30.0));
        let (above, on) = (point(px(50.0), px(50.0)), point(px(50.0), px(110.0)));
        assert_eq!(zones.hit(above).zone(), super::DropZone::Favorites);
        assert_eq!(zones.hit(on).zone(), super::DropZone::Saved);
        zones.begin_frame(false);
        assert_eq!(zones.hit(above).zone(), super::DropZone::None);
        assert_eq!(zones.hit(on).zone(), super::DropZone::None);
    }

    /// An empty or collapsed Favourites section paints no grid; the drop
    /// was hit-tested against the grid, so a tab dragged up from Today had
    /// nowhere to land. The section's region is its place above the space
    /// header, whatever it paints.
    #[test]
    fn favourites_take_a_drop_with_no_grid_painted() {
        let mut zones = PaintedZones::default();
        zones.record(ZoneProbe::SavedHeader, rect(10.0, 60.0, 200.0, 34.0));
        zones.record(ZoneProbe::Today, rect(10.0, 120.0, 200.0, 300.0));
        let zone = |zones: &PaintedZones, x: f32, y: f32| zones.hit(point(px(x), px(y))).zone();
        // Empty or collapsed: header and empty state only, no grid probe.
        assert_eq!(zone(&zones, 50.0, 30.0), super::DropZone::Favorites);
        assert_eq!(zone(&zones, 50.0, 59.0), super::DropZone::Favorites);
        // The space header below it is still Saved, Today still Today.
        assert_eq!(zone(&zones, 50.0, 70.0), super::DropZone::Saved);
        assert_eq!(zone(&zones, 50.0, 150.0), super::DropZone::Today);
        // Outside the column is no zone.
        assert_eq!(zone(&zones, 250.0, 30.0), super::DropZone::None);
        // An expanded grid changes nothing about where Favourites is.
        zones.record(ZoneProbe::Favorites, rect(10.0, 20.0, 200.0, 36.0));
        assert_eq!(zone(&zones, 50.0, 10.0), super::DropZone::Favorites);
        assert_eq!(zone(&zones, 50.0, 40.0), super::DropZone::Favorites);
    }

    /// a sealed window painted the space header's drop probe, so a tab
    /// dropped under the Incognito space name was offered to Saved.
    #[test]
    fn a_sealed_window_offers_no_durable_drop() {
        let mut zones = PaintedZones::default();
        zones.begin_frame(true);
        zones.record(ZoneProbe::SavedHeader, rect(0.0, 60.0, 200.0, 30.0));
        zones.record(ZoneProbe::Favorites, rect(0.0, 0.0, 200.0, 60.0));
        zones.record(ZoneProbe::Today, rect(0.0, 100.0, 200.0, 300.0));
        zones.record_row(RowList::Saved, 0, rect(0.0, 60.0, 200.0, 28.0));
        assert_eq!(
            zones.hit(point(px(10.0), px(70.0))).zone(),
            super::DropZone::None
        );
        assert_eq!(
            zones.hit(point(px(10.0), px(30.0))).zone(),
            super::DropZone::None
        );
        assert_eq!(zones.saved_row_at(px(70.0)), None);
        assert_eq!(
            zones.hit(point(px(10.0), px(150.0))).zone(),
            super::DropZone::Today
        );
    }

    /// the Today slot was `(y - space.md) / (row + 1) + 0.5` while the
    /// list's real top pad is 1px and rows animate, nest and pair. Slots now
    /// come from the painted rows.
    #[test]
    fn slots_follow_the_painted_rows_not_an_assumed_pitch() {
        let mut zones = PaintedZones::default();
        zones.record(ZoneProbe::Today, rect(0.0, 100.0, 200.0, 400.0));
        // Row 0 at 101..129, a half-born row 1 at 130..144, a split pair
        // (rows 2 and 3) at 145..201.
        zones.record_row(RowList::Today, 0, rect(0.0, 101.0, 200.0, 28.0));
        zones.record_row(RowList::Today, 1, rect(0.0, 130.0, 200.0, 14.0));
        zones.record_row(RowList::Today, 2, rect(0.0, 145.0, 200.0, 56.0));
        zones.record_row(RowList::Today, 3, rect(0.0, 145.0, 200.0, 56.0));
        assert_eq!(zones.today_slot(px(110.0), 4), 0);
        assert_eq!(zones.today_slot(px(120.0), 4), 1);
        assert_eq!(zones.today_slot(px(140.0), 4), 2);
        // Never between the halves of a split pair.
        assert_eq!(zones.today_slot(px(170.0), 4), 2);
        assert_eq!(zones.today_slot(px(180.0), 4), 4);
        assert_eq!(zones.today_slot(px(900.0), 4), 4);
    }

    #[test]
    fn the_folder_band_is_measured_on_the_row_under_the_pointer() {
        let mut zones = PaintedZones::default();
        zones.record_row(RowList::Saved, 0, rect(16.0, 50.0, 180.0, 28.0));
        zones.record_row(RowList::Saved, 1, rect(32.0, 79.0, 164.0, 28.0));
        let (row, frac) = zones.saved_row_at(px(93.0)).unwrap();
        assert_eq!(row, 1);
        assert!((0.3..0.7).contains(&frac));
        assert_eq!(zones.saved_row_at(px(40.0)), None);
        assert_eq!(zones.saved_slot(px(70.0), 2), 1);
    }

    #[test]
    fn scroll_content_zones_are_clipped_by_the_viewport() {
        let mut zones = PaintedZones::default();
        zones.record(ZoneProbe::ScrollViewport, rect(0.0, 100.0, 200.0, 300.0));
        zones.record(ZoneProbe::Today, rect(0.0, 150.0, 200.0, 600.0));
        zones.record(ZoneProbe::SavedHeader, rect(0.0, 60.0, 200.0, 30.0));
        assert!(zones.hit(point(px(10.0), px(200.0))).today);
        assert!(!zones.hit(point(px(10.0), px(500.0))).today);
        assert!(zones.hit(point(px(10.0), px(70.0))).saved());
    }
}
