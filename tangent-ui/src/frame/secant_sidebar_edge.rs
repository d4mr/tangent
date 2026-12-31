//! The sidebar's window edge: the resize handle, and the collapsed sidebar's
//! hover peek reveal and retract.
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
    /// The sidebar's on-screen width.
    pub width: f32,
    /// The persisted width a peeked sidebar lays out at.
    pub real_width: f32,
    /// The handle shows: expanded and not mid-animation.
    pub handle: bool,
    /// Collapsed and settled: hovering the left edge peeks the sidebar.
    pub collapsed: bool,
    pub peek: bool,
}

impl EdgeModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        Self {
            width: state.sidebar_visual_width().into(),
            real_width: state.sidebar_width.into(),
            handle: (!state.sidebar_collapsed || state.sidebar_peeking())
                && state.sidebar_transition_width.is_none(),
            collapsed: state.sidebar_collapsed
                && state.library.is_none()
                && state.sidebar_transition_width.is_none()
                && state.tangent_settings_pane().is_none(),
            peek: state.sidebar_peek,
        }
    }

    /// What a pointer move to `x` asks of the peek, if anything.
    pub(super) fn peek_wanted(&self, x: f32) -> Option<bool> {
        if !self.collapsed {
            None
        } else if !self.peek {
            (x < PEEK_ZONE).then_some(true)
        } else if self.handle {
            // The visible resize handle lives on the right edge: let the
            // pointer reach it instead of retracting before it can press.
            (x >= self.real_width).then_some(false)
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
