//! Page drops. A center replaces a page, an edge inserts beside it.
//! Pointer regions stay fixed while the destination card animates.

use std::rc::Rc;

use secant::prelude::*;

use super::secant_host::paint;
use super::secant_sidebar::Host;
use super::sidebar_model::EntryId;
use crate::devtools_dock::{PANE_GAP, split_panes_on};
use crate::host_event::{HostEvent, SplitSide};
use crate::state::{TabKey, WindowState};
use crate::ui_types::Hsla;

/// The layer's key, for tests and probes.
pub(crate) const PAGE_DROP: &str = "page-drop";

/// What a drop on one target does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PageDropAction {
    /// The shown single tab and the dragged one split, the dragged tab on
    /// this side.
    Create(SplitSide, EntryId),
    /// The dragged tab replaces this pane's tab.
    Replace(TabKey),
    Insert(TabKey, SplitSide),
    Select,
}

/// One target: its window rect and what a drop there does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PageDropZone {
    pub rect: (f32, f32, f32, f32),
    pub hit: (f32, f32, f32, f32),
    pub action: PageDropAction,
    pub label: &'static str,
}

/// The targets the page offers, and the tabs that may land on them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PageDropModel {
    pub zones: Vec<PageDropZone>,
    /// Only Today tabs can replace a pane. A single page also accepts
    /// standalone Saved rows and Favorites, even when unloaded.
    pub takes: Vec<EntryId>,
    pub accent: Hsla,
    pub radius: f32,
}

/// The page's targets for `state`, `None` when it offers none (no shown
/// page, a Peek or a surface over the page, fullscreen).
pub(crate) fn capture(state: &WindowState, theme: &crate::theme::Theme) -> Option<PageDropModel> {
    if state.fullscreen || state.peek.is_some() {
        return None;
    }
    let space = state.active_space_id?;
    let shown = state.active_tab_id.as_ref()?;
    let mut takes: Vec<EntryId> = state
        .today_tabs(space)
        .filter(|tab| tab.split_group == 0 && &tab.key != shown)
        .map(|tab| EntryId::Live(tab.key.clone()))
        .collect();
    let island = state.page_rect();
    let mut zones = Vec::new();
    let bar = crate::state::TOP_BAR_HEIGHT;
    let card = |(x, y, w, h): crate::devtools_dock::Rect| {
        (x as f32, y as f32 - bar, w as f32, h as f32 + bar)
    };
    if state.split_shown().is_some() {
        let panes = state.split_panes()?;
        let facts = state.shown_pane_facts();
        facts.split_ratio?;
        if panes.len() != facts.count()
            || state
                .saved_tabs
                .iter()
                .any(|row| row.tab_key.as_ref() == Some(shown))
        {
            return None;
        }
        let rects = facts.rects(island);
        let next = crate::devtools_dock::PaneFacts {
            pane_count: panes.len() + 1,
            ..facts
        }
        .rects(island);
        let stacked = facts.stacked;
        let (x, y, w, h) = card(island);
        let band = |a: f32, b: f32| {
            if stacked {
                (x, a, w, b - a)
            } else {
                (a, y, b - a, h)
            }
        };
        let mut cursor = if stacked { y } else { x };
        let mut last = cursor;
        for (i, pane) in panes.iter().enumerate() {
            let rect = card(rects[i]);
            let (start, span) = if stacked {
                (rect.1, rect.3)
            } else {
                (rect.0, rect.2)
            };
            let edge = if panes.len() < 4 {
                (span * 0.2).min(48.)
            } else {
                0.
            };
            if edge > 0. {
                // One continuous hit band across a seam gives one haptic.
                zones.push(PageDropZone {
                    rect: card(next[i]),
                    hit: band(cursor, start + edge),
                    action: PageDropAction::Insert(pane.key.clone(), SplitSide::Left),
                    label: if stacked {
                        "Insert above"
                    } else {
                        "Insert to the left"
                    },
                });
            }
            last = start + span;
            cursor = last - edge;
            zones.push(PageDropZone {
                rect,
                hit: band(start + edge, cursor),
                action: PageDropAction::Replace(pane.key.clone()),
                label: [
                    "Replace the first pane",
                    "Replace the second pane",
                    "Replace the third pane",
                    "Replace the fourth pane",
                ][i],
            });
        }
        if panes.len() < 4 {
            zones.push(PageDropZone {
                rect: card(next[panes.len()]),
                hit: band(cursor, last),
                action: PageDropAction::Insert(panes.last()?.key.clone(), SplitSide::Right),
                label: if stacked {
                    "Insert below"
                } else {
                    "Insert to the right"
                },
            });
        }
    } else {
        let anchor = state.split_anchor_entry()?;
        takes.extend(
            state
                .saved_split_partners()
                .into_iter()
                .map(|row| EntryId::Saved(row.key())),
        );
        let (x, y, w, h) = if state.has_top_bar() {
            card(island)
        } else {
            (
                island.0 as f32,
                island.1 as f32,
                island.2 as f32,
                island.3 as f32,
            )
        };
        let [left, right] = split_panes_on(island, 0.5, false);
        let edge = w / 4.;
        zones.push(PageDropZone {
            rect: (x, y, left.2 as f32, h),
            hit: (x, y, edge, h),
            action: PageDropAction::Create(SplitSide::Left, anchor.clone()),
            label: "Split to the left",
        });
        zones.push(PageDropZone {
            rect: (right.0 as f32, y, right.2 as f32, h),
            hit: (x + w - edge, y, edge, h),
            action: PageDropAction::Create(SplitSide::Right, anchor),
            label: "Split to the right",
        });
        zones.push(PageDropZone {
            rect: (x, y, w, h),
            hit: (x + edge, y, w - 2. * edge, h),
            action: PageDropAction::Select,
            label: "Show this tab",
        });
    }
    if takes.is_empty() {
        return None;
    }
    Some(PageDropModel {
        zones,
        takes,
        accent: theme.accent,
        radius: theme.radius.lg.into(),
    })
}

/// One signed displacement for the bar, backing plate, and native compositor.
/// On a side change we pass through zero (the full page). Hit zones never
/// move. Reversals start at the presented position even mid-flight.
pub(super) fn preview(cx: &mut Cx, overlay: &super::secant_overlay::OverlayPaint) -> i32 {
    let model = overlay.page_drop.as_ref().filter(|m| {
        m.zones
            .first()
            .is_some_and(|zone| matches!(zone.action, PageDropAction::Create(..)))
            && !overlay.webkit_active
            && overlay.onboarding.is_none()
            && overlay.settings.is_none()
            && overlay.extensions.is_none()
            && overlay.dev.is_none()
            && overlay.surfaces_gallery.is_none()
            && overlay.extension_side_panel.is_none()
            && overlay.dividers.is_empty()
    });
    let motion = cx
        .state("split-preview", || {
            Rc::new(std::cell::Cell::new((0f32, 0f32, 0f64)))
        })
        .get(cx);
    let Some(model) = model else {
        motion.set((0., 0., 0.));
        return 0;
    };
    let aim = match (cx.dragging::<EntryId>(), secant_kit::chrome::drop_aim(cx)) {
        (Some(tab), Some(secant_kit::chrome::DropAim::Page { zone }))
            if model.takes.contains(&tab) =>
        {
            model
                .zones
                .get(zone)
                .filter(|z| matches!(z.action, PageDropAction::Create(..)))
        }
        _ => None,
    };
    let target = aim.map_or(0., |zone| {
        let width = zone.rect.2 + PANE_GAP as f32;
        if matches!(zone.action, PageDropAction::Create(SplitSide::Left, _)) {
            width
        } else {
            -width
        }
    });
    let (from, to, at) = motion.get();
    if from == to && target == to {
        return to.round() as i32;
    }
    let now = cx.now();
    let t = ((now - at) / 0.18).clamp(0., 1.) as f32;
    let value = to + (from - to) * (1. - t).powi(3);
    if cx.reduced_motion() || cx.instant() {
        motion.set((target, target, now));
        return target.round() as i32;
    }
    if target != to || t == 1. {
        motion.set((value, target, now));
    }
    cx.animate_while(value != target);
    value.round() as i32
}

/// The targets while a tab the page takes is dragged; nothing otherwise.
pub(crate) fn element(cx: &mut Cx, model: &PageDropModel, host: &Rc<Host>, preview: i32) -> El {
    let layer = stack().key(PAGE_DROP).fill_width().fill_height();
    let Some(dragged) = cx.dragging::<EntryId>() else {
        return layer;
    };
    if !model.takes.contains(&dragged) {
        return layer;
    }
    // Lit by the drag's one aim (the kit's): entering a zone retargets
    // there, which taps once; the drop itself is silent.
    let shown = match secant_kit::chrome::drop_aim(cx) {
        Some(secant_kit::chrome::DropAim::Page { zone }) => Some(zone),
        _ => None,
    };
    if let Some(zone) = shown.and_then(|i| model.zones.get(i)) {
        secant_kit::chrome::page_ghost_size(cx, zone.rect.2, zone.rect.3);
    }
    let accent = model.accent;
    let zones = model.zones.iter().enumerate().map(|(at, zone)| {
        let (x, y, w, h) = zone.rect;
        let (hx, hy, hw, hh) = zone.hit;
        let action = zone.action.clone();
        let (drop, key) = (host.clone(), dragged.clone());
        let on = shown == Some(at);
        // Over a single page, the target is the half card at that edge;
        // over a split, the whole pane.
        let opening = preview != 0 && matches!(zone.action, PageDropAction::Create(..));
        let visible = if opening {
            if at == 0 {
                preview.max(0)
            } else {
                -preview.min(0)
            }
        } else {
            0
        } as f32;
        let inset = if opening { 4.0 } else { 8.0 };
        let trim = if opening {
            (w - visible + PANE_GAP as f32).max(0.)
        } else {
            0.
        };
        let on = if opening { visible > 16. } else { on };
        let card = el()
            .left(x - hx + inset + if at == 1 { trim } else { 0. })
            .top(y - hy + inset)
            .size((w - trim - 2. * inset).max(0.), (h - 2. * inset).max(0.))
            .pass_through()
            .squircle()
            .radius((model.radius - inset / 2.0).max(4.0))
            .fill(paint(Hsla {
                a: if !on {
                    0.
                } else if opening {
                    0.05
                } else {
                    0.18
                },
                ..accent
            }))
            .border(
                if opening { 1. } else { 2. },
                paint(Hsla {
                    a: if !on {
                        0.
                    } else if opening {
                        0.65
                    } else {
                        0.9
                    },
                    ..accent
                }),
            )
            .animate_look(secant::motion::SNAPPY)
            .decorative();
        stack()
            .key(format!("page-drop-{at}"))
            .left(hx)
            .top(hy)
            .size(hw, hh)
            .role(Role::Group)
            .label(zone.label)
            .on_drag_enter::<EntryId>(move |act| {
                secant_kit::chrome::retarget(
                    act,
                    Some(secant_kit::chrome::DropAim::Page { zone: at }),
                )
            })
            .on_drag_over::<EntryId>(move |act, _| {
                secant_kit::chrome::retarget(
                    act,
                    Some(secant_kit::chrome::DropAim::Page { zone: at }),
                )
            })
            .on_drag_leave::<EntryId>(move |act| {
                if secant_kit::chrome::aimed(act)
                    == Some(secant_kit::chrome::DropAim::Page { zone: at })
                {
                    secant_kit::chrome::retarget(act, None);
                }
            })
            .on_drop::<EntryId>(move |act, payload, _| {
                secant_kit::chrome::retarget(act, None);
                if payload == key {
                    drop.page_dropped(&key, &action);
                }
            })
            .child(card)
    });
    layer.children(zones.collect::<Vec<_>>())
}

impl Host {
    fn page_dropped(&self, dragged: &EntryId, action: &PageDropAction) {
        let event = match (action, dragged) {
            (PageDropAction::Create(side, EntryId::Live(_)), EntryId::Live(dragged)) => {
                HostEvent::SplitCreate {
                    target: dragged.clone(),
                    side: Some(*side),
                    place_at_target: false,
                }
            }
            (PageDropAction::Create(side, anchor), _) => {
                return self.split_pair(dragged, anchor, *side);
            }
            (PageDropAction::Select, _) => {
                return self.tab_pressed(dragged, secant::Modifiers::default());
            }
            (PageDropAction::Replace(_) | PageDropAction::Insert(..), EntryId::Saved(_)) => return,
            (PageDropAction::Insert(pane, side), EntryId::Live(dragged)) => {
                HostEvent::SplitReplacePane {
                    target: pane.clone(),
                    replacement: dragged.clone(),
                    side: Some(*side),
                }
            }
            (PageDropAction::Replace(pane), EntryId::Live(dragged)) => {
                HostEvent::SplitReplacePane {
                    target: pane.clone(),
                    replacement: dragged.clone(),
                    side: None,
                }
            }
        };
        self.emit(event);
    }
}
