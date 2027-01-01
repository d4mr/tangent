//! Sidebar list sections: the reading list. Its collapse/overflow flags live on
//! [`SidebarState`].

use super::*;

/// The section's accessible name (and its header's).
pub(super) const READING_LIST_LABEL: &str = "Reading list";

/// How many rows the section shows until "more" is pressed.
const READING_LIST_CAP: usize = 6;

/// The rows the section shows of `len`, and what its "more" row offers.
fn reading_list_extent(len: usize, show_all: bool) -> (usize, Option<usize>) {
    if show_all {
        return (len, None);
    }
    (
        READING_LIST_CAP.min(len),
        Some(len.saturating_sub(READING_LIST_CAP)).filter(|more| *more > 0),
    )
}

/// A row's mark-read control, named for what a press does.
pub(super) fn reading_mark_label(title: &str, is_read: bool) -> String {
    format!(
        "Mark {title} as {}",
        if is_read { "unread" } else { "read" }
    )
}

pub(super) fn reading_remove_label(title: &str) -> String {
    format!("Remove {title} from Reading list")
}

/// What a row shows: the title (its URL while it has none), the host and
/// the host's first letter.
fn reading_row_text(entry: &crate::state::ReadingListEntry) -> (String, String, String) {
    let host = format_url(&entry.url);
    let title = if entry.title.is_empty() {
        entry.url.clone()
    } else {
        entry.title.clone()
    };
    let monogram = host
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    (title, host, monogram)
}

/// A press on the section the sidebar view keeps the state of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ReadingListPress {
    ToggleCollapsed,
    ShowAll,
}

/// The section as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingListProjection {
    pub collapsed: bool,
    pub unread: usize,
    pub rows: Vec<ReadingListRow>,
    pub more: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingListRow {
    pub url: String,
    pub title: String,
    pub host: String,
    pub monogram: String,
    pub is_read: bool,
}

impl SidebarState {
    /// The header's press: fold or unfold, a fold forgetting "more".
    fn toggle_reading_list(&mut self) {
        self.rl_collapsed = !self.rl_collapsed;
        if self.rl_collapsed {
            self.rl_show_all = false;
        }
    }

    fn show_all_reading_list(&mut self) {
        self.rl_show_all = true;
    }

    /// The section for the sidebar: none while it has nothing to show, or in a
    /// sealed window (no durable surfaces).
    pub(crate) fn reading_list_projection(&self) -> Option<ReadingListProjection> {
        let state = self.state.borrow();
        if state.reading_list.is_empty() || state.seal.refuses_durable() {
            return None;
        }
        let list = &state.reading_list;
        let (visible, more) = reading_list_extent(list.len(), self.rl_show_all);
        let rows = list
            .iter()
            .take(visible)
            .map(|entry| {
                let (title, host, monogram) = reading_row_text(entry);
                ReadingListRow {
                    url: entry.url.clone(),
                    title,
                    host,
                    monogram,
                    is_read: entry.is_read,
                }
            })
            .collect();
        Some(ReadingListProjection {
            collapsed: self.rl_collapsed,
            unread: list.iter().filter(|entry| !entry.is_read).count(),
            rows,
            more,
        })
    }

    pub(crate) fn reading_list_from_chrome(&mut self, press: ReadingListPress) {
        match press {
            ReadingListPress::ToggleCollapsed => self.toggle_reading_list(),
            ReadingListPress::ShowAll => self.show_all_reading_list(),
        }
    }
}
