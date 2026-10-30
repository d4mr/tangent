//! The docked DevTools split.
//!
//! Tangent owns the split between a page and its docked DevTools: the frontend
//! draws no split of its own (the host loads it with `tangent_split`), and the
//! layout of page | divider | DevTools is computed here, per pane, and pushed
//! to the host as facts. The divider is the chrome's: it tracks the pointer at
//! display rate because no drag step waits on either renderer.
//!
//! [`DevToolsDock`] is one fact per window, owned by
//! `WindowState::devtools_dock` and written only through
//! `WindowState::commit_devtools_dock`. Its side, undocked included, is also
//! the dock state of every frontend the window presents: the frontend shows
//! it as a projection the host pushes in, and a change the frontend asks for
//! is a `Side` request to this gateway. The profile's saved copy (the host's
//! `tangent.devtools_dock` pref) is a persistence projection of the last
//! commit; it is read once, as the `Restore` entry of the same gateway.

/// The gap between two page cards: the split's gap, and the divider's.
/// Stock `MultiContentsView::kSplitViewContentInset`.
pub const PANE_GAP: i32 = 8;

/// The narrowest DevTools panel (width when docked to a side, height when
/// docked to the bottom), in logical px.
pub const MIN_DEVTOOLS_EXTENT: f32 = 120.0;

/// The narrowest page beside a docked DevTools panel, in logical px.
pub const MIN_PAGE_EXTENT: i32 = 120;

/// Corner bits of a page card: which of its bottom corners are the island's
/// outer corners (the URL strip owns the top ones).
pub const CORNER_BOTTOM_LEFT: u32 = 1;
pub const CORNER_BOTTOM_RIGHT: u32 = 2;

/// Where a window's DevTools panels sit in their panes, or that they are
/// undocked into their own windows. The discriminants are the FFI encoding;
/// the snake-case names are the frontend's dock states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    #[default]
    Right = 0,
    Bottom = 1,
    Left = 2,
    Undocked = 3,
}

impl DockSide {
    pub fn from_ffi(side: u32) -> Option<Self> {
        match side {
            0 => Some(Self::Right),
            1 => Some(Self::Bottom),
            2 => Some(Self::Left),
            3 => Some(Self::Undocked),
            _ => None,
        }
    }

    /// The divider is a column (drag left/right) unless DevTools is below.
    pub fn is_column(self) -> bool {
        self != Self::Bottom
    }

    /// Whether this side places DevTools in the window's panes.
    pub fn is_docked(self) -> bool {
        self != Self::Undocked
    }
}

/// The split fact: the side, and the panel's size for each axis (a side dock
/// and a bottom dock remember their own, as stock DevTools does).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevToolsDock {
    pub side: DockSide,
    pub width: f32,
    pub height: f32,
}

impl Default for DevToolsDock {
    fn default() -> Self {
        Self {
            side: DockSide::Right,
            width: 480.0,
            height: 320.0,
        }
    }
}

impl DevToolsDock {
    /// The panel's extent along the dock axis.
    pub fn extent(&self) -> f32 {
        if self.side.is_column() {
            self.width
        } else {
            self.height
        }
    }

    /// This dock with its current axis' extent replaced.
    pub fn with_extent(self, extent: f32) -> Self {
        if self.side.is_column() {
            Self {
                width: extent,
                ..self
            }
        } else {
            Self {
                height: extent,
                ..self
            }
        }
    }

    /// The commit validation: a non-finite extent is refused (`None`). What a
    /// pane shows of a finite one is [`shown_extent`]'s, the one clamp.
    pub fn validated(self) -> Option<Self> {
        (self.width.is_finite() && self.height.is_finite()).then_some(self)
    }
}

/// Why the split changed: the gateway's causes. Only a user's finished
/// change persists; a restore is the persisted value coming back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockCause {
    /// The profile's saved split, at window creation.
    Restore,
    /// One pointer step of a divider drag: live layout, not yet persisted.
    DragStep,
    /// The divider was released.
    DragEnd,
    /// The user chose a side from the divider's menu.
    Side,
}

impl DockCause {
    pub fn persists(self) -> bool {
        matches!(self, Self::DragEnd | Self::Side)
    }
}

/// The host's pane facts: whether the island shows a split and its ratio
/// (the host split's own fact), and which panes have DevTools docked (the
/// dock coordinator's verified attachments).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PaneFacts {
    /// Pane 0's share of the split's width, `None` for a single page.
    pub split_ratio: Option<f32>,
    pub devtools: [bool; 2],
}

pub use crate::PaneLayoutInfo as PaneLayout;

impl PaneLayout {
    pub fn has_devtools(&self) -> bool {
        self.devtools_w > 0 && self.devtools_h > 0
    }

    /// Whether the divider is a column (DevTools beside the page).
    pub fn is_column(&self) -> bool {
        self.devtools_y == self.page_y
    }

    /// The gap between the page and its DevTools: the divider, `None`
    /// without a panel.
    pub fn divider(&self) -> Option<Rect> {
        if !self.has_devtools() {
            return None;
        }
        Some(if !self.is_column() {
            (self.page_x, self.page_y + self.page_h, self.page_w, PANE_GAP)
        } else if self.devtools_x > self.page_x {
            (self.page_x + self.page_w, self.page_y, PANE_GAP, self.page_h)
        } else {
            (self.devtools_x + self.devtools_w, self.page_y, PANE_GAP, self.page_h)
        })
    }

    /// The pane's length on the divider's axis: page, divider and panel.
    pub fn span(&self) -> i32 {
        if self.is_column() {
            self.page_w + PANE_GAP + self.devtools_w
        } else {
            self.page_h + PANE_GAP + self.devtools_h
        }
    }
}

pub type Rect = (i32, i32, i32, i32);

/// The page layout: both panes of the island `(x, y, w, h)`, each split into
/// page | divider | DevTools when DevTools is docked there. Pure; the one
/// function every consumer (the host placement report, the divider paint and
/// hit zone, the drag clamp) reads.
pub fn page_layout(island: Rect, facts: PaneFacts, dock: DevToolsDock) -> [PaneLayout; 2] {
    let (x, y, w, h) = island;
    let both = CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT;
    let panes: [Option<(Rect, u32)>; 2] = match facts.split_ratio {
        None => [Some(((x, y, w, h), both)), None],
        Some(ratio) => {
            let ratio = if ratio.is_finite() {
                ratio.clamp(0.1, 0.9)
            } else {
                0.5
            };
            let available = (w - PANE_GAP).max(0);
            let first = (available as f32 * ratio).round() as i32;
            [
                Some(((x, y, first, h), CORNER_BOTTOM_LEFT)),
                Some((
                    (x + first + PANE_GAP, y, available - first, h),
                    CORNER_BOTTOM_RIGHT,
                )),
            ]
        }
    };
    let mut out = [PaneLayout::default(); 2];
    for (index, pane) in panes.into_iter().enumerate() {
        if let Some((rect, corners)) = pane {
            out[index] = if facts.devtools[index] {
                split_pane(rect, corners, dock)
            } else {
                place_page(rect, corners)
            };
        }
    }
    out
}

/// What a pane `span` long on the dock axis shows of a wanted `extent`: at
/// least the panel's minimum, at most what leaves the page its minimum. The
/// one clamp: the layout and a drag both read it, so a drag stores what is
/// shown.
pub fn shown_extent(extent: f32, span: i32) -> f32 {
    let max = ((span - PANE_GAP - MIN_PAGE_EXTENT) as f32).max(MIN_DEVTOOLS_EXTENT);
    extent.round().clamp(MIN_DEVTOOLS_EXTENT, max)
}

fn place_page((x, y, w, h): Rect, corners: u32) -> PaneLayout {
    PaneLayout {
        page_x: x,
        page_y: y,
        page_w: w,
        page_h: h,
        page_corners: corners,
        ..Default::default()
    }
}

fn split_pane((x, y, w, h): Rect, corners: u32, dock: DevToolsDock) -> PaneLayout {
    let span = if dock.side.is_column() { w } else { h };
    if span < PANE_GAP + MIN_PAGE_EXTENT + MIN_DEVTOOLS_EXTENT as i32 {
        // Too small to split: the page keeps the pane, DevTools stays bound
        // but unplaced until the pane grows.
        return place_page((x, y, w, h), corners);
    }
    let extent = shown_extent(dock.extent(), span) as i32;
    let page_span = span - PANE_GAP - extent;
    let (page, devtools, page_corners, devtools_corners) = match dock.side {
        DockSide::Right => (
            (x, y, page_span, h),
            (x + page_span + PANE_GAP, y, extent, h),
            corners & CORNER_BOTTOM_LEFT,
            corners & CORNER_BOTTOM_RIGHT,
        ),
        DockSide::Left => (
            (x + extent + PANE_GAP, y, page_span, h),
            (x, y, extent, h),
            corners & CORNER_BOTTOM_RIGHT,
            corners & CORNER_BOTTOM_LEFT,
        ),
        DockSide::Bottom => (
            (x, y, w, page_span),
            (x, y + page_span + PANE_GAP, w, extent),
            0,
            corners,
        ),
        // Undocked: the panel is in its own window and the page keeps the pane.
        DockSide::Undocked => return place_page((x, y, w, h), corners),
    };
    PaneLayout {
        page_x: page.0,
        page_y: page.1,
        page_w: page.2,
        page_h: page.3,
        devtools_x: devtools.0,
        devtools_y: devtools.1,
        devtools_w: devtools.2,
        devtools_h: devtools.3,
        page_corners,
        devtools_corners,
    }
}

/// A live divider drag: the pane it started in, the side and the pane's span
/// at the press (the layout it belongs to), and the pointer and extent at the
/// press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerDrag {
    pub pane: usize,
    pub side: DockSide,
    pub origin: f32,
    pub start_extent: f32,
    pub span: i32,
}

impl DividerDrag {
    /// Whether this drag still belongs to its pane's layout: the same side,
    /// a panel still docked there, and the same span. Anything else (the
    /// panel closed, a split or ratio change, a resize) ends it.
    pub fn fits(&self, layout: &PaneLayout, side: DockSide) -> bool {
        side == self.side && layout.has_devtools() && layout.span() == self.span
    }

    /// The extent for a pointer at `position` on the dock axis (x for a
    /// column divider, y for a row): the panel grows as the divider moves
    /// away from its own edge.
    pub fn extent_at(&self, position: f32) -> f32 {
        let delta = position - self.origin;
        let extent = match self.side {
            DockSide::Right | DockSide::Bottom | DockSide::Undocked => self.start_extent - delta,
            DockSide::Left => self.start_extent + delta,
        };
        shown_extent(extent, self.span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISLAND: Rect = (240, 44, 1192, 848);

    fn right(width: f32) -> DevToolsDock {
        DevToolsDock {
            side: DockSide::Right,
            width,
            height: 320.0,
        }
    }

    fn page(l: &PaneLayout) -> Rect {
        (l.page_x, l.page_y, l.page_w, l.page_h)
    }

    fn devtools(l: &PaneLayout) -> Rect {
        (l.devtools_x, l.devtools_y, l.devtools_w, l.devtools_h)
    }

    #[test]
    fn single_page_without_devtools_fills_the_island() {
        let [first, second] = page_layout(ISLAND, PaneFacts::default(), right(480.0));
        assert_eq!(page(&first), ISLAND);
        assert!(!first.has_devtools());
        assert_eq!(first.divider(), None);
        assert_eq!(first.page_corners, CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT);
        assert_eq!(second, PaneLayout::default());
    }

    #[test]
    fn right_dock_tiles_page_divider_devtools_with_no_overlap() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let [l, _] = page_layout(ISLAND, facts, right(480.0));
        assert_eq!(page(&l), (240, 44, 1192 - 8 - 480, 848));
        assert_eq!(l.divider(), Some((240 + 704, 44, 8, 848)));
        assert_eq!(devtools(&l), (240 + 704 + 8, 44, 480, 848));
        assert_eq!(l.span(), ISLAND.2);
        assert_eq!(l.page_corners, CORNER_BOTTOM_LEFT);
        assert_eq!(l.devtools_corners, CORNER_BOTTOM_RIGHT);
    }

    #[test]
    fn left_and_bottom_docks_mirror_the_corners() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let left = DevToolsDock {
            side: DockSide::Left,
            ..right(300.0)
        };
        let [l, _] = page_layout(ISLAND, facts, left);
        assert_eq!(devtools(&l), (240, 44, 300, 848));
        assert_eq!(page(&l).0, 240 + 300 + 8);
        assert_eq!(
            (l.page_corners, l.devtools_corners),
            (CORNER_BOTTOM_RIGHT, CORNER_BOTTOM_LEFT)
        );

        let bottom = DevToolsDock {
            side: DockSide::Bottom,
            ..right(300.0)
        };
        let [b, _] = page_layout(ISLAND, facts, bottom);
        assert_eq!(page(&b), (240, 44, 1192, 848 - 8 - 320));
        assert_eq!(devtools(&b), (240, 44 + 848 - 320, 1192, 320));
        assert_eq!(b.page_corners, 0);
        assert_eq!(b.devtools_corners, CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT);
    }

    #[test]
    fn extent_clamps_to_leave_the_page_its_minimum() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let [l, _] = page_layout(ISLAND, facts, right(5000.0));
        assert_eq!(l.page_w, MIN_PAGE_EXTENT);
        let [l, _] = page_layout(ISLAND, facts, right(1.0));
        assert_eq!(l.devtools_w, MIN_DEVTOOLS_EXTENT as i32);
    }

    #[test]
    fn a_pane_too_small_to_split_keeps_the_page_whole() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let [l, _] = page_layout((0, 0, 200, 400), facts, right(480.0));
        assert_eq!(page(&l), (0, 0, 200, 400));
        assert!(!l.has_devtools());
        assert_eq!(l.divider(), None);
    }

    #[test]
    fn an_undocked_side_keeps_every_page_whole() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let undocked = DevToolsDock {
            side: DockSide::Undocked,
            ..right(480.0)
        };
        let [l, _] = page_layout(ISLAND, facts, undocked);
        assert_eq!(page(&l), ISLAND);
        assert!(!l.has_devtools());
        assert_eq!(l.divider(), None);
    }

    #[test]
    fn split_panes_divide_by_ratio_and_dock_inside_their_own_pane() {
        let facts = PaneFacts {
            split_ratio: Some(0.5),
            devtools: [false, true],
        };
        let [first, second] = page_layout(ISLAND, facts, right(300.0));
        assert_eq!(page(&first), (240, 44, 592, 848));
        assert_eq!(first.page_corners, CORNER_BOTTOM_LEFT);
        assert_eq!(second.page_x, 240 + 592 + 8);
        assert_eq!(second.page_w + 8 + second.devtools_w, 592);
        assert_eq!(second.page_corners, 0);
        assert_eq!(second.devtools_corners, CORNER_BOTTOM_RIGHT);
    }

    #[test]
    fn drag_grows_the_panel_away_from_its_edge_and_clamps() {
        let drag = DividerDrag {
            pane: 0,
            side: DockSide::Right,
            origin: 700.0,
            start_extent: 480.0,
            span: 1192,
        };
        assert_eq!(drag.extent_at(650.0), 530.0);
        assert_eq!(drag.extent_at(10_000.0), MIN_DEVTOOLS_EXTENT);
        assert_eq!(drag.extent_at(-10_000.0), (1192 - 8 - MIN_PAGE_EXTENT) as f32);
        let left = DividerDrag {
            side: DockSide::Left,
            ..drag
        };
        assert_eq!(left.extent_at(650.0), 430.0);
    }

    #[test]
    fn commit_validation_refuses_only_non_finite_extents() {
        assert_eq!(right(f32::NAN).validated(), None);
        assert_eq!(right(10.0).validated(), Some(right(10.0)));
    }

    #[test]
    fn a_drag_ends_when_its_pane_layout_changes() {
        let facts = PaneFacts {
            split_ratio: None,
            devtools: [true, false],
        };
        let [l, _] = page_layout(ISLAND, facts, right(480.0));
        let drag = DividerDrag {
            pane: 0,
            side: DockSide::Right,
            origin: 0.0,
            start_extent: 480.0,
            span: l.span(),
        };
        assert!(drag.fits(&l, DockSide::Right));
        assert!(!drag.fits(&l, DockSide::Left));
        let [narrower, _] = page_layout((240, 44, 1000, 848), facts, right(480.0));
        assert!(!drag.fits(&narrower, DockSide::Right));
        let [closed, _] = page_layout(ISLAND, PaneFacts::default(), right(480.0));
        assert!(!drag.fits(&closed, DockSide::Right));
    }
}
