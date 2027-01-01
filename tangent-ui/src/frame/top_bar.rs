//! The top bar's state: frame gutter (loading pill) + page-coloured URL strip.
//! In Peek source the gutter is omitted: the Peek card's top edge IS its nav
//! bar, coloured by the Peek page.
//!
//! [`TopBarState`] owns what only the bar knows: the copy confirmation, the
//! host notice, and whether the site menu holds its button pressed. What it
//! displays (url_text, can_go_back/forward, zoom, the displayed contents'
//! loading flag, empty_state) comes from host-pushed [`WindowState`]. While
//! the root-owned space draft is open, one pure projection replaces those
//! page facts with blank, disabled draft chrome. The Secant bar draws it.

use super::page_identity::{PageIdentity, project_page_identity};
use super::*;
use crate::host_event::HostEvent;

/// Which page's chrome this bar is.
///
/// A Peek gets this same component, so its URL bar and the window's cannot
/// drift apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TopBarSource {
    /// The viewport's ordinary displayed tab.
    Window,
    /// The attached Peek's own page and its own navigation history.
    Peek,
}

/// The top bar: the frame gutter with the floating loading pill, and the URL
/// row that caps the page-coloured content card.
pub(super) struct TopBarState {
    /// Shared per-window state — read for the host-pushed URL/nav/zoom/tab
    /// data the bar displays. Never the root entity handle: the root may
    /// update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
    /// Root-owned ephemeral create-space state. It is read only to project a
    /// blank draft top bar; it never enters WindowState or emits to the host.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Display mirror of the root's `site_menu.is_open()` (the overlay itself
    /// stays root-owned in menus.rs). The parent writes it on every
    /// open/close so the button shows held while the menu is up.
    site_menu_held: bool,
    /// Copy-link feedback: stamped when the URL lands on the clipboard. The
    /// pill itself says "Copied" (the confirmation appears where the click
    /// was, not in a toast across the window); cleared by
    /// [`TopBarState::copy_frame`] once the pill has turned back.
    copied_at: Option<std::time::Instant>,
    /// Host notice: the latest cancelled profile deletion. The window
    /// bar shows each `BrowserState::profile_deletion_refused` generation
    /// once, as a pill below the strip.
    seen_refusal_generation: u64,
    notice: Option<(String, std::time::Instant)>,
    /// Whose page this bar shows. Set once at construction; the root builds
    /// one bar per source.
    source: TopBarSource,
}

pub(super) struct TopBarProjection {
    /// The pill's label and security marker for the page this bar names.
    pub(super) page: PageIdentity,
    /// Whether clicking the marker opens page info. Only the window bar's:
    /// a Peek's bar offers no verbs on the page behind it, and its page info
    /// would need the Peek's identity on the request.
    pub(super) marker_interactive: bool,
    /// The whole URL, for assistive technology; the pill shows the trimmed
    /// `page.label`.
    pub(super) address: String,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
    pub(super) zoom: i32,
    pub(super) active_is_loading: bool,
    pub(super) sidebar_collapsed: bool,
    pub(super) pinned_actions: Vec<crate::state::ExtensionAction>,
    pub(super) page_actions_visible: bool,
    /// Whether there is a page to name and act on. Not on an empty space:
    /// Landing's own field is the one place to type there (the bar saying
    /// "Search or enter address" above it said it twice), and reload and the
    /// site menu would act on nothing.
    pub(super) page_shown: bool,
    pub(super) url_interactive: bool,
    pub(super) reload_enabled: bool,
}

impl TopBarProjection {
    /// A bar with no page: nothing to name and no verbs.
    fn blank() -> Self {
        Self {
            page: PageIdentity::EMPTY,
            marker_interactive: false,
            address: String::new(),
            can_go_back: false,
            can_go_forward: false,
            zoom: 100,
            active_is_loading: false,
            sidebar_collapsed: false,
            pinned_actions: Vec::new(),
            page_actions_visible: false,
            page_shown: false,
            url_interactive: false,
            reload_enabled: false,
        }
    }
}

/// The copy-link glyph, smaller than the nav cluster's 16px: a secondary
/// action attached to the pill, not a peer of back/forward/reload.
const COPY_GLYPH: crate::ui_types::Pixels = px(13.0);

/// The URL pill's content run: its padding, the gap between items, the copy
/// button and the marker chip's horizontal padding around its glyph.
const URL_PILL_PAD_L: f32 = 6.0;
const URL_PILL_PAD_R: f32 = 12.0;
const URL_RUN_GAP: f32 = 6.0;
const COPY_BUTTON: f32 = 18.0;
const MARKER_PAD: f32 = 2.0;

/// The room the URL pill's centred run takes before and after its label:
/// what the Peek's in-motion facsimile reserves so its label lands where the
/// live bar's does. A marker's warning words are not counted.
pub(super) fn url_run_padding(has_url: bool, has_marker: bool) -> (f32, f32) {
    let copy = if has_url {
        COPY_BUTTON + URL_RUN_GAP
    } else {
        0.0
    };
    let marker = if has_marker {
        MARKER_PAD * 2.0 + f32::from(COPY_GLYPH) + URL_RUN_GAP
    } else {
        0.0
    };
    (URL_PILL_PAD_L + copy + marker, URL_PILL_PAD_R)
}

/// A transient's enter and exit: the "Copied" turn and the host notice.
const TRANSIENT_IN_S: f32 = anim::PANEL_ENTER_MS / 1000.0;
pub(super) const TRANSIENT_OUT_S: f32 = anim::PANEL_EXIT_MS / 1000.0;
/// The "Copied" turn holds long enough to read; the notice, a sentence.
pub(super) const COPIED_HOLD_S: f32 = 1.1;
const NOTICE_HOLD_S: f32 = 5.9;

/// What a transient `t` seconds in needs from the host's clock: every frame
/// while it turns in and out, and one wake when its hold ends.
fn transient_demand(t: f32, hold_s: f32) -> SurfaceReport {
    if t < TRANSIENT_IN_S || t >= hold_s {
        SurfaceReport {
            next_vsync: true,
            ..SurfaceReport::default()
        }
    } else {
        SurfaceReport {
            wake_in_ms: (((hold_s - t) * 1000.0).ceil() as u32).max(1),
            ..SurfaceReport::default()
        }
    }
}

/// Produce only the chrome facts that the currently presented viewport may
/// expose. While a draft is open none of the committed page's URL, history,
/// load/reload, zoom, extension, or collapse state crosses this seam.
pub(super) fn project_top_bar(
    state: &WindowState,
    draft_open: bool,
    source: TopBarSource,
) -> TopBarProjection {
    if source == TopBarSource::Peek {
        // A Peek's bar shows the Peek's OWN facts (its zoom included) and
        // offers only the verbs that make sense against its own history.
        // Page actions and the extension row belong to the
        // viewport's displayed tab; a
        // Peek is not that tab, and projecting them here would let a click in
        // the preview act on the page behind it.
        let Some(peek) = state.peek.as_ref() else {
            return TopBarProjection::blank();
        };
        return TopBarProjection {
            page: project_page_identity(&peek.url, peek.security_level),
            address: peek.url.clone(),
            can_go_back: peek.can_go_back,
            can_go_forward: peek.can_go_forward,
            // The zoom of the page this viewport shows is the Peek's only
            // while the host says so (the Peek is attached).
            zoom: if state.zoom_on_peek {
                state.zoom_percent
            } else {
                100
            },
            active_is_loading: peek.is_loading,
            page_shown: true,
            reload_enabled: true,
            ..TopBarProjection::blank()
        };
    }
    if draft_open {
        return TopBarProjection::blank();
    }

    TopBarProjection {
        page: if state.empty_state {
            PageIdentity::EMPTY
        } else {
            project_page_identity(&state.url_text, state.security_level)
        },
        address: if state.empty_state {
            String::new()
        } else {
            state.url_text.clone()
        },
        marker_interactive: true,
        can_go_back: state.can_go_back,
        can_go_forward: state.can_go_forward,
        // The window's page is behind an attached Peek; the zoom the host
        // pushes is then the Peek's, shown on the Peek bar.
        zoom: if state.zoom_on_peek {
            100
        } else {
            state.zoom_percent
        },
        // The frame-gutter loading pill is the VIEWPORT's "something here is
        // loading": the displayed page, or the attached Peek the user is
        // looking at. The strip below stays
        // the window page's own (URL, nav, colour).
        active_is_loading: state.displayed_is_loading
            || state.peek.as_ref().is_some_and(|peek| peek.is_loading),
        sidebar_collapsed: state.sidebar_collapsed,
        pinned_actions: state
            .extension_actions
            .iter()
            .filter(|action| action.pinned)
            .cloned()
            .collect(),
        page_actions_visible: true,
        page_shown: !state.empty_state,
        url_interactive: true,
        reload_enabled: true,
    }
}

/// The verbs the bar's nav cluster can send. Stop is its own verb: the
/// button sends what it shows, and the host never re-decides between
/// reloading and stopping from a loading state the button did not see.
#[derive(Clone, Copy)]
pub(super) enum NavVerb {
    Back,
    Forward,
    Reload,
    Stop,
}

impl TopBarState {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        source: TopBarSource,
    ) -> Self {
        TopBarState {
            source,
            state,
            space_draft,
            site_menu_held: false,
            copied_at: None,
            // A window opened after a cancellation does not replay it.
            seen_refusal_generation: crate::state::BROWSER.with(|browser| {
                browser
                    .borrow()
                    .profile_deletion_refused
                    .as_ref()
                    .map_or(0, |refused| refused.generation)
            }),
            notice: None,
        }
    }

    /// Parent-written mirror of the site menu's open state (dedups, so every
    /// open/close call path may write unconditionally).
    pub(super) fn set_site_menu_held(&mut self, held: bool) {
        if self.site_menu_held != held {
            self.site_menu_held = held;
        }
    }

    /// The copy confirmation ends once the pill has turned back.
    fn advance_copy(&mut self) -> SurfaceReport {
        let Some(at) = self.copied_at else {
            return SurfaceReport::default();
        };
        let elapsed = at.elapsed().as_secs_f32();
        if elapsed >= COPIED_HOLD_S + TRANSIENT_OUT_S {
            self.copied_at = None;
            return SurfaceReport::default();
        }
        transient_demand(elapsed, COPIED_HOLD_S)
    }

    /// Host-notice state machine: takes a new refusal generation, and ends
    /// the notice once it has faded.
    fn advance_notice(&mut self) -> SurfaceReport {
        if self.source == TopBarSource::Window {
            let fresh = crate::state::BROWSER.with(|browser| {
                let browser = browser.borrow();
                browser
                    .profile_deletion_refused
                    .as_ref()
                    .filter(|refused| refused.generation != self.seen_refusal_generation)
                    .map(|refused| {
                        (
                            refused.generation,
                            crate::state::profile_deletion_refused_message(
                                refused,
                                &browser.profiles,
                            ),
                        )
                    })
            });
            if let Some((generation, text)) = fresh {
                self.seen_refusal_generation = generation;
                self.notice = Some((text, std::time::Instant::now()));
            }
        }
        let Some((_, at)) = &self.notice else {
            return SurfaceReport::default();
        };
        let elapsed = at.elapsed().as_secs_f32();
        if elapsed >= NOTICE_HOLD_S + TRANSIENT_OUT_S {
            self.notice = None;
            return SurfaceReport::default();
        }
        transient_demand(elapsed, NOTICE_HOLD_S)
    }

    /// Copy the whole URL and turn the pill to "Copied". The one copy path:
    /// the pill's link button and Copy Current URL (palette, menu, ⇧⌘C) both
    /// land here, so every copy is confirmed in the same place.
    pub(super) fn copy_url(&mut self) {
        // The bar's own address: a Peek's is the Peek's page, never the
        // page receded behind it.
        let url = {
            let state = self.state.borrow();
            match self.source {
                TopBarSource::Window => state.url_text.clone(),
                TopBarSource::Peek => state
                    .peek
                    .as_ref()
                    .map_or_else(String::new, |peek| peek.url.clone()),
            }
        };
        if url.is_empty() {
            return;
        }
        super::pasteboard::write(&url);
        self.copied_at = Some(std::time::Instant::now());
    }

    /// One frame of the copy confirmation and the host notice: what they
    /// still need from the host's clock.
    pub(super) fn advance_transients(&mut self) -> SurfaceReport {
        let copy = if self.space_draft.borrow().is_presented() {
            self.copied_at = None;
            SurfaceReport::default()
        } else {
            self.advance_copy()
        };
        copy.join(self.advance_notice())
    }

    /// Seconds since the address was last copied, for a chrome drawing the
    /// pill's "Copied" from this bar's one copy path.
    pub(super) fn copied_ago(&self) -> Option<f64> {
        self.copied_at.map(|at| at.elapsed().as_secs_f64())
    }

    /// The host notice this bar shows, and seconds since it was posted, for
    /// a chrome drawing it from this bar's one notice state machine.
    pub(super) fn notice_ago(&self) -> Option<(String, f64)> {
        self.notice
            .as_ref()
            .map(|(text, at)| (text.clone(), at.elapsed().as_secs_f64()))
    }
}

/// What a nav verb from `source`'s bar tells the host; `None` for a Peek bar
/// with no attached Peek. The window's verbs act on whatever the viewport
/// displays and need no target; a Peek's carry its complete identity and
/// generation, so a stale one is rejected rather than applied to whatever is
/// displayed now.
pub(super) fn nav_event(
    source: TopBarSource,
    peek: Option<&crate::state::PeekSnapshot>,
    verb: NavVerb,
) -> Option<HostEvent> {
    Some(match (source, peek) {
        (TopBarSource::Window, _) => pane_nav_event(None, verb),
        // A Peek bar with no attached Peek has nothing to command. It can
        // render for a frame during teardown; it must not fall back to the
        // window's verbs.
        (TopBarSource::Peek, None) => return None,
        (TopBarSource::Peek, Some(peek)) => {
            let generation = peek.generation;
            let profile_key = peek.anchor.profile_key().to_string();
            let anchor_tab_id = peek.anchor.uuid().to_string();
            let peek_tab_id = peek.peek_tab_id.to_string();
            match verb {
                NavVerb::Back => HostEvent::PeekNavBack {
                    generation,
                    profile_key,
                    anchor_tab_id,
                    peek_tab_id,
                },
                NavVerb::Forward => HostEvent::PeekNavForward {
                    generation,
                    profile_key,
                    anchor_tab_id,
                    peek_tab_id,
                },
                NavVerb::Reload => HostEvent::PeekNavReload {
                    generation,
                    profile_key,
                    anchor_tab_id,
                    peek_tab_id,
                },
                NavVerb::Stop => HostEvent::PeekNavStop {
                    generation,
                    profile_key,
                    anchor_tab_id,
                    peek_tab_id,
                },
            }
        }
    })
}

/// A window nav verb for `target`, a split pane's tab, or the shown tab when
/// `None`: a pane's bar acts on its own tab without activating the pane first.
pub(super) fn pane_nav_event(target: Option<crate::state::TabTarget>, verb: NavVerb) -> HostEvent {
    match verb {
        NavVerb::Back => HostEvent::NavBack { target },
        NavVerb::Forward => HostEvent::NavForward { target },
        NavVerb::Reload => HostEvent::NavReload { target },
        NavVerb::Stop => HostEvent::NavStop { target },
    }
}

#[cfg(test)]
mod tests {
    use super::{TopBarSource, project_top_bar};
    use crate::frame::{PageCardSurface, page_card_surface};
    use crate::state::WindowState;
    use crate::theme::Theme;

    /// On an empty space the centre is blank (Landing's field below is the
    /// one place to type) and reload and the site menu are gone: no page.
    #[test]
    fn an_empty_space_leaves_the_centre_blank() {
        let mut state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        state.url_text = "https://tangent.place/".into();
        assert!(project_top_bar(&state, false, TopBarSource::Window).page_shown);
        state.empty_state = true;
        assert!(!project_top_bar(&state, false, TopBarSource::Window).page_shown);
    }

    /// The zoom the host pushes is the page the viewport shows: the
    /// attached Peek's while the host says so, and then the Peek bar shows
    /// the indicator and the window bar, whose page is behind the Peek,
    /// shows none. Otherwise the window bar shows it and the Peek bar none.
    #[test]
    fn the_zoom_indicator_is_on_the_bar_of_the_page_that_zoomed() {
        let mut state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        state.peek = Some(crate::state::PeekSnapshot {
            generation: 1,
            anchor: crate::state::TabTarget::parse(
                crate::state::ProfileKey::new("profile"),
                uuid::Uuid::new_v4(),
            )
            .unwrap(),
            peek_tab_id: uuid::Uuid::new_v4(),
            title: String::new(),
            url: "https://peek.test/".into(),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            can_go_back: false,
            can_go_forward: false,
            origin: None,
            is_opening: false,
            strip_color: None,
            origin_snapshot: None,
            security_level: crate::state::SecurityLevel::Neutral,
        });
        state.zoom_percent = 150;

        state.zoom_on_peek = true;
        assert_eq!(project_top_bar(&state, false, TopBarSource::Peek).zoom, 150);
        assert_eq!(
            project_top_bar(&state, false, TopBarSource::Window).zoom,
            100
        );

        state.zoom_on_peek = false;
        assert_eq!(project_top_bar(&state, false, TopBarSource::Peek).zoom, 100);
        assert_eq!(
            project_top_bar(&state, false, TopBarSource::Window).zoom,
            150
        );
    }

    #[test]
    fn real_page_surface_forces_host_colour_opaque() {
        let theme = Theme::default_dark();
        let page = crate::ui_types::hsla(0.61, 0.84, 0.42, 0.37);
        let actual_page = page_card_surface(&theme, PageCardSurface::Web(Some(page)));
        assert_eq!(actual_page.h, page.h);
        assert_eq!(actual_page.s, page.s);
        assert_eq!(actual_page.l, page.l);
        assert_eq!(actual_page.a, 1.0, "real-page strip is always opaque");
    }
}
