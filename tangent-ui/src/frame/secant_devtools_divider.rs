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

use crate::ui_types::{Hsla, Rgba};
use secant::prelude::*;

use super::devtools_divider::{DIVIDERS_LABEL, divider_label};
use super::secant_host::paint;
use super::secant_sidebar::Host;
use crate::host_event::HostEvent;
use crate::state::WindowState;
use crate::theme::Theme;

/// Exact Chromium DevTools `--sys-color-cdt-base-container` surfaces so the
/// separator seamlessly meets both the top URL bar and the docked DevTools
/// panel without letting the space frame background peek through.
fn devtools_surface_colors(dark: bool) -> (Hsla, Hsla, Hsla) {
    if dark {
        // `--ref-palette-neutral15`: rgb(40, 40, 40) (#282828)
        let bg = Hsla::from(Rgba {
            r: 40.0 / 255.0,
            g: 40.0 / 255.0,
            b: 40.0 / 255.0,
            a: 1.0,
        });
        let rest = Hsla::from(Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.22,
        });
        let lit = Hsla::from(Rgba {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.48,
        });
        (bg, rest, lit)
    } else {
        // Light DevTools toolbar/container surface (#f3f3f3)
        let bg = Hsla::from(Rgba {
            r: 243.0 / 255.0,
            g: 243.0 / 255.0,
            b: 243.0 / 255.0,
            a: 1.0,
        });
        let rest = Hsla::from(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.20,
        });
        let lit = Hsla::from(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.44,
        });
        (bg, rest, lit)
    }
}

/// One divider, as the pane layout places it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DividerModel {
    pub pane: usize,
    pub rect: (f32, f32, f32, f32),
    pub column: bool,
    pub dragging: bool,
    pub bg: Hsla,
    pub rest: Hsla,
    pub lit: Hsla,
}

/// The dividers the window's page layout has.
pub(crate) fn capture(state: &WindowState, _theme: &Theme) -> Vec<DividerModel> {
    let dragging = state.divider_drag.map(|drag| drag.pane);
    let (bg, rest, lit) = devtools_surface_colors(state.system_dark);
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
                bg,
                rest,
                lit,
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
    let (grip_w, grip_h) = if model.column {
        (4.0, 36.0)
    } else {
        (36.0, 4.0)
    };
    let lit = paint(model.lit);
    let grip = el()
        .size(grip_w, grip_h)
        .radius(grip_w.min(grip_h) / 2.0)
        .fill(paint(if model.dragging {
            model.lit
        } else {
            model.rest
        }))
        .group_hover(&group, move |s| s.fill(lit))
        .decorative();
    let (begin, host) = (host.clone(), host.clone());
    row()
        .key(key(pane))
        .left(x)
        .top(y)
        .size(w, h)
        .fill(paint(model.bg))
        .align(Align::Center)
        .justify(Justify::Center)
        .group(&group)
        .role(Role::Separator)
        .label(divider_label(pane))
        .cursor(if model.column {
            Cursor::ResizeColumn
        } else {
            Cursor::ResizeRow
        })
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
                host.emit(HostEvent::DevtoolsDockMenu {
                    pane: pane as u32,
                    side: host.dock_side(),
                });
            }
        })
        .menu_press(MenuPress::TakenDown)
        .child(grip)
}

/// The layer of dividers, keyed so what is around it keeps its place: the
/// split's (between the panes) and each pane's DevTools one.
pub(crate) fn element(
    dividers: &[DividerModel],
    split: Option<&SplitDividerModel>,
    host: &Rc<Host>,
) -> El {
    let layer = stack().key("devtools-dividers").fill_width().fill_height();
    if dividers.is_empty() && split.is_none() {
        return layer;
    }
    layer
        .role(Role::Group)
        .label(DIVIDERS_LABEL)
        .children(split.map(|model| split_divider(model, host)))
        .children(dividers.iter().map(|model| divider(model, host)))
}

/// The split divider's key: its rect is claimed from the pages.
pub(crate) const SPLIT_DIVIDER: &str = "split-divider";

/// Stacked, how far the divider's grab reaches past its 8pt row on each
/// side: over the upper page's bottom edge and into the top of the lower
/// card's strip. A row that thin is easy to miss by a point, and a miss
/// selects text in the page above instead of moving the split.
pub(crate) const STACKED_GRAB: f32 = 4.0;

/// Its accessible name.
pub(crate) const SPLIT_DIVIDER_LABEL: &str = "Resize split";

/// A keyboard nudge: Left/Right (stacked: Up/Down) move the divider 1%,
/// with Shift 4%.
pub(crate) const SPLIT_NUDGE: f32 = 0.01;
pub(crate) const SPLIT_NUDGE_SHIFT: f32 = 0.04;

/// Both a split and a docked extension separate two cards with a
/// persistent grip. The owning window supplies the drag state.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CardDivider {
    rect: (f32, f32, f32, f32),
    stacked: bool,
    pub dragging: bool,
    rest: Hsla,
    lit: Hsla,
}

impl CardDivider {
    pub(super) fn new(
        rect: (f32, f32, f32, f32),
        stacked: bool,
        dragging: bool,
        theme: &Theme,
    ) -> Self {
        Self {
            rect,
            stacked,
            dragging,
            rest: theme.border_strong,
            lit: theme.text_muted,
        }
    }

    pub(super) fn handle(&self, key: &'static str, label: &'static str) -> El {
        let (x, y, w, h) = self.rect;
        let (grip_w, grip_h) = if self.stacked {
            (36.0, 3.0)
        } else {
            (3.0, 36.0)
        };
        let lit = paint(self.lit);
        let grip = el()
            .key("divider-grip")
            .size(grip_w, grip_h)
            .radius(1.5)
            .fill(paint(if self.dragging { self.lit } else { self.rest }))
            .group_hover(key, move |s| s.fill(lit))
            .animate_look(secant::motion::SNAPPY)
            .decorative();
        row()
            .key(key)
            .left(x)
            .top(y)
            .size(w, h)
            .align(Align::Center)
            .justify(Justify::Center)
            .group(key)
            .role(Role::Separator)
            .label(label)
            .focusable()
            .cursor(if self.stacked {
                Cursor::ResizeRow
            } else {
                Cursor::ResizeColumn
            })
            .on_press_down(|_| {})
            .child(grip)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SplitDividerModel {
    divider: CardDivider,
    ratio: f32,
}

/// The split divider the window shows, `None` without a split.
pub(crate) fn capture_split(state: &WindowState, theme: &Theme) -> Option<SplitDividerModel> {
    let (x, y, w, h) = state.split_divider()?;
    let ratio = state.shown_split_ratio()?;
    let stacked = state.split_stacked();
    // Side by side, the cards' bars stand above the pages: the gap runs up
    // between them. Stacked, the gap is only the row under the upper card,
    // its grab widened by `STACKED_GRAB` each way (the grip stays centred).
    let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
    let rect = if stacked {
        (x, y - STACKED_GRAB, w, h + 2.0 * STACKED_GRAB)
    } else {
        (
            x,
            y - crate::state::TOP_BAR_HEIGHT,
            w,
            h + crate::state::TOP_BAR_HEIGHT,
        )
    };
    let dragging = state.split_drag.is_some_and(|drag| !drag.released);
    Some(SplitDividerModel {
        divider: CardDivider::new(rect, stacked, dragging, theme),
        ratio,
    })
}

fn split_divider(model: &SplitDividerModel, host: &Rc<Host>) -> El {
    let stacked = model.divider.stacked;
    let (begin, keys) = (host.clone(), host.clone());
    model
        .divider
        .handle(SPLIT_DIVIDER, SPLIT_DIVIDER_LABEL)
        .value(format!("{}%", (model.ratio * 100.0).round() as i32))
        .on_pointer_down(move |_, p| {
            if p.button != secant::Button::Primary {
                return;
            }
            // A double-click evens the panes; a press starts a drag.
            if p.clicks >= 2 {
                begin.reset_split();
            } else {
                begin.begin_split_drag(p.x, p.y);
            }
        })
        .on_key(move |_, press| {
            let step = if press.modifiers.shift {
                SPLIT_NUDGE_SHIFT
            } else {
                SPLIT_NUDGE
            };
            match (press.key, stacked) {
                (Key::Left, false) | (Key::Up, true) => keys.nudge_split(-step),
                (Key::Right, false) | (Key::Down, true) => keys.nudge_split(step),
                _ => return Handled::No,
            }
            Handled::Yes
        })
}
