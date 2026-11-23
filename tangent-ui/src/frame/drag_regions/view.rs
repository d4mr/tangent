//! The drag-region paint probes as GPUI canvases.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{IntoElement, Styled};

use super::super::HostBridge;
use super::super::drag::DragUi;
use super::{DragProbe, DragRegionUi, GeometrySource, compute_drag_zones, push_drag_zones, snapshot};

/// A paint probe recording its own bounds into the shared cell, overlaying
/// the probed element (`absolute().inset_0()` — the parent must be
/// positioned). For [`DragProbe::SidebarContentTop`] use
/// [`drag_region_flow_probe`] instead.
pub(crate) fn drag_region_probe(
    cell: Rc<RefCell<DragRegionUi>>,
    probe: DragProbe,
) -> impl IntoElement {
    probe_canvas(cell, probe).absolute().inset_0()
}

/// The in-flow variant: a zero-height, full-width marker placed as the FIRST
/// child of the sidebar column — its top edge is where content begins.
pub(crate) fn drag_region_flow_probe(
    cell: Rc<RefCell<DragRegionUi>>,
    probe: DragProbe,
) -> impl IntoElement {
    probe_canvas(cell, probe)
        .w_full()
        .h(gpui::px(0.0))
        .flex_none()
}

fn probe_canvas(cell: Rc<RefCell<DragRegionUi>>, probe: DragProbe) -> gpui::Canvas<()> {
    gpui::canvas(
        move |bounds, _window, _cx| {
            if let Ok(mut ui) = cell.try_borrow_mut()
                && ui.source == GeometrySource::Gpui
            {
                match probe {
                    DragProbe::NavCluster => ui.nav_cluster = Some(bounds.into()),
                    DragProbe::UrlPill => ui.url_pill = Some(bounds.into()),
                    DragProbe::CopyButton => ui.copy_button = Some(bounds.into()),
                    DragProbe::RightCluster => ui.right_cluster = Some(bounds.into()),
                    DragProbe::SiteMenuButton => ui.site_menu_button = Some(bounds.into()),
                    DragProbe::Strip => ui.strip = Some(bounds.into()),
                    DragProbe::Gutter => ui.gutter = Some(bounds.into()),
                    DragProbe::ToggleButton => ui.toggle_button = Some(bounds.into()),
                    DragProbe::SidebarContentTop => {
                        ui.sidebar_content_top = Some(bounds.top().into());
                    }
                }
            }
        },
        |_bounds, _prepaint, _window, _cx| {},
    )
}

/// The root render's LAST child: a paint probe that runs after every other
/// probe of the frame has written this frame's bounds, assembles the zones,
/// and pushes on change. Paint-time (not render-time) so pure-scroll layout
/// changes — which repaint without re-rendering the entity — still move the
/// below-last-row zone. Rc cells + a bridge clone only, per the paint-probe
/// idiom: no entity access from inside paint.
pub(crate) fn drag_zone_assembler(
    cell: Rc<RefCell<DragRegionUi>>,
    drag_ui: Rc<RefCell<DragUi>>,
    bridge: HostBridge,
) -> impl IntoElement {
    gpui::canvas(
        |_bounds, _window, _cx| {},
        move |_bounds, _prepaint, _window, _cx| {
            let zones = compute_drag_zones(&snapshot(&cell, &drag_ui));
            push_drag_zones(&cell, &bridge, zones, GeometrySource::Gpui);
        },
    )
    .absolute()
    .inset_0()
}
