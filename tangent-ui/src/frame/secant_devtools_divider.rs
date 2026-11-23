//! The docked DevTools dividers: one grip in the gap between a page and its
//! DevTools, per pane with a panel docked.
//!
//! The split is [`WindowState`]'s: a press starts the drag through its one
//! gateway and the overlay's root tracks it at the window's level
//! ([`Host::track_divider_drag`]). The kit's `split_divider` is not used: it
//! keeps its own "held" flag, a second copy of the drag, and has no menu press.
//! Each divider's rect is claimed from the page, so the press reaches this
//! chrome.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;

use super::devtools_divider::{DIVIDERS_LABEL, divider_label};
use super::secant_host::paint;
use super::secant_sidebar::Host;
use crate::host_event::HostEvent;
use crate::state::WindowState;
use crate::theme::Theme;

/// One divider, as the pane layout places it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DividerModel {
    pub pane: usize,
    pub rect: (f32, f32, f32, f32),
    pub column: bool,
    pub dragging: bool,
    pub rest: Hsla,
    pub lit: Hsla,
}

/// The dividers the window's page layout has.
pub(crate) fn capture(state: &WindowState, theme: &Theme) -> Vec<DividerModel> {
    let dragging = state.divider_drag.map(|drag| drag.pane);
    state
        .page_layout()
        .iter()
        .enumerate()
        .filter_map(|(pane, layout)| {
            let (x, y, w, h) = layout.divider()?;
            Some(DividerModel {
                pane,
                rect: (x as f32, y as f32, w as f32, h as f32),
                column: layout.is_column(),
                dragging: dragging == Some(pane),
                rest: theme.border_strong,
                lit: theme.text_muted,
            })
        })
        .collect()
}

/// The key a divider's rect is claimed by.
pub(crate) fn key(pane: usize) -> String {
    format!("devtools-divider-{pane}")
}

fn divider(model: &DividerModel, host: &Rc<Host>) -> El {
    let pane = model.pane;
    let group = key(pane);
    let (x, y, w, h) = model.rect;
    let (grip_w, grip_h) = if model.column { (4.0, 36.0) } else { (36.0, 4.0) };
    let lit = paint(model.lit);
    let grip = el()
        .size(grip_w, grip_h)
        .radius(grip_w.min(grip_h) / 2.0)
        .fill(paint(if model.dragging { model.lit } else { model.rest }))
        .group_hover(&group, move |s| s.fill(lit.clone()))
        .decorative();
    let (begin, host) = (host.clone(), host.clone());
    row()
        .key(key(pane))
        .left(x)
        .top(y)
        .size(w, h)
        .align(Align::Center)
        .justify(Justify::Center)
        .group(&group)
        .role(Role::Separator)
        .label(divider_label(pane))
        .cursor(if model.column { Cursor::ResizeColumn } else { Cursor::ResizeRow })
        // Taken as the button goes down, the release left alone: the drag is
        // tracked at the window's level.
        .on_press_down(|_| {})
        .on_pointer_down(move |_, p| {
            if p.button == secant::Button::Primary {
                begin.begin_divider_drag(pane, p.x, p.y);
            }
        })
        .on_context_menu(move |_, p| {
            if p.button == secant::Button::Secondary {
                host.emit(HostEvent::DevtoolsDockMenu { pane: pane as u32, side: host.dock_side() });
            }
        })
        .menu_press(MenuPress::TakenDown)
        .child(grip)
}

/// The layer of dividers, keyed so what is around it keeps its place.
pub(crate) fn element(dividers: &[DividerModel], host: &Rc<Host>) -> El {
    let layer = stack().key("devtools-dividers").fill_width().fill_height();
    if dividers.is_empty() {
        return layer;
    }
    layer.role(Role::Group).label(DIVIDERS_LABEL).children(dividers.iter().map(|model| divider(model, host)))
}
