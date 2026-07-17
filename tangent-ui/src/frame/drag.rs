//! Tab drag state machine, drop zones, and the drag ghost.

use super::*;
use crate::host_event::{HapticPattern, HostEvent};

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
    /// While a List drag hovers the saved area: the insertion slot within the
    /// saved rows (`len` = end). Drives the saved-side insertion line.
    pub(super) saved_insert_slot: Option<usize>,
    /// Which drop zone the drag currently hovers (0 none / 1 favorites /
    /// 2 saved / 3 today-list) — haptics fire on transitions only.
    pub(super) drag_hover_zone: u8,
}

impl BrowserFrame {
    pub(super) fn begin_tab_drag(
        &mut self,
        tab_id: uuid::Uuid,
        title: &str,
        url: &str,
        favicon_png: Option<std::sync::Arc<Vec<u8>>>,
        source: crate::state::DragSource,
        position: gpui::Point<gpui::Pixels>,
    ) {
        let mut ui = self.drag_ui.borrow_mut();
        ui.tab_drag = Some(crate::state::TabDrag {
            tab_id,
            title: title.to_string(),
            url: url.to_string(),
            favicon_png,
            source,
            started_at: position,
            position,
            active: false,
        });
        ui.drag_insert_slot = None;
        ui.drag_hover_zone = 0;
    }

    pub(super) fn update_tab_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.drag_ui.borrow().tab_drag.is_none() {
            return;
        }
        // Row counts for the insertion-slot math, read from the host-pushed
        // WindowState under its own scoped borrow (the drag cell and the
        // window state are separate RefCells; neither borrow may span the
        // emit below). Counts cover the ACTIVE space only — the rows the
        // sidebar actually renders (`state.tabs` is the profile-wide union,
        // space-tagged).
        let (regular_count, saved_count) = {
            let state = self.state.borrow();
            (
                state
                    .active_space_id
                    .map(|id| {
                        state
                            .tabs_for_space(id)
                            .filter(|tab| !tab.is_pinned)
                            .count()
                    })
                    .unwrap_or(0),
                state
                    .saved_tabs
                    .iter()
                    .filter(|saved| {
                        Some(saved.space_id) == state.active_space_id && !saved.is_favorite
                    })
                    .count(),
            )
        };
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
                let over_saved_rows = ui.saved_zone_bounds.is_some_and(|bounds| in_viewport(&bounds));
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

                // Insertion slot within the saved rows while a Today tab
                // hovers the saved area (line + slot haptics, mirroring the
                // list-side feel).
                let saved_slot = if drag.source == crate::state::DragSource::List && over_saved {
                    if over_saved_rows {
                        ui.saved_zone_bounds.map(|zone_bounds| {
                            let row_h: f32 = f32::from(self.theme.metrics.sidebar_row_height);
                            // The zone is the rows themselves (the header is
                            // fixed chrome above the scroll region).
                            let y: f32 = (position.y - zone_bounds.top()).into();
                            ((y / row_h + 0.5).floor().max(0.0) as usize).min(saved_count)
                        })
                    } else {
                        // Hovering the header: insert at the top of the list.
                        Some(0)
                    }
                } else {
                    None
                };
                if saved_slot != ui.saved_insert_slot {
                    ui.saved_insert_slot = saved_slot;
                    if saved_slot.is_some() && haptic.is_none() {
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
            let (drag, slot, saved_slot, over_favorites, over_saved) = {
                let mut ui = self.drag_ui.borrow_mut();
                let Some(drag) = ui.tab_drag.take() else {
                    return;
                };
                let slot = ui.drag_insert_slot.take();
                let saved_slot = ui.saved_insert_slot.take();
                ui.drag_hover_zone = 0;
                let over_favorites = ui
                    .favorites_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                // Same union + viewport clip as update_tab_drag: the header
                // is fixed chrome, the rows are (clipped) scroll content.
                let over_saved = ui
                    .saved_header_bounds
                    .is_some_and(|bounds| bounds.contains(&position))
                    || (ui.saved_zone_bounds.is_some_and(|bounds| bounds.contains(&position))
                        && ui
                            .scroll_viewport_bounds
                            .is_none_or(|viewport| viewport.contains(&position)));
                (drag, slot, saved_slot, over_favorites, over_saved)
            };
            // Union-index map for reorders, read from the host-pushed
            // WindowState under its own scoped borrow. Indices are within
            // the ACTIVE space's list (pinned + regular) — the list the host
            // enumerates for `TabReordered` targets; `state.tabs` is the
            // profile-wide union, space-tagged, so filter to the space first.
            let (regs, cur) = {
                let state = self.state.borrow();
                let space_tabs: Vec<&crate::state::Tab> = state
                    .active_space_id
                    .map(|id| state.tabs_for_space(id).collect())
                    .unwrap_or_default();
                let regs: Vec<usize> = space_tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, tab)| !tab.is_pinned)
                    .map(|(space_ix, _)| space_ix)
                    .collect();
                let cur = space_tabs
                    .iter()
                    .filter(|tab| !tab.is_pinned)
                    .position(|tab| tab.id == drag.tab_id);
                (regs, cur)
            };

            if !drag.active {
                // Plain click. List/Favorites tabs already selected on the
                // mouse-down; a saved tab ACTIVATES on click-up (so a
                // drag-out doesn't also open it) — the host focuses its live
                // materialization or loads one.
                if matches!(drag.source, DragSource::Saved | DragSource::SavedFavorite) {
                    events.push(HostEvent::SavedTabActivated {
                        saved_id: drag.tab_id.to_string(),
                    });
                }
            } else {
                let drop_event = match drag.source {
                    DragSource::List if over_favorites => Some(HostEvent::TabPinToggled {
                        tab_id: drag.tab_id.to_string(),
                    }),
                    DragSource::List if over_saved => Some(HostEvent::TabSaveRequested {
                        tab_id: drag.tab_id.to_string(),
                        index: saved_slot.unwrap_or(usize::MAX).min(u32::MAX as usize),
                    }),
                    DragSource::List => slot.and_then(|slot| {
                        // Reorder within the Today list: map the insertion
                        // slot to the tab's FINAL index in the union list the
                        // host enumerates (regs[] holds union indices).
                        let cur = cur?;
                        if slot == cur || slot == cur + 1 {
                            return None; // dropped back where it was
                        }
                        let final_pos = if slot > cur { slot - 1 } else { slot };
                        let to_index = *regs.get(final_pos)?;
                        Some(HostEvent::TabReordered {
                            tab_id: drag.tab_id.to_string(),
                            to_index,
                        })
                    }),
                    DragSource::Favorites if !over_favorites => {
                        // Unpin; when dropped at a specific list slot (not the
                        // end), follow with a positioned reorder so the tab
                        // lands exactly where the insertion line showed.
                        events.push(HostEvent::TabPinToggled {
                            tab_id: drag.tab_id.to_string(),
                        });
                        if let Some(&target_union) = slot.and_then(|s| regs.get(s)) {
                            events.push(HostEvent::TabReordered {
                                tab_id: drag.tab_id.to_string(),
                                to_index: target_union,
                            });
                        }
                        events.push(HostEvent::Haptic {
                            pattern: HapticPattern::LevelChange,
                        });
                        None
                    }
                    DragSource::Saved if !over_saved => Some(HostEvent::SavedTabRemoved {
                        saved_id: drag.tab_id.to_string(),
                    }),
                    DragSource::SavedFavorite if !over_favorites => {
                        Some(HostEvent::SavedTabFavoriteChanged {
                            saved_id: drag.tab_id.to_string(),
                            favorite: false,
                        })
                    }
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
