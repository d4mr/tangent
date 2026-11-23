//! The DevTools dividers as GPUI elements.

use super::super::surfaces::card_probe;
use super::super::*;
use super::{DIVIDERS_LABEL, divider_label};
use crate::devtools_dock::DockSide;

impl BrowserFrame {
    fn begin_divider_drag(
        &mut self,
        pane: usize,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow_mut().begin_divider_drag(pane, position.x.into(), position.y.into()) {
            cx.notify();
        }
    }

    pub(in crate::frame) fn update_divider_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if WindowState::step_divider_drag(&self.state, position.x.into(), position.y.into()) {
            cx.notify();
        }
    }

    pub(in crate::frame) fn end_divider_drag(&mut self, cx: &mut Context<Self>) {
        WindowState::end_divider_drag(&self.state);
        cx.notify();
    }

    /// One divider per pane with DevTools docked, over the gap the pane
    /// layout leaves: a grip that brightens under the pointer and while
    /// dragged. Right-click asks the host for the native dock menu. Mounted
    /// before the surfaces layer, whose claims assembler collects its probes.
    pub(in crate::frame) fn render_devtools_dividers(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (panes, dragging) = {
            let state = self.state.borrow();
            (state.page_layout(), state.divider_drag.map(|drag| drag.pane))
        };
        let theme = &self.theme;
        // Named only while it holds a divider: an empty group is noise to a
        // screen reader.
        let any = panes.iter().any(|layout| layout.divider().is_some());
        let mut layer = div()
            .id("devtools-dividers")
            .absolute()
            .inset_0()
            .when(any, |layer| layer.role(gpui::Role::Group).aria_label(DIVIDERS_LABEL));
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
                .role(gpui::Role::Splitter)
                .aria_label(divider_label(pane))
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
