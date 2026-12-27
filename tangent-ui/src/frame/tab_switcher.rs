//! The Ctrl+Tab tab switcher: which card is selected while Control is held,
//! the carousel's entry and exit, and the two ways the selection moves —
//! repeated Ctrl+Tab / Ctrl+Shift+Tab and horizontal pointer movement.
//!
//! The ring is [`WindowState::tab_cycle`] (the tabs the sidebar shows, in its
//! order). Releasing Control or pressing a card commits through the same
//! `TabSelected` / `SavedTabActivated` host events a click on the sidebar
//! row sends; Escape closes without switching. Pointer movement ticks the
//! trackpad where the selection changes.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostBridge;
use super::anim::{self, Presence};
use crate::host_event::{HapticPattern, HostEvent};
use crate::state::{TabSwitcherCard, WindowState};
use uuid::Uuid;

/// How far the pointer travels across the carousel, in points, for one card.
pub(crate) const POINTER_STEP: f32 = 72.0;

/// What the overlay draws for the switcher. Present while the switcher is
/// open or still leaving; `opening` is the logical fact for input.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabSwitcherProjection {
    pub cards: Vec<TabSwitcherCard>,
    pub selected: usize,
    /// Presence visibility, eased `0..=1`: 1 fully open, 0 gone.
    pub visibility: f32,
    /// The switcher is open and takes input; false while it is leaving.
    pub opening: bool,
}

/// Where pointer movement started and the selection it anchored.
#[derive(Clone, Copy, Debug)]
struct PointerAnchor {
    x: f32,
    base: usize,
    steps: i32,
}

pub(crate) struct TabSwitcher {
    state: Rc<RefCell<WindowState>>,
    bridge: HostBridge,
    open: bool,
    presence: Presence,
    selected: usize,
    pointer: Option<PointerAnchor>,
}

impl TabSwitcher {
    pub(super) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Self {
        Self {
            state,
            bridge,
            open: false,
            presence: Presence::default(),
            selected: 0,
            pointer: None,
        }
    }

    /// The switcher takes input now.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Still moving, or open and watching for Control's release.
    pub(super) fn is_moving(&self) -> bool {
        self.open || self.presence.is_moving()
    }

    fn space(&self) -> Option<Uuid> {
        self.state.borrow().active_space_id
    }

    fn ring_len(&self) -> usize {
        let Some(space) = self.space() else { return 0 };
        self.state.borrow().tab_cycle(space).len()
    }

    /// Ctrl+Tab (`forward`) or Ctrl+Shift+Tab. Closed, it opens on the ring
    /// entry next to the shown tab, so a quick tap still switches; open, it
    /// steps the selection, wrapping at both ends.
    pub(super) fn cycle(&mut self, forward: bool) {
        let Some(space) = self.space() else { return };
        let state = self.state.borrow();
        let len = state.tab_cycle(space).len();
        if len < 2 {
            return;
        }
        if self.open {
            let at = self.selected % len;
            let next = if forward { (at + 1) % len } else { (at + len - 1) % len };
            drop(state);
            self.select(next, false);
            return;
        }
        let start = match state.tab_cycle_position(space) {
            Some(at) if forward => (at + 1) % len,
            Some(at) => (at + len - 1) % len,
            // From Landing: forward starts at the first entry, back at the last.
            None if forward => 0,
            None => len - 1,
        };
        drop(state);
        self.selected = start;
        self.open = true;
        self.pointer = None;
        self.presence.set(true);
        self.bridge.emit(HostEvent::TabSwitcher { open: true });
    }

    /// The pointer moved across the carousel at window point `x`. The first
    /// move anchors the selection; each [`POINTER_STEP`] of horizontal travel
    /// steps one card, wrapping.
    pub(super) fn pointer_moved(&mut self, x: f32) {
        if !self.open {
            return;
        }
        let Some(anchor) = &mut self.pointer else {
            self.pointer = Some(PointerAnchor { x, base: self.selected, steps: 0 });
            return;
        };
        let steps = ((x - anchor.x) / POINTER_STEP).round() as i32;
        if steps == anchor.steps {
            return;
        }
        anchor.steps = steps;
        let base = anchor.base as i32;
        let len = self.ring_len();
        if len == 0 {
            return;
        }
        let target = (base + steps).rem_euclid(len as i32) as usize;
        self.select(target, true);
    }

    /// A press on card `index`: selects it and commits.
    pub(super) fn click(&mut self, index: usize) {
        if !self.open || index >= self.ring_len() {
            return;
        }
        self.select(index, false);
        self.commit();
    }

    fn select(&mut self, index: usize, haptic: bool) {
        if index == self.selected {
            return;
        }
        self.selected = index;
        if haptic {
            self.bridge.emit(HostEvent::Haptic { pattern: HapticPattern::Alignment });
        }
    }

    /// Control was released: switch to the selected card.
    pub(super) fn commit(&mut self) {
        if !self.open {
            return;
        }
        self.close();
        let Some(space) = self.space() else { return };
        let event = self.state.borrow().tab_cycle_selection_at(space, self.selected);
        if let Some(event) = event {
            self.bridge.emit(event);
        }
    }

    /// Escape: close without switching.
    pub(super) fn cancel(&mut self) {
        if !self.open {
            return;
        }
        self.close();
    }

    fn close(&mut self) {
        self.open = false;
        self.pointer = None;
        self.presence.set(false);
        self.bridge.emit(HostEvent::TabSwitcher { open: false });
    }

    /// One host tick: an open switcher whose Control key is no longer down
    /// commits to the selection.
    pub(super) fn advance(&mut self) {
        if self.open && !ctrl_down_now() {
            self.commit();
        }
    }

    /// What the overlay draws, while open or still leaving.
    pub(super) fn projection(&self) -> Option<TabSwitcherProjection> {
        if !self.presence.is_mounted() {
            return None;
        }
        let space = self.space()?;
        let cards = self.state.borrow().tab_cycle_cards(space);
        if cards.is_empty() {
            return None;
        }
        let selected = self.selected % cards.len();
        Some(TabSwitcherProjection {
            cards,
            selected,
            visibility: self.presence.visibility(),
            opening: self.open,
        })
    }
}

/// Whether Control is physically down, read from AppKit's current modifier
/// flags. The switcher commits when this turns false, so releasing Control
/// is seen even though it is a modifier and arrives as no key event of its
/// own.
#[cfg(not(test))]
fn ctrl_down_now() -> bool {
    const NS_CONTROL: usize = 1 << 18;
    let flags: usize = unsafe { objc2::msg_send![objc2::class!(NSEvent), modifierFlags] };
    flags & NS_CONTROL != 0
}

#[cfg(test)]
thread_local! {
    /// Tests hold Control down unless they release it explicitly: there is
    /// no AppKit event stream behind a mounted frame.
    static CTRL_DOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

#[cfg(test)]
fn ctrl_down_now() -> bool {
    CTRL_DOWN.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn set_ctrl_down(down: bool) {
    CTRL_DOWN.with(|cell| cell.set(down));
}

/// The motion the switcher adds beyond the shared vocabulary: the card
/// springs ride Secant's own (`motion::SMOOTH`), and the carousel's presence
/// is [`anim::Presence`].
#[allow(dead_code)]
const _: () = assert!(anim::PANEL_EXIT_MS < anim::PANEL_ENTER_MS);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;
    use crate::frame::secant_sidebar::RootRequest;
    use crate::frame::{BrowserFrame, test_frame};
    use crate::state::{ProfileKey, SavedTab, SavedTarget, Tab, TabKey};

    fn seeded(tabs: usize, active: u128) -> (BrowserFrame, Rc<RefCell<WindowState>>) {
        let (mut frame, state) = test_frame::mount(|state| {
            state.tabs = (1..=tabs).map(test_frame::tab).collect();
            state.active_tab_id = Some(TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(active)));
        });
        frame.advance_unseen();
        test_frame::take_events();
        (frame, state)
    }

    fn selected_json(state: &Rc<RefCell<WindowState>>, index: usize) -> Option<String> {
        let space = state.borrow().active_space_id?;
        state.borrow().tab_cycle_selection_at(space, index).and_then(|event| event.to_json())
    }

    #[test]
    fn ctrl_tab_opens_on_the_next_tab_and_steps_both_ways_wrapping() {
        let (mut frame, state) = seeded(4, 2);
        frame.run_command(Command::NextTab);
        assert!(frame.tab_switcher.is_open());
        let projection = frame.root_facts().tab_switcher.expect("open");
        assert_eq!(projection.selected, 1, "tab 1 shows tab 2 next");
        assert_eq!(projection.cards.len(), 4);
        assert!(projection.cards[0].active);
        assert!(projection.opening);

        frame.run_command(Command::NextTab);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, 2);
        frame.run_command(Command::NextTab);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, 3);
        frame.run_command(Command::NextTab);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, 0, "wraps past the last");
        frame.run_command(Command::PreviousTab);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, 3);
        frame.run_command(Command::PreviousTab);
        frame.run_command(Command::PreviousTab);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, 1, "wraps below the first");

        // Releasing Control commits to the selected tab.
        frame.run_root_requests(vec![RootRequest::TabSwitcherCommit]);
        let events = test_frame::take_events();
        let want = selected_json(&state, 1).unwrap();
        assert!(events.iter().any(|line| line.contains(&want)), "{events:?}");
        assert!(!frame.tab_switcher.is_open());
    }

    #[test]
    fn escape_closes_without_switching() {
        let (mut frame, _state) = seeded(3, 1);
        frame.run_command(Command::NextTab);
        test_frame::take_events();
        frame.run_root_requests(vec![RootRequest::TabSwitcherCancel]);
        assert!(!frame.tab_switcher.is_open());
        let events = test_frame::take_events();
        assert!(!events.iter().any(|line| line.contains("tab_selected")), "{events:?}");
    }

    #[test]
    fn a_click_commits_the_card_it_lands_on() {
        let (mut frame, state) = seeded(3, 1);
        frame.run_command(Command::NextTab);
        test_frame::take_events();
        frame.run_root_requests(vec![RootRequest::TabSwitcherClick(2)]);
        let events = test_frame::take_events();
        let want = selected_json(&state, 2).unwrap();
        assert!(events.iter().any(|line| line.contains(&want)), "{events:?}");
    }

    #[test]
    fn moving_the_pointer_moves_the_selection_and_ticks_once_per_change() {
        let (mut frame, _state) = seeded(4, 2);
        frame.run_command(Command::NextTab);
        let start = frame.root_facts().tab_switcher.unwrap().selected;
        test_frame::take_events();
        // First move anchors without changing the selection.
        frame.run_root_requests(vec![RootRequest::TabSwitcherPointer(300.0)]);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, start);
        assert!(test_frame::take_events().is_empty());
        // Right by one step selects the next card, with one haptic tick.
        frame.run_root_requests(vec![RootRequest::TabSwitcherPointer(300.0 + POINTER_STEP)]);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, (start + 1) % 4);
        let events = test_frame::take_events();
        assert_eq!(events.iter().filter(|line| line.contains("haptic")).count(), 1, "{events:?}");
        assert!(events.iter().any(|line| line.contains("alignment")), "{events:?}");
        // A move inside the same slot changes nothing and ticks nothing.
        frame.run_root_requests(vec![RootRequest::TabSwitcherPointer(300.0 + POINTER_STEP + 12.0)]);
        assert!(test_frame::take_events().is_empty());
        // Left two steps wraps back past the start.
        frame.run_root_requests(vec![RootRequest::TabSwitcherPointer(300.0 - POINTER_STEP)]);
        assert_eq!(frame.root_facts().tab_switcher.unwrap().selected, (start + 3) % 4);
        assert_eq!(test_frame::take_events().iter().filter(|line| line.contains("haptic")).count(), 1);
    }

    #[test]
    fn saved_rows_are_cards_too_and_commit_to_their_own_target() {
        let (mut frame, state) = test_frame::mount(|state| {
            let space = test_frame::SPACE;
            state.tabs = vec![test_frame::tab(1), test_frame::tab(2)];
            state.active_tab_id = Some(TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(2)));
            // A favourite that is loaded: its live instance lives in the
            // favourites host with no space, and the row leads the ring.
            let mut favorite = SavedTab {
                target: SavedTarget::parse(ProfileKey::new("Default"), space, Uuid::from_u128(50)).unwrap(),
                title: "Mail".into(),
                url: "https://mail.example/".into(),
                favicon_png: None,
                tab_key: Some(TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(2))),
                is_favorite: true,
                favorite_index: 0,
                icon: String::new(),
                is_folder: false,
                depth: 0,
                has_peek: false,
                peek_is_loading: false,
                peek_favicon_png: None,
                split_layout: None,
                folder_open: true,
            };
            favorite.favorite_index = 0;
            state.saved_tabs = vec![favorite];
            state.tabs.push(Tab {
                space_id: Uuid::nil(),
                ..test_frame::tab(9)
            });
        });
        frame.advance_unseen();
        test_frame::take_events();
        frame.run_command(Command::NextTab);
        let projection = frame.root_facts().tab_switcher.unwrap();
        assert_eq!(projection.cards.len(), 2, "favorite, then the one Today tab");
        assert_eq!(projection.cards[0].title, "Mail");
        assert!(projection.cards[0].active);
        assert_eq!(projection.selected, 1);
        // Stepping back onto the favourite commits through its saved target.
        frame.run_command(Command::PreviousTab);
        frame.run_root_requests(vec![RootRequest::TabSwitcherCommit]);
        let events = test_frame::take_events();
        let space = test_frame::SPACE;
        let want = state
            .borrow()
            .saved_tabs
            .iter()
            .find(|row| row.space_id() == space && row.is_favorite)
            .map(|row| HostEvent::SavedTabActivated { target: row.target() }.to_json().unwrap())
            .expect("a favourite row");
        assert!(events.iter().any(|line| line.contains(&want)), "{events:?}");
    }

    #[test]
    fn one_tab_opens_nothing() {
        let (mut frame, _state) = seeded(1, 1);
        frame.run_command(Command::NextTab);
        assert!(!frame.tab_switcher.is_open());
        assert!(frame.root_facts().tab_switcher.is_none());
    }

    #[test]
    fn control_release_seen_on_a_tick_commits() {
        let (mut frame, _state) = seeded(3, 1);
        frame.run_command(Command::NextTab);
        assert!(frame.tab_switcher.is_open());
        set_ctrl_down(false);
        frame.advance_unseen();
        assert!(!frame.tab_switcher.is_open(), "the tick sees Control is up");
        set_ctrl_down(true);
        let events = test_frame::take_events();
        assert!(events.iter().any(|line| line.contains("tab_selected")), "{events:?}");
    }

    #[test]
    fn opening_and_closing_animate_with_presence() {
        let (mut frame, _state) = seeded(3, 1);
        let prior = anim::reduce_motion();
        anim::set_reduce_motion(false);
        frame.run_command(Command::NextTab);
        let opened = frame.root_facts().tab_switcher.expect("mounted at once");
        assert!(opened.opening);
        assert!(opened.visibility < 1.0, "the carousel eases in: {}", opened.visibility);
        std::thread::sleep(std::time::Duration::from_millis(anim::PANEL_ENTER_MS as u64 + 30));
        assert_eq!(frame.root_facts().tab_switcher.unwrap().visibility, 1.0);
        frame.run_root_requests(vec![RootRequest::TabSwitcherCancel]);
        let leaving = frame.root_facts().tab_switcher.expect("still drawn while it leaves");
        assert!(!leaving.opening, "leaving takes no input");
        assert!(leaving.visibility > 0.0 && leaving.visibility < 1.0);
        std::thread::sleep(std::time::Duration::from_millis(anim::PANEL_EXIT_MS as u64 + 30));
        assert!(frame.root_facts().tab_switcher.is_none());
        anim::set_reduce_motion(prior);
    }

    #[test]
    fn opening_the_switcher_claims_the_keyboard() {
        let (mut frame, _state) = seeded(3, 1);
        frame.advance_unseen();
        test_frame::take_events();
        frame.run_command(Command::NextTab);
        frame.advance_unseen();
        let claims: Vec<bool> = test_frame::take_events()
            .iter()
            .filter_map(|line| {
                let event: serde_json::Value = serde_json::from_str(line).ok()?;
                (event["type"] == "keyboard_claim_changed").then(|| event["claimed"].as_bool())?
            })
            .collect();
        assert_eq!(claims, [true], "Tab and Escape reach the chrome");
    }
}
