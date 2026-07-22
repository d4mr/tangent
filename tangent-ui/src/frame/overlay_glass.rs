//! Native backdrop geometry for floating GPUI glass surfaces.
//!
//! GPUI knows the real laid-out bounds, while AppKit owns the within-window
//! backdrop view. Each supported panel carries a paint probe; the root's last
//! paint probe selects the frontmost open surface and emits its top-down,
//! window-local rect only when that geometry changes.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, IntoElement, Pixels, Styled};

use super::HostBridge;
use crate::host_event::HostEvent;#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverlayGlassSurface {
    Palette,
    ThemePicker,
    SiteMenu,
    SpaceMenu,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct OverlayGlassGeometry {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    corner_radius: f32,
}

#[derive(Default)]
pub(super) struct OverlayGlassUi {
    desired: Option<OverlayGlassSurface>,
    geometry: Option<OverlayGlassGeometry>,
    /// `None` also represents the hidden state, avoiding a redundant hidden
    /// push during the first paint of a window.
    last_sent: Option<OverlayGlassGeometry>,
}

impl OverlayGlassUi {
    /// Starts a new root render. Paint probes repopulate `geometry` after
    /// layout, and the last-child assembler publishes it.
    pub(super) fn begin_frame(&mut self, desired: Option<OverlayGlassSurface>) {
        self.desired = desired;
        self.geometry = None;
    }
}

/// Overlay a zero-cost paint probe on the actual rounded panel. Bounds are
/// GPUI window-space logical pixels with the same top-left origin used by
/// mouse input and the sidebar resize-zone push.
pub(super) fn panel_probe(
    cell: Rc<RefCell<OverlayGlassUi>>,
    surface: OverlayGlassSurface,
    corner_radius: Pixels,
) -> impl IntoElement {
    gpui::canvas(
        move |bounds: Bounds<Pixels>, _window, _cx| {
            if let Ok(mut ui) = cell.try_borrow_mut() {
                if ui.desired == Some(surface) {
                    ui.geometry = Some(OverlayGlassGeometry {
                        x: bounds.origin.x.into(),
                        y: bounds.origin.y.into(),
                        w: bounds.size.width.into(),
                        h: bounds.size.height.into(),
                        corner_radius: corner_radius.into(),
                    });
                }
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
pub(super) fn assembler(
    cell: Rc<RefCell<OverlayGlassUi>>,
    bridge: HostBridge,
) -> impl IntoElement {
    gpui::canvas(
        |_bounds, _window, _cx| {},
        move |_bounds, _prepaint, _window, _cx| push_if_changed(&cell, &bridge),
    )
    .absolute()
    .inset_0()
}
