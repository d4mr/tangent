//! The site menu: the popover behind the top bar's sliders button.
//!
//! Every per-site fact on it is Chromium's — one PageInfo session for the
//! page the menu opened on ([`SiteControls`]) — and every write goes back
//! through Chromium's own gateway for it ([`HostEvent::SiteControl`]): a
//! switch moves when Chromium says it moved. The panel hangs from a beak
//! that points at its button, and arrives and leaves on the house panel
//! motion ([`components::presented`] over a [`Presence`]).

use std::rc::Rc;
use std::time::Instant;

use super::anim::{AnimClock, Presence, eased_out_cubic};
use super::*;
use crate::host_event::{HostEvent, SiteControlAction};
use crate::state::{SecurityLevel, SiteControls, SiteCookies};
use crate::surfaces::PermissionKind;
use gpui::{AnyElement, Div, PathBuilder, Pixels, SharedString, Stateful, point};
use crate::ui_types::{Hsla};

/// One left edge, one grid: 12pt of padding inside the 1px border, four
/// 60pt keys and their three 8pt gaps make the 264pt content width.
const PANEL_W: f32 = 290.0;
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
const PANEL_RADIUS: f32 = crate::state::ISLAND_RADIUS;
/// The beak: 18pt wide at its base and 9pt tall, with softened shoulders and
/// tip. Its tip enters the top bar 2pt above the strip's foot, just under the
/// sliders button, and the panel hangs from it, its right edge on the
/// window's frame edge.
const BEAK_HALF: f32 = 9.0;
const BEAK_H: f32 = 9.0;
const BEAK_SHOULDER: f32 = 3.0;
const BEAK_TIP: f32 = 2.0;
pub(super) const PANEL_TOP: f32 = crate::state::EDGE_PADDING + crate::state::TOP_BAR_HEIGHT - 2.0 + BEAK_H;
pub(super) const PANEL_RIGHT: f32 = crate::state::EDGE_PADDING;
const KEY_W: f32 = 60.0;
const KEY_H: f32 = 40.0;
/// A key rounds as a Favourites tile does.
const KEY_RADIUS: f32 = components::FAVORITE_TILE_RADIUS;
/// A setting row is two lines (Chromium's title over its state) beside a
/// disc, so it stands taller than a one-line menu row.
const ROW_H: f32 = 44.0;
/// A row's hover plate reaches this far past the content edge, so its icon
/// sits on the edge itself.
const ROW_BLEED: f32 = 6.0;
const DISC: f32 = 32.0;
const FOOTER_H: f32 = 28.0;
/// The knob's travel after a toggle Chromium confirmed.
const TOGGLE_MS: f32 = 200.0;
/// Every control's hover group: groups resolve to the nearest, so a glyph
/// brightens with its own control.
const GROUP: &str = "site-control";
const WEB_STORE: &str = "https://chromewebstore.google.com/category/extensions";
const HUE_WARNING: f32 = 72.0;
const HUE_DANGER: f32 = 27.0;
/// macOS's privacy indicators: green for the camera, orange for the mic.
const HUE_CAMERA: f32 = 150.0;
const HUE_MIC: f32 = 58.0;

/// The site menu's own state: whether it is open, which opening it is, and
/// its motion. Facts live in [`crate::state::WindowState::site_controls`].
pub(super) struct SiteMenu {
    presence: Presence,
    /// The current opening. The host's facts and every write carry it.
    generation: u64,
    clock: AnimClock,
    /// The row whose switch the user flipped, and when: its knob travels
    /// once Chromium's push shows the new state.
    toggled: Option<(SharedString, Instant)>,
    /// The host's count of ended sessions when this opening began.
    ended_at_open: u64,
}

impl SiteMenu {
    pub(super) fn new() -> Self {
        SiteMenu { presence: Presence::default(), generation: 0, clock: AnimClock::new(), toggled: None, ended_at_open: 0 }
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Open, or still leaving.
    pub(super) fn is_visible(&self) -> bool {
        self.presence.is_mounted()
    }

    /// Start leaving. False if it was not open.
    pub(super) fn close(&mut self, cx: &mut Context<BrowserFrame>) -> bool {
        let was_open = self.is_open();
        self.presence.set(false, cx, |frame| &frame.site_menu.presence);
        was_open
    }

    fn step(&mut self) -> bool {
        if self.toggled.as_ref().is_some_and(|(_, at)| ms_since(*at) >= TOGGLE_MS) {
            self.toggled = None;
        }
        self.toggled.is_some()
    }

    /// Knob position 0 (off) ..= 1 (on) for row `id`'s switch showing `on`.
    fn knob(&self, id: &SharedString, on: bool) -> f32 {
        let end = if on { 1.0 } else { 0.0 };
        match &self.toggled {
            Some((flipped, at)) if flipped == id => {
                let t = eased_out_cubic(ms_since(*at) / TOGGLE_MS);
                (1.0 - end) + (2.0 * end - 1.0) * t
            }
            _ => end,
        }
    }
}

fn ms_since(at: Instant) -> f32 {
    at.elapsed().as_secs_f32() * 1000.0
}

/// A signal color at `hue` (OKLCH degrees) that reads on this surface: one
/// lightness per appearance and a fixed share of the gamut's chroma, so
/// amber and red carry the same weight.
fn signal(theme: &Theme, hue: f32) -> Hsla {
    let l = if crate::theme::relative_luminance(theme.palette_bg) >= 0.5 { 0.55 } else { 0.80 };
    let c = 0.82 * crate::oklch::gamut_max_chroma(l, hue);
    crate::oklch::Oklch { l, c, h_deg: hue }.to_hsla()
}

fn permission_glyph(kind: PermissionKind) -> &'static str {
    use crate::icons;
    use PermissionKind::*;
    match kind {
        Camera | CameraPanTiltZoom => icons::CAMERA,
        Microphone => icons::MIC,
        Geolocation => icons::MAP_PIN,
        Notifications => icons::BELL,
        Clipboard => icons::CLIPBOARD,
        MultipleDownloads => icons::DOWNLOAD,
        Sound => icons::VOLUME_2,
        Popups => icons::EXTERNAL,
        JavaScript => icons::CODE_XML,
        AutoPictureInPicture => icons::PIP,
        StorageAccess => icons::COOKIE,
        _ => icons::SHIELD,
    }
}

/// The footer pill's reading of Chromium's security level: glyph, word, hue.
/// Neutral pages (internal, files, localhost) get no word claiming either.
fn security_badge(level: SecurityLevel) -> (&'static str, Option<&'static str>, Option<f32>) {
    use crate::icons;
    match level {
        SecurityLevel::Secure => (icons::LOCK, Some("Secure"), None),
        SecurityLevel::Warning => (icons::SHIELD_ALERT, Some("Not secure"), Some(HUE_WARNING)),
        SecurityLevel::Dangerous => (icons::TRIANGLE_ALERT, Some("Dangerous"), Some(HUE_DANGER)),
        SecurityLevel::Neutral => (icons::INFO, None, None),
    }
}

/// One "this site" row: Chromium's words and the control Chromium allows.
pub(crate) struct SettingRow {
    pub(crate) id: SharedString,
    pub(crate) kind: RowKind,
    /// The page is using it right now, in a signal at this hue.
    pub(crate) in_use: Option<f32>,
    pub(crate) title: String,
    pub(crate) state: String,
    pub(crate) control: RowControl,
}

/// What a row is about: its glyph's subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    Permission(PermissionKind),
    Cookies,
    Zoom,
}

impl RowKind {
    fn glyph(self) -> &'static str {
        match self {
            RowKind::Permission(kind) => permission_glyph(kind),
            RowKind::Cookies => crate::icons::COOKIE,
            RowKind::Zoom => crate::icons::ZOOM_IN,
        }
    }
}

pub(crate) enum RowControl {
    None,
    Switch { on: bool, action: SiteControlAction },
    Zoom,
}

/// The rows, in order: every PageInfo permission, third-party cookies when
/// Chromium shows that control, and zoom.
fn setting_rows(facts: Option<&SiteControls>, zoom: i32) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    if let Some(facts) = facts {
        rows.extend(facts.permissions.iter().enumerate().map(|(row, permission)| {
            let hue = if permission.kind == PermissionKind::Microphone { HUE_MIC } else { HUE_CAMERA };
            let action = SiteControlAction::Permission { row };
            SettingRow {
                id: format!("site-permission-{row}").into(),
                kind: RowKind::Permission(permission.kind),
                in_use: permission.in_use.then_some(hue),
                title: permission.title.clone(),
                state: permission.state.clone(),
                control: if permission.settable { RowControl::Switch { on: permission.on, action } } else { RowControl::None },
            }
        }));
        if facts.cookies != SiteCookies::Hidden {
            let allowed = facts.cookies == SiteCookies::Allowed;
            let mut state = String::from(if allowed { "Allowed" } else { "Blocked" });
            if facts.cookies_enforced {
                state.push_str(" by your settings");
            } else if let Some(count) = facts.cookie_sites_allowed {
                // Chromium's count of sites allowed to use cookies here.
                state += &format!(" · {count} site{} allowed", if count == 1 { "" } else { "s" });
            }
            let action = SiteControlAction::ThirdPartyCookies { blocked: allowed };
            let control = if facts.cookies_enforced { RowControl::None } else { RowControl::Switch { on: allowed, action } };
            let title = String::from("Third-Party Cookies");
            rows.push(SettingRow { id: "site-cookies".into(), kind: RowKind::Cookies, in_use: None, title, state, control });
        }
    }
    let state = if zoom == 100 { String::from("Default") } else { format!("{zoom}%") };
    let title = String::from("Zoom");
    rows.push(SettingRow { id: "site-zoom".into(), kind: RowKind::Zoom, in_use: None, title, state, control: RowControl::Zoom });
    rows
}

impl BrowserFrame {
    pub(super) fn toggle_site_menu(&mut self, cx: &mut Context<Self>) {
        let was_open = self.site_menu.is_open();
        self.close_transient_ui(cx);
        if was_open {
            return;
        }
        let ended = self.state.borrow().site_controls_ended;
        let menu = &mut self.site_menu;
        menu.ended_at_open = ended;
        // From wherever a departure left it.
        menu.presence.set(true, cx, |frame| &frame.site_menu.presence);
        menu.generation += 1;
        menu.toggled = None;
        let generation = menu.generation;
        self.emit(HostEvent::TransientUiOpened);
        self.emit(HostEvent::SiteControlsOpened { generation });
        cx.notify();
    }

    /// Render-time, at the top of the root render before any other borrow:
    /// close if the host ended this opening's session.
    pub(super) fn sync_site_menu(&mut self, cx: &mut Context<Self>) {
        let ended = self.state.borrow().site_controls_ended;
        if self.site_menu.is_open() && ended != self.site_menu.ended_at_open {
            self.close_transient_ui(cx);
        }
    }

    fn site_control(&mut self, control: SiteControlAction) {
        self.emit(HostEvent::SiteControl { generation: self.site_menu.generation, control });
    }

    fn flip(&mut self, id: SharedString, control: SiteControlAction, cx: &mut Context<Self>) {
        if !cx.reduce_motion() {
            self.site_menu.toggled = Some((id, Instant::now()));
            self.site_menu.clock.ensure_running(cx, |frame: &mut BrowserFrame| frame.site_menu.step());
        }
        self.site_control(control);
        cx.notify();
    }

    /// Every action that leaves the menu's own settings closes it first.
    fn leave_site_menu(&mut self, event: HostEvent, cx: &mut Context<Self>) {
        self.close_transient_ui(cx);
        self.emit(event);
    }

    pub(super) fn render_site_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let menu = &self.site_menu;
        let (actions, facts, zoom, strip) = {
            let state = self.state.borrow();
            let facts = state.site_controls.clone().filter(|facts| facts.generation == menu.generation);
            let strip = page_card_surface(theme, PageCardSurface::Web(state.url_bar_color));
            (state.extension_actions.clone(), facts, state.zoom_percent, strip)
        };
        let rows: Vec<Stateful<Div>> =
            setting_rows(facts.as_ref(), zoom).into_iter().map(|row| self.render_setting_row(row, cx)).collect();
        let site = facts.as_ref().map(|facts| facts.site.clone()).filter(|site| !site.is_empty());
        let glass = components::menu_glass(theme, components::GlassWeight::Regular);
        let panel = components::menu_surface(theme, &self.overlay_glass, theme.radius.panel.into())
            // The beak draws the edge, so the outline runs unbroken around it.
            .border_color(crate::ui_types::transparent_black())
            .shadow(crate::ui_types::gpui_shadows(theme.panel_shadow()))
            .mt(px(BEAK_H))
            .w(px(PANEL_W))
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(PAD))
            .child(self.render_site_keys(cx))
            .child(self.render_site_extensions(actions, cx))
            .child(section(
                components::section_header(theme, site.unwrap_or_else(|| String::from("This site"))),
                // The rows' own padding is the section's gap.
                div().flex().flex_col().my(px(-(ROW_H - DISC) / 2.0)).children(rows),
            ))
            .child(components::divider(theme))
            .child(self.render_site_footer(facts.as_ref(), cx));
        let (fill, hairline, highlight) = (glass.over(strip), glass.hairline, glass.highlight);
        let regions = self.drag_regions.clone();
        let beak = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let tip = regions.try_borrow().ok().and_then(|ui| ui.site_menu_button).map(|b| f32::from(b.center().x));
                paint_beak(bounds, tip, (fill, hairline, highlight), window);
            },
        )
        .absolute()
        .inset_0();
        let panel = div()
            .id("site-menu")
            .role(gpui::Role::Dialog)
            .aria_label("Site controls")
            .absolute()
            .top(px(PANEL_TOP - BEAK_H))
            .right(px(PANEL_RIGHT))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .child(beak)
            // Leaving: the panel is a picture of itself, not a control.
            .when(!menu.is_open(), |panel| panel.child(div().absolute().inset_0().occlude()));
        let panel = components::presented(panel, &menu.presence, components::PanelAnchor::Above);

        let root = div().absolute().inset_0();
        if menu.is_open() {
            let dismiss = cx.listener(|this, _, _, cx| this.close_transient_ui(cx));
            root.child(components::dismiss_backdrop_on("site-menu-backdrop", dismiss).child(panel))
        } else {
            root.child(panel)
        }
    }

    /// The four keys: page actions with a real Chromium command behind each.
    fn render_site_keys(&self, cx: &mut Context<Self>) -> Div {
        use crate::commands::Command;
        use crate::icons;
        let keys = [
            ("site-key-copy-link", "Copy Link", icons::LINK, Command::CopyCurrentUrl),
            ("site-key-find", "Find in Page", icons::SEARCH, Command::FindInPage),
            ("site-key-print", "Print", icons::PRINTER, Command::Print),
            ("site-key-inspect", "Developer Tools", icons::CODE_XML, Command::DeveloperTools),
        ];
        div().flex().flex_wrap().gap(px(GAP)).children(keys.map(|(id, label, icon, command)| {
            key(id, label, &self.theme, cx, move |this, window, cx| {
                this.close_transient_ui(cx);
                this.run_command(command, window, cx);
            })
            .child(glyph(icon, 18.0, &self.theme))
        }))
    }

    fn render_site_extensions(&self, actions: Vec<crate::state::ExtensionAction>, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let keys: Vec<AnyElement> =
            actions.into_iter().map(|action| self.render_extension_key(action, cx).into_any_element()).collect();
        let add = key("site-ext-add", "Add Extensions", theme, cx, |this, _, cx| {
            let input = WEB_STORE.into();
            this.leave_site_menu(HostEvent::Navigate { target: "new_tab", input }, cx);
        })
        .child(glyph(crate::icons::PLUS, 18.0, theme));
        let manage = text_button("site-ext-manage", "Manage", theme, cx, |this, _, cx| {
            this.leave_site_menu(HostEvent::ExtensionsManage, cx)
        });
        let header = components::section_header(theme, "Extensions").justify_between();
        let grid = div().flex().flex_wrap().gap(px(GAP)).children(keys).child(add);
        section(header.child(manage.mr(px(-ROW_BLEED))), grid)
    }

    fn render_extension_key(&self, action: crate::state::ExtensionAction, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let pending = self.extension_pending_id.as_deref() == Some(action.id.as_str());
        let title = if action.title.is_empty() { String::from("Extension") } else { action.title.clone() };
        let id = action.id.clone();
        // The menu stays up, the key spinning, until the popup shows and
        // takes its place (or at once when there is no popup).
        let key = key(format!("site-ext-{id}"), title, theme, cx, move |this, _, cx| {
            this.run_extension_action(id.clone(), None, cx)
        })
        // Its items act on the page or open pages, so the site menu closes
        // before the native menu runs.
        .on_mouse_down(
            MouseButton::Right,
            cx.listener({
                let id = action.id.clone();
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.leave_site_menu(HostEvent::ExtensionContextRequested { id: id.clone() }, cx);
                }
            }),
        );
        let key = if pending {
            key.child(crate::icons::icon(crate::icons::LOADER, px(18.0), theme.accent).with_animation(
                ElementId::Name(format!("site-ext-loader-{}", action.id).into()),
                Animation::new(Duration::from_millis(super::anim::SPIN_MS)).repeat(),
                |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
            ))
        } else if let Some(png) = &action.icon_png {
            key.child(img(crate::ui_types::gpui_image(&png)).size(px(20.0)).rounded(theme.radius.sm))
        } else {
            key.child(glyph(crate::icons::PUZZLE, 18.0, theme))
        };
        let pin_id = action.id.clone();
        key.when(!action.badge.is_empty(), |key| {
            key.child(components::badge(theme, action.badge.clone()).top(px(3.0)).right(px(3.0)))
        })
        .child(
            div()
                .id(ElementId::Name(format!("site-ext-pin-{}", action.id).into()))
                .absolute().bottom(px(-4.0)).right(px(-4.0)).size(px(16.0))
                .flex().items_center().justify_center().rounded_full().cursor_pointer().shadow_sm()
                .bg(if action.pinned { theme.text_primary } else { theme.palette_bg })
                .when(!action.pinned, |pin| pin.invisible().group_hover(GROUP, |s| s.visible()))
                .role(gpui::Role::Button)
                .aria_label(if action.pinned { "Unpin" } else { "Pin" })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.emit(HostEvent::ExtensionPinToggled { id: pin_id.clone() });
                    }),
                )
                .child(crate::icons::icon(crate::icons::PIN, px(10.0), if action.pinned { theme.palette_bg } else { theme.text_secondary })),
        )
    }

    /// One row over its fact: icon disc, Chromium's title and state line,
    /// and the row's control.
    fn render_setting_row(&self, row: SettingRow, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let line = match row.control {
            RowControl::Switch { on, action } => {
                let id = row.id.clone();
                let plate = crate::squircle::state_plate(GROUP, theme.radius.md.into(), None, Some(theme.surface_hover));
                control(row.id.clone(), plate, theme, cx, move |this, _, cx| this.flip(id.clone(), action, cx))
                    .role(gpui::Role::Switch)
                    .aria_label(row.title.clone())
                    .aria_toggled(on.into())
            }
            _ => div()
                .id(ElementId::Name(row.id.clone()))
                .role(gpui::Role::Group)
                .aria_label(row.title.clone())
                .relative()
                .flex()
                .items_center(),
        };
        let in_use = row.in_use.map(|hue| signal(theme, hue));
        let glyph = row.kind.glyph();
        let disc_fill = components::favorite_tile_style(theme, theme.palette_bg, &[]).fill;
        let disc = div().relative().size(px(DISC)).flex_none().flex().items_center().justify_center().rounded_full();
        let disc = disc
            .bg(in_use.map_or(disc_fill, |ink| ink.alpha(0.16)))
            .child(crate::icons::icon(glyph, px(16.0), in_use.unwrap_or(theme.text_primary)))
            .when_some(in_use, |disc, ink| {
                let dot = div().absolute().top_0().right_0().size(px(9.0)).rounded_full();
                disc.child(dot.bg(ink).border_1().border_color(theme.palette_bg))
            });
        let words =
            |size: Pixels, ink: Hsla, words: String| div().text_size(size).text_color(ink).truncate().child(words);
        let line = line.h(px(ROW_H)).mx(px(-ROW_BLEED)).px(px(ROW_BLEED)).justify_start().gap(px(10.0)).child(disc).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(words(px(components::MENU_ROW_TEXT), theme.text_primary, row.title).font_weight(gpui::FontWeight::MEDIUM))
                .child(words(theme.text.sidebar_row.into(), theme.text_muted, row.state)),
        );
        match row.control {
            RowControl::Switch { on, .. } => line.child(components::switch(self.site_menu.knob(&row.id, on), theme)),
            RowControl::Zoom => line.child(self.render_zoom_stepper(cx)),
            RowControl::None => line,
        }
    }

    fn render_zoom_stepper(&self, cx: &mut Context<Self>) -> Div {
        use crate::commands::Command;
        let theme = &self.theme;
        let zoomed = self.state.borrow().zoom_percent != 100;
        let step = |id: &'static str, label: &'static str, glyph: &'static str, command: Command| {
            round_button(id, label, glyph, 24.0, theme, cx, move |this, window, cx| {
                this.run_command(command, window, cx)
            })
        };
        div()
            .flex()
            .items_center()
            .gap(px(GAP))
            .child(step("site-zoom-out", "Zoom Out", crate::icons::MINUS, Command::ZoomOut))
            .when(zoomed, |stepper| {
                stepper.child(text_button("site-zoom-reset", "Reset", theme, cx, |this, window, cx| {
                    this.run_command(Command::ActualSize, window, cx)
                }))
            })
            .child(step("site-zoom-in", "Zoom In", crate::icons::PLUS, Command::ZoomIn))
    }

    fn render_site_footer(&self, facts: Option<&SiteControls>, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let (glyph, label, hue) = security_badge(facts.map_or(SecurityLevel::Neutral, |facts| facts.security_level));
        let ink = hue.map_or(theme.text_primary, |hue| signal(theme, hue));
        // Chromium's own Page Info: its words for this connection, its
        // certificate viewer.
        let pill = facts.map(|_| {
            let plate = crate::squircle::raised_plate(GROUP, px(FOOTER_H / 2.0), components::key_material(theme));
            control("site-security", plate, theme, cx, |this, _, cx| {
                this.leave_site_menu(HostEvent::SiteSettingsRequested { page: None, anchor: None }, cx)
            })
            .h(px(FOOTER_H))
            .px(px(if label.is_some() { 11.0 } else { 7.0 }))
            .gap(px(6.0))
            .aria_label(label.unwrap_or("Connection"))
            .child(crate::icons::icon(glyph, px(13.0), ink))
            .when_some(label, |pill, label| {
                pill.child(div().text_size(theme.text.sidebar_row).font_weight(gpui::FontWeight::MEDIUM).text_color(ink).child(label))
            })
        });
        let more = crate::icons::MORE_HORIZONTAL;
        let settings = round_button("site-settings", "Site Settings", more, FOOTER_H, theme, cx, |this, _, cx| {
            this.site_control(SiteControlAction::SiteSettings);
            this.close_transient_ui(cx);
        });
        div().h(px(FOOTER_H)).flex().items_center().children(pill).child(settings.ml_auto())
    }
}

/// What a chrome drawing the open menu shows: this opening's facts (none
/// until Chromium's push for it lands), the rows they make (zoom's last),
/// and the extensions with the one whose popup is pending.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SiteMenuProjection {
    pub site: Option<String>,
    pub security: Option<SecurityLevel>,
    pub rows: Vec<(String, RowKind, Option<f32>, String, String, Option<bool>)>,
    pub zoom: i32,
    /// Each extension and whether it is pinned.
    pub extensions: Vec<(super::secant_top_bar::Pinned, bool)>,
    pub pending: Option<String>,
    /// The menu's entry, linear `0..=1`: its presence.
    pub arrival: f32,
}

/// A press on a chrome's menu: each does what this menu's control does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SitePress {
    Command(crate::commands::Command),
    Extension(String),
    ExtensionMenu(String),
    Pin(String),
    AddExtensions,
    Manage,
    Toggle(String),
    Security,
    Settings,
    Dismiss,
}

impl BrowserFrame {
    pub(crate) fn site_menu_projection(&self) -> Option<SiteMenuProjection> {
        if !self.site_menu.is_open() {
            return None;
        }
        let state = self.state.borrow();
        let facts = state.site_controls.clone().filter(|facts| facts.generation == self.site_menu.generation);
        let rows = setting_rows(facts.as_ref(), state.zoom_percent)
            .into_iter()
            .map(|row| {
                let switch = match row.control {
                    RowControl::Switch { on, .. } => Some(on),
                    _ => None,
                };
                (row.id.to_string(), row.kind, row.in_use, row.title, row.state, switch)
            })
            .collect();
        Some(SiteMenuProjection {
            site: facts.as_ref().map(|facts| facts.site.clone()).filter(|site| !site.is_empty()),
            security: facts.as_ref().map(|facts| facts.security_level),
            rows,
            zoom: state.zoom_percent,
            extensions: state
                .extension_actions
                .iter()
                .map(|action| {
                    let pinned = super::secant_top_bar::Pinned {
                        id: action.id.clone(),
                        title: action.title.clone(),
                        badge: action.badge.clone(),
                        icon: action.icon_png.clone(),
                    };
                    (pinned, action.pinned)
                })
                .collect(),
            pending: self.extension_pending_id.clone(),
            arrival: self.site_menu.presence.progress(),
        })
    }

    /// A press on a chrome's menu, through the paths this menu's own
    /// controls take.
    pub(crate) fn site_menu_from_chrome(&mut self, press: SitePress, window: &mut Window, cx: &mut Context<Self>) {
        if !self.site_menu.is_open() {
            return;
        }
        match press {
            SitePress::Command(command) => {
                // A page key closes the menu first; the zoom steps keep it.
                if !matches!(command, crate::commands::Command::ZoomIn | crate::commands::Command::ZoomOut | crate::commands::Command::ActualSize) {
                    self.close_transient_ui(cx);
                }
                self.run_command(command, window, cx);
            }
            SitePress::Extension(id) => self.run_extension_action(id, None, cx),
            SitePress::ExtensionMenu(id) => self.leave_site_menu(HostEvent::ExtensionContextRequested { id }, cx),
            SitePress::Pin(id) => self.emit(HostEvent::ExtensionPinToggled { id }),
            SitePress::AddExtensions => self.leave_site_menu(HostEvent::Navigate { target: "new_tab", input: WEB_STORE.into() }, cx),
            SitePress::Manage => self.leave_site_menu(HostEvent::ExtensionsManage, cx),
            SitePress::Toggle(id) => {
                let control = {
                    let state = self.state.borrow();
                    let facts = state.site_controls.clone().filter(|facts| facts.generation == self.site_menu.generation);
                    setting_rows(facts.as_ref(), state.zoom_percent).into_iter().find(|row| row.id.as_ref() == id).and_then(|row| match row.control {
                        RowControl::Switch { action, .. } => Some(action),
                        _ => None,
                    })
                };
                if let Some(action) = control {
                    self.flip(id.into(), action, cx);
                }
            }
            SitePress::Security => self.leave_site_menu(HostEvent::SiteSettingsRequested { page: None, anchor: None }, cx),
            SitePress::Settings => {
                self.site_control(SiteControlAction::SiteSettings);
                self.close_transient_ui(cx);
            }
            SitePress::Dismiss => self.close_transient_ui(cx),
        }
        cx.notify();
    }
}

/// A section: its header, then its content, on the menu's one left edge.
fn section(header: Div, content: Div) -> Div {
    div().flex().flex_col().gap(px(GAP)).child(header).child(content)
}

/// The beak's two edges from (`tip` - reach, `base`) to (`tip` + reach,
/// `base`): a shoulder rounding off the panel's top edge, a straight run, a
/// rounded tip, and back down.
fn beak_edges(path: &mut PathBuilder, tip: f32, base: f32) {
    let at = |x: f32, y: f32| point(px(x), px(y));
    let len = BEAK_HALF.hypot(BEAK_H);
    let (dx, dy) = (BEAK_HALF / len, BEAK_H / len);
    let (s, r, apex) = (BEAK_SHOULDER, BEAK_TIP, base - BEAK_H);
    path.curve_to(at(tip - BEAK_HALF + dx * s, base - dy * s), at(tip - BEAK_HALF, base));
    path.line_to(at(tip - dx * r, apex + dy * r));
    path.curve_to(at(tip + dx * r, apex + dy * r), at(tip, apex));
    path.line_to(at(tip + BEAK_HALF - dx * s, base - dy * s));
    path.curve_to(at(tip + BEAK_HALF + s, base), at(tip + BEAK_HALF, base));
}

/// The panel's edge and its beak, over `bounds` (the panel and the beak's
/// height above it). The beak is the glass as it shows over the top bar's
/// flat strip, the page's own top colour, so it reads as one surface with the
/// panel. The hairline and the
/// top highlight run around both as one outline, inset half a pixel like the
/// border they replace. The tip points at `tip` (the sliders button's
/// centre), kept clear of the rounded corners.
fn paint_beak(bounds: Bounds<Pixels>, tip: Option<f32>, (fill, hairline, highlight): (Hsla, Hsla, Hsla), window: &mut Window) {
    let (x0, x1) = (f32::from(bounds.left()), f32::from(bounds.right()));
    let (top, bottom) = (f32::from(bounds.top()) + BEAK_H, f32::from(bounds.bottom()));
    let reach = BEAK_HALF + BEAK_SHOULDER;
    let (lo, hi) = (x0 + PANEL_RADIUS + reach, x1 - PANEL_RADIUS - reach);
    let tip = tip.unwrap_or(hi).clamp(lo, hi);
    let at = |x: f32, y: f32| point(px(x), px(y));
    let mut beak = PathBuilder::fill();
    beak.move_to(at(tip - reach, top));
    beak_edges(&mut beak, tip, top);
    beak.close();
    if let Ok(beak) = beak.build() {
        window.paint_path(beak, fill);
    }
    let outline = |drop: f32| {
        let (l, r, t, b, radius) = (x0 + 0.5, x1 - 0.5, top + 0.5 + drop, bottom - 0.5, PANEL_RADIUS - 0.5);
        let corner = point(px(radius), px(radius));
        let mut path = PathBuilder::stroke(px(1.0));
        path.move_to(at(l + radius, t));
        path.line_to(at(tip - reach, t));
        beak_edges(&mut path, tip, t);
        // Clockwise: each straight edge, then the corner it runs into.
        for (edge, end) in [((r - radius, t), (r, t + radius)), ((r, b - radius), (r - radius, b)),
            ((l + radius, b), (l, b - radius)), ((l, t + radius), (l + radius, t))] {
            path.line_to(at(edge.0, edge.1));
            path.arc_to(corner, px(0.0), false, true, at(end.0, end.1));
        }
        path.close();
        path.build().ok()
    };
    if let Some(edge) = outline(0.0) {
        window.paint_path(edge, hairline);
    }
    // The glass's 1px top highlight, under the hairline, fading out down the
    // corners as the inset highlight it replaces does.
    if let Some(edge) = outline(1.0) {
        let fade = (BEAK_H + PANEL_RADIUS) / f32::from(bounds.size.height);
        let stops = (gpui::linear_color_stop(highlight, 0.0), gpui::linear_color_stop(highlight.alpha(0.0), fade));
        window.paint_path(edge, gpui::linear_gradient(180.0, stops.0, stops.1));
    }
}

/// A menu control: one plate (a raised key, or a hover fill) that gives and
/// springs back on a press in the same frame (`squircle::StatePlate`). A
/// click, Enter/Space and a screen reader's press all run `activate`.
fn control(
    id: impl Into<SharedString>,
    plate: crate::squircle::StatePlate,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let activate = Rc::new(activate);
    let from_key = activate.clone();
    let element = div().id(ElementId::Name(id.into())).group(GROUP).relative().flex().items_center().justify_center();
    let element = element.cursor_pointer().role(gpui::Role::Button).child(plate);
    let activation = components::activation(cx, move |this, window, cx| from_key(this, window, cx));
    components::chrome_control(theme, element, activation).on_click(cx.listener(
        move |this, _: &gpui::ClickEvent, window, cx| {
            cx.stop_propagation();
            activate(this, window, cx)
        },
    ))
}

/// A glyph that brightens while its control is hovered.
fn glyph(glyph: &'static str, size: f32, theme: &Theme) -> impl IntoElement {
    let bright = theme.text_primary;
    crate::icons::icon(glyph, px(size), theme.text_secondary).group_hover(GROUP, move |s| s.text_color(bright))
}

/// One key of the grid, a page action or an extension alike: the raised
/// key material, no words on it, named by its tooltip and to a screen
/// reader.
fn key(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    let plate = crate::squircle::raised_plate(GROUP, px(KEY_RADIUS), components::key_material(theme));
    let key = control(id, plate, theme, cx, activate).w(px(KEY_W)).h(px(KEY_H)).flex_none();
    components::with_tooltip(key.aria_label(label.clone()), label, theme)
}

fn round_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    size: f32,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let plate = crate::squircle::raised_plate(GROUP, px(size / 2.0), components::key_material(theme));
    control(id, plate, theme, cx, activate).size(px(size)).flex_none().aria_label(label).child(glyph(icon, 14.0, theme))
}

/// A quiet inline text action ("Manage", "Reset").
fn text_button(
    id: &'static str,
    label: &'static str,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let bright = theme.text_primary;
    let plate = crate::squircle::state_plate(GROUP, theme.radius.md.into(), None, Some(theme.surface_hover));
    let words = div().relative().text_size(theme.text.sidebar_row).font_weight(gpui::FontWeight::MEDIUM).text_color(theme.text_muted);
    control(id, plate, theme, cx, activate)
        .aria_label(label)
        .h(px(22.0))
        .px(px(ROW_BLEED))
        .child(words.group_hover(GROUP, move |s| s.text_color(bright)).child(label))
}

#[cfg(test)]
#[path = "menus_tests.rs"]
mod tests;
