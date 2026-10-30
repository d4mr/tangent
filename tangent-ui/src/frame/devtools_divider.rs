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

use super::*;
use super::surfaces::card_probe;
use crate::devtools_dock::{DividerDrag, DockCause, DockSide};

impl BrowserFrame {
    fn begin_divider_drag(
        &mut self,
        pane: usize,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            let layout = state.page_layout()[pane];
            if state.divider_drag.is_some() || layout.divider().is_none() {
                return;
            }
            // Start from what is shown, not the stored extent: a pane that
            // clamped it would otherwise jump on the first step.
            let (origin, shown) = if layout.is_column() {
                (position.x.into(), layout.devtools_w)
            } else {
                (position.y.into(), layout.devtools_h)
            };
            state.divider_drag = Some(DividerDrag {
                pane,
                side: state.devtools_dock.side,
                origin,
                start_extent: shown as f32,
                span: layout.span(),
            });
        }
        cx.notify();
    }

    pub(super) fn update_divider_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let next = {
            let state = self.state.borrow();
            let Some(drag) = state.divider_drag else {
                return;
            };
            let along = if drag.side.is_column() {
                position.x
            } else {
                position.y
            };
            state
                .devtools_dock
                .with_extent(drag.extent_at(along.into()))
        };
        // No borrow is held: the gateway reports geometry, which re-enters
        // the host.
        if WindowState::commit_devtools_dock(&self.state, DockCause::DragStep, next) {
            cx.notify();
        }
    }

    pub(super) fn end_divider_drag(&mut self, cx: &mut Context<Self>) {
        let dock = self.state.borrow().devtools_dock;
        WindowState::commit_devtools_dock(&self.state, DockCause::DragEnd, dock);
        cx.notify();
    }

    /// One divider per pane with DevTools docked, over the gap the pane
    /// layout leaves: a grip that brightens under the pointer and while
    /// dragged. Right-click asks the host for the native dock menu. Mounted
    /// before the surfaces layer, whose claims assembler collects its probes.
    pub(super) fn render_devtools_dividers(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (panes, dragging) = {
            let state = self.state.borrow();
            (state.page_layout(), state.divider_drag.map(|drag| drag.pane))
        };
        let theme = &self.theme;
        let mut layer = div().absolute().inset_0();
        for (pane, layout) in panes.iter().enumerate() {
            let Some((x, y, w, h)) = layout.divider() else {
                continue;
            };
            let group = if pane == 0 {
                "devtools-divider-0"
            } else {
                "devtools-divider-1"
            };
            let column = layout.is_column();
            let (grip_w, grip_h) = if column {
                (px(4.0), px(36.0))
            } else {
                (px(36.0), px(4.0))
            };
            let grip = div()
                .w(grip_w)
                .h(grip_h)
                .rounded_full()
                .bg(if dragging == Some(pane) {
                    theme.text_muted
                } else {
                    theme.border_strong
                })
                .group_hover(group, |style| style.bg(theme.text_muted));
            let divider = div()
                .id(("devtools-divider", pane))
                .group(group)
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(w as f32))
                .h(px(h as f32))
                .flex()
                .items_center()
                .justify_center()
                .map(|divider| {
                    if column {
                        divider.cursor_col_resize()
                    } else {
                        divider.cursor_row_resize()
                    }
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_divider_drag(pane, event.position, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let side: DockSide = this.state.borrow().devtools_dock.side;
                        this.emit(HostEvent::DevtoolsDockMenu {
                            pane: pane as u32,
                            side,
                        });
                    }),
                )
                .child(card_probe(self.surfaces_ui.clone()))
                .child(grip);
            layer = layer.child(divider);
        }
        layer
    }
}
