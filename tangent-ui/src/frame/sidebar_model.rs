//! The sidebar as plain data: what the sidebar shows, derived from the window's
//! [`WindowState`] (`favorite_tiles`, `visible_saved_rows`, `today_tabs`,
//! `presented_spaces`, `saved_is_loaded`, `saved_is_active`, `saved_favicon`,
//! `visible_tabs`), so drawing it is presentation only.
//!
//! It is also what the behavioural gate (`behaviour_gate.rs`) logs after
//! every scripted step: a change in it is a state transition.
//!
//! The drag is the one input that is not window state: the GPUI root keeps
//! it in its `DragUi`. It comes in as an argument.

use uuid::Uuid;

use super::capture::Capture;
use crate::state::{DragIdentity, DragSource, FavoriteTile, Png, SavedKey, TabDrag, TabKey, VisibleTab, WindowState};

/// What a row or tile refers to: a live tab or a durable row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EntryId {
    Live(TabKey),
    Saved(SavedKey),
}

impl From<VisibleTab> for EntryId {
    fn from(tab: VisibleTab) -> Self {
        match tab {
            VisibleTab::Live(key) => EntryId::Live(key),
            VisibleTab::Saved(key) => EntryId::Saved(key),
        }
    }
}

/// One tile, row or folder of the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub id: EntryId,
    pub title: String,
    pub url: String,
    pub favicon: Option<Png>,
    /// The tab this window displays.
    pub active: bool,
    /// A live instance exists (always true for a Today row).
    pub loaded: bool,
    pub loading: bool,
    pub audible: bool,
    pub muted: bool,
    /// What the tab is capturing (camera, microphone, screen).
    pub capture: Capture,
    /// Today rows: the side-by-side split group, 0 for none.
    pub split_group: u32,
}

/// A row of the Saved section: a saved tab or a folder, at its depth.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedEntry {
    pub entry: Entry,
    pub depth: u8,
    /// Folder rows: whether this window shows it collapsed, and how many
    /// saved tabs it holds.
    pub folder: Option<(bool, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpaceItem {
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    pub active: bool,
}

/// The tab drag in progress, as the sidebar shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DragFacts {
    pub id: EntryId,
    pub title: String,
    pub source: DragSource,
    /// Past the threshold: the ghost shows and the drop zones are armed.
    pub active: bool,
}

/// Whether and how the sidebar is on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Presence {
    /// Points, as the user sized it.
    pub width: f32,
    pub collapsed: bool,
    /// Hidden until the pointer reaches the window's edge.
    pub autohide: bool,
    /// Auto-hidden and shown over the page for now.
    pub peek: bool,
}

/// Everything the sidebar shows for one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SidebarModel {
    pub presence: Presence,
    /// The rail, in order.
    pub spaces: Vec<SpaceItem>,
    /// The space the sidebar shows.
    pub space: Option<Uuid>,
    pub favorites: Vec<Entry>,
    /// Empty in a sealed (Incognito) window, which has no durable rows.
    pub saved: Vec<SavedEntry>,
    pub today: Vec<Entry>,
    pub drag: Option<DragFacts>,
    /// The displayed tab order Cmd+1..9 address (`visible_tabs`).
    pub order: Vec<EntryId>,
}

impl SidebarModel {
    pub(crate) fn capture(state: &WindowState, drag: Option<&TabDrag>) -> Self {
        Self::capture_space(state, drag, state.active_space_id)
    }

    /// The same facts with `space`'s rows: a column of the sheet that slides
    /// between spaces, which is not always the active space's.
    pub(crate) fn capture_space(state: &WindowState, drag: Option<&TabDrag>, space: Option<Uuid>) -> Self {
        let presence = Presence {
            width: f32::from(state.sidebar_width),
            collapsed: state.sidebar_collapsed,
            autohide: state.sidebar_autohide,
            peek: state.sidebar_peek,
        };
        let spaces = state
            .presented_spaces()
            .into_iter()
            .map(|space| SpaceItem {
                active: Some(space.id) == state.active_space_id,
                id: space.id,
                name: space.name,
                icon: space.icon,
            })
            .collect();
        let drag = drag.map(|drag| DragFacts {
            id: match &drag.identity {
                DragIdentity::Live(key) => EntryId::Live(key.clone()),
                DragIdentity::Saved(target) => EntryId::Saved(target.key()),
            },
            title: drag.title.clone(),
            source: drag.source,
            active: drag.active,
        });
        let Some(space) = space else {
            return Self { presence, spaces, drag, ..Self::default() };
        };
        let live = |key: &TabKey| {
            let tab = state.tabs.iter().find(|tab| &tab.key == key);
            Entry {
                id: EntryId::Live(key.clone()),
                title: tab.map(|tab| tab.title.clone()).unwrap_or_default(),
                url: tab.map(|tab| tab.url.clone()).unwrap_or_default(),
                favicon: tab.and_then(|tab| tab.favicon_png.clone()),
                active: state.active_tab_id.as_ref() == Some(key),
                loaded: tab.is_some(),
                loading: tab.is_some_and(|tab| tab.is_loading),
                audible: tab.is_some_and(|tab| tab.is_audible),
                muted: tab.is_some_and(|tab| tab.is_muted),
                capture: tab.map_or_else(Capture::default, |tab| Capture::new(tab.capture_flags)),
                split_group: tab.map_or(0, |tab| tab.split_group),
            }
        };
        let saved = |index: usize| {
            let row = &state.saved_tabs[index];
            let tab = row.tab_key.as_ref().and_then(|key| state.tabs.iter().find(|tab| &tab.key == key));
            Entry {
                id: EntryId::Saved(row.key()),
                title: row.title.clone(),
                url: row.url.clone(),
                favicon: state.saved_favicon(row),
                active: state.saved_is_active(row),
                loaded: state.saved_is_loaded(row),
                loading: tab.is_some_and(|tab| tab.is_loading),
                audible: tab.is_some_and(|tab| tab.is_audible),
                muted: tab.is_some_and(|tab| tab.is_muted),
                capture: tab.map_or_else(Capture::default, |tab| Capture::new(tab.capture_flags)),
                split_group: 0,
            }
        };
        let favorites = state
            .favorite_tiles(space)
            .into_iter()
            .filter_map(|tile| match tile {
                FavoriteTile::Live(key) => Some(live(&key)),
                FavoriteTile::Saved(key) => {
                    state.saved_tabs.iter().position(|row| row.space_id() == space && row.key() == key).map(saved)
                }
            })
            .collect();
        let saved_rows = if state.seal.refuses_durable() {
            Vec::new()
        } else {
            state
                .visible_saved_rows(space)
                .into_iter()
                .map(|row| SavedEntry {
                    entry: saved(row.index),
                    depth: row.depth,
                    folder: row.is_folder.then_some((row.collapsed, row.child_count)),
                })
                .collect()
        };
        let today = state.today_tabs(space).map(|tab| live(&tab.key)).collect();
        let order = state.visible_tabs(space).into_iter().map(EntryId::from).collect();
        Self { presence, spaces, space: Some(space), favorites, saved: saved_rows, today, drag, order }
    }

    /// One line per fact, for logs and diffs: what changed between two
    /// captures reads as the lines that differ.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> Vec<String> {
        let id = |id: &EntryId| match id {
            EntryId::Live(key) => format!("live:{}", key.uuid()),
            EntryId::Saved(key) => format!("saved:{}", key.uuid()),
        };
        let entry = |e: &Entry| {
            format!(
                "{} {:?}{}{}{}{}{}{}{}",
                id(&e.id),
                e.title,
                if e.active { " active" } else { "" },
                if e.loaded { "" } else { " unloaded" },
                if e.loading { " loading" } else { "" },
                if e.audible { " audible" } else { "" },
                if e.muted { " muted" } else { "" },
                e.capture.label().map_or(String::new(), |said| format!(" capture({said})")),
                if e.split_group != 0 { format!(" split{}", e.split_group) } else { String::new() },
            )
        };
        let presence = &self.presence;
        let mut out = vec![format!(
            "sidebar width {}{}{}{}",
            presence.width,
            if presence.collapsed { " collapsed" } else { "" },
            if presence.autohide { " autohide" } else { "" },
            if presence.peek { " peek" } else { "" },
        )];
        for space in &self.spaces {
            out.push(format!("space {} {:?}{}", space.id, space.name, if space.active { " active" } else { "" }));
        }
        for e in &self.favorites {
            out.push(format!("favorite {}", entry(e)));
        }
        for row in &self.saved {
            let folder = match row.folder {
                Some((collapsed, count)) => format!(" folder({count}{})", if collapsed { ", collapsed" } else { "" }),
                None => String::new(),
            };
            out.push(format!("saved{} {}{folder}", row.depth, entry(&row.entry)));
        }
        for e in &self.today {
            out.push(format!("today {}", entry(e)));
        }
        if let Some(drag) = &self.drag {
            out.push(format!("drag {} {:?} {:?}{}", id(&drag.id), drag.title, drag.source, if drag.active { " active" } else { "" }));
        }
        out.push(format!("order {}", self.order.iter().map(id).collect::<Vec<_>>().join(" ")));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{BROWSER, ProfileKey, SavedTab, SavedTarget, Space, Tab};
    use crate::theme::SpaceTheme;

    const SPACE: Uuid = Uuid::from_u128(0x5ace);
    const OTHER: Uuid = Uuid::from_u128(0x0123);

    fn key(n: u128) -> TabKey {
        TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n))
    }

    fn tab(n: u128, space: Uuid) -> Tab {
        Tab {
            key: key(n),
            title: format!("Tab {n}"),
            url: format!("https://site-{n}.example/"),
            favicon_png: None,
            is_loading: n == 3,
            is_audible: false,
            is_muted: false,
            capture_flags: 0,
            split_group: 0,
            space_id: space,
        }
    }

    fn saved_row(n: u128, bound: Option<u128>, favorite: Option<u32>) -> SavedTab {
        let mut row = SavedTab {
            target: SavedTarget::new(ProfileKey::new("Default"), SPACE, Uuid::from_u128(0x1000 + n)),
            title: format!("Saved {n}"),
            url: format!("https://saved-{n}.example/"),
            favicon_png: None,
            tab_key: None,
            is_favorite: false,
            favorite_index: 0,
            icon: String::new(),
            is_folder: false,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
        };
        row.tab_key = bound.map(key);
        if let Some(index) = favorite {
            row.is_favorite = true;
            row.favorite_index = index;
        }
        row
    }

    fn window() -> WindowState {
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces = [(SPACE, "Work"), (OTHER, "Home")]
                .into_iter()
                .map(|(id, name)| Space {
                    id,
                    name: name.into(),
                    icon: String::new(),
                    profile_id: "Default".into(),
                    theme: SpaceTheme::default_dark(),
                })
                .collect();
        });
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        state.active_space_id = Some(SPACE);
        // Today: 2 and 3; 4 is bound to a saved row; 9 is in another space.
        state.tabs = vec![tab(2, SPACE), tab(3, SPACE), tab(4, SPACE), tab(9, OTHER)];
        state.saved_tabs = vec![saved_row(1, None, Some(0)), saved_row(4, Some(4), None)];
        state.active_tab_id = Some(key(4));
        state
    }

    #[test]
    fn the_model_is_the_sidebars_sections_from_window_state() {
        let state = window();
        let model = SidebarModel::capture(&state, None);
        assert_eq!(model.space, Some(SPACE));
        assert_eq!(model.spaces.iter().map(|s| (s.name.as_str(), s.active)).collect::<Vec<_>>(), [("Work", true), ("Home", false)]);
        assert_eq!(model.favorites.len(), 1);
        assert_eq!(model.favorites[0].title, "Saved 1");
        assert!(!model.favorites[0].loaded, "an unbound favourite is not loaded");
        assert_eq!(model.saved.len(), 1, "the favourite is not also a saved row: {:?}", model.saved);
        let bound = &model.saved[0].entry;
        assert!(bound.loaded && bound.active, "the saved row bound to the active tab: {bound:?}");
        // The bound tab is in Saved only; the other space's tab nowhere.
        assert_eq!(model.today.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Tab 2", "Tab 3"]);
        assert!(model.today[1].loading);
        // The order Cmd+N addresses: grid, Saved, Today.
        assert_eq!(model.order.len(), 4);
        assert_eq!(model.order[0], model.favorites[0].id);
        assert_eq!(model.order[3], model.today[1].id);
    }

    #[test]
    fn a_sealed_window_has_no_durable_rows_and_a_drag_is_shown() {
        let mut state = window();
        state.prepare_incognito_boundary();
        let drag = TabDrag {
            identity: DragIdentity::Live(key(2)),
            title: "Tab 2".into(),
            favicon_png: None,
            source: DragSource::List,
            started_at: crate::ui_types::point(crate::ui_types::px(10.0), crate::ui_types::px(10.0)),
            position: crate::ui_types::point(crate::ui_types::px(40.0), crate::ui_types::px(10.0)),
            active: true,
        };
        let model = SidebarModel::capture(&state, Some(&drag));
        assert!(model.saved.is_empty(), "{:?}", model.saved);
        assert_eq!(model.drag.as_ref().map(|d| (d.id.clone(), d.active)), Some((EntryId::Live(key(2)), true)));
    }

    /// A capture shows on the row of the tab doing it, live or saved, and a
    /// tab capturing nothing logs exactly as it always did.
    #[test]
    fn a_rows_capture_is_its_tabs() {
        let mut state = window();
        let quiet = SidebarModel::capture(&state, None).lines();
        assert!(quiet.iter().all(|line| !line.contains("capture")), "{quiet:?}");
        state.tabs[0].capture_flags = 1;
        state.tabs[2].capture_flags = 2 | 4;
        let model = SidebarModel::capture(&state, None);
        assert_eq!(model.today[0].capture.label().as_deref(), Some("Using your camera"));
        assert!(!model.today[1].capture.is_active());
        assert_eq!(model.saved[0].entry.capture.label().as_deref(), Some("Using your microphone, sharing your screen"));
        assert!(!model.favorites[0].capture.is_active(), "an unbound favourite captures nothing");
        let lines = model.lines();
        assert!(lines.iter().any(|line| line.starts_with("today") && line.contains("capture(Using your camera)")), "{lines:?}");
    }

    /// A change in window state is a change in the lines: what the gate
    /// logs as a transition.
    #[test]
    fn lines_change_exactly_with_the_facts() {
        let mut state = window();
        let before = SidebarModel::capture(&state, None).lines();
        assert_eq!(before, SidebarModel::capture(&state, None).lines(), "a capture is deterministic");
        state.active_tab_id = Some(key(2));
        let after = SidebarModel::capture(&state, None).lines();
        let changed: Vec<_> = after.iter().filter(|line| !before.contains(line)).collect();
        assert_eq!(changed.len(), 2, "the saved row and Tab 2 change: {changed:?}");
        assert!(changed.iter().any(|line| line.starts_with("today") && line.contains("\"Tab 2\" active")), "{changed:?}");
    }
}
