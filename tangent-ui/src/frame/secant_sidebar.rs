//! The sidebar: secant-kit's chrome parts over the [`SidebarModel`]. The look
//! is the kit's; what a press does is held by the behavioural gate
//! (`behaviour_gate.rs`): the host events and their order, the took/not-taken
//! answers, the names.
//!
//! Presses reach the host through the window's [`HostBridge`] (deferred:
//! sent after the root's borrow is released). What only the GPUI root can
//! do while it still runs unseen (its command executor, its space switch)
//! is asked for as a [`RootRequest`] and run by the root's owner after the
//! input (the FFI's input entry points, or the gate's driver).
//!
//! Ported so far: Today and the favourites. The other sections are present
//! with their names and are wired section by section.

use std::cell::RefCell;
use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{Audio, PressOn, RowEnd, action_row, favorite, favorites, folder_row, row_list, sidebar, space_rail, tab_row, SpaceIcon};
use secant_kit::chrome::{Glyph, toolbar_button};

use super::HostBridge;
use super::drag_regions::probe_keys;
use super::sidebar_model::{Entry, EntryId, SidebarModel};
use crate::commands::Command;
use super::drag::today_reorder_anchor;
use crate::host_event::{HapticPattern, HostEvent, InsertBefore};
use crate::state::{SavedKey, SavedTarget, WindowState};

/// What the chrome's presses (the sidebar's, the top bar's) act through:
/// one per window.
pub(crate) struct Host {
    state: Rc<RefCell<WindowState>>,
    bridge: HostBridge,
    /// What the frame's root is asked to do, run after the input.
    requests: RefCell<Vec<RootRequest>>,
}

/// What the chrome asks of the frame's root, which owns the window's machinery.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RootRequest {
    Command(Command),
    /// Switch to this space, as a pick on the rail does.
    SwitchSpace(uuid::Uuid),
    /// The address was pressed: the command bar opens on it.
    OpenPalette,
    /// The site-settings button: the root's site menu opens or closes.
    ToggleSiteMenu,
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
    RunExtensionAction { id: String, right: f32 },
    /// A prompt card's answer: held by the root until the card is armed.
    AnswerSurface { id: crate::surfaces::SurfaceId, action: crate::surfaces::SurfaceAction, choices: Vec<u64> },
    /// A quiet prompt card was pressed: it opens into the full card.
    ExpandSurface(crate::surfaces::SurfaceId),
    /// A chooser's option was pressed.
    ToggleSurfaceOption { id: crate::surfaces::SurfaceId, key: u64, multiple: bool },
    /// An auth card's Sign in, or Enter in one of its fields.
    SignIn { id: crate::surfaces::SurfaceId, credentials: crate::surfaces::Credentials },
    /// A find card's query, step or dismissal (`query` exactly for
    /// [`crate::surfaces::SurfaceAction::Find`]).
    Find { id: crate::surfaces::SurfaceId, action: crate::surfaces::SurfaceAction, query: Option<String> },
    /// A feedback card's button, with the two answers when it has fields.
    AnswerFeedback {
        alert: crate::extension_refusals::AlertId,
        answer: super::surfaces::FeedbackAnswer,
        answers: Option<(String, String)>,
    },
    /// Whether a card's field holds keyboard focus now.
    CardFieldFocused(bool),
    /// A press on the site menu.
    SiteMenu(super::menus::SitePress),
    /// Whether Landing's field holds keyboard focus now.
    LandingFocused(bool),
    /// Enter in Landing's field, with what it holds.
    LandingSubmit(String),
    /// A press or edit on the new space's draft.
    Draft(super::space_ftux::DraftPress),
}

impl Host {
    pub(crate) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Rc<Self> {
        Rc::new(Self { state, bridge, requests: RefCell::new(Vec::new()) })
    }

    pub(super) fn emit(&self, event: HostEvent) {
        self.bridge.emit(event);
    }

    /// The saved row `key` names, as the host addresses it.
    fn saved_target(&self, key: &SavedKey) -> Option<SavedTarget> {
        let state = self.state.borrow();
        let space = state.active_space_id?;
        state.saved_tabs.iter().find(|row| row.space_id() == space && &row.key() == key).map(|row| row.target())
    }

    /// The live tab bound to saved row `key`, when it is loaded.
    fn bound_tab(&self, key: &SavedKey) -> Option<crate::state::TabKey> {
        let state = self.state.borrow();
        let space = state.active_space_id?;
        state.saved_tabs.iter().find(|row| row.space_id() == space && &row.key() == key)?.tab_key.clone()
    }

    /// A Today row dropped at insertion `slot` of the Today list: the
    /// reorder GPUI's drop asks for ([`today_reorder_anchor`]), nothing when
    /// it lands where it was.
    fn today_dropped(&self, dragged: &EntryId, today: &[crate::state::TabKey], slot: usize) {
        let EntryId::Live(key) = dragged else { return };
        let Some(cur) = today.iter().position(|row| row == key) else { return };
        if let Some(before_tab_id) = today_reorder_anchor(today, cur, slot) {
            self.emit(HostEvent::TabReordered { target: key.clone(), before_tab_id });
            self.emit(HostEvent::Haptic { pattern: HapticPattern::LevelChange });
        }
    }

    /// A Today row dropped on the Saved rows at visible slot `slot`: saved
    /// in front of the root-level row there, or appended (a slot inside a
    /// folder degrades to append, as GPUI's AddRow does).
    fn saved_dropped(&self, dragged: &EntryId, slot: usize) {
        let EntryId::Live(key) = dragged else { return };
        let anchor = {
            let state = self.state.borrow();
            let Some(space) = state.active_space_id else { return };
            let target = state.saved_slot_target(space, slot);
            target.parent_folder.is_none().then_some(target.before).flatten()
        };
        self.emit(HostEvent::TabSaveRequested { target: key.clone(), before_saved_id: InsertBefore::saved(anchor.as_ref()) });
        self.emit(HostEvent::Haptic { pattern: HapticPattern::LevelChange });
    }

    pub(super) fn request(&self, request: RootRequest) {
        self.requests.borrow_mut().push(request);
    }

    /// What was asked of the frame's root since the last call, in order.
    pub(crate) fn take_requests(&self) -> Vec<RootRequest> {
        std::mem::take(&mut self.requests.borrow_mut())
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

fn row_key(id: &EntryId) -> String {
    match id {
        EntryId::Live(key) => format!("tab-{}", key.uuid()),
        EntryId::Saved(key) => format!("saved-{}", key.uuid()),
    }
}

/// A Today row: selects as the button goes down (and arms a drag), as
/// GPUI's does; the press is not the chrome's alone.
fn today_row(cx: &mut Cx, entry: &Entry, host: &Rc<Host>) -> El {
    let EntryId::Live(target) = entry.id.clone() else {
        return el();
    };
    let (select, menu, close, mute) = (host.clone(), host.clone(), host.clone(), host.clone());
    let (menu_target, close_target, mute_target) = (target.clone(), target.clone(), target.clone());
    tab_row(cx, entry.title.clone())
        .key(row_key(&entry.id))
        .selected(entry.active)
        .loading(entry.loading)
        .audio(audio(entry))
        .press_on(PressOn::Down)
        .claims(false)
        // A Tab stop, as every Today row is (Saved and favourites are not).
        .focusable(true)
        .drag(entry.id.clone())
        .on_press(move |_, _| select.emit(HostEvent::TabSelected { target: target.clone() }))
        .on_context_menu(move |_, _| menu.emit(HostEvent::TabContextRequested { target: menu_target.clone() }))
        .on_close(move |_| close.emit(HostEvent::TabClosed { target: close_target.clone() }))
        .on_audio(move |_| mute.emit(HostEvent::TabMuteToggled { target: mute_target.clone() }))
        .into()
}

/// A favourite tile. A plain press activates it as the button comes up
/// (a saved favourite) or selects its tab; Command on a loaded saved
/// favourite demotes its instance to an ordinary tab.
fn favorite_tile(cx: &mut Cx, entry: &Entry, host: &Rc<Host>) -> secant_kit::chrome::FavoriteTile {
    let (press, menu, down) = (host.clone(), host.clone(), host.clone());
    let (id, down_id) = (entry.id.clone(), entry.id.clone());
    let menu_id = entry.id.clone();
    favorite(cx, entry.title.clone())
        .key(row_key(&entry.id))
        .selected(entry.active)
        .loading(entry.loading)
        .audio(audio(entry))
        .claims(false)
        .drag(entry.id.clone())
        // A Command press on a loaded saved favourite demotes it and never
        // arms its drag (GPUI's); any other press may drag.
        .on_down(move |act, modifiers| {
            if let EntryId::Saved(key) = &down_id
                && modifiers.cmd
                && down.bound_tab(key).is_some()
            {
                act.no_drag();
            }
        })
        .on_press(move |_, modifiers| match &id {
            EntryId::Live(target) => press.emit(HostEvent::TabSelected { target: target.clone() }),
            EntryId::Saved(key) => {
                if modifiers.cmd
                    && let Some(target) = press.bound_tab(key)
                {
                    press.emit(HostEvent::FavoriteDemoted { target });
                } else if let Some(target) = press.saved_target(key) {
                    press.emit(HostEvent::SavedTabActivated { target });
                }
            }
        })
        .on_context_menu(move |_, _| {
            if let EntryId::Live(target) = &menu_id {
                menu.emit(HostEvent::TabContextRequested { target: target.clone() });
            }
        })
}

/// A Saved row: the press arms a drag as the button goes down
/// and activates the row as it comes up (a drag out does not open it);
/// the right button asks for its menu; the end control unloads a loaded
/// row and removes an unloaded one. Not the chrome's alone.
fn saved_row(cx: &mut Cx, entry: &Entry, depth: u8, host: &Rc<Host>) -> El {
    let EntryId::Saved(key) = entry.id.clone() else {
        return el();
    };
    let end = if entry.loaded { RowEnd::Unload } else { RowEnd::Remove };
    let loaded = entry.loaded;
    let (activate, menu, control) = (host.clone(), host.clone(), host.clone());
    let (menu_key, control_key) = (key.clone(), key.clone());
    tab_row(cx, entry.title.clone())
        .key(row_key(&entry.id))
        .selected(entry.active)
        .indent(depth)
        .claims(false)
        // No focus of its own: the press focuses the sidebar.
        .focus_on_press(false)
        .drag(entry.id.clone())
        .on_press(move |_, _| {
            if let Some(target) = activate.saved_target(&key) {
                activate.emit(HostEvent::SavedTabActivated { target });
            }
        })
        .on_context_menu(move |_, _| {
            if let Some(target) = menu.saved_target(&menu_key) {
                menu.emit(HostEvent::SavedTabContextRequested { target });
            }
        })
        .end(end, move |_| {
            if let Some(target) = control.saved_target(&control_key) {
                control.emit(if loaded { HostEvent::SavedTabUnloaded { target } } else { HostEvent::SavedTabRemoved { target } });
            }
        })
        .into()
}

/// The sidebar for `model`, its presses acting through `host`. While a new
/// space's draft is presented its sheet takes the space's place (the rail
/// stays).
pub(crate) fn element(cx: &mut Cx, model: &SidebarModel, host: &Rc<Host>, draft: Option<&super::secant_space_draft::DraftModel>) -> El {
    let width = model.presence.width;
    let side = sidebar(cx).width(width);
    let inner = side.inner_width();
    let tiles: Vec<_> = model.favorites.iter().map(|entry| favorite_tile(cx, entry, host)).collect();
    let grid = favorites(cx).width(inner).tiles(tiles);

    // Saved: rows, and folders holding the rows under them, in one list
    // that takes Today rows. Its slots are the visible rows' (GPUI's
    // insertion slots): a root item's is where it starts, a folder's own
    // rows follow it.
    let mut saved = row_list(cx, "Saved");
    let mut rows = model.saved.iter().enumerate().peekable();
    let mut starts: Vec<usize> = Vec::new();
    while let Some((at, row)) = rows.next() {
        starts.push(at);
        match row.folder {
            Some((collapsed, _)) => {
                let (drop, toggle, menu) = (host.clone(), host.clone(), host.clone());
                let (toggle_id, menu_id) = (row.entry.id.clone(), row.entry.id.clone());
                // Opening and closing is this window's (GPUI flips its
                // state as the button goes down; the host is not told).
                let mut folder = folder_row(cx, row.entry.title.clone(), !collapsed)
                    .key(row_key(&row.entry.id))
                    .press_on(PressOn::Down)
                    .claims(false)
                    .on_toggle(move |_| {
                        if let EntryId::Saved(key) = &toggle_id {
                            let mut state = toggle.state.borrow_mut();
                            if !state.collapsed_saved_folders.remove(key) {
                                state.collapsed_saved_folders.insert(key.clone());
                            }
                        }
                    })
                    .on_context_menu(move |_, _| {
                        if let EntryId::Saved(key) = &menu_id
                            && let Some(target) = menu.saved_target(key)
                        {
                            menu.emit(HostEvent::SavedFolderContextRequested { target });
                        }
                    })
                    .on_drop::<EntryId>(move |_, dragged, slot| drop.saved_dropped(&dragged, at + 1 + slot));
                while let Some((_, child)) = rows.next_if(|(_, child)| child.depth > row.depth) {
                    folder = folder.child(saved_row(cx, &child.entry, 0, host));
                }
                saved = saved.child(folder);
            }
            None => saved = saved.child(saved_row(cx, &row.entry, row.depth, host)),
        }
    }
    starts.push(model.saved.len());
    let saved = {
        let drop = host.clone();
        saved.on_drop::<EntryId>(move |_, dragged, slot| drop.saved_dropped(&dragged, starts.get(slot).copied().unwrap_or(0)))
    };

    let new_tab = {
        let host = host.clone();
        action_row(cx, Glyph::Plus, "New Tab").claims(false).on_press(move |_, _| host.request(RootRequest::Command(Command::NewTab)))
    };
    let today: Vec<El> = model.today.iter().map(|entry| today_row(cx, entry, host)).collect();
    let keys: Vec<crate::state::TabKey> =
        model.today.iter().filter_map(|entry| if let EntryId::Live(key) = &entry.id { Some(key.clone()) } else { None }).collect();
    let today = {
        let drop = host.clone();
        row_list(cx, "Tabs").children(today).on_drop::<EntryId>(move |_, dragged, slot| drop.today_dropped(&dragged, &keys, slot))
    };
    let today = El::from(today).role(Role::TabList).label("Tabs").key(probe_keys::TODAY);

    let active = model.spaces.iter().position(|space| space.active).unwrap_or(0);
    let ids: Rc<Vec<uuid::Uuid>> = Rc::new(model.spaces.iter().map(|space| space.id).collect());
    let spaces = {
        let (pick, menu, add) = (host.clone(), host.clone(), host.clone());
        let menu_ids = ids.clone();
        let seed = cx.theme().seed();
        let mut rail = space_rail(cx, "space-rail", width).claims(false).active(active);
        for space in &model.spaces {
            let icon = if space.icon.is_empty() { SpaceIcon::Glyph(Glyph::Globe) } else { SpaceIcon::Emoji(space.icon.clone()) };
            rail = rail.space(space.name.clone(), icon, seed);
        }
        rail
            .on_pick(move |_, index| {
                if let Some(space) = ids.get(index) {
                    pick.request(RootRequest::SwitchSpace(*space));
                }
            })
            .on_context_menu(move |_, index, _| {
                if let Some(space) = menu_ids.get(index) {
                    menu.emit(HostEvent::SpaceMenuRequested { space_id: space.to_string() });
                }
            })
            .on_add(move |_| add.request(RootRequest::Command(Command::NewSpace)))
            .build(cx)
    };

    // The window's toggle, in the traffic-light row: outside the sidebar's
    // navigation, and no Tab stop: ⌘S is its key.
    let toggle = {
        let host = host.clone();
        El::from(toolbar_button(cx, Glyph::Sidebar, "Hide sidebar").focus_stop(false).on_press(move |act| {
            // Its press focuses the sidebar.
            act.focus_key(secant_kit::chrome::SIDEBAR_NAV);
            host.request(RootRequest::Command(Command::ToggleSidebar));
        }))
            .key(probe_keys::TOGGLE_BUTTON)
    };

    if let Some(draft) = draft {
        let sheet = super::secant_space_draft::element(cx, draft, host);
        return El::from(
            sidebar(cx)
                .width(width)
                .control(toggle)
                .child(el().key(probe_keys::SIDEBAR_CONTENT).fill_width().height(0.0).decorative())
                .sheet(sheet)
                .footer(spaces.key(probe_keys::SIDEBAR_FOOTER)),
        )
        .key(probe_keys::SIDEBAR);
    }
    El::from(
        sidebar(cx)
            .width(width)
            .control(toggle)
            .child(el().key(probe_keys::SIDEBAR_CONTENT).fill_width().height(0.0).decorative())
            .child(grid)
            .child(saved)
            .child(new_tab)
            .child(today)
            .footer(spaces.key(probe_keys::SIDEBAR_FOOTER)),
    )
    .key(probe_keys::SIDEBAR)
}
