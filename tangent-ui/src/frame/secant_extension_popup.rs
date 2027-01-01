//! The extension action popup's panel: the glass around the extension's page,
//! which the host shows in a layer above this chrome at the rect this panel's
//! layout reports.
//!
//! The frame's root is the authority on whether a popup is open and where it
//! hangs ([`ExtensionPopupProjection`]); the page, its size and its lifetime
//! are Chromium's. A press outside closes it through a backdrop over the
//! window, and is still the page's.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::Kit;

use super::extension_popup::{EXTENSION_POPUP_LABEL, ExtensionPopupProjection, PAGE_INSET};
use super::secant_sidebar::{Host, RootRequest};

/// The panel's key: the overlay publishes its rect as panel glass.
pub(crate) const PANEL: &str = "extension-popup";
/// The page slot's key: its laid-out rect is where the host shows the page.
pub(crate) const PAGE: &str = "extension-popup-page";

/// The open popup over a backdrop across the window, acting through `host`.
pub(crate) fn element(cx: &mut Cx, model: &ExtensionPopupProjection, host: &Rc<Host>) -> El {
    let (left, right) = (host.clone(), host.clone());
    let backdrop = el()
        .fill_width()
        .fill_height()
        .on_press_through(move |act| {
            left.request(RootRequest::CloseTransientUi);
            act.blur();
        })
        .on_context_menu(move |act, _| {
            right.request(RootRequest::CloseTransientUi);
            act.blur();
        })
        .menu_press(MenuPress::Through);
    let panel = column()
        .key(PANEL)
        .role(Role::Dialog)
        .label(EXTENSION_POPUP_LABEL)
        .left(model.left)
        .top(model.top)
        .padding(PAGE_INSET)
        .radius(model.panel_radius)
        .squircle()
        .material(cx, secant_kit::Material::Thick)
        .floating(cx, 3)
        // A press on the glass around the page is the panel's own.
        .press_keeps_focus()
        .on_press_down(|_| {})
        .child(el().key(PAGE).size(model.page_w, model.page_h).decorative());
    stack()
        .key("extension-popup-layer")
        .fill_width()
        .fill_height()
        .child(backdrop)
        .child(panel)
}
