//! The Library — a [`SidebarState`] surface that replaces the sidebar
//! with a rail of sections (Media / Downloads / Spaces / Archive) — plus the
//! bottom-left button that opens it and the root-side `open_library`
//! delegate (opening the library must displace the HISTORY panel, a sibling
//! entity only the root can reach). Spaces is the root's full-window overview
//! (frame/library_overview.rs).
//!
//! The search state lives on the sidebar (`SidebarState::downloads_panel`); the
//! library open/close state stays in [`WindowState`] because
//! `effective_sidebar_width` (state.rs) reads it: the panel is
//! `max(sidebar_width, LIBRARY_MIN_WIDTH)` wide and EASES between the
//! sidebar's width and that target on the strip slide's clock, reflowing the
//! island smoothly. A collapsed sidebar expands from its 8px edge.

use super::*;
use crate::host_event::{DownloadCommand, HostEvent};
use crate::state::{ArchiveState, DownloadKind, DownloadRow, DownloadState, DownloadsPanel, LibrarySection};
use crate::ui_types::{Hsla};

impl BrowserFrame {
    /// Open the Library: the tab strip slides right to reveal it. Root
    /// delegate: FIRST close the history browse panel — the library displaces
    /// it, silently — THEN open the library inside the
    /// sidebar view. Kept on the frame so the command executor
    /// (`BrowserFrame::run_command`) reaches it like every other surface.
    pub(super) fn open_library(
        &mut self,
        section: LibrarySection,
    ) {
        self.history_panel.force_close();
        self.sidebar.open_library(section);
    }
}

impl SidebarState {
    /// Immediate foreign displacement for the create-Space command. The FTUX
    /// must use the ordinary sidebar width, not Library's animated
    /// projection, and no downloads input may keep the host keyboard grab.
    pub(super) fn force_close_library_for_space_draft(&mut self) {
        self.leave_archive();
        let was_open = {
            let mut state = self.state.borrow_mut();
            state.library.take().is_some()
        };
        self.downloads_panel = None;
        if was_open {
            self.bridge.emit(HostEvent::DownloadsClosed);
            // The state borrow is gone before this host callback can re-enter.
            WindowState::report_viewport_geometry(&self.state);
        }
    }

    /// Open the Library: the tab strip slides right to reveal it. The
    /// search field is seeded and focused — the host runs the initial
    /// enumeration on downloads_opened. Reached through the
    /// `BrowserFrame::open_library` delegate above.
    pub(super) fn open_library(
        &mut self,
        section: LibrarySection,
    ) {
        self.leave_archive();
        {
            let mut s = self.state.borrow_mut();
            // The width ease starts from whatever the panel column measures
            // RIGHT NOW (the sidebar width, 8 when collapsed, or a mid-flight
            // value on a reopen during the close slide), so it never snaps.
            let from_width = f32::from(s.effective_sidebar_width());
            s.download_arrival = None;
            s.library = Some(crate::state::LibraryState::opening(
                section,
                from_width,
                s.library.as_ref(),
            ));
        }
        self.downloads_panel = Some(DownloadsPanel::default());
        self.reset_downloads_search();
        // First frame of the width ease; the root render re-reports every
        // frame while the slide runs, so the island reflow tracks it.
        WindowState::report_viewport_geometry(&self.state);
        self.bridge.emit(HostEvent::DownloadsOpened);
        if section == LibrarySection::Archive {
            self.bridge.emit(HostEvent::ArchiveQuery { query: String::new() });
        }
        self.prepare_overview(section);
    }

    /// The Archive leaves the screen: the host stops keeping it current.
    fn leave_archive(&self) {
        let shown = self.state.borrow().library.as_ref()
            .is_some_and(|lib| lib.is_open() && lib.section == LibrarySection::Archive);
        if shown {
            self.bridge.emit(HostEvent::ArchiveClosed);
        }
    }

    fn prepare_overview(&self, section: LibrarySection) {
        if section == LibrarySection::Spaces
            && self.state.borrow().presented_spaces().iter().any(|space| !space.host_bound)
        {
            self.bridge.emit(HostEvent::SpacesOverviewOpened);
        }
    }

    /// Switch the open Library to another section. A keyed switch (⌘1-4,
    /// a keyboard press on the rail) lands at once; a click slides the
    /// rail's plate there on the shared spring.
    pub(super) fn set_library_section(
        &mut self,
        section: LibrarySection,
        keyed: bool,
    ) {
        if self.library_section() == Some(section) {
            return;
        }
        self.leave_archive();
        let changed = {
            let mut s = self.state.borrow_mut();
            match s.library.as_mut() {
                Some(lib) if lib.section != section => {
                    if section == LibrarySection::Spaces {
                        lib.return_section = lib.section;
                    }
                    lib.section = section;
                    true
                }
                _ => false,
            }
        };
        if !changed {
            return;
        }
        // A fresh search per section visit.
        if let Some(p) = self.downloads_panel.as_mut() {
            *p = DownloadsPanel::default();
        }
        self.reset_downloads_search();
        self.prepare_overview(section);
        // Re-run the unfiltered enumeration on re-entry.
        self.query_section(section, String::new());
    }

    fn query_section(&self, section: LibrarySection, query: String) {
        match section {
            LibrarySection::Spaces => {}
            LibrarySection::Archive => self.bridge.emit(HostEvent::ArchiveQuery { query }),
            LibrarySection::Media | LibrarySection::Downloads => {
                self.bridge.emit(HostEvent::DownloadsQuery { query });
            }
        }
    }

    /// Close the Library: arm the reverse slide (the strip returns); keys go
    /// back to the page. The render drains `library` at slide end.
    pub(super) fn close_downloads_panel(&mut self) {
        self.leave_archive();
        {
            let mut s = self.state.borrow_mut();
            let width = f32::from(s.effective_sidebar_width());
            if let Some(lib) = s.library.as_mut() {
                lib.close(width);
            }
        }
        self.downloads_panel = None;
        self.bridge.emit(HostEvent::DownloadsClosed);
    }

    /// A fresh search field: the Secant field empties and takes focus where
    /// the section shows it (Spaces has none).
    fn reset_downloads_search(&mut self) {
        self.lib_search_fresh += 1;
    }

    /// The search field's text changed: re-query the host.
    pub(super) fn downloads_search_changed(&mut self, query: String) {
        let Some(p) = self.downloads_panel.as_mut() else {
            return;
        };
        if p.input == query {
            return;
        }
        p.input = query.clone();
        p.selection = 0;
        p.confirm_clear = false;
        if let Some(section) = self.library_section() {
            self.query_section(section, query);
        }
    }

    /// The section on screen, while the Library is open.
    fn library_section(&self) -> Option<LibrarySection> {
        self.state.borrow().library.as_ref().map(|lib| lib.section)
    }

    /// The items the open section lists, in screen order: what the keyboard
    /// arms and Enter opens. Downloads honours the kind filter; Media shows
    /// images and video.
    fn section_items(&self) -> Vec<DownloadRow> {
        let state = self.state.borrow();
        let rows = &state.downloads_list;
        match self.library_section() {
            Some(LibrarySection::Downloads) => {
                let kind = self.downloads_panel.as_ref().and_then(|p| p.kind);
                let settled = settled_downloads(rows, &state.active_downloads);
                visible_downloads(&settled, kind).cloned().collect()
            }
            Some(LibrarySection::Media) => media_rows(rows).cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// Enter in the search field: open the armed item (the first one when
    /// none is armed) and close.
    pub(super) fn open_armed_download(&mut self) {
        let selection = self.downloads_panel.as_ref().map_or(0, |p| p.selection);
        if self.library_section() == Some(LibrarySection::Archive) {
            let id = self.state.borrow().archive.rows.get(selection.max(1) - 1).map(|row| row.id.clone());
            if let Some(id) = id {
                self.open_archived(id);
            }
            return;
        }
        let items = self.section_items();
        if let Some(id) = armed_download_id(&items, selection) {
            self.open_download(id);
        }
    }

    fn open_download(&mut self, id: u32) {
        self.bridge.emit(HostEvent::DownloadsOpen { id });
        self.close_downloads_panel();
    }

    /// Bring an archived tab back. The host shows it, so the Library closes.
    fn open_archived(&mut self, id: String) {
        self.bridge.emit(HostEvent::ArchiveOpen { id });
        self.close_downloads_panel();
    }

    /// Clear All, which asks once more, and the two answers.
    fn clear_archive(&mut self, step: ClearArchive) {
        if let Some(p) = self.downloads_panel.as_mut() {
            p.confirm_clear = step == ClearArchive::Ask;
        }
        if step == ClearArchive::Yes {
            self.bridge.emit(HostEvent::ArchiveClear);
        }
    }

    pub(super) fn set_filter(&mut self, kind: Option<DownloadKind>) {
        if let Some(p) = self.downloads_panel.as_mut() {
            if p.kind != kind {
                p.selection = 0;
                    }
            p.kind = kind;
        }
    }

    /// One key on the open Library: Escape (the kind menu, else the
    /// Library), Cmd-1 to 4, the arrows and Cmd-Backspace.
    pub(super) fn downloads_key(&mut self, key: &str, platform: bool) {
        if key == "escape" {
            if self.downloads_panel.as_ref().is_some_and(|p| p.confirm_clear) {
                self.clear_archive(ClearArchive::No);
                return;
            }
            self.close_downloads_panel();
            return;
        }
        if platform {
            let section = match key {
                "1" => Some(LibrarySection::Media),
                "2" => Some(LibrarySection::Downloads),
                "3" => Some(LibrarySection::Spaces),
                "4" => Some(LibrarySection::Archive),
                _ => None,
            };
            if let Some(section) = section {
                self.set_library_section(section);
                return;
            }
        }
        let Some(section) = self.library_section() else {
            return;
        };
        let items = self.section_items();
        let count = if section == LibrarySection::Archive { self.state.borrow().archive.rows.len() } else { items.len() };
        let columns = if section == LibrarySection::Media { MEDIA_COLUMNS } else { 1 } as isize;
        let Some(panel) = self.downloads_panel.as_mut() else {
            return;
        };
        let current = panel.selection;
        // Left/right move the caret while there is text to edit.
        let grid_keys = columns > 1 && panel.input.is_empty();
        let next = match key {
            "down" => step_selection(current, columns, count),
            "up" => step_selection(current, -columns, count),
            "right" if grid_keys => step_selection(current, 1, count),
            "left" if grid_keys => step_selection(current, -1, count),
            "backspace" if platform && current > 0 => {
                if section == LibrarySection::Archive {
                    let id = self.state.borrow().archive.rows.get(current - 1).map(|row| row.id.clone());
                    if let Some(id) = id {
                        self.bridge.emit(HostEvent::ArchiveRemove { id });
                    }
                    return;
                }
                if let Some(row) = items.get(current - 1).filter(|row| row.removable()) {
                    self.bridge.emit(HostEvent::DownloadsRemove { id: row.id });
                }
                return;
            }
            _ => return,
        };
        panel.selection = next;
    }

    fn send_download_command(&mut self, id: u32, command: DownloadCommand) {
        self.bridge.emit(HostEvent::DownloadsCommand { id, command });
    }

    fn show_more_downloads(&mut self) {
        self.bridge.emit(if self.library_section() == Some(LibrarySection::Archive) {
            HostEvent::ArchiveShowMore
        } else {
            HostEvent::DownloadsShowMore
        });
    }

}

/// The open Library as its panel shows it: the section, the strip's slide, the
/// search, the filter and the section's items in screen order, each already
/// worded (day headers, subtitles). The sidebar state stays the authority.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LibraryProjection {
    pub section: LibrarySection,
    /// How far the strip has slid off the panel, and the panel's width.
    pub shift: f32,
    pub panel_width: f32,
    /// Opening or open, not leaving: its parts take input.
    pub interactive: bool,
    /// Counts each fresh search (an opening, a section switch): the field
    /// starts empty and takes focus once for each.
    pub search_fresh: u64,
    pub input: String,
    /// The kind in force.
    pub kind: Option<DownloadKind>,
    /// The kinds to filter by, `None` (All) first, when more than one is
    /// present.
    pub filter: Option<Vec<Option<DownloadKind>>>,
    /// Every live download, above the day groups.
    pub live: Vec<LiveDownload>,
    pub items: Vec<LibraryItem>,
    /// "Show more", while the host holds matches this window has no row for.
    pub show_more: Option<String>,
    /// What an empty section says: a search with no match, or what the
    /// section is for (title, body, the fanned kinds).
    pub empty: Option<LibraryEmpty>,
    /// The Archive's line above its rows: how many there are and Clear All,
    /// or its question. None while searching or with nothing to clear.
    pub clear: Option<ArchiveHeader>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ArchiveHeader {
    /// "12 tabs, kept for 30 days".
    Count(String),
    /// "Remove all 12 tabs?"
    Confirm(String),
}

/// Clear All asks before it removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClearArchive {
    Ask,
    Yes,
    No,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryItem {
    /// A day header, and whether it is the first.
    Header(String, bool),
    /// A download row: id, name, subtitle, kind, armed, thumbnail, the
    /// commands the host accepts for it now, and whether it may be removed.
    Row {
        id: u32,
        filename: String,
        subtitle: String,
        kind: DownloadKind,
        armed: bool,
        icon: Option<crate::state::Png>,
        commands: Vec<DownloadCommand>,
        removable: bool,
    },
    /// An archived tab: id, title, "site · time", icon.
    Archived { id: String, title: String, subtitle: String, armed: bool, icon: Option<crate::state::Png> },
    /// A Media tile: id, name, kind, armed, thumbnail.
    Tile { id: u32, filename: String, kind: DownloadKind, armed: bool, icon: Option<crate::state::Png> },
}

/// One in-flight download as the Secant panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveDownload {
    pub id: u32,
    pub filename: String,
    pub kind: DownloadKind,
    pub fraction: Option<f32>,
    pub status: String,
    pub paused: bool,
    pub icon: Option<crate::state::Png>,
    pub commands: Vec<DownloadCommand>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryEmpty {
    NoMatch(String),
    Nothing { kinds: [DownloadKind; 3], title: &'static str, body: &'static str },
    Archive { title: &'static str, body: &'static str },
}

/// A press, edit or key on the Library's panel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryPress {
    /// Back to tabs.
    Close,
    /// Leave the full-window overview without closing the panel.
    BackFromSpaces,
    /// A section, by pointer.
    Section(LibrarySection),
    /// The search field holds this now.
    Search(String),
    /// Enter in the search field.
    OpenArmed,
    /// The kind to filter by, or `None` for all of them.
    Filter(Option<DownloadKind>),
    Open(u32),
    Remove(u32),
    OpenArchived(String),
    RemoveArchived(String),
    ClearArchive(ClearArchive),
    /// A download control: what the host is asked to do with this download.
    Command(u32, DownloadCommand),
    /// The next page of rows.
    ShowMore,
    /// A key the panel routes (`downloads_key`).
    Key(String, bool),
}

impl SidebarState {
    pub(crate) fn library_projection(&self) -> Option<LibraryProjection> {
        let state = self.state.borrow();
        let lib = state.library.clone()?;
        let panel_width = f32::from(state.sidebar_width).max(crate::state::LIBRARY_MIN_WIDTH);
        let shift = panel_width * lib.reveal();
        let panel = self.downloads_panel.clone().unwrap_or_default();
        // A live download is shown once, above the day groups, and the filter
        // counts only what settled.
        let downloads = settled_downloads(&state.downloads_list, &state.active_downloads);
        let show_more = if lib.section == LibrarySection::Archive {
            show_more_label(state.archive.rows.len(), state.archive.total)
        } else {
            show_more_label(state.downloads_list.len(), state.downloads_total)
        };
        let now = local_now();
        let mut items = Vec::new();
        let mut filter = None;
        let mut live = Vec::new();
        let mut empty = None;
        let mut clear = None;
        match lib.section {
            LibrarySection::Downloads => {
                let mut counts: Vec<(DownloadKind, usize)> = DownloadKind::ALL
                    .iter()
                    .map(|kind| (*kind, downloads.iter().filter(|r| DownloadKind::of(r) == *kind).count()))
                    .filter(|(_, n)| *n > 0)
                    .collect();
                counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                if counts.len() > 1 || panel.kind.is_some() {
                    filter = Some(std::iter::once(None).chain(counts.iter().map(|(k, _)| Some(*k))).collect());
                }
                live = state
                    .active_downloads
                    .iter()
                    .map(|dl| LiveDownload {
                        id: dl.id,
                        filename: dl.filename.clone(),
                        kind: DownloadKind::of(dl),
                        fraction: dl.fraction(),
                        status: download_status(dl).unwrap_or_default(),
                        paused: dl.state == DownloadState::Paused,
                        icon: dl.icon_png.clone(),
                        commands: dl.commands().collect(),
                    })
                    .collect();
                let mut last_group = None;
                for (ix, row) in visible_downloads(&downloads, panel.kind).enumerate() {
                    let when = LocalTime::of(row.time_unix_sec);
                    let group = DayGroup::of(&when, &now);
                    if last_group != Some(group) {
                        last_group = Some(group);
                        items.push(LibraryItem::Header(group.label(&now), ix == 0 && live.is_empty()));
                    }
                    let kind = DownloadKind::of(row);
                    let host = row.host.trim_start_matches("www.");
                    let mut details = vec![kind_label(kind, &row.kind)];
                    if !host.is_empty() {
                        details.push(host.to_string());
                    }
                    if row.received_bytes > 0 {
                        details.push(format_bytes(row.received_bytes));
                    }
                    details.push(when.short_label(&now));
                    items.push(LibraryItem::Row {
                        id: row.id,
                        filename: row.filename.clone(),
                        subtitle: download_status(row).unwrap_or_else(|| details.join(" · ")),
                        kind,
                        armed: panel.selection == ix + 1,
                        icon: row.icon_png.clone(),
                        commands: row.commands().collect(),
                        removable: row.removable(),
                    });
                }
                if items.is_empty() && live.is_empty() && show_more.is_none() {
                    empty = Some(if let Some(kind) = panel.kind {
                        LibraryEmpty::NoMatch(format!("No matching {}", kind.plural().to_lowercase()))
                    } else if panel.input.is_empty() {
                        LibraryEmpty::Nothing {
                            kinds: [DownloadKind::Image, DownloadKind::Archive, DownloadKind::Pdf],
                            title: "No downloads yet",
                            body: "Anything you save from the web lands here, sorted by day and searchable.",
                        }
                    } else {
                        LibraryEmpty::NoMatch(format!("Nothing matches “{}”", panel.input.trim()))
                    });
                }
            }
            LibrarySection::Media => {
                for (ix, row) in media_rows(&state.downloads_list).enumerate() {
                    let kind = DownloadKind::of(row);
                    items.push(LibraryItem::Tile {
                        id: row.id,
                        filename: row.filename.clone(),
                        kind,
                        armed: panel.selection == ix + 1,
                        icon: row.icon_png.clone().filter(|_| kind == DownloadKind::Image),
                    });
                }
                if items.is_empty() && show_more.is_none() {
                    empty = Some(if panel.input.is_empty() {
                        LibraryEmpty::Nothing {
                            kinds: [DownloadKind::Image, DownloadKind::Video, DownloadKind::Image],
                            title: "No images or video yet",
                            body: "Pictures and clips you download collect here as a contact sheet.",
                        }
                    } else {
                        LibraryEmpty::NoMatch(format!("Nothing matches “{}”", panel.input.trim()))
                    });
                }
            }
            LibrarySection::Spaces => {}
            LibrarySection::Archive => {
                let archive = &state.archive;
                let mut last_group = None;
                for (ix, row) in archive.rows.iter().enumerate() {
                    let when = LocalTime::of(row.archived_unix_sec);
                    let group = DayGroup::of(&when, &now);
                    if last_group != Some(group) {
                        last_group = Some(group);
                        items.push(LibraryItem::Header(group.label(&now), ix == 0));
                    }
                    let site = if row.panes > 1 { format!("Split of {} tabs", row.panes) } else { row.site.clone() };
                    let when = when.short_label(&now);
                    items.push(LibraryItem::Archived {
                        id: row.id.clone(),
                        title: row.title.clone(),
                        subtitle: if site.is_empty() { when } else { format!("{site} · {when}") },
                        armed: panel.selection == ix + 1,
                        icon: row.favicon.clone(),
                    });
                }
                if archive.total > 0 && panel.input.is_empty() {
                    let count = archive.total;
                    let tabs = if count == 1 { "tab" } else { "tabs" };
                    clear = Some(if panel.confirm_clear {
                        ArchiveHeader::Confirm(if count == 1 { "Remove this tab?".into() } else { format!("Remove all {count} tabs?") })
                    } else {
                        ArchiveHeader::Count(format!("{count} {tabs}, kept for 30 days"))
                    });
                }
                if items.is_empty() {
                    empty = match archive.state {
                        ArchiveState::Loading => None,
                        ArchiveState::Unavailable => Some(LibraryEmpty::Archive {
                            title: "The Archive isn’t available",
                            body: "Tangent can’t read it right now. Unused tabs stay open meanwhile.",
                        }),
                        ArchiveState::Ready if !panel.input.is_empty() => {
                            Some(LibraryEmpty::NoMatch(format!("Nothing matches “{}”", panel.input.trim())))
                        }
                        ArchiveState::Ready if state.seal.refuses_durable() => Some(LibraryEmpty::Archive {
                            title: "No archive here",
                            body: "Tabs in a private window are never archived.",
                        }),
                        ArchiveState::Ready => Some(LibraryEmpty::Archive {
                            title: "No archived tabs",
                            body: "Archived tabs stay here for 30 days, ready to open again.",
                        }),
                    };
                }
            }
        }
        Some(LibraryProjection {
            section: lib.section,
            shift,
            panel_width,
            interactive: lib.is_open(),
            search_fresh: self.lib_search_fresh,
            input: panel.input,
            kind: panel.kind,
            filter,
            live,
            items,
            show_more: show_more.filter(|_| lib.section != LibrarySection::Spaces),
            empty,
            clear,
        })
    }

    /// One press, edit or key on the Library's panel.
    pub(crate) fn library_from_chrome(&mut self, press: LibraryPress) {
        match press {
            LibraryPress::Close => self.close_downloads_panel(),
            LibraryPress::BackFromSpaces => {
                let section = self.state.borrow().library.as_ref()
                    .filter(|lib| lib.is_open() && lib.section == LibrarySection::Spaces)
                    .map(|lib| lib.return_section);
                if let Some(section) = section {
                    self.set_library_section(section);
                }
            }
            LibraryPress::Section(section) => self.set_library_section(section),
            LibraryPress::Search(query) => self.downloads_search_changed(query),
            LibraryPress::OpenArmed => self.open_armed_download(),
            LibraryPress::Filter(kind) => self.set_filter(kind),
            LibraryPress::Open(id) => self.open_download(id),
            LibraryPress::Remove(id) => {
                self.bridge.emit(HostEvent::DownloadsRemove { id });
            }
            LibraryPress::OpenArchived(id) => self.open_archived(id),
            LibraryPress::RemoveArchived(id) => self.bridge.emit(HostEvent::ArchiveRemove { id }),
            LibraryPress::ClearArchive(step) => self.clear_archive(step),
            LibraryPress::Command(id, command) => self.send_download_command(id, command),
            LibraryPress::ShowMore => self.show_more_downloads(),
            LibraryPress::Key(key, platform) => self.downloads_key(&key, platform),
        }
    }
}

/// The Library's words, shared with the Secant panel: what each part shows
/// and what assistive technology calls it.
pub(crate) const LIBRARY_LABEL: &str = "Library";
#[cfg(test)]
pub(crate) const LIBRARY_BUTTON_LABEL: &str = "Downloads";
pub(crate) const LIBRARY_SECTIONS_LABEL: &str = "Library sections";
pub(crate) const LIBRARY_BACK_LABEL: &str = "Back to tabs";
pub(crate) const LIBRARY_CLEAR_LABEL: &str = "Clear search";
pub(crate) const LIBRARY_SEARCH_PLACEHOLDER: &str = "Search";

/// The panel's top inset, clearing the traffic lights.
pub(super) const TRAFFIC_LIGHTS_CLEAR: f32 = 40.0;
const MEDIA_COLUMNS: usize = 2;

/// Move a 1-based selection by `delta` within `count` items. From nothing
/// armed, any move arms the first item.
fn step_selection(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    if current == 0 {
        return 1;
    }
    (current as isize + delta).clamp(1, count as isize) as usize
}

/// The subtitle's kind word: the host's label when it is a real word, else
/// the extension-derived kind.
fn kind_label(kind: DownloadKind, host_label: &str) -> String {
    match kind {
        DownloadKind::Pdf => "PDF".into(),
        DownloadKind::Image => "Image".into(),
        DownloadKind::Video => "Video".into(),
        DownloadKind::Audio => "Audio".into(),
        DownloadKind::Archive => "Archive".into(),
        DownloadKind::App => "Installer".into(),
        DownloadKind::Document | DownloadKind::Other if !host_label.is_empty() => {
            host_label.to_string()
        }
        DownloadKind::Document => "Document".into(),
        DownloadKind::Other => "File".into(),
    }
}

/// The Library rows that are not in the in-flight set, in list order. The
/// active set is the one source of in-flight rows: the list's copy of one can
/// be a push behind, so it never doubles or stands in for the live row.
fn settled_downloads(listed: &[DownloadRow], active: &[DownloadRow]) -> Vec<DownloadRow> {
    listed
        .iter()
        .filter(|row| !active.iter().any(|live| live.id == row.id))
        .cloned()
        .collect()
}

/// What a download control is called.
pub(crate) fn download_verb(command: DownloadCommand) -> &'static str {
    match command {
        DownloadCommand::Pause => "Pause",
        DownloadCommand::Resume => "Resume",
        DownloadCommand::Retry => "Retry",
        DownloadCommand::Cancel => "Cancel",
    }
}

/// A download's status line, or `None` once it completed (the caller shows
/// its kind and origin instead).
pub(super) fn download_status(row: &DownloadRow) -> Option<String> {
    let transfer = || match row.total_bytes {
        Some(total) => format!("{} of {}", format_bytes(row.received_bytes), format_bytes(total)),
        None => format_bytes(row.received_bytes),
    };
    match row.state {
        DownloadState::Held => Some("Waiting for approval".into()),
        DownloadState::InProgress => Some(transfer()),
        DownloadState::Paused => Some(format!("Paused · {}", transfer())),
        DownloadState::Cancelled => Some("Cancelled".to_string()),
        DownloadState::Interrupted => Some("Failed".to_string()),
        DownloadState::Complete => None,
    }
}

/// Byte counts the way Finder shows them (decimal units, one decimal place
/// from KB up).
fn format_bytes(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000.0 {
        return format!("{bytes} B");
    }
    let mut value = bytes / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

pub(super) fn recent_detail(row: &DownloadRow, seconds: i64) -> String {
    let age = seconds.saturating_sub(row.time_unix_sec);
    match age {
        ..=0 => "Just now".to_owned(),
        1 => "1 second ago".into(),
        2..=59 => format!("{age} seconds ago"),
        60..=119 => "1 minute ago".into(),
        120..=3599 => format!("{} minutes ago", age / 60),
        3600..=7199 => "1 hour ago".into(),
        7200..=86399 => format!("{} hours ago", age / 3600),
        _ => {
            let (date, now) = (LocalTime::of(row.time_unix_sec), LocalTime::of(seconds));
            match DayGroup::of(&date, &now) {
                day @ (DayGroup::Yesterday | DayGroup::Weekday(_)) => day.label(&now),
                _ => date.short_label(&now),
            }
        }
    }
}

/// The Library's "Show more" label, or `None` when every match is listed.
fn show_more_label(listed: usize, total: usize) -> Option<String> {
    (total > listed).then(|| format!("Show more · {} not shown", total - listed))
}

/// The download rows the Downloads section shows under the kind filter, in
/// list order. The render and the keyboard both index this sequence, so the
/// armed row is the row on screen, never a hidden neighbour.
fn visible_downloads(
    rows: &[DownloadRow],
    kind: Option<DownloadKind>,
) -> impl Iterator<Item = &DownloadRow> {
    rows.iter()
        .filter(move |row| kind.is_none_or(|k| DownloadKind::of(row) == k))
}

/// The rows Media shows: images and video.
fn media_rows(rows: &[DownloadRow]) -> impl Iterator<Item = &DownloadRow> {
    rows.iter().filter(|row| DownloadKind::of(row).is_media())
}

/// The download Enter opens: the armed item (1-based selection), or the
/// first when none is armed.
fn armed_download_id(items: &[DownloadRow], selection: usize) -> Option<u32> {
    items.get(selection.max(1) - 1).map(|row| row.id)
}

/// A moment in local time: what grouping and labels need, from libc.
#[derive(Clone, Copy, Debug)]
struct LocalTime {
    /// Days since the epoch in local time (so midnight is local midnight).
    day: i64,
    year: i32,
    month: u32,
    month_day: u32,
    weekday: u32,
    hour: u32,
    minute: u32,
}

impl LocalTime {
    fn of(unix_sec: i64) -> Self {
        // SAFETY: `localtime_r` writes only into the `tm` it is given and
        // reads the `time_t` it is given; both live on this stack frame.
        let tm = unsafe {
            let t: libc::time_t = unix_sec as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            tm
        };
        LocalTime {
            day: (unix_sec + tm.tm_gmtoff as i64).div_euclid(86_400),
            year: tm.tm_year + 1900,
            month: tm.tm_mon as u32,
            month_day: tm.tm_mday as u32,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
        }
    }

    /// "2:14 PM" within the week, "Sep 12" before it, "Sep 12, 2024" in an
    /// earlier year.
    fn short_label(&self, now: &LocalTime) -> String {
        let month = MONTHS[self.month as usize % 12].get(..3).unwrap_or("");
        if (0..7).contains(&(now.day - self.day)) {
            let h = match self.hour % 12 { 0 => 12, h => h };
            let meridiem = if self.hour < 12 { "AM" } else { "PM" };
            format!("{h}:{:02} {meridiem}", self.minute)
        } else if self.year == now.year {
            format!("{month} {}", self.month_day)
        } else {
            format!("{month} {}, {}", self.month_day, self.year)
        }
    }
}

/// Use the same local calendar as Downloads, including on DST boundaries.
pub(super) fn history_labels(visit: i64, midnight: i64) -> (String, String, String) {
    let when = LocalTime::of(visit);
    let today = LocalTime::of(midnight);
    let day = match today.day - when.day {
        ..=0 => "Today",
        1 => "Yesterday",
        _ => WEEKDAYS[when.weekday as usize % 7],
    };
    let month = MONTHS[when.month as usize % 12];
    let date = format!("{month} {}, {}", when.month_day, when.year);
    (day.into(), date, when.short_label(&when))
}

fn local_now() -> LocalTime {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    LocalTime::of(now)
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
];

/// The day groups of the Downloads list, nearest first: the last week by
/// name, then whole months.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DayGroup {
    Today,
    Yesterday,
    /// 2-6 days ago: named by weekday.
    Weekday(u32),
    LastWeek,
    Month { year: i32, month: u32 },
}

impl DayGroup {
    fn of(when: &LocalTime, now: &LocalTime) -> Self {
        match now.day - when.day {
            i64::MIN..=0 => DayGroup::Today,
            1 => DayGroup::Yesterday,
            2..=6 => DayGroup::Weekday(when.weekday),
            7..=13 => DayGroup::LastWeek,
            _ => DayGroup::Month {
                year: when.year,
                month: when.month,
            },
        }
    }

    fn label(&self, now: &LocalTime) -> String {
        match *self {
            DayGroup::Today => "Today".into(),
            DayGroup::Yesterday => "Yesterday".into(),
            DayGroup::Weekday(d) => WEEKDAYS[d as usize % 7].into(),
            DayGroup::LastWeek => "Last week".into(),
            DayGroup::Month { year, month } if year == now.year => {
                MONTHS[month as usize % 12].into()
            }
            DayGroup::Month { year, month } => format!("{} {year}", MONTHS[month as usize % 12]),
        }
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod library_tests;
