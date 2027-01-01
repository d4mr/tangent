//! The sidebar: secant-kit's chrome parts over the [`SidebarModel`]. The look
//! is the kit's; what a press does is held by the behavioural gate
//! (`behaviour_gate.rs`): the host events and their order, the took/not-taken
//! answers, the names.
//!
//! Presses reach the host through the window's [`HostBridge`] (deferred: sent
//! after the root's borrow is released). What only the frame's root can do (its
//! command executor, its space switch) is asked for as a [`RootRequest`] and
//! run by the root's owner after the input (the FFI's input entry points, or
//! the gate's driver).

pub(crate) mod flyouts;
pub(super) mod update;

use std::cell::RefCell;
use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::spacing::{FOOTER_GAP, ROW_GAP, SECTION_GAP, SIDEBAR_INSET};
use secant_kit::chrome::{
    Audio, PressOn, RowEnd, RowList, SIDEBAR_BODY, SIDEBAR_NAV, SIDEBAR_URL_BAR_HEIGHT, SpaceIcon,
    TOOLBAR_HEIGHT, WINDOW_INSET, action_row, favorite, favorites, folder_row, glaze,
    reload_button, row_list, sidebar_url_bar, space_pill, space_rail, tab_row,
};
use secant_kit::chrome::{Glyph, TabRow, glyph, toolbar_button};

use super::HostBridge;
use super::drag::{favorite_drop_anchor, today_reorder_anchor};
use super::drag_regions::probe_keys;
use super::secant_host::paint;
use super::secant_library::on_down;
use super::secant_media_chip::MediaChipModel;
use super::secant_overlay::Through;
use super::secant_rename::RenameModel;
use super::secant_sidebar_edge::{EdgeModel, SidebarResize};
use super::sections::{
    READING_LIST_LABEL, ReadingListPress, ReadingListProjection, ReadingListRow,
    reading_mark_label, reading_remove_label,
};
use super::sidebar_model::{Entry, EntryId, PeekBadge, SavedEntry, SidebarModel};
use super::top_bar::{NavVerb, pane_nav_event};
use crate::commands::Command;
use crate::host_event::{HostEvent, InsertBefore};
use crate::state::{SavedKey, SavedSlot, SavedTarget, TabKey, WindowState};

/// Distinct from a header's EntryId, so a pane cannot accidentally invoke
/// a whole-split move, save, or demotion.
#[derive(Clone, PartialEq)]
enum PaneDrag {
    Today {
        pane: TabKey,
        peer: TabKey,
    },
    Saved {
        folder: SavedKey,
        pane: SavedKey,
        peer: SavedKey,
    },
}

enum PaneDrop<'a> {
    Swap,
    Today(Option<&'a TabKey>),
    Saved(SavedSlot),
}

impl PaneDrag {
    fn commit(self, host: &Host, drop: PaneDrop<'_>) {
        let swap = matches!(drop, PaneDrop::Swap);
        match self {
            Self::Today { pane, peer } => {
                let before = match drop {
                    PaneDrop::Swap => None,
                    PaneDrop::Today(anchor) => anchor,
                    PaneDrop::Saved(_) => return,
                };
                // The folder disappears on separation. Its old leading edge
                // is now immediately before the remaining pane.
                let anchor = if before == Some(&pane) {
                    Some(&peer)
                } else {
                    before
                };
                host.emit(HostEvent::SplitPaneDropped {
                    target: pane,
                    partner_id: peer.uuid().to_string(),
                    swap,
                    before_tab_id: InsertBefore::tab(anchor),
                });
            }
            Self::Saved { folder, pane, peer } => {
                let target = host
                    .state
                    .borrow()
                    .visible_saved_row(&folder)
                    .filter(|row| row.folder_open)
                    .map(|row| row.target());
                let Some(target) = target else { return };
                let (folder_id, before_saved_id) = match drop {
                    PaneDrop::Today(_) => return,
                    PaneDrop::Swap => (String::new(), InsertBefore::APPEND),
                    PaneDrop::Saved(slot) => {
                        let state = host.state.borrow();
                        let Some(space) = state.active_space_id else {
                            return;
                        };
                        let dest = state.saved_slot_target(space, &slot);
                        let anchor = if dest.before.as_ref() == Some(&folder) {
                            Some(&peer)
                        } else {
                            dest.before.as_ref()
                        };
                        (
                            dest.parent_folder
                                .map(|id| id.uuid().to_string())
                                .unwrap_or_default(),
                            InsertBefore::saved(anchor),
                        )
                    }
                };
                host.emit(HostEvent::SavedSplitPaneDropped {
                    target,
                    pane_id: pane.uuid().to_string(),
                    partner_id: peer.uuid().to_string(),
                    swap,
                    folder_id,
                    before_saved_id,
                });
            }
        }
    }
}

/// Keep both seats hit-testable while lifting just the grabbed row. The
/// sibling previews the new order. Other groups keep their outer list slots.
fn pane_row(cx: &mut Cx, row: El, pane: PaneDrag, second: bool, host: &Rc<Host>) -> El {
    use secant_kit::chrome::{DropAim, drop_aim, retarget};
    let row = row.drag_self_only();
    let Some(drag) = cx.dragging::<PaneDrag>() else {
        return row;
    };
    let own = pane == drag;
    let sibling = match (&pane, &drag) {
        (PaneDrag::Today { pane, peer }, PaneDrag::Today { pane: a, peer: b }) => {
            pane == b && peer == a
        }
        (
            PaneDrag::Saved { folder, pane, peer },
            PaneDrag::Saved {
                folder: f,
                pane: a,
                peer: b,
            },
        ) => folder == f && pane == b && peer == a,
        _ => false,
    };
    if !own && !sibling {
        return row;
    }
    let aim = sibling.then(|| DropAim::Slot {
        list: "split-panes".into(),
        hole: usize::from(second),
    });
    let row = if own {
        row.opacity(0.18)
    } else if drop_aim(cx) == aim {
        let rule = el()
            .left(4.)
            .right(4.)
            .height(2.)
            .radius(1.)
            .fill(Tok::Accent)
            .pass_through();
        row.child(if second {
            rule.bottom(0.)
        } else {
            rule.top(0.)
        })
    } else {
        row
    };
    let host = host.clone();
    row.on_drag_over::<PaneDrag>(move |act, _| retarget(act, aim.clone()))
        .on_drag_leave::<PaneDrag>(|act| retarget(act, None))
        .on_drop::<PaneDrag>(move |act, dragged, _| {
            retarget(act, None);
            if sibling && dragged == drag {
                dragged.commit(&host, PaneDrop::Swap);
            }
        })
}

/// A kit row's height.
const ROW_HEIGHT: f32 = secant_kit::chrome::spacing::ROW_HEIGHT;

/// The Reading List header's hover group.
const READING_HEADER: &str = "reading-list-header";
const READING_LINE: f32 = 24.0;

/// What the chrome's presses (the sidebar's, the top bar's) act through:
/// one per window.
pub(crate) struct Host {
    state: Rc<RefCell<WindowState>>,
    bridge: HostBridge,
    /// What the frame's root is asked to do, run after the input.
    requests: RefCell<Vec<RootRequest>>,
    /// A theme picker drag this chrome began and has not yet released.
    theme_drag: std::cell::Cell<bool>,
    pub(super) split_preview: std::cell::Cell<i32>,
}

/// What the chrome asks of the frame's root, which owns the window's machinery.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RootRequest {
    OpenBackHistory {
        target: crate::state::TabTarget,
        anchor: secant_kit::chrome::MenuAnchor,
        forward: bool,
        dark: bool,
    },
    FinishBackHistory {
        request: i32,
        entry_id: Option<i32>,
    },
    Command(Command),
    /// Switch to this space, as a pick on the rail does.
    SwitchSpace(uuid::Uuid),
    /// The address was pressed: the command bar opens on it.
    OpenPalette,
    /// The site-settings button: the root's site menu opens or closes.
    ToggleSiteMenu,
    /// The URL bar's lock / security marker: opens Tangent's site menu anchored
    /// to the lock icon.
    ToggleSiteMenuFromLock,
    /// The command bar's query is now this.
    PaletteInput(String),
    /// The command bar armed this row (1-based).
    PaletteArm(usize),
    /// Enter in the command bar.
    PaletteSubmit,
    /// The command bar's row (1-based) was pressed.
    PaletteActivate(usize),
    /// Escape, or a press outside the command bar.
    ClosePalette,
    /// A pinned extension action was pressed: its popup's right edge goes at
    /// `right` (window points).
    RunExtensionAction {
        id: String,
        right: f32,
    },
    /// A prompt card's answer: held by the root until the card is armed.
    AnswerSurface {
        id: crate::surfaces::SurfaceId,
        action: crate::surfaces::SurfaceAction,
        choices: Vec<u64>,
    },
    /// A quiet prompt card was pressed: it opens into the full card.
    ExpandSurface(crate::surfaces::SurfaceId),
    /// A chooser's option was pressed.
    ToggleSurfaceOption {
        id: crate::surfaces::SurfaceId,
        key: u64,
        multiple: bool,
    },
    /// An auth card's Sign in, or Enter in one of its fields.
    SignIn {
        id: crate::surfaces::SurfaceId,
        credentials: crate::surfaces::Credentials,
    },
    /// A find card's query, step or dismissal (`query` exactly for
    /// [`crate::surfaces::SurfaceAction::Find`]).
    Find {
        id: crate::surfaces::SurfaceId,
        action: crate::surfaces::SurfaceAction,
        query: Option<String>,
    },
    /// A feedback card's button, with the two answers when it has fields.
    AnswerFeedback {
        alert: crate::extension_refusals::AlertId,
        answer: super::surfaces::FeedbackAnswer,
        answers: Option<(String, String)>,
    },
    /// The crash card's button.
    AnswerCrash(super::surfaces::CrashAnswer),
    /// Whether a card's field holds keyboard focus now.
    CardFieldFocused(bool),
    FolderSearchFocused(bool),
    /// A press on the site menu.
    SiteMenu(super::menus::SitePress),
    Translation(super::translation::Action),
    /// Whether Landing's field holds keyboard focus now.
    LandingFocused(bool),
    /// Enter in Landing's field, with what it holds.
    LandingSubmit(String),
    /// Landing's field holds this now.
    LandingInput(String),
    /// Landing's field armed this row (1-based, 0 for none).
    LandingArm(usize),
    /// Landing's row (1-based) was pressed.
    LandingActivate(usize),
    /// A press or edit on the new space's draft.
    Draft(super::space_ftux::DraftPress),
    /// The Library button: open the Library on this section.
    OpenLibrary(crate::state::LibrarySection),
    /// A press, edit or key on the Library.
    Library(super::library::LibraryPress),
    /// A press, edit or key on the History browse panel.
    History(super::history::HistoryPress),
    /// A press outside the extension popup: the transient UI closes.
    CloseTransientUi,
    /// What the Spaces overview asked: its one gateway on the root.
    Overview(super::library_overview::OverviewEvent),
    /// A press on the Reading List's header or its "more" row.
    ReadingList(super::sections::ReadingListPress),
    /// A step of the sidebar's resize drag.
    SidebarResize(super::secant_sidebar_edge::SidebarResize),
    /// The auto-hidden sidebar reveals or retracts.
    SidebarPeek(bool),
    /// A press on the profile rebind notice.
    DismissRebindNotice,
    /// A press or drag on the theme picker.
    ThemePicker(super::theme_picker::ThemePress),
    /// A press, edit or key on the icon picker.
    IconPicker(super::spaces::IconPress),
    /// A press or edit on the Create a Profile sheet.
    Profile(super::space_ftux::ProfilePress),
    /// An edit, Enter or Escape in the inline rename.
    Rename(super::sidebar::RenamePress),
    /// A margin control or a press outside the card: this Peek closes,
    /// or becomes a tab.
    ClosePeek {
        peek: Box<crate::state::PeekSnapshot>,
        promote: bool,
    },
    /// The Peek card's "Open in Split": the peeked page becomes the
    /// trailing pane beside the tab behind it.
    SplitPeek {
        peek: Box<crate::state::PeekSnapshot>,
    },
    /// A key a Peek may own, routed by the root's one key precedence.
    PeekKey {
        key: &'static str,
        platform: bool,
    },
    /// The Peek bar's copy-link button.
    CopyPeekUrl,
    /// A scroll on the sidebar, for the space swipe.
    SwipeScroll {
        dx: f32,
        dy: f32,
        phase: crate::ui_types::TouchPhase,
        momentum: bool,
    },
    /// Repaint the sidebar after a selection gesture.
    TabSelectionChanged,
    /// Toggle whether the Saved section under the space header is collapsed.
    ToggleSavedSection,
    /// Toggle whether a Today split minimal folder is collapsed.
    ToggleTodaySplit(u32),
    /// Double-clicking a Today split header opens inline rename for it.
    BeginRenameTodaySplit(u32),
    /// Double-clicking a saved tab or saved split header opens inline rename.
    BeginRenameSaved(crate::state::SavedKey),
    /// An interaction inside Tangent's first-run onboarding overlay.
    Onboarding(super::secant_onboarding::OnboardingAction),
    /// Import from another browser, from Settings.
    ImportFromBrowser,
    /// Open/close the floating About Tangent modal.
    OpenAbout,
    CloseAbout,
    /// Open the real `tangent://settings` tab.
    OpenSettings,
    /// Toggle sidebar auto-hide mode from Settings.
    ToggleSidebarAutoHide,
    /// Open the active space's theme picker from Settings.
    OpenThemePicker,
    /// Close Settings/About and open a Chromium engine URL (e.g. `chrome://settings/privacy`).
    NavigateChromeUrl(String),
    /// An action triggered on Tangent's native `tangent://extensions` page.
    ExtensionAction(super::secant_extensions::ExtensionActionRequest),
    /// A profile management action triggered on `tangent://settings` → Profiles.
    ProfileAction(super::secant_settings::ProfileActionRequest),
    /// Mutate a Chromium-backed browser setting from `tangent://settings`.
    BrowserSettingAction {
        key: String,
        value: String,
    },
    /// Dismiss or restore the sidebar's "Drag to add Favorites" empty-state card.
    SetFavoritesHintDismissed(bool),
    /// An action triggered on Tangent's native `tangent://dev` page.
    DevAction(super::secant_dev::DevAction),
    /// Smoothly slide out and close the extension side panel.
    CloseExtensionSidePanel,
}

impl Host {
    pub(crate) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Rc<Self> {
        Rc::new(Self {
            state,
            bridge,
            requests: RefCell::new(Vec::new()),
            theme_drag: std::cell::Cell::new(false),
            split_preview: Default::default(),
        })
    }

    pub(super) fn publish_split_preview(&self) {
        let offset = self.split_preview.get();
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        if state.split_preview != offset {
            state.split_preview = offset;
            drop(state);
            self.emit(HostEvent::SplitPreview { offset });
        }
    }

    pub(super) fn emit(&self, event: HostEvent) {
        self.bridge.emit(event);
    }

    pub(super) fn tab_pressed(&self, id: &EntryId, modifiers: Modifiers) {
        let event = {
            let mut state = self.state.borrow_mut();
            if selection_modifier(modifiers) {
                state.change_tab_selection(id, modifiers.cmd);
                None
            } else {
                state.clear_tab_selection();
                match id {
                    EntryId::Live(target) => Some(HostEvent::TabSelected {
                        target: target.clone(),
                    }),
                    EntryId::Saved(key) => self
                        .saved_target_in(&state, key)
                        .map(|target| HostEvent::SavedTabActivated { target }),
                }
            }
        };
        self.request(RootRequest::TabSelectionChanged);
        if let Some(event) = event {
            self.emit(event);
        }
    }

    fn tab_context_menu(&self, id: &EntryId, saved_split_menu: Option<&SavedKey>) {
        let event = {
            let mut state = self.state.borrow_mut();
            state.tab_selection_context(id).or_else(|| match id {
                EntryId::Live(target) => Some(HostEvent::TabContextRequested {
                    target: target.clone(),
                }),
                EntryId::Saved(key) => {
                    if let Some(folder) = saved_split_menu {
                        self.saved_target_in(&state, folder)
                            .map(|target| HostEvent::SavedFolderContextRequested { target })
                    } else {
                        self.saved_target_in(&state, key)
                            .map(|target| HostEvent::SavedTabContextRequested { target })
                    }
                }
            })
        };
        self.request(RootRequest::TabSelectionChanged);
        if let Some(event) = event {
            self.emit(event);
        }
    }

    pub(super) fn clear_tab_selection(&self) -> bool {
        let mut state = self.state.borrow_mut();
        if state.has_tab_selection() {
            state.clear_tab_selection();
            self.request(RootRequest::TabSelectionChanged);
            true
        } else {
            false
        }
    }

    /// Wait for the native preference projection before changing the drawer.
    fn toggle_saved_folder(&self, key: &SavedKey) {
        let press = self.state.borrow().saved_folder_press(key);
        if let Some((target, reveal)) = press {
            // Opening a folder shown in the closed section opens the section
            // too: closed, it would go on showing only the open tabs.
            if reveal && self.state.borrow().saved_section_collapsed {
                self.request(RootRequest::ToggleSavedSection);
            }
            self.emit(HostEvent::SavedFolderToggled { target, reveal });
        }
    }

    fn saved_target(&self, key: &SavedKey) -> Option<SavedTarget> {
        self.saved_target_in(&self.state.borrow(), key)
    }

    fn saved_target_in(&self, state: &WindowState, key: &SavedKey) -> Option<SavedTarget> {
        let space = state.active_space_id?;
        state
            .saved_tabs
            .iter()
            .find(|row| row.space_id() == space && &row.key() == key)
            .map(|row| row.target())
    }

    /// The live tab bound to saved row `key`, when it is loaded.
    fn bound_tab(&self, key: &SavedKey) -> Option<crate::state::TabKey> {
        let state = self.state.borrow();
        let space = state.active_space_id?;
        state
            .saved_tabs
            .iter()
            .find(|row| row.space_id() == space && &row.key() == key)?
            .tab_key
            .clone()
    }

    /// A second window can close a parent during a gesture. Recheck the
    /// source at release. Favourites live outside the Saved drawer and split
    /// panes have their own PaneDrag payload.
    fn drag_row<'a>(state: &'a WindowState, key: &SavedKey) -> Option<&'a crate::state::SavedTab> {
        let space = state.active_space_id?;
        if state.seal.refuses_durable() {
            return None;
        }
        state
            .saved_tabs
            .iter()
            .find(|row| row.space_id() == space && row.is_favorite && row.target.matches_key(key))
            .or_else(|| state.visible_saved_row(key))
    }

    /// A row dropped at insertion `slot` of the Today list: a Today tab
    /// reorders ([`today_reorder_anchor`]); a Favorite or Saved tab is demoted
    /// into Today (materialized first if unloaded so it opens as a live Today
    /// tab rather than disappearing).
    fn today_dropped(
        &self,
        dragged: &EntryId,
        today: &[crate::state::TabKey],
        today_starts: &[usize],
        slot: usize,
    ) {
        match dragged {
            EntryId::Live(key) => {
                let Some(cur) = today.iter().position(|row| row == key) else {
                    return;
                };
                // A split occupies `cur_start..cur_end` (2+ entries in `today`),
                // so dropping it back onto either edge of its own span is a
                // no-op, and its header moves the split by its lead.
                let (cur_start, cur_end) = today_starts
                    .windows(2)
                    .find(|w| w[0] <= cur && cur < w[1])
                    .map_or((cur, cur + 1), |w| (w[0], w[1]));
                if cur_end - cur_start > 1 {
                    if slot >= cur_start && slot <= cur_end {
                        return;
                    }
                    let lead = today.get(cur_start).unwrap_or(key);
                    self.emit(HostEvent::TabReordered {
                        target: lead.clone(),
                        before_tab_id: InsertBefore::tab(today.get(slot)),
                    });
                } else if let Some(before_tab_id) = today_reorder_anchor(today, cur, slot) {
                    self.emit(HostEvent::TabReordered {
                        target: key.clone(),
                        before_tab_id,
                    });
                }
            }
            EntryId::Saved(key) => {
                let (target, loaded, split) = {
                    let state = self.state.borrow();
                    let Some(row) = Self::drag_row(&state, key) else {
                        return;
                    };
                    if row.is_folder && state.saved_split(row.space_id(), key).is_none() {
                        return;
                    }
                    (row.target(), state.saved_is_loaded(row), row.is_folder)
                };
                if split {
                    self.emit(HostEvent::SavedSplitUnsaved { target });
                    return;
                }
                if !loaded {
                    self.emit(HostEvent::SavedTabActivated {
                        target: target.clone(),
                    });
                }
                self.emit(HostEvent::SavedTabRemoved { target });
            }
        }
    }

    /// A pair involving durable rows opens as a unit. Never remove a source
    /// or change the displayed tab in anticipation of a successful split.
    pub(super) fn split_pair(
        &self,
        dragged: &EntryId,
        onto: &EntryId,
        side: crate::host_event::SplitSide,
    ) {
        let (left, right) = match side {
            crate::host_event::SplitSide::Left => (dragged, onto),
            crate::host_event::SplitSide::Right => (onto, dragged),
        };
        let event = {
            let state = self.state.borrow();
            if let EntryId::Saved(key) = dragged
                && Self::drag_row(&state, key).is_none()
            {
                return;
            }
            state.sidebar_split_event(left, right)
        };
        if let Some(event) = event {
            self.emit(event);
        }
    }

    /// The dragged entry takes the indicated side. For two Today tabs the
    /// destination joins the shown source, so its side is the opposite.
    fn split_dropped(
        &self,
        dragged: &EntryId,
        onto: &crate::state::TabKey,
        side: secant_kit::chrome::OntoSide,
    ) {
        let joins = drop_side(side).opposite();
        let EntryId::Live(key) = dragged else {
            self.split_pair(dragged, &EntryId::Live(onto.clone()), drop_side(side));
            return;
        };
        let eligible = {
            let state = self.state.borrow();
            let single = |wanted: &crate::state::TabKey| {
                state.active_space_id.is_some_and(|space| {
                    state
                        .today_tabs(space)
                        .any(|tab| &tab.key == wanted && tab.split_group == 0)
                })
            };
            key != onto && single(key) && single(onto)
        };
        if eligible {
            // A sidebar-to-sidebar split pairs the dragged tab with the
            // destination. Only this committed drop needs to activate it.
            self.emit(HostEvent::TabSelected {
                target: key.clone(),
            });
            self.emit(HostEvent::SplitCreate {
                target: onto.clone(),
                side: Some(joins),
                place_at_target: true,
            });
        }
    }

    /// A row dropped on the Saved rows at `slot`: a Today tab is
    /// saved in front of the target row (inside a folder when dropped there, or
    /// at root); a Favorite or Saved row moves to that folder/slot via
    /// `SavedTabMovedToFolder`.
    fn saved_dropped(&self, dragged: &EntryId, slot: &SavedSlot) {
        match dragged {
            EntryId::Live(key) => {
                let (folder_id, anchor, split) = {
                    let state = self.state.borrow();
                    let Some(space) = state.active_space_id else {
                        return;
                    };
                    let target = state.saved_slot_target(space, slot);
                    let split = state
                        .tabs
                        .iter()
                        .any(|tab| &tab.key == key && tab.split_group != 0);
                    let folder_id = target
                        .parent_folder
                        .as_ref()
                        .map(|folder| folder.uuid().to_string());
                    let anchor = if split {
                        target
                            .parent_folder
                            .is_none()
                            .then_some(target.before)
                            .flatten()
                    } else {
                        target.before
                    };
                    (folder_id, anchor, split)
                };
                let before_saved_id = InsertBefore::saved(anchor.as_ref());
                // A pane of a split saves the whole split as one item.
                self.emit(if split {
                    HostEvent::SplitSave {
                        target: key.clone(),
                        before_saved_id,
                    }
                } else {
                    HostEvent::TabSaveRequested {
                        target: key.clone(),
                        before_saved_id,
                        folder_id,
                    }
                });
            }
            EntryId::Saved(key) => {
                let move_op = {
                    let state = self.state.borrow();
                    let Some(space) = state.active_space_id else {
                        return;
                    };
                    // A saved split moves as one item; other folders do not drag.
                    let Some(row) = Self::drag_row(&state, key) else {
                        return;
                    };
                    if row.is_folder && state.saved_split(space, key).is_none() {
                        return;
                    }
                    let drop_target = state.saved_slot_target(space, slot);
                    if !row.is_favorite && state.saved_drop_is_noop(space, key, &drop_target) {
                        return;
                    }
                    let folder_id = drop_target
                        .parent_folder
                        .as_ref()
                        .map(|folder| folder.uuid().to_string())
                        .unwrap_or_default();
                    let before_saved_id = InsertBefore::saved(drop_target.before.as_ref());
                    Some((row.target(), folder_id, before_saved_id))
                };
                if let Some((target, folder_id, before_saved_id)) = move_op {
                    self.emit(HostEvent::SavedTabMovedToFolder {
                        target,
                        folder_id,
                        before_saved_id,
                    });
                }
            }
        }
    }

    /// A Today tab in no split dropped onto the middle of the saved row
    /// `onto`: the two become a saved split in the row's place and the
    /// tab on the half the slot held.
    fn saved_split_dropped(
        &self,
        dragged: &EntryId,
        onto: &SavedKey,
        side: secant_kit::chrome::OntoSide,
    ) {
        if Self::drag_row(&self.state.borrow(), onto).is_none() {
            return;
        }
        let EntryId::Live(key) = dragged else {
            self.split_pair(dragged, &EntryId::Saved(onto.clone()), drop_side(side));
            return;
        };
        let target = {
            let state = self.state.borrow();
            let single = state.active_space_id.is_some_and(|space| {
                state
                    .today_tabs(space)
                    .any(|tab| &tab.key == key && tab.split_group == 0)
            });
            single.then(|| self.saved_target_in(&state, onto)).flatten()
        };
        if let Some(target) = target {
            let side = drop_side(side);
            self.emit(HostEvent::SavedSplitCreated {
                target,
                tab: key.clone(),
                side,
            });
        }
    }

    /// A row dropped onto the middle of a saved folder: a Favorite or Saved
    /// row moves into that folder at its end, and a Today tab is saved directly
    /// into that folder.
    fn saved_dropped_into_folder(&self, dragged: &EntryId, folder_key: &SavedKey) {
        if !self
            .state
            .borrow()
            .visible_saved_row(folder_key)
            .is_some_and(|row| row.is_folder)
        {
            return;
        }
        match dragged {
            EntryId::Live(key) => {
                let split = self
                    .state
                    .borrow()
                    .tabs
                    .iter()
                    .any(|tab| &tab.key == key && tab.split_group != 0);
                if split {
                    self.emit(HostEvent::SplitSave {
                        target: key.clone(),
                        before_saved_id: InsertBefore::APPEND,
                    });
                } else {
                    self.emit(HostEvent::TabSaveRequested {
                        target: key.clone(),
                        before_saved_id: InsertBefore::APPEND,
                        folder_id: Some(folder_key.uuid().to_string()),
                    });
                }
            }
            EntryId::Saved(key) => {
                if key == folder_key {
                    return;
                }
                let target = {
                    let state = self.state.borrow();
                    let Some(space) = state.active_space_id else {
                        return;
                    };
                    let Some(row) = Self::drag_row(&state, key).filter(|row| !row.is_folder) else {
                        return;
                    };
                    let drop_target = crate::state::SavedDropTarget {
                        parent_folder: Some(folder_key.clone()),
                        before: None,
                    };
                    if !row.is_favorite && state.saved_drop_is_noop(space, key, &drop_target) {
                        return;
                    }
                    row.target()
                };
                self.emit(HostEvent::SavedTabMovedToFolder {
                    target,
                    folder_id: folder_key.uuid().to_string(),
                    before_saved_id: InsertBefore::APPEND,
                });
            }
        }
    }

    /// A row dropped on the favourites grid at cell `slot`: a Today tab or a
    /// saved row becomes a favourite, a favourite moves within the grid (a
    /// slot past the last tile appends).
    fn favorite_dropped(&self, dragged: &EntryId, slot: usize) {
        let event = {
            let state = self.state.borrow();
            state.active_space_id.and_then(|space| {
                let tiles = state.favorite_tiles(space);
                match dragged {
                    EntryId::Live(key) => Some(HostEvent::TabFavoriteSet {
                        target: key.clone(),
                        favorite: true,
                        before_saved_id: favorite_drop_anchor(&tiles, None, slot)?,
                    }),
                    EntryId::Saved(key) => {
                        let row = Self::drag_row(&state, key).filter(|row| !row.is_folder)?;
                        let target = row.target();
                        let before_saved_id =
                            favorite_drop_anchor(&tiles, row.is_favorite.then_some(key), slot)?;
                        Some(if row.is_favorite {
                            HostEvent::FavoriteReordered {
                                target,
                                before_saved_id,
                            }
                        } else {
                            HostEvent::SavedTabFavoriteChanged {
                                target,
                                favorite: true,
                                before_saved_id,
                            }
                        })
                    }
                }
            })
        };
        if let Some(event) = event {
            self.emit(event);
        }
    }

    /// A press on pane `pane`'s DevTools divider starts its drag.
    pub(super) fn begin_divider_drag(&self, pane: usize, x: f32, y: f32) {
        self.state.borrow_mut().begin_divider_drag(pane, x, y);
    }

    /// A press on the split divider at window x `x` starts its drag.
    pub(super) fn begin_split_drag(&self, x: f32, y: f32) {
        self.state.borrow_mut().begin_split_drag(x, y);
    }

    pub(super) fn begin_extension_side_panel_drag(&self, x: f32) {
        let mut state = self.state.borrow_mut();
        if state.extension_side_panel_anim.is_none()
            && state.extension_side_panel.is_some()
            && let Some(width) = state.extension_side_panel_width()
        {
            state.extension_side_panel_drag = Some((x, width as f32));
        }
    }

    pub(super) fn nudge_extension_side_panel(&self, delta: f32) {
        let width = {
            let state = self.state.borrow();
            let Some(width) = state.extension_side_panel_width() else {
                return;
            };
            width as f32 + delta * state.full_island_rect().2 as f32
        };
        WindowState::resize_extension_side_panel(&self.state, width);
    }

    /// The divider's keyboard nudge: `delta` of the island's width.
    pub(super) fn nudge_split(&self, delta: f32) {
        let ratio = self.state.borrow().shown_split_ratio();
        if let Some(ratio) = ratio {
            WindowState::propose_split_ratio(&self.state, ratio + delta);
        }
    }

    /// Even the panes (the divider's double-click).
    pub(super) fn reset_split(&self) {
        WindowState::propose_split_ratio(&self.state, 0.5);
    }

    /// All dividers keep the drag when the pointer crosses a page. A move
    /// without the primary button also ends a drag whose release was missed.
    pub(super) fn track_divider_drag(
        &self,
        kind: u32,
        x: f32,
        y: f32,
        button: u32,
        clicks: u32,
        command: bool,
    ) {
        let left = !matches!(button, 1 | 2);
        let moving = kind == 2 && left && button != u32::MAX && clicks > 0;
        if kind != 2 && !(kind == 1 && left) {
            return;
        }
        let (dock, split, panel) = {
            let state = self.state.borrow();
            (
                state.divider_drag.is_some(),
                state.split_drag.is_some_and(|drag| !drag.released),
                state.extension_side_panel_drag,
            )
        };
        if dock {
            if moving {
                WindowState::step_divider_drag(&self.state, x, y);
            } else {
                WindowState::end_divider_drag(&self.state);
            }
        } else if split {
            if moving {
                WindowState::step_split_drag(&self.state, x, y, !command);
            } else {
                WindowState::end_split_drag(&self.state);
            }
        } else if let Some((anchor, width)) = panel {
            if moving {
                WindowState::resize_extension_side_panel(&self.state, width + (anchor - x));
            } else {
                self.state.borrow_mut().extension_side_panel_drag = None;
            }
        }
    }

    /// Begin a theme picker drag on `control`, whose window rect is `rect`.
    pub(super) fn begin_theme_drag(
        &self,
        control: super::theme_picker::ThemeControl,
        rect: (f32, f32, f32, f32),
        x: f32,
        y: f32,
    ) {
        self.theme_drag.set(true);
        self.request(RootRequest::ThemePicker(
            super::theme_picker::ThemePress::Begin {
                control,
                rect,
                x,
                y,
            },
        ));
    }

    /// Whether a window-level chrome drag is live (a theme picker control
    /// or the sidebar's edge, begun this input or earlier).
    pub(super) fn chrome_drag_live(&self) -> bool {
        self.theme_drag.get()
            || self.state.borrow().sidebar_resizing
            || self.requests.borrow().iter().any(|request| {
                matches!(request, RootRequest::SidebarResize(SidebarResize::Begin(_)))
            })
    }

    /// The window-level tracking of a theme picker drag: every move steps it,
    /// wherever the pointer has gone, and the left button's release ends it.
    pub(super) fn track_theme_drag(&self, kind: u32, x: f32, y: f32, button: u32) {
        use super::theme_picker::ThemePress;
        if !self.theme_drag.get() {
            return;
        }
        match kind {
            2 => self.request(RootRequest::ThemePicker(ThemePress::Move { x, y })),
            1 if !matches!(button, 1 | 2) => {
                self.theme_drag.set(false);
                self.request(RootRequest::ThemePicker(ThemePress::End));
            }
            _ => {}
        }
    }

    /// The window-level tracking of the sidebar's edge: a resize follows the
    /// pointer wherever it goes
    /// and ends on the left button's release; the auto-hidden sidebar
    /// reveals and retracts by where the pointer moves, and retracts on a
    /// release outside the window. `edge` is what the paint shows.
    pub(super) fn track_sidebar_edge(
        &self,
        edge: Option<EdgeModel>,
        kind: u32,
        x: f32,
        y: f32,
        button: u32,
        window: (f32, f32),
    ) {
        let left = !matches!(button, 1 | 2);
        // A press taken this input has asked to begin; the root runs it after.
        let resizing = self.state.borrow().sidebar_resizing
            || self.requests.borrow().iter().any(|request| {
                matches!(request, RootRequest::SidebarResize(SidebarResize::Begin(_)))
            });
        if resizing {
            match kind {
                2 => self.request(RootRequest::SidebarResize(SidebarResize::Move(x))),
                1 if left => self.request(RootRequest::SidebarResize(SidebarResize::End)),
                _ => {}
            }
        }
        let Some(edge) = edge else { return };
        match kind {
            2 => {
                if let Some(peek) = edge.peek_wanted(x) {
                    self.request(RootRequest::SidebarPeek(peek));
                }
            }
            1 if left
                && edge.autohide
                && edge.peek
                && (x < 0.0 || y < 0.0 || x >= window.0 || y >= window.1) =>
            {
                self.request(RootRequest::SidebarPeek(false));
            }
            _ => {}
        }
    }

    /// The side DevTools is docked on, as the dock menu is told.
    pub(super) fn dock_side(&self) -> crate::devtools_dock::DockSide {
        self.state.borrow().devtools_dock.side
    }

    pub(super) fn back_request(&self) -> Option<(i32, bool)> {
        self.state
            .borrow()
            .back_history
            .menu
            .as_ref()
            .map(|menu| (menu.request, menu.anchor.tracking))
    }

    pub(super) fn request(&self, request: RootRequest) {
        self.requests.borrow_mut().push(request);
    }

    /// What was asked of the frame's root since the last call, in order.
    pub(crate) fn take_requests(&self) -> Vec<RootRequest> {
        std::mem::take(&mut self.requests.borrow_mut())
    }

    /// A press outside an attached Peek's card closes it.
    pub(crate) fn press_outside_peek(&self, x: f32, y: f32) {
        let peek = {
            let state = self.state.borrow();
            state
                .peek
                .as_ref()
                .filter(|_| !state.point_is_inside_peek_overlay(x, y))
                .cloned()
        };
        if let Some(peek) = peek {
            self.request(RootRequest::ClosePeek {
                peek: Box::new(peek),
                promote: false,
            });
        }
    }

    /// A press on a page Tangent draws in the inactive half of a split makes
    /// that half the active one, as a press on a web page there does. The
    /// selection is the one its tab row asks for. The page, if it was so.
    pub(crate) fn press_drawn_half(
        &self,
        is_page: fn(&str) -> bool,
    ) -> Option<super::secant_overlay::DrawnPage> {
        let (target, page) = {
            let state = self.state.borrow();
            // Under an attached Peek a press only closes the Peek.
            let tab = state
                .inactive_native_half(is_page)
                .filter(|_| state.peek.is_none())?;
            (
                tab.key.clone(),
                super::secant_overlay::DrawnPage::at(&tab.url),
            )
        };
        self.emit(HostEvent::TabSelected { target });
        page
    }

    pub(crate) fn has_requests(&self) -> bool {
        !self.requests.borrow().is_empty()
    }
}

/// The window's [`Host`], as the root's model (absent until the overlay
/// is attached to a window).
#[derive(Clone, Default)]
pub(crate) struct SidebarHost(pub Option<Rc<Host>>);

fn audio(entry: &Entry) -> Audio {
    if entry.muted {
        Audio::Muted
    } else if entry.audible {
        Audio::Playing
    } else {
        Audio::Silent
    }
}

/// What a Today row already tells assistive technology, in the kit's words:
/// a description replaces it, so the capture words are added to these.
fn today_says(entry: &Entry) -> Vec<&'static str> {
    let sound = match audio(entry) {
        Audio::Playing => Some("Playing audio"),
        Audio::Muted => Some("Muted"),
        Audio::Silent => None,
    };
    [entry.loading.then_some("Loading"), sound]
        .into_iter()
        .flatten()
        .collect()
}

fn drop_side(side: secant_kit::chrome::OntoSide) -> crate::host_event::SplitSide {
    match side {
        secant_kit::chrome::OntoSide::Leading => crate::host_event::SplitSide::Left,
        secant_kit::chrome::OntoSide::Trailing => crate::host_event::SplitSide::Right,
    }
}

fn selection_modifier(modifiers: Modifiers) -> bool {
    modifiers.cmd || modifiers.shift || modifiers.alt
}

fn selection_no_drag(act: &mut Act, modifiers: Modifiers) {
    if selection_modifier(modifiers) {
        act.no_drag();
    }
}

fn row_key(id: &EntryId) -> String {
    match id {
        EntryId::Live(key) => format!("tab-{}", key.uuid()),
        EntryId::Saved(key) => format!("saved-{}", key.uuid()),
    }
}

fn entry_icon(entry: &Entry) -> Option<SpaceIcon> {
    SpaceIcon::parse(&entry.custom_icon).or_else(|| {
        if crate::state::is_tangent_settings_url(&entry.url) {
            return Some(SpaceIcon::Glyph(Glyph::Cog));
        }
        if crate::state::is_tangent_history_url(&entry.url) {
            return Some(SpaceIcon::Glyph(Glyph::History));
        }
        crate::state::saved_data_for_url(&entry.url)
            .map(|kind| SpaceIcon::Glyph(super::secant_saved_data::section_icon(kind)))
    })
}

/// A row with its entry's favicon; without one (or with bytes that do not
/// decode) the kit draws its globe.
fn with_favicon(row: TabRow, entry: &Entry) -> TabRow {
    if let Some(icon) = entry_icon(entry) {
        return row.icon(icon);
    }
    match entry
        .favicon
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        Some(bitmap) => row.favicon(&bitmap),
        None => row,
    }
}

/// A Today row outside a split, remembered: a change to one tab builds its
/// row and leaves the others as they are.
fn today_row(cx: &mut Cx, entry: &Entry, rename: Option<&RenameModel>, host: &Rc<Host>) -> El {
    if let EntryId::Live(target) = &entry.id
        && rename.is_some_and(|model| model.rename.is_tab(target))
    {
        return today_row_in(cx, entry, rename, host, 0, None);
    }
    cx.memo(
        row_key(&entry.id),
        (Through(host.clone()), entry.clone()),
        |cx, (host, entry)| today_row_in(cx, entry, None, &host.0, 0, None),
    )
}

/// Select on release. A drag needs the previously shown page as its anchor,
/// including when the source tab is outside an existing split.
fn today_row_in(
    cx: &mut Cx,
    entry: &Entry,
    rename: Option<&RenameModel>,
    host: &Rc<Host>,
    indent: u8,
    pane: Option<PaneDrag>,
) -> El {
    let EntryId::Live(target) = entry.id.clone() else {
        return el();
    };
    let renaming = rename.filter(|model| model.rename.is_tab(&target));
    let (select, menu, close, mute) = (host.clone(), host.clone(), host.clone(), host.clone());
    let (close_target, mute_target) = (target.clone(), target.clone());
    let (press_id, menu_id) = (entry.id.clone(), entry.id.clone());
    let selected = HostEvent::TabSelected {
        target: target.clone(),
    };
    let row = with_favicon(tab_row(cx, entry.title.clone()), entry)
        .key(row_key(&entry.id))
        .selected(entry.active)
        .multi_selected(entry.multi_selected)
        .loading(entry.loading)
        .in_other_window(entry.in_other_window)
        .renaming(renaming.is_some())
        .audio(audio(entry))
        .indent(indent)
        .press_on(PressOn::Release)
        .claims(false)
        // A Tab stop, as every Today row is (Saved and favourites are not).
        .focusable(true)
        .on_down(selection_no_drag)
        .on_press(move |_, modifiers| select.tab_pressed(&press_id, modifiers))
        .on_context_menu(move |_, _| menu.tab_context_menu(&menu_id, None))
        .on_close(move |_| {
            close.emit(HostEvent::TabClosed {
                target: close_target.clone(),
            })
        })
        .on_audio(move |_| {
            mute.emit(HostEvent::TabMuteToggled {
                target: mute_target.clone(),
            })
        });
    let row = match pane {
        Some(payload) => El::from(row.drag(payload)),
        None if entry.split_group != 0 => El::from(row),
        None => El::from(row.drag(entry.id.clone())).menu_press(secant::MenuPress::Through),
    };
    // A split changes the row's parent. Carry its on-screen position across
    // that change so formation and Separate Tabs move the same live row.
    let row = super::capture::on_row(cx, row, entry.capture, indent, &today_says(entry))
        .shared(format!("today-pane-{}", row_key(&entry.id)))
        .animate(secant::motion::SNAPPY);
    match renaming {
        Some(model) => super::secant_rename::over_row(cx, row, indent, model, Some(selected), host),
        None => row,
    }
}

/// The open Peek's badge. An icon that can't be drawn stands as the globe,
/// as a tab's own does.
fn peek_badge(badge: &PeekBadge) -> secant_kit::chrome::PeekBadge {
    use secant_kit::chrome::PeekBadge as Drawn;
    match badge {
        PeekBadge::Icon(png) => {
            super::secant_favicons::bitmap(png).map_or(Drawn::Blank, Drawn::Icon)
        }
        PeekBadge::Loading => Drawn::Loading,
        PeekBadge::Blank => Drawn::Blank,
    }
}

/// A favourite tile. A plain press activates it as the button comes up
/// (a saved favourite) or selects its tab; Command on a loaded saved
/// favourite demotes its instance to an ordinary tab.
fn favorite_tile(cx: &mut Cx, entry: &Entry, host: &Rc<Host>) -> secant_kit::chrome::FavoriteTile {
    let (press, menu, mute) = (host.clone(), host.clone(), host.clone());
    let id = entry.id.clone();
    let menu_id = entry.id.clone();
    let mute_id = entry.id.clone();
    let tile = favorite(cx, entry.title.clone());
    let tile = if let Some(icon) = entry_icon(entry) {
        tile.custom_icon(icon)
    } else if let Some(bitmap) = entry
        .favicon
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        tile.icon(&bitmap)
    } else {
        tile
    };
    tile.key(row_key(&entry.id))
        .selected(entry.active || entry.multi_selected)
        .loading(entry.loading)
        .in_other_window(entry.in_other_window)
        .peek(entry.peek.as_ref().map(peek_badge))
        .audio(audio(entry))
        .on_audio(move |_| match &mute_id {
            EntryId::Live(target) => mute.emit(HostEvent::TabMuteToggled {
                target: target.clone(),
            }),
            EntryId::Saved(key) => {
                if let Some(target) = mute.bound_tab(key) {
                    mute.emit(HostEvent::TabMuteToggled { target });
                }
            }
        })
        .claims(false)
        .drag(entry.id.clone())
        .on_down(selection_no_drag)
        .on_press(move |_, modifiers| {
            // Preserve Cmd-click to detach a loaded favorite. Shift/Option
            // can start a selection on any tile, then Cmd toggles membership.
            if modifiers.cmd
                && !press.state.borrow().has_tab_selection()
                && let EntryId::Saved(key) = &id
                && let Some(target) = press.bound_tab(key)
            {
                press.emit(HostEvent::FavoriteDemoted { target });
                return;
            }
            press.tab_pressed(&id, modifiers);
        })
        .on_context_menu(move |_, _| menu.tab_context_menu(&menu_id, None))
}

/// A Saved row: the press arms a drag as the button goes down
/// and activates the row as it comes up (a drag out does not open it);
/// the right button asks for its menu; the end control unloads a loaded
/// row and removes an unloaded one. Not the chrome's alone.
fn saved_row(
    cx: &mut Cx,
    entry: &Entry,
    depth: u8,
    rename: Option<&RenameModel>,
    host: &Rc<Host>,
) -> El {
    let EntryId::Saved(key) = entry.id.clone() else {
        return el();
    };
    let renaming = rename.filter(|model| model.rename.is_saved(&key, false));
    let end = if entry.loaded {
        RowEnd::Unload
    } else {
        RowEnd::Remove
    };
    let loaded = entry.loaded;
    let (activate, dbl, menu, control, mute) = (
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
    );
    let (dbl_key, control_key, mute_key) = (key.clone(), key.clone(), key.clone());
    let (press_id, menu_id) = (entry.id.clone(), entry.id.clone());
    let is_renaming = renaming.is_some();
    let row: El = with_favicon(tab_row(cx, entry.title.clone()), entry)
        .key(row_key(&entry.id))
        .selected(entry.active)
        .multi_selected(entry.multi_selected)
        .loading(entry.loading)
        .in_other_window(entry.in_other_window)
        .audio(audio(entry))
        .renaming(is_renaming)
        .indent(depth)
        .claims(false)
        // No focus of its own: the press focuses the sidebar.
        .focus_on_press(false)
        .drag(entry.id.clone())
        .on_down(selection_no_drag)
        .on_press(move |_, modifiers| {
            if !is_renaming {
                activate.tab_pressed(&press_id, modifiers);
            }
        })
        .on_title_double_click(move |_, modifiers| {
            if !is_renaming && !selection_modifier(modifiers) {
                dbl.clear_tab_selection();
                dbl.request(RootRequest::BeginRenameSaved(dbl_key.clone()));
            }
        })
        .on_context_menu(move |_, _| menu.tab_context_menu(&menu_id, None))
        .on_audio(move |_| {
            if let Some(target) = mute.bound_tab(&mute_key) {
                mute.emit(HostEvent::TabMuteToggled { target });
            }
        })
        .end(end, move |_| {
            if let Some(target) = control.saved_target(&control_key) {
                control.emit(if loaded {
                    HostEvent::SavedTabUnloaded { target }
                } else {
                    HostEvent::SavedTabRemoved { target }
                });
            }
        })
        .into();
    let row = super::capture::on_row(cx, row, entry.capture, depth, &[]);
    match renaming {
        Some(model) => super::secant_rename::over_row(cx, row, depth, model, None, host),
        None => row,
    }
}

/// The Reading List as the sidebar draws it (its facts are `sections.rs`'s),
/// with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingListModel {
    pub list: ReadingListProjection,
    pub row_height: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub radius_sm: f32,
    pub caption: f32,
    pub row_text: f32,
    pub hover: crate::ui_types::Hsla,
    pub accent: crate::ui_types::Hsla,
}

impl ReadingListModel {
    pub(crate) fn capture(list: ReadingListProjection, theme: &crate::theme::Theme) -> Self {
        Self {
            list,
            row_height: theme.metrics.sidebar_row_height.into(),
            xs: theme.space.xs.into(),
            sm: theme.space.sm.into(),
            md: theme.space.md.into(),
            radius_sm: theme.radius.sm.into(),
            caption: theme.text.caption.into(),
            row_text: theme.text.sidebar_row.into(),
            hover: theme.surface_hover,
            accent: theme.accent,
        }
    }
}

/// The collapsible "Reading list" shelf under the saved rows: its header
/// with the unread count, up to six rows and the rest behind "more".
fn reading_list(model: &ReadingListModel, host: &Rc<Host>) -> El {
    let list = &model.list;
    let hover = paint(model.hover);
    let toggle = host.clone();
    let mut header = row()
        .fill_width()
        .height(READING_LINE)
        .padding_xy(model.md, 0.0)
        .gap(model.sm)
        .align(Align::Center)
        .group(READING_HEADER)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(READING_LIST_LABEL)
        .expanded(!list.collapsed)
        .child(
            text(READING_LIST_LABEL)
                .font_size(11.0)
                .weight(600.0)
                .ink(Ink::Faint),
        );
    if list.unread > 0 {
        header = header.child(
            row()
                .height(14.0)
                .min_width(14.0)
                .padding_xy(model.sm, 0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radius(7.0)
                .fill(hover)
                .decorative()
                .child(
                    text(list.unread.to_string())
                        .font_size(model.caption)
                        .ink(Ink::Quiet),
                ),
        );
    }
    let chevron = if list.collapsed {
        Glyph::ChevronRight
    } else {
        Glyph::ChevronDown
    };
    header = header.child(el().grow()).child(
        icon(&glyph(chevron))
            .size(12.0, 12.0)
            .ink(Ink::Faint)
            .opacity(0.0)
            .group_hover(READING_HEADER, |s| s.opacity(1.0))
            .decorative(),
    );
    let header = on_down(header, move |_| {
        toggle.request(RootRequest::ReadingList(ReadingListPress::ToggleCollapsed))
    });
    let mut section = column()
        .key("reading-list")
        .fill_width()
        .role(Role::Group)
        .label(READING_LIST_LABEL)
        .child(header);
    if !list.collapsed {
        for entry in &list.rows {
            section = section.child(reading_row(model, entry, host));
        }
        if let Some(more) = list.more {
            let show = host.clone();
            let line = row()
                .fill_width()
                .height(READING_LINE)
                .padding_xy(model.md, 0.0)
                .align(Align::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(format!("{more} more"))
                .child(
                    text(format!("＋ {more} more"))
                        .font_size(model.caption)
                        .ink(Ink::Faint),
                );
            section = section.child(on_down(line, move |_| {
                show.request(RootRequest::ReadingList(ReadingListPress::ShowAll))
            }));
        }
    }
    section
}

/// One entry: its monogram (with an unread dot), title and host. Under the
/// pointer the host gives way to mark-read and remove, which sit over the
/// row, not in it: a named row is read as one control.
fn reading_row(model: &ReadingListModel, entry: &ReadingListRow, host: &Rc<Host>) -> El {
    let group = format!("reading-row-{}", entry.url);
    let dim = if entry.is_read { 0.45 } else { 1.0 };
    let mut slot = stack().size(16.0, 16.0).decorative().child(
        column()
            .size(16.0, 16.0)
            .radius(8.0)
            .fill(paint(model.hover))
            .align(Align::Center)
            .justify(Justify::Center)
            .opacity(dim)
            .child(
                text(entry.monogram.clone())
                    .font_size(model.caption)
                    .weight(600.0)
                    .ink(Ink::Quiet),
            ),
    );
    if !entry.is_read {
        slot = slot.child(
            el().top(-1.0)
                .right(-1.0)
                .size(4.0, 4.0)
                .radius(2.0)
                .fill(paint(model.accent)),
        );
    }
    let ink = if entry.is_read {
        Ink::Faint
    } else {
        Ink::Quiet
    };
    let hover = paint(model.hover);
    let (open, open_url) = (host.clone(), entry.url.clone());
    let line = row()
        .fill_width()
        .height(model.row_height)
        .padding_xy(model.md, 0.0)
        .gap(model.md)
        .align(Align::Center)
        .radius(model.radius_sm)
        .squircle()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(hover))
        .role(Role::Button)
        .label(entry.title.clone())
        .child(slot)
        .child(
            text(entry.title.clone())
                .font_size(model.row_text)
                .ink(ink)
                .truncate()
                .grow(),
        )
        .child(
            text(entry.host.clone())
                .font_size(model.caption)
                .ink(Ink::Faint)
                .truncate()
                .max_width(88.0)
                .group_hover(&group, |s| s.opacity(0.0)),
        );
    let line = on_down(line, move |_| {
        open.emit(HostEvent::ReadingListOpen {
            url: open_url.clone(),
        })
    });
    let control = |glyph_of: Glyph, ink: Ink, label: String, event: HostEvent| {
        let host = host.clone();
        column()
            .size(18.0, 18.0)
            .radius(model.radius_sm)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(label)
            // Its press is its own.
            .press_keeps_focus()
            .on_press_down(move |_| host.emit(event.clone()))
            .child(
                icon(&glyph(glyph_of))
                    .size(13.0, 13.0)
                    .ink(ink)
                    .decorative(),
            )
    };
    let controls = row()
        .right(model.md)
        .top((model.row_height - 18.0) / 2.0)
        .gap(model.xs)
        .opacity(0.0)
        .group_hover(&group, |s| s.opacity(1.0))
        .child(control(
            Glyph::Check,
            if entry.is_read {
                Ink::Accent
            } else {
                Ink::Faint
            },
            reading_mark_label(&entry.title, entry.is_read),
            HostEvent::ReadingListMarkRead {
                url: entry.url.clone(),
                read: !entry.is_read,
            },
        ))
        .child(control(
            Glyph::Close,
            Ink::Faint,
            reading_remove_label(&entry.title),
            HostEvent::ReadingListRemove {
                url: entry.url.clone(),
            },
        ));
    stack()
        .fill_width()
        .height(model.row_height)
        .group(&group)
        .child(line)
        .child(controls)
}

/// What the sidebar draws beyond its [`SidebarModel`], from the window's
/// other facts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SidebarExtras {
    /// The media chip over the rail.
    pub media: Option<MediaChipModel>,
    pub update: Option<crate::state::UpdateNotice>,
    /// A split pair's plate and rail.
    pub split: Option<SplitLook>,
    /// The open inline rename.
    pub rename: Option<super::secant_rename::RenameModel>,
    /// The sheet of space columns, while it is moving.
    pub sheet: Option<SheetModel>,
    /// Counts the switches of active space: the scroll region starts again from
    /// the top on each.
    pub scroll_visit: u64,
    /// VoiceOver and Switch Control walk the entire sidebar.
    pub assistive_navigation: bool,
    /// The scroll region's edge hairlines.
    pub hairline: crate::ui_types::Hsla,
    /// The sidebar's width on screen this frame: below the model's while it
    /// collapses or expands. Kept here so the model's logged facts stay the
    /// user's width.
    pub effective_width: Option<f32>,
    /// The space header has folded the Saved rows.
    pub saved_collapsed: bool,
    /// A sealed (Incognito) window: its header neither folds, saves nor
    /// opens the space menu.
    pub sealed: bool,
    /// The sidebar entries that the page's drop targets can accept (the only
    /// drags allowed to leave the sidebar lane onto the page).
    pub page_takes: Vec<EntryId>,
    /// Today split groups currently collapsed into their minimal folder header.
    pub collapsed_today_splits: std::collections::HashSet<u32>,
    /// Custom user-renamed titles for Today split groups.
    pub today_split_names: std::collections::HashMap<u32, String>,
    /// Active page's bar facts when Sidebar URL Bar mode is on (`None` in
    /// default Top Bar mode so top-bar ticks never rebuild the sidebar).
    pub sidebar_bar: Option<super::secant_top_bar::TopBarModel>,
    /// True while the window is in macOS native fullscreen (traffic lights
    /// live in AppKit's auto-hiding menu bar instead of the sidebar top-left).
    pub window_fullscreen: bool,
    /// True once the "Drag to add Favorites" empty-state card has been dismissed.
    pub favorites_hint_dismissed: bool,
}

/// How the sheet of space columns stands: the facts the sheet places its
/// columns from. The arithmetic is [`SheetModel`]'s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SheetMotion {
    /// A swipe from `anchor`, at this display progress.
    Swipe { anchor: uuid::Uuid, progress: f32 },
    /// A switch of space (a pick on the rail) replaying the swipe's motion.
    Slide {
        from: uuid::Uuid,
        direction: f32,
        eased: f32,
    },
    /// Between a space and the new-space draft.
    Draft {
        to_draft: bool,
        direction: f32,
        eased: f32,
    },
    /// Nothing moves. Up to `columns` neighbours stand beside the space, out
    /// of sight, for a swipe that may follow; the one at `side` comes first.
    Ahead { side: f32, columns: usize },
}

/// One column of the sheet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SheetColumn {
    Space(Box<SidebarModel>, ColumnLook),
    Draft,
}

/// A space's own colours: its theme, its resting backdrop band and what its
/// column takes from them. Mid-swipe the frame's are a blend, and a column
/// adopting it would re-ink or flip polarity on its rows, and build all of
/// them for every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ColumnLook {
    theme: ThemeSpec,
    band: (f32, f32),
    split: SplitLook,
    hairline: crate::ui_types::Hsla,
}

/// The sheet this frame: the column that takes input, the display-only one
/// beside it, each at its offset in points.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SheetModel {
    pub live: SheetColumn,
    pub live_x: f32,
    pub inert: Option<(SheetColumn, f32)>,
    /// Columns that stand out of sight, built for a swipe that may follow.
    /// The space itself is at rest while there are any.
    pub ahead: Vec<(SheetColumn, f32)>,
    /// The rail's blend: the anchor's index and the progress.
    pub rail: Option<(usize, f32)>,
    /// A swipe holds the sheet: wheel deltas do not scroll a column riding
    /// under the finger.
    pub swiping: bool,
}

impl SheetModel {
    /// The columns for `motion`.
    pub(crate) fn capture(
        state: &crate::state::WindowState,
        motion: SheetMotion,
        draft_presented: bool,
    ) -> Option<Self> {
        let width = f32::from(state.sidebar_width);
        let spaces = state.presented_spaces();
        let column = |space: &crate::state::Space| {
            let resolved = crate::theme::Theme::resolve(&space.theme);
            let band =
                super::secant_overlay::composite_band(&resolved, resolved.appearance.is_dark());
            SheetColumn::Space(
                Box::new(SidebarModel::capture_space(state, Some(space.id))),
                ColumnLook {
                    theme: super::secant_overlay::theme_spec(&resolved),
                    band,
                    split: SplitLook::capture(&resolved),
                    hairline: resolved.border,
                },
            )
        };
        let active = || {
            spaces
                .iter()
                .find(|space| Some(space.id) == state.active_space_id)
        };
        match motion {
            SheetMotion::Swipe { anchor, progress } => {
                if draft_presented {
                    return None;
                }
                let at = spaces.iter().position(|space| space.id == anchor)?;
                let sign: f32 = if progress >= 0.0 { 1.0 } else { -1.0 };
                let neighbour = if sign > 0.0 {
                    spaces.get(at + 1)
                } else {
                    at.checked_sub(1).and_then(|i| spaces.get(i))
                };
                Some(Self {
                    live: column(&spaces[at]),
                    live_x: -progress * width,
                    inert: neighbour.map(|space| (column(space), (sign - progress) * width)),
                    ahead: Vec::new(),
                    rail: Some((at, progress)),
                    swiping: true,
                })
            }
            SheetMotion::Slide {
                from,
                direction,
                eased,
            } => {
                if draft_presented {
                    return None;
                }
                let from = spaces.iter().find(|space| space.id == from)?;
                Some(Self {
                    live: column(active()?),
                    live_x: direction * (1.0 - eased) * width,
                    inert: Some((column(from), -direction * eased * width)),
                    ahead: Vec::new(),
                    rail: None,
                    swiping: false,
                })
            }
            SheetMotion::Draft {
                to_draft,
                direction,
                eased,
            } => {
                if !draft_presented {
                    return None;
                }
                let space = column(active()?);
                let (live, outgoing) = if to_draft {
                    (SheetColumn::Draft, space)
                } else {
                    (space, SheetColumn::Draft)
                };
                Some(Self {
                    live,
                    live_x: direction * (1.0 - eased) * width,
                    inert: Some((outgoing, -direction * eased * width)),
                    ahead: Vec::new(),
                    rail: None,
                    swiping: false,
                })
            }
            SheetMotion::Ahead { side, columns } => {
                if draft_presented {
                    return None;
                }
                let at = spaces
                    .iter()
                    .position(|space| Some(space.id) == state.active_space_id)?;
                let next = spaces.get(at + 1).map(|space| (space, width));
                let before = at
                    .checked_sub(1)
                    .and_then(|i| spaces.get(i))
                    .map(|space| (space, -width));
                let order = if side < 0.0 {
                    [before, next]
                } else {
                    [next, before]
                };
                let ahead: Vec<_> = order
                    .into_iter()
                    .flatten()
                    .take(columns)
                    .map(|(space, x)| (column(space), x))
                    .collect();
                if ahead.is_empty() {
                    return None;
                }
                Some(Self {
                    live: column(&spaces[at]),
                    live_x: 0.0,
                    inert: None,
                    ahead,
                    rail: None,
                    swiping: false,
                })
            }
        }
    }
}

/// How a split tile is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SplitLook {
    pub plate: crate::ui_types::Hsla,
    /// The split indicator: the space's accent.
    pub rail: crate::ui_types::Hsla,
    pub radius: f32,
}

impl SplitLook {
    pub(crate) fn capture(theme: &crate::theme::Theme) -> Self {
        Self {
            plate: theme.input_bg,
            rail: theme.accent,
            radius: theme.radius.md.into(),
        }
    }
}

/// The space whose column takes input: the sheet's live one while it moves.
/// None is the new-space draft.
pub(crate) fn live_space(model: &SidebarModel, sheet: Option<&SheetModel>) -> Option<uuid::Uuid> {
    match sheet.map(|sheet| &sheet.live) {
        Some(SheetColumn::Space(space, _)) => space.space,
        Some(SheetColumn::Draft) => None,
        None => model.space,
    }
}

/// Whether `key` is a row of a space's column, and if so whether the column
/// taking input holds it.
pub(crate) fn row_is_gone(key: &str, model: &SidebarModel, sheet: Option<&SheetModel>) -> bool {
    if !(key.starts_with("tab-") || key.starts_with("saved-")) {
        return false;
    }
    let shown = match sheet.map(|sheet| &sheet.live) {
        Some(SheetColumn::Space(space, _)) => space.as_ref(),
        Some(SheetColumn::Draft) => return true,
        None => model,
    };
    !shown
        .favorites
        .iter()
        .chain(shown.saved.iter().map(|row| &row.entry))
        .chain(&shown.today)
        .any(|entry| row_key(&entry.id) == key)
}

/// Each Today row that stands in a split group, by its key, with its group:
/// any run of two or more consecutive neighbours sharing a non-zero group
/// forms one minimal split folder (scalable to N panes).
pub(crate) fn split_rows(model: &SidebarModel) -> Vec<(String, u32)> {
    let mut rows = Vec::new();
    let mut at = 0;
    while let Some(entry) = model.today.get(at) {
        if entry.split_group != 0 {
            let group = entry.split_group;
            let mut end = at + 1;
            while model
                .today
                .get(end)
                .is_some_and(|next| next.split_group == group)
            {
                end += 1;
            }
            if end - at >= 2 {
                for pane in &model.today[at..end] {
                    rows.push((row_key(&pane.id), group));
                }
                at = end;
                continue;
            }
        }
        at += 1;
    }
    rows
}

/// Leading inset for a minimal split folder's child tab pills: puts each child
/// row's left edge cleanly past the vertical guide rail (centered under the
/// header's icon at `ROW_LEAD + ICON / 2`), with its favicon aligned directly
/// beneath the header title (`ROW_LEAD + ICON + ICON_GAP`).
fn split_child_inset(depth: u8) -> f32 {
    secant_kit::chrome::spacing::ROW_LEAD
        + f32::from(depth) * secant_kit::chrome::spacing::INDENT
        + secant_kit::chrome::spacing::ICON
}

/// Group name shared by a split folder's hover plate and vertical guide rail.
const SPLIT_FOLDER_GROUP: &str = "tangent-split-folder-group";

/// Opening/closing springs mirroring `secant_kit::chrome::FolderRow` so split
/// folders glide open and tuck shut with the exact same choreography as normal
/// sidebar folders.
const SPLIT_OPEN_SPRING: secant::motion::Spring = secant::motion::Spring::new(0.26, 0.04);
const SPLIT_CLOSE_SPRING: secant::motion::Spring = secant::motion::Spring::new(0.21, 0.0);
const SPLIT_REDUCED_FADE: f32 = 0.14;

#[derive(Clone, Default)]
struct SplitDrawerState {
    last_open: bool,
    spring: secant::motion::Sprung,
    last_time: f64,
    cached_rows: Vec<El>,
}

/// Subtle vertical guide rail in the clean left gutter beside a minimal split
/// folder's indented child pills — centered directly beneath the header icon
/// and never passing under or intersecting a child row's selected candy pill.
fn split_guide_rail(depth: u8, active: bool) -> El {
    let lead = secant_kit::chrome::spacing::ROW_LEAD
        + f32::from(depth) * secant_kit::chrome::spacing::INDENT
        + secant_kit::chrome::spacing::ICON / 2.0
        - 0.75;
    let base_op = if active { 0.45 } else { 0.24 };
    let hover_op = if active { 0.62 } else { 0.45 };
    el().key("split-guide-rail")
        .left(lead)
        .top(2.0)
        .bottom(6.0)
        .width(1.5)
        .radius(0.75)
        .fill(Paint::Ink(Ink::Faint))
        .opacity(base_op)
        .group_hover(SPLIT_FOLDER_GROUP, move |s| s.opacity(hover_op))
        .pass_through()
        .decorative()
}

/// Wraps a split folder header and its panes with the exact same spring drawer
/// choreography and F1->F2 hover card as `FolderStyle::Clean` folders while
/// keeping `split_guide_rail` as the visual differentiator for split groups.
#[allow(clippy::too_many_arguments)]
fn animated_split_folder(
    cx: &mut Cx,
    container_key: String,
    drawer_state_key: &str,
    panes_key: &'static str,
    title: String,
    header: El,
    pane_rows: Vec<El>,
    open: bool,
    depth: u8,
    active: bool,
) -> El {
    // While the drawer moves it asks for its frames, which follow the time.
    // At rest the list isn't built again because another clock runs.
    let now = cx.peek_now();
    let reduced = cx.reduced_motion();
    let dark = cx.theme().dark;

    let state = cx
        .state(drawer_state_key, move || {
            Rc::new(std::cell::RefCell::new(SplitDrawerState {
                last_open: open,
                spring: secant::motion::Sprung::at(if open { 1.0 } else { 0.0 }),
                last_time: now,
                cached_rows: Vec::new(),
            }))
        })
        .get(cx);
    let mut s = state.borrow_mut();
    if open && !pane_rows.is_empty() {
        s.cached_rows = pane_rows.clone();
    }
    let toggled = s.last_open != open;
    s.last_open = open;
    let raw_dt = (now - s.last_time).max(0.0) as f32;
    let dt = if toggled {
        raw_dt.min(1.0 / 60.0)
    } else {
        raw_dt.min(0.05)
    };
    s.last_time = now;

    let open_target = if open { 1.0 } else { 0.0 };
    let moving = if reduced {
        let step = dt / SPLIT_REDUCED_FADE;
        if (s.spring.value - open_target).abs() <= step.max(0.002) {
            s.spring = secant::motion::Sprung::at(open_target);
            false
        } else {
            s.spring.value += (open_target - s.spring.value).signum() * step;
            s.spring.velocity = 0.0;
            true
        }
    } else {
        let spring = if open {
            SPLIT_OPEN_SPRING
        } else {
            SPLIT_CLOSE_SPRING
        };
        s.spring.step(open_target, spring, dt, 0.002)
    };
    let progress = s.spring.value.clamp(0.0, 1.0);
    let animating = moving || (progress > 0.002 && progress < 0.998);
    let closing_rows = if !open && progress > 0.002 {
        s.cached_rows.clone()
    } else {
        if !open && !moving {
            s.cached_rows.clear();
        }
        Vec::new()
    };
    drop(s);
    cx.animate_while(moving);

    let active_rows = if open { pane_rows } else { closing_rows };
    let show_rows = !active_rows.is_empty() && (open || progress > 0.002);

    let mut folder = column()
        .key(container_key)
        .fill_width()
        .radius(11.0)
        .squircle()
        .border_place(secant::paint::BorderPlace::Inside)
        .group(SPLIT_FOLDER_GROUP)
        .role(Role::Group)
        .label(title);

    if show_rows {
        let card_fill = if dark {
            Paint::white(0.05 * progress)
        } else {
            Paint::white(0.34 * progress)
        };
        let card_rim = if dark {
            Paint::white(0.10 * progress)
        } else {
            Paint::black(0.07 * progress)
        };
        folder = folder
            .padding_sides([0.0, 2.5 * progress, 0.0, 2.5 * progress])
            .child(
                el().key("folder-hover-card")
                    .left(-2.5)
                    .right(-2.5)
                    .top(0.0)
                    .bottom(0.0)
                    .radius(11.0)
                    .squircle()
                    .border_place(secant::paint::BorderPlace::Inside)
                    .fill(Paint::Clear)
                    .hairline(Paint::Clear)
                    .group_hover(SPLIT_FOLDER_GROUP, move |s| {
                        s.fill(card_fill).hairline(card_rim)
                    })
                    .pass_through()
                    .decorative(),
            );
    }
    folder = folder.child(header);

    if show_rows {
        let row_count = active_rows.len();
        let styled_rows: Vec<El> = if animating && !reduced {
            let tuck = 1.0 - progress;
            active_rows
                .into_iter()
                .enumerate()
                .map(|(i, r)| {
                    let dy = -tuck * (i.min(6) as f32) * 3.5;
                    let r = if dy.abs() > 0.05 {
                        r.translate(0.0, dy)
                    } else {
                        r
                    };
                    if !open {
                        r.pass_through().decorative()
                    } else {
                        r
                    }
                })
                .collect()
        } else if !open {
            active_rows
                .into_iter()
                .map(|r| r.pass_through().decorative())
                .collect()
        } else {
            active_rows
        };

        let mut body = column()
            .key(panes_key)
            .fill_width()
            .padding_sides([split_child_inset(depth), 0.0, 0.0, 0.0])
            .gap(ROW_GAP)
            .child(split_guide_rail(depth, active))
            .children(styled_rows);
        if !open {
            body = body.pass_through().decorative();
        }

        if animating {
            let rows_opacity = if reduced {
                progress
            } else if open {
                (progress * 1.5).clamp(0.0, 1.0)
            } else {
                (progress * progress).clamp(0.0, 1.0)
            };
            if reduced {
                body = body
                    .opacity(rows_opacity)
                    .margin_sides([0.0, ROW_GAP, 0.0, 0.0]);
                folder = folder.child(body);
            } else {
                let row_h = secant_kit::chrome::spacing::ROW_HEIGHT;
                let full_h =
                    row_count as f32 * row_h + row_count.saturating_sub(1) as f32 * ROW_GAP;
                let drawer_h = (full_h * progress).max(0.0);
                body = body
                    .opacity(rows_opacity)
                    .translate(0.0, (1.0 - progress) * -8.0);
                let mut drawer = column()
                    .key("split-drawer")
                    .fill_width()
                    .height(drawer_h)
                    .margin_sides([0.0, ROW_GAP * progress, 0.0, 0.0])
                    .clip()
                    .child(body);
                if !open {
                    drawer = drawer.pass_through().decorative();
                }
                folder = folder.child(drawer);
            }
        } else {
            folder = folder.child(body.margin_sides([0.0, ROW_GAP, 0.0, 0.0]));
        }
    }
    folder
}

/// A Today split group rendered as a minimal collapsible/renameable folder:
/// one compact header row (split icon, custom or concise joined name,
/// disclosure that folds it, pane count when collapsed, hover separate button,
/// click to switch to it when it is not the one shown, double-click to rename,
/// right-click for the split menu, drag to move the whole group) and each pane
/// as its own addressable row indented past the guide rail, for any number of
/// panes.
fn split_group_folder(
    cx: &mut Cx,
    panes: &[&Entry],
    extras: &SidebarExtras,
    host: &Rc<Host>,
) -> El {
    let Some(lead) = panes.first() else {
        return el();
    };
    let EntryId::Live(lead_target) = lead.id.clone() else {
        return el();
    };
    let group_id = lead.split_group;
    let open = !extras.collapsed_today_splits.contains(&group_id);
    let any_active = panes.iter().any(|p| p.active);
    let any_loading = panes.iter().any(|p| p.loading);
    let title = extras
        .today_split_names
        .get(&group_id)
        .filter(|name| !name.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| {
            crate::state::default_split_title(
                panes.iter().map(|p| (p.title.as_str(), p.url.as_str())),
            )
        });
    let renaming = extras
        .rename
        .as_ref()
        .filter(|model| model.rename.is_today_split(group_id));
    let is_renaming = renaming.is_some();

    let (click_host, toggle_host, dbl, menu, separate) = (
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
        host.clone(),
    );
    let (select_target, menu_target, sep_target) = (
        lead_target.clone(),
        lead_target.clone(),
        lead_target.clone(),
    );
    let icon = SpaceIcon::Glyph(Glyph::Split);
    let any_in_other_window = panes.iter().any(|pane| pane.in_other_window);
    let mut header_row = tab_row(cx, title.clone())
        .name(lead.title.clone())
        .icon(icon)
        .key(format!("split-head-{group_id}"))
        .selected(!open && any_active)
        .loading(any_loading && !open)
        .in_other_window(!open && any_in_other_window)
        .renaming(is_renaming)
        .claims(false)
        .focus_on_press(false)
        .drag(lead.id.clone())
        .on_press(move |_, _| {
            if !is_renaming && (any_in_other_window || !any_active) {
                click_host.emit(HostEvent::TabSelected {
                    target: select_target.clone(),
                });
            }
        })
        .on_disclose(move |_| {
            if !is_renaming {
                toggle_host.request(RootRequest::ToggleTodaySplit(group_id));
            }
        })
        .on_title_double_click(move |_, modifiers| {
            if !is_renaming && !selection_modifier(modifiers) {
                dbl.request(RootRequest::BeginRenameTodaySplit(group_id));
            }
        })
        .on_context_menu(move |_, _| {
            menu.emit(HostEvent::TabContextRequested {
                target: menu_target.clone(),
            })
        })
        .end(RowEnd::Unsplit, move |_| {
            separate.emit(HostEvent::SplitClose {
                target: sep_target.clone(),
            })
        });
    header_row = header_row.folder_look(open);
    if !open {
        header_row = header_row.count(panes.len());
    }
    let header = match renaming {
        Some(model) => {
            super::secant_rename::over_row(cx, El::from(header_row), 0, model, None, host)
        }
        None => El::from(header_row),
    };

    let pane_rows: Vec<El> = if open {
        let rename = extras.rename.as_ref();
        panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                let payload = match panes {
                    [_, _] => match (&pane.id, &panes[1 - i].id) {
                        (EntryId::Live(key), EntryId::Live(peer)) => Some(PaneDrag::Today {
                            pane: key.clone(),
                            peer: peer.clone(),
                        }),
                        _ => None,
                    },
                    _ => None,
                };
                let row = today_row_in(cx, pane, rename, host, 0, payload.clone());
                match payload {
                    Some(payload) => pane_row(cx, row, payload, i == 1, host),
                    None => row,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    animated_split_folder(
        cx,
        format!("split-tile-{group_id}"),
        &format!("tangent-split-drawer/today-{group_id}"),
        "split-panes",
        title,
        header,
        pane_rows,
        open,
        0,
        any_active,
    )
}

fn split_folder_rest_height(open: bool, pane_count: usize) -> f32 {
    if !open || pane_count == 0 {
        return ROW_HEIGHT;
    }
    // The card's 2.5 points above and below.
    let pad = 5.0;
    ROW_HEIGHT
        + ROW_GAP
        + pane_count as f32 * ROW_HEIGHT
        + pane_count.saturating_sub(1) as f32 * ROW_GAP
        + pad
}

/// A saved split rendered as the same minimal collapsible/renameable folder:
/// its header shows the split's custom name (or concise joined pane titles),
/// custom icon (or split glyph), the disclosure that folds it, pane count when
/// collapsed, unload/remove control on hover, single-click to switch to it when
/// it is not the one shown, double-click inline rename, and right-click native
/// split menu; underneath, each pane is an individually addressable row
/// indented past the guide rail.
fn saved_split_folder(
    cx: &mut Cx,
    saved: &super::sidebar_model::SavedEntry,
    split: &super::sidebar_model::SavedSplitEntry,
    depth: u8,
    extras: &SidebarExtras,
    host: &Rc<Host>,
) -> El {
    let EntryId::Saved(folder_key) = saved.entry.id.clone() else {
        return el();
    };
    let open = !split.collapsed;
    let loaded = saved.entry.loaded;
    let end = if loaded {
        RowEnd::Unload
    } else {
        RowEnd::Remove
    };
    let control = {
        let (host, folder) = (host.clone(), folder_key.clone());
        move |_: &mut Act| {
            if let Some(target) = host.saved_target(&folder) {
                host.emit(if loaded {
                    HostEvent::SavedTabUnloaded { target }
                } else {
                    HostEvent::SavedTabRemoved { target }
                });
            }
        }
    };
    let menu = {
        let (host, folder) = (host.clone(), folder_key.clone());
        move |_: &mut Act, _: Pointer| {
            if let Some(target) = host.saved_target(&folder) {
                host.emit(HostEvent::SavedFolderContextRequested { target });
            }
        }
    };
    let renaming = extras
        .rename
        .as_ref()
        .filter(|model| model.rename.is_saved(&folder_key, true));
    let is_renaming = renaming.is_some();
    let is_active = saved.entry.active;
    let lead_pane_key = match &split.panes[0].id {
        EntryId::Saved(key) => Some(key.clone()),
        _ => None,
    };

    let (click_host, toggle_host, dbl) = (host.clone(), host.clone(), host.clone());
    let (toggle_key, dbl_key) = (folder_key.clone(), folder_key.clone());
    let icon = SpaceIcon::parse(&split.icon).unwrap_or(SpaceIcon::Glyph(Glyph::Split));
    let is_in_other_window = saved.entry.in_other_window;
    let mut header_row = tab_row(cx, saved.entry.title.clone())
        .icon(icon)
        .key(format!("saved-split-head-{}", folder_key.uuid()))
        .selected(!open && is_active)
        .loading(saved.entry.loading && !open)
        .in_other_window(!open && is_in_other_window)
        .renaming(is_renaming)
        .indent(depth)
        .claims(false)
        .focus_on_press(false)
        .drag(saved.entry.id.clone())
        .on_press(move |_, _| {
            if !is_renaming
                && (is_in_other_window || !is_active)
                && let Some(lead) = &lead_pane_key
                && let Some(target) = click_host.saved_target(lead)
            {
                click_host.emit(HostEvent::SavedTabActivated { target });
            }
        })
        .on_disclose(move |_| {
            if !is_renaming {
                toggle_host.toggle_saved_folder(&toggle_key);
            }
        })
        .on_title_double_click(move |_, modifiers| {
            if !is_renaming && !selection_modifier(modifiers) {
                dbl.clear_tab_selection();
                dbl.request(RootRequest::BeginRenameSaved(dbl_key.clone()));
            }
        })
        .on_context_menu(menu.clone())
        .end(end, control);
    header_row = header_row.folder_look(open);
    if !open {
        header_row = header_row.count(split.panes.len());
    }
    let header: El =
        super::capture::on_row(cx, El::from(header_row), saved.entry.capture, depth, &[]);
    let header = match renaming {
        Some(model) => super::secant_rename::over_row(cx, header, depth, model, None, host),
        None => header,
    };

    let pane_rows: Vec<El> = if open {
        split
            .panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                let EntryId::Saved(key) = pane.id.clone() else {
                    return el();
                };
                let (press, menu) = (host.clone(), host.clone());
                let (press_id, menu_id) = (pane.id.clone(), pane.id.clone());
                let folder = folder_key.clone();
                let row = with_favicon(tab_row(cx, pane.title.clone()), pane)
                    .key(format!("pane-{}", key.uuid()))
                    .selected(pane.active)
                    .multi_selected(pane.multi_selected)
                    .loading(pane.loading)
                    .in_other_window(pane.in_other_window)
                    .audio(audio(pane))
                    .indent(0)
                    .claims(false)
                    .focus_on_press(false)
                    .press_on(PressOn::Release)
                    .on_down(selection_no_drag)
                    .on_press(move |_, modifiers| press.tab_pressed(&press_id, modifiers))
                    .on_context_menu(move |_, _| menu.tab_context_menu(&menu_id, Some(&folder)));
                // Like Today, only a pair offers a two-way swap gesture.
                let [_, _] = split.panes.as_slice() else {
                    return row.into();
                };
                let EntryId::Saved(peer) = split.panes[1 - i].id.clone() else {
                    return row.into();
                };
                let payload = PaneDrag::Saved {
                    folder: folder_key.clone(),
                    pane: key,
                    peer,
                };
                pane_row(cx, row.drag(payload.clone()).into(), payload, i == 1, host)
            })
            .collect()
    } else {
        Vec::new()
    };
    animated_split_folder(
        cx,
        row_key(&saved.entry.id),
        &format!("tangent-split-drawer/saved-{}", folder_key.uuid()),
        "saved-split-panes",
        saved.entry.title.clone(),
        header,
        pane_rows,
        open,
        depth,
        is_active,
    )
}

/// The sidebar for `model`, its presses acting through `host`. While a new
/// space's draft is presented its sheet takes the space's place (the rail
/// stays).
pub(crate) fn element(
    cx: &mut Cx,
    model: &SidebarModel,
    host: &Rc<Host>,
    draft: Option<&super::secant_space_draft::DraftModel>,
    library: Option<&super::secant_library::LibraryModel>,
    reading: Option<&ReadingListModel>,
    extras: &SidebarExtras,
) -> El {
    // The Library animates the width itself and slides the strip aside.
    let reveal = if library.is_none() {
        extras
            .effective_width
            .and_then(|shown| Reveal::of(shown, model.presence.width))
    } else {
        None
    };
    let strip = strip(cx, model, host, draft, reading, extras, reveal);
    match library {
        Some(library) => super::secant_library::slide(cx, library, strip, host),
        None => strip,
    }
}

/// The sidebar part-way through collapsing or expanding.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reveal {
    /// Its width on screen, which clips it.
    shown: f32,
    /// How far its content has slid out past the left edge.
    shift: f32,
    /// Its content's opacity.
    fade: f32,
}

impl Reveal {
    /// `None` at rest (`shown` at `width`), where the layout is untouched.
    fn of(shown: f32, width: f32) -> Option<Self> {
        let edge = crate::state::COLLAPSED_SIDEBAR_EDGE;
        if shown >= width || width <= edge {
            return None;
        }
        let q = ((shown - edge) / (width - edge)).clamp(0.0, 1.0);
        let t = ((q - 0.15) / (0.75 - 0.15)).clamp(0.0, 1.0);
        Some(Self {
            shown,
            shift: width - shown,
            fade: t * t * (3.0 - 2.0 * t),
        })
    }
}

/// Only mounted cards take up space inside the measured footer.
fn media_slot(cx: &mut Cx, extras: &SidebarExtras, width: f32, host: &Rc<Host>) -> Option<El> {
    let width = (width - 2.0 * SIDEBAR_INSET).max(120.0);
    let player = extras
        .media
        .as_ref()
        .map(|m| super::secant_media_chip::element(cx, m, width, host));
    let Some(notice) = &extras.update else {
        return player;
    };
    // Both cards yield to the recent downloads overlay as one footer.
    Some(
        column()
            .fill_width()
            .gap(FOOTER_GAP)
            .child(update::element(cx, width, notice, host))
            .children(player),
    )
}

/// Fixed height of the dismissible "Drag to add Favorites" empty-state card.
const FAVORITES_CARD_HEIGHT: f32 = 112.0;

/// Cached dashed rounded-rect outline for the empty Favorites card so steady
/// frames never re-allocate or re-rasterize the vector border.
fn dashed_rounded_rect_icon(w: f32, h: f32, radius: f32) -> secant::vector::Icon {
    use secant::vector::{Icon, Path};
    use std::cell::RefCell;

    let key = (w.round().max(24.0) as u16, h.round().max(24.0) as u16);
    thread_local! {
        static CACHE: RefCell<Option<((u16, u16), Icon)>> = const { RefCell::new(None) };
    }
    if let Some(icon) = CACHE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, i)| i.clone())
    }) {
        return icon;
    }

    let (wf, hf) = (key.0 as f32, key.1 as f32);
    let inset = 1.0_f32;
    let x0 = inset;
    let y0 = inset;
    let x1 = (wf - inset).max(x0 + 2.0);
    let y1 = (hf - inset).max(y0 + 2.0);
    let r = radius.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5);

    // Sample the rounded-rect perimeter clockwise as a closed polyline, then
    // walk it by arc length emitting crisp dash/gap strokes.
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(80);
    let mut push_arc = |cx: f32, cy: f32, start_deg: f32, end_deg: f32| {
        const STEPS: usize = 10;
        for i in 0..=STEPS {
            let t = i as f32 / STEPS as f32;
            let a = (start_deg + (end_deg - start_deg) * t).to_radians();
            pts.push([cx + r * a.cos(), cy + r * a.sin()]);
        }
    };
    push_arc(x1 - r, y0 + r, -90.0, 0.0);
    push_arc(x1 - r, y1 - r, 0.0, 90.0);
    push_arc(x0 + r, y1 - r, 90.0, 180.0);
    push_arc(x0 + r, y0 + r, 180.0, 270.0);
    if let Some(&first) = pts.first() {
        pts.push(first);
    }

    let mut seg_lens: Vec<f32> = Vec::with_capacity(pts.len());
    let mut total = 0.0_f32;
    for pair in pts.windows(2) {
        let len = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
        seg_lens.push(len);
        total += len;
    }

    let sample_at = |dist: f32| -> [f32; 2] {
        let mut rem = dist.clamp(0.0, total);
        for (i, &len) in seg_lens.iter().enumerate() {
            if rem <= len || i + 1 == seg_lens.len() {
                let t = if len > 1e-4 {
                    (rem / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let a = pts[i];
                let b = pts[i + 1];
                return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            rem -= len;
        }
        pts[0]
    };

    // Fit an integer number of (dash + gap) cycles evenly around the perimeter
    // so the seam never crowds or clips.
    let target_period = 10.5_f32;
    let cycles = (total / target_period).round().max(8.0) as usize;
    let period = total / cycles as f32;
    let dash = period * 0.56;
    let mut path = Path::new();
    for c in 0..cycles {
        let d0 = c as f32 * period;
        let d1 = (d0 + dash).min(total);
        let steps = ((d1 - d0) / 1.5).ceil().max(1.0) as usize;
        let p0 = sample_at(d0);
        path = path.move_to(p0[0], p0[1]);
        for s in 1..=steps {
            let p = sample_at(d0 + (d1 - d0) * (s as f32 / steps as f32));
            path = path.line_to(p[0], p[1]);
        }
    }

    let icon = Icon::new([0.0, 0.0, wf, hf], vec![path.stroke(1.25)]);
    CACHE.with(|c| *c.borrow_mut() = Some((key, icon.clone())));
    icon
}

/// Crisp 5-point star glyph for the centered badge inside the Favorites card.
fn favorites_star_icon() -> secant::vector::Icon {
    use secant::vector::{Icon, Path};
    use std::cell::RefCell;

    thread_local! {
        static STAR: RefCell<Option<Icon>> = const { RefCell::new(None) };
    }
    if let Some(icon) = STAR.with(|s| s.borrow().clone()) {
        return icon;
    }
    let mut path = Path::new();
    let cx = 12.0_f32;
    let cy = 12.4_f32;
    let outer = 9.2_f32;
    let inner = 4.2_f32;
    for i in 0..10 {
        let r = if i % 2 == 0 { outer } else { inner };
        let angle = (-90.0_f32 + i as f32 * 36.0).to_radians();
        let x = cx + r * angle.cos();
        let y = cy + r * angle.sin();
        path = if i == 0 {
            path.move_to(x, y)
        } else {
            path.line_to(x, y)
        };
    }
    let icon = Icon::new([0.0, 0.0, 24.0, 24.0], vec![path.close().fill()]);
    STAR.with(|s| *s.borrow_mut() = Some(icon.clone()));
    icon
}

/// The dismissible "Drag to add Favorites" empty-state card: dashed
/// rounded border, centered circular star badge, title + two-line subtitle,
/// top-right `×` dismiss control, and live Favorites drop target.
fn favorites_empty_card(cx: &mut Cx, width: f32, host: &Rc<Host>, takes: bool) -> El {
    let over = cx.state("favorites-card-drag-over", || false);
    let dragging_over = over.get(cx) && cx.drag_source().is_some();
    let t = cx.theme();
    let dark = t.dark;
    let card_w = width.max(120.0);
    let border_paint = if dark {
        Paint::white(0.20)
    } else {
        Paint::black(0.20)
    };
    let rest_fill = Paint::Clear;
    let drop_fill = if dark {
        Paint::white(0.06)
    } else {
        Paint::black(0.05)
    };
    let drop_border = Paint::Raw(t.accent, 0.85);
    let badge_bg = if dark {
        Paint::white(0.95)
    } else {
        Paint::black(0.86)
    };
    let badge_halo = if dark {
        Paint::white(0.12)
    } else {
        Paint::black(0.08)
    };
    let star_cutout = if dark {
        Paint::Raw(
            secant::color::Oklch::new(0.14, t.surface.c * 0.4, t.surface.h_deg),
            1.0,
        )
    } else {
        Paint::white(0.98)
    };
    let close_hover = if dark {
        Paint::white(0.12)
    } else {
        Paint::black(0.08)
    };
    let close_press = if dark {
        Paint::white(0.20)
    } else {
        Paint::black(0.14)
    };

    let badge = row()
        .size(28.0, 28.0)
        .radius(14.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(badge_halo)
        .child(
            row()
                .size(22.0, 22.0)
                .radius(11.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .fill(badge_bg)
                .child(
                    icon(&favorites_star_icon())
                        .size(13.0, 13.0)
                        .ink(star_cutout),
                ),
        );

    let copy = column()
        .fill_width()
        .fill_height()
        .padding_sides([14.0, 14.0, 14.0, 12.0])
        .align(Align::Center)
        .justify(Justify::Center)
        .gap(5.0)
        .child(badge)
        .child(
            text("Drag to add Favorites")
                .font_size(12.5)
                .weight(600.0)
                .ink(Ink::Primary)
                .text_align(TextAlign::Center),
        )
        .child(
            text("Favorites keep your most used sites and apps close")
                .font_size(11.0)
                .weight(450.0)
                .ink(Ink::Quiet)
                .wrap()
                .text_align(TextAlign::Center)
                .max_width((card_w - 28.0).min(176.0)),
        );

    const FAVORITES_DISMISS_GROUP: &str = "favorites-hint-dismiss";
    let dismiss_host = host.clone();
    let close =
        move |_: &mut Act| dismiss_host.request(RootRequest::SetFavoritesHintDismissed(true));
    let dismiss = row()
        .key("favorites-hint-dismiss")
        .top(7.0)
        .right(7.0)
        .size(20.0, 20.0)
        .radius(5.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .group(FAVORITES_DISMISS_GROUP)
        .fill(Paint::Clear)
        .hover(move |s| s.fill(close_hover))
        .press_scale(0.92)
        .pressed(move |s| s.fill(close_press))
        .animate_look(secant::motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label("Dismiss Favorites hint")
        .focusable()
        .shortcut("escape", close.clone())
        .on_press(close)
        .child(
            icon(&glyph(Glyph::Close))
                .size(11.0, 11.0)
                .ink(Ink::Quiet)
                .group_hover(FAVORITES_DISMISS_GROUP, |s| s.ink(Ink::Primary))
                .animate_look(secant::motion::SNAPPY),
        );

    let mut card = stack()
        .key("favorites-empty-card")
        .width(card_w)
        .height(FAVORITES_CARD_HEIGHT)
        .margin_sides([0.0, 0.0, 0.0, SECTION_GAP])
        .radius(12.0)
        .squircle()
        .clip()
        .fill(if dragging_over { drop_fill } else { rest_fill });

    if dragging_over {
        card = card
            .border(1.5, drop_border)
            .border_place(BorderPlace::Inside);
    } else {
        let dashed = icon(&dashed_rounded_rect_icon(
            card_w,
            FAVORITES_CARD_HEIGHT,
            12.0,
        ))
        .left(0.0)
        .top(0.0)
        .size(card_w, FAVORITES_CARD_HEIGHT)
        .ink(border_paint)
        .pass_through()
        .decorative();
        card = card.child(dashed);
    }

    card = card.child(copy).child(dismiss);

    if takes {
        let drop_host = host.clone();
        card = card
            .on_drag_enter::<EntryId>(move |act| over.set(act, true))
            .on_drag_leave::<EntryId>(move |act| over.set(act, false))
            .on_drop::<EntryId>(move |act, dragged, _| {
                over.set(act, false);
                drop_host.favorite_dropped(&dragged, 0);
            })
            .animate_look(secant::motion::SNAPPY);
    }
    card
}

const ROW_PITCH: f32 = ROW_HEIGHT + ROW_GAP;
const OVERSCAN: f32 = 10.0 * ROW_PITCH;

/// A single interval for Saved (including nested folders) and Today.
/// Non-leaf rows keep their own layout and disclosure state. A consecutive
/// run of offscreen leaves occupies one inert spacer, including internal
/// gaps. The surrounding kit column supplies the gaps at its ends.
struct RowWindow(Option<std::ops::Range<f32>>);

impl RowWindow {
    fn omit(&self, top: f32) -> bool {
        self.0
            .as_ref()
            .is_some_and(|range| top + ROW_HEIGHT <= range.start || top >= range.end)
    }

    fn spacer(count: usize) -> (El, f32) {
        let height = count as f32 * ROW_PITCH - ROW_GAP;
        (
            el().fill_width().height(height).pass_through().decorative(),
            height,
        )
    }
}

/// The places in front of and behind a Saved row.
fn slot_before(row: &SavedEntry) -> Option<SavedSlot> {
    match &row.entry.id {
        EntryId::Saved(key) => Some(SavedSlot::Before(key.clone())),
        EntryId::Live(_) => None,
    }
}

fn slot_after(row: &SavedEntry) -> Option<SavedSlot> {
    match &row.entry.id {
        EntryId::Saved(key) => Some(SavedSlot::After(key.clone())),
        EntryId::Live(_) => None,
    }
}

/// Consume one visible subtree. A folder owns only its immediate children:
/// nested folders get their own header, disclosure state and drop targets.
struct SavedTree<'a> {
    rows: std::iter::Peekable<std::slice::Iter<'a, SavedEntry>>,
    extras: &'a SidebarExtras,
    host: &'a Rc<Host>,
    space: &'a str,
    steady: bool,
    window: &'a RowWindow,
}

impl<'a> SavedTree<'a> {
    fn render(&mut self, cx: &mut Cx, row: &'a SavedEntry, top: f32) -> (El, f32) {
        let (extras, host, space) = (self.extras, self.host, self.space);
        if let Some(split) = &row.split {
            let height = split_folder_rest_height(!split.collapsed, split.panes.len());
            return (
                saved_split_folder(cx, row, split, row.depth, extras, host),
                height,
            );
        }
        let Some((collapsed, _)) = row.folder else {
            if self.window.omit(top) {
                let mut count = 1;
                while self.window.omit(top + count as f32 * ROW_PITCH)
                    && self
                        .rows
                        .next_if(|next| {
                            next.depth == row.depth && next.folder.is_none() && next.split.is_none()
                        })
                        .is_some()
                {
                    count += 1;
                }
                return RowWindow::spacer(count);
            }
            let element = match (&row.entry.id, &extras.rename) {
                (EntryId::Saved(key), Some(model)) if model.rename.is_saved(key, false) => {
                    saved_row(cx, &row.entry, row.depth, Some(model), host)
                }
                // Remembered, as a Today row is.
                _ => cx.memo(
                    row_key(&row.entry.id),
                    (Through(host.clone()), row.entry.clone(), row.depth),
                    |cx, (host, entry, depth)| saved_row(cx, entry, *depth, None, &host.0),
                ),
            };
            return (element, ROW_HEIGHT);
        };

        let (drop, drop_into, toggle, menu) =
            (host.clone(), host.clone(), host.clone(), host.clone());
        let (toggle_id, menu_id, folder_id) = (
            row.entry.id.clone(),
            row.entry.id.clone(),
            row.entry.id.clone(),
        );
        let renaming = extras.rename.as_ref().filter(|model| match &row.entry.id {
            EntryId::Saved(key) => model.rename.is_saved(key, true),
            EntryId::Live(_) => false,
        });
        let mut folder = folder_row(cx, row.entry.title.clone(), !collapsed)
            .key(row_key(&row.entry.id))
            .indent(row.depth)
            .folder_style(secant_kit::chrome::FolderStyle::Clean)
            .keep_rows()
            .window(self.window.0.as_ref().map(|range| (range.start, range.end)))
            .focusable(renaming.is_none())
            .renaming(renaming.is_some())
            .press_on(PressOn::Down)
            .claims(false)
            .on_toggle(move |act| {
                flyouts::dismiss(act);
                if let EntryId::Saved(key) = &toggle_id {
                    toggle.toggle_saved_folder(key);
                }
            })
            .on_context_menu(move |_, _| {
                if let EntryId::Saved(key) = &menu_id
                    && let Some(target) = menu.saved_target(key)
                {
                    menu.emit(HostEvent::SavedFolderContextRequested { target });
                }
            });
        if self.steady
            && renaming.is_none()
            && let EntryId::Saved(key) = &row.entry.id
        {
            let target = flyouts::Trigger::Folder(key.clone());
            folder =
                folder.on_header_hover(move |act, over| flyouts::hover(act, target.clone(), over));
        }
        // Kit slots count children. Each is a place next to a row on screen,
        // which the host finds again in the whole tree.
        let mut slots = Vec::new();
        let mut last = None;
        let mut child_top = top + ROW_PITCH + 2.5;
        while let Some(child) = self.rows.next_if(|child| child.depth > row.depth) {
            slots.extend(slot_before(child));
            last = Some(child);
            let (element, height) = self.render(cx, child, child_top);
            child_top += height + ROW_GAP;
            folder = folder.child_sized(element, height);
        }
        let end = match last {
            // Rows it doesn't show may follow the last one it does.
            Some(last) if collapsed => slot_after(last),
            _ => self
                .rows
                .peek()
                .map_or(Some(SavedSlot::End), |next| slot_before(next)),
        };
        slots.extend(end);
        let folder = folder
            .on_drop::<EntryId>(move |_, dragged, slot| {
                if let Some(slot) = slots.get(slot) {
                    drop.saved_dropped(&dragged, slot);
                }
            })
            .on_drop_into::<EntryId>(move |_, dragged| {
                if let EntryId::Saved(key) = &folder_id {
                    drop_into.saved_dropped_into_folder(&dragged, key);
                }
            });
        let height = folder.rest_height();
        let folder: El = if self.steady {
            cx.scope(format!("folder/{space}/{}", row_key(&row.entry.id)), |cx| {
                folder.motion(cx).into()
            })
        } else {
            folder.into()
        };
        let element = match renaming {
            Some(model) => super::secant_rename::over_row(cx, folder, row.depth, model, None, host),
            None => folder,
        };
        (element, height)
    }
}

/// Lists from this many rows on hold only the rows in sight.
const WINDOWED: usize = 80;

/// Whether the keyboard is in the sidebar, asked only by a list long enough
/// to hold fewer rows than it has.
fn keeps_stops(cx: &Cx, model: &SidebarModel) -> bool {
    model.saved.len() + model.today.len() >= WINDOWED && cx.focused()
}

/// Where a space's column stands.
#[derive(Clone, Copy, PartialEq)]
enum Standing {
    /// It takes input and its rows move: at rest, and under a finger, which
    /// carries it as it rested.
    Resting,
    /// It takes input, and arrives without the motion of its rows.
    Arriving,
    /// Shown only.
    Inert,
}

/// A space's column in `theme`, remembered and given only what it shows: the
/// playing card, an update's notice, a folder's hover panel, the sidebar's
/// width while it slides and the place of the sheet are the strip's, and none
/// of them builds sixty rows again. It is remembered as its space's, so the
/// column a swipe takes hold of is the one that rested. A drag needs its
/// catchers, so its builds are not kept.
#[allow(clippy::too_many_arguments)]
fn remembered_column(
    cx: &mut Cx,
    theme: &secant::theme::Theme,
    model: &SidebarModel,
    host: &Rc<Host>,
    reading: Option<&ReadingListModel>,
    extras: &SidebarExtras,
    standing: Standing,
    catchers: &mut Vec<El>,
) -> El {
    let live = standing != Standing::Inert;
    let key = format!(
        "column/{}",
        model
            .space
            .map_or_else(String::new, |space| space.to_string())
    );
    let focused = keeps_stops(cx, model);
    cx.themed(theme, |cx| {
        if cx.drag_source().is_some() {
            let steady = live
                && extras
                    .sheet
                    .as_ref()
                    .is_none_or(|sheet| !sheet.ahead.is_empty());
            return cx.scope(key, |cx| {
                space_column(
                    cx, model, host, reading, extras, live, steady, focused, catchers,
                )
            });
        }
        let extras = SidebarExtras {
            media: None,
            update: None,
            effective_width: None,
            sidebar_bar: None,
            sheet: None,
            ..extras.clone()
        };
        let facts = (
            Through(host.clone()),
            model.clone(),
            reading.cloned(),
            extras,
            standing,
            focused,
        );
        cx.memo(
            key,
            facts,
            |cx, (host, model, reading, extras, standing, focused)| {
                space_column(
                    cx,
                    model,
                    &host.0,
                    reading.as_ref(),
                    extras,
                    *standing != Standing::Inert,
                    *standing == Standing::Resting,
                    *focused,
                    &mut Vec::new(),
                )
            },
        )
    })
}

/// One space's column: its name and favourites stay put, and everything
/// between them and the rail scrolls as one surface. A
/// display column (`live` false) shows the same rows and takes nothing.
///
/// While a drag is on, the live column puts in `catchers` (in the strip's
/// coordinates) the parts that hold the drag's aim still as its rows move:
/// the whole destination grid aims into favourites, and the header below
/// it aims at the top of Saved.
#[allow(clippy::too_many_arguments)]
fn space_column(
    cx: &mut Cx,
    model: &SidebarModel,
    host: &Rc<Host>,
    reading: Option<&ReadingListModel>,
    extras: &SidebarExtras,
    live: bool,
    steady: bool,
    focused: bool,
    catchers: &mut Vec<El>,
) -> El {
    let width = model.presence.width;
    let inner = width - 2.0 * SIDEBAR_INSET;
    let takes = live && !extras.sealed;
    // The rows' motion is on only while `steady`: the kit's springs live per
    // space so a space switch never inherits the previous space's favourites
    // height or row memory.
    let drag_on = takes && steady && cx.drag_source().is_some();
    let show_empty_card =
        model.favorites.is_empty() && !extras.favorites_hint_dismissed && !extras.sealed;
    let tiles: Vec<_> = model
        .favorites
        .iter()
        .map(|entry| favorite_tile(cx, entry, host))
        .collect();
    // The gap under the favourites is theirs: with none, the header sits
    // at the top, and a drag that opens the first cell opens it.
    let mut grid = favorites(cx)
        .width(inner)
        .tiles(tiles)
        .trailing_gap(SECTION_GAP);
    if !extras.sealed {
        let drop = host.clone();
        grid =
            grid.on_drop::<EntryId>(move |_, dragged, slot| drop.favorite_dropped(&dragged, slot));
    }
    let space = model
        .space
        .map_or_else(String::new, |space| space.to_string());
    let grid: El = cx.scope(format!("favorites/{space}"), |cx| {
        if show_empty_card {
            if drag_on
                && model
                    .spaces
                    .iter()
                    .any(|space| Some(space.id) == model.space)
            {
                let drop = host.clone();
                let top = extras.sheet_top() + SECTION_GAP + FAVORITES_CARD_HEIGHT + SECTION_GAP;
                let header = el()
                    .key("space-header-catch")
                    .left(SIDEBAR_INSET)
                    .top(top)
                    .width(inner)
                    .height(ROW_HEIGHT);
                catchers.push(secant_kit::chrome::header_drop::<EntryId>(
                    "Saved".to_string(),
                    move |_, dragged| drop.saved_dropped(&dragged, &SavedSlot::Top),
                )(header));
            }
            return favorites_empty_card(cx, inner, host, takes);
        }
        if takes && steady {
            grid = grid.motion(cx);
        }
        if drag_on {
            // Share one boundary. A new row belongs to the expanded
            // grid immediately, even while the header is sliding down.
            let height = grid.drop_height();
            let empty_reach = if height == 0.0 {
                ROW_HEIGHT * 0.45
            } else {
                0.0
            };
            let top = extras.sheet_top() + SECTION_GAP;
            let boundary = top + height + empty_reach;
            catchers.push(grid.drop_zone(top, boundary).left(SIDEBAR_INSET).top(0.0));
            if model
                .spaces
                .iter()
                .any(|space| Some(space.id) == model.space)
            {
                let drop = host.clone();
                let header = el()
                    .key("space-header-catch")
                    .left(SIDEBAR_INSET)
                    .top(boundary)
                    .width(inner)
                    .height(ROW_HEIGHT - empty_reach);
                catchers.push(secant_kit::chrome::header_drop::<EntryId>(
                    "Saved".to_string(),
                    move |_, dragged| drop.saved_dropped(&dragged, &SavedSlot::Top),
                )(header));
            }
        }
        grid.into()
    });
    // Zero height, out of the column's flow (no gap of its own): where the
    // sidebar's content starts, for the drag zones.
    let content = el()
        .key(probe_keys::SIDEBAR_CONTENT)
        .left(0.0)
        .right(0.0)
        .top(0.0)
        .height(0.0)
        .decorative();
    let header = space_header(cx, model, extras, host, live);
    let scroll_key = format!("{SIDEBAR_BODY}-{}", extras.scroll_visit);
    // The lists fill whatever width they get, so a drag of the sidebar's
    // edge lays them out again and builds none of their rows.
    let body = if cx.drag_source().is_some() {
        cx.scope("lists", |cx| {
            space_lists(cx, model, host, reading, extras, live, steady, focused)
        })
    } else {
        let mut model = model.clone();
        model.presence.width = 0.0;
        let facts = (
            Through(host.clone()),
            model,
            reading.cloned(),
            extras.clone(),
            live,
            steady,
            focused,
        );
        cx.memo(
            "lists",
            facts,
            |cx, (host, model, reading, extras, live, steady, focused)| {
                space_lists(
                    cx,
                    model,
                    &host.0,
                    reading.as_ref(),
                    extras,
                    *live,
                    *steady,
                    *focused,
                )
            },
        )
    };
    // One slot whether or not the column is live, so the body keeps its
    // element path. The body clips its own content. Keep the indicators
    // in the padding outside that clip so scrolling glyphs never show through.
    const RULE: f32 = 1.0;
    let mut region = stack()
        .fill_width()
        .grow()
        .basis(0.0)
        .clip()
        .padding_xy(0.0, RULE)
        .child(body.fill_height());
    if live {
        // Scroll tells: a hairline under the fixed header once
        // content is above, one above the rail while content remains below.
        // Read the edge at paint time so the first wheel delta doesn't
        // rebuild every saved tab just to fade in the top rule.
        let hairline = |edge| {
            el().left(0.0)
                .right(0.0)
                .height(RULE)
                .pass_through()
                .decorative()
                .fill(paint(extras.hairline))
                .scroll_indicator(&scroll_key, edge)
                .animate_look(HAIRLINE_FADE)
        };
        region = region
            .child(hairline(ScrollEdge::Before).key("scroll-before").top(-RULE))
            .child(
                hairline(ScrollEdge::After)
                    .key("scroll-after")
                    .bottom(-RULE),
            );
    }
    column()
        .width(width)
        .fill_height()
        .child(
            column()
                .fill_width()
                .padding_sides([SIDEBAR_INSET, SECTION_GAP, SIDEBAR_INSET, 0.0])
                .child(content)
                .child(grid)
                .children(header),
        )
        .child(region)
}

/// What scrolls in a space's column: Saved, the Reading List and the open
/// tabs. It knows nothing of the sidebar's width.
#[allow(clippy::too_many_arguments)]
fn space_lists(
    cx: &mut Cx,
    model: &SidebarModel,
    host: &Rc<Host>,
    reading: Option<&ReadingListModel>,
    extras: &SidebarExtras,
    live: bool,
    steady: bool,
    focused: bool,
) -> El {
    let drag_on = live && !extras.sealed && steady && cx.drag_source().is_some();
    let space = model
        .space
        .map_or_else(String::new, |space| space.to_string());
    // Saved: rows, and folders holding the rows under them, in one list
    // that takes Today rows. Folded by the space header, the list stays and
    // holds only the open tabs and their folders.
    let mut saved = row_list(cx, "Saved");
    let shown_saved: &[SavedEntry] = &model.saved;
    let scroll_key = format!("{SIDEBAR_BODY}-{}", extras.scroll_visit);
    // Drag slots and landing ghosts address the complete list. Keep all
    // keyboard stops available while focus is in chrome, and all names
    // available to assistive navigation. Small lists need no windowing.
    let virtualize = shown_saved.len() + model.today.len() >= WINDOWED
        && extras.rename.is_none()
        && cx.drag_source().is_none()
        && cx.drag_landing().is_none()
        && !extras.assistive_navigation;
    let window = RowWindow(virtualize.then(|| {
        if live {
            cx.scroll_window(&scroll_key, OVERSCAN)
        } else {
            0.0..cx.size().map_or(1600.0, |size| size.1) + OVERSCAN
        }
    }));
    let mut top = 0.0;
    let mut tree = SavedTree {
        window: &window,
        rows: shown_saved.iter().peekable(),
        extras,
        host,
        space: &space,
        steady,
    };
    let mut slots: Vec<SavedSlot> = Vec::new();
    let mut last = None;
    let dragging = cx.dragging::<EntryId>();
    let single = |entry: &Entry| matches!(entry.id, EntryId::Live(_)) && entry.split_group == 0;
    let dragged = dragging.as_ref().and_then(|id| {
        model
            .today
            .iter()
            .position(|entry| &entry.id == id && single(entry))
    });
    let saved_source = dragging.as_ref().and_then(|id| {
        model
            .saved
            .iter()
            .position(|row| &row.entry.id == id && row.folder.is_none() && row.split.is_none())
    });
    let from_grid = dragging
        .as_ref()
        .is_some_and(|id| model.favorites.iter().any(|entry| &entry.id == id));
    let saved_dragged = from_grid || saved_source.is_some();
    let mut saved_onto: Vec<(usize, secant_kit::chrome::OntoSide, SavedKey)> = Vec::new();
    let position = |row: &SavedEntry| {
        shown_saved
            .iter()
            .position(|other| std::ptr::eq(other, row))
    };
    while let Some(row) = tree.rows.next() {
        slots.extend(slot_before(row));
        last = Some(row);
        if (dragged.is_some() || saved_dragged)
            && dragging.as_ref() != Some(&row.entry.id)
            && row.depth == 0
            && row.folder.is_none()
            && row.split.is_none()
            && let EntryId::Saved(key) = &row.entry.id
        {
            let side = if from_grid || saved_source.is_some_and(|from| Some(from) < position(row)) {
                secant_kit::chrome::OntoSide::Leading
            } else {
                secant_kit::chrome::OntoSide::Trailing
            };
            saved_onto.push((slots.len() - 1, side, key.clone()));
        }
        let (element, height) = tree.render(cx, row, top);
        top += height + ROW_GAP;
        saved = saved.child_sized(element, height);
    }
    let saved_end = slots.len();
    slots.push(match last {
        // Closed, the section may hold rows behind the last one it shows,
        // and with none on screen a drop on it saves at the top.
        Some(last) if extras.saved_collapsed => slot_after(last).unwrap_or(SavedSlot::End),
        None if extras.saved_collapsed => SavedSlot::Top,
        _ => SavedSlot::End,
    });
    let saved = {
        let (drop, onto) = (host.clone(), host.clone());
        let targets: Vec<_> = saved_onto
            .iter()
            .map(|(item, side, _)| (*item, *side))
            .collect();
        if matches!(cx.dragging::<PaneDrag>(), Some(PaneDrag::Saved { .. })) {
            let host = host.clone();
            let slots = slots.clone();
            saved = saved.on_drop::<PaneDrag>(move |_, pane, slot| {
                if let Some(slot) = slots.get(slot) {
                    pane.commit(&host, PaneDrop::Saved(slot.clone()));
                }
            });
        }
        saved
            .on_drop::<EntryId>(move |_, dragged, slot| {
                if let Some(slot) = slots.get(slot) {
                    drop.saved_dropped(&dragged, slot);
                }
            })
            .on_drop_onto::<EntryId>(targets, move |_, dragged, item, side| {
                if let Some((_, _, key)) = saved_onto.iter().find(|(at, _, _)| *at == item) {
                    onto.saved_split_dropped(&dragged, key, side);
                }
            })
    };
    // The rule between the pinned rows and the open tabs: its room is what
    // separates them, so an empty Saved leaves no hole. It and the Reading
    // List above it are Saved's end to a drag: no gap there aims at nothing.
    let rule = stack()
        .key("pinned-rule")
        .fill_width()
        .height(2.0 * RULE_MARGIN)
        .decorative()
        .child(
            el().left(0.0)
                .right(0.0)
                .top(RULE_MARGIN)
                .height(1.0)
                .fill(glaze(cx).rule),
        );
    let rule = if drag_on {
        saved.catch(rule, saved_end)
    } else {
        rule
    };
    let has_saved = !shown_saved.is_empty();
    let reading_top = if has_saved { SECTION_GAP } else { ROW_GAP };
    if has_saved {
        top -= ROW_GAP;
    }
    let reading = reading.map(|reading| {
        top += reading_top + READING_LINE;
        if !reading.list.collapsed {
            top += reading.list.rows.len() as f32 * reading.row_height;
            if reading.list.more.is_some() {
                top += READING_LINE;
            }
        }
        let reading = column()
            .key("reading-slot")
            .fill_width()
            .padding_sides([0.0, reading_top, 0.0, 0.0])
            .child(reading_list(reading, host));
        if drag_on {
            saved.catch(reading, saved_end)
        } else {
            reading
        }
    });
    let saved = list_in_motion(cx, "saved-rows", model, steady, saved, &window);
    top += 2.0 * RULE_MARGIN + ROW_PITCH;
    let today_window = if window.0.is_some() && focused {
        RowWindow(None)
    } else {
        window
    };

    // Keyed: the Reading List coming and going above it never moves its
    // place in the tree (a focused New Tab keeps focus).
    let new_tab = {
        let host = host.clone();
        let tip_theme = cx.theme().clone();
        // On the down.
        on_down(
            El::from(action_row(cx, Glyph::Plus, "New Tab").claims(false)),
            move |_| host.request(RootRequest::Command(Command::NewTab)),
        )
        .key("new-tab")
        .tooltip(move || {
            secant_kit::tooltip_with_keys(&tip_theme, "New Tab", &["⌘", "T"]).layer(Place::TOOLTIP)
        })
    };
    // A split tile is one item of the list: a slot past it counts both of its
    // tabs.
    let mut today: Vec<(El, f32)> = Vec::with_capacity(model.today.len());
    let mut today_starts: Vec<usize> = Vec::with_capacity(model.today.len() + 1);
    let mut onto: Vec<(usize, secant_kit::chrome::OntoSide, crate::state::TabKey)> = Vec::new();
    let mut at = 0;
    while let Some(entry) = model.today.get(at) {
        today_starts.push(at);
        if entry.split_group == 0 && today_window.omit(top) {
            let start = at;
            while model
                .today
                .get(at)
                .is_some_and(|next| next.split_group == 0)
                && today_window.omit(top)
            {
                at += 1;
                top += ROW_PITCH;
            }
            today.push(RowWindow::spacer(at - start));
            continue;
        }
        if entry.split_group != 0 {
            let group = entry.split_group;
            let mut end = at + 1;
            while model
                .today
                .get(end)
                .is_some_and(|next| next.split_group == group)
            {
                end += 1;
            }
            if end - at >= 2 {
                let panes: Vec<&Entry> = model.today[at..end].iter().collect();
                let open = !extras.collapsed_today_splits.contains(&group);
                let h = split_folder_rest_height(open, panes.len());
                today.push((split_group_folder(cx, &panes, extras, host), h));
                top += h + ROW_GAP;
                at = end;
                continue;
            }
        }
        if let (Some(from), EntryId::Live(key)) = (dragged, &entry.id)
            && from != at
            && single(entry)
        {
            // Until the pointer crosses the engaged row, the slot opens
            // on the side matching list order (the tab higher in the
            // list leading); then it follows the pointer's half.
            let side = if from < at {
                secant_kit::chrome::OntoSide::Leading
            } else {
                secant_kit::chrome::OntoSide::Trailing
            };
            onto.push((today.len(), side, key.clone()));
        } else if let EntryId::Live(key) = &entry.id
            && saved_dragged
            && single(entry)
        {
            // From Saved, above: it leads until the pointer says.
            onto.push((
                today.len(),
                secant_kit::chrome::OntoSide::Leading,
                key.clone(),
            ));
        }
        today.push((
            today_row(cx, entry, extras.rename.as_ref(), host),
            ROW_HEIGHT,
        ));
        top += ROW_PITCH;
        at += 1;
    }
    let today_end = today.len();
    today_starts.push(model.today.len());
    let keys: Vec<crate::state::TabKey> = model
        .today
        .iter()
        .filter_map(|entry| {
            if let EntryId::Live(key) = &entry.id {
                Some(key.clone())
            } else {
                None
            }
        })
        .collect();
    let today = {
        let drop = host.clone();
        // Grow to catch drops anywhere below the last tab only while a drag is
        // live; at rest, empty space below Today stays a window-drag zone.
        let split = host.clone();
        let targets: Vec<_> = onto.iter().map(|(item, side, _)| (*item, *side)).collect();
        let mut list = row_list(cx, "Tabs").grow(cx.drag_source().is_some());
        for (el, h) in today {
            list = list.child_sized(el, h);
        }
        if matches!(cx.dragging::<PaneDrag>(), Some(PaneDrag::Today { .. })) {
            let host = host.clone();
            let anchors: Vec<_> = today_starts.iter().map(|&i| keys.get(i).cloned()).collect();
            list = list.on_drop::<PaneDrag>(move |_, pane, slot| {
                if let Some(anchor) = anchors.get(slot) {
                    pane.commit(&host, PaneDrop::Today(anchor.as_ref()));
                }
            });
        }
        list.on_drop::<EntryId>(move |_, dragged, slot| {
            let target_slot = today_starts.get(slot).copied().unwrap_or(keys.len());
            drop.today_dropped(&dragged, &keys, &today_starts, target_slot);
        })
        .on_drop_onto::<EntryId>(targets, move |_, dragged, item, side| {
            if let Some((_, _, key)) = onto.iter().find(|(at, _, _)| *at == item) {
                split.split_dropped(&dragged, key, side);
            }
        })
    };
    // New Tab, and the gap under it, are Today's first slot to a drag.
    let new_tab = column()
        .key("new-tab-slot")
        .fill_width()
        .padding_sides([0.0, 0.0, 0.0, ROW_GAP])
        .child(new_tab);
    let new_tab = if drag_on {
        today.catch(new_tab, 0)
    } else {
        new_tab
    };
    // Let the last tab scroll five rows clear of the rail. Keep this space
    // outside the tab list so it adds no keyboard stop or insertion slot.
    let tail = el().fill_width().height(5.0 * ROW_PITCH - 2.0 * FOOTER_GAP);
    let tail = if drag_on {
        today.catch(tail, today_end)
    } else {
        tail.decorative()
    };
    let today = list_in_motion(cx, "today-rows", model, steady, today, &today_window)
        .role(Role::TabList)
        .label("Tabs")
        .key(probe_keys::TODAY);

    let body = column()
        .fill_width()
        .grow()
        .padding_sides([SIDEBAR_INSET, 0.0, SIDEBAR_INSET, 0.0])
        .child(saved)
        .children(reading)
        .child(rule)
        .child(new_tab)
        .child(today)
        .child(tail);
    // A press on its bare part is not taken: the region scrolls and is
    // otherwise the sidebar's.
    if live {
        body.key(scroll_key.clone())
            .scroll()
            .role(Role::Group)
            .on_press_through(|_| {})
    } else {
        body.clip()
    }
}

/// The room above and below the pinned rows' rule.
const RULE_MARGIN: f32 = 8.0;

/// The space's header under its favourites: its icon in its own hue and its
/// name. A press folds the Saved rows, the "…" or a secondary press opens the
/// space's menu, and a tab dropped on it is saved at the top.
///
/// Hidden from assistive technology: the same menu is on the rail's tab for the
/// space, and the gate's logs pin that walk.
fn space_header(
    cx: &mut Cx,
    model: &SidebarModel,
    extras: &SidebarExtras,
    host: &Rc<Host>,
    live: bool,
) -> Option<El> {
    let space = model
        .spaces
        .iter()
        .find(|space| Some(space.id) == model.space)?;
    let renaming = extras
        .rename
        .as_ref()
        .filter(|rename| rename.rename.is_space(space.id));
    // The field takes the name's place while it is edited.
    let name = if renaming.is_some() {
        String::new()
    } else {
        space.name.clone()
    };
    let icon = SpaceIcon::parse(&space.icon).unwrap_or(SpaceIcon::Glyph(Glyph::Globe));
    let mut pill = space_pill(cx, name)
        .icon(icon)
        .seed(space.seed)
        .collapsed(extras.saved_collapsed, model.has_saved);
    let acts = live && !extras.sealed;
    if acts {
        let (toggle, menu, drop) = (host.clone(), host.clone(), host.clone());
        let space_id = space.id.to_string();
        pill = pill
            .on_toggle(move |_| {
                toggle.request(RootRequest::ToggleSavedSection);
            })
            .on_menu(move |_, _| {
                menu.emit(HostEvent::SpaceMenuRequested {
                    space_id: space_id.clone(),
                })
            })
            .on_drop::<EntryId>("Saved", move |_, dragged| {
                drop.saved_dropped(&dragged, &SavedSlot::Top)
            })
            .motion(cx);
    }
    let pill = El::from(pill).decorative();
    let pill = if acts { pill } else { pill.pass_through() };
    let field = renaming.map(|rename| super::secant_rename::over_header(cx, rename, host));
    Some(
        stack()
            .key("space-header-slot")
            .fill_width()
            .height(ROW_HEIGHT)
            .child(pill)
            .children(field),
    )
}

/// The hairlines' fade: 120ms, as a spring without bounce.
const HAIRLINE_FADE: secant::motion::Spring =
    secant::motion::Spring::new(super::anim::FADE_MS / 1000.0, 0.0);

/// A list of `model`'s space, in a scope of its own (the kit's motion keeps
/// its memory per scope, and each space's rows are their own), with that
/// motion on while `steady`: rows arriving and leaving, and the room a drag
/// opens where it will land.
fn list_in_motion(
    cx: &mut Cx,
    name: &str,
    model: &SidebarModel,
    steady: bool,
    list: RowList,
    window: &RowWindow,
) -> El {
    let space = model
        .space
        .map_or_else(String::new, |space| space.to_string());
    cx.scope(format!("{name}/{space}"), |cx| {
        if !steady {
            return list.into();
        }
        // Crossing the overscan boundary isn't a tab insertion/removal.
        // Reset arrival memory without changing any element keys or paths.
        match &window.0 {
            Some(range) => cx.component(&format!("window-{}-{}", range.start, range.end), |cx| {
                list.motion(cx).into()
            }),
            None => list.motion(cx).into(),
        }
    })
}

/// The new-space draft as a column of the sheet.
fn draft_column(
    cx: &mut Cx,
    width: f32,
    draft: &super::secant_space_draft::DraftModel,
    host: &Rc<Host>,
) -> El {
    column()
        .width(width)
        .fill_height()
        .padding_sides([SIDEBAR_INSET, 0.0, SIDEBAR_INSET, 0.0])
        .child(
            el().key(probe_keys::SIDEBAR_CONTENT)
                .fill_width()
                .height(0.0)
                .decorative(),
        )
        .child(
            column()
                .grow()
                .fill_width()
                .clip()
                .child(super::secant_space_draft::element(cx, draft, host)),
        )
}

/// A display-only column of the sheet at `x`: drawn, and any press on it
/// stops there, so no row under the pointer acts
/// mid-slide. Keyed by whose it is: one that stood out of sight keeps its
/// elements when it starts to move.
fn inert_column(whose: &SheetColumn, column: El, width: f32, x: f32) -> El {
    let whose = match whose {
        SheetColumn::Space(space, _) => space
            .space
            .map_or_else(String::new, |space| space.to_string()),
        SheetColumn::Draft => "draft".to_string(),
    };
    let shown = stack()
        .key("inert-column")
        .fill_width()
        .fill_height()
        .child(column.pass_through().decorative())
        .child(
            el().fill_width()
                .fill_height()
                .press_keeps_focus()
                .on_press_down(|_| {})
                .decorative(),
        );
    stack()
        .key(format!("beside/{whose}"))
        .width(width)
        .fill_height()
        .translate(x, 0.0)
        .child(shown)
}

/// The sidebar's own column: what the Library slides aside. The kit's
/// `sidebar` layout, composed here because the sheet must clip at the
/// sidebar's full width (the kit's slot clips inside its padding) and its
/// live column may be the one riding in (the kit's neighbour is inert).
fn strip(
    cx: &mut Cx,
    model: &SidebarModel,
    host: &Rc<Host>,
    draft: Option<&super::secant_space_draft::DraftModel>,
    reading: Option<&ReadingListModel>,
    extras: &SidebarExtras,
    reveal: Option<Reveal>,
) -> El {
    let width = model.presence.width;
    let active = model
        .spaces
        .iter()
        .position(|space| space.active)
        .unwrap_or(0);
    let ids: Rc<Vec<uuid::Uuid>> = Rc::new(model.spaces.iter().map(|space| space.id).collect());
    let spaces = {
        let (pick, menu, add, library) = (host.clone(), host.clone(), host.clone(), host.clone());
        let menu_ids = ids.clone();
        // `footer` insets its children by `SIDEBAR_INSET` on both sides, so
        // hand the space rail its actual inner width rather than the outer
        // sidebar width (preventing the rail from overflowing into Downloads/+).
        let rail_width = (width - 2.0 * SIDEBAR_INSET).max(0.0);
        let mut rail = space_rail(cx, "space-rail", rail_width)
            .claims(false)
            .active(active)
            .swipe(extras.sheet.as_ref().and_then(|sheet| sheet.rail));
        for space in &model.spaces {
            let icon = SpaceIcon::parse(&space.icon).unwrap_or(SpaceIcon::Glyph(Glyph::Globe));
            rail = rail.space(space.name.clone(), icon, space.seed);
        }
        // An Incognito window has the one space for as long as it's open: no
        // other to add, and nothing about it to rename, theme or delete.
        if !extras.sealed {
            rail = rail
                .on_context_menu(move |_, index, _| {
                    if let Some(space) = menu_ids.get(index) {
                        menu.emit(HostEvent::SpaceMenuRequested {
                            space_id: space.to_string(),
                        });
                    }
                })
                .on_add(move |_| add.request(RootRequest::Command(Command::NewSpace)));
        }
        rail.on_pick(move |_, index| {
            if let Some(space) = ids.get(index) {
                pick.request(RootRequest::SwitchSpace(*space));
            }
        })
        // The Library button: through the root.
        .on_downloads_hover(|act, over| flyouts::hover(act, flyouts::Trigger::Downloads, over))
        .on_downloads(move |_| {
            library.request(RootRequest::OpenLibrary(
                crate::state::LibrarySection::Downloads,
            ))
        })
        .build(cx)
    };

    // The window's toggle, in the traffic-light row: outside the sidebar's
    // navigation, and no Tab stop: ⌘S is its key.
    let toggle = {
        let host = host.clone();
        El::from(
            toolbar_button(cx, Glyph::Sidebar, "Hide sidebar")
                .shortcut(&["⌘", "S"])
                .focus_stop(false)
                .on_press(move |act| {
                    // Its press focuses the sidebar.
                    act.focus_key(secant_kit::chrome::SIDEBAR_NAV);
                    host.request(RootRequest::Command(Command::ToggleSidebar));
                }),
        )
        .key(probe_keys::TOGGLE_BUTTON)
    };

    let quiet = SidebarExtras {
        media: None,
        update: None,
        split: extras.split,
        rename: None,
        sheet: None,
        scroll_visit: 0,
        assistive_navigation: extras.assistive_navigation,
        hairline: extras.hairline,
        effective_width: None,
        saved_collapsed: extras.saved_collapsed,
        sealed: extras.sealed,
        page_takes: Vec::new(),
        collapsed_today_splits: extras.collapsed_today_splits.clone(),
        today_split_names: extras.today_split_names.clone(),
        sidebar_bar: None,
        window_fullscreen: extras.window_fullscreen,
        favorites_hint_dismissed: extras.favorites_hint_dismissed,
    };
    let catchers = std::cell::RefCell::new(Vec::new());
    let build = |cx: &mut Cx, column: &SheetColumn, live: bool| -> Option<El> {
        match column {
            SheetColumn::Space(space, look) => {
                let theme = secant::theme::Theme::resolve(look.theme);
                let standing = match &extras.sheet {
                    _ if !live => Standing::Inert,
                    Some(sheet) if sheet.swiping => Standing::Resting,
                    _ => Standing::Arriving,
                };
                let extras = SidebarExtras {
                    split: Some(look.split),
                    hairline: look.hairline,
                    ..if live { extras.clone() } else { quiet.clone() }
                };
                let (lo, hi) = look.band;
                Some(
                    remembered_column(
                        cx,
                        &theme,
                        space,
                        host,
                        reading,
                        &extras,
                        standing,
                        &mut catchers.borrow_mut(),
                    )
                    .ink_band(lo, hi),
                )
            }
            SheetColumn::Draft => draft.map(|draft| draft_column(cx, width, draft, host)),
        }
    };
    let beside = |cx: &mut Cx, column: &SheetColumn, x: f32| {
        Some(inert_column(column, build(cx, column, false)?, width, x))
    };
    let ahead: Vec<El> = extras
        .sheet
        .iter()
        .flat_map(|sheet| &sheet.ahead)
        .filter_map(|(column, x)| beside(cx, column, *x))
        .collect();
    let (live, live_is_draft, inert) =
        match extras.sheet.as_ref().filter(|sheet| sheet.ahead.is_empty()) {
            Some(sheet) => {
                let live = build(cx, &sheet.live, true)
                    .unwrap_or_else(|| el().decorative())
                    .translate(sheet.live_x, 0.0);
                let inert = sheet
                    .inert
                    .as_ref()
                    .and_then(|(column, x)| beside(cx, column, *x));
                (live, matches!(sheet.live, SheetColumn::Draft), inert)
            }
            None => match draft {
                Some(draft) => (draft_column(cx, width, draft, host), true, None),
                None => {
                    let theme = cx.theme().clone();
                    (
                        remembered_column(
                            cx,
                            &theme,
                            model,
                            host,
                            reading,
                            extras,
                            Standing::Resting,
                            &mut catchers.borrow_mut(),
                        ),
                        false,
                        None,
                    )
                }
            },
        };
    // Keyed by what it holds, so a focused row keeps its place in the tree
    // as the sheet starts and stops moving.
    let sheet = stack()
        .key("space-sheet")
        .fill_width()
        .grow()
        .clip()
        .child(live.key(if live_is_draft {
            "draft-column"
        } else {
            "space-column"
        }))
        .children(inert)
        .children(ahead);
    let media = if live_is_draft {
        None
    } else {
        media_slot(cx, extras, width, host)
    };
    // The empty slot's spacing belongs above the footer. Keeping an empty
    // chip inside would make eight points of bare sidebar undraggable.
    let margin = if !live_is_draft && media.is_none() {
        2. * FOOTER_GAP
    } else {
        FOOTER_GAP
    };
    let media = match (media, flyouts::status(cx, host)) {
        (Some(media), Some(status)) => Some(
            column()
                .fill_width()
                .gap(FOOTER_GAP)
                .child(media)
                .child(status),
        ),
        (None, status) if !live_is_draft => status,
        (media, _) => media,
    };
    let (sheet, media) = flyouts::beneath_recents(cx, sheet, media);
    // Measure the container, including every mounted card and its current
    // expansion. The rail alone is not the start of the non-draggable area.
    let footer = column()
        .key(probe_keys::SIDEBAR_FOOTER)
        .fill_width()
        .padding_sides([SIDEBAR_INSET, 0.0, SIDEBAR_INSET, 0.0])
        .gap(FOOTER_GAP)
        .margin_sides([0.0, margin, 0.0, 0.0])
        .children(media)
        .child(spaces.key("space-rail"));
    // The traffic-light row: the window's own buttons, then the toggle, on
    // the card toolbar's centre line. In Sidebar URL Bar mode, compact Back,
    // Forward, and Reload/Stop controls sit at the right end of this same row.
    // Its bare space moves the window.
    let lights_left = if extras.window_fullscreen {
        SIDEBAR_INSET
    } else {
        LIGHTS_ROOM
    };
    let mut lights = row()
        .key("lights")
        .width(width)
        .height(LIGHTS_HEIGHT)
        .padding_sides([lights_left, WINDOW_INSET, SIDEBAR_INSET, 0.0])
        .align(Align::Center)
        .window_drag()
        .child(toggle);
    let url_bar_row = if let Some(bar) = &extras.sidebar_bar {
        let nav_emit = |verb: NavVerb| {
            let host = host.clone();
            move |_: &mut Act| host.emit(pane_nav_event(None, verb))
        };
        let back_btn = {
            let mut b = toolbar_button(cx, Glyph::Back, "Back")
                .shortcut(&["⌘", "←"])
                .compact(true)
                .enabled(bar.back)
                .focus_stop(false);
            if bar.back {
                b = b.on_press(nav_emit(NavVerb::Back));
                if let Some(target) = bar.active_tab.clone().filter(|_| !bar.webkit) {
                    b = b.on_hold(super::secant_back_history::hold(
                        host,
                        target,
                        false,
                        cx.theme().dark,
                    ));
                }
            }
            El::from(b).key("sidebar-back")
        };
        let fwd_btn = {
            let mut b = toolbar_button(cx, Glyph::Forward, "Forward")
                .shortcut(&["⌘", "→"])
                .compact(true)
                .enabled(bar.forward)
                .focus_stop(false);
            if bar.forward {
                b = b.on_press(nav_emit(NavVerb::Forward));
                if let Some(target) = bar.active_tab.clone().filter(|_| !bar.webkit) {
                    b = b.on_hold(super::secant_back_history::hold(
                        host,
                        target,
                        true,
                        cx.theme().dark,
                    ));
                }
            }
            El::from(b).key("sidebar-forward")
        };
        let reload_btn = reload_button(
            cx,
            bar.loading,
            bar.reload_pulse,
            nav_emit(NavVerb::Reload),
            nav_emit(NavVerb::Stop),
        )
        .key("sidebar-reload")
        .compact(true)
        .enabled(bar.page_shown && bar.reload_enabled)
        .focus_stop(false);
        lights =
            lights
                .child(el().grow().height(1.0).pass_through().decorative())
                .child(
                    row()
                        .key(probe_keys::SIDEBAR_NAV_CLUSTER)
                        .gap(1.0)
                        .align(Align::Center)
                        .children(bar.translation.as_ref().map(|id| {
                            super::secant_top_bar::translation_button(cx, host, id, true)
                        }))
                        .child(back_btn)
                        .child(fwd_btn)
                        .child(reload_btn),
                );

        let shown = if bar.page_shown {
            bar.shown.clone()
        } else {
            String::new()
        };
        let at = bar.copied_ago.map(|ago| cx.now() - ago);
        let mut pill = sidebar_url_bar(cx, shown)
            .marker(if bar.page_shown { bar.marker } else { None })
            .copied(cx, at);
        if bar.page_shown && bar.marker_interactive {
            let host = host.clone();
            pill = pill.on_page_info(move |_, _| {
                host.request(RootRequest::ToggleSiteMenuFromLock);
            });
        }
        if bar.url_interactive || !bar.page_shown {
            let host = host.clone();
            pill = pill.on_press(move |_| host.request(RootRequest::OpenPalette));
        }
        if bar.page_shown && !bar.address.is_empty() {
            let host = host.clone();
            pill =
                pill.on_copy(move |_| host.request(RootRequest::Command(Command::CopyCurrentUrl)));
        }
        if bar.page_shown {
            let host = host.clone();
            pill = pill.site_menu(bar.site_menu_open, move |_| {
                host.request(RootRequest::ToggleSiteMenu)
            });
        }
        if bar.page_shown && bar.page_actions_visible {
            pill = pill.pin_hover_group(SIDEBAR_HOVER).pinned_actions(
                width - 2.0 * SIDEBAR_INSET,
                bar.pinned.iter().map(|action| action.button(host)),
            );
        }
        let pill = El::from(pill);
        let pill = if bar.address.is_empty() {
            pill
        } else {
            pill.value(bar.address.clone())
        };
        Some(
            row()
                .key(probe_keys::SIDEBAR_URL_BAR)
                .fill_width()
                .padding_sides([
                    SIDEBAR_INSET,
                    SIDEBAR_URL_BAR_TOP_GAP,
                    SIDEBAR_INSET,
                    SIDEBAR_URL_BAR_BOTTOM_GAP,
                ])
                .child(pill.key(probe_keys::URL_PILL)),
        )
    } else {
        None
    };
    // A deliberate pull frees a page-eligible tab. Break out sooner when
    // grabbed near the right edge, and use a smaller return threshold.
    // A pane released over the page cancels instead of hitting a list slot.
    let mut catchers = catchers.into_inner();
    if !extras.sealed && !live_is_draft && cx.drag_source().is_some() {
        let page_droppable = cx
            .dragging::<EntryId>()
            .is_some_and(|id| extras.page_takes.contains(&id));
        let lane = el()
            .key("drag-lane")
            .left(SIDEBAR_INSET)
            .top(0.)
            .width(width - 2. * SIDEBAR_INSET)
            .height(1.)
            .pass_through()
            .decorative();
        catchers.push(if page_droppable {
            lane.drag_lane::<EntryId>(SIDEBAR_INSET + 12.)
                .lane_breakout(36., 14.)
        } else if cx.dragging::<PaneDrag>().is_some() {
            lane.drag_lane::<PaneDrag>(SIDEBAR_INSET + 12.)
        } else {
            lane.drag_lane::<EntryId>(f32::INFINITY)
        });
        let media = if extras.media.is_some() {
            super::sidebar::MEDIA_CHIP_HEIGHT + FOOTER_GAP
        } else {
            FOOTER_GAP
        };
        let notice = if extras.update.is_some() {
            update::COMPACT + FOOTER_GAP
        } else {
            0.0
        };
        let footer_top = cx.size().map_or(f32::INFINITY, |(_, height)| {
            height - SIDEBAR_INSET - secant_kit::chrome::RAIL_HEIGHT - media - notice
        });
        let ghost_w = if page_droppable && cx.drag_off_lane() {
            f32::INFINITY
        } else {
            width - 2.0 * SIDEBAR_INSET
        };
        let ghost_top = extras.sheet_top();
        secant_kit::chrome::ghost_within(
            cx,
            Some([
                SIDEBAR_INSET,
                ghost_top,
                ghost_w,
                (footer_top - ghost_top).max(ROW_HEIGHT),
            ]),
        );
    } else {
        secant_kit::chrome::ghost_within(cx, None);
    }
    let nav = column()
        .width(width)
        .grow()
        .padding_sides([0.0, 0.0, 0.0, SIDEBAR_INSET])
        .key(SIDEBAR_NAV)
        .role(Role::Navigation)
        .label("Sidebar")
        .focus_on_press()
        .children(url_bar_row)
        .child(sheet)
        .child(footer);
    let strip = column()
        .key(probe_keys::SIDEBAR)
        .group(SIDEBAR_HOVER)
        .instant_hover_exit()
        .fill_height();
    match reveal {
        // The lights row holds still, so the toggle never crosses the
        // traffic lights; the rest leaves past the left edge. A transform,
        // so the tiles' springs do not trail it.
        Some(Reveal { shown, shift, fade }) => strip
            .width(shown)
            .clip()
            .child(lights.opacity(fade))
            .child(nav.translate(-shift, 0.0).opacity(fade))
            .children(catchers),
        None => strip
            .width(width)
            .child(lights)
            .child(nav)
            .children(catchers),
    }
}

/// Where the first control after the traffic lights starts: the host's
/// 16pt inset, the 60pt cluster and a 10pt gap.
const LIGHTS_ROOM: f32 = 16.0 + 60.0 + 10.0;

/// The traffic-light row's height: the sidebar's content starts under it.
const LIGHTS_HEIGHT: f32 = WINDOW_INSET + TOOLBAR_HEIGHT;

const SIDEBAR_HOVER: &str = "sidebar";
const SIDEBAR_URL_BAR_TOP_GAP: f32 = 2.0;
const SIDEBAR_URL_BAR_BOTTOM_GAP: f32 = 6.0;

/// Bottom y coordinate (in window points) of the sidebar URL bar capsule when
/// Sidebar URL Bar mode is active — used to hang the Site Menu and extension
/// popups cleanly below the address bar.
pub(crate) const SIDEBAR_URL_BAR_BOTTOM: f32 =
    LIGHTS_HEIGHT + SIDEBAR_URL_BAR_TOP_GAP + SIDEBAR_URL_BAR_HEIGHT;

impl SidebarExtras {
    /// The ghost and both drop targets use strip coordinates. Their origin
    /// follows the space sheet, including the optional URL bar above it.
    fn sheet_top(&self) -> f32 {
        if self.sidebar_bar.is_some() {
            SIDEBAR_URL_BAR_BOTTOM + SIDEBAR_URL_BAR_BOTTOM_GAP
        } else {
            LIGHTS_HEIGHT
        }
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::Reveal;

    #[test]
    fn at_rest_nothing_moves_and_the_ends_of_the_ease_are_exact() {
        assert_eq!(Reveal::of(240.0, 240.0), None, "at its width");
        assert_eq!(Reveal::of(300.0, 240.0), None, "past it");
        let gone = Reveal::of(8.0, 240.0).expect("collapsed");
        assert_eq!((gone.shown, gone.shift, gone.fade), (8.0, 232.0, 0.0));
        let nearly = Reveal::of(239.0, 240.0).expect("still moving");
        assert_eq!(
            nearly.fade, 1.0,
            "the content is whole before the width lands"
        );
        let middle = Reveal::of(124.0, 240.0).expect("half way");
        assert!((middle.fade - 0.5).abs() < 0.2, "{middle:?}");
    }
}

#[cfg(test)]
mod favicon_tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use secant::scene::Prim;

    use super::super::secant_favicons::{self, tests::VALID};
    use super::*;
    use crate::state::{Png, ProfileKey, TabKey};
    use crate::ui_types::PngImage;

    fn entry(id: EntryId, favicon: Option<Png>) -> Entry {
        Entry {
            id,
            title: "A site".into(),
            url: "https://site.example/".into(),
            favicon,
            custom_icon: String::new(),
            active: false,
            multi_selected: false,
            loaded: true,
            loading: false,
            audible: false,
            muted: false,
            capture: Default::default(),
            split_group: 0,
            split_stacked: false,
            in_other_window: false,
            peek: None,
        }
    }

    fn live(favicon: Option<Png>) -> Entry {
        entry(
            EntryId::Live(TabKey::new(
                ProfileKey::new("Default"),
                uuid::Uuid::from_u128(1),
            )),
            favicon,
        )
    }

    fn saved(favicon: Option<Png>) -> Entry {
        let key = SavedTarget::new(
            ProfileKey::new("Default"),
            uuid::Uuid::from_u128(2),
            uuid::Uuid::from_u128(3),
        );
        entry(EntryId::Saved(key.key()), favicon)
    }

    /// The bitmap ids a built element draws.
    fn pictures(build: impl Fn(&mut Cx, &Rc<Host>) -> El + 'static) -> Vec<u64> {
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            800.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let spec = ThemeSpec {
            seed: Seed::new(0.26, 0.7, 265.0),
            appearance: Appearance::Dark,
        };
        let mut ui = Ui::new(spec, move |cx| build(cx, &host));
        ui.frame(240.0, 200.0, 0.0);
        let drawn = ui.scene().prims.iter().filter_map(|prim| match prim {
            Prim::Picture(picture) => Some(picture.bitmap.id()),
            _ => None,
        });
        drawn.collect()
    }

    fn today(favicon: Option<Png>) -> Vec<u64> {
        let row = live(favicon);
        pictures(move |cx, host| today_row(cx, &row, None, host))
    }

    fn saved_list(favicon: Option<Png>) -> Vec<u64> {
        let row = saved(favicon);
        pictures(move |cx, host| saved_row(cx, &row, 0, None, host))
    }

    fn tile(favicon: Option<Png>) -> Vec<u64> {
        let tile = live(favicon);
        pictures(move |cx, host| {
            let built = favorite_tile(cx, &tile, host);
            favorites(cx).width(200.0).tiles(vec![built]).into()
        })
    }

    #[test]
    fn autofill_uses_its_own_icons_unless_the_user_picked_one() {
        let mut tab = live(None);
        for (url, glyph) in [
            ("tangent://passwords", Glyph::Key),
            ("tangent://addresses", Glyph::MapPin),
            ("tangent://payments", Glyph::CreditCard),
        ] {
            tab.url = url.into();
            assert_eq!(entry_icon(&tab), Some(SpaceIcon::Glyph(glyph)));
        }
        tab.custom_icon = "⭐".into();
        assert_eq!(entry_icon(&tab), Some(SpaceIcon::Emoji("⭐".into())));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn narrow_today_titles_keep_their_separator_and_site_bitmap() {
        const TITLE: &str = "Sign in ・ Cloudflare Access — 日本語 हिन्दी";
        let png: Png = Arc::new(PngImage::from_bytes(VALID.to_vec()));
        let id = secant_favicons::bitmap(&png).unwrap().id();
        let window = |appearance, selected| {
            let state = Rc::new(RefCell::new(WindowState::new(
                1280.0,
                800.0,
                std::ptr::null_mut(),
                None,
                None,
            )));
            let host = Host::new(state.clone(), HostBridge::for_window(state));
            let mut entry = live(Some(png.clone()));
            entry.title = TITLE.into();
            entry.active = selected;
            let spec = ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance,
            };
            Ui::new(spec, move |cx| today_row(cx, &entry, None, &host))
        };
        let mut windows = [
            window(Appearance::Light, true),
            window(Appearance::Dark, false),
        ];
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for ui in &mut windows {
            // The 160 point sidebar has eight points of inset on each side.
            ui.frame(144.0, 40.0, 0.0);
            let title = ui
                .scene()
                .texts()
                .find(|t| t.shaped.shown == TITLE)
                .expect("full title under the fade");
            let [start, end] = title.fade.expect("long titles fade at the edge");
            assert!(title.origin[0] < start && start < end && end <= 144.0);
            assert!(
                title
                    .shaped
                    .runs
                    .iter()
                    .flat_map(|r| &r.glyphs)
                    .all(|g| g.0 != 0)
            );
            assert!(
                (title.shaped.width - secant::text::shape_line(TITLE, 12.0, 500.0).width).abs()
                    < 0.01
            );
            assert!(
                ui.scene()
                    .prims
                    .iter()
                    .any(|p| matches!(p, Prim::Picture(pic) if pic.bitmap.id() == id))
            );

            // Isolate the real title so the plate, icon and close button
            // cannot contribute pixels to the measurement.
            let mut render = |fade| {
                let mut scene = secant::scene::Scene::default();
                let mut label = title.clone();
                label.fade = fade;
                scene.prims.push(Prim::Text(label));
                gpu.render(&scene, 144.0, 40.0, 2.0).unwrap()
            };
            let faded = render(title.fade);
            let plain = render(None);
            let ink = |image: &secant::gpu::Image, from: f32, to: f32| -> u32 {
                (0..image.height)
                    .flat_map(|y| {
                        ((2.0 * from).ceil() as u32..(2.0 * to).ceil() as u32)
                            .map(move |x| u32::from(image.pixel(x, y)[3]))
                    })
                    .sum()
            };
            let edge = ink(&faded, start, end);
            assert!(
                edge > 0 && edge < ink(&plain, start, end),
                "the title fades gradually"
            );
            assert_eq!(ink(&faded, end, 144.0), 0, "no ink beyond the title slot");
        }
    }

    #[test]
    fn every_row_kind_draws_the_decoded_favicon() {
        let png: Png = Arc::new(PngImage::from_bytes(VALID.to_vec()));
        let id = secant_favicons::bitmap(&png)
            .expect("the product logo decodes")
            .id();
        assert_eq!(today(Some(png.clone())), vec![id], "Today row");
        assert_eq!(saved_list(Some(png.clone())), vec![id], "Saved row");
        assert!(tile(Some(png)).contains(&id), "Favorite tile");
    }

    #[test]
    fn custom_favorite_icon_replaces_the_site_bitmap() {
        for value in ["🧪", "phosphor:star"] {
            let mut item = saved(Some(Arc::new(PngImage::from_bytes(VALID.to_vec()))));
            item.custom_icon = value.into();
            let drawn = pictures(move |cx, host| {
                let built = favorite_tile(cx, &item, host);
                favorites(cx).width(200.0).tiles(vec![built]).into()
            });
            assert!(drawn.is_empty(), "custom icon should replace the favicon");
        }
    }

    #[test]
    fn bad_favicon_bytes_draw_the_fallback_like_no_favicon() {
        let bad = || Some(Arc::new(PngImage::from_bytes(b"not a png".to_vec())));
        for drawn in [
            today(bad()),
            saved_list(bad()),
            tile(bad()),
            today(None),
            saved_list(None),
            tile(None),
        ] {
            assert!(
                drawn.is_empty(),
                "no bitmap without a decoded favicon: {drawn:?}"
            );
        }
    }
}

#[cfg(test)]
mod drag_drop_tests {
    use super::*;
    use crate::state::{ProfileKey, SavedTab, TabKey};

    fn saved_item(
        space: uuid::Uuid,
        id: u128,
        is_favorite: bool,
        loaded: bool,
        is_folder: bool,
    ) -> (SavedTab, Option<crate::state::Tab>) {
        let profile = ProfileKey::new("Default");
        let tab_key =
            loaded.then(|| TabKey::new(profile.clone(), uuid::Uuid::from_u128(1000 + id)));
        let live_tab = tab_key.as_ref().map(|key| crate::state::Tab {
            key: key.clone(),
            title: format!("Item {id}"),
            url: format!("https://example.com/{id}"),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            space_id: space,
            split_group: 0,
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: Default::default(),
            url_bar_color: None,
            split_stacked: false,
            in_other_window: false,
        });
        let row = SavedTab {
            target: SavedTarget::new(profile, space, uuid::Uuid::from_u128(id)),
            title: format!("Item {id}"),
            url: if is_folder {
                String::new()
            } else {
                format!("https://example.com/{id}")
            },
            favicon_png: None,
            tab_key,
            is_favorite,
            favorite_index: if is_favorite { 0 } else { u32::MAX },
            icon: String::new(),
            is_folder,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
            split_layout: None,
            folder_open: false,
        };
        (row, live_tab)
    }

    fn setup_host(items: Vec<(SavedTab, Option<crate::state::Tab>)>) -> (Rc<Host>, uuid::Uuid) {
        let space = uuid::Uuid::from_u128(0x5ace);
        let (saved_tabs, tabs): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let tabs: Vec<_> = tabs.into_iter().flatten().collect();
        let (_frame, state) = super::super::test_frame::mount(move |state| {
            state.active_space_id = Some(space);
            state.saved_tabs = saved_tabs;
            state.tabs = tabs;
        });
        super::super::test_frame::take_events();
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        (host, space)
    }

    use super::super::{
        secant_overlay::{OverlayPaint, OverlayRoot},
        test_frame,
    };

    fn hover_root(host: &Host) -> (OverlayRoot, OverlayPaint) {
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(
            host.state.clone(),
            HostBridge::for_window(host.state.clone()),
        );
        let paint = OverlayPaint {
            sidebar: Some(SidebarModel::capture(&host.state.borrow())),
            width: 1028.0,
            height: 800.0,
            ..Default::default()
        };
        root.layout(paint.clone(), 1028.0, 800.0, 0.0);
        (root, paint)
    }

    fn hover_at(root: &mut OverlayRoot, paint: &OverlayPaint, rect: [f32; 4], now: f64) {
        let [x, y, w, h] = rect;
        root.ui().input(Input::PointerMove {
            x: x + w * 0.5,
            y: y + h * 0.5,
        });
        root.layout(paint.clone(), 1028.0, 800.0, now);
        root.layout(paint.clone(), 1028.0, 800.0, now + 0.45);
        root.layout(paint.clone(), 1028.0, 800.0, now + 0.65);
    }

    #[test]
    fn hover_folder_searches_only_descendants_and_activates_the_match() {
        let rows = [0, 1, 1, 2, 0]
            .into_iter()
            .enumerate()
            .map(|(i, depth)| {
                let (mut row, tab) = saved_item(
                    test_frame::SPACE,
                    i as u128 + 1,
                    false,
                    false,
                    i == 0 || i == 2,
                );
                row.depth = depth;
                (row, tab)
            })
            .collect();
        let (host, _) = setup_host(rows);
        let key = host.state.borrow().saved_tabs[0].key();
        let (mut root, paint) = hover_root(&host);
        let header = root
            .ui()
            .rect_of_key_in(&row_key(&EntryId::Saved(key)), "folder")
            .unwrap();
        hover_at(&mut root, &paint, header, 0.1);
        let ui = root.ui();
        assert!(ui.rect_of_key(flyouts::PANEL).is_some());
        assert_eq!(ui.focused_key(), Some(flyouts::FIELD));
        let [_, first_y, _, _] = ui.rect_of_key("folder-result-0").unwrap();
        let [_, last_y, _, last_h] = ui.rect_of_key("folder-result-1").unwrap();
        assert!(ui.rect_of_key("folder-result-2").is_none());
        let [_, rule_y, _, rule_h] = ui.rect_of_key("folder-search-divider").unwrap();
        let [_, panel_y, _, panel_h] = ui.rect_of_key(flyouts::PANEL).unwrap();
        assert_eq!(first_y - (rule_y + rule_h), 4.0);
        assert_eq!(panel_y + panel_h - (last_y + last_h), 6.0);
        assert!(
            root.take_requests()
                .iter()
                .any(|r| matches!(r, RootRequest::FolderSearchFocused(true)))
        );
        // Type as soon as the panel opens, with the pointer still on the folder.
        root.ui().input(Input::Commit {
            text: "!".to_string(),
        });
        root.layout(paint.clone(), 1028.0, 800.0, 0.76);
        // Crossing into the panel must not select the query again.
        let field = root.ui().rect_of_key(flyouts::FIELD).unwrap();
        hover_at(&mut root, &paint, field, 0.8);
        assert_eq!(root.ui().focused_field_selection_utf16(), Some((1, 0)));
        // Let the shell settle from two results down to one empty row.
        root.layout(paint.clone(), 1028.0, 800.0, 2.0);
        let [px, py, pw, ph] = root.ui().rect_of_key(flyouts::PANEL).unwrap();
        let [mx, my, mw, mh] = root.ui().rect_of_key("folder-empty-message").unwrap();
        assert!((mx + mw / 2.0 - (px + pw / 2.0 + 10.5)).abs() < 2.0);
        assert!((my + mh / 2.0 - (py + ph - 28.0)).abs() < 2.0);
        assert!(root.ui().rect_of_key("folder-result-0").is_none());
        root.ui().input(Input::KeyDown {
            key: secant::Key::Enter,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        root.layout(paint.clone(), 1028.0, 800.0, 2.01);
        assert_eq!(root.ui().focused_key(), Some(flyouts::FIELD));
        root.ui().input(Input::KeyDown {
            key: secant::Key::Backspace,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        root.ui().input(Input::Commit {
            text: "EXAMPLE.COM/4".to_string(),
        });
        root.layout(paint.clone(), 1028.0, 800.0, 2.02);
        assert!(root.ui().rect_of_key("folder-result-0").is_some());
        assert!(root.ui().rect_of_key("folder-result-1").is_none());
        root.ui().input(Input::KeyDown {
            key: secant::Key::Enter,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        root.layout(paint, 1028.0, 800.0, 2.1);
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_none());
        assert!(
            root.take_requests()
                .iter()
                .any(|r| matches!(r, RootRequest::FolderSearchFocused(false)))
        );
        assert!(
            test_frame::take_events()
                .iter()
                .any(|e| e.contains("saved_tab_activated") && e.contains("000000000004"))
        );
    }

    #[test]
    fn the_entire_live_footer_stays_out_of_native_window_dragging() {
        use crate::frame::{drag_regions, secant_media_chip::CHIP, secant_overlay::keyed_geometry};
        use crate::state::{DownloadRow, DownloadState, MediaStatus, UpdateNotice, UpdatePhase};

        let (host, _) = setup_host(vec![]);
        {
            let mut state = host.state.borrow_mut();
            state.tabs = vec![test_frame::tab(0)];
            state.sidebar_width = 200.0.into();
        }
        let (mut root, mut paint) = hover_root(&host);
        let flags = drag_regions::DragRegionUi {
            enabled: true,
            sidebar_expanded: true,
            sidebar_width: 200.,
            window: (1028., 800.),
            ..Default::default()
        };
        // Keep the same root through removal. A stale exclusion would leave
        // the former card unable to drag even after the last card closes.
        for mask in (0..8).rev() {
            let (update, media, download) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
            paint.sidebar_extras.update = update.then(|| UpdateNotice {
                phase: UpdatePhase::Installed,
                build: "123".into(),
                version: "1.2".into(),
                automatic_downloads: Some(true),
                sidebar_visible: true,
                can_check: true,
            });
            paint.sidebar_extras.media = media.then(|| {
                MediaChipModel::capture(
                    &MediaStatus {
                        key: test_frame::tab(0).key,
                        title: "Test song".into(),
                        playing: true,
                        player_muted: Some(false),
                        can_previous: true,
                        can_next: true,
                        artwork_png: None,
                        duration_ms: 10000,
                        position_ms: 500,
                        playback_rate: 0.,
                        position_updated_at: None,
                    },
                    &host.state.borrow(),
                    &crate::theme::Theme::default_dark(),
                )
            });
            paint.recent = download
                .then(|| DownloadRow {
                    filename: "test.pdf".into(),
                    kind: "pdf".into(),
                    host: "example.com".into(),
                    time_unix_sec: 0,
                    id: 22,
                    icon_png: None,
                    received_bytes: 25,
                    total_bytes: Some(100),
                    state: DownloadState::InProgress,
                    actions: Default::default(),
                    reason: String::new(),
                })
                .into_iter()
                .collect();
            root.layout(paint.clone(), 1028., 800., f64::from(8 - mask));
            let ui = root.read_ui();
            let geometry = keyed_geometry(ui);
            let zones = drag_regions::compute_drag_zones(&drag_regions::layout_from(
                &flags, &geometry, false,
            ));
            let [_, top, _, _] = geometry.sidebar_footer.unwrap();
            let drag = |x, y| {
                zones
                    .iter()
                    .any(|z| x >= z.x && x < z.x + z.w && y >= z.y && y < z.y + z.h)
            };
            assert!(
                drag(145., 20.) && drag(90., top - 1.),
                "lost drag area for {mask}: {zones:?}"
            );
            assert!(!drag(90., top + 1.));
            if mask == 0 {
                assert!(drag(90., 730.), "a dismissed notice left a hole");
            }
            for (key, mounted) in [
                ("update-card", update),
                (CHIP, media),
                (flyouts::STATUS, download),
                ("downloads", true),
            ] {
                let rect = ui
                    .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, key)
                    .filter(|r| r[2] > 0. && r[3] > 0.);
                assert_eq!(rect.is_some(), mounted, "{key} in {mask}");
                if let Some([x, y, w, h]) = rect {
                    assert!(
                        y >= top
                            && !zones.iter().any(|z| z.x < x + w
                                && x < z.x + z.w
                                && z.y < y + h
                                && y < z.y + z.h),
                        "{key} in {mask} overlaps a native drag zone: {zones:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn download_approval_flies_while_running_and_hover_keeps_history() {
        use crate::state::{DownloadRow, DownloadState, LibrarySection};
        let (host, _) = setup_host(vec![]);
        let (mut root, _) = hover_root(&host);
        let mut file = DownloadRow {
            filename: "Installer.dmg".into(),
            kind: "DMG".into(),
            host: "example.com".into(),
            time_unix_sec: 0,
            id: 22,
            icon_png: None,
            received_bytes: 25,
            total_bytes: Some(100),
            state: DownloadState::Held,
            actions: Default::default(),
            reason: String::new(),
        };
        let old = DownloadRow {
            id: 21,
            filename: "Other.dmg".into(),
            state: DownloadState::Complete,
            ..file.clone()
        };
        let snapshot = || {
            OverlayPaint::capture(
                &host.state.borrow(),
                &crate::theme::Theme::default_dark(),
                &Default::default(),
            )
        };
        {
            let mut state = host.state.borrow_mut();
            state.width = 1028.;
            state.height = 800.;
            state.set_recent_downloads(vec![old.clone()], 0, 0.);
            state.set_active_downloads(vec![file.clone()], 0.);
        }
        assert!(snapshot().arrival.is_none());
        root.layout(snapshot(), 1028., 800., 0.);
        assert!(
            root.ui()
                .find_label("Installer.dmg · Waiting for approval")
                .is_some()
        );
        file.state = DownloadState::InProgress;
        host.state
            .borrow_mut()
            .set_active_downloads(vec![file.clone()], 0.1);
        let mut paint = snapshot();
        paint.top_bar = None;
        root.layout(paint.clone(), 1028., 800., 0.1);
        root.layout(paint.clone(), 1028., 800., 0.18);
        assert!(
            root.ui()
                .find_label("Installer.dmg · Downloading · 25%")
                .is_some()
        );
        let [x, y, _, _] = root.ui().rect_of_key("download-arrival").unwrap();
        assert!(y < 100.);
        assert!(root.ui().rect_of_key("download-notice").is_some());
        root.layout(paint.clone(), 1028., 800., 0.5);
        let [left, top, _, _] = root.ui().rect_of_key("download-arrival").unwrap();
        assert!(left < x && top > y);
        let tray = root
            .ui()
            .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
            .unwrap();
        hover_at(&mut root, &paint, tray, 1.);
        assert!(root.ui().rect_of_key("recent-21").is_some());
        file.state = DownloadState::Paused;
        host.state
            .borrow_mut()
            .set_active_downloads(vec![file.clone()], 1.7);
        root.layout(snapshot(), 1028., 800., 1.7);
        assert!(
            root.ui()
                .scene()
                .texts()
                .any(|t| t.shaped.shown.starts_with("Paused"))
        );
        let file_rect = root.ui().rect_of_key("recent-22").unwrap();
        hover_at(&mut root, &snapshot(), file_rect, 1.72);
        let [x, y, w, h] = root.ui().rect_of_key("recent-22").unwrap();
        let (x, y) = (x + w * 0.5, y + h * 0.5);
        root.ui().input(Input::PointerMove { x, y });
        root.ui().input(Input::PointerDown { x, y });
        root.ui().input(Input::PointerUp { x, y });
        root.layout(snapshot(), 1028., 800., 2.38);
        let requests = root.take_requests();
        assert!(
            requests.contains(&RootRequest::OpenLibrary(LibrarySection::Downloads)),
            "{requests:?}"
        );
        assert!(
            !test_frame::take_events()
                .iter()
                .any(|e| e.contains("downloads_open"))
        );
        file.state = DownloadState::Complete;
        host.state
            .borrow_mut()
            .set_recent_downloads(vec![file.clone(), old.clone()], file.id, 2.4);
        assert_eq!(snapshot().recent, [file, old]);
        host.state.borrow_mut().set_active_downloads(vec![], 2.4);
        root.layout(snapshot(), 1028., 800., 2.6);
        assert!(root.ui().find_label("Installer.dmg · Downloaded").is_some());
        // The pointer that pressed the tray's row leaves, and so does the file.
        root.ui().input(Input::PointerMove { x: 600., y: 300. });
        root.layout(snapshot(), 1028., 800., 5.5);
        assert!(root.ui().rect_of_key("download-status").is_none());
    }

    use crate::state::{DownloadRow, DownloadState};

    /// A held file alone in a window, its sidebar `width` wide.
    fn held_file(width: f32, keep: bool) -> (Rc<Host>, OverlayRoot, DownloadRow) {
        let (host, _) = setup_host(vec![]);
        let (root, _) = hover_root(&host);
        let file = DownloadRow {
            filename: "Installer.dmg".into(),
            kind: "DMG".into(),
            host: "example.com".into(),
            time_unix_sec: 0,
            id: 22,
            icon_png: None,
            received_bytes: 100,
            total_bytes: Some(100),
            state: DownloadState::Held,
            reason: "It may be dangerous".into(),
            actions: crate::state::DownloadActions {
                keep,
                discard: true,
                ..Default::default()
            },
        };
        let mut state = host.state.borrow_mut();
        state.width = 1028.;
        state.height = 800.;
        state.sidebar_width = width.into();
        state.set_active_downloads(vec![file.clone()], 0.);
        drop(state);
        test_frame::take_events();
        (host, root, file)
    }

    fn run(host: &Rc<Host>, root: &mut OverlayRoot, from: f64, to: f64) {
        let paint = OverlayPaint::capture(
            &host.state.borrow(),
            &crate::theme::Theme::default_dark(),
            &Default::default(),
        );
        for frame in 0..=((to - from) * 60.).ceil() as u32 {
            root.layout(
                paint.clone(),
                1028.,
                800.,
                (from + f64::from(frame) / 60.).min(to),
            );
        }
    }

    fn click(root: &mut OverlayRoot, (x, y): (f32, f32)) {
        root.ui().input(Input::PointerMove { x, y });
        root.ui().input(Input::PointerDown { x, y });
        root.ui().input(Input::PointerUp { x, y });
    }

    /// What was asked of the host by `now`. A press is carried out by the
    /// next frame.
    fn commands(host: &Rc<Host>, root: &mut OverlayRoot, now: f64) -> Vec<String> {
        run(host, root, now, now);
        test_frame::take_events()
            .into_iter()
            .filter(|e| e.contains("downloads_command"))
            .collect()
    }

    /// No card, no page: the row itself opens under the pointer and answers,
    /// at any sidebar width. A press in the first moment was meant for what
    /// was there before, and a second question never takes the first's.
    #[test]
    fn a_held_file_is_answered_from_its_row() {
        for width in [200., 300.] {
            let (host, mut root, file) = held_file(width, true);
            run(&host, &mut root, 0., 0.2);
            let [x, y, w, h] = root.ui().rect_of_key(flyouts::STATUS).unwrap();
            assert!(root.ui().find_label("Keep Installer.dmg").is_none());
            root.ui().input(Input::PointerMove {
                x: x + w / 2.,
                y: y + h / 2.,
            });
            run(&host, &mut root, 0.2, 0.4);
            assert!(
                root.ui().find_label("Keep Installer.dmg").is_none(),
                "opened in passing"
            );
            run(&host, &mut root, 0.4, 0.75);
            let keep = root.ui().find_label("Keep Installer.dmg").unwrap();
            click(&mut root, keep);
            assert!(
                commands(&host, &mut root, 0.75).is_empty(),
                "the opening took a press"
            );
            run(&host, &mut root, 0.75, 1.3);
            let [_, top, _, tall] = root.ui().rect_of_key(flyouts::STATUS).unwrap();
            assert!(
                tall > h + 50. && (top + tall - y - h).abs() < 0.5,
                "the foot moved"
            );
            let keep = root.ui().find_label("Keep Installer.dmg").unwrap();
            let delete = root.ui().find_label("Delete Installer.dmg").unwrap();
            assert!(keep.0 < delete.0 && keep.1 == delete.1);
            // Dragging off takes the press back.
            root.ui().input(Input::PointerDown {
                x: keep.0,
                y: keep.1,
            });
            root.ui().input(Input::PointerMove { x: 600., y: 200. });
            root.ui().input(Input::PointerUp { x: 600., y: 200. });
            assert!(commands(&host, &mut root, 1.3).is_empty());
            root.ui().input(Input::PointerMove {
                x: keep.0,
                y: keep.1,
            });
            run(&host, &mut root, 1.3, 2.3);
            click(&mut root, keep);
            let [sent] = commands(&host, &mut root, 2.3).try_into().unwrap();
            assert!(sent.contains(r#""id":22,"command":"keep""#), "{sent}");
            // The same file asks something else: the second click of a
            // double click must not answer it.
            let other = DownloadRow {
                reason: "It was sent insecurely".into(),
                ..file
            };
            host.state
                .borrow_mut()
                .set_active_downloads(vec![other], 2.4);
            run(&host, &mut root, 2.4, 2.5);
            click(&mut root, keep);
            assert!(
                commands(&host, &mut root, 2.5).is_empty(),
                "one click answered two questions"
            );
            // Leaving closes it, and it is as tall as before.
            root.ui().input(Input::PointerMove { x: 600., y: 200. });
            run(&host, &mut root, 2.5, 3.2);
            assert!(root.ui().find_label("Keep Installer.dmg").is_none());
            assert_eq!(root.ui().rect_of_key(flyouts::STATUS).unwrap()[3], h);
        }
    }

    /// Return opens the row, Tab reaches the answers, Escape closes it.
    #[test]
    fn a_held_file_is_answered_from_the_keyboard() {
        let (host, mut root, _) = held_file(240., true);
        run(&host, &mut root, 0., 0.2);
        let key = |root: &mut OverlayRoot, key| {
            root.ui().input(Input::KeyDown {
                key,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
        };
        for _ in 0..40 {
            if root.ui().focused_key() == Some("download-heading") {
                break;
            }
            key(&mut root, Key::Tab);
        }
        key(&mut root, Key::Enter);
        run(&host, &mut root, 0.2, 1.);
        assert!(root.ui().find_label("Delete Installer.dmg").is_some());
        key(&mut root, Key::Escape);
        run(&host, &mut root, 1., 1.6);
        assert!(root.ui().find_label("Delete Installer.dmg").is_none());
        assert_eq!(root.ui().focused_key(), Some("download-heading"));
        key(&mut root, Key::Enter);
        run(&host, &mut root, 1.6, 2.4);
        key(&mut root, Key::Tab);
        assert_eq!(root.ui().focused_key(), Some("held-Keep"));
        key(&mut root, Key::Tab);
        key(&mut root, Key::Enter);
        let [sent] = commands(&host, &mut root, 2.4).try_into().unwrap();
        assert!(sent.contains(r#""command":"discard""#), "{sent}");
    }

    /// The share of a rect that looks different in two pictures. They have
    /// no backdrop, so a pixel counts by what it adds to one: the color of a
    /// nearly clear pixel is mostly rounding.
    fn changed(a: &secant::gpu::Image, b: &secant::gpu::Image, [x, y, w, h]: [f32; 4]) -> f32 {
        let (mut changed, mut all) = (0, 0);
        for py in (y * 2.) as u32..((y + h) * 2.) as u32 {
            for px in (x * 2.) as u32..((x + w) * 2.) as u32 {
                let [a, b] = [a, b].map(|image| {
                    let [r, g, b, alpha] = image.pixel(px, py).map(u32::from);
                    [r * alpha / 255, g * alpha / 255, b * alpha / 255, alpha]
                });
                all += 1;
                changed += a.iter().zip(&b).any(|(a, b)| a.abs_diff(*b) >= 4) as u32;
            }
        }
        changed as f32 / all as f32
    }

    /// A finished file's row goes after three seconds, but not while the
    /// pointer or the keyboard is on it, and a press then still works.
    #[test]
    fn a_finished_file_stays_while_it_is_in_use() {
        for keyboard in [false, true] {
            let (host, mut root, file) = held_file(240., true);
            let done = DownloadRow {
                state: DownloadState::Complete,
                actions: Default::default(),
                ..file
            };
            host.state.borrow_mut().set_active_downloads(vec![], 0.);
            host.state
                .borrow_mut()
                .set_recent_downloads(vec![done], 22, 0.);
            run(&host, &mut root, 0., 1.);
            let [x, y, w, h] = root.ui().rect_of_key(flyouts::STATUS).unwrap();
            let at = (x + w / 2., y + h / 2.);
            if keyboard {
                root.ui().focus_key("download-heading");
            } else {
                root.ui().input(Input::PointerMove { x: at.0, y: at.1 });
            }
            run(&host, &mut root, 1., 6.);
            assert!(
                root.ui().rect_of_key(flyouts::STATUS).is_some(),
                "it went while in use (keyboard: {keyboard})"
            );
            if keyboard {
                root.ui().blur();
            } else {
                root.ui().input(Input::PointerMove { x: 600., y: 300. });
            }
            run(&host, &mut root, 6., 7.);
            assert!(
                root.ui().rect_of_key(flyouts::STATUS).is_none(),
                "it stayed (keyboard: {keyboard})"
            );
        }
    }

    /// A file's row lights up under the pointer and nowhere else: a pointer
    /// on another part of the sidebar leaves it at rest.
    #[test]
    fn a_file_lights_up_only_under_the_pointer() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        let (host, mut root, file) = held_file(240., true);
        let now = std::cell::Cell::new(0.);
        let mut shot = |root: &mut OverlayRoot, (x, y): (f32, f32), settle: f64| {
            root.ui().input(Input::PointerMove { x, y });
            run(&host, root, now.get(), now.get() + settle);
            now.set(now.get() + settle);
            gpu.render(root.ui().scene(), 1028., 800., 2.).unwrap()
        };
        for (state, actions) in [
            (DownloadState::InProgress, Default::default()),
            (DownloadState::Paused, Default::default()),
            (DownloadState::Held, Default::default()),
            (DownloadState::Held, file.actions),
            (DownloadState::Complete, Default::default()),
        ] {
            let row = DownloadRow {
                state,
                actions,
                received_bytes: 50,
                ..file.clone()
            };
            let (active, recent) = if state == DownloadState::Complete {
                (vec![], vec![row])
            } else {
                (vec![row], vec![])
            };
            host.state
                .borrow_mut()
                .set_active_downloads(active, now.get());
            host.state
                .borrow_mut()
                .set_recent_downloads(recent, file.id, now.get());
            let rest = shot(&mut root, (600., 300.), 0.6);
            let card = root.ui().rect_of_key(flyouts::STATUS).unwrap();
            let [x, y, w, h] = card;
            let beside = shot(&mut root, (x + w / 2., y - 60.), 0.2);
            assert!(
                changed(&rest, &beside, card) < 0.01,
                "{state:?} lit from elsewhere in the sidebar"
            );
            let over = shot(&mut root, (x + w / 2., y + h / 2.), 0.15);
            assert!(
                changed(&beside, &over, card) > 0.9,
                "{state:?} did not light up"
            );
        }

        // The same in the tray, for a held file below another.
        let old = DownloadRow {
            id: 21,
            filename: "Old.pdf".into(),
            state: DownloadState::Complete,
            actions: Default::default(),
            ..file.clone()
        };
        host.state
            .borrow_mut()
            .set_active_downloads(vec![file], now.get());
        host.state
            .borrow_mut()
            .set_recent_downloads(vec![old], 0, now.get());
        shot(&mut root, (600., 300.), 0.6);
        let middle = |[x, y, w, h]: [f32; 4]| (x + w / 2., y + h / 2.);
        let button = middle(
            root.ui()
                .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
                .unwrap(),
        );
        shot(&mut root, button, 1.2);
        let (held, old) = (
            root.ui().rect_of_key("recent-22").unwrap(),
            root.ui().rect_of_key("recent-21").unwrap(),
        );
        let other = shot(&mut root, middle(old), 0.2);
        let over = shot(&mut root, middle(held), 0.15);
        let [x, y, _, h] = held;
        // Beside the file's mark, where nothing but the highlight is drawn.
        assert!(
            changed(&other, &over, [x + 2., y + h / 2. - 2., 6., 4.]) > 0.9,
            "the tray's held file was lit already"
        );
    }

    /// The ring is drawn outside the row it is on, so nothing around the row
    /// may cut it off: the sidebar's row, and the first and last in the tray.
    #[test]
    fn a_focused_file_shows_its_whole_ring() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        let (host, mut root, file) = held_file(240., true);
        let old = DownloadRow {
            id: 21,
            filename: "Old.pdf".into(),
            state: DownloadState::Complete,
            actions: Default::default(),
            ..file
        };
        host.state
            .borrow_mut()
            .set_recent_downloads(vec![old], 0, 0.);
        run(&host, &mut root, 0., 0.2);
        let mut now = 0.2;
        for (row, tray) in [
            ("download-heading", false),
            ("recent-21", true),
            ("recent-22", true),
        ] {
            if tray {
                let [x, y, w, h] = root
                    .ui()
                    .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
                    .unwrap();
                root.ui().input(Input::PointerMove {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
            }
            run(&host, &mut root, now, now + 0.6);
            let before = gpu.render(root.ui().scene(), 1028., 800., 2.).unwrap();
            for _ in 0..40 {
                root.ui().input(Input::KeyDown {
                    key: Key::Tab,
                    modifiers: Modifiers::NONE,
                    repeat: false,
                });
                if root.ui().focused_key() == Some(row) {
                    break;
                }
            }
            assert_eq!(root.ui().focused_key(), Some(row));
            now += 1.2;
            run(&host, &mut root, now - 0.6, now);
            let after = gpu.render(root.ui().scene(), 1028., 800., 2.).unwrap();
            let [x, y, w, h] = root.ui().rect_of_key(row).unwrap();
            let (cx, cy) = (x + w / 2., y + h / 2.);
            for (side, at) in [
                ("left", (x - 2., cy)),
                ("right", (x + w + 2., cy)),
                ("top", (cx, y - 2.)),
                ("bottom", (cx, y + h + 2.)),
            ] {
                let pixel = |image: &secant::gpu::Image| {
                    image.pixel((at.0 * 2.) as u32, (at.1 * 2.) as u32)
                };
                assert_ne!(
                    pixel(&before),
                    pixel(&after),
                    "{row} has no ring on its {side}"
                );
            }
        }
    }

    /// A file Chromium won't keep offers only Delete; one it can't ask about
    /// here opens the Library. A held file shows ahead of a running one.
    #[test]
    fn a_held_file_offers_what_the_host_takes() {
        let (host, mut root, file) = held_file(240., false);
        let running = DownloadRow {
            id: 23,
            filename: "Movie.mp4".into(),
            state: DownloadState::InProgress,
            received_bytes: 5,
            reason: String::new(),
            actions: Default::default(),
            ..file.clone()
        };
        host.state
            .borrow_mut()
            .set_active_downloads(vec![running, file.clone()], 0.);
        run(&host, &mut root, 0., 0.2);
        let [x, y, w, h] = root.ui().rect_of_key(flyouts::STATUS).unwrap();
        root.ui().input(Input::PointerMove {
            x: x + w / 2.,
            y: y + h / 2.,
        });
        run(&host, &mut root, 0.2, 1.3);
        assert!(root.ui().find_label("Delete Installer.dmg").is_some());
        assert!(root.ui().find_label("Keep Installer.dmg").is_none());
        host.state.borrow_mut().set_active_downloads(
            vec![DownloadRow {
                actions: Default::default(),
                ..file
            }],
            1.3,
        );
        run(&host, &mut root, 1.3, 2.);
        assert!(root.ui().find_label("Delete Installer.dmg").is_none());
        root.take_requests();
        click(&mut root, (x + w / 2., y + h / 2.));
        run(&host, &mut root, 2., 2.);
        assert!(root.take_requests().contains(&RootRequest::OpenLibrary(
            crate::state::LibrarySection::Downloads
        )));
    }

    /// The recent downloads cover the row, so a held file opens there too: a
    /// row like any other until the pointer rests on it.
    #[test]
    fn the_recent_downloads_answer_a_held_file() {
        for width in [200., 300.] {
            let (host, mut root, _) = held_file(width, true);
            run(&host, &mut root, 0., 0.2);
            let [x, y, w, h] = root
                .ui()
                .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
                .unwrap();
            root.ui().input(Input::PointerMove {
                x: x + w / 2.,
                y: y + h / 2.,
            });
            let under = root.ui().rect_of_key(flyouts::STATUS).unwrap();
            run(&host, &mut root, 0.2, 1.2);
            assert!(root.ui().find_label("Delete Installer.dmg").is_none());
            let [x, y, w, h] = root.ui().rect_of_key("recent-22").unwrap();
            assert_eq!(
                [x, y, w, h],
                under,
                "a file's highlight is not where the sidebar's row is"
            );
            root.ui().input(Input::PointerMove {
                x: x + w / 2.,
                y: y + h / 2.,
            });
            run(&host, &mut root, 1.2, 2.2);
            let [_, top, _, _] = root.ui().rect_of_key("recent-22").unwrap();
            let [_, _, _, more] = root.ui().rect_of_key("recent-question-22").unwrap();
            assert!(
                (y - top - more).abs() < 0.5,
                "it opens upwards, its foot in place"
            );
            let delete = root.ui().find_label("Delete Installer.dmg").unwrap();
            click(&mut root, delete);
            let [sent] = commands(&host, &mut root, 2.2).try_into().unwrap();
            assert!(sent.contains(r#""command":"discard""#), "{sent}");
        }
    }

    #[test]
    fn download_notice_expires_without_pointer_input_and_never_replays_history() {
        use crate::state::{DownloadRow, DownloadState};
        let (host, _) = setup_host(vec![]);
        let (mut root, _) = hover_root(&host);
        let snapshot = || {
            OverlayPaint::capture(
                &host.state.borrow(),
                &crate::theme::Theme::default_dark(),
                &Default::default(),
            )
        };
        let mut file = DownloadRow {
            filename: "Installer.dmg".into(),
            kind: "DMG".into(),
            host: "example.com".into(),
            time_unix_sec: 0,
            id: 22,
            icon_png: None,
            received_bytes: 100,
            total_bytes: Some(100),
            state: DownloadState::Held,
            actions: Default::default(),
            reason: String::new(),
        };
        {
            let mut state = host.state.borrow_mut();
            state.width = 1028.;
            state.height = 800.;
            state.set_active_downloads(vec![file.clone()], 0.);
        }
        root.layout(snapshot(), 1028., 800., 0.);
        // All bytes were received before approval. Chromium can finish
        // immediately without an intervening InProgress push.
        file.state = DownloadState::Complete;
        {
            let mut state = host.state.borrow_mut();
            state.set_recent_downloads(vec![file.clone()], file.id, 1.);
            state.set_active_downloads(vec![], 1.);
        }
        for t in [1., 1.02, 1.8, 2.59] {
            root.layout(snapshot(), 1028., 800., t);
            assert!(root.ui().rect_of_key("download-notice").is_some());
        }
        assert!(root.ui().wake_in().is_some_and(|delay| delay <= 0.011));
        // Give Secant frames to sample and retire the exit spring.
        for frame in 0..84 {
            let t = 2.61 + frame as f64 / 60.;
            root.layout(snapshot(), 1028., 800., t);
            assert!(root.ui().rect_of_key("download-status").is_some());
            if t > 3.1 {
                assert!(
                    root.ui().rect_of_key("download-notice").is_none(),
                    "notice still present at {t}"
                );
            }
        }
        root.layout(snapshot(), 1028., 800., 4.01);
        assert!(root.ui().rect_of_key("download-status").is_none());
        host.state
            .borrow_mut()
            .set_recent_downloads(vec![file], 0, 5.);
        root.layout(snapshot(), 1028., 800., 5.);
        assert!(root.ui().rect_of_key("download-arrival").is_none());
        assert!(root.ui().rect_of_key("download-status").is_none());
    }

    #[test]
    fn recent_files_share_one_fade_and_keep_the_scrolled_clip_through_exit() {
        use crate::state::{DownloadRow, DownloadState};
        use secant::scene::Prim;

        let (host, _) = setup_host(vec![]);
        let (mut root, mut paint) = hover_root(&host);
        let (mut other, other_paint) = hover_root(&host);
        paint.recent = (1..=128)
            .map(|id| DownloadRow {
                filename: format!("Proof-{id}"),
                id,
                kind: "pdf".into(),
                host: "example.com".into(),
                time_unix_sec: 0,
                icon_png: None,
                received_bytes: 4096,
                total_bytes: Some(4096),
                state: DownloadState::Complete,
                actions: Default::default(),
                reason: String::new(),
            })
            .collect();
        let tick = |root: &mut OverlayRoot, frame: u32| {
            root.layout(paint.clone(), 1028., 800., frame as f64 / 120.);
        };
        tick(&mut root, 1);
        let [x, y, w, h] = root
            .ui()
            .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
            .unwrap();
        let enter = || Input::PointerMove {
            x: x + w / 2.,
            y: y + h / 2.,
        };
        root.ui().input(enter());
        // A frame is one composite of the visible list. Count the enclosing
        // layers of the actual labels, independent of icon and toolbar art.
        let check_fade = |ui: &Ui| {
            let mut layers = Vec::new();
            let mut group = None;
            let mut labels = 0;
            for (i, prim) in ui.scene().prims.iter().enumerate() {
                match prim {
                    Prim::Layer(layer) => layers.push((i, layer.opacity)),
                    Prim::EndLayer => {
                        layers.pop();
                    }
                    Prim::Text(t) if t.shaped.shown.starts_with("Proof-") => {
                        let &(id, opacity) = layers.last().expect("file list is fading");
                        assert!(opacity > 0.0 && opacity < 1.0);
                        assert_eq!(*group.get_or_insert(id), id, "one fade for every row");
                        assert!(t.clip.is_some());
                        labels += 1;
                    }
                    _ => {}
                }
            }
            assert!((2..=15).contains(&labels), "{labels} visible labels");
        };
        for frame in 2..=20 {
            tick(&mut root, frame);
        }
        check_fade(root.ui());
        assert!(root.ui().rect_of_key("recent-1").is_none());
        for frame in 21..=80 {
            tick(&mut root, frame);
        }
        let max = root.ui().scroll_state("recent-files").unwrap().max;
        jump(root.ui(), max);
        let bottom = root.ui().rect_of_key("recent-1").unwrap();
        assert!((bottom[1] + bottom[3] + FOOTER_GAP + 2. - y).abs() < 1.);
        root.ui().input(Input::PointerLeave);
        for frame in 82..=93 {
            tick(&mut root, frame);
        }
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_none());
        check_fade(root.ui());
        assert!(
            root.ui()
                .scene()
                .texts()
                .any(|t| t.shaped.shown == "Proof-1")
        );
        root.ui().input(enter());
        for frame in 94..=111 {
            tick(&mut root, frame);
        }
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_some());
        check_fade(root.ui());
        other.layout(other_paint, 1028., 800., 1.);
        assert!(other.ui().rect_of_key(flyouts::PANEL).is_none());
    }

    #[test]
    fn hover_tray_shows_completed_files_and_animation_expires() {
        let (host, _) = setup_host(vec![]);
        {
            let mut state = host.state.borrow_mut();
            state.width = 1028.0;
            state.tabs = (0..24).map(test_frame::tab).collect();
            state.empty_state = false;
            state.url_text = "https://example.com/report.pdf".into();
        }
        let (mut root, mut paint) = hover_root(&host);
        paint.top_bar = Some(super::super::secant_top_bar::TopBarModel::capture(
            &host.state.borrow(),
            &Default::default(),
        ));
        paint.recent.push(crate::state::DownloadRow {
            filename: "report.pdf".into(),
            kind: "pdf".into(),
            host: "example.com".into(),
            time_unix_sec: 0,
            id: 14,
            icon_png: None,
            received_bytes: 4096,
            total_bytes: Some(4096),
            state: crate::state::DownloadState::Complete,
            actions: Default::default(),
            reason: String::new(),
        });
        for id in [13, 12, 11] {
            paint.recent.push(crate::state::DownloadRow {
                id,
                filename: format!("{id}.pdf"),
                ..paint.recent[0].clone()
            });
        }
        paint.arrival = Some(crate::state::DownloadArrival {
            id: 14,
            started: 0.1,
            after_hold: false,
            completed: Some(0.1),
        });
        root.layout(paint.clone(), 1028.0, 800.0, 0.1);
        root.layout(paint.clone(), 1028.0, 800.0, 0.16);
        let [link_x, link_y, w, h] = root
            .ui()
            .rect_of_key_in(probe_keys::URL_PILL, "copy")
            .unwrap();
        let [x, y, a, b] = root.ui().rect_of_key("download-arrival").unwrap();
        assert!((x + a / 2.0 - link_x - w / 2.0).abs() < 1.5);
        assert!((y + b / 2.0 - link_y - h / 2.0).abs() < 1.5);
        root.layout(paint.clone(), 1028.0, 800.0, 0.4);
        let [mid_x, mid_y, _, _] = root.ui().rect_of_key("download-arrival").unwrap();
        assert!(mid_x < x && mid_y > y);
        root.layout(paint.clone(), 1028.0, 800.0, 0.9);
        assert!(root.ui().rect_of_key("download-arrival").is_none());
        let tray = root
            .ui()
            .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads")
            .unwrap();
        hover_at(&mut root, &paint, tray, 1.0);
        assert!(root.ui().find_label("View Library").is_none());
        for i in 1..=36 {
            root.layout(paint.clone(), 1028.0, 800.0, 1.65 + i as f64 / 120.0);
        }
        let mask = root
            .ui()
            .scene()
            .prims
            .iter()
            .find_map(|p| match p {
                secant::scene::Prim::Layer(layer) => layer.mask,
                _ => None,
            })
            .expect("the tab column fades into the space theme");
        assert!(mask.strength > 0.95);
        let oldest = root.ui().rect_of_key("recent-11").unwrap();
        let file = root.ui().rect_of_key("recent-14").unwrap();
        assert_eq!(file[1] - oldest[1], 3.0 * 54.0);
        // Its highlight is inset as a tab's is, and clear of the rail.
        assert_eq!(file[1] + file[3] + FOOTER_GAP + 2., tray[1]);
        assert_eq!(file[0], SIDEBAR_INSET);
        hover_at(&mut root, &paint, file, 2.0);
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_some());
        let [x, y, w, h] = file;
        test_frame::take_events();
        // NSMenu can consume the matching up. The native bridge pauses
        // forwarding during tracking, well past the normal 75 ms exit delay.
        root.ui().input(Input::PointerButton {
            x: x + w / 2.0,
            y: y + h / 2.0,
            button: secant::Button::Secondary,
            down: true,
            clicks: 1,
            modifiers: Modifiers::NONE,
        });
        root.layout(paint.clone(), 1028.0, 800.0, 2.655);
        let events = test_frame::take_events();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.contains("downloads_context_requested") && e.contains("14"))
                .count(),
            1
        );
        assert!(!events.iter().any(|e| e.contains("downloads_open")));
        root.layout(paint.clone(), 1028.0, 800.0, 3.0);
        assert!(root.ui().rect_of_key("recent-14").is_some());
        root.ui().input(Input::PointerUp { x: -1., y: -1. });
        root.ui().input(Input::PointerLeave);
        root.layout(paint.clone(), 1028.0, 800.0, 3.01);
        root.layout(paint.clone(), 1028.0, 800.0, 3.15);
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_none());
        assert!(
            !test_frame::take_events()
                .iter()
                .any(|e| e.contains("downloads_open"))
        );
        hover_at(&mut root, &paint, tray, 3.2);
        hover_at(&mut root, &paint, file, 3.9);
        for down in [true, false] {
            root.ui().input(Input::PointerButton {
                x: x + w / 2.0,
                y: y + h / 2.0,
                button: secant::Button::Primary,
                down,
                clicks: 1,
                modifiers: Modifiers::NONE,
            });
        }
        root.layout(paint.clone(), 1028.0, 800.0, 4.56);
        assert!(
            test_frame::take_events()
                .iter()
                .any(|e| e.contains("downloads_open") && e.contains("14"))
        );
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_none());
        // With the pointer released, the exiting rows no longer intercept
        // input. Give them a head start before bringing the tabs back.
        for i in 1..=4 {
            root.layout(paint.clone(), 1028.0, 800.0, 4.56 + i as f64 / 120.0);
        }
        assert!(root.ui().scene().prims.iter().any(|p| matches!(p,
            secant::scene::Prim::Layer(layer) if layer.mask.is_some_and(|m| m.strength > 0.90)
        )));
        hover_at(&mut root, &paint, tray, 4.8);
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_some());
        hover_at(&mut root, &paint, [750.0, 400.0, 1.0, 1.0], 5.5);
        assert!(root.ui().rect_of_key(flyouts::PANEL).is_none());
        for i in 1..=70 {
            root.layout(paint.clone(), 1028.0, 800.0, 6.15 + i as f64 / 120.0);
        }
        assert!(!root.ui().scene().prims.iter().any(|p| matches!(p,
            secant::scene::Prim::Layer(layer) if layer.mask.is_some()
        )));
    }

    fn large_sidebar(nested: bool, today: usize) -> (Ui, Vec<String>, Vec<String>) {
        let space = super::super::test_frame::SPACE;
        let rows = (1..=250)
            .map(|id| {
                let (mut saved, tab) = saved_item(space, id, false, false, nested && id <= 2);
                if nested {
                    saved.depth = (id - 1).min(2) as u8;
                    saved.folder_open = saved.is_folder;
                }
                (saved, tab)
            })
            .collect();
        let (host, _) = setup_host(rows);
        host.state.borrow_mut().tabs = (0..today).map(super::super::test_frame::tab).collect();
        let model = SidebarModel::capture(&host.state.borrow());
        assert_eq!(model.saved.len(), 250);
        assert_eq!(model.today.len(), today);
        let saved = model
            .saved
            .iter()
            .map(|row| row_key(&row.entry.id))
            .collect();
        let tabs = model.today.iter().map(|row| row_key(&row.id)).collect();
        let extras = SidebarExtras {
            favorites_hint_dismissed: true,
            ..Default::default()
        };
        let spec = ThemeSpec {
            seed: Seed::new(0.26, 0.7, 265.0),
            appearance: Appearance::Dark,
        };
        let mut ui = Ui::new(spec, move |cx| {
            stack()
                .fill_width()
                .fill_height()
                .child(element(cx, &model, &host, None, None, None, &extras))
        });
        ui.frame(1028.0, 800.0, 1.0 / 120.0);
        (ui, saved, tabs)
    }

    fn jump(ui: &mut Ui, distance: f32) {
        ui.input(Input::Scroll {
            x: 100.0,
            y: 360.0,
            dx: 0.0,
            dy: -distance,
            precise: true,
            phase: ScrollPhase::Wheel,
        });
        ui.frame(1028.0, 800.0, 1.0 / 120.0);
    }

    /// An Incognito window has no "+" and no space menu: its space is one
    /// nothing can change.
    #[test]
    fn an_incognito_window_offers_no_other_space() {
        for sealed in [false, true] {
            let (_frame, state) = test_frame::mount(|_| {});
            if sealed {
                state
                    .borrow_mut()
                    .install_incognito_seal(uuid::Uuid::from_u128(0xACE));
            }
            let name = if sealed { "Incognito" } else { "Work" };
            let host = Host::new(state.clone(), HostBridge::for_window(state.clone()));
            let model = SidebarModel::capture(&state.borrow());
            assert_eq!(model.spaces.len(), 1);
            let extras = SidebarExtras {
                sealed,
                ..Default::default()
            };
            let spec = ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            };
            let mut ui = Ui::new(spec, {
                let host = host.clone();
                move |cx| {
                    stack()
                        .fill_width()
                        .fill_height()
                        .child(element(cx, &model, &host, None, None, None, &extras))
                }
            });
            ui.settle(1028.0, 800.0, 1.0 / 60.0, 60);
            assert_eq!(ui.find_label("New Space").is_some(), !sealed);
            assert!(
                ui.find_label("Library").is_some() || ui.find_label("Downloads").is_some(),
                "the rail's other end stays"
            );
            let [x, y, w, h] = ui.rect_of_key("space-rail").unwrap();
            // The one space's icon stands in the middle of the rail.
            for down in [true, false] {
                ui.input(Input::PointerButton {
                    x: x + w / 2.0,
                    y: y + h / 2.0,
                    button: secant::Button::Secondary,
                    down,
                    clicks: 1,
                    modifiers: Modifiers::NONE,
                });
                ui.frame(1028.0, 800.0, 1.0 / 60.0);
            }
            let asked = test_frame::take_events()
                .iter()
                .any(|event| event.contains("space_menu_requested"));
            assert_eq!(asked, !sealed, "{name}");
        }
    }

    #[test]
    fn scroll_rules_do_not_overlap_the_tab_clip() {
        let (mut ui, _, _) = large_sidebar(false, 0);
        jump(&mut ui, ROW_PITCH * 2.5);
        let [_, top, _, height] = ui.rect_of_key(&format!("{SIDEBAR_BODY}-0")).unwrap();
        let [_, before, _, thickness] = ui.rect_of_key("scroll-before").unwrap();
        let [_, after, _, _] = ui.rect_of_key("scroll-after").unwrap();
        assert_eq!(before + thickness, top);
        assert_eq!(after, top + height);
    }

    #[test]
    fn virtual_saved_preserves_geometry_and_hits_through_nested_folders() {
        for nested in [false, true] {
            let (mut ui, keys, _) = large_sidebar(nested, 0);
            let key = format!("{SIDEBAR_BODY}-0");
            let max = ui.scroll_state(&key).unwrap().max;
            let anchor = ui.rect_of_key(&keys[6]).unwrap();
            assert!(ui.rect_of_key(&keys[200]).is_none());
            let builds = ui.stats().builds;
            jump(&mut ui, ROW_PITCH);
            assert_eq!(ui.stats().builds, builds);
            jump(&mut ui, 193.0 * ROW_PITCH);
            let rect = ui.rect_of_key(&keys[200]).unwrap();
            assert_eq!(anchor, rect);
            assert_eq!(ui.scroll_state(&key).unwrap().max, max);
            assert!(ui.rect_of_key(&keys[6]).is_none());
            assert!(
                keys.iter()
                    .filter(|key| ui.rect_of_key(key).is_some())
                    .count()
                    < 55
            );
            let (x, y) = (rect[0] + 90.0, rect[1] + 15.0);
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.frame(1028.0, 800.0, 1.0 / 120.0);
            let events = super::super::test_frame::take_events();
            assert!(
                events
                    .iter()
                    .any(|event| event.contains("saved_tab_activated")
                        && event.contains(&keys[200][6..])),
                "{events:?}"
            );
            jump(&mut ui, max);
            assert!(ui.rect_of_key(keys.last().unwrap()).is_some());
            jump(&mut ui, -max);
            assert_eq!(ui.rect_of_key(&keys[6]), Some(anchor));
        }
    }

    #[test]
    fn dropping_in_the_scroll_tail_appends_the_tab() {
        let (mut ui, _, tabs) = large_sidebar(false, 10);
        let max = ui.scroll_state(&format!("{SIDEBAR_BODY}-0")).unwrap().max;
        jump(&mut ui, max);
        let [x, y, _, _] = ui.rect_of_key(&tabs[0]).unwrap();
        let [_, footer, _, _] = ui.rect_of_key(probe_keys::SIDEBAR_FOOTER).unwrap();
        let (x, start, end) = (x + 80.0, y + 16.0, footer - 80.0);
        ui.input(Input::PointerDown { x, y: start });
        for i in 1..=10 {
            ui.input(Input::PointerMove {
                x,
                y: start + (end - start) * i as f32 / 10.0,
            });
            ui.frame(1028.0, 800.0, 1.0 / 120.0);
        }
        ui.input(Input::PointerUp { x, y: end });
        ui.frame(1028.0, 800.0, 1.0 / 120.0);
        let events = test_frame::take_events();
        let reorder = events
            .iter()
            .find(|event| event.contains("tab_reordered"))
            .unwrap_or_else(|| panic!("{events:?}"));
        let reorder: serde_json::Value = serde_json::from_str(reorder).unwrap();
        assert_eq!(
            reorder["target"]["tab_id"],
            test_frame::tab(0).key.uuid().to_string()
        );
        assert_eq!(reorder.get("before_tab_id"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn virtual_today_shares_the_scroll_extent_and_keeps_keyboard_stops() {
        let (mut ui, saved, tabs) = large_sidebar(true, 200);
        let key = format!("{SIDEBAR_BODY}-0");
        let max = ui.scroll_state(&key).unwrap().max;
        assert!(ui.rect_of_key(&tabs[0]).is_none());
        let footer = ui.rect_of_key(probe_keys::SIDEBAR_FOOTER).unwrap();
        jump(&mut ui, max);
        assert!(ui.rect_of_key(&saved[125]).is_none());
        assert!(ui.rect_of_key(&tabs[0]).is_none());
        let last = tabs.last().unwrap();
        let rect = ui.rect_of_key(last).unwrap();
        assert_eq!(ui.rect_of_key(probe_keys::SIDEBAR_FOOTER), Some(footer));
        let gap = footer[1] - (rect[1] + rect[3]);
        assert_eq!(gap, 5.0 * ROW_PITCH);
        assert!(ui.focus_key(last));
        ui.frame(1028.0, 800.0, 1.0 / 120.0);
        assert!(ui.rect_of_key(&tabs[0]).is_some());
        assert_eq!(ui.focused_key(), Some(last.as_str()));
        assert_eq!(ui.rect_of_key(last), Some(rect));
        assert_eq!(ui.scroll_state(&key).unwrap().max, max);
    }

    /// Isolate CPU costs from display pacing and the per-import row cap.
    /// Run with cargo test --release --lib sidebar_scroll_cost -- --ignored --nocapture.
    #[test]
    #[ignore = "release timing probe"]
    fn sidebar_scroll_cost() {
        let space = uuid::Uuid::from_u128(0x5ace);
        for count in [50_u128, 182, 1002] {
            let rows = (1..=count)
                .map(|id| saved_item(space, id, false, false, false))
                .collect();
            let (host, _) = setup_host(rows);
            let model = SidebarModel::capture(&host.state.borrow());
            assert_eq!(model.saved.len(), count as usize);
            let extras = SidebarExtras {
                favorites_hint_dismissed: true,
                ..Default::default()
            };
            let spec = ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            };
            let mut ui = Ui::new(spec, move |cx| {
                stack()
                    .fill_width()
                    .fill_height()
                    .child(element(cx, &model, &host, None, None, None, &extras))
            });
            let dt = 1.0 / 120.0;
            ui.frame(1028.0, 1289.0, dt);
            let first = ui.frame_times().total;
            let key = format!("{SIDEBAR_BODY}-0");
            let mut samples = Vec::new();
            for i in 0..264 {
                let start = std::time::Instant::now();
                let dy = if i % 120 < 60 { -6.0 } else { 6.0 };
                ui.input(Input::Scroll {
                    x: 110.0,
                    y: 420.0,
                    dx: 0.0,
                    dy,
                    precise: true,
                    phase: ScrollPhase::Changed,
                });
                ui.frame(1028.0, 1289.0, dt);
                if i >= 24 {
                    samples.push(start.elapsed().as_micros());
                }
            }
            assert_eq!(ui.scroll_state(&key).unwrap().offset, 144.0);
            samples.sort_unstable();
            eprintln!(
                "{count} rows, first {first:?}, scroll p50 {} us, p95 {} us",
                samples[120], samples[228]
            );
        }
    }

    #[test]
    fn closing_a_parent_in_another_window_retires_pending_row_actions() {
        let space = uuid::Uuid::from_u128(0x5ace);
        let mut parent = saved_item(space, 1, false, false, true);
        parent.0.folder_open = true;
        let mut child = saved_item(space, 2, false, false, true);
        child.0.depth = 1;
        let mut link = saved_item(space, 3, false, false, false);
        link.0.depth = 1;
        let favorite = saved_item(space, 4, true, false, false);
        let (folder, source, tile) = (
            child.0.target(),
            EntryId::Saved(link.0.key()),
            EntryId::Saved(favorite.0.key()),
        );
        let (host, _) = setup_host(vec![parent, child, link, favorite]);
        {
            let mut state = host.state.borrow_mut();
            state.saved_section_collapsed = true;
            assert!(state.begin_saved_rename(folder.clone(), true));
            assert!(!state.saved_section_collapsed);
            assert!(state.rename().is_some());
            state.saved_tabs[0].folder_open = false;
            state.prune_saved_rename();
            assert!(state.rename().is_none());
            assert!(!state.begin_saved_rename(folder.clone(), true));
        }
        host.toggle_saved_folder(&folder.key());
        host.saved_dropped_into_folder(&tile, &folder.key());
        host.saved_dropped(&source, &SavedSlot::Top);
        host.favorite_dropped(&source, 0);
        host.today_dropped(&source, &[], &[], 0);
        assert_eq!(test_frame::take_events(), Vec::<String>::new());
    }

    #[test]
    fn favorite_and_saved_drag_down_into_today_and_saved() {
        let space = uuid::Uuid::from_u128(0x5ace);
        let fav_loaded = saved_item(space, 1, true, true, false);
        let fav_unloaded = saved_item(space, 2, true, false, false);
        let saved_loaded = saved_item(space, 3, false, true, false);
        let saved_unloaded = saved_item(space, 4, false, false, false);
        let folder = saved_item(space, 5, false, false, true);
        let (k1, k2, k3, k4, k5) = (
            fav_loaded.0.key(),
            fav_unloaded.0.key(),
            saved_loaded.0.key(),
            saved_unloaded.0.key(),
            folder.0.key(),
        );
        let (host, _) = setup_host(vec![
            fav_loaded,
            fav_unloaded,
            saved_loaded,
            saved_unloaded,
            folder,
        ]);

        // Loaded Favorite -> Today: removes saved/favorite row (C++ demotes live tab to Today).
        host.today_dropped(&EntryId::Saved(k1.clone()), &[], &[], 0);
        let events = super::super::test_frame::take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_removed""#)),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_activated""#)),
            "{events:?}"
        );

        // Unloaded Favorite -> Today: materializes first, then removes row so it lands in Today.
        host.today_dropped(&EntryId::Saved(k2.clone()), &[], &[], 0);
        let events = super::super::test_frame::take_events();
        let act_pos = events
            .iter()
            .position(|e| e.contains(r#""type":"saved_tab_activated""#));
        let rem_pos = events
            .iter()
            .position(|e| e.contains(r#""type":"saved_tab_removed""#));
        assert!(
            act_pos.is_some() && rem_pos.is_some() && act_pos < rem_pos,
            "{events:?}"
        );

        // Loaded Saved -> Today: removes saved row (live tab stays in Today).
        host.today_dropped(&EntryId::Saved(k3.clone()), &[], &[], 0);
        let events = super::super::test_frame::take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_removed""#)),
            "{events:?}"
        );

        // Unloaded Saved -> Today: activates then removes.
        host.today_dropped(&EntryId::Saved(k4.clone()), &[], &[], 0);
        let events = super::super::test_frame::take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_activated""#)),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_removed""#)),
            "{events:?}"
        );

        // Favorite -> Saved: emits saved_tab_moved_to_folder (C++ MoveFavoriteToFolder).
        host.saved_dropped(&EntryId::Saved(k1.clone()), &SavedSlot::Top);
        let events = super::super::test_frame::take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_moved_to_folder""#)),
            "{events:?}"
        );

        // Favorite -> Folder middle: moves into that folder.
        host.saved_dropped_into_folder(&EntryId::Saved(k1), &k5);
        let events = super::super::test_frame::take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"saved_tab_moved_to_folder""#)
                    && e.contains(&k5.uuid().to_string())),
            "{events:?}"
        );
    }
}
