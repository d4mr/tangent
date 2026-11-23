//! The extension popup's GPUI panel and its `BrowserFrame` entry points.

use super::super::*;
use super::{EXTENSION_POPUP_LABEL, ExtensionPopupProjection, PAD, SITE_MENU_RIGHT, panel_origin};
use crate::host_event::HostEvent;
use crate::ui_types::{Pixels, Point, Size, px, size};

impl BrowserFrame {
    /// Runs extension action `id`, clicked in the site menu (`right` None:
    /// a popup takes the menu's place) or in the top bar, whose button's
    /// right edge is `right` (a popup hangs under it).
    pub(in crate::frame) fn run_extension_action(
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
        let opened = !self.site_menu.is_open() && self.extension_popup.is_none();
        if self.site_menu.close(cx) {
            self.top_bar.update(cx, |bar, cx| bar.set_site_menu_held(false, cx));
        }
        self.extension_pending_id = None;
        self.extension_popup = Some(page);
        self.extension_popup_placed.open();
        if opened {
            self.emit(HostEvent::TransientUiOpened);
        }
        cx.notify();
    }

    pub(in crate::frame) fn render_extension_popup(
        &self,
        page: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let (origin, radius) = self.popup_place(page);
        let placed = self.extension_popup_placed.clone();
        let bridge = self.bridge.clone();
        components::dismiss_backdrop_on(
            "extension-popup-backdrop",
            cx.listener(|this, _, _, cx| this.close_transient_ui(cx)),
        )
        .child(
            components::menu_surface(theme, &self.overlay_glass, theme.radius.panel.into())
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .p(px(PAD))
                .id("extension-popup")
                .role(gpui::Role::Dialog)
                .aria_label(EXTENSION_POPUP_LABEL)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            if placed.host_view_reports() {
                                let rect = [bounds.origin.x.into(), bounds.origin.y.into(), bounds.size.width.into(), bounds.size.height.into()];
                                placed.report(&bridge, rect, radius.into());
                            }
                        },
                    )
                    .w(page.width)
                    .h(page.height),
                ),
        )
    }
}

impl BrowserFrame {
    /// Where a `page`-sized popup's panel goes and the page's corner radius:
    /// the one derivation, for whichever chrome draws it.
    fn popup_place(&self, page: Size<Pixels>) -> (Point<Pixels>, Pixels) {
        let viewport = {
            let state = self.state.borrow();
            size(px(state.width as f32), px(state.height as f32))
        };
        let right = self.extension_popup_right.unwrap_or(viewport.width - px(SITE_MENU_RIGHT));
        // Concentric with the panel: its radius less the border and the pad.
        (panel_origin(page, right, viewport), (self.theme.radius.panel - px(1.0 + PAD)).max(px(0.0)))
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
