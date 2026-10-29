//! The site menu: the popover behind the top bar's sliders button.
//!
//! Every per-site fact on it is Chromium's — one PageInfo session for the
//! page the menu opened on ([`SiteControls`]) — and every write goes back
//! through Chromium's own gateway for it ([`HostEvent::SiteControl`]): a
//! switch moves when Chromium says it moved. The panel grows out of its
//! button and folds back into it on the house [`Presence`], and its height
//! chases its content on [`anim::LAYOUT_SPRING`].

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use super::anim::{self, AnimClock, Presence, Spring, eased_out_cubic};
use super::*;
use crate::host_event::{HostEvent, SiteControlAction};
use crate::state::{SecurityLevel, SiteControls, SiteCookies};
use crate::surfaces::PermissionKind;
use gpui::{AnyElement, Div, Hsla, Pixels, SharedString, Stateful};

/// 1px border + 12px padding leave 276px: four 63px keys with 8px gaps, or
/// six 41px tiles with 6px gaps, edge to edge on whole pixels.
const PANEL_W: f32 = 302.0;
const PANEL_PAD: f32 = 12.0;
const PANEL_RADIUS: f32 = 16.0;
const PANEL_TOP: f32 = 42.0;
const PANEL_RIGHT: f32 = 14.0;
/// The sliders button the panel grows out of.
const ORIGIN_TOP: f32 = 12.0;
const ORIGIN_SIZE: f32 = 28.0;
const ORIGIN_RADIUS: f32 = 8.0;
const FOOTER_H: f32 = 48.0;
/// A body height to grow toward before the first paint has measured one.
const BODY_GUESS: f32 = 320.0;
const KEY_H: f32 = 58.0;
const KEY_RADIUS: f32 = 12.0;
const TILE: f32 = 41.0;
const TILE_RADIUS: f32 = 11.0;
const ROW_H: f32 = 44.0;
const ROW_RADIUS: f32 = 10.0;
const CHIP: f32 = 28.0;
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
    /// The body's height, chasing the natural height the last paint measured.
    body: Spring,
    body_target: f32,
    measured: Rc<Cell<f32>>,
    clock: AnimClock,
    /// The row whose switch the user flipped, and when: its knob travels
    /// once Chromium's push shows the new state.
    toggled: Option<(SharedString, Instant)>,
}

impl SiteMenu {
    pub(super) fn new() -> Self {
        SiteMenu {
            presence: Presence::default(),
            generation: 0,
            body: Spring::at(0.0),
            body_target: 0.0,
            measured: Rc::new(Cell::new(0.0)),
            clock: AnimClock::new(),
            toggled: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Open, or still folding away.
    pub(super) fn is_visible(&self) -> bool {
        self.presence.is_mounted()
    }

    /// Start folding away. False if it was not open.
    pub(super) fn close(&mut self, cx: &mut Context<BrowserFrame>) -> bool {
        let was_open = self.is_open();
        self.presence.set(false, cx, |frame| &frame.site_menu.presence);
        was_open
    }

    fn step(&mut self) -> bool {
        let body = self.body.step(Instant::now(), anim::LAYOUT_SPRING, self.clock.reduced());
        if self.toggled.as_ref().is_some_and(|(_, at)| ms_since(*at) >= TOGGLE_MS) {
            self.toggled = None;
        }
        body || self.toggled.is_some()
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

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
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
struct SettingRow {
    id: SharedString,
    glyph: &'static str,
    /// The page is using it right now, in this ink.
    in_use: Option<Hsla>,
    title: String,
    state: String,
    control: RowControl,
}

enum RowControl {
    None,
    Switch { on: bool, action: SiteControlAction },
    Zoom,
}

/// The rows, in order: every PageInfo permission, third-party cookies when
/// Chromium shows that control, and zoom.
fn setting_rows(facts: Option<&SiteControls>, zoom: i32, theme: &Theme) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    if let Some(facts) = facts {
        rows.extend(facts.permissions.iter().enumerate().map(|(row, permission)| {
            let hue = if permission.kind == PermissionKind::Microphone { HUE_MIC } else { HUE_CAMERA };
            let action = SiteControlAction::Permission { row };
            SettingRow {
                id: format!("site-permission-{row}").into(),
                glyph: permission_glyph(permission.kind),
                in_use: permission.in_use.then(|| signal(theme, hue)),
                title: permission.title.clone(),
                state: permission.state.clone(),
                control: if permission.settable {
                    RowControl::Switch { on: permission.on, action }
                } else {
                    RowControl::None
                },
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
            let control = if facts.cookies_enforced {
                RowControl::None
            } else {
                RowControl::Switch { on: allowed, action }
            };
            let title = String::from("Third-Party Cookies");
            let (id, glyph) = ("site-cookies".into(), crate::icons::COOKIE);
            rows.push(SettingRow { id, glyph, in_use: None, title, state, control });
        }
    }
    let state = if zoom == 100 { String::from("Default") } else { format!("{zoom}%") };
    let title = String::from("Zoom");
    let (id, glyph) = ("site-zoom".into(), crate::icons::ZOOM_IN);
    rows.push(SettingRow { id, glyph, in_use: None, title, state, control: RowControl::Zoom });
    rows
}

impl BrowserFrame {
    pub(super) fn toggle_site_menu(&mut self, cx: &mut Context<Self>) {
        let was_open = self.site_menu.is_open();
        self.close_transient_ui(cx);
        if was_open {
            return;
        }
        let menu = &mut self.site_menu;
        // From wherever a fold-away left it.
        menu.presence.set(true, cx, |frame| &frame.site_menu.presence);
        menu.generation += 1;
        menu.toggled = None;
        let generation = menu.generation;
        self.emit(HostEvent::TransientUiOpened);
        self.emit(HostEvent::SiteControlsOpened { generation });
        cx.notify();
    }

    fn animate_site_menu(&mut self, cx: &mut Context<Self>) {
        self.site_menu.clock.ensure_running(cx, |frame: &mut BrowserFrame| frame.site_menu.step());
    }

    /// Render-time: chase the body height the last paint measured. Runs at
    /// the top of the root render, before any other borrow.
    pub(super) fn sync_site_menu_height(&mut self, cx: &mut Context<Self>) {
        let menu = &mut self.site_menu;
        let measured = menu.measured.get();
        if !menu.is_visible() || measured <= 0.0 || (measured - menu.body_target).abs() < 0.5 {
            return;
        }
        menu.body_target = measured;
        // The first measurement lands while the panel is still a button:
        // nothing to animate from.
        if menu.body.value() <= 0.0 || menu.presence.visibility() < 0.1 || cx.reduce_motion() {
            menu.body.jump(measured);
        } else {
            menu.body.set_target(measured);
            self.animate_site_menu(cx);
        }
    }

    fn site_control(&mut self, control: SiteControlAction) {
        self.emit(HostEvent::SiteControl { generation: self.site_menu.generation, control });
    }

    fn flip(&mut self, id: SharedString, control: SiteControlAction, cx: &mut Context<Self>) {
        if !cx.reduce_motion() {
            self.site_menu.toggled = Some((id, Instant::now()));
            self.animate_site_menu(cx);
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
        let (actions, facts, zoom) = {
            let state = self.state.borrow();
            let facts = state.site_controls.clone().filter(|facts| facts.generation == menu.generation);
            (state.extension_actions.clone(), facts, state.zoom_percent)
        };
        // Width leads, then the panel drops open (and folds up before it
        // narrows), so content is revealed top to bottom, never clipped
        // mid-word. Content arrives at full width and leaves first.
        let p = menu.presence.visibility();
        let body_h = if menu.body.value() > 0.0 { menu.body.value() } else { BODY_GUESS };
        let width = lerp(ORIGIN_SIZE, PANEL_W, eased_out_cubic((p / 0.6).clamp(0.0, 1.0)));
        let height = lerp(ORIGIN_SIZE, body_h + FOOTER_H, p);
        let radius = px(lerp(ORIGIN_RADIUS, PANEL_RADIUS, p));
        let content_alpha = eased_out_cubic(((p - 0.4) / 0.4).clamp(0.0, 1.0));
        let mut shadow = theme.panel_shadow();
        shadow.iter_mut().for_each(|s| s.color = s.color.alpha(s.color.a * p));

        let rows: Vec<Stateful<Div>> =
            setting_rows(facts.as_ref(), zoom, theme).into_iter().map(|row| self.render_setting_row(row, cx)).collect();
        let site = facts.as_ref().map(|facts| facts.site.clone()).filter(|site| !site.is_empty());
        let measured = menu.measured.clone();
        let body = div().absolute().top_0().right_0().w(px(PANEL_W - 2.0)).p(px(PANEL_PAD)).pb(px(8.0));
        let body = body
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(self.render_site_keys(cx))
            .child(self.render_site_extensions(actions, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(components::menu_section_header(theme, site.unwrap_or_else(|| String::from("This Site"))))
                    .child(div().flex().flex_col().gap(px(2.0)).children(rows)),
            )
            // Measures the natural body height every paint; a change asks for
            // one more frame so the height spring can chase it.
            .child(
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

        let clip = div().absolute().top_0().right_0().w(px(PANEL_W - 2.0));
        let footer = self.render_site_footer(facts.as_ref(), cx);
        let panel = components::menu_surface(theme, &self.overlay_glass, radius)
            .id("site-menu")
            .absolute()
            .top(px(lerp(ORIGIN_TOP, PANEL_TOP, p)))
            .right(px(PANEL_RIGHT))
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            // The shadow grows in with the panel.
            .when(p < 1.0, |panel| panel.shadow(shadow))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(clip.h(px((height - FOOTER_H - 2.0).max(0.0))).overflow_hidden().opacity(content_alpha).child(body))
            .child(footer.absolute().bottom_0().right_0().w(px(PANEL_W - 2.0)).opacity(content_alpha))
            // Folding away: the panel is a picture of itself, not a control.
            .when(!menu.is_open(), |panel| panel.child(div().absolute().inset_0().occlude()));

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
            ("site-key-find", "Find", icons::SEARCH, Command::FindInPage),
            ("site-key-read-later", "Read Later", icons::BOOKMARK_PLUS, Command::AddToReadingList),
            ("site-key-print", "Print", icons::PRINTER, Command::Print),
            ("site-key-inspect", "Inspect", icons::CODE_XML, Command::DeveloperTools),
        ];
        div().flex().gap(px(8.0)).children(keys.map(|(id, label, glyph, command)| {
            key(id, label, glyph, &self.theme, cx, move |this, window, cx| {
                this.close_transient_ui(cx);
                this.run_command(command, window, cx);
            })
        }))
    }

    fn render_site_extensions(&self, actions: Vec<crate::state::ExtensionAction>, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let tiles: Vec<AnyElement> =
            actions.into_iter().map(|action| self.render_extension_tile(action, cx).into_any_element()).collect();
        let add = tile("site-ext-add", "Add Extensions", theme, cx, |this, _, cx| {
            let input = WEB_STORE.into();
            this.leave_site_menu(HostEvent::Navigate { target: "new_tab", input }, cx);
        })
        .child(glyph(crate::icons::PLUS, 16.0, theme));
        let manage = text_button("site-ext-manage", "Manage", theme, cx, |this, _, cx| {
            this.leave_site_menu(HostEvent::ExtensionsManage, cx)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(components::menu_section_header(theme, "Extensions").justify_between().child(manage))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(tiles).child(add))
    }

    fn render_extension_tile(&self, action: crate::state::ExtensionAction, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let pending = self.extension_pending_id.as_deref() == Some(action.id.as_str());
        let title = if action.title.is_empty() { String::from("Extension") } else { action.title.clone() };
        // The tile's laid-out window bounds anchor the popup (pointer or
        // keyboard alike); recorded by this render's prepaint.
        let bounds: Rc<Cell<Option<gpui::Bounds<Pixels>>>> = Rc::default();
        let probe = bounds.clone();
        let id = action.id.clone();
        // The menu stays up, the tile spinning, until the popup shows: the
        // host then closes it (or at once when there is no popup).
        let tile = tile(
            format!("site-ext-{id}"),
            title,
            theme,
            cx,
            move |this, _, cx| {
                let Some(bounds) = bounds.get() else { return };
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
        let tile = if pending {
            tile.child(crate::icons::icon(crate::icons::LOADER, px(18.0), theme.accent).with_animation(
                ElementId::Name(format!("site-ext-loader-{}", action.id).into()),
                Animation::new(Duration::from_millis(anim::SPIN_MS)).repeat(),
                |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
            ))
        } else if let Some(png) = &action.icon_png {
            tile.child(img(png.clone()).size(px(20.0)).rounded(px(4.0)))
        } else {
            tile.child(crate::icons::icon(crate::icons::PUZZLE, px(18.0), theme.text_secondary))
        };
        let pin_id = action.id.clone();
        let pin_ink = if action.pinned { theme.accent } else { theme.text_muted };
        tile.when(!action.badge.is_empty(), |tile| {
            let badge = div().absolute().right(px(2.0)).bottom(px(2.0)).min_w(px(15.0)).h(px(15.0)).px(px(4.0));
            let badge = badge.flex().items_center().justify_center().rounded_full().bg(theme.badge_bg);
            tile.child(
                badge
                    .border_1()
                    .border_color(theme.palette_bg)
                    .text_size(px(9.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.badge_text)
                    .child(action.badge.clone()),
            )
        })
        // Pinned tiles wear the pin; any tile shows it under the pointer as
        // the affordance to pin. Chromium's ToolbarActionsModel owns the fact.
        .child(
            div()
                .id(ElementId::Name(format!("site-ext-pin-{}", action.id).into()))
                .absolute()
                .top(px(-3.0))
                .right(px(-3.0))
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.palette_bg)
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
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
                .child(crate::icons::icon(crate::icons::PIN, px(9.0), pin_ink)),
        )
    }

    /// One row over its fact: chip, Chromium's title and state line, and the
    /// row's control.
    fn render_setting_row(&self, row: SettingRow, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let line = match row.control {
            RowControl::Switch { on, action } => {
                let id = row.id.clone();
                control(row.id.clone(), ROW_RADIUS, (None, theme.surface_hover), theme, cx, move |this, _, cx| {
                    this.flip(id.clone(), action, cx)
                })
                .role(gpui::Role::Switch)
                .aria_toggled(on.into())
            }
            _ => div().id(ElementId::Name(row.id.clone())).relative().flex().items_center(),
        };
        let chip_fill = components::favorite_tile_style(theme, theme.palette_bg, &[]).fill;
        let chip = div().relative().size(px(CHIP)).flex_none().flex().items_center().justify_center().rounded_full();
        let chip = chip
            .bg(row.in_use.map_or(chip_fill, |ink| ink.alpha(0.16)))
            .child(crate::icons::icon(row.glyph, px(14.0), row.in_use.unwrap_or(theme.text_secondary)))
            .when_some(row.in_use, |chip, ink| {
                let dot = div().absolute().top_0().right_0().size(px(8.0)).rounded_full();
                chip.child(dot.bg(ink).border_1().border_color(theme.palette_bg))
            });
        let words =
            |size: f32, ink: Hsla, words: String| div().text_size(px(size)).text_color(ink).truncate().child(words);
        let line = line.h(px(ROW_H)).px(px(8.0)).justify_start().gap(px(10.0)).child(chip).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(words(13.0, theme.text_primary, row.title))
                .child(words(11.0, theme.text_muted, row.state)),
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
            .gap(px(4.0))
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
        let ink = hue.map_or(theme.text_secondary, |hue| signal(theme, hue));
        let plate = if hue.is_some() { (Some(ink.alpha(0.14)), ink.alpha(0.22)) } else { filled(theme) };
        // Chromium's own Page Info: its words for this connection, its
        // certificate viewer.
        let pill = facts.map(|_| {
            control("site-security", 14.0, plate, theme, cx, |this, _, cx| {
                this.leave_site_menu(HostEvent::SiteSettingsRequested { page: None, anchor: None }, cx)
            })
            .h(px(28.0))
            .px(px(if label.is_some() { 10.0 } else { 7.0 }))
            .gap(px(6.0))
            .aria_label(label.unwrap_or("Connection"))
            .child(crate::icons::icon(glyph, px(13.0), ink))
            .when_some(label, |pill, label| {
                pill.child(div().text_size(px(12.0)).font_weight(gpui::FontWeight::MEDIUM).text_color(ink).child(label))
            })
        });
        let more = crate::icons::MORE_HORIZONTAL;
        let settings = round_button("site-settings", "Site Settings", more, 28.0, theme, cx, |this, _, cx| {
            this.site_control(SiteControlAction::SiteSettings);
            this.close_transient_ui(cx);
        });
        let footer = div().h(px(FOOTER_H)).px(px(PANEL_PAD)).flex().items_center();
        footer.border_t_1().border_color(theme.border).children(pill).child(settings.ml_auto())
    }
}

/// The filled plate keys, tiles and round buttons wear: rest, then hover.
fn filled(theme: &Theme) -> (Option<Hsla>, Hsla) {
    let style = components::favorite_tile_style(theme, theme.palette_bg, &[]);
    (Some(style.fill), style.fill_hover)
}

/// A menu control: one squircle plate wearing `rest` until hovered and
/// `hover` under the pointer, which gives and springs back on a press in the
/// same frame (`squircle::state_plate`). A click, Enter/Space and a screen
/// reader's press all run `activate`.
fn control(
    id: impl Into<SharedString>,
    radius: f32,
    (rest, hover): (Option<Hsla>, Hsla),
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let activate = Rc::new(activate);
    let from_key = activate.clone();
    let element = div()
        .id(ElementId::Name(id.into()))
        .group(GROUP)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .child(crate::squircle::state_plate(GROUP, px(radius), rest, Some(hover)));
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

/// Words that brighten while their control is hovered.
fn caption(label: &'static str, size: f32, ink: Hsla, theme: &Theme) -> Div {
    let bright = theme.text_primary;
    div()
        .relative()
        .text_size(px(size))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(ink)
        .group_hover(GROUP, move |s| s.text_color(bright))
        .child(label)
}

/// A big action key: glyph over a caption.
fn key(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    control(id, KEY_RADIUS, filled(theme), theme, cx, activate)
        .flex_1()
        .h(px(KEY_H))
        .flex_col()
        .gap(px(6.0))
        .aria_label(label)
        .child(glyph(icon, 18.0, theme))
        .child(caption(label, 11.0, theme.text_secondary, theme))
}

/// An extension-sized tile, named on a hover dwell.
fn tile(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    let title: SharedString = title.into();
    let tile = control(id, TILE_RADIUS, filled(theme), theme, cx, activate);
    components::with_tooltip(tile.size(px(TILE)).flex_none().aria_label(title.clone()), title, theme)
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
    control(id, size / 2.0, filled(theme), theme, cx, activate)
        .size(px(size))
        .flex_none()
        .aria_label(label)
        .child(glyph(icon, 13.0, theme))
}

/// A quiet inline text action ("Manage", "Reset").
fn text_button(
    id: &'static str,
    label: &'static str,
    theme: &Theme,
    cx: &Context<BrowserFrame>,
    activate: impl Fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>) + 'static,
) -> Stateful<Div> {
    control(id, 6.0, (None, theme.surface_hover), theme, cx, activate)
        .h(px(22.0))
        .px(px(6.0))
        .child(caption(label, 12.0, theme.text_muted, theme))
}

#[cfg(test)]
#[path = "menus_tests.rs"]
mod tests;
