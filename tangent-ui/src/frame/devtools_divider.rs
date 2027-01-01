//! The docked DevTools divider (`crate::devtools_dock`): the chrome's own
//! element in the gap between a page and its DevTools, so a drag tracks the
//! pointer at display rate and never waits on either renderer. The page and
//! DevTools follow at whatever rate their renderers reflow.
//!
//! The press reaches the chrome because each divider is an input claim: the
//! host claims what the chrome painted (the surfaces' InputClaims), so anything
//! drawn over the gap (an overview, a card) takes it instead. The chrome sets
//! the resize cursor. Moves and releases are tracked by the root's window-level
//! listeners (frame.rs): a move with the button up, or any release, ends the
//! drag, and a layout change that invalidates it ends it at the delivery
//! (`WindowState::deliver_viewport_geometry`).

/// What assistive technology calls the dividers' layer, and each divider.
pub(super) const DIVIDERS_LABEL: &str = "DevTools dividers";

pub(super) fn divider_label(pane: usize) -> &'static str {
    if pane == 0 {
        "Resize DevTools"
    } else {
        "Resize second pane's DevTools"
    }
}
