//! The site menu: the popover behind the top bar's sliders button.
//!
//! Every per-site fact on it is Chromium's — one PageInfo session for the
//! page the menu opened on ([`crate::state::SiteControls`]) — and every write
//! goes back through Chromium's own gateway for it ([`HostEvent::SiteControl`]).
//! The menu owns presentation and motion only: it never remembers a setting,
//! so a toggle moves when Chromium says it moved.
//!
//! Motion (Rauno Freiberg's "Invisible Details", Emil Kowalski): the panel
//! grows out of the button that opened it on a spring and folds back into it
//! on close; both ride one [`Spring`], so a reversal mid-flight turns around
//! from where the panel is, at the speed it had. Its height rides a second
//! spring, so content arriving or a disclosure opening never jumps the edge.
//! Presses inset the key's face in the same frame; hover lifts it a point.
//! Reduce Motion shows every end state at once.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use super::anim::{AnimClock, Spring, SpringConfig, eased_out_cubic};
use super::*;
use gpui::{AnyElement, Div, Hsla, Pixels, SharedString, Stateful};
use crate::host_event::{HostEvent, SiteControlAction};
use crate::state::{SecurityLevel, SiteControls, SiteCookies, SitePermission};
use crate::surfaces::PermissionKind;

/// Panel geometry. 1px border + 12px padding leave 276px of content: four
/// 63px keys with 8px gaps, or six 41px extension tiles with 6px gaps, both
/// edge to edge on whole pixels.
const PANEL_W: f32 = 302.0;
const PANEL_PAD: f32 = 12.0;
const PANEL_RADIUS: f32 = 16.0;
/// Where the panel's top-right corner rests: under the sliders button.
const PANEL_TOP: f32 = 42.0;
const PANEL_RIGHT: f32 = 14.0;
/// The button the panel grows out of (and folds back into).
const ORIGIN_TOP: f32 = 12.0;
const ORIGIN_SIZE: f32 = 28.0;
const ORIGIN_RADIUS: f32 = 8.0;
/// The footer rides the panel's animated bottom edge.
const FOOTER_H: f32 = 48.0;
/// A body height to grow toward before the first paint has measured one.
const BODY_GUESS: f32 = 320.0;

const KEY_H: f32 = 58.0;
const KEY_RADIUS: f32 = 12.0;
const TILE: f32 = 41.0;
const TILE_GAP: f32 = 6.0;
const TILE_RADIUS: f32 = 11.0;
const ROW_H: f32 = 44.0;
const ROW_RADIUS: f32 = 10.0;
const CHIP: f32 = 28.0;

/// Open: a quick response with a whisper of overshoot. Close: faster and
/// critically damped, so dismissal never bounces. Height: settles without
/// visible overshoot.
const OPEN: SpringConfig = SpringConfig::new(0.34, 0.78);
const CLOSE: SpringConfig = SpringConfig::new(0.22, 1.0);
const HEIGHT: SpringConfig = SpringConfig {
    rest: 0.25,
    ..SpringConfig::new(0.30, 0.92)
};
/// The knob's travel after a toggle Chromium confirmed.
const TOGGLE_MS: f32 = 200.0;

/// Shared group names (scoped per element on gpui's paint-time group stack).
const KEY_GROUP: &str = "site-key";
const ROW_GROUP: &str = "site-row";
const TILE_GROUP: &str = "site-tile";
const ROUND_GROUP: &str = "site-round";

const WEB_STORE: &str = "https://chromewebstore.google.com/category/extensions";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleKey {
    Permission(usize),
    Cookies,
}

/// The site menu's own state: whether it is open, which opening it is, and
/// its motion. Facts live in [`crate::state::WindowState::site_controls`].
pub(super) struct SiteMenu {
    open: bool,
    /// The current opening. The host's facts and every write carry it.
    generation: u64,
    /// 0 = folded into the button, 1 = open; moving on `presence_feel`.
    presence: Spring,
    presence_feel: SpringConfig,
    /// The body's height, chasing its painted natural height
    /// (`body_target`).
    body: Spring,
    body_target: f32,
    /// The natural body height the last paint measured.
    measured: Rc<Cell<f32>>,
    clock: AnimClock,
    security_open: bool,
    /// A toggle the user flipped, and when: its knob travels once Chromium's
    /// push shows the new state.
    toggled: Option<(ToggleKey, Instant)>,
}

impl SiteMenu {
    pub(super) fn new() -> Self {
        SiteMenu {
            open: false,
            generation: 0,
            presence: Spring::at(0.0),
            presence_feel: OPEN,
            body: Spring::at(0.0),
            body_target: 0.0,
            measured: Rc::new(Cell::new(0.0)),
            clock: AnimClock::new(),
            security_open: false,
            toggled: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Open, or still folding away.
    pub(super) fn is_visible(&self) -> bool {
        self.open || !self.presence.is_at_rest() || self.presence.value() > 0.0
    }

    /// Start folding away. False if it was not open.
    pub(super) fn close(&mut self, reduce_motion: bool) -> bool {
        if !self.open {
            return false;
        }
        self.open = false;
        if reduce_motion {
            self.presence.jump(0.0);
        } else {
            self.presence_feel = CLOSE;
            self.presence.set_target(0.0);
        }
        true
    }

    fn step(&mut self) -> bool {
        let now = Instant::now();
        let reduce = self.clock.reduced();
        let presence = self.presence.step(now, self.presence_feel, reduce);
        let body = self.body.step(now, HEIGHT, reduce);
        let toggle = self
            .toggled
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() * 1000.0 < TOGGLE_MS);
        if !toggle {
            self.toggled = None;
        }
        presence || body || toggle
    }

    /// Knob position 0 (off) ..= 1 (on) for a toggle showing `on`.
    fn knob(&self, key: ToggleKey, on: bool) -> f32 {
        let end = if on { 1.0 } else { 0.0 };
        match self.toggled {
            Some((flipped, at)) if flipped == key => {
                let t = eased_out_cubic(at.elapsed().as_secs_f32() * 1000.0 / TOGGLE_MS);
                (1.0 - end) + (2.0 * end - 1.0) * t
            }
            _ => end,
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn is_light(theme: &Theme) -> bool {
    crate::theme::relative_luminance(theme.palette_bg) >= 0.5
}

/// A signal color at `hue` (OKLCH degrees) that reads on this surface: one
/// lightness per appearance and a fixed share of the gamut's chroma, so
/// amber and red carry the same weight.
fn signal(theme: &Theme, hue: f32) -> Hsla {
    let l = if is_light(theme) { 0.55 } else { 0.80 };
    crate::oklch::Oklch {
        l,
        c: 0.82 * crate::oklch::gamut_max_chroma(l, hue),
        h_deg: hue,
    }
    .to_hsla()
}

const HUE_WARNING: f32 = 72.0;
const HUE_DANGER: f32 = 27.0;
/// macOS's privacy indicators: green for the camera, orange for the mic.
const HUE_CAMERA: f32 = 150.0;
const HUE_MIC: f32 = 58.0;

fn permission_glyph(kind: PermissionKind) -> &'static str {
    use PermissionKind::*;
    use crate::icons;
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

fn in_use_hue(kind: PermissionKind) -> f32 {
    match kind {
        PermissionKind::Microphone => HUE_MIC,
        _ => HUE_CAMERA,
    }
}

/// The footer pill's reading of Chromium's security level for this page.
fn security_badge(level: SecurityLevel) -> (&'static str, Option<&'static str>, Option<f32>) {
    match level {
        SecurityLevel::Secure => (crate::icons::LOCK, Some("Secure"), None),
        SecurityLevel::Warning => (crate::icons::SHIELD_ALERT, Some("Not secure"), Some(HUE_WARNING)),
        SecurityLevel::Dangerous => (crate::icons::TRIANGLE_ALERT, Some("Dangerous"), Some(HUE_DANGER)),
        // Internal pages, files, localhost: neither, so no word claims either.
        SecurityLevel::Neutral => (crate::icons::INFO, None, None),
    }
}

impl BrowserFrame {
    pub(super) fn toggle_site_menu(&mut self, cx: &mut Context<Self>) {
        if self.site_menu.is_open() {
            self.close_transient_ui(cx);
            return;
        }
        self.close_transient_ui(cx);
        let menu = &mut self.site_menu;
        menu.open = true;
        menu.generation += 1;
        menu.security_open = false;
        menu.toggled = None;
        if cx.reduce_motion() {
            menu.presence.jump(1.0);
        } else {
            // From wherever a fold-away left it, carrying its velocity.
            menu.presence_feel = OPEN;
            menu.presence.set_target(1.0);
        }
        let generation = menu.generation;
        self.animate_site_menu(cx);
        self.emit(HostEvent::TransientUiOpened);
        self.emit(HostEvent::SiteControlsOpened { generation });
        cx.notify();
    }

    pub(super) fn animate_site_menu(&mut self, cx: &mut Context<Self>) {
        self.site_menu
            .clock
            .ensure_running(cx, |frame: &mut BrowserFrame| frame.site_menu.step());
    }

    /// Render-time: chase the body height the last paint measured. Runs at
    /// the top of the root render, before any other borrow.
    pub(super) fn sync_site_menu_height(&mut self, cx: &mut Context<Self>) {
        let menu = &mut self.site_menu;
        if !menu.is_visible() {
            return;
        }
        let measured = menu.measured.get();
        if measured <= 0.0 || (measured - menu.body_target).abs() < 0.5 {
            return;
        }
        // The first measurement of an opening lands while the panel is still
        // a button: take it as is, there is nothing to animate from.
        if menu.body.value() <= 0.0 || menu.presence.value() < 0.1 || cx.reduce_motion() {
            menu.body_target = measured;
            menu.body.jump(measured);
            return;
        }
        menu.body_target = measured;
        menu.body.set_target(measured);
        self.animate_site_menu(cx);
    }

    fn site_control(&mut self, control: SiteControlAction) {
        self.emit(HostEvent::SiteControl {
            generation: self.site_menu.generation,
            control,
        });
    }

    fn flip(&mut self, key: ToggleKey, control: SiteControlAction, cx: &mut Context<Self>) {
        if !cx.reduce_motion() {
            self.site_menu.toggled = Some((key, Instant::now()));
            self.animate_site_menu(cx);
        }
        self.site_control(control);
        cx.notify();
    }

    fn run_from_site_menu(
        &mut self,
        command: crate::commands::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_transient_ui(cx);
        self.run_command(command, window, cx);
    }

    pub(super) fn render_site_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let menu = &self.site_menu;
        let (actions, facts, zoom) = {
            let state = self.state.borrow();
            let facts = state
                .site_controls
                .clone()
                .filter(|facts| facts.generation == menu.generation);
            (state.extension_actions.clone(), facts, state.zoom_percent)
        };

        let p = menu.presence.value();
        let settled_p = p.clamp(0.0, 1.0);
        let body_h = if menu.body.value() > 0.0 {
            menu.body.value()
        } else {
            BODY_GUESS
        };
        // Width leads: the panel reaches its full width early, then drops
        // open (and on close folds up before it narrows into the button), so
        // content is only ever revealed top to bottom, never clipped
        // mid-word at the side. Height carries the spring's overshoot.
        let width = lerp(ORIGIN_SIZE, PANEL_W, eased_out_cubic((p / 0.6).clamp(0.0, 1.0)));
        let height = lerp(ORIGIN_SIZE, body_h + FOOTER_H, p);
        let top = lerp(ORIGIN_TOP, PANEL_TOP, settled_p);
        let radius = px(lerp(ORIGIN_RADIUS, PANEL_RADIUS, settled_p));
        // Content arrives once the panel is full width and leaves first.
        let content_alpha = eased_out_cubic(((p - 0.4) / 0.4).clamp(0.0, 1.0));

        let measured = menu.measured.clone();
        let body = div()
            .absolute()
            .top_0()
            .right_0()
            .w(px(PANEL_W - 2.0))
            .p(px(PANEL_PAD))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(self.render_site_keys(facts.as_ref(), cx))
            .child(self.render_site_extensions(actions, cx))
            .child(self.render_site_settings(facts.as_ref(), zoom, cx))
            .when_some(
                facts.as_ref().filter(|_| menu.security_open),
                |body, facts| body.child(self.render_security_card(facts, cx)),
            )
            .child(
                // Measures the natural body height every paint; a change asks
                // for one more frame so the height spring can chase it.
                gpui::canvas(
                    move |bounds, window, _| {
                        let h = f32::from(bounds.size.height);
                        if (h - measured.get()).abs() > 0.5 {
                            measured.set(h);
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );

        let glass = components::menu_glass(theme);
        let mut shadows = theme.panel_shadow();
        for shadow in &mut shadows {
            shadow.color = shadow.color.alpha(shadow.color.a * settled_p);
        }
        shadows.push(gpui::BoxShadow {
            color: glass.highlight,
            offset: gpui::point(px(0.0), px(1.0)),
            blur_radius: px(0.0),
            spread_radius: px(0.0),
            inset: true,
        });

        let panel = components::menu_surface(theme)
            .id("site-menu")
            .absolute()
            .top(px(top))
            .right(px(PANEL_RIGHT))
            .w(px(width))
            .h(px(height))
            .rounded(radius)
            .shadow(shadows)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(overlay_glass::panel_probe(
                self.overlay_glass.clone(),
                overlay_glass::OverlayGlassSurface::SiteMenu,
                radius,
            ))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(PANEL_W - 2.0))
                    .h(px((height - FOOTER_H - 2.0).max(0.0)))
                    .overflow_hidden()
                    .opacity(content_alpha)
                    .child(body),
            )
            .child(
                self.render_site_footer(facts.as_ref(), cx)
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .w(px(PANEL_W - 2.0))
                    .opacity(content_alpha),
            )
            // Folding away: the panel is a picture of itself, not a control.
            .when(!menu.is_open(), |panel| {
                panel.child(div().absolute().inset_0().occlude())
            });

        let root = div().absolute().inset_0();
        if menu.is_open() {
            root.child(
                components::dismiss_backdrop_on(
                    "site-menu-backdrop",
                    cx.listener(|this, _, _, cx| this.close_transient_ui(cx)),
                )
                .child(panel),
            )
        } else {
            root.child(panel)
        }
    }

    /// The four keys: page actions with a real Chromium command behind each.
    fn render_site_keys(&self, facts: Option<&SiteControls>, cx: &mut Context<Self>) -> Div {
        use crate::commands::Command;
        let theme = &self.theme;
        let saved = facts.is_some_and(|facts| facts.in_reading_list);
        let command_key = |id: &'static str, label: &'static str, glyph: &'static str, command: Command| {
            key(id, label, glyph, theme, cx, move |this, window, cx| {
                this.run_from_site_menu(command, window, cx)
            })
        };
        div()
            .flex()
            .gap(px(8.0))
            .child(command_key("site-key-find", "Find", crate::icons::SEARCH, Command::FindInPage))
            .child(
                key(
                    "site-key-read-later",
                    if saved { "Saved" } else { "Read Later" },
                    if saved {
                        crate::icons::BOOK_CHECK
                    } else {
                        crate::icons::BOOKMARK_PLUS
                    },
                    theme,
                    cx,
                    |this, _, cx| {
                        this.site_control(SiteControlAction::ReadingList);
                        this.close_transient_ui(cx);
                    },
                )
                .aria_toggled(if saved {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                }),
            )
            .child(command_key("site-key-print", "Print", crate::icons::PRINTER, Command::Print))
            .child(command_key(
                "site-key-inspect",
                "Inspect",
                crate::icons::CODE_XML,
                Command::DeveloperTools,
            ))
    }

    fn render_site_extensions(
        &self,
        actions: Vec<crate::state::ExtensionAction>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let tiles: Vec<AnyElement> = actions
            .into_iter()
            .map(|action| self.render_extension_tile(action, cx).into_any_element())
            .collect();
        let add = tile_shell("site-ext-add", "Add Extensions", theme, cx, |this, _, cx| {
            this.close_transient_ui(cx);
            this.emit(HostEvent::Navigate {
                target: "new_tab",
                input: WEB_STORE.into(),
            });
        })
        .child(
            crate::icons::icon(crate::icons::PLUS, px(16.0), theme.text_muted)
                .group_hover(TILE_GROUP, |s| s.text_color(theme.text_primary)),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                section_header(theme, "Extensions").child(
                    text_button("site-ext-manage", "Manage", theme, cx, |this, _, cx| {
                        this.close_transient_ui(cx);
                        this.emit(HostEvent::ExtensionsManage);
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(TILE_GAP))
                    .children(tiles)
                    .child(add),
            )
    }

    fn render_extension_tile(
        &self,
        action: crate::state::ExtensionAction,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let pending = self.extension_pending_id.as_deref() == Some(action.id.as_str());
        let title = if action.title.is_empty() {
            String::from("Extension")
        } else {
            action.title.clone()
        };
        let id = action.id.clone();
        // The tile's laid-out window bounds, for the popup's anchor (pointer
        // or keyboard alike); recorded by this render's prepaint.
        let bounds: Rc<Cell<Option<gpui::Bounds<Pixels>>>> = Rc::new(Cell::new(None));
        let probe = bounds.clone();
        let mut tile = tile_shell(
            format!("site-ext-{}", action.id),
            title,
            theme,
            cx,
            // The menu stays up, the tile spinning, until the popup shows:
            // the host then closes it (or at once when there is no popup).
            move |this, _, cx| {
                let Some(bounds) = bounds.get() else {
                    return;
                };
                this.extension_pending_id = Some(id.clone());
                cx.notify();
                this.emit(HostEvent::ExtensionActionClicked {
                    id: id.clone(),
                    x: f32::from(bounds.origin.x).round(),
                    y: f32::from(bounds.origin.y).round(),
                    w: f32::from(bounds.size.width).round(),
                    h: f32::from(bounds.size.height).round(),
                });
            },
        )
        .child(
            gpui::canvas(move |b, _, _| probe.set(Some(b)), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener({
                let id = action.id.clone();
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    // Its items act on the page or open pages ("Manage
                    // extension"), so the site menu closes before the native
                    // menu runs: nothing is left drawn over what they show.
                    this.close_transient_ui(cx);
                    this.emit(HostEvent::ExtensionContextRequested { id: id.clone() });
                }
            }),
        );
        tile = if pending {
            tile.child(
                crate::icons::icon(crate::icons::LOADER, px(18.0), theme.accent).with_animation(
                    ElementId::Name(format!("site-ext-loader-{}", action.id).into()),
                    Animation::new(Duration::from_millis(820)).repeat(),
                    |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
                ),
            )
        } else if let Some(png) = &action.icon_png {
            tile.child(img(png.clone()).size(px(20.0)).rounded(px(4.0)))
        } else {
            tile.child(crate::icons::icon(crate::icons::PUZZLE, px(18.0), theme.text_secondary))
        };
        if !action.badge.is_empty() {
            tile = tile.child(
                div()
                    .absolute()
                    .right(px(2.0))
                    .bottom(px(2.0))
                    .min_w(px(15.0))
                    .h(px(15.0))
                    .px(px(4.0))
                    .rounded_full()
                    .bg(theme.badge_bg)
                    .border_1()
                    .border_color(theme.palette_bg)
                    .text_size(px(9.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.badge_text)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(action.badge.clone()),
            );
        }
        // Pinned tiles wear the pin; any tile shows it under the pointer as
        // the affordance to pin. Chromium's ToolbarActionsModel owns the fact.
        let pin_id = action.id.clone();
        let pin_ink = if action.pinned {
            theme.accent
        } else {
            theme.text_muted
        };
        tile.child(
            div()
                .id(ElementId::Name(format!("site-ext-pin-{}", action.id).into()))
                .absolute()
                .top(px(-3.0))
                .right(px(-3.0))
                .size(px(16.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.palette_bg)
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .when(!action.pinned, |pin| {
                    pin.invisible().group_hover(TILE_GROUP, |s| s.visible())
                })
                .role(gpui::Role::Button)
                .aria_label(if action.pinned { "Unpin" } else { "Pin" })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.emit(HostEvent::ExtensionPinToggled { id: pin_id.clone() });
                    }),
                )
                .child(crate::icons::icon(crate::icons::PIN, px(9.0), pin_ink)),
        )
    }

    /// The page's settings: Chromium's permission rows, its third-party
    /// cookie control, and zoom.
    fn render_site_settings(
        &self,
        facts: Option<&SiteControls>,
        zoom: i32,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(facts) = facts {
            for (row, permission) in facts.permissions.iter().enumerate() {
                rows.push(self.render_permission_row(row, permission, cx).into_any_element());
            }
            if facts.cookies != SiteCookies::Hidden {
                rows.push(self.render_cookies_row(facts, cx).into_any_element());
            }
        }
        rows.push(self.render_zoom_row(zoom, cx).into_any_element());
        let title = facts.map(|facts| facts.site.clone()).filter(|site| !site.is_empty());
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_header(theme, title.unwrap_or_else(|| String::from("This Site"))))
            .child(div().flex().flex_col().gap(px(2.0)).children(rows))
    }

    fn render_permission_row(
        &self,
        row: usize,
        permission: &SitePermission,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let key = ToggleKey::Permission(row);
        let in_use = permission.in_use.then(|| signal(theme, in_use_hue(permission.kind)));
        let line = setting_row(
            format!("site-permission-{row}"),
            permission_glyph(permission.kind),
            in_use,
            permission.title.clone(),
            permission.state.clone(),
            theme,
        );
        if !permission.settable {
            return line;
        }
        let knob = self.site_menu.knob(key, permission.on);
        let on = permission.on;
        pressable(line.cursor_pointer(), cx, move |this, _, cx| {
            this.flip(key, SiteControlAction::Permission { row }, cx)
        })
        .role(gpui::Role::Switch)
        .aria_toggled(toggled(on))
        .child(row_hover_plate(theme))
        .child(switch(knob, theme))
    }

    fn render_cookies_row(&self, facts: &SiteControls, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let allowed = facts.cookies == SiteCookies::Allowed;
        let mut state = String::from(if allowed { "Allowed" } else { "Blocked" });
        if facts.cookies_enforced {
            state.push_str(" by your settings");
        } else if let Some(count) = facts.cookie_sites_allowed {
            // Chromium's count of sites allowed to use cookies here.
            state.push_str(&match count {
                1 => String::from(" · 1 site allowed"),
                n => format!(" · {n} sites allowed"),
            });
        }
        let line = setting_row(
            "site-cookies",
            crate::icons::COOKIE,
            None,
            String::from("Third-Party Cookies"),
            state,
            theme,
        );
        if facts.cookies_enforced {
            return line;
        }
        let knob = self.site_menu.knob(ToggleKey::Cookies, allowed);
        pressable(line.cursor_pointer(), cx, move |this, _, cx| {
            this.flip(
                ToggleKey::Cookies,
                SiteControlAction::ThirdPartyCookies { blocked: allowed },
                cx,
            )
        })
        .role(gpui::Role::Switch)
        .aria_toggled(toggled(allowed))
        .child(row_hover_plate(theme))
        .child(switch(knob, theme))
    }

    fn render_zoom_row(&self, zoom: i32, cx: &mut Context<Self>) -> Stateful<Div> {
        use crate::commands::Command;
        let theme = &self.theme;
        let step = |id: &'static str, label: &'static str, glyph: &'static str, command: Command| {
            round_button(id, label, glyph, px(24.0), theme, cx, move |this, window, cx| {
                this.run_command(command, window, cx)
            })
        };
        setting_row(
            "site-zoom",
            crate::icons::ZOOM_IN,
            None,
            String::from("Zoom"),
            if zoom == 100 {
                String::from("Default")
            } else {
                format!("{zoom}%")
            },
            theme,
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(step("site-zoom-out", "Zoom Out", crate::icons::MINUS, Command::ZoomOut))
                .when(zoom != 100, |stepper| {
                    stepper.child(text_button(
                        "site-zoom-reset",
                        "Reset",
                        theme,
                        cx,
                        |this, window, cx| this.run_command(Command::ActualSize, window, cx),
                    ))
                })
                .child(step("site-zoom-in", "Zoom In", crate::icons::PLUS, Command::ZoomIn)),
        )
    }

    /// Chromium's own words for this connection, opened from the footer pill.
    fn render_security_card(&self, facts: &SiteControls, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let fill = components::favorite_tile_style(theme, theme.palette_bg, &[]).fill;
        div()
            .relative()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(crate::squircle::plate(px(12.0), Some(fill), None))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(facts.security_summary.clone()),
            )
            .when(!facts.security_details.is_empty(), |card| {
                card.child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme.text_secondary)
                        .child(facts.security_details.clone()),
                )
            })
            .when(facts.has_certificate, |card| {
                card.child(div().pt(px(4.0)).child(text_button(
                    "site-certificate",
                    "View Certificate",
                    theme,
                    cx,
                    |this, _, cx| {
                        this.site_control(SiteControlAction::Certificate);
                        this.close_transient_ui(cx);
                    },
                )))
            })
    }

    fn render_site_footer(&self, facts: Option<&SiteControls>, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let level = facts.map_or(SecurityLevel::Neutral, |facts| facts.security_level);
        let (glyph, label, hue) = security_badge(level);
        let ink = hue.map_or(theme.text_secondary, |hue| signal(theme, hue));
        let expanded = self.site_menu.security_open;
        let pill = pressable(
            div()
                .id("site-security")
                .group(ROUND_GROUP)
                .relative()
                .h(px(28.0))
                .px(px(if label.is_some() { 10.0 } else { 7.0 }))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(label.unwrap_or("Connection"))
                .aria_expanded(expanded)
                .child(round_plates(px(14.0), theme, hue.map(|_| ink.alpha(0.14))))
                .child(crate::icons::icon(glyph, px(13.0), ink))
                .when_some(label, |pill, label| {
                    pill.child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(ink)
                            .child(label),
                    )
                }),
            cx,
            |this, _, cx| {
                this.site_menu.security_open = !this.site_menu.security_open;
                cx.notify();
            },
        );
        div()
            .h(px(FOOTER_H))
            .px(px(PANEL_PAD))
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(theme.border)
            .child(if facts.is_some() {
                pill.into_any_element()
            } else {
                div().into_any_element()
            })
            .child(round_button(
                "site-settings",
                "Site Settings",
                crate::icons::MORE_HORIZONTAL,
                px(28.0),
                theme,
                cx,
                |this, _, cx| {
                    this.site_control(SiteControlAction::SiteSettings);
                    this.close_transient_ui(cx);
                },
            ))
    }
}

/// Hover dwell before a tile's name appears.
const TOOLTIP_DELAY: Duration = Duration::from_millis(450);

/// The name pill a tile's tooltip renders. Built on CORE gpui's `.tooltip()`
/// — that machinery lives in `Window` itself, so it works in the embedded
/// window. gpui_component's `Tooltip` does NOT: it registers with `Root`'s
/// per-window `TooltipOverlay`, and Tangent windows never mount `Root`
/// (docs/idioms.md, "The gpui-component contract").
struct TooltipLabel {
    label: SharedString,
    theme: Theme,
}

impl Render for TooltipLabel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Outer padding offsets the pill from the cursor anchor gpui uses.
        div().pl(px(6.0)).pt(px(12.0)).child(
            div()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(self.theme.palette_bg)
                .border_1()
                .border_color(self.theme.border)
                .shadow_sm()
                .text_size(px(12.0))
                .text_color(self.theme.text_secondary)
                .child(self.label.clone()),
        )
    }
}

type Activate = dyn Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>);

/// Pointer click and keyboard activation (Enter/Space, a screen reader's
/// press) run the same `activate`.
fn pressable(
    element: Stateful<Div>,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let activate: Rc<Activate> = Rc::new(activate);
    let from_key = activate.clone();
    components::chrome_control(
        element,
        components::activation(cx, move |this, window, cx| from_key(this, window, cx)),
    )
    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
        cx.stop_propagation();
        activate(this, window, cx)
    }))
}

/// The tactile face every key and tile shares: rest, hover and pressed
/// squircle plates on a face that insets 1.5pt while pressed — the press
/// reads as the key sinking, in the frame the pointer goes down — while the
/// root lifts a point under the pointer. The root keeps its layout box, so
/// nothing around it moves.
fn face(group: &'static str, id: impl Into<SharedString>, radius: Pixels, theme: &Theme) -> Stateful<Div> {
    let style = components::favorite_tile_style(theme, theme.palette_bg, &[]);
    let edge = if is_light(theme) {
        gpui::hsla(0.0, 0.0, 1.0, 0.65)
    } else {
        gpui::hsla(0.0, 0.0, 1.0, 0.07)
    };
    let pressed = style.fill_hover.alpha((style.fill_hover.a * 1.35).min(1.0));
    let id: SharedString = id.into();
    div()
        .id(ElementId::Name(format!("{id}-face").into()))
        .absolute()
        .inset_0()
        .group_active(group, |s| {
            s.top(px(1.5)).bottom(px(1.5)).left(px(1.5)).right(px(1.5))
        })
        .child(crate::squircle::rest_plate(
            group,
            radius,
            Some(style.fill),
            Some((px(1.0), edge)),
        ))
        .child(crate::squircle::hover_plate(
            group,
            radius,
            Some(style.fill_hover),
            Some((px(1.0), edge)),
        ))
        .child(
            crate::squircle::plate(radius, Some(pressed), None)
                .id(ElementId::Name(format!("{id}-pressed").into()))
                .invisible()
                .group_active(group, |s| s.visible()),
        )
}

/// A big action key: glyph over a caption.
fn key(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .id(id)
            .group(KEY_GROUP)
            .relative()
            .flex_1()
            .h(px(KEY_H))
            .cursor_pointer()
            .hover(|s| s.top(px(-1.0)))
            .role(gpui::Role::Button)
            .aria_label(label)
            .child(face(KEY_GROUP, id, px(KEY_RADIUS), theme))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        crate::icons::icon(glyph, px(18.0), theme.text_secondary)
                            .group_hover(KEY_GROUP, |s| s.text_color(theme.text_primary)),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .group_hover(KEY_GROUP, |s| s.text_color(theme.text_primary))
                            .child(label),
                    ),
            ),
        cx,
        activate,
    )
}

/// An extension-sized tile: the tactile face, a centered child, its name on
/// a hover dwell.
fn tile_shell(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let title: SharedString = title.into();
    let tooltip_theme = theme.clone();
    let tooltip = title.clone();
    pressable(
        div()
            .id(ElementId::Name(id.clone()))
            .group(TILE_GROUP)
            .relative()
            .size(px(TILE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.top(px(-1.0)))
            .role(gpui::Role::Button)
            .aria_label(title)
            .tooltip_show_delay(TOOLTIP_DELAY)
            .tooltip(move |_, cx| {
                cx.new(|_| TooltipLabel {
                    label: tooltip.clone(),
                    theme: tooltip_theme.clone(),
                })
                .into()
            })
            .child(face(TILE_GROUP, id, px(TILE_RADIUS), theme)),
        cx,
        activate,
    )
}

/// A row's text: Chromium's title over its state line.
fn setting_row(
    id: impl Into<SharedString>,
    glyph: &'static str,
    in_use: Option<Hsla>,
    title: String,
    state: String,
    theme: &Theme,
) -> Stateful<Div> {
    let chip_fill = components::favorite_tile_style(theme, theme.palette_bg, &[]).fill;
    let id: SharedString = id.into();
    div()
        .id(ElementId::Name(id))
        .group(ROW_GROUP)
        .relative()
        .h(px(ROW_H))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .relative()
                .size(px(CHIP))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(in_use.map_or(chip_fill, |ink| ink.alpha(0.16)))
                .child(crate::icons::icon(
                    glyph,
                    px(14.0),
                    in_use.unwrap_or(theme.text_secondary),
                ))
                .when_some(in_use, |chip, ink| {
                    // The page is using it right now.
                    chip.child(
                        div()
                            .absolute()
                            .top(px(0.0))
                            .right(px(0.0))
                            .size(px(8.0))
                            .rounded_full()
                            .bg(ink)
                            .border_1()
                            .border_color(theme.palette_bg),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme.text_primary)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(state),
                ),
        )
}

fn row_hover_plate(theme: &Theme) -> Div {
    crate::squircle::hover_plate(ROW_GROUP, px(ROW_RADIUS), Some(theme.surface_hover), None)
}

fn toggled(on: bool) -> gpui::accesskit::Toggled {
    if on {
        gpui::accesskit::Toggled::True
    } else {
        gpui::accesskit::Toggled::False
    }
}

/// A switch whose knob sits at `knob` (0 off ..= 1 on); the track takes the
/// accent once the knob is past halfway.
fn switch(knob: f32, theme: &Theme) -> Div {
    const W: f32 = 30.0;
    const H: f32 = 18.0;
    const KNOB: f32 = 14.0;
    let off_fill = components::favorite_tile_style(theme, theme.palette_bg, &[]).fill_hover;
    let lit = knob >= 0.5;
    div()
        .relative()
        .flex_none()
        .w(px(W))
        .h(px(H))
        .rounded_full()
        .bg(if lit { switch_on(theme) } else { off_fill })
        .child(
            div()
                .absolute()
                .top(px((H - KNOB) / 2.0))
                .left(px(2.0 + knob * (W - KNOB - 4.0)))
                .size(px(KNOB))
                .rounded_full()
                .bg(gpui::hsla(0.0, 0.0, 1.0, 1.0))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, 0.25),
                    offset: gpui::point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                    inset: false,
                }]),
        )
}

/// A lit switch: the space's accent hue at one lightness and a fixed share of
/// the gamut, so it reads with the same weight (and holds a white knob) on
/// every theme. An achromatic accent has no hue to keep; it lights blue.
fn switch_on(theme: &Theme) -> Hsla {
    let accent = crate::oklch::Oklch::from_hsla(theme.accent);
    let h_deg = if accent.c < 0.03 { 250.0 } else { accent.h_deg };
    crate::oklch::Oklch {
        l: 0.62,
        c: 0.85 * crate::oklch::gamut_max_chroma(0.62, h_deg),
        h_deg,
    }
    .to_hsla()
}

/// Rest and hover plates of a round control; `rest` tints a signal pill.
fn round_plates(radius: Pixels, theme: &Theme, rest: Option<Hsla>) -> Div {
    let style = components::favorite_tile_style(theme, theme.palette_bg, &[]);
    div()
        .absolute()
        .inset_0()
        .child(crate::squircle::rest_plate(
            ROUND_GROUP,
            radius,
            Some(rest.unwrap_or(style.fill)),
            None,
        ))
        .child(crate::squircle::hover_plate(
            ROUND_GROUP,
            radius,
            Some(rest.map_or(style.fill_hover, |fill| fill.alpha(fill.a * 1.6))),
            None,
        ))
}

fn round_button(
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    size: Pixels,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .id(id)
            .group(ROUND_GROUP)
            .relative()
            .size(size)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .active(|s| s.top(px(0.5)))
            .role(gpui::Role::Button)
            .aria_label(label)
            .child(round_plates(size / 2.0, theme, None))
            .child(
                crate::icons::icon(glyph, px(13.0), theme.text_secondary)
                    .group_hover(ROUND_GROUP, |s| s.text_color(theme.text_primary)),
            ),
        cx,
        activate,
    )
}

/// A quiet inline text action ("Manage", "Reset").
fn text_button(
    id: &'static str,
    label: &'static str,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .id(id)
            .h(px(22.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .hover(|s| s.text_color(theme.text_primary).bg(theme.surface_hover))
            .role(gpui::Role::Button)
            .child(label),
        cx,
        activate,
    )
}

/// A section's heading, inset to the rows' chips, with room on the right
/// for one quiet action.
fn section_header(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .h(px(22.0))
        .pl(px(8.0))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(label.into()),
        )
}

#[cfg(test)]
mod tests {
    use super::super::test_window::{mount, take_events, tick, with_frame};
    use super::*;
    use crate::state::{SiteControls, SiteCookies, SitePermission};

    fn facts(generation: u64) -> SiteControls {
        SiteControls {
            generation,
            site: "example.com".into(),
            security_level: SecurityLevel::Secure,
            security_summary: "Connection is secure".into(),
            security_details: String::new(),
            has_certificate: true,
            cookies: SiteCookies::Hidden,
            cookies_enforced: false,
            cookie_sites_allowed: None,
            in_reading_list: false,
            permissions: vec![SitePermission {
                kind: PermissionKind::Camera,
                title: "Camera".into(),
                state: "Allowed".into(),
                on: true,
                settable: true,
                in_use: false,
            }],
        }
    }

    #[gpui::test]
    fn each_opening_starts_its_own_session_and_writes_name_it(cx: &mut gpui::TestAppContext) {
        let (cx, state) = mount(cx, |_| {});
        with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
        let opened = take_events();
        assert!(opened.iter().any(|e| e == r#"{"type":"site_controls_opened","generation":1}"#), "{opened:?}");
        state.borrow_mut().site_controls = Some(facts(1));
        tick(cx);
        with_frame(cx, |frame, _, cx| {
            frame.flip(ToggleKey::Permission(0), SiteControlAction::Permission { row: 0 }, cx)
        });
        assert!(
            take_events().iter().any(|e| e
                == r#"{"type":"site_control","generation":1,"control":{"kind":"permission","row":0}}"#)
        );
        // Close and reopen: a new opening, so the last one's facts are not
        // this menu's until the host answers for generation 2.
        with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
        with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
        assert!(
            take_events().iter().any(|e| e == r#"{"type":"site_controls_opened","generation":2}"#)
        );
    }

    #[gpui::test]
    fn the_menu_folds_away_visibly_and_reduce_motion_ends_it_at_once(cx: &mut gpui::TestAppContext) {
        let (cx, _) = mount(cx, |_| {});
        with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
        // One frame of growth, so there is a panel to fold away.
        with_frame(cx, |frame, _, _| {
            frame.site_menu.step();
            assert!(frame.site_menu.presence.value() > 0.0);
        });
        with_frame(cx, |frame, _, cx| {
            frame.close_transient_ui(cx);
            assert!(!frame.site_menu.is_open());
            assert!(frame.site_menu.is_visible(), "closing is a motion, not a cut");
        });
        cx.update(|_, cx| cx.set_reduce_motion(true));
        with_frame(cx, |frame, _, cx| {
            frame.toggle_site_menu(cx);
            assert_eq!(frame.site_menu.presence.value(), 1.0);
            frame.close_transient_ui(cx);
            assert!(!frame.site_menu.is_visible());
        });
    }

    #[test]
    fn a_confirmed_toggle_travels_from_where_it_was() {
        let mut menu = SiteMenu::new();
        let key = ToggleKey::Permission(0);
        assert_eq!(menu.knob(key, true), 1.0);
        menu.toggled = Some((key, Instant::now()));
        // Chromium has confirmed "on": the knob starts at off and travels.
        assert!(menu.knob(key, true) < 0.5);
        // Another row is not moving.
        assert_eq!(menu.knob(ToggleKey::Cookies, true), 1.0);
    }
}
