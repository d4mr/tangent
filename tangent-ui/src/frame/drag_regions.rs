//! Window drag handles: the dead chrome regions where a mouse-down moves the
//! WINDOW.
//!
//! The chrome is the only layer that knows where interactive elements
//! actually laid out, so it derives the drag-region rects from real bounds
//! (the Secant root's keyed elements: the top bar's clusters, the sidebar's
//! first content element, its toggle button), assembles them after each
//! layout, and pushes them to the host only on change ([`HostEvent::WindowDragZones`], deferred-FIFO like every
//! chrome→host message). The host side mirrors the sidebar resize zone's
//! shape (`SetSidebarResizeZoneGpuiMac`): `TangentBrowserView` stores the
//! rects on the chrome's NSView, whose `hitTest` claims them while
//! otherwise click-through, and whose `mouseDown:` starts the native window
//! drag (`performWindowDragWithEvent:` — momentum, Spaces dragging — with
//! the double-click titlebar action replicated from the system preference).
//!
//! Interactive elements always win, twice over: the zones are computed as
//! the COMPLEMENT of probed interactive bounds (with a small margin), and
//! whenever the frame is in any state where stale probes could lie — an
//! overlay open, a drag or resize live, layout mid-animation — the zones
//! are pushed empty instead (the root writes `enabled` each tick).
//! The sidebar resize strip and the palette-time mouse intercept
//! additionally outrank the zones inside the host view's own mouse-down
//! ordering.

use std::cell::RefCell;

use crate::ui_types::{Bounds, Pixels};

use super::HostBridge;
use crate::host_event::{DragZone, HostEvent};

/// Margin (logical px) kept between a drag zone and any adjacent interactive
/// bounds, so a click on a control's very edge can never start a window drag.
const MARGIN: f32 = 2.0;

/// Half-width of the host's sidebar-resize zone (`SetSidebarResizeZoneGpuiMac`
/// publishes a 12px strip straddling the island's left edge). Drag zones stay
/// clear of the full strip so the resize grab always wins at the edge.
pub(super) const RESIZE_STRIP_HALF: f32 = 6.0;

/// Zones narrower or shorter than this are dropped: a sliver is useless as a
/// grab target and only risks swallowing edge clicks.
const MIN_ZONE: f32 = 4.0;

/// The window-drag dead zones' cell, shared between the root frame, which
/// writes the flags and window geometry each tick, and the Secant root,
/// which writes the laid-out bounds and pushes the assembled zones on
/// change. No borrow of it is held across anything.
#[derive(Default)]
pub(crate) struct DragRegionUi {
    // --- Root probe ---
    /// The chrome sidebar-toggle button beside the traffic lights. The root
    /// clears it every render while the sidebar is collapsed (the button is
    /// not built then). The traffic lights themselves need no probe: AppKit
    /// hit-tests the titlebar buttons before the content view's subviews,
    /// so they win over any zone by construction.
    pub toggle_button: Option<Bounds<Pixels>>,

    // --- Render-written assembly state (root render, every frame) ---
    /// False forces an empty push: any overlay/animation/drag state where
    /// probed bounds might not describe what is on screen.
    pub enabled: bool,
    /// The inline sidebar is showing at its full width with fresh probes
    /// (expanded, or auto-hide currently peeked).
    pub sidebar_expanded: bool,
    /// Collapsed / auto-hidden: claim the full-height 8px frame-edge strip
    /// (`WindowState::effective_sidebar_width`'s collapsed value) instead of
    /// the sidebar zones.
    pub edge_strip: bool,
    /// Window size (logical px), for the edge strip's height.
    pub window: (f32, f32),
    /// `WindowState::effective_sidebar_width` at render time.
    pub sidebar_width: f32,

    /// The last zone set actually emitted — the dedup for the push.
    pub last_sent: Option<Vec<DragZone>>,
}

/// The keys the root gives the elements the zones are cut around.
pub(crate) mod probe_keys {
    pub(crate) const NAV_CLUSTER: &str = "drag-nav-cluster";
    pub(crate) const URL_PILL: &str = "drag-url-pill";
    pub(crate) const COPY_BUTTON: &str = "drag-copy-button";
    pub(crate) const RIGHT_CLUSTER: &str = "drag-right-cluster";
    pub(crate) const STRIP: &str = "drag-strip";
    pub(crate) const GUTTER: &str = "drag-gutter";
    pub(crate) const TOGGLE_BUTTON: &str = "drag-toggle-button";
    /// Its top edge is where the sidebar's content begins.
    pub(crate) const SIDEBAR_CONTENT: &str = "drag-sidebar-content";
    pub(crate) const SCROLL_VIEWPORT: &str = "drag-scroll-viewport";
    /// Its top edge is where the sidebar's scrolling run ends (the space
    /// rail and notices below it are controls, never a zone), for a
    /// sidebar whose scroll viewport is not keyed itself.
    pub(crate) const SIDEBAR_FOOTER: &str = "drag-sidebar-footer";
    /// Its bottom edge is the Today list's.
    pub(crate) const TODAY: &str = "drag-today";
    /// Sidebar URL Bar mode: compact Back/Forward/Reload cluster inside `lights`.
    pub(crate) const SIDEBAR_NAV_CLUSTER: &str = "drag-sidebar-nav-cluster";
    /// Sidebar URL Bar mode: the address capsule directly below `lights`.
    pub(crate) const SIDEBAR_URL_BAR: &str = "drag-sidebar-url-bar";
    /// Every probe key.
    pub(crate) const KEYS: [&str; 15] = [
        NAV_CLUSTER,
        URL_PILL,
        COPY_BUTTON,
        RIGHT_CLUSTER,
        STRIP,
        GUTTER,
        TOGGLE_BUTTON,
        SIDEBAR_CONTENT,
        SCROLL_VIEWPORT,
        SIDEBAR_FOOTER,
        TODAY,
        TOP_BAR,
        SIDEBAR,
        SIDEBAR_NAV_CLUSTER,
        SIDEBAR_URL_BAR,
    ];
    /// Secant's top bar (secant-kit `top_bar`) and sidebar (`sidebar`),
    /// whose own parts are keyed by the kit: [`KIT_PARTS`] names them.
    pub(crate) const TOP_BAR: &str = "drag-top-bar";
    pub(crate) const SIDEBAR: &str = "drag-sidebar";
    /// The kit's parts: the probe-keyed element they sit in, their kit key,
    /// and the probe each is part of (several make one probe: their union).
    pub(crate) const KIT_PARTS: [(&str, &str, &str); 12] = [
        (SIDEBAR, secant_kit::chrome::SIDEBAR_BODY, SCROLL_VIEWPORT),
        (TOP_BAR, "gutter", GUTTER),
        (TOP_BAR, "toolbar", STRIP),
        (TOP_BAR, "back", NAV_CLUSTER),
        (TOP_BAR, "forward", NAV_CLUSTER),
        (TOP_BAR, "reload", NAV_CLUSTER),
        (TOP_BAR, "site-settings", RIGHT_CLUSTER),
        (TOP_BAR, "zoom", RIGHT_CLUSTER),
        (
            TOP_BAR,
            super::super::secant_top_bar::TRANSLATION_BUTTON,
            RIGHT_CLUSTER,
        ),
        // The app's split button, last in the bar's end cluster.
        (
            TOP_BAR,
            super::super::secant_top_bar::SPLIT_BUTTON,
            RIGHT_CLUSTER,
        ),
        // A split pane's close button, after it.
        (
            TOP_BAR,
            super::super::secant_top_bar::PANE_CLOSE,
            RIGHT_CLUSTER,
        ),
        (URL_PILL, "copy", COPY_BUTTON),
    ];
}

/// The chrome geometry a Secant root reports: the rects of the elements
/// keyed with [`probe_keys`], window-space logical px.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ChromeGeometry {
    pub nav_cluster: Option<[f32; 4]>,
    pub url_pill: Option<[f32; 4]>,
    pub copy_button: Option<[f32; 4]>,
    pub right_cluster: Option<[f32; 4]>,
    pub strip: Option<[f32; 4]>,
    pub gutter: Option<[f32; 4]>,
    pub toggle_button: Option<[f32; 4]>,
    pub sidebar_content: Option<[f32; 4]>,
    pub scroll_viewport: Option<[f32; 4]>,
    pub today: Option<[f32; 4]>,
    pub sidebar_footer: Option<[f32; 4]>,
    pub sidebar_nav_cluster: Option<[f32; 4]>,
    pub sidebar_url_bar: Option<[f32; 4]>,
}

impl ChromeGeometry {
    /// Read each keyed element's rect through `rect_of_key`.
    pub(crate) fn read(rect_of_key: impl Fn(&str) -> Option<[f32; 4]>) -> Self {
        use probe_keys::*;
        Self {
            nav_cluster: rect_of_key(NAV_CLUSTER),
            url_pill: rect_of_key(URL_PILL),
            copy_button: rect_of_key(COPY_BUTTON),
            right_cluster: rect_of_key(RIGHT_CLUSTER),
            strip: rect_of_key(STRIP),
            gutter: rect_of_key(GUTTER),
            toggle_button: rect_of_key(TOGGLE_BUTTON),
            sidebar_content: rect_of_key(SIDEBAR_CONTENT),
            scroll_viewport: rect_of_key(SCROLL_VIEWPORT),
            today: rect_of_key(TODAY),
            sidebar_footer: rect_of_key(SIDEBAR_FOOTER),
            sidebar_nav_cluster: rect_of_key(SIDEBAR_NAV_CLUSTER),
            sidebar_url_bar: rect_of_key(SIDEBAR_URL_BAR),
        }
    }
}

/// The zone layout from `geometry` (the shown overlay's) and the gating
/// flags the frame writes. `fullscreen` paints no chrome: no zones.
pub(crate) fn layout_from(
    cell: &DragRegionUi,
    geometry: &ChromeGeometry,
    fullscreen: bool,
) -> DragZoneLayout {
    DragZoneLayout {
        enabled: cell.enabled && !fullscreen,
        window: cell.window,
        sidebar_width: cell.sidebar_width,
        sidebar_expanded: cell.sidebar_expanded,
        edge_strip: cell.edge_strip,
        toggle_button: geometry.toggle_button,
        sidebar_content_top: geometry.sidebar_content.map(|[_, y, _, _]| y),
        // Unkeyed, the viewport runs from the content's top to the footer.
        scroll_viewport: geometry.scroll_viewport.or_else(|| {
            let ([x, y, w, _], [_, footer, _, _]) =
                (geometry.sidebar_content?, geometry.sidebar_footer?);
            Some([x, y, w, footer - y])
        }),
        today_bottom: geometry.today.map(|[_, y, _, h]| y + h),
        gutter: geometry.gutter,
        strip: geometry.strip,
        nav_cluster: geometry.nav_cluster,
        url_pill: geometry.url_pill,
        copy_button: geometry.copy_button,
        right_cluster: geometry.right_cluster,
        sidebar_nav_cluster: geometry.sidebar_nav_cluster,
        sidebar_url_bar: geometry.sidebar_url_bar,
    }
}

/// Everything zone assembly needs, snapshotted as plain numbers so the
/// computation is pure and unit-testable. Rects are `[x, y, w, h]` in
/// window-space logical px, top-left origin.
#[derive(Default)]
pub(crate) struct DragZoneLayout {
    pub enabled: bool,
    pub window: (f32, f32),
    pub sidebar_width: f32,
    pub sidebar_expanded: bool,
    pub edge_strip: bool,
    pub toggle_button: Option<[f32; 4]>,
    pub sidebar_content_top: Option<f32>,
    /// The sidebar's scroll viewport.
    pub scroll_viewport: Option<[f32; 4]>,
    /// Bottom edge of the Today list — the last element
    /// of the scroll content, in (scrolled) window space.
    pub today_bottom: Option<f32>,
    pub gutter: Option<[f32; 4]>,
    pub strip: Option<[f32; 4]>,
    pub nav_cluster: Option<[f32; 4]>,
    pub url_pill: Option<[f32; 4]>,
    pub copy_button: Option<[f32; 4]>,
    pub right_cluster: Option<[f32; 4]>,
    pub sidebar_nav_cluster: Option<[f32; 4]>,
    pub sidebar_url_bar: Option<[f32; 4]>,
}

fn push_zone(zones: &mut Vec<DragZone>, x0: f32, y0: f32, x1: f32, y1: f32) {
    if x1 - x0 >= MIN_ZONE && y1 - y0 >= MIN_ZONE {
        zones.push(DragZone {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        });
    }
}

/// The pure zone computation. Coordinates in and out are window-space
/// logical px, top-left origin (the chrome's event space, identical to the
/// host's top-down resize-zone convention).
pub(crate) fn compute_drag_zones(layout: &DragZoneLayout) -> Vec<DragZone> {
    let mut zones = Vec::new();
    if !layout.enabled {
        return zones;
    }
    let (win_w, win_h) = layout.window;
    if win_w <= 0.0 || win_h <= 0.0 {
        return zones;
    }

    // --- Zone 1: the sidebar's top area (or the collapsed edge strip) ---
    if layout.edge_strip {
        // Collapsed / auto-hidden: the whole 8px frame-edge strip drags the
        // window (nothing interactive ever paints there; the auto-hide peek
        // hot-zone only listens for hover moves, which still arrive from a
        // host-claimed region via the tracking area).
        push_zone(&mut zones, 0.0, 0.0, layout.sidebar_width, win_h);
    } else if layout.sidebar_expanded {
        if let Some(content_top) = layout.sidebar_content_top {
            let y1 = layout
                .sidebar_url_bar
                .map_or(content_top, |[_, uy, _, _]| uy.min(content_top))
                - MARGIN;
            let x1 = layout.sidebar_width - RESIZE_STRIP_HALF;
            let header_x1 = layout
                .sidebar_nav_cluster
                .map_or(x1, |[nx, _, _, _]| (nx - MARGIN).min(x1));
            match layout.toggle_button {
                Some([tx, ty, tw, th]) => {
                    // Right of the control cluster (traffic lights + toggle
                    // button share one row; the cluster's right edge is the
                    // toggle's), stopping before any sidebar nav cluster.
                    push_zone(&mut zones, tx + tw + MARGIN, 0.0, header_x1, y1);
                    // Below the cluster row, stopping above any sidebar URL bar.
                    push_zone(&mut zones, 0.0, ty + th + MARGIN, x1, y1);
                }
                // No toggle probe (unexpected while expanded): claim the
                // whole band. The traffic lights still win — AppKit
                // hit-tests the titlebar buttons before the content view.
                None => push_zone(&mut zones, 0.0, 0.0, header_x1, y1),
            }
        }

        // --- Zone 2: the empty run below the last Today row ---
        if let (Some([vx, vy, vw, vh]), Some(today_bottom)) =
            (layout.scroll_viewport, layout.today_bottom)
        {
            let y0 = (today_bottom + MARGIN).max(vy);
            let x1 = (vx + vw).min(layout.sidebar_width - RESIZE_STRIP_HALF);
            push_zone(&mut zones, vx, y0, x1, vy + vh);
        }
    }

    // --- Zone 3: the URL-bar strip's dead space (and the gutter above) ---
    // Only when the bar stands at the top of the window: in a vertically
    // stacked split whose lower pane is active, `TOP_BAR` shifts down to the
    // middle of the window where its gutter IS the horizontal split divider;
    // turning it into `HTCAPTION` blocks vertical split resizing.
    if let Some([gx, gy, gw, gh]) = layout.gutter
        && gy <= 1.0
    {
        // The top frame gutter holds only the (non-interactive) loading
        // pill; the whole band drags. Inset from the island edge so the
        // resize strip keeps winning there. With the sidebar hidden the
        // toggle button sits beside the traffic lights and reaches into
        // the gutter: the band stops short of it and resumes after it.
        let toggle = toggle_in_band(layout, gy, gy + gh)
            .map(|[tx, _, tw, _]| (tx - MARGIN, tx + tw + MARGIN));
        push_band(
            &mut zones,
            gx + RESIZE_STRIP_HALF,
            gx + gw,
            gy,
            gy + gh,
            toggle.into_iter().collect(),
        );
    }
    if let Some([sx, sy, sw, sh]) = layout.strip
        && sy <= crate::state::EDGE_PADDING + 1.0
    {
        // Occupied intervals along the strip's x axis, inflated by the
        // margin; the gaps between them are the drag zones.
        // The toggle counts when the hidden sidebar puts it in the strip.
        let occupied = [
            layout.nav_cluster,
            layout.url_pill,
            layout.copy_button,
            layout.right_cluster,
            toggle_in_band(layout, sy, sy + sh),
        ]
        .into_iter()
        .flatten()
        .map(|[cx, _, cw, _]| (cx - MARGIN, cx + cw + MARGIN))
        .collect();
        push_band(
            &mut zones,
            sx + RESIZE_STRIP_HALF,
            sx + sw,
            sy,
            sy + sh,
            occupied,
        );
    }

    zones
}

/// The sidebar toggle, when it reaches into the band from `y0` to `y1`.
fn toggle_in_band(layout: &DragZoneLayout, y0: f32, y1: f32) -> Option<[f32; 4]> {
    layout
        .toggle_button
        .filter(|[_, ty, _, th]| *ty < y1 && y0 < ty + th)
}

/// The band from `x0` to `x1` (and `y0` to `y1`) as drag zones, less the
/// `occupied` x intervals.
fn push_band(
    zones: &mut Vec<DragZone>,
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
    mut occupied: Vec<(f32, f32)>,
) {
    occupied.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut x = x0;
    for (start, end) in occupied {
        push_zone(zones, x, y0, start.min(x1), y1);
        x = x.max(end);
    }
    push_zone(zones, x, y0, x1, y1);
}

/// Push `zones` to the host if they differ from the last push. Safe at any
/// depth (the bridge defers delivery to dispatch exit); the cell borrow ends
/// before the emit's own state borrow begins.
pub(super) fn push_drag_zones(
    cell: &RefCell<DragRegionUi>,
    bridge: &HostBridge,
    zones: Vec<DragZone>,
) {
    let changed = {
        let mut ui = cell.borrow_mut();
        if ui.last_sent.as_ref() == Some(&zones) {
            false
        } else {
            ui.last_sent = Some(zones.clone());
            true
        }
    };
    if changed {
        // Deduped, so this fires only on real transitions. One line
        // discriminates the failure classes at a glance: no line at all =
        // the assembler never ran; `count=0 enabled=false` = a gate stuck;
        // `count=0 enabled=true` = probes/geometry produced nothing;
        // nonzero count = the Rust side is healthy, look at the host.
        log::debug!(
            "drag zones push: count={} enabled={} zones={:?}",
            zones.len(),
            cell.borrow().enabled,
            zones,
        );
        bridge.emit(HostEvent::WindowDragZones { zones });
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    /// A representative expanded-window layout: 1440x900, 240px sidebar,
    /// 8px edge, 36px strip below the 8px gutter, toggle button at the
    /// root's fixed spot, content starting at y=44.
    fn layout() -> DragZoneLayout {
        DragZoneLayout {
            enabled: true,
            window: (1440.0, 900.0),
            sidebar_width: 240.0,
            sidebar_expanded: true,
            edge_strip: false,
            toggle_button: Some([84.0, 5.0, 26.0, 26.0]),
            sidebar_content_top: Some(44.0),
            scroll_viewport: Some([8.0, 300.0, 224.0, 500.0]),
            today_bottom: Some(600.0),
            gutter: Some([240.0, 0.0, 1200.0, 8.0]),
            strip: Some([240.0, 8.0, 1192.0, 36.0]),
            nav_cluster: Some([252.0, 12.0, 120.0, 28.0]),
            url_pill: Some([600.0, 15.0, 300.0, 26.0]),
            copy_button: Some([904.0, 15.0, 28.0, 28.0]),
            right_cluster: Some([1330.0, 12.0, 90.0, 28.0]),
            sidebar_nav_cluster: None,
            sidebar_url_bar: None,
        }
    }

    /// Auto-hidden, the sidebar's toggle sits beside the traffic lights and
    /// its top reaches into the full-width gutter: no zone may take it
    /// (a press there would move the window instead).
    #[test]
    fn the_gutter_stops_short_of_the_toggle_when_the_sidebar_is_hidden() {
        let hidden = DragZoneLayout {
            // Hidden, the sidebar is the frame's 8px edge.
            sidebar_width: 8.0,
            sidebar_expanded: false,
            edge_strip: true,
            gutter: Some([6.0, 0.0, 1434.0, 8.0]),
            strip: Some([6.0, 8.0, 1426.0, 36.0]),
            ..layout()
        };
        let zones = compute_drag_zones(&hidden);
        let [tx, ty, tw, th] = hidden.toggle_button.expect("a toggle");
        for zone in &zones {
            let overlaps = tx < zone.x + zone.w
                && zone.x < tx + tw
                && ty < zone.y + zone.h
                && zone.y < ty + th;
            assert!(!overlaps, "{zone:?} covers the toggle");
        }
        assert!(
            contains(&zones, 60.0, 2.0) && contains(&zones, 400.0, 2.0),
            "the gutter still drags either side: {zones:?}"
        );
    }

    fn contains(zones: &[DragZone], x: f32, y: f32) -> bool {
        zones
            .iter()
            .any(|z| x >= z.x && x <= z.x + z.w && y >= z.y && y <= z.y + z.h)
    }

    #[test]
    fn disabled_or_degenerate_yields_no_zones() {
        let mut l = layout();
        l.enabled = false;
        assert!(compute_drag_zones(&l).is_empty());
        let mut l = layout();
        l.window = (0.0, 0.0);
        assert!(compute_drag_zones(&l).is_empty());
    }

    #[test]
    fn sidebar_top_area_covers_dead_space_but_not_controls() {
        let zones = compute_drag_zones(&layout());
        // Right of the toggle button, above the favorites grid.
        assert!(contains(&zones, 150.0, 10.0));
        // Below the control cluster, left side.
        assert!(contains(&zones, 20.0, 38.0));
        // Never the toggle button itself (nor its margin ring).
        assert!(!contains(&zones, 97.0, 18.0));
        assert!(!contains(&zones, 111.0, 18.0));
        // Never past the resize strip at the island edge.
        assert!(!contains(&zones, 236.0, 10.0));
        // Never at/below the first content element (favorites tiles).
        assert!(!contains(&zones, 150.0, 44.0));
    }

    #[test]
    fn below_last_row_run_is_clipped_to_the_viewport() {
        let zones = compute_drag_zones(&layout());
        // Between the Today list's bottom (600) and the viewport bottom (800).
        assert!(contains(&zones, 100.0, 700.0));
        // Not on the rows themselves.
        assert!(!contains(&zones, 100.0, 599.0));
        // Not below the viewport (the spaces rail lives there).
        assert!(!contains(&zones, 100.0, 801.0));

        // Content taller than the viewport: no run at all.
        let mut l = layout();
        l.today_bottom = Some(900.0);
        let zones = compute_drag_zones(&l);
        assert!(!contains(&zones, 100.0, 700.0));
    }

    #[test]
    fn strip_dead_space_between_clusters_drags_but_controls_do_not() {
        let zones = compute_drag_zones(&layout());
        // Gutter above the strip.
        assert!(contains(&zones, 700.0, 4.0));
        // Between nav cluster (ends 372) and the URL pill (starts 600).
        assert!(contains(&zones, 500.0, 25.0));
        // Between copy button (ends 932) and the right cluster (starts 1330).
        assert!(contains(&zones, 1100.0, 25.0));
        // Right of the right cluster to the strip's end.
        assert!(contains(&zones, 1428.0, 25.0));
        // The controls themselves never drag.
        for (x, y) in [(300.0, 25.0), (700.0, 25.0), (918.0, 25.0), (1370.0, 25.0)] {
            assert!(!contains(&zones, x, y), "({x}, {y}) should be interactive");
        }
        // The 12px resize strip straddling the island edge stays clear.
        assert!(!contains(&zones, 244.0, 25.0));
    }

    #[test]
    fn no_copy_button_extends_the_center_cut_to_the_pill_only() {
        let mut l = layout();
        l.copy_button = None;
        let zones = compute_drag_zones(&l);
        // The place a copy button would take drags the window.
        assert!(contains(&zones, 918.0, 25.0));
        assert!(!contains(&zones, 700.0, 25.0));
    }

    #[test]
    fn sidebar_url_bar_controls_are_excluded_from_drag_zones() {
        let mut l = layout();
        l.toggle_button = Some([86.0, 12.0, 28.0, 28.0]);
        l.sidebar_nav_cluster = Some([158.0, 14.0, 74.0, 24.0]);
        l.sidebar_url_bar = Some([0.0, 44.0, 240.0, 42.0]);
        l.sidebar_content_top = Some(86.0);
        let zones = compute_drag_zones(&l);
        // Bare space between sidebar toggle (ends 114) and Back/Forward/Reload (starts 158) drags.
        assert!(contains(&zones, 136.0, 22.0));
        // Compact nav buttons inside the lights row never drag.
        assert!(!contains(&zones, 170.0, 26.0));
        assert!(!contains(&zones, 220.0, 26.0));
        // Sidebar URL bar capsule (Lock, Host, Copy, 3-dots) never drags.
        assert!(!contains(&zones, 20.0, 62.0));
        assert!(!contains(&zones, 120.0, 62.0));
        assert!(!contains(&zones, 215.0, 62.0));
    }

    #[test]
    fn collapsed_sidebar_claims_the_edge_strip_only() {
        let mut l = layout();
        l.edge_strip = true;
        l.sidebar_expanded = false;
        l.sidebar_width = 8.0;
        // Stale sidebar probes must be ignored in this state.
        let zones = compute_drag_zones(&l);
        assert!(contains(&zones, 4.0, 450.0));
        assert!(contains(&zones, 4.0, 10.0));
        // No top-area or below-last-row zones from the stale probes.
        assert!(!contains(&zones, 150.0, 10.0));
        assert!(!contains(&zones, 100.0, 700.0));
        // The top-bar strip zones still exist (the nav cluster carries the
        // inline expand button; its probe is live).
        assert!(contains(&zones, 500.0, 25.0));
    }

    #[test]
    fn dedup_pushes_only_on_change() {
        let cell: Rc<RefCell<DragRegionUi>> = Rc::default();
        // No bridge to emit through here — exercise the cache directly.
        let zones = compute_drag_zones(&layout());
        {
            let mut ui = cell.borrow_mut();
            assert_ne!(ui.last_sent.as_ref(), Some(&zones));
            ui.last_sent = Some(zones.clone());
        }
        assert_eq!(cell.borrow().last_sent.as_ref(), Some(&zones));
    }
}
