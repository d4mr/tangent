//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::host_event::HostEvent;

/// The Landing page's first-class new-tab field. This deliberately does not
/// reuse [`palette::PaletteState`]: focusing it must never make the modal
/// palette open (or suppress window-drag zones), but it does reuse the
/// palette's keyboard-claim path and the exact new-tab navigation event.
pub(super) struct LandingState {
    bridge: HostBridge,
    input: String,
    focused: bool,
    /// How many fresh fields Cmd+T asked for: a chrome drawing the field
    /// focuses its own afresh on each.
    fresh: u64,
}

impl LandingState {
    pub(super) fn new(bridge: HostBridge) -> Self {
        Self { bridge, input: String::new(), focused: false, fresh: 0 }
    }

    pub(super) fn is_focused(&self) -> bool {
        self.focused
    }

    /// Cmd+T while Landing is visible focuses a fresh inline new-tab field.
    pub(super) fn focus_fresh(&mut self) {
        self.input.clear();
        self.fresh += 1;
    }

    /// Escape, an outside click, or Landing disappearing: the field stops
    /// claiming keys now.
    pub(super) fn release_focus(&mut self) {
        self.focused = false;
    }

    fn submit(&mut self) {
        if self.input.is_empty() {
            return;
        }
        // Exact PaletteMode::NewTab submit contract. HostEvent delivery is
        // deferred FIFO, so no RefCell borrow spans the host's navigation.
        self.bridge.emit(HostEvent::Navigate {
            target: "new_tab",
            input: self.input.clone(),
        });
        self.release_focus();
    }
}

/// The Secant field reads and works this state: it stays the authority on
/// the field's focus (the keyboard claim) and on what a submit does.
impl LandingState {
    pub(super) fn fresh(&self) -> u64 {
        self.fresh
    }

    /// The chrome's field took or let go the keyboard.
    pub(super) fn focused_in_chrome(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Enter in the chrome's field, with what it holds.
    pub(super) fn submit_from_chrome(&mut self, input: String) {
        self.input = input;
        self.submit();
    }
}

impl BrowserFrame {
    /// The existing empty-state FFI setter calls this when Landing disappears,
    /// covering non-submit transitions (favorite activation, space switch,
    /// external tab creation) so a hidden input can never retain key routing.
    pub(crate) fn release_landing_input(&mut self) {
        self.landing_input.release_focus();
    }

    /// The empty-state Landing: a greeting and the new-tab field on the
    /// space's own plate, nothing else. Favorites already live in the
    /// sidebar's grid, so the page never repeats them; no kicker repeats
    /// the space name, no copy explains the page. The pair sits on the
    /// optical centre (two fifths down).
    ///
    /// Arrival: the greeting, then the field 30 ms later, each rising 8 pt
    /// and fading in on the house ease-out, home inside the frame's 400 ms
    /// landing clock.
    /// The greeting's and the field's arrivals, each `0..=1` eased.
    fn landing_arrivals(&self) -> (f32, f32) {
        let elapsed_ms = self.landing_clock.elapsed_ms().unwrap_or(f32::INFINITY);
        let arrival = |delay_ms: f32| {
            eased_out_cubic(((elapsed_ms - delay_ms) / LANDING_ARRIVAL_MS).clamp(0.0, 1.0))
        };
        (arrival(0.0), arrival(LANDING_STAGGER_MS))
    }

    /// Landing as a chrome draws it, while it shows (the space empty, no
    /// draft): what `render_landing` shows and the field's state.
    pub(crate) fn landing_projection(&self) -> Option<LandingProjection> {
        let (empty, hour) = {
            let state = self.state.borrow();
            (state.empty_state, state.local_hour)
        };
        if !empty || self.space_draft.borrow().is_presented() {
            return None;
        }
        let (greeting, field) = self.landing_arrivals();
        let input = &self.landing_input;
        Some(LandingProjection {
            greeting: greeting_for_hour(hour),
            arrival: [greeting, field],
            fresh: input.fresh(),
            focused: input.is_focused(),
        })
    }

    /// The chrome's Landing field took or let go the keyboard.
    pub(crate) fn landing_focused_in_chrome(&mut self, focused: bool) {
        self.landing_input.focused_in_chrome(focused);
    }

    /// Enter in the chrome's Landing field.
    pub(crate) fn landing_submit_from_chrome(&mut self, input: String) {
        self.landing_input.submit_from_chrome(input);
    }

}

/// Landing as a chrome draws it ([`BrowserFrame::landing_projection`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingProjection {
    pub greeting: &'static str,
    /// The greeting's and the field's arrivals, eased `0..=1`.
    pub arrival: [f32; 2],
    /// How many fresh fields Cmd+T asked for.
    pub fresh: u64,
    /// The field holds the keyboard.
    pub focused: bool,
}

/// One stratum's arrival: rise and fade, ms.
const LANDING_ARRIVAL_MS: f32 = 220.0;
/// The gap between the greeting's and the field's arrivals, ms.
const LANDING_STAGGER_MS: f32 = 30.0;

/// Time-aware greeting for the empty-state Landing. Chrome copy, not user
/// data — no name, no punctuation. Out-of-range (unset = 255) → evening, the
/// widest plausible band.
fn greeting_for_hour(hour: u8) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        22..=23 | 0..=4 => "Late night",
        _ => "Good evening",
    }
}
