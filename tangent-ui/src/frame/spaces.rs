//! Spaces rail and space icon picker.
//!
//! The rail's layout math, and the icon picker: a root-level overlay whose
//! state is [`IconPickerState`]. Space SWITCHING by gesture lives in
//! frame/swipe.rs.

use super::*;
use crate::host_event::HostEvent;

/// The icon picker's names.
pub(crate) const ICON_PICKER_TITLE: &str = "Choose an Icon";
pub(crate) const ICON_PICKER_RESULTS: &str = "Icon results";
pub(crate) const ICON_PICKER_CLEAR_LABEL: &str = "Remove Icon";
/// The panel's width.
pub(crate) const ICON_PICKER_WIDTH: f32 = 352.0;
/// The nine emoji groups: the Phosphor mark, the group, and its name.
pub(crate) const EMOJI_CATEGORIES: [(&str, u8, &str); 9] = [
    ("smiley", 0, "Smileys"),
    ("user-circle", 1, "People"),
    ("paw-print", 2, "Animals"),
    ("hamburger", 3, "Food"),
    ("airplane-tilt", 4, "Travel"),
    ("trophy", 5, "Activities"),
    ("lightbulb", 6, "Objects"),
    ("heart", 7, "Symbols"),
    ("flag", 8, "Flags"),
];

/// One result of the picker's grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IconCell {
    /// What choosing it stores.
    pub value: String,
    pub name: &'static str,
}

/// The icon picker's facts for the drawn picker.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IconPickerProjection {
    /// Open, not leaving.
    pub interactive: bool,
    pub visibility: f32,
    /// Counts each time the search starts over and takes the keyboard.
    pub reset: u64,
    pub tab: crate::state::IconPickerTab,
    pub group: u8,
    pub selected: String,
    pub placeholder: &'static str,
    pub panel_left: f32,
    pub pointer_left: f32,
    pub cells: std::rc::Rc<[IconCell]>,
}

/// A press, edit or key on the icon picker.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum IconPress {
    Query(String),
    /// Enter: the first result.
    Submit,
    Tab(crate::state::IconPickerTab),
    /// The Tab key: the other tab.
    SwitchTab,
    Group(u8),
    Choose(String),
    Clear,
    Dismiss,
}

/// The media chip's control names.
pub(crate) const MEDIA_PREVIOUS_LABEL: &str = "Previous track";
pub(crate) const MEDIA_PLAY_LABEL: &str = "Play";
pub(crate) const MEDIA_PAUSE_LABEL: &str = "Pause";
pub(crate) const MEDIA_NEXT_LABEL: &str = "Next track";

/// What the chip shows for `media`.
pub(crate) fn media_title(media: &crate::state::MediaStatus) -> String {
    if media.title.is_empty() { "Playing media".to_string() } else { media.title.clone() }
}

/// The name of the chip's artwork, which goes to the playing tab.
pub(crate) fn media_select_label(title: &str) -> String {
    format!("Go to {title}")
}

impl BrowserFrame {
    pub fn open_icon_picker(
        &mut self,
        target: crate::state::IconPickerTarget,
    ) {
        self.close_transient_ui();
        let current_icon = match &target {
            crate::state::IconPickerTarget::Space(space_id) => BROWSER.with(|browser| {
                browser
                    .borrow()
                    .spaces
                    .iter()
                    .find(|space| space.id == *space_id)
                    .map(|space| space.icon.clone())
                    .unwrap_or_default()
            }),
            crate::state::IconPickerTarget::SavedFolder(folder_id) => self
                .state
                .borrow()
                .saved_tabs
                .iter()
                .find(|row| row.space_id() == folder_id.space_uuid() && folder_id.matches_key(&row.key()))
                .map(|row| row.icon.clone())
                .unwrap_or_default(),
            crate::state::IconPickerTarget::Draft => self
                .space_draft
                .borrow()
                .draft()
                .map(|draft| draft.icon.clone())
                .unwrap_or_default(),
        };
        let mut state = self.state.borrow_mut();
        state.open_icon_picker(target);
        state.icon_picker_query.clear();
        state.icon_picker_tab = match crate::space_icon::parse(&current_icon) {
            crate::space_icon::SpaceIconValue::Emoji(_) => crate::state::IconPickerTab::Emoji,
            _ => crate::state::IconPickerTab::Icons,
        };
        if let Some(emoji) = crate::generated::emojis::ALL
            .iter()
            .find(|emoji| emoji.value == current_icon)
        {
            state.icon_picker_emoji_group = emoji.group;
        }
        drop(state);
        self.reset_icon_picker_search();
    }

    pub(super) fn close_icon_picker(&mut self) {
        // The query stays for the exit; opening clears it.
        let target = self.state.borrow_mut().take_icon_picker();
        if target.is_some() {
        }
    }

    pub(super) fn choose_icon(&mut self, value: &str) {
        let target = self.state.borrow().icon_picker_target().cloned();
        match target {
            Some(crate::state::IconPickerTarget::Space(space_id)) => {
                self.emit(HostEvent::SpaceIconChanged {
                    space_id: space_id.to_string(),
                    value: value.to_string(),
                });
            }
            Some(crate::state::IconPickerTarget::SavedFolder(folder_id)) => {
                self.emit(HostEvent::SavedFolderIconChanged {
                    target: folder_id,
                    value: value.to_string(),
                });
            }
            Some(crate::state::IconPickerTarget::Draft) => {
                self.space_draft
                    .borrow_mut()
                    .edit(|draft| draft.icon = value.to_string());
            }
            None => {}
        }
        self.close_icon_picker();
    }

    fn set_icon_picker_group(&mut self, group: u8) {
        {
            let mut state = self.state.borrow_mut();
            state.icon_picker_emoji_group = group;
            state.icon_picker_query.clear();
        }
        self.reset_icon_picker_search();
    }

    fn reset_icon_picker_search(&mut self) {
        self.icon_picker.reset += 1;
    }

    fn set_icon_picker_tab(
        &mut self,
        tab: crate::state::IconPickerTab,
    ) {
        {
            let mut state = self.state.borrow_mut();
            state.icon_picker_tab = tab;
            state.icon_picker_query.clear();
        }
        self.reset_icon_picker_search();
    }

    /// Tab: the other tab.
    fn switch_icon_picker_tab(&mut self) {
        let tab = match self.state.borrow().icon_picker_tab {
            crate::state::IconPickerTab::Icons => crate::state::IconPickerTab::Emoji,
            crate::state::IconPickerTab::Emoji => crate::state::IconPickerTab::Icons,
        };
        self.set_icon_picker_tab(tab);
    }

    /// The picker as it is drawn, while it is mounted. The results are the
    /// grid's own filters, kept until the tab, query or group moves.
    pub(crate) fn icon_picker_projection(&self) -> Option<IconPickerProjection> {
        if !self.icon_picker.presence.is_mounted() {
            return None;
        }
        let (query, tab, group, width) = {
            let state = self.state.borrow();
            (state.icon_picker_query.clone(), state.icon_picker_tab, state.icon_picker_emoji_group, f32::from(state.effective_sidebar_width()))
        };
        let (selected, panel_left, pointer_left) = self.icon_picker_anchor(self.icon_picker.shown.clone(), width);
        let mut cache = self.icon_picker.cells.borrow_mut();
        let fresh = cache.as_ref().is_some_and(|(t, q, g, _)| *t == tab && *q == query && *g == group);
        if !fresh {
            let cells: Vec<IconCell> = match tab {
                crate::state::IconPickerTab::Icons => filtered_phosphor_icons(&query)
                    .into_iter()
                    .map(|icon| IconCell { value: format!("phosphor:{}", icon.name), name: icon.name })
                    .collect(),
                crate::state::IconPickerTab::Emoji => filtered_emojis(&query, group)
                    .into_iter()
                    .map(|emoji| IconCell { value: emoji.value.to_string(), name: emoji.name })
                    .collect(),
            };
            *cache = Some((tab, query.clone(), group, cells.into()));
        }
        let cells = cache.as_ref().map(|(_, _, _, cells)| cells.clone())?;
        Some(IconPickerProjection {
            interactive: self.icon_picker.presence.is_open(),
            visibility: self.icon_picker.presence.visibility(),
            reset: self.icon_picker.reset,
            tab,
            group,
            selected,
            placeholder: match tab {
                crate::state::IconPickerTab::Icons => "Search 1,500+ icons…",
                crate::state::IconPickerTab::Emoji => "Search every emoji…",
            },
            panel_left,
            pointer_left,
            cells,
        })
    }

    /// A press, edit or key on the picker.
    pub(crate) fn icon_picker_from_chrome(&mut self, press: IconPress) {
        match press {
            IconPress::Query(query) => {
                self.state.borrow_mut().icon_picker_query = query;
            }
            IconPress::Submit => {
                if let Some(value) = self.first_filtered_space_icon() {
                    self.choose_icon(&value);
                }
            }
            IconPress::Tab(tab) => self.set_icon_picker_tab(tab),
            IconPress::SwitchTab => self.switch_icon_picker_tab(),
            IconPress::Group(group) => self.set_icon_picker_group(group),
            IconPress::Choose(value) => self.choose_icon(&value),
            IconPress::Clear => self.choose_icon(""),
            IconPress::Dismiss => self.close_icon_picker(),
        }
    }

}

/// The icon picker's presentation: its motion, the target it shows (kept
/// through the exit, after [`WindowState`]'s target is gone), how many times
/// its search has started over, and the grid's cached results.
#[derive(Default)]
pub(super) struct IconPickerState {
    pub(super) presence: anim::Presence,
    pub(super) shown: Option<crate::state::IconPickerTarget>,
    pub(super) reset: u64,
    /// The grid's results, for this tab, query and group.
    cells: RefCell<Option<(crate::state::IconPickerTab, String, u8, Rc<[IconCell]>)>>,
}

const MAX_PICKER_RESULTS: usize = 320;

fn icon_feature_rank(name: &str) -> usize {
    crate::generated::space_icons::FEATURED
        .iter()
        .position(|icon| icon.name == name)
        .unwrap_or(usize::MAX)
}

fn icon_intent_rank(query: &str, name: &str) -> usize {
    let preferred: &[&str] = match query {
        "home" | "personal" | "family" => &["house", "users-three", "heart"],
        "work" | "job" | "office" => &["briefcase", "building-office", "laptop"],
        "gym" | "workout" | "fitness" => &["barbell", "person-simple-run", "heartbeat"],
        "travel" | "trip" | "vacation" => &["airplane", "suitcase-rolling", "map-trifold"],
        "beach" | "tropical" => &["tree-palm", "waves", "island"],
        "study" | "school" | "college" => &["graduation-cap", "books", "student"],
        "code" | "coding" | "developer" => &["code", "terminal-window", "brackets-curly"],
        "money" | "finance" | "budget" => &["wallet", "bank", "chart-line-up"],
        "cooking" | "kitchen" | "recipes" => &["cooking-pot", "fork-knife", "chef-hat"],
        "trash" | "junk" | "delete" | "bin" => &["trash-simple", "trash", "archive"],
        _ => &[],
    };
    preferred
        .iter()
        .position(|preferred| *preferred == name)
        .unwrap_or(usize::MAX)
}

/// Search for "Arc" to find together the symbols an imported space can have.
/// Each is an ordinary Tangent icon, for any space.
pub(super) const ARC_PICKS: &[&str] = &[
    "star", "bookmark-simple", "heart", "flag", "lightning", "triangle", "asterisk", "bell",
    "lightbulb", "shapes", "squares-four", "dots-nine", "stack", "database", "cards", "copy",
    "folder", "tray", "calendar", "envelope", "check-square", "file", "book-open", "chat-circle-dots",
    "users", "terminal-window", "wrench", "square", "egg", "circle", "moon", "sun",
    "planet", "leaf", "cloud", "paw-print", "basket", "gift", "bed", "fork-knife",
    "barbell", "airplane", "music-notes", "palette", "video-camera", "bandaids", "code", "baseball",
    "cloud-fog", "map-trifold", "campfire", "pizza", "skull", "receipt", "thumbs-up", "train",
];

fn filtered_phosphor_icons(query: &str) -> Vec<&'static crate::generated::space_icons::SpaceIcon> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return crate::generated::space_icons::FEATURED.iter().collect();
    }

    let terms: Vec<&str> = query.split_whitespace().collect();
    let mut matches: Vec<_> = crate::generated::space_icons::ALL
        .iter()
        .filter(|icon| terms.iter().all(|term| icon.search.contains(term)))
        .collect();
    matches.sort_by(|a, b| {
        let score = |icon: &crate::generated::space_icons::SpaceIcon| {
            let name_score = if icon.name == query {
                0
            } else if icon.name.starts_with(&query) {
                1
            } else if icon.name.contains(&query) {
                2
            } else {
                3
            };
            (
                icon_intent_rank(&query, icon.name),
                name_score,
                icon_feature_rank(icon.name),
                icon.name,
            )
        };
        score(a).cmp(&score(b))
    });
    if query == "arc" {
        // Preserve ordinary substring results (archive, architecture, etc.).
        matches.retain(|icon| !ARC_PICKS.contains(&icon.name));
        let catalog = crate::generated::space_icons::ALL;
        matches.splice(..0, ARC_PICKS.iter().filter_map(|name| {
            catalog.binary_search_by_key(name, |icon| icon.name).ok().map(|i| &catalog[i])
        }));
    }
    matches.truncate(MAX_PICKER_RESULTS);
    matches
}

fn filtered_emojis(query: &str, group: u8) -> Vec<&'static crate::generated::emojis::Emoji> {
    let query = query.trim().to_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    crate::generated::emojis::ALL
        .iter()
        .filter(|emoji| {
            if query.is_empty() {
                emoji.group == group && emoji.browse
            } else {
                terms
                    .iter()
                    .all(|term| emoji.name.contains(term) || emoji.value.contains(term))
            }
        })
        .take(MAX_PICKER_RESULTS)
        .collect()
}

impl BrowserFrame {
    pub(super) fn first_filtered_space_icon(&self) -> Option<String> {
        let state = self.state.borrow();
        match state.icon_picker_tab {
            crate::state::IconPickerTab::Icons => filtered_phosphor_icons(&state.icon_picker_query)
                .first()
                .map(|icon| format!("phosphor:{}", icon.name)),
            crate::state::IconPickerTab::Emoji => {
                filtered_emojis(&state.icon_picker_query, state.icon_picker_emoji_group)
                    .first()
                    .map(|emoji| emoji.value.to_string())
            }
        }
    }

    /// The icon the picker's target wears, and where its panel and caret
    /// stand so the caret follows that space on the rail.
    fn icon_picker_anchor(
        &self,
        picker_target: Option<crate::state::IconPickerTarget>,
        sidebar_width: f32,
    ) -> (String, f32, f32) {
        let (selected, rail_position, rail_count) = match picker_target {
            Some(crate::state::IconPickerTarget::Space(space_id)) => BROWSER.with(|browser| {
                let browser = browser.borrow();
                let position = browser
                    .spaces
                    .iter()
                    .position(|space| space.id == space_id)
                    .unwrap_or(0);
                let selected = browser
                    .spaces
                    .iter()
                    .find(|space| space.id == space_id)
                    .map(|space| space.icon.clone())
                    .unwrap_or_default();
                (selected, position, browser.spaces.len().max(1))
            }),
            Some(crate::state::IconPickerTarget::SavedFolder(folder_id)) => {
                let selected = self
                    .state
                    .borrow()
                    .saved_tabs
                    .iter()
                    .find(|row| row.space_id() == folder_id.space_uuid() && folder_id.matches_key(&row.key()))
                    .map(|row| row.icon.clone())
                    .unwrap_or_default();
                (selected, 0, 1)
            }
            Some(crate::state::IconPickerTarget::Draft) => {
                let selected = self
                    .space_draft
                    .borrow()
                    .draft()
                    .map(|draft| draft.icon.clone())
                    .unwrap_or_default();
                BROWSER.with(|browser| {
                    let count = browser.borrow().spaces.len();
                    (selected, count, count + 1)
                })
            }
            None => (String::new(), 0, 1),
        };

        // The rail's icon run is centered and uses 28px items + the theme's
        // small gap. Reconstruct that anchor so the popover pointer follows
        // whichever space is being edited.
        let rail_step = 28.0 + f32::from(self.theme.space.sm);
        let anchor_x = sidebar_width / 2.0
            - (rail_count.saturating_sub(1) as f32 * rail_step / 2.0)
            + rail_position as f32 * rail_step;
        let panel_width = ICON_PICKER_WIDTH;
        let panel_left = (anchor_x - panel_width / 2.0).max(12.0);
        let pointer_left = (anchor_x - panel_left - 10.0).clamp(20.0, panel_width - 40.0);
        (selected, panel_left, pointer_left)
    }

}

#[cfg(test)]
mod picker_tests {
    use super::*;

    #[test]
    fn arc_symbols_are_distinct_searchable_and_drawable() {
        let icons = filtered_phosphor_icons(" Arc ");
        assert_eq!(ARC_PICKS.len(), 56);
        let mut seen = std::collections::HashSet::new();
        for (index, name) in ARC_PICKS.iter().enumerate() {
            assert_eq!(icons[index].name, *name);
            assert!(seen.insert(name));
            assert!(secant_kit::chrome::phosphor(name).is_some(), "{name}");
        }
        assert!(icons.iter().any(|icon| icon.name == "archive"));
    }

    #[test]
    fn common_workspace_intents_rank_useful_icons_first() {
        for (query, expected) in [
            ("home", "house"),
            ("work", "briefcase"),
            ("gym", "barbell"),
            ("travel", "airplane"),
            ("beach", "tree-palm"),
            ("study", "graduation-cap"),
            ("code", "code"),
            ("money", "wallet"),
            ("cooking", "cooking-pot"),
        ] {
            let results = filtered_phosphor_icons(query);
            let first = results
                .first()
                .unwrap_or_else(|| panic!("no result for {query}"));
            assert_eq!(first.name, expected, "unexpected first result for {query}");
        }
    }

    #[test]
    fn multi_token_search_requires_every_term() {
        let results = filtered_phosphor_icons("travel map");
        assert!(!results.is_empty());
        assert!(
            results
                .iter()
                .all(|icon| icon.search.contains("travel") && icon.search.contains("map"))
        );
    }

    #[test]
    fn full_catalog_and_emoji_data_are_present() {
        assert!(crate::generated::space_icons::ALL.len() > 1_400);
        assert!(crate::generated::emojis::ALL.len() > 3_500);
    }
}
