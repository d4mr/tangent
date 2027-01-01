//! Library · Spaces: every space at once, as a row of full-height columns
//! tinted with each space's own colours, over the whole window.
//!
//! The overview is a root-level layer ([`SpacesOverviewState`]),
//! drawn ABOVE the page. The page itself never moves or resizes (a relayout
//! of a live page to make room would be slow and visibly reflow it); the
//! layer's opaque stage grows over it from the Library's rail on the shared
//! spring and draws back the same way, so switching sections mid-flight
//! turns the motion around with its momentum. While it covers the page the
//! layer claims that rect for input (the owned-surface claim cell).
//!
//! Columns show what the sidebar shows for that space — favourites, saved
//! rows, open tabs — in the space's colours. Pressing a row goes to it;
//! pressing a column's header goes to the space. A drag carries the exact
//! saved or live target. Across profiles only the URL reopens.
//!
//! Keyboard: ←→ pick a column, ↑↓ a row in it, Enter goes, ⎋ closes.

use super::anim::{LAYOUT_SPRING, Spring, SpringConfig};
use super::*;
use crate::host_event::{InsertBefore, TabMenuTarget};
use crate::state::{LibrarySection, SavedTarget, Space, TabTarget};
use uuid::Uuid;

/// What the overview asks of its parent frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OverviewEvent {
    /// Go to `space` and show `item` there, then close the Library.
    Go {
        space: Uuid,
        item: Option<OverviewItem>,
    },
    MoveTab {
        source: Uuid,
        row: TabMenuTarget,
        space: Uuid,
        profile: String,
        before: InsertBefore,
        favorite: bool,
    },
    /// Start the create-space draft (the bottom bar's + path).
    NewSpace,
}

/// A row the overview can open.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OverviewItem {
    Tab(TabTarget),
    Saved(SavedTarget),
}

pub(super) struct SpacesOverviewState {
    state: Rc<RefCell<WindowState>>,
    /// 0 = hidden behind the rail's edge, 1 = covering the window.
    reveal: Spring,
    /// Where `reveal` is headed.
    reveal_target: f32,
    clock: AnimClock,
    /// Keyboard cursor: (column, row); row 0 is the column's header.
    cursor: Option<(usize, usize)>,
    drag: Option<TabDrag>,
}

/// A press on a tab row, and the drag it becomes past a few pixels.
#[derive(Clone)]
struct TabDrag {}

/// The stage's accessible name.
#[cfg(test)]
pub(super) const OVERVIEW_LABEL: &str = "Spaces";

/// `reveal` is a 0..1 fraction, so it rests much closer in than pixels do.
const REVEAL_SPRING: SpringConfig = SpringConfig {
    rest: 0.002,
    ..LAYOUT_SPRING
};

struct ColumnData {
    space: Space,
    current: bool,
    /// Favourites and saved rows (the first `saved_count`), then open tabs.
    rows: Vec<Entry>,
    saved_count: usize,
}

struct Entry {
    anchor: Uuid,
    favorite: bool,
    title: String,
    favicon: Option<crate::state::Png>,
    item: Option<OverviewItem>,
    movable: bool,
    folder: bool,
    active: bool,
}

/// The overview as a chrome draws it: while it is wanted or still leaving.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewProjection {
    /// It grows in (or draws back).
    pub wanted: bool,
    pub can_create: bool,
    /// The Library's arrows and Enter are the overview's now.
    pub takes_keys: bool,
    /// The panel's width: where the stage's right edge starts.
    pub panel_width: f32,
    /// The active space's theme, opaque: the stage.
    pub stage: secant::theme::ThemeSpec,
    pub columns: Vec<OverviewColumnProjection>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewColumnProjection {
    pub host_bound: bool,
    pub id: Uuid,
    pub name: String,
    /// The space's stored icon: an emoji or `phosphor:<name>`.
    pub icon: Option<String>,
    pub profile_key: String,
    pub profile_name: String,
    pub current: bool,
    pub theme: secant::theme::ThemeSpec,
    /// Favourites and saved rows (the first `saved_count`), then open tabs.
    pub rows: Vec<OverviewRowProjection>,
    pub saved_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OverviewRowProjection {
    pub anchor: Uuid,
    pub favorite: bool,
    pub title: String,
    pub favicon: Option<crate::state::Png>,
    pub item: Option<OverviewItem>,
    pub movable: bool,
    pub folder: bool,
    pub active: bool,
}

/// A space's icon value, its default face when it has none.
fn column_icon(space: &Space) -> String {
    if space.icon.trim().is_empty() {
        crate::space_icon::default_emoji(&space.id).to_string()
    } else {
        space.icon.clone()
    }
}

impl SpacesOverviewState {
    /// The overview for the root. `keys`: the Library has the keyboard.
    pub(crate) fn projection(&self, keys: bool) -> Option<OverviewProjection> {
        let (wanted, stage, panel_width) = {
            let state = self.state.borrow();
            let wanted = state
                .library
                .as_ref()
                .is_some_and(|lib| lib.section == LibrarySection::Spaces && lib.is_open());
            let active = state
                .active_space_id
                .and_then(|id| state.presented_space(id))
                .map(|space| space.theme)
                .unwrap_or_default();
            (
                wanted,
                super::secant_overlay::theme_spec(&opaque(&active)),
                f32::from(state.effective_sidebar_width()),
            )
        };
        if !wanted && !self.is_visible() {
            return None;
        }
        let columns = self
            .columns()
            .into_iter()
            .map(|column| {
                let icon = Some(column_icon(&column.space));
                OverviewColumnProjection {
                    host_bound: column.space.host_bound,
                    id: column.space.id,
                    name: column.space.name.clone(),
                    icon,
                    profile_name: crate::state::BROWSER.with_borrow(|browser| {
                        super::space_ftux::profile_display_name(
                            &browser.profiles,
                            &column.space.profile_id,
                        )
                    }),
                    profile_key: column.space.profile_id,
                    current: column.current,
                    theme: super::secant_overlay::theme_spec(&opaque(&column.space.theme)),
                    saved_count: column.saved_count,
                    rows: column
                        .rows
                        .into_iter()
                        .map(|row| OverviewRowProjection {
                            anchor: row.anchor,
                            favorite: row.favorite,
                            title: row.title,
                            favicon: row.favicon,
                            item: row.item,
                            movable: row.movable,
                            folder: row.folder,
                            active: row.active,
                        })
                        .collect(),
                }
            })
            .collect();
        let can_create = !self.state.borrow().seal.refuses_durable()
            && super::space_ftux::validated_default_profile().is_some();
        Some(OverviewProjection {
            wanted,
            can_create,
            takes_keys: keys && wanted,
            panel_width,
            stage,
            columns,
        })
    }

    pub(super) fn new(state: Rc<RefCell<WindowState>>) -> Self {
        SpacesOverviewState {
            state,
            reveal: Spring::at(0.0),
            reveal_target: 0.0,
            clock: AnimClock::new(),
            cursor: None,
            drag: None,
        }
    }

    /// One frame of the reveal. Returns whether it still moves.
    pub(super) fn advance(&mut self) -> bool {
        if !self.clock.is_running() {
            return false;
        }
        let reduced = self.clock.reduced();
        let moving = self
            .reveal
            .step(std::time::Instant::now(), REVEAL_SPRING, reduced);
        if !moving {
            self.clock.finish();
        }
        moving
    }

    /// The reveal is still moving.
    pub(super) fn is_moving(&self) -> bool {
        self.clock.is_running()
    }

    /// Whether any of the overview is on screen.
    pub(super) fn is_visible(&self) -> bool {
        self.reveal.value() > 0.0 || self.reveal_target > 0.0
    }

    /// Follow the Library: aim the spring at the stage's wanted state, and
    /// start each visit from a fresh cursor and scroll.
    pub(super) fn follow(&mut self) {
        let wanted = self
            .state
            .borrow()
            .library
            .as_ref()
            .is_some_and(|lib| lib.section == LibrarySection::Spaces && lib.is_open());
        let target = if wanted { 1.0 } else { 0.0 };
        if target == self.reveal_target {
            return;
        }
        if wanted && self.reveal.value() <= 0.0 {
            self.cursor = None;
        }
        if !wanted {
            self.drag = None;
        }
        self.reveal_target = target;
        // Reduce Motion: the first frame shows the end state.
        if crate::frame::anim::reduce_motion() {
            self.reveal = Spring::at(target);
            return;
        }
        self.reveal.set_target(target);
        self.clock.start();
    }

    /// The spaces in rail order with what each column lists, read once.
    fn columns(&self) -> Vec<ColumnData> {
        let state = self.state.borrow();
        let active_tab = state.active_tab_id.as_ref();
        let saved_entry = |saved: &crate::state::SavedTab, folder: bool| Entry {
            anchor: saved.key().uuid(),
            favorite: saved.is_favorite,
            title: saved.title.clone(),
            favicon: saved.favicon_png.clone(),
            item: (!folder).then(|| OverviewItem::Saved(saved.target())),
            movable: !folder,
            folder,
            active: crate::state::saved_row_is_active(saved, active_tab),
        };
        state
            .presented_spaces()
            .into_iter()
            .map(|space| {
                let mut favorites: Vec<&crate::state::SavedTab> = state
                    .saved_tabs
                    .iter()
                    .filter(|saved| saved.space_id() == space.id && saved.is_favorite)
                    .collect();
                favorites.sort_by_key(|saved| saved.favorite_index);
                let mut rows: Vec<Entry> = favorites
                    .into_iter()
                    .map(|s| saved_entry(s, false))
                    .collect();
                if !state.seal.refuses_durable() {
                    rows.extend(
                        state
                            .unfolded_saved_rows(space.id)
                            .into_iter()
                            .filter(|row| row.depth == 0)
                            .map(|row| match row.split {
                                // A saved split is one item: its first pane's
                                // row, which the host opens as the split.
                                Some(split) => Entry {
                                    title: state
                                        .saved_split_title(&state.saved_tabs[row.index], &split),
                                    anchor: state.saved_tabs[row.index].key().uuid(),
                                    movable: false,
                                    ..saved_entry(&state.saved_tabs[split.panes[0]], false)
                                },
                                None => saved_entry(&state.saved_tabs[row.index], row.is_folder),
                            }),
                    );
                }
                let saved_count = rows.len();
                rows.extend(state.today_tabs(space.id).map(|tab| Entry {
                    anchor: tab.key.uuid(),
                    favorite: false,
                    title: if tab.title.is_empty() {
                        tab.url.clone()
                    } else {
                        tab.title.clone()
                    },
                    favicon: tab.favicon_png.clone(),
                    item: Some(OverviewItem::Tab(tab.key.clone())),
                    movable: tab.split_group == 0 && !tab.in_other_window,
                    folder: false,
                    active: active_tab == Some(&tab.key),
                }));
                ColumnData {
                    current: state.active_space_id == Some(space.id),
                    space,
                    rows,
                    saved_count,
                }
            })
            .collect()
    }
}

/// A space's theme with its glass removed: the overview stands over the page
/// and must hide it, so it paints each frame colour at full strength.
fn opaque(space: &crate::theme::SpaceTheme) -> Theme {
    let mut solid = space.clone();
    solid.translucency = 0.0;
    Theme::resolve(&solid)
}
