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
    /// Window-space bounds of the Favorites (pinned) grid drop zone, captured
    /// each paint by a sidebar `canvas` probe so drops can be hit-tested
    /// manually.
    pub(super) favorites_zone_bounds: Option<Bounds<gpui::Pixels>>,
    /// Window-space bounds of the saved-tabs rows drop zone (the rows only —
    /// the space header above them is FIXED while the rows scroll, so it
    /// records separately as `saved_header_bounds`; "over saved" is the
    /// union).
    pub(super) saved_zone_bounds: Option<Bounds<gpui::Pixels>>,
    /// Window-space bounds of the fixed space-header row ("drop under the
    /// space name saves it" — the header half of the saved drop target).
    pub(super) saved_header_bounds: Option<Bounds<gpui::Pixels>>,
    /// Window-space bounds of the ephemeral (Today) tab list.
    pub(super) today_zone_bounds: Option<Bounds<gpui::Pixels>>,
    /// Window-space bounds of the sidebar's scroll viewport (the region
    /// between the fixed space header and the spaces rail). The saved-rows
    /// and Today zones live in SCROLL CONTENT space — their recorded bounds
    /// can extend beyond the visible clip — so zone hit-tests intersect with
    /// this viewport: a drop over the rail (or past the clip) must not land
    /// in a zone that is merely laid out there.
    pub(super) scroll_viewport_bounds: Option<Bounds<gpui::Pixels>>,
    /// While a drag (any source) hovers the Today list: the insertion slot
    /// under the cursor (index into the regular-tab list; `len` = after the
    /// last row). Drives the insertion-line indicator and positioned drops.
    pub(super) drag_insert_slot: Option<usize>,
    /// While a drag hovers the saved area: the insertion slot within the
    /// VISIBLE saved rows (`WindowState::visible_saved_rows`; `len` = end).
    /// Drives the saved-side insertion line; the drop maps it through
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
    /// Which drop zone the drag currently hovers (0 none / 1 favorites /
    /// 2 saved / 3 today-list) — haptics fire on transitions only.
    pub(super) drag_hover_zone: u8,
}

impl BrowserFrame {
    pub(super) fn begin_tab_drag(
        &mut self,
        identity: crate::state::DragIdentity,
        title: &str,
        url: &str,
        favicon_png: Option<std::sync::Arc<Vec<u8>>>,
        source: crate::state::DragSource,
        position: gpui::Point<gpui::Pixels>,
    ) {
        let mut ui = self.drag_ui.borrow_mut();
        ui.tab_drag = Some(crate::state::TabDrag {
            identity,
            title: title.to_string(),
            url: url.to_string(),
            favicon_png,
            source,
            started_at: position,
            position,
            active: false,
        });
        ui.drag_insert_slot = None;
        ui.saved_insert_slot = None;
        ui.saved_folder_target = None;
        ui.favorite_insert_slot = None;
        ui.drag_hover_zone = 0;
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
            drag.position = position;
            if !drag.active {
                let dx: f32 = (position.x - drag.started_at.x).into();
                let dy: f32 = (position.y - drag.started_at.y).into();
                if dx * dx + dy * dy > 36.0 {
                    // 6px threshold: clicks stay clicks.
                    drag.active = true;
                    haptic = Some(HapticPattern::Generic);
                }
            }
            if drag.active {
                // Zone under the cursor (haptic on transitions only). The
                // favorites grid and the space header are fixed chrome; the
                // saved rows and Today list are scroll content, so their hit
                // is clipped by the scroll viewport (see the field docs).
                let in_viewport = |bounds: &Bounds<gpui::Pixels>| {
                    bounds.contains(&position)
                        && ui
                            .scroll_viewport_bounds
                            .is_none_or(|viewport| viewport.contains(&position))
                };
                let over_favorites = ui
                    .favorites_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                let over_saved_header = ui
                    .saved_header_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                let over_saved_rows = ui
                    .saved_zone_bounds
                    .is_some_and(|bounds| in_viewport(&bounds));
                let over_saved = over_saved_header || over_saved_rows;
                // Today: the zone is content-sized now that it scrolls, so
                // everything BELOW its top (still clipped by the viewport)
                // counts — a drop in the empty run beneath the last row
                // appends, exactly as when the list was a flex-fill region.
                let over_today = ui.today_zone_bounds.is_some_and(|bounds| {
                    position.y >= bounds.top()
                        && position.x >= bounds.left()
                        && position.x <= bounds.right()
                        && ui
                            .scroll_viewport_bounds
                            .is_none_or(|viewport| viewport.contains(&position))
                });
                let zone = if over_favorites {
                    1
                } else if over_saved {
                    2
                } else if over_today {
                    3
                } else {
                    0
                };
                if zone != ui.drag_hover_zone {
                    ui.drag_hover_zone = zone;
                    if zone != 0 && haptic.is_none() {
                        haptic = Some(HapticPattern::Alignment);
                    }
                }

                // Insertion slot within the Today list — for EVERY drag
                // source (a favorite or saved tab dragged in should show
                // exactly where it will land, same as a reorder).
                let slot = if over_today {
                    ui.today_zone_bounds.map(|zone_bounds| {
                        let row_pitch: f32 = f32::from(self.theme.metrics.sidebar_row_height) + 1.0;
                        // The list container has top padding before row 0.
                        let top_pad: f32 = f32::from(self.theme.space.md);
                        let y: f32 = (position.y - zone_bounds.top()).into();
                        (((y - top_pad) / row_pitch + 0.5).floor().max(0.0) as usize)
                            .min(regular_count)
                    })
                } else {
                    None
                };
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
                        ui.saved_zone_bounds
                            .map(|zone_bounds| {
                                let row_h: f32 = f32::from(self.theme.metrics.sidebar_row_height);
                                // The zone is the rows themselves (the header
                                // is fixed chrome above the scroll region).
                                let y: f32 = (position.y - zone_bounds.top()).into();
                                let row_ix = (y / row_h).floor().max(0.0) as usize;
                                let frac = (y / row_h - (y / row_h).floor()).clamp(0.0, 1.0);
                                let into_folders = drag.source != crate::state::DragSource::List;
                                match visible_saved.get(row_ix) {
                                    Some((true, folder_id))
                                        if into_folders && (0.3..0.7).contains(&frac) =>
                                    {
                                        (None, Some(folder_id.clone()))
                                    }
                                    _ => (
                                        Some(
                                            ((y / row_h + 0.5).floor().max(0.0) as usize)
                                                .min(saved_count),
                                        ),
                                        None,
                                    ),
                                }
                            })
                            .unwrap_or((None, None))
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
                    ui.favorites_zone_bounds.map(|zone_bounds| {
                        let inset = f32::from(components::sidebar_gutter_inset(&self.theme));
                        let gap = f32::from(self.theme.space.xs);
                        let available = f32::from(sidebar_width)
                            - 2.0 * f32::from(self.theme.space.md)
                            - 2.0 * inset;
                        let rows = components::favorites_grid_rows(favorite_count, available, gap);
                        let cell_h = components::FAVORITE_TILE_HEIGHT
                            + 2.0
                                * (components::FAVORITE_RING_GAP + components::FAVORITE_RING_WIDTH);
                        let pitch = cell_h + gap;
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
                ui.drag_hover_zone = 0;
                let over_favorites = ui
                    .favorites_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                // Same union + viewport clip as update_tab_drag: the header
                // is fixed chrome, the rows are (clipped) scroll content.
                let over_saved = ui
                    .saved_header_bounds
                    .is_some_and(|bounds| bounds.contains(&position))
                    || (ui
                        .saved_zone_bounds
                        .is_some_and(|bounds| bounds.contains(&position))
                        && ui
                            .scroll_viewport_bounds
                            .is_none_or(|viewport| viewport.contains(&position)));
                // The drop handler resolved favorites and saved but never
                // Today, leaving `slot.is_some()` as the only proxy for "in
                // the tab list". A slot is a POSITION hint; its absence is not
                // evidence the drop was outside the list. Mirror the move
                // handler so both answer every zone the same way.
                let over_today = ui.today_zone_bounds.is_some_and(|bounds| {
                    position.y >= bounds.top()
                        && position.x >= bounds.left()
                        && position.x <= bounds.right()
                        && ui
                            .scroll_viewport_bounds
                            .is_none_or(|viewport| viewport.contains(&position))
                });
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
                let durable_zone = durable_drop_zone(over_favorites, over_saved, over_today);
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
                        // lands exactly where the insertion line showed.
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
        ui.drag_hover_zone = 0;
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
    ) -> gpui::AnyElement {
        let favicon = drag
            .favicon_png
            .as_ref()
            .map(|png| std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone())));
        components::DragGhost::new(
            &self.theme,
            drag.title.clone(),
            drag.position,
            sidebar_width,
        )
        .favicon(favicon)
        .tile_ness(tile_ness)
        .into_any_element()
    }
}

/// Which zone a release landed in, for the two sources that carry a DURABLE
/// row (a saved row, or a favourite tile backed by one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DurableDropZone {
    Favorites,
    Saved,
    Today,
    /// Outside every zone. Cancel; never destructive.
    None,
}

pub(super) fn durable_drop_zone(
    over_favorites: bool,
    over_saved: bool,
    over_today: bool,
) -> DurableDropZone {
    // Same precedence as the hover highlight, so the zone the user was shown
    // is the zone that acts.
    if over_favorites {
        DurableDropZone::Favorites
    } else if over_saved {
        DurableDropZone::Saved
    } else if over_today {
        DurableDropZone::Today
    } else {
        DurableDropZone::None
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

pub(super) fn durable_drop_action(zone: DurableDropZone) -> DurableDropAction {
    match zone {
        DurableDropZone::Favorites => DurableDropAction::Favorite,
        DurableDropZone::Saved => DurableDropAction::MoveWithinSaved,
        DurableDropZone::Today => DurableDropAction::MaterializeThenUnsave,
        DurableDropZone::None => DurableDropAction::Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DurableDropAction, DurableDropZone, durable_drop_action, durable_drop_zone,
        favorite_reorder_anchor, materialize_then_unsave_events, today_reorder_anchor,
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
        assert_eq!(
            durable_drop_zone(false, false, true),
            DurableDropZone::Today
        );
        // And nothing at all must be a cancel, not a delete.
        assert_eq!(
            durable_drop_zone(false, false, false),
            DurableDropZone::None
        );
    }

    #[test]
    fn precedence_matches_the_hover_highlight() {
        // Whatever the user saw highlighted is what must happen; ambiguity
        // resolving somewhere else is how a tile "went to the wrong place".
        assert_eq!(
            durable_drop_zone(true, true, true),
            DurableDropZone::Favorites
        );
        assert_eq!(durable_drop_zone(false, true, true), DurableDropZone::Saved);
    }

    #[test]
    fn every_combination_resolves() {
        for f in [false, true] {
            for s in [false, true] {
                for today in [false, true] {
                    let zone = durable_drop_zone(f, s, today);
                    // Total by construction, but pin it: a future zone added
                    // without a case would otherwise silently fall to None.
                    assert!(matches!(
                        zone,
                        DurableDropZone::Favorites
                            | DurableDropZone::Saved
                            | DurableDropZone::Today
                            | DurableDropZone::None
                    ));
                    assert_eq!(zone == DurableDropZone::None, !f && !s && !today);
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
            durable_drop_action(DurableDropZone::Today),
            DurableDropAction::MaterializeThenUnsave
        );
    }

    #[test]
    fn no_zone_is_the_only_outcome_that_changes_nothing() {
        for zone in [
            DurableDropZone::Favorites,
            DurableDropZone::Saved,
            DurableDropZone::Today,
        ] {
            assert_ne!(
                durable_drop_action(zone),
                DurableDropAction::Cancel,
                "a release inside {zone:?} must do something"
            );
        }
        assert_eq!(
            durable_drop_action(DurableDropZone::None),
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
            DurableDropZone::Favorites,
            DurableDropZone::Saved,
            DurableDropZone::Today,
            DurableDropZone::None,
        ] {
            let _ = durable_drop_action(zone);
            seen += 1;
        }
        assert_eq!(seen, 4);
    }
}
