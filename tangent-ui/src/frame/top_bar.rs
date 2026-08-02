//! The top bar: frame gutter (loading pill) + page-coloured URL strip.
//!
//! The bar is its own child entity ([`TopBar`], E4 of the entity split): it
//! owns the loading-pill clock/fade state that used to live on
//! [`BrowserFrame`] and renders the gutter, nav cluster, stealth URL, zoom
//! chip, reader toggle, and site-menu button. Everything it displays
//! (url_text, can_go_back/forward, zoom, the displayed
//! contents' loading flag, the active tab's reader flag, empty_state) normally
//! comes from host-pushed [`WindowState`] data read through the shared state
//! Rc. While the root-owned space draft is open, one pure projection replaces
//! those page facts with blank/disabled draft chrome. Nav/zoom/reader clicks
//! go straight to the host via the bridge; the palette and the root-owned
//! site-menu overlay are reached through [`TopBarEvent`]s the parent routes.
//! The parent positions the bar (the absolute wrapper in the root render) and
//! mirrors the site menu's open state into [`TopBar::set_site_menu_held`] so
//! the button shows pressed while the overlay is up.

use super::*;
use crate::host_event::HostEvent;

/// Events the bar emits to its parent frame (`cx.subscribe_in` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum TopBarEvent {
    /// The stealth URL was clicked: open the command palette (a sibling
    /// entity only the root can reach) in Navigate mode.
    OpenPalette,
    /// The site-menu button was clicked: toggle the root-owned page-controls
    /// overlay (menus.rs). The parent flips it and mirrors the new state back
    /// via [`TopBar::set_site_menu_held`].
    ToggleSiteMenu,
    /// The inline expand button (shown while the sidebar is collapsed, first
    /// slot of the nav cluster) was clicked: the parent runs the same
    /// animated toggle as the chrome button / Cmd+S.
    ToggleSidebar,
}

impl gpui::EventEmitter<TopBarEvent> for TopBar {}

/// The top bar: the frame gutter with the floating loading pill, and the URL
/// row that caps the page-coloured content card.
pub(super) struct TopBar {
    /// Shared per-window state — read for the host-pushed URL/nav/zoom/tab
    /// data the bar displays. Never the root entity handle: the root may
    /// update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
    /// Root-owned ephemeral create-space state. It is read only to project a
    /// blank draft top bar; it never enters WindowState or emits to the host.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// Loading pill: stamped while the active tab loads (fade-in + width
    /// oscillation), and briefly after (fade-out).
    pill_clock: AnimClock,
    pill_fade_out: Option<std::time::Instant>,
    /// Display mirror of the root's `site_menu_open` (the overlay itself
    /// stays root-owned in menus.rs). The parent writes it on every
    /// open/close so the button shows held while the menu is up.
    site_menu_held: bool,
    /// Copy-link feedback: stamped when the URL lands on the clipboard.
    /// Drives both the link→check glyph morph and the "Link copied" toast;
    /// cleared by [`TopBar::copy_frame`] once the toast has faded.
    copied_at: Option<std::time::Instant>,
    /// Notify loop behind the copy feedback (morph + toast).
    copy_clock: AnimClock,
    /// Last host load-start epoch consumed by the breathing pill.
    seen_loading_generation: u64,
    /// When the current load started. The reload glyph becomes a STOP X only
    /// once a load has outlived the twirl, which makes that swap one-way per
    /// load instead of a race between two independently-timed facts.
    load_started_at: Option<std::time::Instant>,
    /// Last host reload-start epoch consumed by the reload twirl.
    seen_reload_generation: u64,
    /// Button held: when the press started. The glyph winds while held.
    reload_pressed: Option<std::time::Instant>,
    /// Released (or a reload this button did not initiate): when the tail
    /// started, and the angle it started from.
    reload_release: Option<(std::time::Instant, f32)>,
    /// Notify loop and timestamp behind the reload twirl.
    reload_clock: AnimClock,
    /// The window-drag dead-zone probe cell (frame/drag_regions.rs), shared
    /// with the root. This bar's paint probes record the gutter, strip, and
    /// cluster bounds; the strip's dead space between them becomes window
    /// drag handles.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// Shared content-keyed decode cache for host-pushed extension icons.
    favicon_cache: FaviconCache,
}

struct TopBarProjection {
    url_text: String,
    can_go_back: bool,
    can_go_forward: bool,
    zoom: i32,
    active_is_loading: bool,
    loading_generation: u64,
    reload_generation: u64,
    reader_active: bool,
    sidebar_collapsed: bool,
    pinned_actions: Vec<crate::state::ExtensionAction>,
    page_actions_visible: bool,
    url_interactive: bool,
    reload_enabled: bool,
}

/// The URL pill's size caps. Between them it is sized by its content.
const URL_PILL_MIN: gpui::Pixels = px(104.0);
const URL_PILL_MAX: gpui::Pixels = px(520.0);
/// The copy-link glyph, smaller than the nav cluster's 16px: a secondary
/// action attached to the pill, not a peer of back/forward/reload.
const COPY_GLYPH: gpui::Pixels = px(13.0);

/// How long the release tail runs.
const RELOAD_TAIL_S: f32 = 0.56;

/// Whether the reload button is currently the STOP button.
///
/// One fact, and it only moves one way per load: has this load outlived the
/// twirl? A load with no recorded start (already in flight when this bar first
/// rendered) is past it by definition.
fn reload_shows_stop(loading: bool, load_elapsed_s: Option<f32>) -> bool {
    loading && load_elapsed_s.is_none_or(|elapsed| elapsed >= RELOAD_TAIL_S)
}

/// The wind a reload with no press behind it starts from: what ~50ms of hold
/// would have reached, so the keyboard and the button twirl alike.
const UNHELD_WIND_DEG: f32 = 24.0;

/// The release tail: carry ~18° past wherever the wind-up reached (140ms),
/// then settle back to exactly 0 (420ms).
///
/// Ending at 0 is the property that matters. A tail that stops short leaves
/// the glyph standing crooked, which is how a twirl becomes a bug report.
fn reload_tail_angle(from: f32, elapsed_s: f32) -> f32 {
    const OVERSHOOT: f32 = 18.0;
    if elapsed_s < 0.14 {
        from + OVERSHOOT * eased_out_cubic(elapsed_s / 0.14)
    } else {
        (from + OVERSHOOT) * (1.0 - eased_out_cubic((elapsed_s - 0.14) / 0.42))
    }
}

/// Produce only the chrome facts that the currently presented viewport may
/// expose. While a draft is open none of the committed page's URL, history,
/// load/reload, reader, zoom, extension, or collapse state crosses this seam.
fn project_top_bar(state: &WindowState, draft_open: bool) -> TopBarProjection {
    if draft_open {
        return TopBarProjection {
            url_text: String::new(),
            can_go_back: false,
            can_go_forward: false,
            zoom: 100,
            active_is_loading: false,
            loading_generation: 0,
            reload_generation: 0,
            reader_active: false,
            sidebar_collapsed: false,
            pinned_actions: Vec::new(),
            page_actions_visible: false,
            url_interactive: false,
            reload_enabled: false,
        };
    }

    let active_tab = state
        .active_tab_id
        .as_ref()
        .and_then(|key| state.tabs.iter().find(|tab| &tab.key == key));
    TopBarProjection {
        url_text: if state.empty_state {
            String::new()
        } else {
            format_url(&state.url_text)
        },
        can_go_back: state.can_go_back,
        can_go_forward: state.can_go_forward,
        zoom: state.zoom_percent,
        active_is_loading: state.displayed_is_loading,
        loading_generation: state.displayed_loading_generation,
        reload_generation: state.displayed_reload_generation,
        reader_active: active_tab.map(|tab| tab.is_reader).unwrap_or(false),
        sidebar_collapsed: state.sidebar_collapsed,
        pinned_actions: state
            .extension_actions
            .iter()
            .filter(|action| action.pinned)
            .cloned()
            .collect(),
        page_actions_visible: true,
        url_interactive: true,
        reload_enabled: true,
    }
}

impl TopBar {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        favicon_cache: FaviconCache,
    ) -> Self {
        TopBar {
            state,
            space_draft,
            theme,
            bridge,
            drag_regions,
            favicon_cache,
            pill_clock: AnimClock::new(),
            pill_fade_out: None,
            site_menu_held: false,
            copied_at: None,
            copy_clock: AnimClock::new(),
            seen_loading_generation: 0,
            load_started_at: None,
            seen_reload_generation: 0,
            reload_pressed: None,
            reload_release: None,
            reload_clock: AnimClock::new(),
        }
    }

    /// Parent-written mirror of the site menu's open state (dedups, so every
    /// open/close call path may write unconditionally).
    pub(super) fn set_site_menu_held(&mut self, held: bool, cx: &mut Context<Self>) {
        if self.site_menu_held != held {
            self.site_menu_held = held;
            cx.notify();
        }
    }

    /// Loading-pill state machine: stamp on load-start, arm the fade-out on
    /// load-end, clear after the fade. Returns `(opacity, width_fraction)`
    /// while the pill is visible.
    fn pill_frame(
        &mut self,
        active_is_loading: bool,
        load_started: bool,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32)> {
        if load_started {
            self.pill_clock.stamp();
            self.pill_fade_out = None;
        }
        if active_is_loading {
            self.pill_fade_out = None;
            if self.pill_clock.started().is_none() {
                self.pill_clock.stamp();
            }
        } else if self.pill_clock.started().is_some() && self.pill_fade_out.is_none() {
            self.pill_fade_out = Some(std::time::Instant::now());
        }
        if let Some(out) = self.pill_fade_out
            && out.elapsed().as_millis() > 260
        {
            self.pill_clock.clear_stamp();
            self.pill_fade_out = None;
        }
        let pill: Option<(f32, f32)> = self.pill_clock.started().map(|started| {
            let t = started.elapsed().as_secs_f32();
            let fade_in = (t * 5.0).min(1.0);
            let fade_out = self
                .pill_fade_out
                .map(|out| 1.0 - (out.elapsed().as_secs_f32() * 4.0).min(1.0))
                .unwrap_or(1.0);
            // Length breathes between ~22% and ~42% of the island width.
            let frac = 0.32 + 0.10 * (t * 2.4).sin();
            (fade_in * fade_out, frac)
        });
        if pill.is_some() {
            self.pill_clock
                .ensure_running(cx, |view| view.pill_clock.started().is_some());
        } else {
            self.pill_clock.stop();
        }
        pill
    }

    /// Copy-feedback state machine, driven by `copied_at`. Returns
    /// `(glyph_morph, toast)`: `glyph_morph` is the link→check crossfade
    /// fraction (`None` once the glyph has settled back to the link), `toast`
    /// is `(opacity, rise_px)` for the "Link copied" pill (`None` after it
    /// fades). Clears `copied_at` when both are done.
    fn copy_frame(&mut self, cx: &mut Context<Self>) -> (Option<f32>, Option<(f32, f32)>) {
        // Toast: 150ms in, hold to 1.65s, 250ms out => 1.9s total (the glyph
        // morph — 150ms in, hold to 1.2s, 150ms back — ends earlier).
        const TOTAL_S: f32 = 1.9;
        if let Some(at) = self.copied_at
            && at.elapsed().as_secs_f32() >= TOTAL_S
        {
            self.copied_at = None;
        }
        let Some(at) = self.copied_at else {
            self.copy_clock.stop();
            return (None, None);
        };
        self.copy_clock
            .ensure_running(cx, |view| view.copied_at.is_some());
        let t = at.elapsed().as_secs_f32();
        let glyph = (t < 1.35).then(|| {
            if t < 1.2 {
                eased_out_cubic(t / 0.15)
            } else {
                1.0 - eased_out_cubic((t - 1.2) / 0.15)
            }
        });
        let opacity = if t < 1.65 {
            eased_out_cubic(t / 0.15)
        } else {
            1.0 - eased_out_cubic((t - 1.65) / 0.25)
        };
        // Entry slide: starts 6px high, settles onto its rest position.
        let rise = 6.0 * (1.0 - eased_out_cubic(t / 0.15));
        (glyph, Some((opacity, rise)))
    }

    fn held_angle(pressed: std::time::Instant) -> f32 {
        90.0 * eased_out_cubic(pressed.elapsed().as_secs_f32() / 0.5)
    }

    /// Reload twirl, driven by the PRESS.
    ///
    /// This is the original behaviour, restored. It was replaced (7d12552,
    /// "always-complete twirl") by a host-epoch-driven full 360° turn, and two
    /// things went wrong at once: a turn is not a twirl, and the host epoch it
    /// now depended on never arrived, because the reload classification was
    /// being read before it was written (see DisplayedLoadingObserver). The
    /// visible result was no animation at all, then -- once that was fixed --
    /// a full spin. Neither was ever the design.
    ///
    /// A press needs nothing from Chromium, which is the real reason to drive
    /// it this way: the acknowledgement of a click cannot be broken by a
    /// navigation-classification bug. The host epoch still gets a twirl, for
    /// reloads this button did not initiate (Cmd+R, the menu, the page), but
    /// it is no longer the only path to one.
    ///
    /// Completion is time-latched throughout, so releasing early or the load
    /// stopping immediately cannot truncate the tail.
    fn reload_frame(&mut self, new_epochs: u64, cx: &mut Context<Self>) -> Option<f32> {
        fn keep_running(view: &mut TopBar) -> bool {
            view.reload_pressed.is_some() || view.reload_release.is_some()
        }
        if new_epochs > 0 && !keep_running(self) {
            // A reload this button did not initiate (Cmd+R, the menu, the
            // page). There is no press to wind it, so it starts from the angle
            // a FLICK of the button would have reached -- otherwise the
            // keyboard gets only the bare overshoot and reads as a twitch
            // beside the same command from the mouse.
            self.reload_release = Some((std::time::Instant::now(), UNHELD_WIND_DEG));
        }
        if let Some((released, from)) = self.reload_release {
            let r = released.elapsed().as_secs_f32();
            if r < RELOAD_TAIL_S {
                self.reload_clock.ensure_running(cx, keep_running);
                return Some(reload_tail_angle(from, r));
            }
            self.reload_release = None;
        }
        if let Some(pressed) = self.reload_pressed {
            self.reload_clock.ensure_running(cx, keep_running);
            return Some(Self::held_angle(pressed));
        }
        self.reload_clock.stop();
        None
    }

    /// Shared release path (`on_mouse_up` in the button, `on_mouse_up_out` for
    /// a drag that leaves it): hand the wound angle to the tail.
    fn end_reload_press(&mut self, cx: &mut Context<Self>) {
        if let Some(pressed) = self.reload_pressed.take() {
            self.reload_release = Some((std::time::Instant::now(), Self::held_angle(pressed)));
            cx.notify();
        }
    }
}

impl Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Scoped borrows, cloned out: no RefCell borrow may live across the
        // listeners built below.
        let theme = self.theme.borrow().clone();
        // For slicing the window-space frame gradient (the gutter is the
        // gradient's top band).
        let viewport_height = window.viewport_size().height;
        let draft_open = self.space_draft.borrow().is_presented();
        let (projection, strip_surface, host_loading_generation, host_reload_generation) = {
            let state = self.state.borrow();
            let surface = if draft_open || state.empty_state {
                PageCardSurface::Glass
            } else {
                PageCardSurface::Web(state.url_bar_color)
            };
            (
                project_top_bar(&state, draft_open),
                page_card_surface(&theme, surface),
                state.displayed_loading_generation,
                state.displayed_reload_generation,
            )
        };
        let TopBarProjection {
            url_text,
            can_go_back,
            can_go_forward,
            zoom,
            active_is_loading,
            loading_generation,
            reload_generation,
            reader_active,
            sidebar_collapsed,
            pinned_actions,
            page_actions_visible,
            url_interactive,
            reload_enabled,
        } = projection;

        // A draft has no page feedback. Drop any in-flight pill/spin/copy
        // animation immediately, while consuming the host epochs privately so
        // discarding the draft does not replay hidden page activity.
        let (pill, copy_glyph, copy_toast, reload_angle) = if draft_open {
            self.pill_clock.stop();
            self.pill_fade_out = None;
            self.copied_at = None;
            self.copy_clock.stop();
            self.reload_pressed = None;
            self.reload_release = None;
            self.reload_clock.stop();
            self.seen_loading_generation = host_loading_generation;
            self.seen_reload_generation = host_reload_generation;
            (None, None, None, None)
        } else {
            // Loading pill: while the ACTIVE tab loads, a thin pill floats in
            // the top frame gutter — fades in, oscillates, then fades out.
            let new_load_cycles = loading_generation.wrapping_sub(self.seen_loading_generation);
            self.seen_loading_generation = loading_generation;
            if new_load_cycles > 0 {
                self.load_started_at = Some(std::time::Instant::now());
            } else if !active_is_loading {
                self.load_started_at = None;
            }
            let new_reload_epochs = reload_generation.wrapping_sub(self.seen_reload_generation);
            self.seen_reload_generation = reload_generation;
            let pill = self.pill_frame(active_is_loading, new_load_cycles > 0, cx);
            let (copy_glyph, copy_toast) = self.copy_frame(cx);
            let reload_angle = self.reload_frame(new_reload_epochs, cx);
            (pill, copy_glyph, copy_toast, reload_angle)
        };

        // Drag-zone probe hygiene: the copy-link button only exists when
        // there is a URL; clear its probe on the frames that don't build it
        // (a paint probe can never clear itself), so the dead-zone walk
        // doesn't cut around a button that is no longer there.
        {
            let mut regions = self.drag_regions.borrow_mut();
            if url_text.is_empty() {
                regions.copy_button = None;
            }
            if !page_actions_visible {
                regions.right_cluster = None;
            }
        }

        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        // The gutter remains frame. The strip is the opaque page surface or
        // the exact Landing/draft glass material, and that resolved surface
        // alone selects the ink pole.
        let ink = theme.strip_ink(strip_surface);

        // Top frame gutter above the strip; the loading pill floats inside
        // it. Full width inside the parent's right-frame-edge inset.
        // Its fill is the window-space gradient's TOP band (the parent
        // positions the bar at the window top), so it meets the sidebar
        // column at the identical color instead of painting the gradient's
        // bottom color along the top of the window.
        let mut gutter = div()
            .w_full()
            .h(edge)
            .bg(theme.frame_fill_band(px(0.0), edge, viewport_height))
            .flex()
            .items_center()
            .justify_center()
            // Drag-zone probe: the gutter's only occupant is the
            // (non-interactive) loading pill, so the whole band is a window
            // drag handle.
            .relative()
            .child(drag_regions::drag_region_probe(
                self.drag_regions.clone(),
                drag_regions::DragProbe::Gutter,
            ));
        if let Some((opacity, frac)) = pill {
            gutter = gutter.child(
                div()
                    .h(px(3.0))
                    .w(gpui::relative(frac))
                    .rounded_full()
                    .bg(theme.text_primary.alpha(0.85 * opacity)),
            );
        }

        // The URL row is the page card's cap. Only its outer top corners round;
        // its bottom edge meets content as one square, gapless seam.
        let strip = div()
            .h(bar_height)
            .bg(strip_surface)
            .rounded_tl(theme.metrics.island_radius)
            .rounded_tr(theme.metrics.island_radius)
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .px(theme.space.md)
            // Drag-zone probes: the strip's own bounds plus each occupied
            // cluster below; the gaps between clusters become window drag
            // handles (frame/drag_regions.rs).
            .relative()
            .child(drag_regions::drag_region_probe(
                self.drag_regions.clone(),
                drag_regions::DragProbe::Strip,
            ))
            // Nav cluster, built here (not `components::nav_buttons_ink`)
            // because the reload button carries the press-spin transform:
            // same icon_button_ink primitives, same order/gap. While the
            // sidebar is COLLAPSED the traffic lights are hidden (the host
            // hides them for content bounds x <= 8) and the chrome
            // "sidebar-toggle" button is gone too — the expand affordance
            // moves INLINE here as the cluster's first button, so no
            // left-padding clearance is needed anymore.
            .child({
                let expand = sidebar_collapsed.then(|| {
                    components::icon_button_ink(
                        "sidebar-expand",
                        crate::icons::PANEL_LEFT,
                        &theme,
                        true,
                        ink,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.emit(TopBarEvent::ToggleSidebar);
                        }),
                    )
                });
                let mut back = components::icon_button_ink(
                    "nav-back",
                    crate::icons::CHEVRON_LEFT,
                    &theme,
                    can_go_back,
                    ink,
                );
                if can_go_back {
                    back = back.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.bridge.emit(HostEvent::NavBack)),
                    );
                }
                let mut forward = components::icon_button_ink(
                    "nav-forward",
                    crate::icons::CHEVRON_RIGHT,
                    &theme,
                    can_go_forward,
                    ink,
                );
                if can_go_forward {
                    forward = forward.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.bridge.emit(HostEvent::NavForward)),
                    );
                }
                // Reload: X (stop) while the page loads, except while a
                // host-driven full-turn latch owns the reload glyph. The
                // epoch comes from a primary-main-frame DidStartNavigation
                // reload classification carried through DidStartLoading.
                // Stop-X, decided from ONE fact that only moves one way per
                // load: has this load outlived the twirl?
                //
                // It used to be `loading && !twirl_running`, and those two
                // change several frames apart -- so a Cmd+R (where the host
                // epoch lands after loading goes true) rendered X, then the
                // twirl started and it snapped back to the arrow, then the
                // twirl ended and it snapped to X again. Three glyph changes
                // for one keypress. Gating on elapsed time instead makes the
                // swap monotone: arrow through the whole twirl, then X if the
                // page is still going, and never back until the load ends.
                let show_stop = reload_shows_stop(
                    active_is_loading,
                    self.load_started_at.map(|at| at.elapsed().as_secs_f32()),
                );
                let group = "icon-btn";
                let reload_ink = if reload_enabled {
                    ink.text.alpha(0.78)
                } else {
                    theme.text_disabled
                };
                let mut glyph = crate::icons::icon(
                    if show_stop {
                        crate::icons::X
                    } else {
                        crate::icons::ROTATE_CW
                    },
                    px(16.0),
                    reload_ink,
                );
                if reload_enabled {
                    glyph = glyph.group_hover(group, move |style| style.text_color(ink.text));
                }
                if let Some(reload_angle) = reload_angle.filter(|angle| *angle != 0.0) {
                    glyph = glyph.with_transformation(Transformation::rotate(percentage(
                        reload_angle / 360.0,
                    )));
                }
                let mut reload = div()
                    .id("nav-reload")
                    .group(group)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme.radius.sm)
                    .child(glyph);
                if reload_enabled {
                    reload = reload
                        .cursor_pointer()
                        .hover(move |style| style.bg(ink.hover_fill))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.bridge.emit(HostEvent::NavReload);
                                // The twirl is the GESTURE's, not the
                                // navigation's: it winds while held and
                                // releases on the way up, so the
                                // acknowledgement of a click cannot be lost to
                                // anything happening downstream in Chromium.
                                this.reload_pressed = Some(std::time::Instant::now());
                                cx.notify();
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.end_reload_press(cx)),
                        )
                        // A press that drags off the button still releases:
                        // otherwise the glyph stays wound at its held angle.
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.end_reload_press(cx)),
                        );
                }
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    // Drag-zone probe: the nav cluster's bounds (including
                    // the inline expand button while collapsed) are cut out
                    // of the strip's drag zones.
                    .relative()
                    .child(drag_regions::drag_region_probe(
                        self.drag_regions.clone(),
                        drag_regions::DragProbe::NavCluster,
                    ))
                    .children(expand)
                    .child(back)
                    .child(forward)
                    .child(reload)
            })
            // Stealth URL: quiet text sized to its own content, brightening
            // on hover; clicking opens the palette in Navigate mode.
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child({
                        let mut url_bar = div()
                            .id("url-bar")
                            .min_w(URL_PILL_MIN)
                            .max_w(URL_PILL_MAX)
                            .h(px(26.0))
                            .pl(px(6.0))
                            .pr(px(12.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .rounded(theme.radius.full)
                            .overflow_hidden()
                            // Drag-zone probe: the pill itself is a click
                            // target (opens the palette); the flex_1 dead
                            // space either side of it drags the window.
                            .relative()
                            .child(drag_regions::drag_region_probe(
                                self.drag_regions.clone(),
                                drag_regions::DragProbe::UrlPill,
                            ))
                            // Copy link lives INSIDE the pill, at its left.
                            // As a sibling it sat a fixed gap from the pill's
                            // EDGE while the text stayed centred in the pill's
                            // minimum width, so the space between icon and
                            // text grew as the URL got shorter. Inside, one
                            // content run is measured and centred together and
                            // the spacing is constant at every length.
                            //
                            // It writes the FULL url (WindowState.url_text —
                            // the same source the palette's "Copy Current URL"
                            // uses; the pill shows the format_url-trimmed
                            // host), then morphs link→check and raises the
                            // toast.
                            .children((!url_text.is_empty()).then(|| {
                                let group = "copy-link";
                                let button = div()
                                    .id("copy-link")
                                    .group(group)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .size(px(18.0))
                                    .rounded(theme.radius.xs)
                                    // Drag-zone probe; the render-side clear
                                    // above handles the empty-URL frames where
                                    // this button is not built.
                                    .relative()
                                    .child(drag_regions::drag_region_probe(
                                        self.drag_regions.clone(),
                                        drag_regions::DragProbe::CopyButton,
                                    ))
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(ink.hover_fill))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            // Nested inside the pill now, so
                                            // stop the click reaching the
                                            // palette-open handler underneath.
                                            cx.stop_propagation();
                                            let url = this.state.borrow().url_text.clone();
                                            if url.is_empty() {
                                                return;
                                            }
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                url,
                                            ));
                                            this.copied_at = Some(std::time::Instant::now());
                                            cx.notify();
                                        }),
                                    );
                                match copy_glyph {
                                    // At rest: a plain link glyph with the
                                    // standard group-hover brighten.
                                    None => button.child(
                                        crate::icons::icon(
                                            crate::icons::LINK,
                                            COPY_GLYPH,
                                            ink.text.alpha(0.78),
                                        )
                                        .group_hover(group, move |style| {
                                            style.text_color(ink.text)
                                        }),
                                    ),
                                    // Mid-feedback: link and check stacked,
                                    // opacity crossfaded (colors pinned for the
                                    // morph; hover recolor resumes when it
                                    // settles).
                                    Some(f) => button.child(
                                        div()
                                            .relative()
                                            .size(COPY_GLYPH)
                                            .child(div().absolute().inset_0().child(
                                                crate::icons::icon(
                                                    crate::icons::LINK,
                                                    COPY_GLYPH,
                                                    ink.text.alpha(0.78 * (1.0 - f)),
                                                ),
                                            ))
                                            .child(div().absolute().inset_0().child(
                                                crate::icons::icon(
                                                    crate::icons::CHECK,
                                                    COPY_GLYPH,
                                                    ink.text.alpha(0.90 * f),
                                                ),
                                            )),
                                    ),
                                }
                            }))
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .text_size(theme.text.url_text)
                                    .text_color(ink.muted)
                                    .child(if url_text.is_empty() {
                                        "Search or enter address".to_string()
                                    } else {
                                        url_text.clone()
                                    }),
                            );
                        if url_interactive {
                            url_bar = url_bar
                                .cursor_pointer()
                                .hover(move |s| s.bg(ink.hover_fill).text_color(ink.text))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(TopBarEvent::OpenPalette);
                                    }),
                                );
                        }
                        url_bar
                    }),
            )
            // Page controls are absent while the viewport presents a draft:
            // no zoom, reader, extension, or site-menu affordance may imply
            // that the committed page is still live underneath.
            .children(page_actions_visible.then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    // Drag-zone probe: the right control cluster (zoom chip /
                    // reader / site menu) is cut out of the strip's zones.
                    .relative()
                    .child(drag_regions::drag_region_probe(
                        self.drag_regions.clone(),
                        drag_regions::DragProbe::RightCluster,
                    ))
                    .children((zoom != 100).then(|| {
                        div()
                            .id("zoom-indicator")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(24.0))
                            .px(px(6.0))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .text_size(theme.text.section_header)
                            .text_color(ink.muted)
                            .hover(move |s| s.bg(ink.hover_fill).text_color(ink.text))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, _| {
                                    this.bridge.emit(HostEvent::ZoomReset);
                                }),
                            )
                            .child(format!("{zoom}%"))
                    }))
                    .child({
                        let btn = components::icon_button_ink(
                            "reader-toggle",
                            crate::icons::BOOK_OPEN,
                            &theme,
                            true,
                            ink,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.bridge.emit(HostEvent::ReaderToggle);
                            }),
                        );
                        if reader_active {
                            // Held fill from strip ink; the glyph's own
                            // group-hover ink stays correct (P0-1: was
                            // white-based space ink on the page strip).
                            btn.bg(ink.active_fill)
                        } else {
                            btn
                        }
                    })
                    // Chromium-pinned extension actions sit immediately left
                    // of the page-controls menu. The click rect uses the same
                    // top-down window coordinates as menu-invoked actions, so
                    // the host's existing movable Views anchor positions both.
                    .children(pinned_actions.into_iter().map(|action| {
                        let id = action.id.clone();
                        let context_id = action.id.clone();
                        let button_size = 28.0;
                        let mut button = div()
                            .id(ElementId::Name(format!("pinned-ext-{}", action.id).into()))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(button_size))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(move |style| style.bg(ink.hover_fill))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::ExtensionActionClicked {
                                        id: id.clone(),
                                        x: (f32::from(event.position.x) - button_size / 2.0)
                                            .round(),
                                        y: (f32::from(event.position.y) - button_size / 2.0)
                                            .round(),
                                        w: button_size,
                                        h: button_size,
                                    });
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::ExtensionContextRequested {
                                        id: context_id.clone(),
                                    });
                                }),
                            );
                        button = if let Some(png) = &action.icon_png {
                            button.child(
                                img(self.favicon_cache.get_or_insert(png))
                                    .size(px(17.0))
                                    .rounded(theme.radius.xs),
                            )
                        } else {
                            button.child(crate::icons::icon(
                                crate::icons::PUZZLE,
                                px(15.0),
                                ink.text.alpha(0.78),
                            ))
                        };
                        if !action.badge.is_empty() {
                            button = button.child(
                                div()
                                    .absolute()
                                    .right(px(0.0))
                                    .bottom(px(1.0))
                                    .min_w(px(12.0))
                                    .h(px(12.0))
                                    .px(px(2.0))
                                    .rounded_full()
                                    .bg(theme.badge_bg)
                                    .text_size(px(7.0))
                                    .text_color(theme.badge_text)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(action.badge),
                            );
                        }
                        button
                    }))
                    .child({
                        let mut button = components::icon_button_ink(
                            "site-menu",
                            crate::icons::SLIDERS,
                            &theme,
                            true,
                            ink,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.emit(TopBarEvent::ToggleSiteMenu);
                            }),
                        );
                        if self.site_menu_held {
                            button = button.bg(ink.active_fill);
                        }
                        button
                    })
            }));

        // "Link copied" toast: a rounded pill at the window's top-right, just
        // below the strip. Absolute within the bar's wrapper (which spans to
        // the window's right edge); nothing is clipped since neither wrapper
        // hides overflow, and overlays below the strip are established
        // grammar (the site menu draws there too). Menu-row scale (13px
        // label, MENU_ROW_HEIGHT pill) — the toast is a focal confirmation,
        // not chrome furniture.
        //
        // Glass: the pill sits over the transparent content hole but is not a
        // registered native overlay-glass surface. A dedicated AppKit panel
        // for a 1.9s toast costs more than it shows, so its GPUI blur samples
        // only GPUI pixels and otherwise lands on the luma-clamped scrim
        // fallback; menu_glass's tint/grade keeps it legible over any page.
        let toast = copy_toast.map(|(opacity, rise)| {
            div()
                .absolute()
                .top(edge + bar_height + px(10.0 - rise))
                .right(px(12.0))
                .opacity(opacity)
                .child(
                    components::menu_surface(&theme)
                        .rounded(theme.radius.full)
                        .h(px(components::MENU_ROW_HEIGHT))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .text_size(px(components::MENU_ROW_TEXT))
                        .text_color(theme.text_primary)
                        .child(crate::icons::icon(
                            crate::icons::CHECK,
                            px(15.0),
                            theme.accent,
                        ))
                        .child("Link copied"),
                )
        });

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(gutter)
            .child(strip)
            .children(toast)
    }
}

#[cfg(test)]
mod tests {
    use super::project_top_bar;
    use crate::frame::{PageCardSurface, page_card_surface};
    use crate::state::{ExtensionAction, Tab, WindowState};
    use crate::theme::Theme;

    #[test]
    fn draft_projection_exposes_no_committed_page_state() {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        let tab_id = uuid::Uuid::new_v4();
        let key = crate::state::TabKey::new(crate::state::ProfileKey::new("test-profile"), tab_id);
        state.active_tab_id = Some(key.clone());
        state.tabs.push(Tab {
            key,
            title: "Previous page".into(),
            url: "https://tangent.place/private/path".into(),
            favicon_url: None,
            favicon_png: None,
            is_pinned: false,
            is_loading: true,
            is_audible: true,
            is_muted: false,
            split_group: 0,
            is_reader: true,
            space_id: uuid::Uuid::new_v4(),
        });
        state.url_text = "https://tangent.place/private/path".into();
        state.can_go_back = true;
        state.can_go_forward = true;
        state.zoom_percent = 175;
        state.displayed_is_loading = true;
        state.displayed_loading_generation = 41;
        state.displayed_reload_generation = 17;
        state.sidebar_collapsed = true;
        state.extension_actions.push(ExtensionAction {
            id: "previous-page-extension".into(),
            title: "Previous page action".into(),
            icon_png: None,
            badge: "1".into(),
            has_popup: true,
            pinned: true,
        });

        let page = project_top_bar(&state, false);
        assert_eq!(page.url_text, "tangent.place");
        assert!(page.can_go_back && page.can_go_forward);
        assert_eq!(page.zoom, 175);
        assert!(page.active_is_loading);
        assert!(page.reader_active);
        assert_eq!(page.pinned_actions.len(), 1);

        let draft = project_top_bar(&state, true);
        assert!(draft.url_text.is_empty());
        assert!(!draft.can_go_back);
        assert!(!draft.can_go_forward);
        assert_eq!(draft.zoom, 100);
        assert!(!draft.active_is_loading);
        assert_eq!(draft.loading_generation, 0);
        assert_eq!(draft.reload_generation, 0);
        assert!(!draft.reader_active);
        assert!(!draft.sidebar_collapsed);
        assert!(draft.pinned_actions.is_empty());
        assert!(!draft.page_actions_visible);
        assert!(!draft.url_interactive);
        assert!(!draft.reload_enabled);
    }

    #[test]
    fn real_page_surface_forces_host_colour_opaque() {
        let theme = Theme::default_dark();
        let page = gpui::hsla(0.61, 0.84, 0.42, 0.37);
        let actual_page = page_card_surface(&theme, PageCardSurface::Web(Some(page)));
        assert_eq!(actual_page.h, page.h);
        assert_eq!(actual_page.s, page.s);
        assert_eq!(actual_page.l, page.l);
        assert_eq!(actual_page.a, 1.0, "real-page strip is always opaque");
    }

    /// The reload glyph TWIRLS; it does not spin. A full turn shipped briefly
    /// (7d12552) and reads as a second progress indicator competing with the
    /// loading pill.
    #[test]
    fn the_reload_tail_returns_to_exactly_square() {
        // A tail that stops short leaves the glyph permanently crooked.
        assert!(
            super::reload_tail_angle(0.0, super::RELOAD_TAIL_S).abs() < 1e-4,
            "tail from rest must end at 0"
        );
        assert!(
            super::reload_tail_angle(90.0, super::RELOAD_TAIL_S).abs() < 1e-4,
            "tail from a full wind-up must end at 0 too"
        );
    }

    #[test]
    fn a_reload_this_button_did_not_start_twirls_only_a_little() {
        // Cmd+R / menu / page-driven reloads start the tail from rest, so the
        // whole excursion is the overshoot: a nudge, not a rotation.
        let mut peak: f32 = 0.0;
        for step in 0..=100 {
            let angle = super::reload_tail_angle(0.0, super::RELOAD_TAIL_S * step as f32 / 100.0);
            assert!(angle >= -1e-4, "the twirl never runs backwards: {angle}");
            peak = peak.max(angle);
        }
        assert!(
            (18.0..=19.0).contains(&peak),
            "an un-wound twirl should peak at the overshoot alone, got {peak}"
        );
    }

    #[test]
    fn holding_the_button_winds_further_than_a_flick() {
        // The gesture is what animates: a flick barely turns, a deliberate
        // hold winds toward 90.
        let flick = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(40),
        );
        let held = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(400),
        );
        assert!(flick < 25.0, "a flick must stay tiny, got {flick}");
        assert!(held > flick * 2.0, "holding must wind further, got {held}");
        assert!(held <= 90.0, "the wind-up caps at 90, got {held}");
    }

    #[test]
    fn the_stop_glyph_swaps_once_per_load_and_never_back() {
        // The report: one Cmd+R produced three glyph changes -- X, then the
        // arrow when the twirl finally started, then X again when it ended.
        // The old rule was `loading && !twirl_running`, and those two facts
        // change several frames apart, so every interleaving was reachable.
        assert!(
            !super::reload_shows_stop(false, None),
            "an idle page is never the stop button"
        );
        assert!(
            !super::reload_shows_stop(true, Some(0.0)),
            "the arrow holds through the twirl, whatever the twirl is doing"
        );
        assert!(
            !super::reload_shows_stop(true, Some(super::RELOAD_TAIL_S - 0.01)),
            "still the arrow one frame before the twirl is due to end"
        );
        assert!(
            super::reload_shows_stop(true, Some(super::RELOAD_TAIL_S)),
            "a load that outlives the twirl becomes the stop button"
        );
        assert!(
            super::reload_shows_stop(true, None),
            "a load already in flight when the bar first rendered is past it"
        );

        // Monotone across a whole load: once it flips it stays flipped.
        let mut flips = 0;
        let mut previous = super::reload_shows_stop(true, Some(0.0));
        for step in 0..=200 {
            let current = super::reload_shows_stop(true, Some(step as f32 * 0.02));
            if current != previous {
                flips += 1;
                previous = current;
            }
        }
        assert_eq!(flips, 1, "the glyph must change exactly once during a load");
    }

    #[test]
    fn a_keyboard_reload_twirls_as_far_as_a_click() {
        // Cmd+R has no press to wind it. Starting its tail from rest gave it
        // the bare overshoot, which reads as a twitch beside the same command
        // issued with the mouse.
        let flick = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(50),
        );
        assert!(
            (super::UNHELD_WIND_DEG - flick).abs() < 6.0,
            "the un-pressed wind should match a flick of the button: {} vs {flick}",
            super::UNHELD_WIND_DEG
        );
    }
}
