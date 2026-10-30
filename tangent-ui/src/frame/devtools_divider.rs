//! The docked DevTools divider (`crate::devtools_dock`): the chrome's own
//! element in the gap between a page and its DevTools, so a drag tracks the
//! pointer at display rate and never waits on either renderer. The page and
//! DevTools follow at whatever rate their renderers reflow.
//!
//! The press reaches GPUI because the host claims the divider rect it is
//! told about (the pane layout's divider) in its NSView hit test, with a
//! resize cursor rect; the rest of the gesture follows the press natively.
//! Moves and releases are tracked by the root's window-level listeners
//! (frame.rs), guarded on `divider_drag`, like the sidebar resize.

use super::*;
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
            let dock = state.devtools_dock;
            let (origin, span) = if dock.side.is_column() {
                (
                    position.x.into(),
                    layout.page_w + layout.divider_w + layout.devtools_w,
                )
            } else {
                (
                    position.y.into(),
                    layout.page_h + layout.divider_h + layout.devtools_h,
                )
            };
            // Start from what is shown, not the stored extent: a pane that
            // clamped it would otherwise jump on the first step.
            let shown = if dock.side.is_column() {
                layout.devtools_w
            } else {
                layout.devtools_h
            };
            state.divider_drag = Some(DividerDrag {
                pane,
                side: dock.side,
                origin,
                start_extent: shown as f32,
                span,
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
    /// dragged. Right-click asks the host for the native dock menu.
    pub(super) fn render_devtools_dividers(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (panes, side, dragging) = {
            let state = self.state.borrow();
            (
                state.page_layout(),
                state.devtools_dock.side,
                state.divider_drag.map(|drag| drag.pane),
            )
        };
        let theme = &self.theme;
        let mut layer = div().absolute().inset_0();
        for (pane, layout) in panes.iter().enumerate() {
            let Some((x, y, w, h)) = layout.divider() else {
                continue;
            };
            // One line per drawn divider frame while dragging: its cadence
            // is the divider's frame rate.
            if dragging == Some(pane) && crate::embedded_window::frame_stats::enabled() {
                let at_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0.0, |since| since.as_secs_f64() * 1000.0);
                log::info!("divider frame: pane {pane} at {x},{y} t {at_ms:.1}");
            }
            let group = if pane == 0 {
                "devtools-divider-0"
            } else {
                "devtools-divider-1"
            };
            let column = side.is_column();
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
                .child(grip);
            layer = layer.child(divider);
        }
        layer
    }
}
