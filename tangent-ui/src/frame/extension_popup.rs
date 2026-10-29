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

use gpui::{Pixels, Point, Size, point};

use super::*;
use crate::host_event::HostEvent;

/// The glass between the panel's edge and the page.
const PAD: f32 = 4.0;
/// The panel's keep-out from the window's edges.
const MARGIN: f32 = 8.0;
/// The site menu's slot (menus.rs), which a popup opened from it takes: its
/// top, and its right edge's inset from the window's.
const SITE_MENU_TOP: f32 = 42.0;
const SITE_MENU_RIGHT: f32 = 14.0;

/// What the page probe last reported: the page's rect and corner radius.
pub(super) type PopupPlaced = Rc<Cell<Option<(Bounds<Pixels>, Pixels)>>>;

impl BrowserFrame {
    /// Runs extension action `id`, clicked in the site menu (`right` None:
    /// a popup takes the menu's place) or in the top bar, whose button's
    /// right edge is `right` (a popup hangs under it).
    pub(super) fn run_extension_action(
        &mut self,
        id: String,
        right: Option<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.extension_pending_id = Some(id.clone());
        self.extension_popup_right = right;
        cx.notify();
        self.emit(HostEvent::ExtensionActionClicked { id });
    }

    /// The host's fact: the popup page's size while it shows; None once it
    /// closed by itself, or when the click opened none.
    pub(crate) fn set_extension_popup(&mut self, page: Option<Size<Pixels>>, cx: &mut Context<Self>) {
        let Some(page) = page else {
            // Nothing the click opened stays: the popup, or the site menu
            // that waited on it.
            self.end_transient_ui(cx);
            return;
        };
        let opened = !self.site_menu_open && self.extension_popup.is_none();
        if self.site_menu_open {
            self.site_menu_open = false;
            self.top_bar.update(cx, |bar, cx| bar.set_site_menu_held(false, cx));
        }
        self.extension_pending_id = None;
        self.extension_popup = Some(page);
        if opened {
            self.emit(HostEvent::TransientUiOpened);
        }
        cx.notify();
    }

    pub(super) fn render_extension_popup(
        &self,
        page: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let viewport = {
            let state = self.state.borrow();
            gpui::size(px(state.width as f32), px(state.height as f32))
        };
        let right = self.extension_popup_right.unwrap_or(viewport.width - px(SITE_MENU_RIGHT));
        let origin = panel_origin(page, right, viewport);
        // Concentric with the panel: its radius less the border and the pad.
        let radius = (theme.radius.lg - px(1.0 + PAD)).max(px(0.0));
        let placed = self.extension_popup_placed.clone();
        let bridge = self.bridge.clone();
        components::dismiss_backdrop_on(
            "extension-popup-backdrop",
            cx.listener(|this, _, _, cx| this.close_transient_ui(cx)),
        )
        .child(
            components::menu_surface(theme, &self.overlay_glass, theme.radius.lg)
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .p(px(PAD))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            if placed.get() != Some((bounds, radius)) {
                                placed.set(Some((bounds, radius)));
                                bridge.emit(HostEvent::ExtensionPopupPlaced {
                                    x: bounds.origin.x.into(),
                                    y: bounds.origin.y.into(),
                                    w: bounds.size.width.into(),
                                    h: bounds.size.height.into(),
                                    radius: radius.into(),
                                });
                            }
                        },
                    )
                    .w(page.width)
                    .h(page.height),
                ),
        )
    }
}

/// The panel's top-left for a `page`-sized popup whose right edge is `right`,
/// under the top bar, kept inside a `viewport`-sized window.
fn panel_origin(page: Size<Pixels>, right: Pixels, viewport: Size<Pixels>) -> Point<Pixels> {
    let edge = px(2.0 * (1.0 + PAD));
    let (w, h) = (page.width + edge, page.height + edge);
    let x = (right - w).min(viewport.width - px(MARGIN) - w).max(px(MARGIN));
    let y = px(SITE_MENU_TOP).min(viewport.height - px(MARGIN) - h).max(px(MARGIN));
    point(x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn the_panel_hangs_from_its_right_edge_inside_the_window() {
        let window = size(px(1200.0), px(800.0));
        // 240x120 page: a 250x130 panel under the top bar, its right edge on
        // the anchor's.
        assert_eq!(
            panel_origin(size(px(240.0), px(120.0)), px(1186.0), window),
            point(px(936.0), px(SITE_MENU_TOP))
        );
        // An anchor near the left edge keeps the margin.
        assert_eq!(
            panel_origin(size(px(240.0), px(120.0)), px(100.0), window),
            point(px(MARGIN), px(SITE_MENU_TOP))
        );
        // An anchor past the right edge stays inside it.
        assert_eq!(
            panel_origin(size(px(240.0), px(120.0)), px(1300.0), window),
            point(px(1200.0 - MARGIN - 250.0), px(SITE_MENU_TOP))
        );
        // A page taller than the room under the top bar rises to fit.
        assert_eq!(
            panel_origin(size(px(240.0), px(600.0)), px(1186.0), size(px(1200.0), px(500.0))),
            point(px(936.0), px(500.0 - MARGIN - 610.0).max(px(MARGIN)))
        );
    }
}
