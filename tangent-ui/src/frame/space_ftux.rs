//! Create-space FTUX command construction.
//!
//! A draft is deliberately not part of [`WindowState`] or [`BROWSER`]. The
//! root [`BrowserFrame`] owns this controller and shares a reference only
//! with the two child views that render/edit it. No id exists until the host
//! accepts a submitted seed.

use super::*;
use crate::SpaceSelectionRequestOutcome;

const PRESET_ICONS: &[&str] = &[
    "phosphor:house",
    "phosphor:briefcase",
    "phosphor:laptop",
    "phosphor:books",
    "phosphor:tree-palm",
    "phosphor:heart",
    "phosphor:airplane",
    "phosphor:game-controller",
];

/// A new space's glass: the default frame's (`TANGENT_DEFAULT_TRANSLUCENCY`).
const DRAFT_DEFAULT_TRANSLUCENCY: f32 = 0.46;

/// FTUX fields and primary actions share the menu-row's compact anatomy.
#[cfg(test)]
const FTUX_ROW_HEIGHT: f32 = crate::components::MENU_ROW_HEIGHT;

/// The draft's words: what each part shows
/// and what assistive technology calls it.
pub(crate) const DRAFT_TITLE: &str = "Create a Space";
pub(crate) const DRAFT_SUBTITLE: &str = "Separate your tabs for life, work, projects, and more.";
pub(crate) const DRAFT_ICON_LABEL: &str = "Choose Icon";
pub(crate) const DRAFT_PROFILE_LABEL: &str = "Profile";
pub(crate) const DRAFT_PROFILE_INFO_LABEL: &str = "About Profiles";
pub(crate) const DRAFT_PROFILE_INFO: &str = "Profiles keep browsing data separate.";
pub(crate) const DRAFT_PROFILE_MENU_LABEL: &str = "Profiles";
pub(crate) const DRAFT_NEW_PROFILE_LABEL: &str = "New Profile…";
/// The profile sheet's words.
pub(crate) const PROFILE_SHEET_TITLE: &str = "Create a Profile";
pub(crate) const PROFILE_SHEET_NOTE: &str = "Profiles keep browsing data separate.";
pub(crate) const PROFILE_NAME_LABEL: &str = "Profile name…";
pub(crate) const PROFILE_CANCEL_LABEL: &str = "Cancel";
pub(crate) const PROFILE_CREATE_LABEL: &str = "Create Profile";
pub(crate) const PROFILE_CREATING_LABEL: &str = "Creating…";
pub(crate) const DRAFT_THEME_LABEL: &str = "Choose a Theme";
pub(crate) const DRAFT_CREATE_LABEL: &str = "Create Space";
pub(crate) const DRAFT_CREATING_LABEL: &str = "Creating…";
pub(crate) const DRAFT_CANCEL_LABEL: &str = "Cancel";
pub(crate) const DRAFT_NAME_PLACEHOLDER: &str = "Space name…";

/// The create-space command's initial theme. This is deliberately local to
/// the draft: presets remain color/appearance/grain recipes and applying one
/// must preserve the target's independently chosen Glass value.
fn default_draft_theme() -> crate::theme::SpaceTheme {
    crate::theme::SpaceTheme {
        translucency: DRAFT_DEFAULT_TRANSLUCENCY,
        ..crate::theme::SpaceTheme::default()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SpaceDraft {
    pub name: String,
    pub icon: String,
    /// The profile's key only: its name is the host's profile catalog's to
    /// present, so a rename while the draft is open shows.
    pub profile_key: String,
    pub theme: crate::theme::SpaceTheme,
}

/// Spaces and profiles arrive separately. While a binding has no catalog
/// entry, keep its identity for commands and use a neutral label for display.
pub(crate) fn profile_display_name(profiles: &[crate::state::ProfileOption], key: &str) -> String {
    profiles
        .iter()
        .find(|profile| profile.key == key)
        .filter(|profile| !profile.name.trim().is_empty())
        .map_or_else(|| "Profile".into(), |profile| profile.name.clone())
}

#[derive(Clone, Debug)]
pub(crate) enum SpaceDraftState {
    Editing {
        draft: SpaceDraft,
        error: Option<String>,
    },
    Submitting {
        generation: u64,
        draft: SpaceDraft,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct SpaceDraftPresentation {
    pub draft: SpaceDraft,
    pub submitting: bool,
    pub can_submit: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpaceDraftExit {
    pub cancelled_generation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpaceDraftSelectionResolution {
    Ignored,
    CompleteExit,
    Restored { generation: u64 },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SpaceDraftController {
    state: Option<SpaceDraftState>,
    exiting: Option<SpaceDraftPresentation>,
    exiting_for_space: Option<uuid::Uuid>,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProfileCreationTarget {
    Draft { draft_generation: u64 },
    Rebind { space_id: String },
}

#[derive(Clone, Debug)]
pub(crate) enum ProfileCreationState {
    Editing {
        generation: u64,
        target: ProfileCreationTarget,
        error: Option<String>,
    },
    Creating {
        generation: u64,
        target: ProfileCreationTarget,
    },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ProfileSheetState {
    state: Option<ProfileCreationState>,
    next_generation: u64,
    /// The name field's text, as the Secant sheet last reported it.
    name: String,
}

impl ProfileSheetState {
    pub(crate) fn is_open(&self) -> bool {
        self.state.is_some()
    }

    pub(crate) fn is_creating(&self) -> bool {
        matches!(self.state, Some(ProfileCreationState::Creating { .. }))
    }

    pub(crate) fn targets_draft(&self) -> bool {
        matches!(
            self.state,
            Some(ProfileCreationState::Editing {
                target: ProfileCreationTarget::Draft { .. },
                ..
            }) | Some(ProfileCreationState::Creating {
                target: ProfileCreationTarget::Draft { .. },
                ..
            })
        )
    }

    /// The open sheet's generation: a failed create keeps it, so the name
    /// stays; each opening has its own.
    pub(crate) fn generation(&self) -> Option<u64> {
        match self.state.as_ref()? {
            ProfileCreationState::Editing { generation, .. }
            | ProfileCreationState::Creating { generation, .. } => Some(*generation),
        }
    }

    pub(crate) fn error(&self) -> Option<&str> {
        match self.state.as_ref()? {
            ProfileCreationState::Editing { error, .. } => error.as_deref(),
            ProfileCreationState::Creating { .. } => None,
        }
    }

    pub(crate) fn open(&mut self, target: ProfileCreationTarget) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.name.clear();
        self.state = Some(ProfileCreationState::Editing {
            generation,
            target,
            error: None,
        });
        generation
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn set_name(&mut self, name: String) {
        self.name = name;
    }

    pub(crate) fn submit(&mut self, name: &str) -> Option<(u64, ProfileCreationTarget, String)> {
        let name = name.trim();
        if name.is_empty()
            || !matches!(
                self.state.as_ref(),
                Some(ProfileCreationState::Editing { .. })
            )
        {
            return None;
        }
        let ProfileCreationState::Editing {
            generation, target, ..
        } = self.state.take()?
        else {
            unreachable!("the state was checked as Editing above");
        };
        let event_target = target.clone();
        let name = name.to_string();
        self.state = Some(ProfileCreationState::Creating { generation, target });
        Some((generation, event_target, name))
    }

    pub(crate) fn close(&mut self) -> bool {
        if self.state.take().is_none() {
            return false;
        }
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        true
    }

    pub(crate) fn finish(
        &mut self,
        generation: u64,
        error: Option<String>,
    ) -> Option<ProfileCreationTarget> {
        let Some(ProfileCreationState::Creating {
            generation: current,
            target,
            ..
        }) = self.state.as_ref()
        else {
            return None;
        };
        if *current != generation {
            return None;
        }
        let target = target.clone();
        if let Some(error) = error {
            self.state = Some(ProfileCreationState::Editing {
                generation,
                target: target.clone(),
                error: Some(error),
            });
        } else {
            self.state = None;
        }
        Some(target)
    }
}

impl SpaceDraftController {
    pub(crate) fn is_open(&self) -> bool {
        self.state.is_some()
    }

    pub(crate) fn is_presented(&self) -> bool {
        self.state.is_some() || self.exiting.is_some()
    }

    pub(crate) fn is_submitting(&self) -> bool {
        matches!(self.state, Some(SpaceDraftState::Submitting { .. }))
    }

    pub(crate) fn generation(&self) -> Option<u64> {
        self.state.as_ref().map(|_| self.generation)
    }

    pub(crate) fn draft(&self) -> Option<&SpaceDraft> {
        match self.state.as_ref()? {
            SpaceDraftState::Editing { draft, .. } | SpaceDraftState::Submitting { draft, .. } => {
                Some(draft)
            }
        }
    }

    pub(crate) fn presentation(&self) -> Option<SpaceDraftPresentation> {
        if let Some(state) = self.state.as_ref() {
            let (draft, submitting, error) = match state {
                SpaceDraftState::Editing { draft, error } => (draft, false, error.clone()),
                SpaceDraftState::Submitting { draft, .. } => (draft, true, None),
            };
            return Some(SpaceDraftPresentation {
                draft: draft.clone(),
                submitting,
                can_submit: !submitting && !draft.name.trim().is_empty(),
                error,
            });
        }
        self.exiting.clone()
    }

    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&str> {
        match self.state.as_ref()? {
            SpaceDraftState::Editing { error, .. } => error.as_deref(),
            SpaceDraftState::Submitting { .. } => None,
        }
    }

    pub(crate) fn open(&mut self, profile: crate::state::ProfileOption, icon: String) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.exiting = None;
        self.exiting_for_space = None;
        self.state = Some(SpaceDraftState::Editing {
            draft: SpaceDraft {
                name: String::new(),
                icon,
                profile_key: profile.key,
                theme: default_draft_theme(),
            },
            error: None,
        });
    }

    pub(crate) fn edit(&mut self, edit: impl FnOnce(&mut SpaceDraft)) -> bool {
        let Some(SpaceDraftState::Editing { draft, error }) = self.state.as_mut() else {
            return false;
        };
        edit(draft);
        *error = None;
        true
    }

    pub(crate) fn can_submit(&self) -> bool {
        matches!(
            self.state.as_ref(),
            Some(SpaceDraftState::Editing { draft, .. }) if !draft.name.trim().is_empty()
        )
    }

    pub(crate) fn submit(&mut self) -> Option<(u64, SpaceDraft)> {
        if !self.can_submit() {
            return None;
        }
        let state = self.state.take()?;
        let SpaceDraftState::Editing { mut draft, .. } = state else {
            unreachable!("can_submit accepts Editing only");
        };
        draft.name = draft.name.trim().to_string();
        let generation = self.generation;
        self.state = Some(SpaceDraftState::Submitting {
            generation,
            draft: draft.clone(),
        });
        Some((generation, draft))
    }

    /// Idempotent discard reducer. A submitting generation is returned so the
    /// root can cancel the matching host coordinator request.
    #[cfg(test)]
    pub(crate) fn discard(&mut self) -> Option<u64> {
        let exit = self.begin_exit();
        self.finish_presentation_exit();
        exit.cancelled_generation
    }

    /// Close the command immediately while retaining one immutable visual
    /// snapshot for the shared discrete slide. The snapshot is inert: edits,
    /// submits, and overlay opens all continue to key off `state`.
    pub(crate) fn begin_exit(&mut self) -> SpaceDraftExit {
        let cancelled_generation = match self.state.as_ref() {
            Some(SpaceDraftState::Submitting { generation, .. }) => Some(*generation),
            _ => None,
        };
        if self.state.is_some() {
            self.exiting = self.presentation();
            self.exiting_for_space = None;
            self.state = None;
            self.generation = self.generation.wrapping_add(1).max(1);
        }
        SpaceDraftExit {
            cancelled_generation,
        }
    }

    pub(crate) fn finish_presentation_exit(&mut self) -> bool {
        self.exiting_for_space = None;
        self.exiting.take().is_some()
    }

    /// Correlate the retained inert snapshot with the SpaceSelected command
    /// emitted after it was closed. Repeated navigation retargets the one
    /// snapshot, so a late receipt for the older command cannot revive it.
    pub(crate) fn wait_for_space_switch(&mut self, target: uuid::Uuid) {
        if self.exiting.is_some() {
            self.exiting_for_space = Some(target);
        }
    }

    pub(crate) fn clear_space_switch_wait(&mut self) {
        self.exiting_for_space = None;
    }

    fn is_waiting_for_space_switch(&self) -> bool {
        self.exiting_for_space.is_some()
    }

    /// Consume one terminal host receipt. Rejections restore the exact retained
    /// fields as a new Editing generation; committed requests keep the snapshot
    /// only until the Draft→Space slide drains it. The outcome match is
    /// deliberately exhaustive: adding a host outcome cannot compile until its
    /// no-stranding policy is chosen here.
    fn resolve_space_switch(
        &mut self,
        target: uuid::Uuid,
        outcome: SpaceSelectionRequestOutcome,
    ) -> SpaceDraftSelectionResolution {
        let rejected = match outcome {
            SpaceSelectionRequestOutcome::Committed => false,
            SpaceSelectionRequestOutcome::Superseded
            | SpaceSelectionRequestOutcome::RejectedInvalidViewport
            | SpaceSelectionRequestOutcome::RejectedSpaceMissing
            | SpaceSelectionRequestOutcome::RejectedAlreadyPending
            | SpaceSelectionRequestOutcome::RejectedInvalidRequest
            | SpaceSelectionRequestOutcome::RejectedProfileLoadFailed
            | SpaceSelectionRequestOutcome::RejectedHostPreparationFailed
            | SpaceSelectionRequestOutcome::RejectedHostIdentityMismatch
            | SpaceSelectionRequestOutcome::RejectedPresentationFailed => true,
        };
        if self.exiting_for_space != Some(target) {
            return SpaceDraftSelectionResolution::Ignored;
        }
        self.exiting_for_space = None;
        if !rejected {
            return SpaceDraftSelectionResolution::CompleteExit;
        }
        let Some(presentation) = self.exiting.take() else {
            return SpaceDraftSelectionResolution::Ignored;
        };
        self.state = Some(SpaceDraftState::Editing {
            draft: presentation.draft,
            error: presentation.error,
        });
        SpaceDraftSelectionResolution::Restored {
            generation: self.generation,
        }
    }

    pub(crate) fn finish(&mut self, generation: u64, error: Option<String>) -> bool {
        let Some(SpaceDraftState::Submitting {
            generation: current,
            draft,
        }) = self.state.as_ref()
        else {
            return false;
        };
        if *current != generation {
            return false;
        }
        if let Some(error) = error {
            let draft = draft.clone();
            self.state = Some(SpaceDraftState::Editing {
                draft,
                error: Some(error),
            });
        } else {
            self.exiting = self.presentation();
            self.exiting_for_space = None;
            self.state = None;
        }
        true
    }
}

fn canonical_preset_identity(value: &str) -> Option<&'static str> {
    let crate::space_icon::SpaceIconValue::Phosphor(name) = crate::space_icon::parse(value) else {
        return None;
    };
    PRESET_ICONS.iter().copied().find(|preset| {
        matches!(
            crate::space_icon::parse(preset),
            crate::space_icon::SpaceIconValue::Phosphor(preset_name)
                if preset_name == name
        )
    })
}

pub(crate) fn next_unused_preset_icon(spaces: &[crate::state::Space]) -> String {
    let used: std::collections::HashSet<&'static str> = spaces
        .iter()
        .filter_map(|space| canonical_preset_identity(&space.icon))
        .collect();
    PRESET_ICONS
        .iter()
        .find(|icon| !used.contains(**icon))
        .unwrap_or(&PRESET_ICONS[spaces.len() % PRESET_ICONS.len()])
        .to_string()
}

pub(crate) fn validated_default_profile() -> Option<crate::state::ProfileOption> {
    BROWSER.with(|browser| {
        let browser = browser.borrow();
        browser
            .profiles
            .iter()
            .find(|profile| profile.key == browser.default_profile_key)
            .or_else(|| browser.profiles.first())
            .cloned()
    })
}

/// Native window-drag zones are incompatible with either FTUX modal surface.
/// This predicate is intentionally state-machine-only: cached paint probes
/// never participate in the decision.
pub(crate) fn ftux_allows_drag_zones(draft_open: bool, profile_creation_open: bool) -> bool {
    !draft_open && !profile_creation_open
}

fn should_start_draft_exit_slide(
    active_space_changed: bool,
    draft_presented: bool,
    draft_command_open: bool,
    already_exiting: bool,
    waiting_for_receipt: bool,
) -> bool {
    draft_presented
        && (active_space_changed
            || (!waiting_for_receipt && !draft_command_open && !already_exiting))
}

fn submit_parent_draft(
    draft: &mut SpaceDraftController,
    profile_creation: &ProfileSheetState,
) -> Option<(u64, SpaceDraft)> {
    if profile_creation.targets_draft() {
        return None;
    }
    draft.submit()
}

fn submitted_space_event(generation: u64, draft: SpaceDraft) -> crate::host_event::HostEvent {
    crate::host_event::HostEvent::SpaceCreateSubmitted {
        generation,
        name: draft.name,
        icon: draft.icon,
        profile_key: draft.profile_key,
        colors: draft
            .theme
            .seed_colors
            .iter()
            .map(|color| crate::theme::hsla_to_rgb_hex(*color))
            .collect(),
        grain: draft.theme.grain,
        appearance: draft.theme.appearance,
        translucency: draft.theme.translucency,
    }
}

impl SidebarState {
    /// Open or close the draft's profile menu on the house panel motion.
    pub(super) fn set_draft_profile_menu(&mut self, open: bool) {
        self.draft_profile_menu.set(open);
    }
}

impl BrowserFrame {
    pub(crate) fn open_profile_creation(&mut self, target: ProfileCreationTarget) {
        if self.profile_creation.borrow().is_open() {
            return;
        }
        self.close_transient_ui();
        self.profile_creation.borrow_mut().open(target);
        self.emit(crate::host_event::HostEvent::ProfileCreationSheetOpened);
    }

    pub(crate) fn close_profile_creation(&mut self) -> bool {
        if !self.profile_creation.borrow_mut().close() {
            return false;
        }
        self.emit(crate::host_event::HostEvent::ProfileCreationSheetClosed);
        true
    }

    pub(crate) fn submit_profile_creation(&mut self) {
        let name = self.profile_creation.borrow().name().to_string();
        let Some((generation, target, name)) = self.profile_creation.borrow_mut().submit(&name)
        else {
            return;
        };
        let (draft_generation, rebind_space_id) = match target {
            ProfileCreationTarget::Draft { draft_generation } => (Some(draft_generation), None),
            ProfileCreationTarget::Rebind { space_id } => (None, Some(space_id)),
        };
        self.emit(crate::host_event::HostEvent::ProfileCreateRequested {
            generation,
            name,
            draft_generation,
            rebind_space_id,
        });
    }

    pub(crate) fn finish_profile_creation(
        &mut self,
        generation: u64,
        profile_key: Option<String>,
        profile_name: Option<String>,
        error: Option<String>,
    ) {
        let target = self
            .profile_creation
            .borrow_mut()
            .finish(generation, error.clone());
        let Some(target) = target else {
            return;
        };
        if error.is_none() {
            match (target, profile_key, profile_name) {
                (ProfileCreationTarget::Draft { draft_generation }, Some(profile_key), Some(_))
                    if self.space_draft.borrow().generation() == Some(draft_generation) =>
                {
                    self.space_draft.borrow_mut().edit(|draft| {
                        draft.profile_key = profile_key;
                    });
                }
                (ProfileCreationTarget::Rebind { .. }, _, notice) => {
                    self.rebind_notice = notice;
                }
                _ => {}
            }
            self.emit(crate::host_event::HostEvent::ProfileCreationSheetClosed);
        }
    }

    pub(crate) fn open_space_draft(&mut self) {
        if self.space_draft.borrow().is_presented() {
            return;
        }
        // An Incognito window has exactly one space.
        if self.state.borrow().seal.refuses_durable() {
            return;
        }
        let Some(profile) = validated_default_profile() else {
            return;
        };
        let icon = BROWSER.with(|browser| next_unused_preset_icon(&browser.borrow().spaces));
        // A discrete draft presentation owns the sheet. Tear down any live
        // continuous swipe through its one gateway so its suppression mirror
        // cannot survive into the draft slide.
        self.clear_space_swipe();
        self.close_transient_ui();
        self.close_palette();
        self.sidebar.force_close_library_for_space_draft();
        self.close_icon_picker();
        self.theme_picker.force_close();
        // Acquire the command's layout effect before opening its controller:
        // the draft is never logically open while its owning surface can still
        // be collapsed, auto-hidden, or hidden by HTML5 fullscreen.
        {
            let mut state = self.state.borrow_mut();
            state.begin_space_draft_layout();
        }
        self.space_draft.borrow_mut().open(profile, icon);
        self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
            1.0,
            crate::state::SpaceSlideSurface::Space,
            crate::state::SpaceSlideSurface::Draft,
        ));
        WindowState::report_viewport_geometry(&self.state);
        let generation = self
            .space_draft
            .borrow()
            .generation()
            .expect("a just-opened draft has a generation");
        self.emit(crate::host_event::HostEvent::SpaceDraftOpened { generation });
    }

    pub(crate) fn discard_space_draft(&mut self) -> bool {
        if !self.space_draft.borrow().is_open() {
            return false;
        }
        self.close_space_draft_children();
        self.begin_space_draft_exit(false)
    }

    fn close_space_draft_children(&mut self) {
        // Child overlays are part of the draft lifecycle and cannot survive
        // the command they edit.
        self.state.borrow_mut().take_icon_picker();
        self.theme_picker.close_for_draft();
        if self.profile_creation.borrow().targets_draft() {
            self.close_profile_creation();
        }
        self.sidebar.set_draft_profile_menu(false);
    }

    /// Close the editable command and retain its immutable visual snapshot.
    /// A direct Cancel/Escape starts Draft→Space now; navigation waits for
    /// the destination's authoritative active-space push, which then starts
    /// one Draft→destination slide instead of composing two animations.
    fn begin_space_draft_exit(&mut self, wait_for_space_switch: bool) -> bool {
        if !self.space_draft.borrow().is_open() {
            return false;
        }
        let exit = self.space_draft.borrow_mut().begin_exit();
        if let Some(generation) = exit.cancelled_generation {
            self.emit(crate::host_event::HostEvent::SpaceCreateCancelled { generation });
        }
        if !wait_for_space_switch {
            self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
                -1.0,
                crate::state::SpaceSlideSurface::Draft,
                crate::state::SpaceSlideSurface::Space,
            ));
        }
        self.emit(crate::host_event::HostEvent::SpaceDraftClosed);
        true
    }

    pub(crate) fn request_space_switch(&mut self, target: uuid::Uuid) {
        let selects_current = self.state.borrow().active_space_id == Some(target);
        if self.space_draft.borrow().is_open() {
            self.close_space_draft_children();
            self.begin_space_draft_exit(!selects_current);
        } else if selects_current && self.space_draft.borrow().is_presented() {
            self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
                -1.0,
                crate::state::SpaceSlideSurface::Draft,
                crate::state::SpaceSlideSurface::Space,
            ));
        }
        if selects_current {
            self.space_draft.borrow_mut().clear_space_switch_wait();
        } else {
            // Correlate before emit: outside an input dispatch the deferred
            // host-work queue may deliver the completion synchronously.
            self.space_draft.borrow_mut().wait_for_space_switch(target);
        }
        self.emit(crate::host_event::HostEvent::SpaceSelected {
            space_id: target.to_string(),
        });
    }

    pub(crate) fn submit_space_draft(&mut self) {
        // The full-window nested sheet makes this unreachable from pointer
        // input. Keep the command gateway closed as well so keyboard/synthetic
        // dispatch cannot commit the parent while its child command is live.
        let Some((generation, draft)) = submit_parent_draft(
            &mut self.space_draft.borrow_mut(),
            &self.profile_creation.borrow(),
        ) else {
            return;
        };
        self.emit(submitted_space_event(generation, draft));
    }

    pub(crate) fn finish_space_draft(&mut self, generation: u64, error: Option<String>) {
        let success = error.is_none();
        if self.space_draft.borrow_mut().finish(generation, error) && success {
            // The committed active-space push owns the exit direction and
            // starts the one Draft→destination slide. Keep the immutable
            // submitted snapshot presented if that push is still queued.
            self.emit(crate::host_event::HostEvent::SpaceDraftClosed);
        }
    }

    pub(crate) fn on_active_space_pushed(
        &mut self,
        old_id: Option<uuid::Uuid>,
        new_id: uuid::Uuid,
    ) {
        let waiting_for_receipt = self.space_draft.borrow().is_waiting_for_space_switch();
        let draft_presented = self.space_draft.borrow().is_presented();
        let draft_command_open = self.space_draft.borrow().is_open();
        let already_exiting = self.state.borrow().space_slide.is_some_and(|slide| {
            slide.from == crate::state::SpaceSlideSurface::Draft
                && slide.to == crate::state::SpaceSlideSurface::Space
        });
        let changed = old_id != Some(new_id);
        if changed {
            // A changed authoritative projection proves the requested exit can
            // proceed even if its callback is still queued. Retire the
            // correlation so that later callback cannot revive the draft.
            self.space_draft.borrow_mut().clear_space_switch_wait();
        }
        if should_start_draft_exit_slide(
            changed,
            draft_presented,
            draft_command_open,
            already_exiting,
            waiting_for_receipt,
        ) {
            if changed && draft_command_open {
                // A committed create can publish the new active space before
                // its completion callback. Close the local command without
                // sending a cancellation for that committed work.
                self.close_space_draft_children();
                self.space_draft.borrow_mut().begin_exit();
                self.emit(crate::host_event::HostEvent::SpaceDraftClosed);
            }
            let direction = if changed {
                self.state
                    .borrow()
                    .space_slide
                    .map(|slide| slide.direction)
                    .filter(|direction| *direction != 0.0)
                    .unwrap_or(-1.0)
            } else {
                -1.0
            };
            self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
                direction,
                crate::state::SpaceSlideSurface::Draft,
                crate::state::SpaceSlideSurface::Space,
            ));
        }
    }

    pub(crate) fn on_space_selection_request_result(
        &mut self,
        target: uuid::Uuid,
        outcome: SpaceSelectionRequestOutcome,
    ) {
        self.swipe_selection_receipt(target, outcome);
        let resolution = self
            .space_draft
            .borrow_mut()
            .resolve_space_switch(target, outcome);
        match resolution {
            SpaceDraftSelectionResolution::Ignored => {}
            SpaceDraftSelectionResolution::CompleteExit => {
                // The committed projection normally armed this slide first.
                // The receipt remains independently terminal: if that paint
                // push was coalesced, it still gives the inert snapshot a
                // bounded path to retirement.
                let already_exiting = self.state.borrow().space_slide.is_some_and(|slide| {
                    slide.from == crate::state::SpaceSlideSurface::Draft
                        && slide.to == crate::state::SpaceSlideSurface::Space
                });
                if !already_exiting && self.space_draft.borrow().is_presented() {
                    self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
                        -1.0,
                        crate::state::SpaceSlideSurface::Draft,
                        crate::state::SpaceSlideSurface::Space,
                    ));
                }
            }
            SpaceDraftSelectionResolution::Restored { generation } => {
                // A same-space slide can only have started before a rapid
                // preflight rejection. Cancel it before making the retained
                // fields live again; otherwise the animation drain would
                // destroy the restored command.
                let cancels_exit = self.state.borrow().space_slide.is_some_and(|slide| {
                    slide.from == crate::state::SpaceSlideSurface::Draft
                        && slide.to == crate::state::SpaceSlideSurface::Space
                });
                if cancels_exit {
                    self.state.borrow_mut().space_slide = None;
                }
                self.emit(crate::host_event::HostEvent::SpaceDraftOpened { generation });
            }
        }
    }
}

/// The draft as the Secant sheet shows it, while one is presented: the
/// controller's draft, the profile catalog's names and the sidebar's
/// profile-menu presence. The controller stays the authority.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraftProjection {
    /// Which opening this is: the name field takes focus once for each.
    pub generation: u64,
    pub name: String,
    pub icon: String,
    /// The chosen profile's name.
    pub profile: String,
    /// The catalog's profiles: key, name, and whether it is the chosen one.
    pub profiles: Vec<(String, String, bool)>,
    /// The profile menu while it is on screen: whether it is open (a
    /// leaving menu is a picture of itself), and its linear arrival.
    pub menu: Option<(bool, f32)>,
    /// The command is open (not a leaving snapshot): its parts take input.
    pub interactive: bool,
    pub submitting: bool,
    pub can_submit: bool,
    pub error: Option<String>,
    /// The theme the space will wear: its frame colour, for the swatch.
    pub swatch: crate::ui_types::Hsla,
}

/// A press or edit on the draft's sheet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DraftPress {
    /// The name field holds this now.
    Name(String),
    /// Enter in the name field, or Create Space.
    Submit,
    /// Cancel, or Escape anywhere while the command is open.
    Cancel,
    /// The profile picker: the menu opens, or closes.
    ProfileMenu(bool),
    /// A profile in the menu, by key.
    PickProfile(String),
    NewProfile,
    IconPicker,
    ThemePicker,
}

/// The profile sheet's facts for the Secant chrome.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProfileSheetProjection {
    pub generation: u64,
    pub creating: bool,
    pub error: Option<String>,
    pub name_empty: bool,
}

/// A press or edit on the Secant profile sheet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ProfilePress {
    /// The name field holds this now.
    Name(String),
    /// Enter in the field, or Create Profile.
    Submit,
    /// Cancel, or Escape while no draft owns it.
    Cancel,
}

impl BrowserFrame {
    pub(crate) fn profile_sheet_projection(&self) -> Option<ProfileSheetProjection> {
        let controller = self.profile_creation.borrow();
        Some(ProfileSheetProjection {
            generation: controller.generation()?,
            creating: controller.is_creating(),
            error: controller.error().map(str::to_string),
            name_empty: controller.name().trim().is_empty(),
        })
    }

    /// One press or edit on the profile sheet.
    pub(crate) fn profile_sheet_from_chrome(&mut self, press: ProfilePress) {
        match press {
            ProfilePress::Name(name) => self.profile_creation.borrow_mut().set_name(name),
            ProfilePress::Submit => self.submit_profile_creation(),
            ProfilePress::Cancel => {
                self.close_profile_creation();
            }
        }
    }

    pub(crate) fn space_draft_projection(&self) -> Option<DraftProjection> {
        let (presentation, interactive, generation) = {
            let controller = self.space_draft.borrow();
            (
                controller.presentation()?,
                controller.is_open(),
                controller.generation().unwrap_or(0),
            )
        };
        let profiles = BROWSER.with(|browser| browser.borrow().profiles.clone());
        let menu = &self.sidebar.draft_profile_menu;
        let draft = &presentation.draft;
        Some(DraftProjection {
            generation,
            name: draft.name.clone(),
            icon: draft.icon.clone(),
            profile: profile_display_name(&profiles, &draft.profile_key),
            profiles: profiles
                .iter()
                .map(|profile| {
                    (
                        profile.key.clone(),
                        profile.name.clone(),
                        profile.key == draft.profile_key,
                    )
                })
                .collect(),
            menu: (interactive && menu.is_mounted() && !presentation.submitting)
                .then(|| (menu.is_open(), menu.progress())),
            interactive,
            submitting: presentation.submitting,
            can_submit: presentation.can_submit,
            error: presentation.error.clone(),
            swatch: Theme::resolve(&draft.theme).frame_base,
        })
    }

    /// One press or edit on the draft's sheet: the name's change and Enter, the
    /// row presses and the sidebar events they emit, and the root's Escape.
    pub(crate) fn space_draft_from_chrome(&mut self, press: DraftPress) {
        let editable = {
            let controller = self.space_draft.borrow();
            controller.is_open() && !controller.is_submitting()
        };
        match press {
            DraftPress::Name(name) => {
                self.space_draft
                    .borrow_mut()
                    .edit(|draft| draft.name = name);
            }
            DraftPress::Submit => self.submit_space_draft(),
            DraftPress::Cancel => {
                self.discard_space_draft();
            }
            DraftPress::ProfileMenu(open) if editable => {
                self.sidebar.set_draft_profile_menu(open);
            }
            DraftPress::PickProfile(key) if editable => {
                self.space_draft
                    .borrow_mut()
                    .edit(|draft| draft.profile_key = key);
                self.sidebar.set_draft_profile_menu(false);
            }
            DraftPress::NewProfile if editable => {
                self.sidebar.set_draft_profile_menu(false);
                let draft_generation = self.space_draft.borrow().generation();
                if let Some(draft_generation) = draft_generation {
                    self.open_profile_creation(ProfileCreationTarget::Draft { draft_generation });
                }
            }
            DraftPress::IconPicker if editable => {
                self.open_icon_picker(crate::state::IconPickerTarget::Draft)
            }
            DraftPress::ThemePicker if editable => self.open_theme_picker_for_draft(),
            DraftPress::ProfileMenu(_)
            | DraftPress::PickProfile(_)
            | DraftPress::NewProfile
            | DraftPress::IconPicker
            | DraftPress::ThemePicker => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> crate::state::ProfileOption {
        crate::state::ProfileOption {
            key: "Default".into(),
            name: "Person 1".into(),
        }
    }

    /// A profile renamed in another window shows its new name in a draft that
    /// is already open.
    #[test]
    fn the_draft_shows_the_catalogs_current_profile_name() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:house".into());
        let draft = controller.presentation().unwrap().draft;
        let renamed = [crate::state::ProfileOption {
            key: "Default".into(),
            name: "Work".into(),
        }];
        assert_eq!(profile_display_name(&renamed, &draft.profile_key), "Work");
        assert_eq!(profile_display_name(&[], &draft.profile_key), "Profile");
    }

    #[test]
    fn open_edit_submit_and_matching_completion() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:house".into());
        assert!(!controller.can_submit());
        assert!(controller.edit(|draft| draft.name = "  Work  ".into()));
        let (generation, submitted) = controller.submit().unwrap();
        assert_eq!(submitted.name, "Work");
        assert!(controller.is_submitting());
        assert!(!controller.finish(generation + 1, None));
        assert!(controller.is_open());
        assert!(controller.finish(generation, None));
        assert!(!controller.is_open());
    }

    #[test]
    fn successful_draft_keeps_one_inert_snapshot_until_slide_drain() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:house".into());
        controller.edit(|draft| draft.name = "Committed".into());
        let (generation, _) = controller.submit().unwrap();

        assert!(controller.finish(generation, None));
        assert!(!controller.is_open());
        assert!(controller.is_presented());
        let presentation = controller.presentation().unwrap();
        assert_eq!(presentation.draft.name, "Committed");
        assert!(presentation.submitting);
        assert!(!presentation.can_submit);
        assert!(!controller.edit(|draft| draft.name = "Too late".into()));

        assert!(controller.finish_presentation_exit());
        assert!(!controller.is_presented());
        assert!(!controller.finish_presentation_exit());
    }

    #[test]
    fn draft_enter_and_exit_use_the_discrete_space_slide_record() {
        use crate::state::{SpaceSlide, SpaceSlideSurface};

        let enter = SpaceSlide::new(1.0, SpaceSlideSurface::Space, SpaceSlideSurface::Draft);
        assert_eq!(enter.direction, 1.0);
        assert_eq!(enter.from, SpaceSlideSurface::Space);
        assert_eq!(enter.to, SpaceSlideSurface::Draft);

        let exit = SpaceSlide::new(-1.0, SpaceSlideSurface::Draft, SpaceSlideSurface::Space);
        assert_eq!(exit.direction, -1.0);
        assert_eq!(exit.from, SpaceSlideSurface::Draft);
        assert_eq!(exit.to, SpaceSlideSurface::Space);
    }

    #[test]
    fn active_space_receipts_resolve_draft_exit_once() {
        assert!(should_start_draft_exit_slide(true, true, true, false, true));
        assert!(should_start_draft_exit_slide(
            true, true, false, false, true
        ));
        // A failed navigation's same-space projection is not its command
        // receipt; the inert snapshot waits for the typed rejection.
        assert!(!should_start_draft_exit_slide(
            false, true, false, false, true
        ));
        // Create-space success keeps no navigation correlation and may use its
        // committed projection to start the retained snapshot's exit.
        assert!(should_start_draft_exit_slide(
            false, true, false, false, false
        ));
        // Ordinary same-space pushes do not close an editable draft, and a
        // direct Cancel slide is never restarted by another projection.
        assert!(!should_start_draft_exit_slide(
            false, true, true, false, false
        ));
        assert!(!should_start_draft_exit_slide(
            false, true, false, true, false
        ));
        assert!(!should_start_draft_exit_slide(
            true, false, false, false, false
        ));
    }

    #[test]
    fn rejection_receipt_cannot_strand_the_exit_snapshot() {
        let target = uuid::Uuid::new_v4();
        let outcomes = [
            SpaceSelectionRequestOutcome::Committed,
            SpaceSelectionRequestOutcome::Superseded,
            SpaceSelectionRequestOutcome::RejectedInvalidViewport,
            SpaceSelectionRequestOutcome::RejectedSpaceMissing,
            SpaceSelectionRequestOutcome::RejectedAlreadyPending,
            SpaceSelectionRequestOutcome::RejectedInvalidRequest,
            SpaceSelectionRequestOutcome::RejectedProfileLoadFailed,
            SpaceSelectionRequestOutcome::RejectedHostPreparationFailed,
            SpaceSelectionRequestOutcome::RejectedHostIdentityMismatch,
            SpaceSelectionRequestOutcome::RejectedPresentationFailed,
        ];

        for outcome in outcomes {
            // No wildcard: a newly added receipt outcome fails compilation
            // until this regression test and the production reducer choose an
            // explicit live-or-completed state for it.
            let should_restore = match outcome {
                SpaceSelectionRequestOutcome::Committed => false,
                SpaceSelectionRequestOutcome::Superseded
                | SpaceSelectionRequestOutcome::RejectedInvalidViewport
                | SpaceSelectionRequestOutcome::RejectedSpaceMissing
                | SpaceSelectionRequestOutcome::RejectedAlreadyPending
                | SpaceSelectionRequestOutcome::RejectedInvalidRequest
                | SpaceSelectionRequestOutcome::RejectedProfileLoadFailed
                | SpaceSelectionRequestOutcome::RejectedHostPreparationFailed
                | SpaceSelectionRequestOutcome::RejectedHostIdentityMismatch
                | SpaceSelectionRequestOutcome::RejectedPresentationFailed => true,
            };
            let mut controller = SpaceDraftController::default();
            controller.open(profile(), "phosphor:house".into());
            assert!(controller.edit(|draft| draft.name = "Keep me".into()));
            controller.begin_exit();
            controller.wait_for_space_switch(target);
            assert!(!controller.is_open());
            assert!(controller.is_presented());

            let resolution = controller.resolve_space_switch(target, outcome);
            if should_restore {
                assert!(matches!(
                    resolution,
                    SpaceDraftSelectionResolution::Restored { .. }
                ));
                assert!(controller.is_open());
                assert!(controller.is_presented());
                assert_eq!(controller.draft().unwrap().name, "Keep me");
                assert!(controller.edit(|draft| draft.name.push('!')));
            } else {
                assert_eq!(resolution, SpaceDraftSelectionResolution::CompleteExit);
                assert!(controller.finish_presentation_exit());
                assert!(!controller.is_open());
                assert!(!controller.is_presented());
            }
        }
    }

    #[test]
    fn new_draft_default_resolves_with_ruled_glass() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:house".into());
        let draft = controller.draft().unwrap();
        assert_eq!(draft.theme.translucency, DRAFT_DEFAULT_TRANSLUCENCY);

        let resolved = crate::theme::Theme::resolve(&draft.theme);
        assert_eq!(resolved.translucency, DRAFT_DEFAULT_TRANSLUCENCY);
        assert!((resolved.frame_base.a - (1.0 - 0.82 * DRAFT_DEFAULT_TRANSLUCENCY)).abs() < 1e-6);
    }

    #[test]
    fn failure_returns_exact_snapshot_to_editing() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:books".into());
        controller.edit(|draft| {
            draft.name = "Study".into();
            draft.theme.grain = 0.5;
        });
        let (generation, submitted) = controller.submit().unwrap();
        assert!(controller.finish(generation, Some("Could not create space".into())));
        let draft = controller.draft().unwrap();
        assert_eq!(draft.name, submitted.name);
        assert_eq!(draft.icon, submitted.icon);
        assert_eq!(draft.theme.grain, submitted.theme.grain);
        assert_eq!(controller.error(), Some("Could not create space"));
    }

    #[test]
    fn commit_event_carries_the_exact_submitted_seed() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:briefcase".into());
        controller.edit(|draft| {
            draft.name = "Exact".into();
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0x123456ff).unwrap()];
            draft.theme.grain = 0.25;
            draft.theme.translucency = 0.4;
        });
        let (generation, draft) = controller.submit().unwrap();
        let value = serde_json::to_value(submitted_space_event(generation, draft)).unwrap();
        assert_eq!(value["type"], "space_create_submitted");
        assert_eq!(value["generation"], generation);
        assert_eq!(value["name"], "Exact");
        assert_eq!(value["icon"], "phosphor:briefcase");
        assert_eq!(value["profile_key"], "Default");
        assert_eq!(value["colors"][0], "#123456");
        assert_eq!(value["grain"], 0.25);
        assert_eq!(value["appearance"], 0);
        let expected_translucency = serde_json::to_value(0.4_f32).unwrap();
        assert_eq!(value["translucency"], expected_translucency);
        assert!(value.get("sidebar_glass").is_none());
        assert!(value.get("palette_glass").is_none());
    }

    #[test]
    fn every_discard_is_idempotent_and_invalidates_late_results() {
        for _trigger in [
            "rail",
            "swipe",
            "library",
            "host_selection",
            "cancel",
            "escape",
            "window_close",
        ] {
            let mut controller = SpaceDraftController::default();
            controller.open(profile(), "phosphor:house".into());
            controller.edit(|draft| draft.name = "Draft".into());
            let (generation, _) = controller.submit().unwrap();
            assert_eq!(controller.discard(), Some(generation));
            assert_eq!(controller.discard(), None);
            assert!(!controller.finish(generation, None));
        }
    }

    #[test]
    fn two_controllers_are_independent_and_theme_is_local() {
        let mut first = SpaceDraftController::default();
        let mut second = SpaceDraftController::default();
        first.open(profile(), "phosphor:house".into());
        second.open(profile(), "phosphor:briefcase".into());
        first.edit(|draft| draft.theme.grain = 0.75);
        assert_eq!(first.draft().unwrap().theme.grain, 0.75);
        assert_eq!(second.draft().unwrap().theme.grain, 0.0);
    }

    #[test]
    fn draft_theme_edit_does_not_mutate_current_space_theme() {
        let current = crate::theme::SpaceTheme::default();
        let current_colors = current.seed_colors.clone();
        let current_grain = current.grain;
        let current_appearance = current.appearance;
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:house".into());
        controller.edit(|draft| {
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0x3d8f57ff).unwrap()];
            draft.theme.grain = 0.75;
            draft.theme.appearance = crate::theme::Appearance::Light;
        });
        assert_eq!(current.seed_colors, current_colors);
        assert_eq!(current.grain, current_grain);
        assert_eq!(current.appearance, current_appearance);
    }

    #[test]
    fn icon_default_is_next_unused_and_cycles() {
        let make = |icon: &str| crate::state::Space {
            host_bound: true,
            id: uuid::Uuid::new_v4(),
            name: String::new(),
            icon: icon.into(),
            profile_id: String::new(),
            theme: crate::theme::SpaceTheme::default(),
        };
        assert_eq!(next_unused_preset_icon(&[]), "phosphor:house");
        assert_eq!(
            next_unused_preset_icon(&[make("  phosphor:house  ")]),
            "phosphor:briefcase"
        );
        let all: Vec<_> = PRESET_ICONS.iter().map(|icon| make(icon)).collect();
        assert_eq!(next_unused_preset_icon(&all), PRESET_ICONS[0]);
    }

    #[test]
    fn profile_creation_trims_name_and_null_failure_stays_editable() {
        let mut controller = ProfileSheetState::default();
        controller.open(ProfileCreationTarget::Draft {
            draft_generation: 11,
        });
        assert!(controller.submit("   ").is_none());
        let (generation, target, name) = controller.submit("  Person 2  ").unwrap();
        assert_eq!(name, "Person 2");
        assert_eq!(
            target,
            ProfileCreationTarget::Draft {
                draft_generation: 11
            }
        );
        assert!(controller.is_creating());
        assert!(controller.submit("Duplicate").is_none());
        assert!(controller.is_creating());
        assert_eq!(
            controller.finish(generation, Some("Couldn’t create that profile.".into())),
            Some(target)
        );
        assert!(!controller.is_creating());
        assert_eq!(controller.error(), Some("Couldn’t create that profile."));
    }

    #[test]
    fn closed_profile_sheet_ignores_late_success_generation() {
        let mut controller = ProfileSheetState::default();
        controller.open(ProfileCreationTarget::Rebind {
            space_id: "space-1".into(),
        });
        let (generation, _, _) = controller.submit("Work").unwrap();
        assert!(controller.close());
        assert_eq!(controller.finish(generation, None), None);
        assert!(!controller.is_open());
    }

    #[test]
    fn committed_rebind_closes_sheet_and_cannot_submit_second_profile() {
        let mut controller = ProfileSheetState::default();
        let target = ProfileCreationTarget::Rebind {
            space_id: "space-1".into(),
        };
        controller.open(target.clone());
        let (generation, submitted_target, _) = controller.submit("Work").unwrap();
        assert_eq!(submitted_target, target);
        assert_eq!(controller.finish(generation, None), Some(target));
        assert!(!controller.is_open());
        assert!(controller.submit("Duplicate profile").is_none());
    }

    #[test]
    fn ftux_modal_states_suppress_drag_zones_for_their_whole_lifetime() {
        let mut draft = SpaceDraftController::default();
        let mut profile_creation = ProfileSheetState::default();
        assert!(ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));

        draft.open(profile(), "phosphor:house".into());
        assert!(!ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));
        profile_creation.open(ProfileCreationTarget::Draft {
            draft_generation: draft.generation().unwrap(),
        });
        assert!(!ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));
        let (generation, _, _) = profile_creation.submit("Nested").unwrap();
        assert!(!ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));
        assert!(
            profile_creation
                .finish(generation, Some("retry".into()))
                .is_some()
        );
        assert!(!ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));
        assert!(profile_creation.close());
        assert!(!ftux_allows_drag_zones(
            draft.is_open(),
            profile_creation.is_open()
        ));
        draft.begin_exit();
        assert!(!draft.is_open());
        assert!(draft.is_presented());
        assert!(!ftux_allows_drag_zones(
            draft.is_presented(),
            profile_creation.is_open()
        ));
        draft.finish_presentation_exit();
        assert!(ftux_allows_drag_zones(
            draft.is_presented(),
            profile_creation.is_open()
        ));
    }

    #[test]
    fn nested_profile_command_rejects_parent_draft_submit_until_terminal() {
        let mut draft = SpaceDraftController::default();
        draft.open(profile(), "phosphor:house".into());
        draft.edit(|value| value.name = "Parent".into());
        let mut profile_creation = ProfileSheetState::default();
        profile_creation.open(ProfileCreationTarget::Draft {
            draft_generation: draft.generation().unwrap(),
        });

        assert!(submit_parent_draft(&mut draft, &profile_creation).is_none());
        assert!(!draft.is_submitting());
        let (generation, _, _) = profile_creation.submit("Nested").unwrap();
        assert!(submit_parent_draft(&mut draft, &profile_creation).is_none());
        assert!(profile_creation.finish(generation, None).is_some());
        assert!(!profile_creation.is_open());
        assert!(submit_parent_draft(&mut draft, &profile_creation).is_some());
    }
}

/// The draft column at the production boundary: the real frame under its Secant
/// root, the draft opened through its one gateway, the sidebar resized through
/// the resize drag. Every part must reflow to the new width and keep its own
/// size: no squished row, and no part spilling past the column edge.
#[cfg(test)]
mod draft_layout_tests;
