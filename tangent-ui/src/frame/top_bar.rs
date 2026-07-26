//! The top bar: frame gutter (loading pill) + URL strip.
//!
//! The bar is its own child entity ([`TopBar`], E4 of the entity split): it
//! owns the loading-pill clock/fade state that used to live on
//! [`BrowserFrame`] and renders the gutter, nav cluster, stealth URL, zoom
//! chip, reader toggle, and site-menu button. Everything it displays
//! (url_text, can_go_back/forward, zoom, the displayed
//! contents' loading flag, the active tab's reader flag, empty_state) is
//! host-pushed [`WindowState`] data read
//! through the shared state Rc. Nav/zoom/reader clicks go straight to the
//! host via the bridge; the palette and the root-owned site-menu overlay are
//! reached through [`TopBarEvent`]s the parent routes. The parent positions
//! the bar (the absolute wrapper in the root render) and mirrors the site
//! menu's open state into [`TopBar::set_site_menu_held`] so the button shows
//! pressed while the overlay is up.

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

pub(super) struct TopBar {
    /// Shared per-window state — read for the host-pushed URL/nav/zoom/tab
    /// data the bar displays. Never the root entity handle: the root may
    /// update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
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
    /// Last host reload-start epoch consumed by the reload twirl.
    seen_reload_generation: u64,
    /// Number of complete 360° turns latched onto the current spin. New reload
    /// starts append turns, so rapid reloads cannot truncate an earlier one.
    reload_cycles: u64,
    /// Notify loop and timestamp behind the reload spin.
    reload_clock: AnimClock,
    /// The window-drag dead-zone probe cell (frame/drag_regions.rs), shared
    /// with the root. This bar's paint probes record the gutter, strip, and
    /// cluster bounds; the strip's dead space between them becomes window
    /// drag handles.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// Shared content-keyed decode cache for host-pushed extension icons.
    favicon_cache: FaviconCache,
}

impl TopBar {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        favicon_cache: FaviconCache,
    ) -> Self {
        TopBar {
            state,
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
            seen_reload_generation: 0,
            reload_cycles: 0,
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
        if let Some(out) = self.pill_fade_out {
            if out.elapsed().as_millis() > 260 {
                self.pill_clock.clear_stamp();
                self.pill_fade_out = None;
            }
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
        if let Some(at) = self.copied_at {
            if at.elapsed().as_secs_f32() >= TOTAL_S {
                self.copied_at = None;
            }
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

    /// Reload-spin state machine driven solely by host reload-start epochs.
    /// Every epoch adds one 560ms / 360° cycle; completion is time-latched,
    /// so an immediate load-stop cannot truncate the turn.
    fn reload_frame(&mut self, new_cycles: u64, cx: &mut Context<Self>) -> Option<f32> {
        const CYCLE_S: f32 = 0.56;
        if new_cycles > 0 {
            let expired = self
                .reload_clock
                .started()
                .map(|at| at.elapsed().as_secs_f32() >= self.reload_cycles as f32 * CYCLE_S)
                .unwrap_or(true);
            if expired {
                self.reload_clock.stamp();
                self.reload_cycles = new_cycles;
            } else {
                self.reload_cycles = self.reload_cycles.saturating_add(new_cycles);
            }
        }
        let Some(started) = self.reload_clock.started() else {
            self.reload_clock.stop();
            return None;
        };
        let elapsed = started.elapsed().as_secs_f32();
        if elapsed >= self.reload_cycles as f32 * CYCLE_S {
            self.reload_cycles = 0;
            self.reload_clock.stop();
            return None;
        }
        self.reload_clock
            .ensure_running(cx, |view| view.reload_cycles > 0);
        Some((elapsed % CYCLE_S) / CYCLE_S * 360.0)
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
        let (
            url_text,
            can_go_back,
            can_go_forward,
            zoom,
            active_is_loading,
            loading_generation,
            reload_generation,
            reader_active,
            empty_state,
            sidebar_collapsed,
            pinned_actions,
        ) = {
            let s = self.state.borrow();
            let active_tab = s
                .active_tab_id
                .and_then(|id| s.tabs.iter().find(|tab| tab.id == id));
            (
                format_url(&s.url_text),
                s.can_go_back,
                s.can_go_forward,
                s.zoom_percent,
                s.displayed_is_loading,
                s.displayed_loading_generation,
                s.displayed_reload_generation,
                active_tab.map(|tab| tab.is_reader).unwrap_or(false),
                s.empty_state,
                // The collapse FLAG, not a zero width: collapsed now reserves
                // the 8px frame edge (symmetric island insets), so width no
                // longer identifies the state.
                s.sidebar_collapsed,
                s.extension_actions
                    .iter()
                    .filter(|action| action.pinned)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        };
        // No tab, no address: the empty state's URL bar shows the quiet
        // placeholder, never the last tab's leftover text.
        let url_text = if empty_state { String::new() } else { url_text };

        // Drag-zone probe hygiene: the copy-link button only exists when
        // there is a URL; clear its probe on the frames that don't build it
        // (a paint probe can never clear itself), so the dead-zone walk
        // doesn't cut around a button that is no longer there.
        if url_text.is_empty() {
            self.drag_regions.borrow_mut().copy_button = None;
        }

        // Loading pill: while the ACTIVE tab loads, a thin pill floats in the
        // top frame gutter — fades in, oscillates its length, fades out.
        let new_load_cycles = loading_generation.wrapping_sub(self.seen_loading_generation);
        self.seen_loading_generation = loading_generation;
        let new_reload_cycles = reload_generation.wrapping_sub(self.seen_reload_generation);
        self.seen_reload_generation = reload_generation;
        let pill = self.pill_frame(active_is_loading, new_load_cycles > 0, cx);
        // Copy-link feedback (glyph morph + toast) and the reload spin angle.
        let (copy_glyph, copy_toast) = self.copy_frame(cx);
        let reload_angle = self.reload_frame(new_reload_cycles, cx);

        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        // Both top bands are slices of ONE window-space frame material. Ink is
        // resolved against the material at the URL row's midpoint (including
        // its glass alpha), so the backdrop cannot silently flip its pole.
        let window_height = f32::from(viewport_height).max(1.0);
        let strip_mid = f32::from(edge + bar_height * 0.5) / window_height;
        let ink = theme.strip_ink(theme.frame_color_at(strip_mid));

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

        // The URL row is frame chrome, not a page-colored island cap. It paints
        // the adjacent window-space slice with no border or rounded cutout, so
        // gutter, row, sidebar, and right continuity band meet as one material.
        let strip = div()
            .h(bar_height)
            .bg(theme.frame_fill_band(edge, edge + bar_height, viewport_height))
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
                let spin_active = reload_angle.is_some();
                let group = "icon-btn";
                let mut glyph = crate::icons::icon(
                    if active_is_loading && !spin_active {
                        crate::icons::X
                    } else {
                        crate::icons::ROTATE_CW
                    },
                    px(16.0),
                    ink.text.alpha(0.78),
                )
                .group_hover(group, move |style| style.text_color(ink.text));
                if let Some(reload_angle) = reload_angle.filter(|angle| *angle != 0.0) {
                    glyph = glyph.with_transformation(Transformation::rotate(percentage(
                        reload_angle / 360.0,
                    )));
                }
                let reload = div()
                    .id("nav-reload")
                    .group(group)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .hover(move |style| style.bg(ink.hover_fill))
                    .child(glyph)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| {
                            this.bridge.emit(HostEvent::NavReload);
                        }),
                    );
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
            // Stealth URL: quiet centered text, brightens on hover, click
            // opens the palette (via the parent) in Navigate mode. A copy-link
            // button sits beside it whenever there IS a URL (never in the
            // empty state).
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(theme.space.xs)
                    .child(
                        div()
                            .id("url-bar")
                            .min_w(px(220.0))
                            .max_w(px(520.0))
                            .h(px(26.0))
                            .px(px(12.0))
                            .flex()
                            .items_center()
                            .justify_center()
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
                            .cursor_pointer()
                            .text_size(theme.text.url_text)
                            .text_color(ink.muted)
                            .hover(move |s| s.bg(ink.hover_fill).text_color(ink.text))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(TopBarEvent::OpenPalette);
                                }),
                            )
                            .child(if url_text.is_empty() {
                                "Search or enter address".to_string()
                            } else {
                                url_text.clone()
                            }),
                    )
                    // Copy link: writes the FULL url (WindowState.url_text —
                    // same source the palette's "Copy Current URL" uses; the
                    // pill shows the format_url-trimmed host) to the
                    // clipboard, then morphs link→check and raises the toast.
                    .children((!url_text.is_empty()).then(|| {
                        let group = "icon-btn";
                        let button = div()
                            .id("copy-link")
                            .group(group)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(theme.radius.sm)
                            // Drag-zone probe; the render-side clear above
                            // handles the empty-URL frames where this button
                            // is not built.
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
                                    let url = this.state.borrow().url_text.clone();
                                    if url.is_empty() {
                                        return;
                                    }
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                                    this.copied_at = Some(std::time::Instant::now());
                                    cx.notify();
                                }),
                            );
                        match copy_glyph {
                            // At rest: a plain link glyph with the standard
                            // group-hover brighten.
                            None => button.child(
                                crate::icons::icon(
                                    crate::icons::LINK,
                                    px(16.0),
                                    ink.text.alpha(0.78),
                                )
                                .group_hover(group, move |style| style.text_color(ink.text)),
                            ),
                            // Mid-feedback: link and check stacked, opacity
                            // crossfaded (colors pinned for the morph; hover
                            // recolor resumes when it settles).
                            Some(f) => button.child(
                                div()
                                    .relative()
                                    .size(px(16.0))
                                    .child(div().absolute().inset_0().child(crate::icons::icon(
                                        crate::icons::LINK,
                                        px(16.0),
                                        ink.text.alpha(0.78 * (1.0 - f)),
                                    )))
                                    .child(div().absolute().inset_0().child(crate::icons::icon(
                                        crate::icons::CHECK,
                                        px(16.0),
                                        ink.text.alpha(0.90 * f),
                                    ))),
                            ),
                        }
                    })),
            )
            // Site controls (placeholders until the host grows handlers;
            // unknown events just log as unhandled).
            .child(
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
                    }),
            );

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
