//! Native backdrop geometry for floating GPUI glass surfaces.
//!
//! GPUI knows the real laid-out bounds, while AppKit owns the within-window
//! backdrop view. Every glass panel carries a paint probe, placed by
//! [`crate::components::menu_surface`] itself so no panel can lack one. Paint
//! order is z-order, so the probe painted LAST is the frontmost panel's; the
//! root's last child emits that top-down, window-local rect only when the
//! geometry changes.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, IntoElement, Pixels, Styled};

use super::HostBridge;
use crate::host_event::HostEvent;#[derive(Clone, Copy, Debug, PartialEq)]
struct OverlayGlassGeometry {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    corner_radius: f32,
}

/// The window's one glass-geometry slot, shared by every view that paints a
/// glass panel and the root's assembler.
pub(crate) type OverlayGlass = Rc<RefCell<OverlayGlassUi>>;

#[derive(Default)]
pub(crate) struct OverlayGlassUi {
    geometry: Option<OverlayGlassGeometry>,
    /// `None` also represents the hidden state, avoiding a redundant hidden
    /// push during the first paint of a window.
    last_sent: Option<OverlayGlassGeometry>,
}

impl OverlayGlassUi {
    /// Starts a new root render. Paint probes repopulate `geometry` after
    /// layout, and the last-child assembler publishes it.
    pub(super) fn begin_frame(&mut self) {
        self.geometry = None;
    }
}

/// Overlay a zero-cost paint probe on the actual rounded panel. Bounds are
/// GPUI window-space logical pixels with the same top-left origin used by
/// mouse input and the sidebar resize-zone push. Each probe overwrites the
/// slot, so the frontmost (last painted) panel's rect is what is published.
pub(crate) fn panel_probe(cell: OverlayGlass, corner_radius: Pixels) -> impl IntoElement {
    gpui::canvas(
        move |bounds: Bounds<Pixels>, _window, _cx| {
            if let Ok(mut ui) = cell.try_borrow_mut() {
                ui.geometry = Some(OverlayGlassGeometry {
                    x: bounds.origin.x.into(),
                    y: bounds.origin.y.into(),
                    w: bounds.size.width.into(),
                    h: bounds.size.height.into(),
                    corner_radius: corner_radius.into(),
                });
            }
        },
        |_bounds, _prepaint, _window, _cx| {},
    )
    .absolute()
    .inset_0()
}

fn push_if_changed(cell: &RefCell<OverlayGlassUi>, bridge: &HostBridge) {
    let (event, debug_geometry) = {
        let mut ui = cell.borrow_mut();
        match (ui.geometry, ui.last_sent) {
            (Some(geometry), previous) if previous != Some(geometry) => {
                ui.last_sent = Some(geometry);
                (
                    Some(HostEvent::SiteMenuGlass {
                        visible: true,
                        x: geometry.x,
                        y: geometry.y,
                        w: geometry.w,
                        h: geometry.h,
                        corner_radius: geometry.corner_radius,
                    }),
                    Some(geometry),
                )
            }
            (None, Some(_)) => {
                ui.last_sent = None;
                (
                    Some(HostEvent::SiteMenuGlass {
                        visible: false,
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                        corner_radius: 0.0,
                    }),
                    None,
                )
            }
            _ => (None, ui.geometry),
        }
    };
    if let Some(event) = event {
        log::debug!("overlay glass push: geometry={debug_geometry:?}");
        // The cell borrow ended above. HostBridge defers the callback to the
        // dispatch FIFO, so no RefCell borrow spans host re-entry.
        bridge.emit(event);
    }
}

/// Last child of the root: runs after the panel probes and emits only when the
/// frontmost surface's rect (or visibility) changed, never merely per paint.
pub(super) fn assembler(cell: OverlayGlass, bridge: HostBridge) -> impl IntoElement {
    gpui::canvas(
        |_bounds, _window, _cx| {},
        move |_bounds, _prepaint, _window, _cx| push_if_changed(&cell, &bridge),
    )
    .absolute()
    .inset_0()
}
