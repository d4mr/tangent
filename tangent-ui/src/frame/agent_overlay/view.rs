//! The agent overlay as a GPUI layer.

use gpui::{Div, ParentElement, Styled, div, px};

use super::{AgentOverlayPaint, Mark, OUTLINE_RADIUS};
use crate::state::WindowState;
use crate::theme::Theme;

fn mark(m: &Mark) -> Div {
    let (x, y, w, h) = m.rect;
    let div = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .bg(m.fill)
        .border(px(m.width))
        .border_color(m.border);
    if m.pill { div.rounded_full() } else { div.rounded(px(OUTLINE_RADIUS)) }
}

/// The layer for one window: empty unless the tab it displays is driven.
pub(crate) fn layer(state: &WindowState, theme: &Theme) -> Div {
    host_layer(&AgentOverlayPaint::capture(state, theme))
}

/// The GPUI layer for `paint`.
fn host_layer(paint: &AgentOverlayPaint) -> Div {
    let layer = div().absolute().inset_0();
    let Some((x, y, w, h)) = paint.page else {
        return layer;
    };
    // Clip to the page: a box the agent scrolled half out of view must not
    // paint over the chrome.
    let clip = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).overflow_hidden();
    layer.child(clip.children(paint.marks.iter().map(mark)))
}
