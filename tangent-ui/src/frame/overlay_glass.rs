//! Native backdrop geometry for floating GPUI glass surfaces.
//!
//! GPUI knows the real laid-out bounds, while AppKit owns the within-window
//! backdrop view. Every glass panel carries a probe, placed by
//! [`crate::components::menu_surface`] itself so no panel can lack one. The
//! probes record in prepaint, in tree order, which is z-order, so the probe
//! recorded LAST is the frontmost panel's; the root's last child emits that
//! top-down, window-local rect during paint, only when it changed.
//!
//! Prepaint runs for a `.invisible()` subtree too (only its paint is
//! skipped), so a glass panel must be in the tree only while it is shown.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostBridge;
use crate::host_event::HostEvent;mod view;

pub(crate) use view::panel_probe;
pub(super) use view::assembler;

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
}

impl OverlayGlassUi {
    /// Starts a new root render. Paint probes repopulate `geometry` after
    /// layout, and the last-child assembler publishes it.
    pub(super) fn begin_frame(&mut self) {
        self.geometry = None;
    }

    /// Whether a glass panel recorded itself in this frame's prepaint. Read
    /// during paint, it is this frame's fact, not the last one's.
    pub(super) fn panel_on_screen(&self) -> bool {
        self.geometry.is_some()
    }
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

pub(super) fn push_if_changed(cell: &RefCell<OverlayGlassUi>, bridge: &HostBridge) {
    if cell.try_borrow().is_ok_and(|ui| ui.secant) {
        return;
    }
    push(cell, bridge);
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
