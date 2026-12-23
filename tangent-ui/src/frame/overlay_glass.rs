//! Native backdrop geometry for floating glass surfaces.
//!
//! The chrome knows the real laid-out bounds, while AppKit owns the
//! within-window backdrop view. The Secant root reports the frontmost glass
//! panel's top-down, window-local rect here, and it reaches the host only
//! when it changed.
//!
//! Whether any glass lies over the page area at all is a fact of its own
//! ([`want_page`]): the host captures the page for exactly as long.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::HostBridge;
use crate::host_event::HostEvent;thread_local! {
    /// Reduce transparency or Increase contrast is on in System Settings, as
    /// last read on this (the UI) thread: glass is then solid.
    static SOLID: Cell<bool> = const { Cell::new(false) };
}

/// Whether glass shows nothing of what lies under it.
pub(crate) fn solid() -> bool {
    SOLID.with(Cell::get)
}

/// The one write of [`solid`].
pub(crate) fn set_solid(solid: bool) {
    SOLID.with(|cell| cell.set(solid));
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct OverlayGlassGeometry {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) corner_radius: f32,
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
    /// The last [`HostEvent::PageUnderGlass`] sent.
    page_wanted: bool,
}

/// The frontmost panel the Secant overlay shows (`x, y, w, h`, corner
/// radius, window points), or none: pushed when it changed.
pub(crate) fn publish(cell: &RefCell<OverlayGlassUi>, bridge: &HostBridge, panel: Option<([f32; 4], f32)>) {
    {
        let Ok(mut ui) = cell.try_borrow_mut() else { return };
        ui.geometry = panel.map(|([x, y, w, h], corner_radius)| OverlayGlassGeometry { x, y, w, h, corner_radius });
    }
    push(cell, bridge);
}

/// Tell the host whether glass over the page area shows, when that changed.
pub(crate) fn want_page(cell: &RefCell<OverlayGlassUi>, bridge: &HostBridge, wanted: bool) {
    {
        let Ok(mut ui) = cell.try_borrow_mut() else { return };
        if ui.page_wanted == wanted {
            return;
        }
        ui.page_wanted = wanted;
    }
    bridge.emit(HostEvent::PageUnderGlass { wanted });
}

fn push(cell: &RefCell<OverlayGlassUi>, bridge: &HostBridge) {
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
