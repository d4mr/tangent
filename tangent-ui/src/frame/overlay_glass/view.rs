//! The glass geometry probes as GPUI canvases.

use gpui::{Bounds, IntoElement, Pixels, Styled};

use super::super::HostBridge;
use super::{OverlayGlass, OverlayGlassGeometry, push_if_changed};

/// Overlay a zero-cost probe on the actual rounded panel. Bounds are GPUI
/// window-space logical pixels with the same top-left origin used by mouse
/// input and the sidebar resize-zone push. Each probe overwrites the slot, so
/// the frontmost (last recorded) panel's rect is what is published.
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

/// Last child of the root: runs after the panel probes and emits only when the
/// frontmost surface's rect (or visibility) changed, never merely per paint.
pub(crate) fn assembler(cell: OverlayGlass, bridge: HostBridge) -> impl IntoElement {
    gpui::canvas(
        |_bounds, _window, _cx| {},
        move |_bounds, _prepaint, _window, _cx| push_if_changed(&cell, &bridge),
    )
    .absolute()
    .inset_0()
}
