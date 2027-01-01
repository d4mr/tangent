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
    /// Pane 0's share of the split's width (stacked: its height), `None`
    /// for a single page.
    pub split_ratio: Option<f32>,
    pub pane_count: usize,
    pub devtools: [bool; 4],
    /// The split stacks its panes, one above the other (the host model's
    /// `SplitTabLayout::kStacked`). Meaningless without `split_ratio`.
    pub stacked: bool,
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
            (
                self.page_x,
                self.page_y + self.page_h,
                self.page_w,
                PANE_GAP,
            )
        } else if self.devtools_x > self.page_x {
            (
                self.page_x + self.page_w,
                self.page_y,
                PANE_GAP,
                self.page_h,
            )
        } else {
            (
                self.devtools_x + self.devtools_w,
                self.page_y,
                PANE_GAP,
                self.page_h,
            )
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
pub fn page_layout(island: Rect, facts: PaneFacts, dock: DevToolsDock) -> [PaneLayout; 4] {
    let both = CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT;
    let rects = facts.rects(island);
    std::array::from_fn(|index| {
        if index >= facts.count() {
            PaneLayout::default()
        } else if facts.devtools[index] {
            split_pane(rects[index], both, dock)
        } else {
            place_page(rects[index], both)
        }
    })
}

impl PaneFacts {
    pub fn count(self) -> usize {
        if self.split_ratio.is_some() {
            self.pane_count.clamp(2, 4)
        } else {
            1
        }
    }

    /// Every card, toolbar, drop target and native view reads these edges.
    /// Partition cumulative pixels so rounding never leaves a gap at the end.
    pub fn rects(self, island: Rect) -> [Rect; 4] {
        let mut rects = [Rect::default(); 4];
        let Some(ratio) = self.split_ratio else {
            rects[0] = island;
            return rects;
        };
        if self.count() == 2 {
            rects[..2].copy_from_slice(&split_panes_on(island, ratio, self.stacked));
            return rects;
        }
        let (x, y, w, h) = island;
        let count = self.count() as i32;
        let gap = PANE_GAP + if self.stacked { STACKED_BAR } else { 0 };
        let span = ((if self.stacked { h } else { w }) - gap * (count - 1)).max(0);
        for i in 0..count {
            let start = span * i / count;
            let size = span * (i + 1) / count - start;
            let offset = start + gap * i;
            rects[i as usize] = if self.stacked {
                (x, y + offset, w, size)
            } else {
                (x + offset, y, size, h)
            };
        }
        rects
    }
}

/// The narrowest split pane, in logical px.
pub const MIN_SPLIT_PANE: i32 = 320;

/// The shortest stacked split page, in logical px: an island too short for two
/// falls back to even halves.
pub const MIN_STACKED_PANE: i32 = 200;

/// The lower stacked pane's own bar: it stands between the gap and that
/// pane's page, as the top bar stands above pane 0's.
pub const STACKED_BAR: i32 = crate::state::TOP_BAR_HEIGHT as i32;

/// The length the two pages of a split `island` share on the split's axis:
/// its width less the gap, or (stacked) its height less the gap and the
/// lower pane's bar.
pub fn split_available(island: Rect, stacked: bool) -> i32 {
    if stacked {
        island.3 - PANE_GAP - STACKED_BAR
    } else {
        island.2 - PANE_GAP
    }
}

/// The narrowest page on the split's axis.
pub fn split_min_pane(stacked: bool) -> i32 {
    if stacked {
        MIN_STACKED_PANE
    } else {
        MIN_SPLIT_PANE
    }
}

/// [`shown_split_ratio`] on either axis: the ratio a split `island` shows
/// for a wanted `ratio`.
pub fn shown_ratio_on(ratio: f32, island: Rect, stacked: bool) -> f32 {
    shown_ratio_within(
        ratio,
        split_available(island, stacked),
        split_min_pane(stacked),
    )
}

fn shown_ratio_within(ratio: f32, available: i32, min: i32) -> f32 {
    if available < 2 * min || !ratio.is_finite() {
        return 0.5;
    }
    let min = min as f32 / available as f32;
    ratio.clamp(min, 1.0 - min)
}

/// Where a split divider drag snaps: thirds and halves.
pub const SPLIT_DETENTS: [f32; 3] = [1.0 / 3.0, 0.5, 2.0 / 3.0];

/// How close (logical px) a dragged divider must come to a detent to snap.
pub const SPLIT_SNAP: f32 = 10.0;

/// The ratio a split island `width` wide shows for a wanted `ratio`: each
/// pane keeps at least [`MIN_SPLIT_PANE`], and an island too narrow for two
/// such panes (and the gap) splits evenly. The one clamp: the layout, a
/// drag and the keyboard nudge all read it, so a drag commits what shows.
pub fn shown_split_ratio(ratio: f32, width: i32) -> f32 {
    shown_ratio_within(ratio, width - PANE_GAP, MIN_SPLIT_PANE)
}

/// The two pane rects of a split `island` at `ratio` (pane 0 leading), the
/// [`PANE_GAP`] between them.
pub fn split_panes(island: Rect, ratio: f32) -> [Rect; 2] {
    split_panes_on(island, ratio, false)
}

/// The two pane PAGES of a split `island` at `ratio` on either axis. Stacked,
/// pane 0's page takes the top, then the [`PANE_GAP`], then pane 1's own
/// [`STACKED_BAR`], then pane 1's page; both span the island's width.
pub fn split_panes_on(island: Rect, ratio: f32, stacked: bool) -> [Rect; 2] {
    let (x, y, w, h) = island;
    let available = split_available(island, stacked).max(0);
    let first = (available as f32 * shown_ratio_on(ratio, island, stacked)).round() as i32;
    if stacked {
        [
            (x, y, w, first),
            (x, y + first + PANE_GAP + STACKED_BAR, w, available - first),
        ]
    } else {
        [
            (x, y, first, h),
            (x + first + PANE_GAP, y, available - first, h),
        ]
    }
}

/// The split divider: the gap between the panes of a split `island` at
/// `ratio`, its full height.
pub fn split_divider(island: Rect, ratio: f32) -> Rect {
    split_divider_on(island, ratio, false)
}

/// The split divider on either axis. Stacked, it is the gap under pane 0's
/// page, across the island (the lower pane's bar sits below it).
pub fn split_divider_on(island: Rect, ratio: f32, stacked: bool) -> Rect {
    let [(x, y, w, h), _] = split_panes_on(island, ratio, stacked);
    if stacked {
        (x, y + h, w, PANE_GAP)
    } else {
        (x + w, y, PANE_GAP, h)
    }
}

/// Where the lower stacked pane's bar stands: its top edge, `None` side by
/// side (both bars share the island's top).
pub fn stacked_bar_top(island: Rect, ratio: f32) -> i32 {
    let [(_, y, _, h), _] = split_panes_on(island, ratio, true);
    y + h + PANE_GAP
}

/// The ratio of a split `island` whose divider is dragged so pane 0 would
/// be `first` px wide: clamped as [`shown_split_ratio`] shows it, and,
/// when `snap`, pulled onto a detent within [`SPLIT_SNAP`] (which detent,
/// as its index into [`SPLIT_DETENTS`]).
pub fn split_ratio_at(width: i32, first: f32, snap: bool) -> (f32, Option<usize>) {
    split_ratio_along(width - PANE_GAP, MIN_SPLIT_PANE, first, snap)
}

/// [`split_ratio_at`] on either axis of a split `island`: pane 0 would be
/// `first` px long on it.
pub fn split_ratio_on(island: Rect, stacked: bool, first: f32, snap: bool) -> (f32, Option<usize>) {
    split_ratio_along(
        split_available(island, stacked),
        split_min_pane(stacked),
        first,
        snap,
    )
}

fn split_ratio_along(available: i32, min: i32, first: f32, snap: bool) -> (f32, Option<usize>) {
    let length = available as f32;
    if length <= 0.0 || !first.is_finite() {
        return (0.5, None);
    }
    if snap {
        for (index, detent) in SPLIT_DETENTS.iter().enumerate() {
            let at = length * detent;
            if (first - at).abs() <= SPLIT_SNAP {
                let shown = shown_ratio_within(*detent, available, min);
                // A detent the minimum length hides is no detent.
                if (shown - detent).abs() < f32::EPSILON {
                    return (shown, Some(index));
                }
            }
        }
    }
    (shown_ratio_within(first / length, available, min), None)
}

/// A live split divider drag (no spring: the ratio follows the pointer):
/// the island and the host's pane facts at the press (the layout it
/// belongs to), the pointer and ratio at the press, and the ratio it
/// shows now. Released, it holds that ratio until the host's facts answer
/// the commit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitDrag {
    pub island: Rect,
    pub facts: PaneFacts,
    pub origin: f32,
    pub start_ratio: f32,
    pub ratio: f32,
    pub detent: Option<usize>,
    pub released: bool,
}

impl SplitDrag {
    /// Whether this drag still belongs to the layout: the same island and
    /// the same host facts. Anything else (a resize, a swap, a new ratio,
    /// the split gone) drops its ratio.
    pub fn fits(&self, island: Rect, facts: PaneFacts) -> bool {
        self.island == island && self.facts == facts && facts.split_ratio.is_some()
    }

    /// The ratio and detent for a pointer at window coordinate `at` on the
    /// split's axis (x side by side, y stacked).
    pub fn ratio_at(&self, at: f32, snap: bool) -> (f32, Option<usize>) {
        let stacked = self.facts.stacked;
        let available = split_available(self.island, stacked) as f32;
        let first = available * self.start_ratio + (at - self.origin);
        split_ratio_on(self.island, stacked, first, snap)
    }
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
        let [first, second, ..] = page_layout(ISLAND, PaneFacts::default(), right(480.0));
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
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let [l, _, ..] = page_layout(ISLAND, facts, right(480.0));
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
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let left = DevToolsDock {
            side: DockSide::Left,
            ..right(300.0)
        };
        let [l, _, ..] = page_layout(ISLAND, facts, left);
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
        let [b, _, ..] = page_layout(ISLAND, facts, bottom);
        assert_eq!(page(&b), (240, 44, 1192, 848 - 8 - 320));
        assert_eq!(devtools(&b), (240, 44 + 848 - 320, 1192, 320));
        assert_eq!(b.page_corners, 0);
        assert_eq!(b.devtools_corners, CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT);
    }

    #[test]
    fn extent_clamps_to_leave_the_page_its_minimum() {
        let facts = PaneFacts {
            split_ratio: None,
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let [l, _, ..] = page_layout(ISLAND, facts, right(5000.0));
        assert_eq!(l.page_w, MIN_PAGE_EXTENT);
        let [l, _, ..] = page_layout(ISLAND, facts, right(1.0));
        assert_eq!(l.devtools_w, MIN_DEVTOOLS_EXTENT as i32);
    }

    #[test]
    fn a_pane_too_small_to_split_keeps_the_page_whole() {
        let facts = PaneFacts {
            split_ratio: None,
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let [l, _, ..] = page_layout((0, 0, 200, 400), facts, right(480.0));
        assert_eq!(page(&l), (0, 0, 200, 400));
        assert!(!l.has_devtools());
        assert_eq!(l.divider(), None);
    }

    #[test]
    fn an_undocked_side_keeps_every_page_whole() {
        let facts = PaneFacts {
            split_ratio: None,
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let undocked = DevToolsDock {
            side: DockSide::Undocked,
            ..right(480.0)
        };
        let [l, _, ..] = page_layout(ISLAND, facts, undocked);
        assert_eq!(page(&l), ISLAND);
        assert!(!l.has_devtools());
        assert_eq!(l.divider(), None);
    }

    #[test]
    fn split_panes_divide_by_ratio_and_dock_inside_their_own_pane() {
        let facts = PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            devtools: [false, true, false, false],
            stacked: false,
        };
        let [first, second, ..] = page_layout(ISLAND, facts, right(300.0));
        assert_eq!(page(&first), (240, 44, 592, 848));
        assert_eq!(
            first.page_corners,
            CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT,
            "a split pane is a whole card"
        );
        assert_eq!(second.page_x, 240 + 592 + 8);
        assert_eq!(second.page_w + 8 + second.devtools_w, 592);
        assert_eq!(second.page_corners, CORNER_BOTTOM_LEFT);
        assert_eq!(second.devtools_corners, CORNER_BOTTOM_RIGHT);
    }

    #[test]
    fn a_split_divides_the_island_by_ratio_around_one_gap() {
        let [a, b] = split_panes(ISLAND, 0.4);
        assert_eq!(a.2 + PANE_GAP + b.2, ISLAND.2);
        assert_eq!(a.2, ((1192 - 8) as f32 * 0.4).round() as i32);
        assert_eq!(b.0, a.0 + a.2 + PANE_GAP);
        assert_eq!(
            split_divider(ISLAND, 0.4),
            (a.0 + a.2, ISLAND.1, PANE_GAP, ISLAND.3)
        );
    }

    #[test]
    fn every_split_pane_keeps_its_minimum_width() {
        let [a, b] = split_panes(ISLAND, 0.05);
        assert_eq!(a.2, MIN_SPLIT_PANE);
        assert_eq!(b.2, 1192 - 8 - MIN_SPLIT_PANE);
        let [a, b] = split_panes(ISLAND, 0.99);
        assert_eq!(b.2, MIN_SPLIT_PANE);
        assert_eq!(a.2 + 8 + b.2, 1192);
        // Narrower than two minimum panes and the gap: even halves.
        assert_eq!(
            shown_split_ratio(0.8, 2 * MIN_SPLIT_PANE + PANE_GAP - 1),
            0.5
        );
        assert!(shown_split_ratio(0.8, 2 * MIN_SPLIT_PANE + PANE_GAP) > 0.49);
        assert_eq!(shown_split_ratio(f32::NAN, 1192), 0.5);
    }

    #[test]
    fn a_dragged_divider_snaps_to_thirds_and_halves_within_ten_points() {
        let available = (1192 - 8) as f32;
        let (ratio, detent) = split_ratio_at(1192, available / 3.0 + 9.5, true);
        assert_eq!((ratio, detent), (1.0 / 3.0, Some(0)));
        let (ratio, detent) = split_ratio_at(1192, available / 2.0 - 10.0, true);
        assert_eq!((ratio, detent), (0.5, Some(1)));
        let (_, detent) = split_ratio_at(1192, available * 2.0 / 3.0 + 10.5, true);
        assert_eq!(detent, None, "past ten points it does not snap");
        // Command held: no snapping at all.
        let (ratio, detent) = split_ratio_at(1192, available / 2.0 + 4.0, false);
        assert_eq!(detent, None);
        assert!((ratio - (available / 2.0 + 4.0) / available).abs() < 1e-6);
        // The minimum still holds while dragging.
        assert_eq!(
            split_ratio_at(1192, 10.0, true).0,
            MIN_SPLIT_PANE as f32 / available
        );
    }

    #[test]
    fn a_split_drag_follows_the_pointer_and_ends_with_its_layout() {
        let facts = PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            devtools: [false, false, false, false],
            stacked: false,
        };
        let drag = SplitDrag {
            island: ISLAND,
            facts,
            origin: 832.0,
            start_ratio: 0.5,
            ratio: 0.5,
            detent: None,
            released: false,
        };
        let (ratio, _) = drag.ratio_at(832.0 + 100.0, false);
        assert!((ratio - (592.0 + 100.0) / 1184.0).abs() < 1e-6);
        assert!(drag.fits(ISLAND, facts));
        assert!(!drag.fits((240, 44, 1000, 848), facts), "a resize ends it");
        assert!(
            !drag.fits(
                ISLAND,
                PaneFacts {
                    split_ratio: Some(0.6),
                    ..facts
                }
            ),
            "a new committed ratio ends it"
        );
        assert!(
            !drag.fits(ISLAND, PaneFacts::default()),
            "the split gone ends it"
        );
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
        assert_eq!(
            drag.extent_at(-10_000.0),
            (1192 - 8 - MIN_PAGE_EXTENT) as f32
        );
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
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let [l, _, ..] = page_layout(ISLAND, facts, right(480.0));
        let drag = DividerDrag {
            pane: 0,
            side: DockSide::Right,
            origin: 0.0,
            start_extent: 480.0,
            span: l.span(),
        };
        assert!(drag.fits(&l, DockSide::Right));
        assert!(!drag.fits(&l, DockSide::Left));
        let [narrower, _, ..] = page_layout((240, 44, 1000, 848), facts, right(480.0));
        assert!(!drag.fits(&narrower, DockSide::Right));
        let [closed, _, ..] = page_layout(ISLAND, PaneFacts::default(), right(480.0));
        assert!(!drag.fits(&closed, DockSide::Right));
    }
    #[test]
    fn a_stacked_split_divides_the_height_and_gives_the_lower_pane_its_bar() {
        let facts = PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            devtools: [false, false, false, false],
            stacked: true,
        };
        let [first, second, ..] = page_layout(ISLAND, facts, right(300.0));
        let available = ISLAND.3 - PANE_GAP - STACKED_BAR;
        // Both pages span the island's width; the heights share what the gap
        // and the lower bar leave.
        assert_eq!(page(&first), (ISLAND.0, ISLAND.1, ISLAND.2, available / 2));
        assert_eq!(second.page_x, ISLAND.0);
        assert_eq!(second.page_w, ISLAND.2);
        assert_eq!(
            second.page_y,
            ISLAND.1 + available / 2 + PANE_GAP + STACKED_BAR
        );
        assert_eq!(
            first.page_h + PANE_GAP + STACKED_BAR + second.page_h,
            ISLAND.3
        );
        // Each is a whole card: both bottom corners are its own.
        assert_eq!(first.page_corners, CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT);
        assert_eq!(
            second.page_corners,
            CORNER_BOTTOM_LEFT | CORNER_BOTTOM_RIGHT
        );
        // The divider is the gap under the upper page, across the island,
        // and the lower bar starts right under it.
        assert_eq!(
            split_divider_on(ISLAND, 0.5, true),
            (ISLAND.0, ISLAND.1 + first.page_h, ISLAND.2, PANE_GAP)
        );
        assert_eq!(
            stacked_bar_top(ISLAND, 0.5),
            ISLAND.1 + first.page_h + PANE_GAP
        );
        assert_eq!(stacked_bar_top(ISLAND, 0.5) + STACKED_BAR, second.page_y);
    }

    #[test]
    fn every_stacked_page_keeps_its_minimum_height_or_splits_evenly() {
        let available = ISLAND.3 - PANE_GAP - STACKED_BAR;
        let [a, b] = split_panes_on(ISLAND, 0.02, true);
        assert_eq!(a.3, MIN_STACKED_PANE);
        assert_eq!(b.3, available - MIN_STACKED_PANE);
        let [a, b] = split_panes_on(ISLAND, 0.98, true);
        assert_eq!(b.3, MIN_STACKED_PANE);
        assert_eq!(a.3 + b.3, available);
        // Too short for two minimum pages: even halves.
        let short = (
            ISLAND.0,
            ISLAND.1,
            ISLAND.2,
            2 * MIN_STACKED_PANE + PANE_GAP + STACKED_BAR - 1,
        );
        assert_eq!(shown_ratio_on(0.8, short, true), 0.5);
        let tall_enough = (
            ISLAND.0,
            ISLAND.1,
            ISLAND.2,
            2 * MIN_STACKED_PANE + PANE_GAP + STACKED_BAR,
        );
        assert!(shown_ratio_on(0.8, tall_enough, true) > 0.49);
        // A narrow island that could not split side by side still stacks.
        let narrow = (ISLAND.0, ISLAND.1, 2 * MIN_SPLIT_PANE - 1, ISLAND.3);
        assert_eq!(shown_ratio_on(0.3, narrow, false), 0.5);
        assert!((shown_ratio_on(0.3, narrow, true) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn a_stacked_divider_snaps_to_thirds_and_halves_on_the_height() {
        let available = (ISLAND.3 - PANE_GAP - STACKED_BAR) as f32;
        let (ratio, detent) = split_ratio_on(ISLAND, true, available / 3.0 + 9.0, true);
        assert_eq!((ratio, detent), (1.0 / 3.0, Some(0)));
        let (ratio, detent) = split_ratio_on(ISLAND, true, available / 2.0 + 4.0, false);
        assert_eq!(detent, None, "command drags freely");
        assert!((ratio - (available / 2.0 + 4.0) / available).abs() < 1e-6);
        assert_eq!(
            split_ratio_on(ISLAND, true, 5.0, true).0,
            MIN_STACKED_PANE as f32 / available
        );
        // A drag on a stacked split follows the pointer's y.
        let facts = PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            devtools: [false, false, false, false],
            stacked: true,
        };
        let drag = SplitDrag {
            island: ISLAND,
            facts,
            origin: 400.0,
            start_ratio: 0.5,
            ratio: 0.5,
            detent: None,
            released: false,
        };
        let (ratio, _) = drag.ratio_at(400.0 + 50.0, false);
        assert!((ratio - (available / 2.0 + 50.0) / available).abs() < 1e-6);
        assert!(
            !drag.fits(
                ISLAND,
                PaneFacts {
                    stacked: false,
                    ..facts
                }
            ),
            "a layout change ends it"
        );
    }
}
