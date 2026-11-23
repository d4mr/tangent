//! The site menu: secant-kit's `site_menu` over the menu's projection
//! ([`SiteMenuProjection`]), hanging from the top bar's sliders button.
//!
//! The frame's root is the authority on the opening (its generation, which
//! every write carries), Chromium's facts for it, the switch a flip moves and
//! what each control does: a press here asks the root
//! ([`RootRequest::SiteMenu`]). A press outside closes it through a backdrop
//! over the window; Escape is not the menu's.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{Glyph, SiteKey, SiteSecurity, SiteZoom, site_extension, site_menu, site_setting};

use super::menus::{RowKind, SiteMenuProjection, SitePress};
use super::secant_sidebar::{Host, RootRequest};
use crate::commands::Command;
use crate::state::SecurityLevel;
use crate::surfaces::PermissionKind;

/// The panel's width (secant-kit's and GPUI's).
const PANEL_W: f32 = 290.0;

/// The open menu and where it hangs: its left and top in window points
/// (the beak's top), and its beak's tip from the panel's left edge (the
/// sliders button's centre, from the last layout).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SiteMenuModel {
    pub menu: SiteMenuProjection,
    pub left: f32,
    pub top: f32,
    pub tip: Option<f32>,
}

impl SiteMenuModel {
    /// The menu for a window `width` points wide: its right edge on the
    /// frame's edge, its beak entering the bar 2 points above its foot
    /// (GPUI's `PANEL_RIGHT`, `PANEL_TOP` less the beak).
    pub(crate) fn place(menu: SiteMenuProjection, width: f32) -> Self {
        let edge = crate::state::EDGE_PADDING;
        Self { menu, left: width - edge - PANEL_W, top: edge + crate::state::TOP_BAR_HEIGHT - 2.0, tip: None }
    }
}

fn glyph(kind: RowKind) -> Glyph {
    use PermissionKind::*;
    match kind {
        RowKind::Permission(Camera | CameraPanTiltZoom) => Glyph::Camera,
        RowKind::Permission(Microphone) => Glyph::Mic,
        RowKind::Permission(Geolocation) => Glyph::MapPin,
        RowKind::Permission(Notifications) => Glyph::Bell,
        RowKind::Permission(Clipboard) => Glyph::Clipboard,
        RowKind::Permission(MultipleDownloads) => Glyph::Download,
        RowKind::Permission(Sound) => Glyph::Speaker,
        RowKind::Permission(Popups) => Glyph::External,
        RowKind::Permission(JavaScript) => Glyph::Code,
        RowKind::Permission(StorageAccess) | RowKind::Cookies => Glyph::Cookie,
        RowKind::Zoom => Glyph::ZoomIn,
        RowKind::Engine => Glyph::Globe,
        RowKind::EngineRemember => Glyph::Bolt,
        RowKind::EngineNote => Glyph::Puzzle,
        // The kit has no picture-in-picture glyph: the shield, as for every
        // other kind.
        RowKind::Permission(_) => Glyph::Shield,
    }
}

fn security(level: SecurityLevel) -> SiteSecurity {
    match level {
        SecurityLevel::Secure => SiteSecurity::Secure,
        SecurityLevel::Warning => SiteSecurity::Warning,
        SecurityLevel::Dangerous => SiteSecurity::Dangerous,
        SecurityLevel::Neutral => SiteSecurity::Neutral,
    }
}

fn command(key: SiteKey) -> Command {
    match key {
        SiteKey::CopyLink => Command::CopyCurrentUrl,
        SiteKey::Find => Command::FindInPage,
        SiteKey::Print => Command::Print,
        SiteKey::DeveloperTools => Command::DeveloperTools,
    }
}

/// The open menu over a backdrop across the window, acting through `host`.
pub(crate) fn element(cx: &mut Cx, model: &SiteMenuModel, host: &Rc<Host>) -> El {
    let menu = &model.menu;
    let press = |host: &Rc<Host>| {
        let host = host.clone();
        move |press: SitePress| host.request(RootRequest::SiteMenu(press))
    };
    let mut part = site_menu(cx).zoom(menu.zoom);
    if let Some(site) = &menu.site {
        part = part.site(site.clone());
    }
    if let Some(level) = menu.security {
        part = part.security(security(level));
    }
    if let Some(tip) = model.tip {
        part = part.tip(tip);
    }
    for (pinned, is_pinned) in &menu.extensions {
        let title = if pinned.title.is_empty() { "Extension".to_string() } else { pinned.title.clone() };
        let mut extension = site_extension(pinned.id.clone(), title).badge(pinned.badge.clone()).pinned(*is_pinned);
        if let Some(bitmap) = pinned.icon.as_ref().and_then(super::secant_favicons::bitmap) {
            extension = extension.icon(&bitmap);
        }
        part = part.extension(extension.pending(menu.pending.as_deref() == Some(pinned.id.as_str())));
    }
    // Zoom's row is the kit's own, from `.zoom(..)`.
    for (id, kind, in_use, title, state, switch) in menu.rows.iter().filter(|row| row.1 != RowKind::Zoom) {
        let mut setting = site_setting(id.clone(), glyph(*kind), title.clone(), state.clone());
        if let Some(hue) = in_use {
            setting = setting.in_use(*hue);
        }
        if let Some(on) = switch {
            setting = setting.switch(*on);
        }
        part = part.setting(setting);
    }
    let send = press(host);
    let (key, ext, ext_menu, pin, add, manage, toggle, zoom, sec, settings) =
        (send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send.clone());
    let part = part
        .on_key(move |_, k| key(SitePress::Command(command(k))))
        .on_extension(move |_, id| ext(SitePress::Extension(id.to_owned())))
        .on_extension_menu(move |_, id, _| ext_menu(SitePress::ExtensionMenu(id.to_owned())))
        .on_pin(move |_, id| pin(SitePress::Pin(id.to_owned())))
        .on_add_extensions(move |_| add(SitePress::AddExtensions))
        .on_manage(move |_| manage(SitePress::Manage))
        .on_toggle(move |_, id| toggle(SitePress::Toggle(id.to_owned())))
        .on_zoom(move |_, step| {
            zoom(SitePress::Command(match step {
                SiteZoom::Out => Command::ZoomOut,
                SiteZoom::In => Command::ZoomIn,
                SiteZoom::Reset => Command::ActualSize,
            }))
        })
        .on_security(move |_| sec(SitePress::Security))
        .on_settings(move |_| settings(SitePress::Settings))
        // The arrival is the menu's own: one authority.
        .arrival(model.menu.arrival);
    // The dismiss backdrop: a press either way closes the menu and the keyboard
    // focus goes back to the window, and the press is still the page's (it does
    // not claim it).
    let (dismiss, dismiss_right) = (press(host), press(host));
    let backdrop = el()
        .fill_width()
        .fill_height()
        .on_press_through(move |act| {
            dismiss(SitePress::Dismiss);
            act.blur();
        })
        .on_context_menu(move |act, _| {
            dismiss_right(SitePress::Dismiss);
            act.blur();
        })
        .menu_press(MenuPress::Through);
    stack().fill_width().fill_height().child(backdrop).child(El::from(part).left(model.left).top(model.top))
}
