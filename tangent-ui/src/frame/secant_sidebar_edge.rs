//! The sidebar's window edge: the resize handle, and the auto-hide reveal and
//! retract.
//!
//! The width and the peek are [`WindowState`]'s, written through the frame's
//! gateways ([`SidebarResize`], `set_sidebar_peek`). The handle takes the
//! press; the overlay's root tracks the drag and the edge at the window's level
//! ([`super::secant_sidebar::Host::track_sidebar_edge`]).

use std::rc::Rc;

use secant::prelude::*;

use super::secant_sidebar::{Host, RootRequest};
use crate::state::WindowState;

/// The handle's key.
pub(crate) const HANDLE: &str = "sidebar-resize-handle";
/// The strip straddling the island's left edge, 6 points each side: the
/// width the host's resize zone claims.
const HANDLE_WIDTH: f32 = 12.0;
/// The hidden sidebar's reveal strip down the window's left edge.
const PEEK_ZONE: f32 = 8.0;
/// A peeked sidebar retracts as the pointer nears its right edge.
const RETRACT_INSET: f32 = 6.0;

/// One step of a sidebar resize.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SidebarResize {
    /// Taken hold of at this window x.
    Begin(f32),
    Move(f32),
    End,
}

/// The edge as the window's state has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct EdgeModel {
    /// The width the content reserves.
    pub width: f32,
    /// The persisted width a peeked sidebar lays out at.
    pub real_width: f32,
    /// The handle shows: not collapsed, not mid-animation.
    pub handle: bool,
    pub autohide: bool,
    pub peek: bool,
}

impl EdgeModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        Self {
            width: state.effective_sidebar_width().into(),
            real_width: state.sidebar_width.into(),
            // A Peek's card lies over the window and its bar over the handle's
            // path: nothing behind the card is dragged while it shows.
            handle: state.peek.is_none()
                && !state.sidebar_collapsed
                && !(state.sidebar_autohide && !state.sidebar_peek)
                && state.sidebar_transition_width.is_none(),
            autohide: state.sidebar_autohide,
            peek: state.sidebar_peek,
        }
    }

    /// What a pointer move to `x` asks of the peek, if anything.
    pub(super) fn peek_wanted(&self, x: f32) -> Option<bool> {
        if !self.autohide {
            None
        } else if !self.peek {
            (x < PEEK_ZONE).then_some(true)
        } else {
            (x >= self.real_width - RETRACT_INSET).then_some(false)
        }
    }
}

/// The handle, keyed so it holds its place while it is hidden.
pub(crate) fn element(model: &EdgeModel, host: &Rc<Host>) -> El {
    let handle = el().key(HANDLE);
    if !model.handle {
        return handle;
    }
    let begin = host.clone();
    let sidebar_edge = model.width;
    handle
        .left(model.width - HANDLE_WIDTH / 2.0)
        .top(0.0)
        .width(HANDLE_WIDTH)
        .fill_height()
        .cursor(Cursor::ResizeColumn)
        // Taken as the button goes down, the release left alone: the drag is
        // tracked at the window's level.
        .on_press_down(|_| {})
        .on_pointer_down(move |_, p| {
            if p.button == secant::Button::Primary {
                begin.request(RootRequest::SidebarResize(SidebarResize::Begin(p.x)));
            }
        })
        // The strip is the left button's: a right press is left to what is
        // under it, the sidebar on this side of its edge.
        .on_context_menu(move |act, p| {
            if p.x < sidebar_edge {
                act.focus_key(secant_kit::chrome::SIDEBAR_NAV);
            }
        })
        .menu_press(MenuPress::Through)
}
