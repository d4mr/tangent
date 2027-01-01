//! The extension action popup as Tangent's floating panel: the menu glass,
//! radius and shadow around the extension's page.
//!
//! The host reports the page's size while its document shows
//! ([`BrowserFrame::set_extension_popup`]); this paints the panel and says
//! where the page goes (`extension_popup_placed`, the painted rect), and the
//! host shows the page there, in a layer above this chrome. The popup is
//! transient UI: an outside click closes it (`extension_popup_dismissed`),
//! as it does the site menu, whose place it takes.
//!
//! The page, its size and its lifetime are Chromium's (the popup's
//! ExtensionViewHost); the anchor is the click's; the place is this render's,
//! reported as painted.

use std::cell::Cell;
use std::rc::Rc;

use super::{BrowserFrame, HostBridge};
use crate::host_event::HostEvent;
use crate::ui_types::{Pixels, Point, Size, point, px, size};

/// The glass between the panel's edge and the page.
pub(super) const PAD: f32 = 4.0;
/// The panel's keep-out from the window's edges.
const MARGIN: f32 = 8.0;
/// The site menu's slot (menus.rs), which a popup opened from it takes: its
/// top below the bar.
use super::menus::PANEL_TOP as SITE_MENU_TOP;

/// The border and pad between the panel's edge and the page.
pub(super) const PAGE_INSET: f32 = 1.0 + PAD;

/// The accessible name of the popup's panel.
pub(super) const EXTENSION_POPUP_LABEL: &str = "Extension popup";

/// The report of where the page goes, as a state machine: nothing is
/// reported for a popup that is not open, so a layout that still shows one
/// the root has just closed cannot place it again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Placement {
    #[default]
    Closed,
    /// Open, with the rect and radius last reported.
    Open(Option<([f32; 4], f32)>),
}

/// The one write path of [`HostEvent::ExtensionPopupPlaced`].
#[derive(Default)]
pub(crate) struct PopupPlacement {
    placement: Cell<Placement>,
}

pub(crate) type PopupPlaced = Rc<PopupPlacement>;

impl PopupPlacement {
    fn open(&self) {
        if self.placement.get() == Placement::Closed {
            self.placement.set(Placement::Open(None));
        }
    }

    pub(super) fn close(&self) {
        self.placement.set(Placement::Closed);
    }

    /// Tell the host where the page goes, when that changed.
    pub(super) fn report(&self, bridge: &HostBridge, rect: [f32; 4], radius: f32) {
        let Placement::Open(last) = self.placement.get() else {
            return;
        };
        if last == Some((rect, radius)) {
            return;
        }
        self.placement.set(Placement::Open(Some((rect, radius))));
        let [x, y, w, h] = rect;
        bridge.emit(HostEvent::ExtensionPopupPlaced { x, y, w, h, radius });
    }

    /// A root starts reporting: nothing has been reported from its layout yet.
    pub(super) fn take_over(&self) {
        if let Placement::Open(_) = self.placement.get() {
            self.placement.set(Placement::Open(None));
        }
    }
}

/// The open popup as it is drawn: the panel's top-left, the page's size and
/// corner radius, and the panel's radius.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExtensionPopupProjection {
    pub left: f32,
    pub top: f32,
    pub page_w: f32,
    pub page_h: f32,
    pub page_radius: f32,
    pub panel_radius: f32,
}

/// The panel's top-left for a `page`-sized popup whose right edge is `right`,
/// hanging from `top` under the active bar, kept inside a `viewport`-sized window.
fn panel_origin(
    page: Size<Pixels>,
    right: Pixels,
    top: Pixels,
    viewport: Size<Pixels>,
) -> Point<Pixels> {
    let edge = px(2.0 * (1.0 + PAD));
    let (w, h) = (page.width + edge, page.height + edge);
    let x = (right - w)
        .min(viewport.width - px(MARGIN) - w)
        .max(px(MARGIN));
    let y = top.min(viewport.height - px(MARGIN) - h).max(px(MARGIN));
    point(x, y)
}

impl BrowserFrame {
    /// Runs extension action `id`, clicked in the site menu (`right` None:
    /// a popup takes the menu's place) or in the top bar, whose button's
    /// right edge is `right` (a popup hangs under it).
    pub(in crate::frame) fn run_extension_action(&mut self, id: String, right: Option<Pixels>) {
        self.extension_pending_id = Some(id.clone());
        self.extension_popup_right = right;
        self.emit(HostEvent::ExtensionActionClicked { id });
    }

    /// The host's fact: the popup page's size while it shows; None once it
    /// closed by itself, or when the click opened none.
    pub(crate) fn set_extension_popup(&mut self, page: Option<Size<Pixels>>) {
        let Some(page) = page else {
            // Nothing the click opened stays: the popup, or the site menu
            // that waited on it.
            self.end_transient_ui();
            return;
        };
        let opened = !self.site_menu.is_open() && self.extension_popup.is_none();
        if self.site_menu.close() {
            self.top_bar.set_site_menu_held(false);
        }
        self.extension_pending_id = None;
        self.extension_popup = Some(page);
        self.extension_popup_placed.open();
        if opened {
            self.emit(HostEvent::TransientUiOpened);
        }
    }
}

impl BrowserFrame {
    /// Where a `page`-sized popup's panel goes and the page's corner radius:
    /// the one derivation.
    fn popup_place(&self, page: Size<Pixels>) -> (Point<Pixels>, Pixels) {
        let (viewport, anchor_right, anchor_top) = {
            let state = self.state.borrow();
            let viewport = size(px(state.width as f32), px(state.height as f32));
            let (right, bar_top) = state.active_pane_bar_anchor();
            let top = bar_top + (SITE_MENU_TOP - crate::state::EDGE_PADDING);
            (viewport, px(right), px(top))
        };
        let right = self.extension_popup_right.unwrap_or(anchor_right);
        // Concentric with the panel: its radius less the border and the pad.
        (
            panel_origin(page, right, anchor_top, viewport),
            (self.theme.radius.panel - px(1.0 + PAD)).max(px(0.0)),
        )
    }

    /// The open popup, for the Secant overlay.
    pub(in crate::frame) fn extension_popup_projection(&self) -> Option<ExtensionPopupProjection> {
        let page = self.extension_popup?;
        let (origin, radius) = self.popup_place(page);
        Some(ExtensionPopupProjection {
            left: origin.x.into(),
            top: origin.y.into(),
            page_w: page.width.into(),
            page_h: page.height.into(),
            page_radius: radius.into(),
            panel_radius: self.theme.radius.panel.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_types::size;

    #[test]
    fn the_panel_hangs_from_its_right_edge_inside_the_window() {
        let window = size(px(1200.0), px(800.0));
        // 240x120 page: a 250x130 panel under the top bar, its right edge on
        // the anchor's.
        assert_eq!(
            panel_origin(
                size(px(240.0), px(120.0)),
                px(1186.0),
                px(SITE_MENU_TOP),
                window
            ),
            point(px(936.0), px(SITE_MENU_TOP))
        );
        // An anchor near the left edge keeps the margin.
        assert_eq!(
            panel_origin(
                size(px(240.0), px(120.0)),
                px(100.0),
                px(SITE_MENU_TOP),
                window
            ),
            point(px(MARGIN), px(SITE_MENU_TOP))
        );
        // An anchor past the right edge stays inside it.
        assert_eq!(
            panel_origin(
                size(px(240.0), px(120.0)),
                px(1300.0),
                px(SITE_MENU_TOP),
                window
            ),
            point(px(1200.0 - MARGIN - 250.0), px(SITE_MENU_TOP))
        );
        // A page taller than the room under the top bar rises to fit.
        assert_eq!(
            panel_origin(
                size(px(240.0), px(600.0)),
                px(1186.0),
                px(SITE_MENU_TOP),
                size(px(1200.0), px(500.0))
            ),
            point(px(936.0), px(500.0 - MARGIN - 610.0).max(px(MARGIN)))
        );
    }
}
