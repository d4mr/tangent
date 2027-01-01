//! The per-window browser chrome and the window registry.
//!
//! Rendering reads the global [`BrowserState`] plus this window's
//! [`WindowState`]; any FFI mutation calls [`notify_window`]/[`notify_all_windows`]
//! so Secant redraws on the next host frame tick.
//!
//! Compositing model: a window has TWO
//! Secant surfaces around Chromium's one views compositor. The OVERLAY
//! ([`secant_overlay`]) is the frontmost layer and the only input target; it
//! paints what sits in front of pages: sidebar, top bar, Peek card, palette,
//! menus, pickers, drag ghost. The UNDERLAY ([`secant_underlay`]) sits behind
//! every page and paints the full-window frame fill and the island's plate +
//! shadow. Effects BETWEEN two pages (the Peek scrim, the original page's
//! recede) and the Peek page's own motion (its native layer ABOVE this overlay:
//! the scale-to-fill growth/melt and the link snapshot's fade) are native layer
//! effects the host applies from the per-tick
//! [`WindowState::report_peek_presentation`] report; [`BrowserFrame`] stays the
//! animation authority (it owns the clocks), the host applies and never
//! interprets. A page is not a hole in the chrome, it is a layer between two
//! chrome surfaces.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::{Rc, Weak};

use crate::host_event::HostEvent;
use crate::state::{
    BROWSER, EventCallback, HistoryView, PageLayoutCallback, PaletteMode, PeekSnapshot, PickerDrag,
    WindowState,
};
use crate::theme::{Appearance, SpaceTheme, Theme};
use crate::ui_types::{Bounds, Pixels, Size, px};

mod dispatch;
mod keyboard;
mod lifecycle;
mod peek_geometry;

pub(crate) use dispatch::*;
use keyboard::{KeyOwner, KeySurfaces, KeyboardClaim};
pub use lifecycle::*;
pub(crate) use peek_geometry::*;

#[cfg(test)]
mod a11y_tests;
pub(crate) mod agent_overlay;
mod agent_pairing;
pub(crate) mod anim;
#[cfg(test)]
mod anim_tests;
#[cfg(test)]
mod behaviour_gate;
mod brand;
pub(crate) mod capture;
#[cfg(test)]
mod clock_report_tests;
#[cfg(test)]
mod content_frame_tests;
mod devtools_divider;
mod drag;
mod drag_regions;
pub(crate) mod extension_popup;
pub(crate) mod frame_stats;
mod history;
mod host_window;
mod landing;
mod library;
mod library_overview;
mod menus;
pub(crate) mod overlay_glass;
mod page_identity;
mod palette;
mod pasteboard;
pub(crate) mod secant_about;
#[cfg(test)]
mod secant_account;
mod secant_catalog;
pub(crate) mod secant_command_bar;
pub(crate) mod secant_dev;
pub(crate) mod secant_devtools_divider;
pub(crate) mod secant_extension_popup;
pub(crate) mod secant_extension_side_panel;
pub(crate) mod secant_extensions;
mod secant_favicons;
mod secant_held;
pub(crate) mod secant_history;
mod secant_host;

pub(crate) fn prewarm_secant() {
    secant_host::prewarm();
}
pub(crate) mod secant_back_history;
pub(crate) mod secant_icon_picker;
pub(crate) mod secant_landing;
pub(crate) mod secant_library;
mod secant_library_overview;
pub(crate) mod secant_media_chip;
pub(crate) mod secant_onboarding;
pub(crate) mod secant_overlay;
pub(crate) mod secant_page_drop;
pub(crate) mod secant_peek;
pub(crate) mod secant_profile_sheet;
pub(crate) mod secant_rebind_notice;
pub(crate) mod secant_remote_active;
pub(crate) mod secant_rename;
pub(crate) mod secant_saved_data;
pub(crate) mod secant_settings;
pub(crate) mod secant_sidebar;
pub(crate) mod secant_sidebar_edge;
pub(crate) mod secant_site_menu;
pub(crate) mod secant_space_draft;
pub(crate) mod secant_surfaces;
pub(crate) mod secant_text_input;
pub(crate) mod secant_theme_picker;
pub(crate) mod secant_top_bar;
mod secant_translation;
mod secant_underlay;
mod sections;
mod sidebar;
pub(crate) mod sidebar_model;
mod space_ftux;
mod spaces;
#[cfg(test)]
mod spring_tests;
mod surfaces;
mod swipe;
#[cfg(test)]
mod test_frame;
mod theme_picker;
mod top_bar;
pub(crate) mod translation;
mod underlay;

pub(crate) use anim::{
    AnimClock, SPRING_OUT_MS, eased_out_cubic, eased_out_quad, eased_spring_out, motion_progress,
};
pub(crate) use space_ftux::ProfileCreationTarget;
pub(crate) use underlay::UnderlayFacts;

use host_window::HostWindow;
use sidebar::SidebarState;

impl BrowserFrame {
    /// The root and every child controller, sharing the window's state, the
    /// theme cell and a bridge clone, never the root itself (root->child
    /// calls only).
    pub(crate) fn new(
        state: Rc<RefCell<WindowState>>,
        theme_shared: Rc<RefCell<Theme>>,
        initial_theme: Theme,
    ) -> Self {
        let bridge = HostBridge {
            state: state.clone(),
        };
        let overlay_glass = Rc::new(RefCell::new(overlay_glass::OverlayGlassUi::default()));
        // The ephemeral create-space command. It never enters
        // WindowState/BROWSER.
        let space_draft = Rc::new(RefCell::new(space_ftux::SpaceDraftController::default()));
        let profile_creation = Rc::new(RefCell::new(space_ftux::ProfileSheetState::default()));
        let theme_picker =
            theme_picker::ThemePickerState::new(state.clone(), bridge.clone(), space_draft.clone());
        let history_panel = history::HistoryPanelState::new(state.clone(), bridge.clone());
        let palette = palette::PaletteState::new(state.clone(), bridge.clone());
        // Landing is a real page, so its new-tab field is separate from the
        // modal palette. It shares only the host event contract.
        let landing_input = landing::LandingState::new(state.clone(), bridge.clone());
        // The window-drag zones (frame/drag_regions.rs): the Secant root
        // measures them, this root writes the gate.
        let drag_regions: Rc<RefCell<drag_regions::DragRegionUi>> =
            Rc::new(RefCell::new(drag_regions::DragRegionUi::default()));
        let top_bar = top_bar::TopBarState::new(
            state.clone(),
            space_draft.clone(),
            top_bar::TopBarSource::Window,
        );
        // The Peek's chrome is the same component pointed at the Peek's own
        // facts, never a lookalike.
        let peek_bar = top_bar::TopBarState::new(
            state.clone(),
            space_draft.clone(),
            top_bar::TopBarSource::Peek,
        );
        let swipe_ui: swipe::SwipeUi = Rc::new(RefCell::new(None));
        let sidebar = SidebarState::new(state.clone(), bridge.clone(), swipe_ui.clone());
        // Library · Spaces: the full-window overview. It shares the
        // owned-surface claim cell to claim the page it covers.
        let surfaces_ui = Rc::new(RefCell::new(surfaces::SurfacesUi::default()));
        let spaces_overview = library_overview::SpacesOverviewState::new(state.clone());
        BrowserFrame {
            state,
            drag_regions,
            overlay_glass,
            surfaces_ui,
            spaces_overview,
            bridge,
            window_active: false,
            theme: initial_theme,
            theme_shared,
            last_theme_backdrop: None,
            theme_picker,
            history_panel,
            page_search: 0,
            palette,
            landing_input,
            top_bar,
            peek_bar,
            sidebar,
            space_draft,
            profile_creation,
            rebind_notice: None,
            slide_clock: AnimClock::new(),
            sidebar_clock: AnimClock::new(),
            sidebar_width_ease: None,
            theme_travel: None,
            keyboard_claim: KeyboardClaim::default(),
            folder_search_focused: false,
            swipe_ui,
            swipe_clock: AnimClock::new(),
            swipe_scroll_last: None,
            swipe_armed: None,
            swipe_axis: swipe::SwipeAxis::default(),
            landing_clock: AnimClock::new(),
            peek_clock: AnimClock::new(),
            peek_recede_from: 0.0,
            peek_recede_to: 0.0,
            peek_recede_ms: BrowserFrame::PEEK_RECEDE_MS,
            peek_recede_closing: false,
            peek_close: None,
            peek_open_clock: AnimClock::new(),
            peek_open_generation: 0,
            peek_anchor: None,
            peek_origin: None,
            peek_first_frame_logged: 0,
            last_presentation: None,
            peek_frame: None,
            prev_empty_state: false,
            site_menu: menus::SiteMenu::new(),
            icon_picker: spaces::IconPickerState::default(),
            extension_pending_id: None,
            extension_popup: None,
            extension_popup_right: None,
            extension_popup_placed: Default::default(),
            onboarding: None,
            checking_mail: false,
            onboarding_audio: crate::onboarding::audio::OnboardingAudioEngine::new(),
        }
    }

    /// The one gateway for what the overview asks, from either chrome.
    fn run_overview_event(&mut self, event: &library_overview::OverviewEvent) {
        use library_overview::{OverviewEvent, OverviewItem};
        match event {
            OverviewEvent::Go { space, item } => {
                // The switch is the ordinary one (its slide and theme flow
                // untouched); the coordinator serializes the selection after
                // it, so the row opens in the space it belongs to.
                if self.state.borrow().active_space_id != Some(*space) {
                    self.request_space_switch(*space);
                }
                match item {
                    Some(OverviewItem::Tab(target)) => self.emit(HostEvent::TabSelected {
                        target: target.clone(),
                    }),
                    Some(OverviewItem::Saved(target)) => self.emit(HostEvent::SavedTabActivated {
                        target: target.clone(),
                    }),
                    None => {}
                }
                self.sidebar.close_downloads_panel();
            }
            OverviewEvent::MoveTab {
                source,
                row,
                space,
                profile,
                before,
                favorite,
            } => {
                use crate::host_event::TabMenuTarget;
                let before = before.clone();
                self.emit(match row {
                    TabMenuTarget::Saved { target } if *favorite => HostEvent::FavoriteReordered {
                        target: target.clone(),
                        before_saved_id: before,
                    },
                    TabMenuTarget::Saved { target } if source == space => {
                        HostEvent::SavedTabMovedToFolder {
                            target: target.clone(),
                            folder_id: String::new(),
                            before_saved_id: before,
                        }
                    }
                    TabMenuTarget::Live { target } if source == space => HostEvent::TabReordered {
                        target: target.clone(),
                        before_tab_id: before,
                    },
                    _ => HostEvent::TabMovedToSpace {
                        source_space_id: source.to_string(),
                        row: row.clone(),
                        destination_profile: profile.clone(),
                        space_id: space.to_string(),
                        before,
                    },
                });
            }
            OverviewEvent::NewSpace => self.open_space_draft(),
        }
    }
}

/// The chrome→host event pipe, cloneable so child entities can emit without
/// holding a `BrowserFrame` reference. Wraps the window state solely to reach
/// the host callback; delivery is deferred to dispatch exit exactly like
/// [`BrowserFrame::emit`] always was.
#[derive(Clone)]
pub(crate) struct HostBridge {
    state: Rc<RefCell<WindowState>>,
}

impl HostBridge {
    /// The bridge of the window that owns `state`, for an answer that
    /// arrives outside every view (a native alert's completion).
    pub(crate) fn for_window(state: Rc<RefCell<WindowState>>) -> Self {
        Self { state }
    }

    /// Typed event in, JSON on the wire, delivery deferred to dispatch exit.
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        if let Some(json) = event.to_json() {
            self.send_event(&json);
        }
    }

    fn send_event(&self, event_json: &str) {
        // Never invoke the host synchronously from inside a dispatch:
        // the host may react by re-entering FFI setters (tab_selected ->
        // ActivateTabAt -> observer -> set_active_tab) or by pumping a NESTED
        // run loop (native menus) while the frame is still borrowed. Deferring
        // to the outermost DispatchGuard drop (FIFO, so event order is
        // preserved) makes host re-entry structurally impossible mid-borrow;
        // outside a dispatch the event still fires immediately.
        let Ok(c_str) = std::ffi::CString::new(event_json) else {
            // Length only: payloads can carry what a user typed (HTTP auth).
            log::warn!(
                "send_event: payload contains NUL, dropped ({} bytes)",
                event_json.len()
            );
            return;
        };
        call_host(HostCall::Event {
            state: Rc::downgrade(&self.state),
            json: c_str,
        });
    }
}

/// One window's browser chrome: the plain state behind the Secant overlay.
pub struct BrowserFrame {
    state: Rc<RefCell<WindowState>>,
    /// The tab-drag machine (drag.rs), shared with the sidebar's drop zones.
    /// The window-drag zones (frame/drag_regions.rs): the Secant root
    /// measures them, this root writes the gate each frame, and the host
    /// NSView claims the rects and starts the native drag.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// The frontmost floating surface's native backdrop.
    overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
    /// Owned-surface presentation (frame/surfaces.rs): activation-guard
    /// clocks, expanded quiet cards, and the card rects claimed from the host.
    surfaces_ui: Rc<RefCell<surfaces::SurfacesUi>>,
    /// Cloneable chrome→host event pipe; [`BrowserFrame::emit`] delegates
    /// here.
    bridge: HostBridge,
    /// The host's key-window fact as of the last input. Prompts answer only
    /// in an active window, so it starts false.
    window_active: bool,
    /// Resolved design tokens for this window's chrome.
    theme: Theme,
    /// The same resolved tokens behind a shared cell, written once per frame
    /// right after `self.theme` is resolved.
    theme_shared: Rc<RefCell<Theme>>,
    /// Last quantized `(translucency, backdrop_lightness)` pushed to the macOS
    /// behind-window blur layer so continuous space swipes / slides update the
    /// backdrop clamp only when values actually move.
    last_theme_backdrop: Option<(u16, u16)>,
    /// The space theme picker.
    theme_picker: theme_picker::ThemePickerState,
    /// The History pages of this window's tabs. Their entries are
    /// `WindowState`'s.
    history_panel: history::HistoryPanelState,
    /// Counts the times the shown page's search was asked for.
    page_search: u64,
    /// Library · Spaces, the full-window overview: it follows
    /// `WindowState::library` itself, and the frame routes the Library's keys
    /// to it while Spaces shows.
    spaces_overview: library_overview::SpacesOverviewState,
    /// The command palette: its mode, query, selection and presence.
    palette: palette::PaletteState,
    /// Landing's inline new-tab field. It is page content, not a palette
    /// mode, so focusing it never participates in `zones_enabled`.
    landing_input: landing::LandingState,
    /// The top bar's transient state (copy confirmation, host notice).
    top_bar: top_bar::TopBarState,
    /// The same bar state, projecting the attached Peek's own page.
    peek_bar: top_bar::TopBarState,
    /// The sidebar's state: sections, library, rename, sheet motion.
    sidebar: SidebarState,
    /// Ephemeral command-construction state; never a host projection.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Per-window profile creation sheet state. Chromium creation authority
    /// remains host-side; this holds only the submitted command generation.
    profile_creation: Rc<RefCell<space_ftux::ProfileSheetState>>,
    /// Dismissible, non-modal receipt for a committed profile rebind whose
    /// affected viewports degraded to Landing.
    rebind_notice: Option<String>,
    /// Tracks the space-switch slide; its own clock is in
    /// `WindowState::space_slide`.
    slide_clock: AnimClock,
    /// The sidebar width ease used by both Cmd+S and the chrome button.
    sidebar_clock: AnimClock,
    /// That ease's endpoints, while it runs.
    sidebar_width_ease: Option<(f32, f32)>,
    /// Space-switch color travel: the theme displayed *before* the
    /// current slide began, keyed by the slide's start Instant so the from-
    /// theme is captured exactly once when a new slide arms.
    theme_travel: Option<(std::time::Instant, Theme)>,
    /// The keyboard claim last sent to the host.
    keyboard_claim: KeyboardClaim,
    folder_search_focused: bool,
    /// The continuous space-swipe gesture (frame/swipe.rs): this root owns
    /// the state machine and the sidebar shows the neighbor column from a
    /// clone of this cell. `None` = idle.
    swipe_ui: swipe::SwipeUi,
    /// Drives the swipe's release spring and the mouse-wheel silence release
    /// ([`BrowserFrame::swipe_tick`]).
    swipe_clock: AnimClock,
    /// Last scroll-wheel event seen, ignored ones included: wheels emit no
    /// Started/Ended, so a gesture begins on the first strong-horizontal
    /// move after >350ms of scroll silence (frame/swipe.rs).
    swipe_scroll_last: Option<std::time::Instant>,
    // Fingers-down arm: TouchPhase::Started only ARMS a swipe; the first
    // strong-horizontal Moved begins it. MayBegin (folded into the Began kind)
    // fires on every finger REST, and a gesture born there with no movement
    // would thrash the drag-zone gate.
    swipe_armed: Option<std::time::Instant>,
    swipe_axis: swipe::SwipeAxis,
    /// Empty-state "Landing" arrival: stamped on the
    /// empty_state false→true edge. Stopped when it completes so a bounce
    /// back replays it.
    landing_clock: AnimClock,
    /// The Peek recede transition. `peek_recede_from` is where the recede was
    /// when this transition was stamped and `peek_recede_to` is where it is
    /// heading (1.0 while a Peek is attached, 0.0 once it is gone); the clock
    /// supplies the progress between them. Storing the START rather than
    /// assuming 0.0 is what lets a Peek dismissed mid-open reverse from
    /// wherever it actually got to instead of snapping out to full recede
    /// first.
    peek_clock: AnimClock,
    peek_recede_from: f32,
    peek_recede_to: f32,
    /// The duration and curve of the CURRENT recede transition: the open's
    /// 190ms cubic ease-out, or, while a close melt runs, the melt's own
    /// duration on its quadratic ease-out, so the island comes back in sync
    /// with the card (one clock shape).
    peek_recede_ms: f32,
    peek_recede_closing: bool,
    /// A Peek close in flight: the card
    /// melts back into its link over [`Self::PEEK_CLOSE_MS`] WITH its page
    /// (the host keeps the page attached because the dismiss event is held
    /// here until the melt ends), then the stored event is emitted once and
    /// the host retires the record. Cleared when the snapshot goes away or
    /// changes generation; a Peek parked before the melt ended is dismissed
    /// then and there, since the close was asked for.
    peek_close: Option<PeekClose>,
    /// The Peek's growth out of the link that opened it. Keyed by generation
    /// so a second Peek replaces the first's animation instead of inheriting
    /// its finished clock and appearing fully grown. The growth runs at most
    /// once per generation, and only in the window that saw it open
    /// ([`WindowState::peek_opened`]): a park stops (and un-stamps) the clock,
    /// and an unstamped clock reads progress 1.0, so a placed Peek is settled
    /// by rule.
    peek_open_clock: AnimClock,
    peek_open_generation: u64,
    /// The favourite whose Peek the last frame showed.
    peek_anchor: Option<crate::state::TabKey>,
    /// The current Peek's link background, keyed by the PNG bytes it was
    /// sampled from, so the growth does not re-decode a PNG every tick.
    peek_origin: Option<PeekOrigin>,
    /// Generation whose first card frame has been logged (one `info` line per
    /// open: whether the link snapshot was there for it).
    peek_first_frame_logged: u64,
    /// The last Peek presentation DELIVERED to the host
    /// ([`WindowState::report_peek_presentation`]) — the
    /// change detector for the per-tick report. `None` until the first
    /// delivery, and only ever written on delivery, so a callback installed
    /// late still receives the current facts on the next frame.
    last_presentation: Option<crate::state::PeekPresentationReport>,
    /// This frame's Peek motion, for the chrome that paints the card.
    peek_frame: Option<PeekMotion>,
    /// Tracks the previous frame's empty_state to detect the arrival edge.
    prev_empty_state: bool,
    /// The site menu behind the top bar's sliders button (menus.rs).
    site_menu: menus::SiteMenu,
    /// The icon picker's motion, shown target and result cache.
    icon_picker: spaces::IconPickerState,
    /// Extension whose popup is still loading. Keeping the source menu
    /// visible during this phase preserves a stable visual anchor.
    extension_pending_id: Option<String>,
    /// The open extension popup's page size (host fact; extension_popup.rs),
    /// the right edge of the top-bar button it was opened from (None: the
    /// site menu's slot), and the page rect last reported to the host.
    extension_popup: Option<Size<Pixels>>,
    extension_popup_right: Option<Pixels>,
    extension_popup_placed: extension_popup::PopupPlaced,
    /// First-run onboarding controller (active only while onboarding runs on this window).
    onboarding: Option<crate::onboarding::OnboardingController>,
    /// The native account sheet yielded this window to the browser.
    checking_mail: bool,
    /// Native macOS AVAudioPlayer stem engine driven purely by `onboarding.audio_cue()`.
    onboarding_audio: crate::onboarding::audio::OnboardingAudioEngine,
}

impl BrowserFrame {
    /// The one way chrome talks to the host: typed event in, JSON on the
    /// wire, delivery deferred to dispatch exit. Delegates to [`HostBridge`].
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        self.bridge.emit(event);
    }

    /// One input's requests from the Secant chrome, as one dispatch. What the
    /// palette asks of the root runs once they all have.
    pub(crate) fn run_root_requests(&mut self, requests: Vec<secant_sidebar::RootRequest>) {
        for request in requests {
            self.run_root_request(request);
        }
        self.run_palette_events();
    }

    /// One thing the Secant chrome asked of this root.
    fn run_root_request(&mut self, request: secant_sidebar::RootRequest) {
        match request {
            secant_sidebar::RootRequest::Command(command) => self.run_command(command),
            secant_sidebar::RootRequest::SwitchSpace(space) => self.request_space_switch(space),
            secant_sidebar::RootRequest::OpenPalette => self.open_palette(PaletteMode::Navigate),
            secant_sidebar::RootRequest::OpenBackHistory {
                target,
                anchor,
                forward,
                dark,
            } => {
                self.open_back_history(target, anchor, forward, dark);
            }
            secant_sidebar::RootRequest::FinishBackHistory { request, entry_id } => {
                self.finish_back_history(request, entry_id);
            }
            secant_sidebar::RootRequest::ToggleSiteMenu => {
                self.state.borrow_mut().site_menu_from_lock = false;
                self.toggle_site_menu_held();
            }
            secant_sidebar::RootRequest::ToggleSiteMenuFromLock => {
                self.state.borrow_mut().site_menu_from_lock = true;
                self.toggle_site_menu_held();
            }
            secant_sidebar::RootRequest::PaletteInput(value) => {
                self.palette.input_from_chrome(value)
            }
            secant_sidebar::RootRequest::PaletteArm(arm) => self.palette.arm_from_chrome(arm),
            secant_sidebar::RootRequest::PaletteSubmit => self.palette.submit_from_chrome(),
            secant_sidebar::RootRequest::PaletteActivate(arm) => {
                self.palette.activate_from_chrome(arm)
            }
            secant_sidebar::RootRequest::ClosePalette => self.close_palette(),
            secant_sidebar::RootRequest::RunExtensionAction { id, right } => {
                self.run_extension_action(id, Some(crate::ui_types::px(right)))
            }
            secant_sidebar::RootRequest::AnswerSurface {
                id,
                action,
                choices,
            } => self.answer_surface(id, action, choices),
            secant_sidebar::RootRequest::ExpandSurface(id) => {
                self.surfaces_ui.borrow_mut().expand_from_chrome(id);
            }
            secant_sidebar::RootRequest::ToggleSurfaceOption { id, key, multiple } => {
                self.surfaces_ui
                    .borrow_mut()
                    .toggle_from_chrome(id, key, multiple);
            }
            secant_sidebar::RootRequest::SignIn { id, credentials } => {
                self.sign_in_from_chrome(id, credentials);
            }
            secant_sidebar::RootRequest::Find { id, action, query } => {
                self.find_from_chrome(id, action, query);
            }
            secant_sidebar::RootRequest::AnswerFeedback {
                alert,
                answer,
                answers,
            } => {
                self.settle_feedback(alert, answer, answers);
            }
            secant_sidebar::RootRequest::AnswerCrash(answer) => self.answer_crash(answer),
            secant_sidebar::RootRequest::SiteMenu(press) => self.site_menu_from_chrome(press),
            secant_sidebar::RootRequest::Translation(action) => self.translation_action(action),
            secant_sidebar::RootRequest::FolderSearchFocused(focused) => {
                self.folder_search_focused = focused
            }
            secant_sidebar::RootRequest::CardFieldFocused(focused) => {
                self.card_field_focused_in_chrome(focused);
            }
            secant_sidebar::RootRequest::LandingFocused(focused) => {
                self.landing_focused_in_chrome(focused)
            }
            secant_sidebar::RootRequest::ClosePeek { peek, promote } => {
                self.begin_peek_close(&peek, promote)
            }
            secant_sidebar::RootRequest::SplitPeek { peek } => {
                self.emit(Self::peek_split_event(&peek))
            }
            secant_sidebar::RootRequest::PeekKey { key, platform } => {
                if let KeyOwner::ClosePeek { promote } =
                    KeySurfaces::read(self).owner(key, platform)
                {
                    let peek = self.state.borrow().peek.clone();
                    if let Some(peek) = peek {
                        self.begin_peek_close(&peek, promote);
                    }
                }
            }
            secant_sidebar::RootRequest::CopyPeekUrl => self.peek_bar.copy_url(),
            secant_sidebar::RootRequest::SwipeScroll {
                dx,
                dy,
                phase,
                momentum,
            } => self.apply_swipe_scroll(dx, dy, phase, momentum),
            secant_sidebar::RootRequest::LandingSubmit(input) => {
                self.landing_submit_from_chrome(input)
            }
            secant_sidebar::RootRequest::LandingInput(input) => {
                self.landing_input_from_chrome(input)
            }
            secant_sidebar::RootRequest::LandingArm(arm) => self.landing_arm_from_chrome(arm),
            secant_sidebar::RootRequest::LandingActivate(arm) => {
                self.landing_activate_from_chrome(arm)
            }
            secant_sidebar::RootRequest::Draft(press) => self.space_draft_from_chrome(press),
            secant_sidebar::RootRequest::OpenLibrary(section) => self.open_library(section),
            secant_sidebar::RootRequest::Library(press) => self.sidebar.library_from_chrome(press),
            secant_sidebar::RootRequest::History(press) => {
                self.history_panel.history_from_chrome(press)
            }
            secant_sidebar::RootRequest::CloseTransientUi => self.close_transient_ui(),
            secant_sidebar::RootRequest::Overview(event) => self.run_overview_event(&event),
            secant_sidebar::RootRequest::ReadingList(press) => {
                self.sidebar.reading_list_from_chrome(press)
            }
            secant_sidebar::RootRequest::SidebarResize(step) => match step {
                secant_sidebar_edge::SidebarResize::Begin(x) => self.begin_sidebar_resize(x),
                secant_sidebar_edge::SidebarResize::Move(x) => self.update_sidebar_resize(px(x)),
                secant_sidebar_edge::SidebarResize::End => self.end_sidebar_resize(),
            },
            secant_sidebar::RootRequest::SidebarPeek(peek) => self.set_sidebar_peek(peek),
            secant_sidebar::RootRequest::DismissRebindNotice => self.dismiss_rebind_notice(),
            secant_sidebar::RootRequest::IconPicker(press) => self.icon_picker_from_chrome(press),
            secant_sidebar::RootRequest::ThemePicker(press) => self.theme_picker.take_press(press),
            secant_sidebar::RootRequest::Profile(press) => self.profile_sheet_from_chrome(press),
            secant_sidebar::RootRequest::Rename(press) => self.sidebar.rename_from_chrome(press),
            secant_sidebar::RootRequest::TabSelectionChanged => {}
            secant_sidebar::RootRequest::ToggleSavedSection => {
                let mut state = self.state.borrow_mut();
                state.saved_section_collapsed = !state.saved_section_collapsed;
                state.prune_saved_rename();
                state.prune_tab_selection();
            }
            secant_sidebar::RootRequest::ToggleTodaySplit(group) => {
                let mut state = self.state.borrow_mut();
                if !state.collapsed_today_splits.remove(&group) {
                    state.collapsed_today_splits.insert(group);
                }
                state.prune_tab_selection();
            }
            secant_sidebar::RootRequest::BeginRenameTodaySplit(group) => {
                let mut state = self.state.borrow_mut();
                let seed = state
                    .today_split_names
                    .get(&group)
                    .cloned()
                    .unwrap_or_else(|| {
                        crate::state::default_split_title(
                            state
                                .tabs
                                .iter()
                                .filter(|tab| tab.split_group == group)
                                .map(|tab| (tab.title.as_str(), tab.url.as_str())),
                        )
                    });
                state.begin_rename(crate::state::Rename {
                    target: crate::state::RenameTarget::TodaySplit(group),
                    seed,
                });
            }
            secant_sidebar::RootRequest::BeginRenameSaved(key) => {
                let mut state = self.state.borrow_mut();
                if let Some(space) = state.active_space_id
                    && let Some(row) = state.visible_saved_row(&key)
                {
                    let target = row.target();
                    let is_folder = row.is_folder;
                    let seed = if row.title.is_empty() && is_folder {
                        state
                            .saved_split(space, &key)
                            .map(|split| state.saved_split_title(row, &split))
                            .unwrap_or_default()
                    } else {
                        row.title.clone()
                    };
                    state.begin_rename(crate::state::Rename {
                        target: crate::state::RenameTarget::Saved { target, is_folder },
                        seed,
                    });
                }
            }
            secant_sidebar::RootRequest::Onboarding(action) => {
                self.handle_onboarding_action(action)
            }
            secant_sidebar::RootRequest::ImportFromBrowser => self.start_import(),
            secant_sidebar::RootRequest::OpenAbout => {
                self.close_transient_ui();
                let mut s = self.state.borrow_mut();
                s.settings_open = false;
                s.about_open = true;
            }
            secant_sidebar::RootRequest::CloseAbout => {
                self.state.borrow_mut().about_open = false;
            }
            secant_sidebar::RootRequest::OpenSettings => {
                self.open_settings_tab();
            }
            secant_sidebar::RootRequest::ToggleSidebarAutoHide => {
                self.toggle_sidebar_autohide_animated();
            }
            secant_sidebar::RootRequest::OpenThemePicker => {
                let active_space = {
                    let mut s = self.state.borrow_mut();
                    s.about_open = false;
                    s.active_space_id
                };
                if let Some(space_id) = active_space {
                    self.theme_picker.open_for_space(space_id);
                }
            }
            secant_sidebar::RootRequest::NavigateChromeUrl(url) => {
                {
                    let mut s = self.state.borrow_mut();
                    s.settings_open = false;
                    s.about_open = false;
                }
                self.emit(HostEvent::Navigate {
                    target: "new_tab",
                    input: url,
                });
            }
            secant_sidebar::RootRequest::ExtensionAction(action) => {
                use secant_extensions::ExtensionActionRequest as Req;
                let event = match action {
                    Req::SetEnabled { id, enabled } => {
                        HostEvent::ExtensionSetEnabled { id, enabled }
                    }
                    Req::TogglePin(id) => HostEvent::ExtensionPinToggled { id },
                    Req::Reload(id) => HostEvent::ExtensionReload { id },
                    Req::Remove(id) => HostEvent::ExtensionRemove { id },
                    Req::SetDeveloperMode(enabled) => {
                        HostEvent::ExtensionsSetDeveloperMode { enabled }
                    }
                    Req::LoadUnpacked => HostEvent::ExtensionsLoadUnpacked,
                    Req::UpdateAll => HostEvent::ExtensionsUpdateAll,
                    Req::OpenUrl(input) => HostEvent::Navigate {
                        target: "new_tab",
                        input,
                    },
                };
                self.emit(event);
            }
            secant_sidebar::RootRequest::ProfileAction(action) => {
                use secant_settings::ProfileActionRequest as Req;
                let event = match action {
                    Req::Create { name } => HostEvent::ProfileCreate { name },
                    Req::Rename { profile_key, name } => {
                        HostEvent::ProfileRename { profile_key, name }
                    }
                    Req::Delete { profile_key } => HostEvent::ProfileDelete { profile_key },
                    Req::SetSpaceProfile {
                        space_id,
                        profile_key,
                    } => HostEvent::SpaceProfileSet {
                        space_id: space_id.to_string(),
                        profile_key,
                    },
                };
                self.emit(event);
            }
            secant_sidebar::RootRequest::BrowserSettingAction { key, value } => {
                self.emit(HostEvent::BrowserSettingAction { key, value });
            }
            secant_sidebar::RootRequest::SetFavoritesHintDismissed(dismissed) => {
                crate::state::set_favorites_hint_dismissed(dismissed);
            }
            secant_sidebar::RootRequest::DevAction(action) => {
                self.handle_dev_action(action);
            }
            secant_sidebar::RootRequest::CloseExtensionSidePanel => {
                let immediate_close = {
                    let mut state = self.state.borrow_mut();
                    state.set_extension_side_panel(None);
                    state.extension_side_panel_anim.is_none()
                };
                WindowState::report_viewport_geometry(&self.state);
                if immediate_close {
                    self.emit(HostEvent::ExtensionSidePanelClosed);
                }
            }
        }
    }

    /// The auto-hidden sidebar's peek: the one write, from the edge's reveal
    /// and retract in either chrome.
    fn set_sidebar_peek(&mut self, peek: bool) {
        let transition = {
            let mut state = self.state.borrow_mut();
            if state.sidebar_peek == peek {
                None
            } else {
                let from = f32::from(state.effective_sidebar_width());
                state.sidebar_peek = peek;
                let to =
                    if state.sidebar_collapsed || (state.sidebar_autohide && !state.sidebar_peek) {
                        crate::state::COLLAPSED_SIDEBAR_EDGE
                    } else {
                        f32::from(state.sidebar_width)
                    };
                Some((from, to))
            }
        };
        if let Some((from, to)) = transition {
            self.animate_sidebar_width(from, to);
        }
    }

    /// A press on the notice clears the one it showed.
    fn dismiss_rebind_notice(&mut self) {
        if self.rebind_notice.take().is_none() {
            self.state.borrow_mut().host_notice = None;
        }
    }

    /// The site-menu button: flip the root-owned overlay and mirror the new
    /// state back so the button renders held.
    fn toggle_site_menu_held(&mut self) {
        self.toggle_site_menu();
        let held = self.site_menu.is_open();
        self.top_bar.set_site_menu_held(held);
    }

    /// The Spaces overview for the Secant root; it has the arrows and Enter
    /// exactly while the key router gives them to the Library.
    fn overview_projection(&self) -> Option<library_overview::OverviewProjection> {
        let keys = KeySurfaces::read(self).owner("down", false) == KeyOwner::Downloads;
        self.spaces_overview.projection(keys)
    }

    /// The frame facts the root publishes, for the behavioural gate.
    #[cfg(test)]
    pub(super) fn frame_fact_lines(&self) -> Vec<String> {
        let base = self.theme_shared.borrow().frame_base;
        let zones = self.drag_regions.borrow().enabled;
        let mut lines = vec![
            format!(
                "theme {:.3} {:.3} {:.3} {:.3}",
                base.h, base.s, base.l, base.a
            ),
            format!("drag zones {}", if zones { "enabled" } else { "gated" }),
        ];
        lines.push(match &self.last_presentation {
            Some(report) => format!(
                "peek report recede {:.2} presented {:?} snapshot {:.2} plate {:08x} scrim {:08x}",
                report.recede,
                report.presented,
                report.snapshot_alpha,
                report.plate_argb,
                report.scrim_argb
            ),
            None => "peek report none".into(),
        });
        // Only while a swipe is up. A settling swipe's progress runs on real
        // time, so it reads as where it is going.
        if let Some(swipe) = self.swipe_ui.borrow().as_ref() {
            lines.push(match swipe.phase {
                swipe::SwipePhase::Dragging => format!(
                    "swipe from {} dragging at {:.3}",
                    swipe.anchor,
                    swipe.display_progress()
                ),
                swipe::SwipePhase::Settling { target } => {
                    format!("swipe from {} settling to {target:.0}", swipe.anchor)
                }
            });
        }
        lines
    }

    /// One host frame of the root's facts: every motion steps, the frame's
    /// facts are worked out from where they landed, and the report says what
    /// the clock must do next: the next vsync while anything moves, a timed
    /// wake while only a hold is running, nothing once all of it has settled.
    pub(crate) fn advance_unseen(&mut self) -> SurfaceReport {
        self.step_motion();
        self.sync_back_history();
        self.sync_site_menu();
        let frame = self.advance_frame();
        let transients = self
            .top_bar
            .advance_transients()
            .join(self.peek_bar.advance_transients());
        if !frame.fullscreen {
            if !frame.layout.hidden {
                self.sidebar.advance_unseen();
            }
            self.sync_landing_arrival(frame.empty_state, frame.draft_open);
            self.spaces_overview.follow();
            self.sync_surfaces();
            self.theme_picker.advance();
            self.sync_icon_picker();
        }
        WindowState::sync_frame_layout(&self.state);
        transients.join(SurfaceReport {
            next_vsync: self.motion_is_live(),
            ..SurfaceReport::default()
        })
    }

    /// Step every clock-driven motion, before the frame reads them. A motion
    /// that lands here stops its clock.
    fn step_motion(&mut self) {
        #[cfg(test)]
        if anim::frames_held() {
            return;
        }
        self.advance_sidebar_width();
        self.advance_extension_side_panel();
        if self.peek_clock.is_running() && !self.advance_peek_recede() {
            self.peek_clock.finish();
        }
        if self.peek_open_clock.is_running()
            && self
                .peek_open_clock
                .progress(Self::PEEK_CARD_LEAD_MS + Self::PEEK_OPEN_MS)
                >= 1.0
        {
            self.peek_open_clock.finish();
        }
        let melted = self.peek_close.as_ref().is_some_and(|close| {
            close.clock.is_running() && close.clock.progress(Self::PEEK_CLOSE_MS) >= 1.0
        });
        if melted {
            self.finish_peek_close();
            if let Some(close) = self.peek_close.as_mut() {
                close.clock.finish();
            }
        }
        if self.landing_clock.is_running() && self.landing_clock.progress(LANDING_ARRIVAL_MS) >= 1.0
        {
            self.landing_clock.finish();
        }
        if self.swipe_clock.is_running() && !self.swipe_tick() {
            self.swipe_clock.finish();
        }
        self.spaces_overview.advance();
    }

    /// One frame of the extension side panel slide-in / slide-out ease.
    fn advance_extension_side_panel(&mut self) {
        let (moved, emit_closed) = {
            let mut state = self.state.borrow_mut();
            let Some((from, to, started)) = state.extension_side_panel_anim else {
                return;
            };
            let duration_ms = if to > from { anim::LAYOUT_MS } else { 200.0 };
            let t = if anim::reduce_motion() {
                1.0
            } else {
                (started.elapsed().as_secs_f32() * 1000.0 / duration_ms).clamp(0.0, 1.0)
            };
            let eased = 1.0 - (1.0 - t).powi(3);
            let progress = (from + (to - from) * eased).clamp(0.0, 1.0);
            state.extension_side_panel_progress = progress;
            if t >= 1.0 {
                state.extension_side_panel_anim = None;
                state.extension_side_panel_progress = to;
                let closed = if to <= 0.0 {
                    state.extension_side_panel_closing = None;
                    std::mem::take(&mut state.extension_side_panel_pending_close)
                } else {
                    false
                };
                (true, closed)
            } else {
                (true, false)
            }
        };
        if moved {
            WindowState::report_viewport_geometry(&self.state);
        }
        if emit_closed {
            self.emit(HostEvent::ExtensionSidePanelClosed);
        }
    }

    /// Whether anything on screen still moves with time, after this frame
    /// armed what it needed. Each term ends by itself.
    fn motion_is_live(&self) -> bool {
        let (library_sliding, ext_panel_sliding) = {
            let state = self.state.borrow();
            let library = state
                .library
                .as_ref()
                .is_some_and(|library| library.is_moving());
            (library, state.extension_side_panel_anim.is_some())
        };
        library_sliding
            || ext_panel_sliding
            || self.sidebar_width_ease.is_some()
            || self.slide_clock.is_running()
            || self.peek_clock.is_running()
            || self.peek_open_clock.is_running()
            || self
                .peek_close
                .as_ref()
                .is_some_and(|close| close.clock.is_running())
            || self.landing_clock.is_running()
            || self.swipe_clock.is_running()
            || self.sidebar.is_moving()
            || self.spaces_overview.is_moving()
            || self.site_menu.is_moving()
            || self.palette.is_moving()
            || self.icon_picker.presence.is_moving()
            || self.theme_picker.is_moving()
    }

    /// The facts the Secant chrome shows that only this root holds.
    pub(crate) fn root_facts(&self) -> secant_top_bar::RootFacts {
        secant_top_bar::RootFacts {
            site_menu_open: self.site_menu.is_open(),
            site_menu: self.site_menu_projection(),
            draft_open: self.space_draft.borrow().is_presented(),
            copied_ago: self.top_bar.copied_ago(),
            notice: self.top_bar.notice_ago(),
            prompts: self.surfaces_ui.borrow().prompt_facts(),
            palette: self.palette.projection(),
            landing: self.landing_projection(),
            draft: self.space_draft_projection(),
            library: self.sidebar.library_projection(),
            history: self.history_panel.projection(),
            page_search: self.page_search,
            reading_list: self.sidebar.reading_list_projection(),
            overview: self.overview_projection(),
            extension_popup: self.extension_popup_projection(),
            rebind_notice: self
                .rebind_notice
                .clone()
                .or_else(|| self.state.borrow().host_notice.clone()),
            profile_sheet: self.profile_sheet_projection(),
            icon_picker: self.icon_picker_projection(),
            theme_picker: self.theme_picker.chrome_projection(),
            peek: self
                .peek_frame
                .as_ref()
                .filter(|_| self.state.borrow().peek.is_some())
                .map(|motion| secant_peek::PeekFrame {
                    progress: motion.progress,
                    card_visible: motion.card_visible,
                    opening: motion.opening,
                    plate: motion.plate,
                    closing: self.peek_close.is_some(),
                    copied_ago: self.peek_bar.copied_ago(),
                }),
            sheet: self.sidebar.sheet_motion(),
            scroll_visit: self.sidebar.scroll_visit(),
            onboarding: self.onboarding_projection(),
            checking_mail: self.checking_mail,
        }
    }

    fn visible_onboarding(&self) -> Option<&crate::onboarding::OnboardingController> {
        self.onboarding.as_ref().filter(|_| !self.checking_mail)
    }

    pub(crate) fn onboarding_projection(&self) -> Option<secant_onboarding::OnboardingViewModel> {
        self.visible_onboarding().map(|ctrl| {
            let mut view = secant_onboarding::OnboardingViewModel::from(ctrl);
            if ctrl.beat == crate::onboarding::OnboardingBeat::Search {
                view.engines = self.state.borrow().browser_settings.search_engines.clone();
            }
            view
        })
    }

    pub(crate) fn start_onboarding(&mut self, first_run: bool) {
        if self.checking_mail
            || self.onboarding.is_some()
            || self.state.borrow().seal.refuses_durable()
        {
            return;
        }
        let mut ctrl = crate::onboarding::OnboardingController::new(first_run, host_now());
        self.onboarding_audio.set_paused(false);
        self.onboarding_audio
            .sync_cue(ctrl.audio_cue(), ctrl.sound_muted);
        // Starting the output device may block. Anchor after the player
        // starts, before the first GPU upload, on the overlay's clock.
        ctrl.started_at = host_now();
        self.onboarding = Some(ctrl);
        self.emit(HostEvent::OnboardingPresented { import_only: false });
    }

    /// The import of first setup on its own, from Settings. A private window
    /// keeps nothing, so it has none.
    fn start_import(&mut self) {
        if self.checking_mail
            || self.onboarding.is_some()
            || self.state.borrow().seal.refuses_durable()
        {
            return;
        }
        self.onboarding = Some(crate::onboarding::OnboardingController::import_only(
            host_now(),
        ));
        self.emit(HostEvent::OnboardingPresented { import_only: true });
        self.emit(HostEvent::OnboardingImport {
            request: crate::onboarding::transfer::Request::Discover,
        });
    }

    /// Back to Settings, which this window never left.
    fn close_import(&mut self) {
        if self.onboarding.take_if(|ctrl| ctrl.import_only).is_some() {
            self.emit(HostEvent::OnboardingFinished {
                skipped: true,
                search: None,
                import_only: true,
            });
        }
    }

    pub(crate) fn onboarding_import_reply(&mut self, reply: crate::onboarding::transfer::Reply) {
        if let crate::onboarding::transfer::Reply::CheckingMail { active } = reply {
            self.checking_mail = active;
            return;
        }
        if let crate::onboarding::transfer::Reply::Close = reply {
            self.close_import();
            return;
        }
        let Some(ctrl) = &mut self.onboarding else {
            return;
        };
        if let crate::onboarding::transfer::Reply::Account { available } = reply {
            ctrl.can_sign_in = available;
            if !available && ctrl.beat == crate::onboarding::OnboardingBeat::Sync {
                ctrl.advance();
            }
            return;
        }
        if let crate::onboarding::transfer::Reply::Activity { active } = reply {
            if ctrl.import_only {
                // No score and no film to hold.
            } else if active {
                if let Some(paused) = ctrl.paused_at.take() {
                    self.onboarding_audio.set_paused(false);
                    ctrl.started_at += (host_now() - paused).max(0.);
                }
            } else if ctrl.paused_at.is_none() {
                ctrl.paused_at = Some(host_now());
                self.onboarding_audio.set_paused(true);
            }
            return;
        }
        if let crate::onboarding::transfer::Reply::PromptFrame { frame } = reply {
            ctrl.prompt = frame;
            return;
        }
        if let crate::onboarding::transfer::Reply::StorageItem { name } = reply {
            use crate::onboarding::OnboardingBeat;
            let OnboardingBeat::CheckingStorage { skip } = ctrl.beat else {
                return;
            };
            ctrl.storage_item = name;
            ctrl.beat = OnboardingBeat::Storage { skip };
            return;
        }
        if let crate::onboarding::transfer::Reply::StorageReady = reply {
            use crate::onboarding::OnboardingBeat;
            let (OnboardingBeat::CheckingStorage { skip }
            | OnboardingBeat::WaitingForStorage { skip }) = ctrl.beat
            else {
                return;
            };
            ctrl.beat = OnboardingBeat::Import;
            if skip {
                self.handle_onboarding_action(secant_onboarding::OnboardingAction::Skip);
            } else {
                self.emit(HostEvent::OnboardingImport {
                    request: crate::onboarding::transfer::Request::Discover,
                });
            }
            return;
        }
        if let Some(request) = ctrl.transfer.reply(reply) {
            self.emit(HostEvent::OnboardingImport { request });
        }
    }

    fn handle_onboarding_action(&mut self, action: secant_onboarding::OnboardingAction) {
        use crate::onboarding::{AudioStemCue, OnboardingBeat};
        use secant_onboarding::OnboardingAction as Action;
        let Some(ctrl) = self.onboarding.as_mut().filter(|_| !self.checking_mail) else {
            return;
        };
        use crate::onboarding::transfer::{Page, Request};
        if ctrl.transfer.page == Page::Committing && action != Action::ToggleSound {
            return;
        }
        if ctrl.import_only {
            let first = matches!(ctrl.transfer.page, Page::Discovering | Page::Browsers);
            match action {
                Action::Close | Action::Skip | Action::Later => return self.close_import(),
                Action::Back if first => return self.close_import(),
                Action::Advance if ctrl.transfer.page == Page::Done => return self.close_import(),
                Action::Back | Action::Transfer(_) => (),
                _ => return,
            }
        }
        let mut discover = false;
        let action = match action {
            Action::Skip | Action::Later if ctrl.beat == OnboardingBeat::Sync => Action::Advance,
            other => other,
        };
        let skipped = action == Action::Skip;
        match action {
            Action::ToggleSound => ctrl.sound_muted = !ctrl.sound_muted,
            Action::StorageShown => {
                let OnboardingBeat::OpeningStorage { skip } = ctrl.beat else {
                    return;
                };
                ctrl.beat = OnboardingBeat::WaitingForStorage { skip };
                self.emit(HostEvent::OnboardingImport {
                    request: Request::OpenStorage,
                });
                return;
            }
            Action::ConfirmStorage => {
                let OnboardingBeat::Storage { skip } = ctrl.beat else {
                    return;
                };
                ctrl.beat = OnboardingBeat::OpeningStorage { skip };
                return;
            }
            _ if matches!(
                ctrl.beat,
                OnboardingBeat::CheckingStorage { .. }
                    | OnboardingBeat::Storage { .. }
                    | OnboardingBeat::OpeningStorage { .. }
                    | OnboardingBeat::WaitingForStorage { .. }
            ) =>
            {
                return;
            }
            Action::Skip | Action::Advance
                if ctrl.first_run && ctrl.beat == OnboardingBeat::Arrival =>
            {
                ctrl.beat = OnboardingBeat::CheckingStorage { skip: skipped };
                self.onboarding_audio
                    .sync_cue(ctrl.audio_cue(), ctrl.sound_muted);
                self.emit(HostEvent::OnboardingImport {
                    request: Request::CheckStorage,
                });
                return;
            }
            Action::OpenAccount => {
                if ctrl.beat == OnboardingBeat::Sync && ctrl.can_sign_in {
                    self.emit(HostEvent::OnboardingImport {
                        request: Request::OpenAccount,
                    });
                }
                return;
            }
            Action::Skip => (),
            Action::Close => return,
            Action::Advance => {
                if ctrl.beat == OnboardingBeat::Import
                    && !matches!(ctrl.transfer.page, Page::Browsers | Page::Done)
                {
                    return;
                }
                discover = ctrl.beat == OnboardingBeat::Arrival && !ctrl.first_run;
                ctrl.advance();
            }
            Action::Later if ctrl.beat == OnboardingBeat::Import => ctrl.advance(),
            Action::Later => return,
            Action::Transfer(choice) => {
                if ctrl.beat == OnboardingBeat::Import
                    && let Some(request) = ctrl.transfer.choose(choice)
                {
                    self.emit(HostEvent::OnboardingImport { request });
                }
                return;
            }
            Action::Back => {
                ctrl.go_back();
                if ctrl.import_only {
                    return;
                }
            }
            Action::SelectEngine(index) if ctrl.beat == OnboardingBeat::Search => {
                let state = self.state.borrow();
                if let Some(engine) = state.browser_settings.search_engines.get(index) {
                    ctrl.search_engine = Some(engine.id.clone());
                }
            }
            Action::ToggleSuggestions if ctrl.beat == OnboardingBeat::Search => {
                ctrl.suggest = !ctrl.suggest
            }
            Action::ToggleSuggestions | Action::SelectEngine(_) => return,
            Action::SelectPreset(i) => {
                if ctrl.beat != OnboardingBeat::Tone || i >= crate::theme::PRESETS.len() {
                    return;
                }
                ctrl.preset = Some(i);
                self.onboarding_audio.play_theme(ctrl.sound_muted);
            }
        }
        let cue = if skipped {
            AudioStemCue::Silent
        } else {
            ctrl.audio_cue()
        };
        self.onboarding_audio.sync_cue(cue, ctrl.sound_muted);
        if discover {
            self.emit(HostEvent::OnboardingImport {
                request: Request::Discover,
            });
            return;
        }
        if !skipped && ctrl.beat != OnboardingBeat::Completed {
            return;
        }
        let first_run = ctrl.first_run;
        let choice = ctrl.preset;
        let search = if first_run && !skipped {
            let state = self.state.borrow();
            let engine = ctrl
                .search_engine
                .as_ref()
                .unwrap_or(&state.browser_settings.default_search_engine_id);
            engine
                .starts_with("curated:")
                .then(|| crate::onboarding::SearchChoice {
                    engine: engine.clone(),
                    suggest: ctrl.suggest,
                })
        } else {
            None
        };
        self.onboarding = None;
        if !skipped
            && first_run
            && let Some(index) = choice
        {
            let state = self.state.borrow();
            let target = state
                .active_space_id
                .and_then(|id| state.presented_space(id));
            drop(state);
            if let Some(space) = target {
                let mut theme = space.theme;
                theme.apply_preset(crate::theme::PRESETS[index]);
                self.theme_picker
                    .emit_active_space_theme(Some(space.id), &theme);
            }
        }
        self.emit(HostEvent::OnboardingFinished {
            skipped,
            search,
            import_only: false,
        });
        if !skipped {
            self.run_command(crate::commands::Command::NewTab);
        }
    }

    /// Find, on a page Tangent draws: to the page's own search field.
    pub(crate) fn search_drawn_page(&mut self) {
        self.page_search += 1;
    }

    /// Run one command from the command table, the one executor the
    /// palette, the menu bar and every accelerator reach. The table says
    /// where a command runs; this only carries it out.
    pub fn run_command(&mut self, command: crate::commands::Command) {
        use crate::commands::{Ordinal, Route, WindowCommand};
        if let Some(ctrl) = self.visible_onboarding() {
            if command == crate::commands::Command::NewTab
                && ctrl.beat == crate::onboarding::OnboardingBeat::Home
            {
                self.handle_onboarding_action(secant_onboarding::OnboardingAction::Advance);
            }
            return;
        }
        if crate::commands::row(command).writes_durable
            && self.state.borrow().seal.refuses_durable()
        {
            // A sealed window has no durable surface to write; the palette
            // never offers these there, and a key reaching here is refused.
            log::info!("run_command: {command:?} refused in a sealed window");
            return;
        }
        let command = match command.route() {
            Route::Host(event) => return self.emit(event),
            Route::Browser(command) => {
                return self.emit(HostEvent::BrowserCommand { command });
            }
            Route::Window(command) => command,
        };
        // Every window command, no catch-all: a command routed to the window
        // without an arm here fails to compile.
        match command {
            WindowCommand::NewTab => self.open_palette(PaletteMode::NewTab),
            WindowCommand::OpenLocation => self.open_palette(PaletteMode::Navigate),
            WindowCommand::FocusPrompts => self.focus_surfaces(),
            WindowCommand::SelectTab(ordinal) => {
                let index = match ordinal {
                    Ordinal::Nth(n) => i32::from(n),
                    Ordinal::Last => -1,
                };
                let event = self.state.borrow().visible_tab_selection(index);
                if let Some(event) = event {
                    self.emit(event);
                }
            }
            WindowCommand::CycleTab { forward } => {
                let event = self.state.borrow().tab_cycle_selection(forward);
                if let Some(event) = event {
                    self.emit(event);
                }
            }
            WindowCommand::SelectSpace(ordinal) => {
                let target = self.state.borrow().space_at(ordinal);
                if let Some(target) = target {
                    self.request_space_switch(target);
                }
            }
            WindowCommand::ToggleSidebar => self.toggle_sidebar_animated(),
            WindowCommand::ToggleUrlBarPlacement => {
                let (in_sidebar, collapsed) = {
                    let mut state = self.state.borrow_mut();
                    state.sidebar_url_bar = !state.sidebar_url_bar;
                    (state.sidebar_url_bar, state.sidebar_collapsed)
                };
                crate::state::persist_sidebar_url_bar(in_sidebar);
                if in_sidebar && collapsed {
                    self.toggle_sidebar_animated();
                } else {
                    WindowState::report_viewport_geometry(&self.state);
                }
            }
            WindowCommand::NewSpace => self.open_space_draft(),
            // The bar owns the one copy path, so the keyboard's copy is
            // confirmed exactly where the pill's own button confirms it.
            WindowCommand::CopyCurrentUrl => {
                if self.state.borrow().peek.is_some() {
                    self.peek_bar.copy_url();
                } else {
                    self.top_bar.copy_url();
                }
            }
            WindowCommand::History => self.open_history(HistoryView::All),
            WindowCommand::Downloads => self.open_library(crate::state::LibrarySection::Downloads),
            WindowCommand::ArchivedHistory => self.open_history(HistoryView::Archived),
            WindowCommand::ToggleWebKit => {
                let request = {
                    let state = self.state.borrow();
                    let next = match state.page_engine {
                        crate::state::PageEngine::WebKit => {
                            Some(crate::state::PageEngine::Chromium)
                        }
                        crate::state::PageEngine::Chromium
                            if !state.empty_state
                                && (state.url_text.starts_with("https://")
                                    || state.url_text.starts_with("http://")) =>
                        {
                            Some(crate::state::PageEngine::WebKit)
                        }
                        crate::state::PageEngine::Chromium => None,
                    };
                    state
                        .active_tab_id
                        .clone()
                        .zip(next)
                        .map(|(target, engine)| HostEvent::PageEngineRequested {
                            target,
                            engine: engine.wire(),
                        })
                };
                if let Some(event) = request {
                    self.emit(event);
                }
            }
            // The host's one split event each. "Split with…" lists the tabs the
            // shown one can pair with; choosing one sends split_create.
            WindowCommand::AddSplitView => {
                let ready = self.state.borrow().can_add_split();
                if ready {
                    self.open_palette(PaletteMode::SplitWith);
                }
            }
            WindowCommand::SeparateSplit => {
                let target = self.state.borrow().split_shown().map(|tab| tab.key.clone());
                if let Some(target) = target {
                    self.emit(HostEvent::SplitClose { target });
                }
            }
            // Each asks the host's one gateway; the panes, their order and the
            // ratio come back as facts.
            WindowCommand::SwapSplitSides => {
                let target = {
                    let state = self.state.borrow();
                    state
                        .split_shown()
                        .filter(|_| state.page_panes.count() == 2)
                        .map(|tab| tab.key.clone())
                };
                if let Some(target) = target {
                    self.emit(HostEvent::SplitSwap { target });
                }
            }
            WindowCommand::FocusOtherPane => {
                let target = self
                    .state
                    .borrow()
                    .split_other_pane()
                    .map(|tab| tab.key.clone());
                if let Some(target) = target {
                    self.emit(HostEvent::TabSelected { target });
                }
            }
            // The divider's own request path;
            // a tab in no split asks nothing.
            WindowCommand::ResetSplitRatio => {
                crate::state::WindowState::propose_split_ratio(&self.state, 0.5);
            }
            WindowCommand::Settings => {
                self.open_settings_tab();
            }
            WindowCommand::SettingsPage(section) => {
                self.visit_settings(section, false);
            }
            WindowCommand::ArchiveSetting => {
                self.visit_settings(crate::commands::SettingsSection::General, true);
            }
            WindowCommand::Service(crate::commands::ServicePage::Account) => {
                self.close_transient_ui();
                self.emit(HostEvent::BrowserSettingAction {
                    key: "tangent_account".into(),
                    value: String::new(),
                });
            }
            WindowCommand::Service(page) => {
                if let Some(input) = page.url() {
                    self.close_transient_ui();
                    self.emit(HostEvent::Navigate {
                        target: "new_tab",
                        input,
                    });
                }
            }
            WindowCommand::About => {
                self.close_transient_ui();
                let mut s = self.state.borrow_mut();
                s.about_open = !s.about_open;
            }
            WindowCommand::SurfaceGallery => {
                self.open_surfaces_tab();
            }
            WindowCommand::DevLab => {
                self.open_dev_tab();
            }
        }
    }

    fn visit_settings(&mut self, section: crate::commands::SettingsSection, archive_row: bool) {
        {
            let mut s = self.state.borrow_mut();
            let serial = s.settings_visit.map_or(0, |visit| visit.serial) + 1;
            s.settings_visit = Some(crate::state::SettingsVisit {
                serial,
                section,
                archive_row,
            });
        }
        self.open_settings_tab();
    }

    /// Open Tangent's live `tangent://dev` UI Lab tab (reusing an existing UI
    /// Lab tab in the current space if one is already open).
    fn open_dev_tab(&mut self) {
        self.open_drawn_page("tangent://dev", crate::state::is_tangent_dev_url);
    }

    /// Execute a structured developer UI-testing action from `tangent://dev`.
    fn handle_dev_action(&mut self, action: secant_dev::DevAction) {
        use secant_dev::DevAction as A;
        match action {
            A::SetFavoritesHintDismissed(dismissed) => {
                crate::state::set_favorites_hint_dismissed(dismissed);
            }
            A::ResetAllHintsAndPrefs => {
                crate::state::set_favorites_hint_dismissed(false);
                {
                    let mut s = self.state.borrow_mut();
                    s.sidebar_autohide = false;
                    s.sidebar_peek = false;
                    s.sidebar_url_bar = false;
                    s.sidebar_collapsed = false;
                    s.saved_section_collapsed = false;
                }
                crate::state::persist_sidebar_autohide(false);
                crate::state::persist_sidebar_url_bar(false);
                WindowState::report_viewport_geometry(&self.state);
            }
            A::ToggleSidebarAutoHide => {
                self.toggle_sidebar_autohide_animated();
            }
            A::ToggleSidebarUrlBar => {
                self.run_command(crate::commands::Command::ToggleUrlBarPlacement)
            }
            A::ToggleSidebarCollapsed => {
                self.toggle_sidebar_animated();
            }
            A::ToggleSavedSectionCollapsed => {
                let mut s = self.state.borrow_mut();
                s.saved_section_collapsed = !s.saved_section_collapsed;
                s.prune_saved_rename();
                s.prune_tab_selection();
            }
            A::ToggleLoadingPreview => {
                let mut s = self.state.borrow_mut();
                s.displayed_is_loading = !s.displayed_is_loading;
                if s.displayed_is_loading {
                    s.displayed_loading_generation = s.displayed_loading_generation.wrapping_add(1);
                }
            }
            A::OpenSurfacesGallery => self.open_surfaces_tab(),
            A::OpenSettings => self.open_settings_tab(),
            A::OpenExtensions => self.emit(HostEvent::Navigate {
                target: "new_tab",
                input: "tangent://extensions".into(),
            }),
            A::OpenThemePicker => {
                if let Some(space_id) = self.state.borrow().active_space_id {
                    self.theme_picker.open_for_space(space_id);
                }
            }
            A::OpenIconPicker => {
                let space_id = self.state.borrow().active_space_id;
                if let Some(space_id) = space_id {
                    self.open_icon_picker(crate::state::IconPickerTarget::Space(space_id));
                }
            }
            A::OpenAbout => {
                self.close_transient_ui();
                self.state.borrow_mut().about_open = true;
            }
            A::OpenLibrary => self.open_library(crate::state::LibrarySection::Downloads),
            A::OpenHistory => self.open_history(HistoryView::All),
            A::OpenNewSpaceDraft => self.open_space_draft(),
            A::OpenProfileSheet => {
                let space_id = self.state.borrow().active_space_id;
                if let Some(space_id) = space_id {
                    self.open_profile_creation(space_ftux::ProfileCreationTarget::Rebind {
                        space_id: space_id.to_string(),
                    });
                }
            }
            A::OpenOnboarding => self.start_onboarding(false),
            A::ShowSampleRebindNotice => {
                self.rebind_notice =
                    Some("Sample profile rebind notice triggered from UI Lab.".into());
            }
            A::OpenCommandBar => self.open_palette(PaletteMode::NewTab),
        }
    }

    /// Open Tangent's live `tangent://surfaces` prompt gallery tab (reusing an
    /// existing Surface Gallery tab in the current space if one is already open).
    fn open_surfaces_tab(&mut self) {
        self.open_drawn_page("tangent://surfaces", crate::state::is_tangent_surfaces_url);
    }

    /// Open Tangent's real `tangent://settings` tab (reusing an existing
    /// Settings tab in the current space if one is already open).
    fn open_settings_tab(&mut self) {
        self.open_drawn_page("tangent://settings", crate::state::is_tangent_settings_url);
    }

    /// Show a page Tangent draws: the tab the current space has it open in, or
    /// a new one. Of several, the one that shows. Before the window has a
    /// space no tab is its own, whatever other spaces have open; the host
    /// keeps the page until there is one.
    fn open_drawn_page(&mut self, url: &str, is_page: fn(&str) -> bool) {
        self.close_transient_ui();
        let existing = {
            let mut s = self.state.borrow_mut();
            s.about_open = false;
            s.settings_open = false;
            let space = s.active_space_id;
            let open = || {
                s.tabs
                    .iter()
                    .filter(|t| Some(t.space_id) == space && is_page(&t.url))
                    .map(|t| &t.key)
            };
            open()
                .find(|key| Some(*key) == s.active_tab_id.as_ref())
                .or_else(|| open().next())
                .cloned()
        };
        self.emit(match existing {
            Some(target) => HostEvent::TabSelected { target },
            None => HostEvent::Navigate {
                target: "new_tab",
                input: url.to_string(),
            },
        });
    }

    pub fn close_transient_ui(&mut self) {
        // A popup the host shows or is loading closes with the rest.
        if self.extension_popup.is_some() || self.extension_pending_id.is_some() {
            self.emit(HostEvent::ExtensionPopupDismissed);
        }
        self.end_transient_ui();
    }

    /// Every surface that claims outside clicks must also suspend window
    /// dragging, including while its first contents are still in flight.
    fn transient_ui_open(&self) -> bool {
        self.site_menu.is_open()
            || self.extension_popup.is_some()
            || self.state.borrow().back_history.menu.is_some()
    }

    /// Closes the transient UI without a word to the host about the popup.
    fn end_transient_ui(&mut self) {
        self.state.borrow_mut().dismiss_translation();
        let was_open = self.transient_ui_open();
        self.state.borrow_mut().back_history.menu = None;
        self.site_menu.close();
        self.extension_pending_id = None;
        self.extension_popup = None;
        self.extension_popup_placed.close();
        if was_open {
            // It folds back into its button; the facts stay for that motion.
            // Every close path funnels through here, so this is the one place
            // the top bar's site-menu held mirror needs a `false` write.
            self.top_bar.set_site_menu_held(false);
            self.emit(HostEvent::TransientUiClosed);
        }
    }

    /// How long the island takes to recede behind an opening Peek, and to come
    /// back, on [`eased_out_cubic`].
    const PEEK_RECEDE_MS: f32 = 190.0;

    /// How long the Peek's growth out of the link that opened it runs: the
    /// spring ([`eased_spring_out`]) covers 99% of the travel in ~180ms,
    /// alongside the recede, and then settles its 0.4% overshoot.
    const PEEK_OPEN_MS: f32 = SPRING_OUT_MS;

    /// The recede LEADS the card by about one frame. The card is not painted
    /// during the lead; its growth clock starts after it.
    const PEEK_CARD_LEAD_MS: f32 = 16.0;

    /// How long the Peek takes to melt back into the link that opened it,
    /// carrying its page the whole way. It decelerates from its first frame, so
    /// it runs on [`eased_out_quad`], not an ease-in.
    const PEEK_CLOSE_MS: f32 = 180.0;

    /// Advance the Peek recede one tick. The value is a PRESENTATION fact,
    /// never geometry: the reported content rect stays the flush island
    /// (`content_hole_rect`), and the host shrinks the page by a native layer
    /// transform driven by the per-tick presentation report, which the render
    /// that follows this tick delivers. Pushing geometry here instead would
    /// resize the native page view every tick of the animation and, with the
    /// sidebar collapsed, walk it across the host's traffic-light threshold.
    ///
    /// The clock's last tick lands EXACTLY on the target: the report's
    /// recede edges (0.0 and 1.0) are contractual — the host takes its
    /// lifecycle receipts there — and `from + (to - from) * 1.0` is not
    /// guaranteed to round back to `to` in f32.
    fn advance_peek_recede(&mut self) -> bool {
        let progress = self.peek_clock.progress(self.peek_recede_ms);
        let value = if progress >= 1.0 {
            self.peek_recede_to
        } else {
            let eased = if self.peek_recede_closing {
                eased_out_quad(progress)
            } else {
                eased_out_cubic(progress)
            };
            self.peek_recede_from + (self.peek_recede_to - self.peek_recede_from) * eased
        };
        self.state.borrow_mut().peek_recede = value;
        progress < 1.0
    }

    /// Close (or promote) a Peek from a gesture in the chrome. Promotion emits
    /// at once: the Peek becomes a tab, there is nothing to melt. A dismissal
    /// starts the close melt: the card
    /// shrinks back into its link over [`Self::PEEK_CLOSE_MS`] with its page,
    /// the island un-recedes in sync, and ONLY THEN is the dismiss event
    /// emitted — holding it is what keeps the host's page attached to melt
    /// with. A Peek with no click origin has nothing to melt into and
    /// dismisses at once. Repeated dismiss gestures DURING the melt are
    /// absorbed (the close is already in flight for this generation); a
    /// repeated gesture AFTER the held event went out re-emits it. The host
    /// is the authority on whether a dismiss applies and may reject one
    /// (loudly, on its side); the frame never swallows the user's gesture on
    /// the strength of its own bookkeeping, so a rejected dismiss can never
    /// leave the window unreachable behind the scrim.
    fn begin_peek_close(&mut self, peek: &PeekSnapshot, promote: bool) {
        if promote {
            self.emit(Self::peek_event(peek, true));
            return;
        }
        if let Some(close) = self
            .peek_close
            .as_ref()
            .filter(|close| close.generation == peek.generation)
        {
            if close.emitted {
                let event = close.event.clone();
                self.emit(event);
            }
            return;
        }
        let event = Self::peek_event(peek, false);
        if peek.origin.is_none() {
            self.emit(event);
            return;
        }
        let mut clock = AnimClock::new();
        clock.start();
        self.peek_close = Some(PeekClose {
            generation: peek.generation,
            event,
            clock,
            emitted: false,
        });
    }

    /// The link's background colour for this Peek's growth, sampled once per
    /// PNG. Same CONTENT, not same allocation: every host push that changes
    /// any other Peek fact (the strip colour landing, Opening -> Live)
    /// rebuilds the snapshot with a fresh `Png` (lib.rs `copy_png`), and an
    /// address-keyed cache would decode again on each of those pushes
    /// mid-growth. `Arc`'s equality checks the pointer first, then the bytes.
    fn peek_origin_background(&mut self, peek: &PeekSnapshot) -> Option<crate::ui_types::Hsla> {
        let png = peek.origin_snapshot.as_ref()?;
        if let Some(origin) = &self.peek_origin
            && origin.source == *png
        {
            return Some(origin.background);
        }
        let decode_started = std::time::Instant::now();
        let bitmap = match secant::Bitmap::from_png(png.bytes()) {
            Ok(bitmap) => bitmap,
            Err(problem) => {
                log::warn!("peek link snapshot PNG did not decode: {problem}");
                return None;
            }
        };
        let background = snapshot_background(
            bitmap.width() as usize,
            bitmap.height() as usize,
            bitmap.pixels(),
        )
        .unwrap_or(crate::ui_types::black());
        if frame_stats::enabled() {
            log::info!(
                "peek link snapshot decoded: {}x{} px from {} PNG bytes in {:.2}ms",
                bitmap.width(),
                bitmap.height(),
                png.bytes().len(),
                decode_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.peek_origin = Some(PeekOrigin {
            source: png.clone(),
            background,
        });
        Some(background)
    }

    /// The close melt reached its end: emit the held dismiss event exactly
    /// once. The closing state stays (card parked at its link rect) until the
    /// host retires the record and the snapshot disappears.
    fn finish_peek_close(&mut self) {
        let event = match self.peek_close.as_mut() {
            Some(close) if !close.emitted => {
                close.emitted = true;
                Some(close.event.clone())
            }
            _ => None,
        };
        if let Some(event) = event {
            self.emit(event);
        }
    }

    /// The Peek's "Open in Split", with the same flat identity as promote.
    fn peek_split_event(peek: &PeekSnapshot) -> HostEvent {
        HostEvent::PeekOpenedInSplit {
            generation: peek.generation,
            profile_key: peek.anchor.profile_key().to_string(),
            anchor_tab_id: peek.anchor.uuid().to_string(),
            peek_tab_id: peek.peek_tab_id.to_string(),
        }
    }

    fn peek_event(peek: &PeekSnapshot, promote: bool) -> HostEvent {
        let fields = (
            peek.generation,
            peek.anchor.profile_key().to_string(),
            peek.anchor.uuid().to_string(),
            peek.peek_tab_id.to_string(),
        );
        if promote {
            HostEvent::PeekPromoted {
                generation: fields.0,
                profile_key: fields.1,
                anchor_tab_id: fields.2,
                peek_tab_id: fields.3,
            }
        } else {
            HostEvent::PeekDismissed {
                generation: fields.0,
                profile_key: fields.1,
                anchor_tab_id: fields.2,
                peek_tab_id: fields.3,
            }
        }
    }
}

/// A Peek close melt in flight (see `BrowserFrame::peek_close`).
struct PeekClose {
    generation: u64,
    event: HostEvent,
    clock: AnimClock,
    emitted: bool,
}

/// The open/close motion's per-frame inputs to `render_peek_overlay`: computed
/// ONCE per frame beside the presentation report so the painted card and the
/// reported presented rect agree.
#[derive(Clone)]
struct PeekMotion {
    /// Eased growth 0..=1 (spring: may exceed 1 mid-open) from the start rect
    /// at the link to settled; the close melt runs it backwards.
    progress: f32,
    /// False only during the recede's lead, before the card's first frame.
    card_visible: bool,
    /// `Some(t)` while the OPEN growth runs (raw 0..1 time), driving the link
    /// snapshot's fade ([`peek_snapshot_alpha`]); `None` settled or closing.
    opening: Option<f32>,
    /// The page area's PLATE colour this frame ([`peek_plate_color`]): what
    /// shows under an unpainted page and under the fading snapshot — ONE
    /// value for this overlay's own placeholder paint and the presentation
    /// report the host's page layer applies.
    plate: crate::ui_types::Hsla,
}

/// The link's BACKGROUND colour for the current Peek's open
/// ([`snapshot_background`]), keyed by the PNG bytes it was sampled from: the
/// colour the plate starts from.
struct PeekOrigin {
    source: crate::state::Png,
    background: crate::ui_types::Hsla,
}

/// Discrete space-switch slide: one duration paces BOTH consumers of
/// `WindowState::space_slide` — the root's color travel below and the sidebar
/// sheet's positional two-column slide (frame/sidebar.rs), so motion and color
/// arrive together. Short, on a cubic ease-out; the root render drains the
/// state at t>=1.
pub(super) const SPACE_SLIDE_MS: f32 = 200.0;

/// The sidebar facts one frame works out, for the drag-zone gate.
#[derive(Clone, Copy)]
struct SidebarLayout {
    /// The width the content reserves (`effective_sidebar_width`).
    width: Pixels,
    autohide: bool,
    peek: bool,
    /// The Cmd+S flag, not a zero width: a collapsed sidebar still
    /// reserves the 8px frame edge (`WindowState::effective_sidebar_width`).
    collapsed: bool,
    animating: bool,
    library_open: bool,
    hidden: bool,
}

/// What [`BrowserFrame::advance_frame`] worked out.
struct FrameAdvance {
    empty_state: bool,
    fullscreen: bool,
    draft_open: bool,
    layout: SidebarLayout,
}

/// How long Landing's arrival runs.
const LANDING_ARRIVAL_MS: f32 = 400.0;

/// A frame's stages, in the order they run.
impl BrowserFrame {
    /// What a frame works out before Secant paints it: the slides' drains,
    /// the Peek clocks, the resolved theme, the presentation report, the
    /// keyboard claim and the drag-zone gate ([`Self::advance_unseen`]).
    fn advance_frame(&mut self) -> FrameAdvance {
        // Window size in logical px: the drag-zone assembler reads it.
        let viewport = {
            let state = self.state.borrow();
            (state.width as f32, state.height as f32)
        };
        // Library exit-slide drain FIRST, before any other state borrow this
        // frame: at t>=1 the library is gone and this very frame shows the
        // plain sidebar at the snapped-back width. It stays root-side so a
        // hidden sidebar can never strand `WindowState::library` (and the
        // widened content reflow).
        let library_open = self.drain_library_slide();
        if self.history_panel.follow_tab() {
            self.page_search += 1;
        }

        // Space-switch/draft slide clock + drain. The positional sheet lives
        // in the sidebar view; this root owns the one shared clock and the
        // matching color travel. A Draft→Space drain also retires the inert
        // draft snapshot and releases its exact layout lease on this frame.
        let slide_live = self.drain_space_slide();

        let (sidebar_width, peeks, peek_recede, empty_state, fullscreen) = {
            let state = self.state.borrow();
            (
                state.effective_sidebar_width(),
                state.peek.clone(),
                state.peek_recede,
                state.empty_state,
                state.fullscreen_hides_chrome(),
            )
        };
        // Peek recede clock. The target is a pure function of whether a Peek
        // is attached, so opening, dismissing, and dismissing an open that is
        // still in flight are all one transition — no state machine, and no
        // path that leaves the island parked halfway.
        //
        // Render only ARMS the clock; the tick owns the write. The recede is
        // a PRESENTATION fact: the reported content rect
        // never moves with it — the host shrinks the page by a native layer
        // transform from the presentation report below — so nothing is
        // republished here at either edge.
        //
        // A close melt in flight (`peek_close`) belongs to exactly one
        // snapshot generation: if the snapshot is gone or a different Peek is
        // showing, the melt is over. While it runs, the recede target is 0
        // on the MELT's clock shape, so the island comes back in sync with
        // the card.
        //
        // Only an opening and an ending move. A Peek that parks or comes back
        // lands at once, in this frame, so the recede is read again.
        let peek_motion = self.advance_peek_motion(peeks.as_ref(), peek_recede);
        let peek_recede = self.state.borrow().peek_recede;
        let closing = self.peek_close.is_some();

        // One scoped snapshot drives every draft projection in this frame.
        // The draft is root-owned ephemeral state, never a host/workspace fact.
        let draft_presentation = self.space_draft.borrow().presentation();
        let draft_open = draft_presentation.is_some();
        // Auto-hide: the sidebar is a floating overlay, shown only while the
        // left edge is peeked. Real flags read directly (effective width is 0
        // in autohide, which would otherwise look "collapsed").
        let (sidebar_autohide, sidebar_peek, collapsed_flag, sidebar_animating) = {
            let s = self.state.borrow();
            (
                s.sidebar_autohide && !draft_open,
                s.sidebar_peek && !draft_open,
                s.sidebar_collapsed && !draft_open,
                s.sidebar_transition_width.is_some() && !draft_open,
            )
        };

        // The active space is PER-WINDOW (windows can host different
        // profiles); only the space list is global.
        let (active_space_id, spaces) = {
            let state = self.state.borrow();
            (state.active_space_id, state.presented_spaces())
        };

        self.resolve_frame_theme(
            &spaces,
            active_space_id,
            draft_presentation.as_ref(),
            crate::frame::anim::reduce_motion(),
        );
        // Mirror root-read display inputs into the sidebar: the active
        // space's brightened seed accent (split-pair rail; the accent math
        // stays root-side — `active_space_accent`, theme_picker.rs) and the
        // palette's mode (New Tab button active state; the palette is a
        // sibling entity). The setter dedups.
        let space_accent = self.active_space_accent();
        let palette_mode = self.palette.mode();
        self.sidebar.set_root_mirrors(space_accent, palette_mode);

        // THE Peek presentation report: the one site that hands the host the
        // live recede, the scrim colour, and the Peek page's presented rect
        // (scale-to-fill transform + clip). It sits here, after the theme is
        // resolved (the scrim samples it) and BEFORE the fullscreen
        // early-return (a Peek is projected in fullscreen too: `peek_card_rect`
        // has a fullscreen branch, and its page must be placed and clipped
        // there as well). Delivered only when a fact changed since the last
        // DELIVERY: the recede clock's last tick lands exactly on 0.0 / 1.0
        // (`advance_peek_recede`), so each edge is reported exactly once; a
        // late-installed callback receives the current facts on the next
        // render because the memo is written only on delivery. No borrow is
        // held across the callback — the gateway releases its own before
        // calling, and `settled` below is a scoped read.
        self.report_peek_presentation_frame(peeks.as_ref(), peek_recede, &peek_motion, closing);

        // The sidebar is hidden when Cmd+S-collapsed, fullscreen, or
        // auto-hidden and not currently peeked. An OPEN LIBRARY overrides
        // collapse/auto-hide: the panel column it renders inside must exist
        // at the eased library width even though the sidebar is put away.
        let sidebar_hidden = fullscreen
            || (!library_open
                && sidebar_put_away(
                    collapsed_flag,
                    sidebar_animating,
                    sidebar_autohide,
                    sidebar_peek,
                ));

        let layout = SidebarLayout {
            width: sidebar_width,
            autohide: sidebar_autohide,
            peek: sidebar_peek,
            collapsed: collapsed_flag,
            animating: sidebar_animating,
            library_open,
            hidden: sidebar_hidden,
        };

        // Fullscreen paints no chrome: no claim to derive, no zones to gate.
        if !fullscreen {
            // Keyboard claim: derived every render from every surface
            // that takes typing, sent only when it changes. One fact, one owner:
            // a surface closing cannot release keys another open surface uses.
            self.update_keyboard_claim();

            // Window-drag dead zones (frame/drag_regions.rs): write this frame's
            // enable/geometry flags into the probe cell; the assembler (the LAST
            // child below) reads it at paint time. `enabled` goes false in every
            // state where an overlay, a live gesture, or an animation could make
            // the probed bounds lie about what is on screen — the zones push
            // empty then, so interactive surfaces always win.
            //
            // INVARIANT: every term of the `zones_enabled` expression must be
            // either derived from live layout/state-machine facts each frame
            // (modal Options with explicit dismiss paths, gesture machines with
            // always-registered window listeners, entity `is_open()`s) or a
            // `Transient` read through `is_live()`. A bare stored
            // `bool`/`Option` whose clear rides a skippable event could latch
            // every window-drag zone empty for a whole session.
            //
            // A Peek makes the probed strip geometry a lie twice over: the
            // recede slides the very chrome the probes measured (in-flight
            // both ways), and while attached/scrimmed a press there must
            // dismiss the Peek, not drag the window. Both terms are live
            // per-frame facts (host-pushed snapshot; tick-written recede).
            let peek_inert = peeks.is_none() && peek_recede == 0.0;
            self.write_drag_zone_gate(layout, slide_live, draft_open, peek_inert, viewport);
        }
        self.peek_frame = Some(peek_motion);
        FrameAdvance {
            empty_state,
            fullscreen,
            draft_open,
            layout,
        }
    }

    /// The final sample is visible to the frame even when no next vsync is due.
    fn drain_library_slide(&self) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(lib) = state.library.as_mut() else {
            return false;
        };
        lib.advance();
        if !lib.is_open() && !lib.is_moving() {
            state.library = None;
            state.media_pictures.forget();
        }
        state.library.is_some()
    }

    /// Drain the space-switch/draft slide. Returns whether it is still live.
    fn drain_space_slide(&mut self) -> bool {
        let (slide_live, draft_exit_drained): (bool, bool) = {
            let mut state = self.state.borrow_mut();
            match state.space_slide {
                Some(slide) => {
                    let t = motion_progress(
                        slide.started,
                        SPACE_SLIDE_MS,
                        crate::frame::anim::reduce_motion(),
                    );
                    if t >= 1.0 {
                        state.space_slide = None;
                        (
                            false,
                            slide.from == crate::state::SpaceSlideSurface::Draft
                                && slide.to == crate::state::SpaceSlideSurface::Space,
                        )
                    } else {
                        (true, false)
                    }
                }
                None => (false, false),
            }
        };
        if draft_exit_drained {
            self.space_draft.borrow_mut().finish_presentation_exit();
            self.state.borrow_mut().end_space_draft_layout();
            WindowState::report_viewport_geometry(&self.state);
        }
        if slide_live {
            self.slide_clock.ensure_running();
        } else {
            self.slide_clock.stop();
        }
        slide_live
    }

    /// Arm the Peek recede and growth clocks and read this frame's motion.
    fn advance_peek_motion(
        &mut self,
        peeks: Option<&PeekSnapshot>,
        peek_recede: f32,
    ) -> PeekMotion {
        // Gone from this viewport and gone for good are two facts. The
        // snapshot says the first; the favourite's row says whether the Peek
        // still exists, and is only parked.
        let parked = match (&self.peek_anchor, peeks) {
            (Some(anchor), None) => self.state.borrow().anchor_has_peek(anchor),
            (Some(anchor), Some(peek)) if peek.anchor != *anchor => {
                self.state.borrow().anchor_has_peek(anchor)
            }
            _ => false,
        };
        self.peek_anchor = peeks.map(|peek| peek.anchor.clone());
        if let Some(close) = &self.peek_close
            && peeks.map(|peek| peek.generation) != Some(close.generation)
        {
            if parked {
                self.finish_peek_close();
            }
            self.peek_close = None;
        }
        // A new arrival grows only if this window saw it open.
        if let Some(peek) = peeks
            && self.peek_open_generation != peek.generation
        {
            self.peek_open_generation = peek.generation;
            if self.state.borrow().peek_opened == peek.generation {
                self.peek_open_clock.start();
            } else {
                self.peek_open_clock.stop();
            }
        }
        let closing = self.peek_close.is_some();
        let peek_target = if peeks.is_some() && !closing {
            1.0
        } else {
            0.0
        };
        // The island moves for an opening, a melt and an ending. A placed
        // Peek (its growth clock never started, or was stopped by the park)
        // and a parked one leave nothing to move, not even a melt's rest.
        let moves = closing
            || if peeks.is_some() {
                self.peek_open_clock.started().is_some()
            } else {
                !parked
            };
        if !moves && (parked || self.peek_recede_to != peek_target) {
            self.peek_recede_to = peek_target;
            self.peek_clock.stop();
            self.state.borrow_mut().peek_recede = peek_target;
        } else if self.peek_recede_to != peek_target {
            self.peek_recede_from = peek_recede;
            self.peek_recede_to = peek_target;
            self.peek_recede_ms = if closing {
                Self::PEEK_CLOSE_MS
            } else {
                Self::PEEK_RECEDE_MS
            };
            self.peek_recede_closing = closing;
            self.peek_clock.start();
        }
        // Peek growth clock: armed on the generation edge above, alive only
        // while it is still moving. A frame with no snapshot (park, dismissal
        // in decay) ends this generation's growth outright: `stop` clears the
        // stamp, and an unstamped clock reads progress 1.0, so a later
        // reattach under the SAME generation renders settled BY RULE — not
        // because the old stamp happens to be older than the open.
        match peeks {
            // A close melt runs the growth backwards on its own clock: the
            // card (and the presented page with it) travels from settled back
            // to its start rect at the link, decelerating onto it.
            Some(peek) if closing => {
                let close_strip_color = peek.strip_color;
                let close = self
                    .peek_close
                    .as_ref()
                    .expect("closing implies peek_close");
                let progress = 1.0 - eased_out_quad(close.clock.progress(Self::PEEK_CLOSE_MS));
                PeekMotion {
                    progress,
                    card_visible: true,
                    opening: None,
                    plate: peek_plate_color(None, close_strip_color, None),
                }
            }
            Some(peek) => {
                // The open timeline: the recede starts at
                // once (its clock is armed above); the card appears after
                // the lead and grows on the spring from there. With no
                // reported origin there is no growth: the card appears
                // settled, at once.
                let total = Self::PEEK_CARD_LEAD_MS + Self::PEEK_OPEN_MS;
                let elapsed_ms = self.peek_open_clock.progress(total) * total;
                let has_origin = peek.origin.is_some();
                let growth_t = if has_origin {
                    ((elapsed_ms - Self::PEEK_CARD_LEAD_MS) / Self::PEEK_OPEN_MS).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let growing =
                    has_origin && self.peek_open_clock.started().is_some() && growth_t < 1.0;
                // The link's background colour drives the plate for the
                // whole growth; the host's layer carries the snapshot.
                let background = if growing {
                    self.peek_origin_background(peek)
                } else {
                    None
                };
                let plate =
                    peek_plate_color(background, peek.strip_color, growing.then_some(growth_t));
                let card_visible = !has_origin || elapsed_ms >= Self::PEEK_CARD_LEAD_MS;
                if card_visible && self.peek_first_frame_logged != peek.generation {
                    self.peek_first_frame_logged = peek.generation;
                    log::info!(
                        "peek first card frame: generation {} at {elapsed_ms:.1}ms, origin {:?}, \
                         link snapshot {}, opening {}",
                        peek.generation,
                        peek.origin,
                        if peek.origin_snapshot.is_some() {
                            "PRESENT"
                        } else {
                            "ABSENT"
                        },
                        peek.is_opening
                    );
                }
                PeekMotion {
                    progress: eased_spring_out(growth_t),
                    card_visible,
                    opening: growing.then_some(growth_t),
                    plate,
                }
            }
            None => {
                self.peek_open_clock.stop();
                PeekMotion {
                    progress: 1.0,
                    card_visible: true,
                    opening: None,
                    plate: crate::ui_types::black(),
                }
            }
        }
    }

    /// Resolve `self.theme` for this frame and mirror it to child entities.
    fn resolve_frame_theme(
        &mut self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        draft_presentation: Option<&space_ftux::SpaceDraftPresentation>,
        reduce_motion: bool,
    ) {
        // The slide destination chooses the target theme. At rest an inert
        // exit snapshot still presents the draft while a requested space is
        // loading; Draft→Space starts blending only when the authoritative
        // active-space push arrives. Assigning
        // `self.theme` keeps every `&self.theme` render helper — including the
        // sidebar and rail through `theme_shared` — on the same resolved
        // tokens.
        let slide_now = self.state.borrow().space_slide;
        let target_draft = match slide_now {
            Some(slide) if slide.to == crate::state::SpaceSlideSurface::Space => None,
            _ => draft_presentation.map(|presentation| &presentation.draft),
        };
        let target_theme = resolved_frame_target_theme(spaces, active_space_id, target_draft);
        // Theme resolution priority is deliberate:
        //   1. LIVE SWIPE — finger-linear color travel.
        //   2. DISCRETE space_slide — eased Space↔Space or Space↔Draft travel.
        //   3. TARGET — presented draft, committed space, then dark fallback.
        // A draft presentation makes the swipe path inert, and opening one
        // tears down any live swipe through its one suppression gateway.
        let swipe_theme = self.swipe_theme_override();
        self.theme = if let Some(swiped) = swipe_theme {
            debug_assert!(
                draft_presentation.is_none(),
                "a presented draft must keep the continuous swipe path inert"
            );
            self.theme_travel = None;
            swiped
        } else {
            // Color that travels: while the sidebar slide is live, blend
            // the whole frame from the space we're leaving to the one we're
            // entering on the *same* eased clock the slide rides, so motion and
            // color arrive together. The from-theme is whatever was on screen
            // last frame, captured once per slide by its start Instant.
            match slide_now {
                Some(slide) => {
                    let started = slide.started;
                    let from = match &self.theme_travel {
                        Some((s, from)) if *s == started => from.clone(),
                        _ => {
                            // First frame of this slide: self.theme still holds
                            // the outgoing space's tokens — that's our "from".
                            let from = self.theme.clone();
                            self.theme_travel = Some((started, from.clone()));
                            from
                        }
                    };
                    let t = motion_progress(started, SPACE_SLIDE_MS, reduce_motion);
                    let eased = eased_out_cubic(t);
                    Theme::lerp(&from, &target_theme, eased)
                }
                None => {
                    self.theme_travel = None;
                    target_theme
                }
            }
        };
        // Mirror the resolved tokens into the shared cell for child entities
        // (borrow scoped to this statement — nothing may dispatch under it).
        *self.theme_shared.borrow_mut() = self.theme.clone();
        // Keep the native behind-window blur luminance clamp & visibility in
        // lockstep with the live interpolated frame theme (swipes, rail slides,
        // theme edits) so color travel is continuous all the way to 1.0 with
        // zero snap on finger release.
        let translucency = self.theme.translucency.clamp(0.0, 1.0);
        let light_weight = self.theme.backdrop_lightness.clamp(0.0, 1.0);
        let quantized = (
            (translucency * 1000.0).round() as u16,
            (light_weight * 1000.0).round() as u16,
        );
        if self.last_theme_backdrop != Some(quantized) {
            self.last_theme_backdrop = Some(quantized);
            self.emit(HostEvent::ThemeBackdrop {
                translucency,
                light_weight,
            });
        }
    }

    /// Deliver the Peek presentation report when a fact changed.
    fn report_peek_presentation_frame(
        &mut self,
        peeks: Option<&PeekSnapshot>,
        peek_recede: f32,
        peek_motion: &PeekMotion,
        closing: bool,
    ) {
        let peek_progress = peek_motion.progress;
        let presentation = crate::state::PeekPresentationReport {
            recede: peek_recede,
            scrim_argb: scrim_argb(&self.theme, peek_recede),
            presented: peeks.map(|peek| {
                let (settled, chrome) = {
                    let state = self.state.borrow();
                    (state.peek_card_rect(), state.peek_chrome_height())
                };
                peek_presented_rect(peek.origin, settled, chrome, peek_progress)
            }),
            // Reported whether or not a snapshot exists: the host's layer
            // has its own copy (or none) and applies the alpha to it.
            snapshot_alpha: peek_snapshot_alpha(peek_motion.opening),
            // The plate under the page / the fading snapshot, this frame's
            // value of the one function the overlay paints from too.
            plate_argb: hsla_to_argb(peek_motion.plate),
        };
        if closing
            && let Some(presented) = presentation.presented
            && frame_stats::enabled()
        {
            let settled = self.state.borrow().peek_card_rect();
            let card = peeks.map(|peek| peek_growth_rect(peek.origin, settled, peek_progress));
            log::info!(
                "peek melt frame: progress {peek_progress:.3} card {card:?} presented {presented:?}"
            );
        }
        if self.last_presentation != Some(presentation)
            && WindowState::report_peek_presentation(&self.state, presentation)
        {
            self.last_presentation = Some(presentation);
        }
    }

    /// Send the keyboard claim when it changed.
    fn update_keyboard_claim(&mut self) {
        let keys = KeySurfaces::read(self);
        let claimed = self.visible_onboarding().is_some()
            || keys.claims_keyboard()
            || self.folder_search_focused;
        let keyboard_only =
            self.visible_onboarding().is_none()
                && ((self.folder_search_focused && !keys.claims_keyboard())
                    || (keys.downloads_only()
                        && self.state.borrow().library.as_ref().is_some_and(|lib| {
                            lib.section != crate::state::LibrarySection::Spaces
                        })));
        if let Some(event) = self.keyboard_claim.update(claimed, keyboard_only) {
            self.emit(event);
        }
    }

    /// Write this frame's window-drag zone gate and geometry.
    fn write_drag_zone_gate(
        &self,
        layout: SidebarLayout,
        slide_live: bool,
        draft_open: bool,
        peek_inert: bool,
        viewport: (f32, f32),
    ) {
        let (state_terms_ok, resizing) = {
            let s = self.state.borrow();
            (s.editor.is_none(), s.sidebar_resizing)
        };
        let palette_open = self.palette.is_open();
        let theme_open = self.theme_picker.is_open();
        let profile_creation_open = self.profile_creation.borrow().is_open();
        let swipe_none = self.swipe_ui.borrow().is_none();
        let sidebar_sup = self.sidebar.drag_zone_suppressed();
        let overview_visible = self.spaces_overview.is_visible();
        let zones_enabled = self.visible_onboarding().is_none()
            && state_terms_ok
            && !resizing
            && !layout.library_open
            && !overview_visible
            && !slide_live
            && !self.transient_ui_open()
            && !self
                .state
                .borrow()
                .translation_panel
                .as_ref()
                .is_some_and(|p| p.visible)
            && !palette_open
            && !theme_open
            && space_ftux::ftux_allows_drag_zones(draft_open, profile_creation_open)
            && swipe_none
            && !sidebar_sup
            && peek_inert;
        let mut dz = self.drag_regions.borrow_mut();
        if dz.enabled != zones_enabled {
            // Names the term holding the gate. RUST_LOG=debug.
            log::debug!(
                "drag zones gate -> {}: state_ok={} resize={} lib={} \
                 slide={} transient={} palette={} \
                 theme={} draft={} profile={} swipeNone={} \
                 sidebarSup={} peekInert={}",
                zones_enabled,
                state_terms_ok,
                resizing,
                layout.library_open,
                slide_live,
                self.transient_ui_open(),
                palette_open,
                theme_open,
                draft_open,
                profile_creation_open,
                swipe_none,
                sidebar_sup,
                peek_inert,
            );
        }
        dz.enabled = zones_enabled;
        dz.window = viewport;
        dz.sidebar_width = f32::from(layout.width);
        dz.sidebar_expanded = !layout.hidden && !layout.collapsed && !layout.animating;
        dz.edge_strip = !layout.library_open
            && ((layout.collapsed && !layout.animating)
                || (layout.autohide && !layout.peek && !layout.collapsed));
        if layout.collapsed {
            // The toggle button is not built while collapsed; a paint
            // probe cannot clear itself.
            dz.toggle_button = None;
        }
    }

    /// Landing's arrival clock: stamped on the edge into the empty state,
    /// running until the field settles.
    fn sync_landing_arrival(&mut self, empty_state: bool, draft_open: bool) {
        if empty_state && !self.prev_empty_state {
            self.landing_clock.stamp();
        }
        self.prev_empty_state = empty_state;
        if empty_state && !draft_open && self.landing_clock.progress(LANDING_ARRIVAL_MS) < 1.0 {
            self.landing_clock.ensure_running();
        } else {
            self.landing_clock.stop();
        }
    }

    /// The icon picker's target is WindowState's; its motion follows it,
    /// and it leaves showing the target it had.
    fn sync_icon_picker(&mut self) {
        let icon_target = self.state.borrow().icon_picker_target().cloned();
        let picker = &mut self.icon_picker;
        picker.presence.set(icon_target.is_some());
        if icon_target.is_some() {
            picker.shown = icon_target;
        }
        if !picker.presence.is_mounted() {
            picker.shown = None;
        }
    }
}

/// Resolve the steady presentation target for the frame. Draft state is a
/// per-window projection and therefore wins without touching the active space's
/// stored theme or involving the host.
fn resolved_frame_target_theme(
    spaces: &[crate::state::Space],
    active_space_id: Option<uuid::Uuid>,
    draft: Option<&space_ftux::SpaceDraft>,
) -> Theme {
    draft
        .map(|draft| Theme::resolve(&draft.theme))
        .or_else(|| {
            spaces
                .iter()
                .find(|space| Some(space.id) == active_space_id)
                .map(|space| Theme::resolve(&space.theme))
        })
        .unwrap_or_else(Theme::default_dark)
}

/// The one paint authority for the complete [URL strip][content] page card.
/// Real pages are opaque; Landing and the new-space draft use the resolved
/// space material byte-for-byte, including its glass alpha. Both the top-bar
/// cap and the painted island call this function, so their material cannot
/// drift.
#[derive(Clone, Copy, Debug)]
pub(super) enum PageCardSurface {
    Web(Option<crate::ui_types::Hsla>),
    Glass,
}

pub(super) fn page_card_surface(theme: &Theme, surface: PageCardSurface) -> crate::ui_types::Hsla {
    match surface {
        PageCardSurface::Web(page_color) => page_color.unwrap_or(theme.viewport_top_bg).alpha(1.0),
        // The page card is a PLATE lighter than the sidebar (theme * 0.90 +
        // white * 0.10), and the separation falls out of that difference. With
        // the sidebar's own colour an empty page would have no visible
        // boundary.
        PageCardSurface::Glass => theme.page_plate(),
    }
}

/// Whether the sidebar is put away: collapsed once its width ease is done, or
/// auto-hidden and not peeked.
pub(crate) fn sidebar_put_away(
    collapsed: bool,
    animating: bool,
    autohide: bool,
    peek: bool,
) -> bool {
    !animating && (collapsed || (autohide && !peek))
}

fn format_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    url::Url::parse(url)
        .ok()
        .map(|parsed| {
            let host = parsed.host_str().unwrap_or("");
            host.strip_prefix("www.").unwrap_or(host).to_string()
        })
        .unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod draft_presentation_tests {
    use super::{
        PageCardSurface, page_card_surface, resolved_frame_target_theme,
        space_ftux::SpaceDraftController,
    };
    use crate::state::{ProfileOption, Space};
    use crate::theme::{Appearance, SpaceTheme, Theme};

    fn active_space(theme: SpaceTheme) -> Space {
        Space {
            host_bound: true,
            id: uuid::Uuid::new_v4(),
            name: "Committed".into(),
            icon: "phosphor:house".into(),
            profile_id: "Default".into(),
            theme,
        }
    }

    fn profile() -> ProfileOption {
        ProfileOption {
            key: "Default".into(),
            name: "Default".into(),
        }
    }

    #[test]
    fn open_edit_and_discard_project_draft_then_exact_active_theme() {
        let active_theme = SpaceTheme {
            seed_colors: vec![crate::theme::hsla_from_rgba_u32(0x17345fff).unwrap()],
            grain: 0.25,
            ..SpaceTheme::default()
        };
        let space = active_space(active_theme);
        let spaces = vec![space.clone()];
        let active_resolved = Theme::resolve(&space.theme);

        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:briefcase".into());
        controller.edit(|draft| {
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0xd9822bff).unwrap()];
            draft.theme.appearance = Appearance::Light;
            draft.theme.translucency = 0.15;
        });
        let first_draft = Theme::resolve(&controller.draft().unwrap().theme);
        let first_presented =
            resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_eq!(first_presented.frame_stops, first_draft.frame_stops);
        assert_eq!(first_presented.text_primary, first_draft.text_primary);
        assert_ne!(first_presented.frame_base, active_resolved.frame_base);

        controller.edit(|draft| {
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0x4e2b8fff).unwrap()];
            draft.theme.appearance = Appearance::Dark;
            draft.theme.translucency = 0.82;
        });
        let edited = resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_ne!(edited.frame_base, first_presented.frame_base);
        assert_ne!(edited.text_primary, first_presented.text_primary);
        assert_ne!(edited.translucency, first_presented.translucency);

        controller.discard();
        let restored = resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_eq!(restored.frame_stops, active_resolved.frame_stops);
        assert_eq!(restored.frame_base, active_resolved.frame_base);
        assert_eq!(restored.text_primary, active_resolved.text_primary);
        assert_eq!(restored.text_secondary, active_resolved.text_secondary);
        assert_eq!(restored.accent, active_resolved.accent);
        assert_eq!(restored.translucency, active_resolved.translucency);
    }

    #[test]
    fn landing_wears_the_resolved_space_glass_plate_at_ruled_levels() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:books".into());
        for appearance in [Appearance::Dark, Appearance::Light] {
            for glass in [0.0, 0.37, 1.0] {
                controller.edit(|draft| {
                    draft.theme.seed_colors =
                        vec![crate::theme::hsla_from_rgba_u32(0x287a65ff).unwrap()];
                    draft.theme.appearance = appearance;
                    draft.theme.translucency = glass;
                });
                let resolved = Theme::resolve(&controller.draft().unwrap().theme);
                let island = page_card_surface(&resolved, PageCardSurface::Glass);
                // The card is the PLATE, deliberately not frame_base: with the
                // same colour an empty page would have no visible boundary
                // against the sidebar.
                assert_ne!(island, resolved.frame_base);
                assert_eq!(island, resolved.page_plate());
                assert!(
                    crate::oklch::Oklch::from_hsla(island).l
                        > crate::oklch::Oklch::from_hsla(resolved.frame_base).l,
                    "{appearance:?} at glass {glass}: plate must be lighter than the frame"
                );
                // The card still lets the desktop through.
                assert!(
                    (island.a - (1.0 - 0.82 * glass)).abs() < 1e-6,
                    "{appearance:?} at glass {glass}: plate must keep the Glass alpha"
                );
            }
        }
    }
}
