//! Create-space FTUX command construction.
//!
//! A draft is deliberately not part of [`WindowState`] or [`BROWSER`]. The
//! root [`BrowserFrame`] owns this controller and shares a reference only
//! with the two child views that render/edit it. No id exists until the host
//! accepts a submitted seed.

use super::*;
use crate::SpaceSelectionRequestOutcome;
use gpui_component::input::Input;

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

const DRAFT_DEFAULT_TRANSLUCENCY: f32 = 0.35;

/// FTUX fields and primary actions share the menu-row's compact anatomy.
const FTUX_ROW_HEIGHT: f32 = components::MENU_ROW_HEIGHT;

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

/// The name the draft's profile picker shows: the catalog's current name,
/// or the key if the profile has left the catalog.
pub(crate) fn draft_profile_name(profiles: &[crate::state::ProfileOption], key: &str) -> String {
    profiles
        .iter()
        .find(|profile| profile.key == key)
        .map_or_else(|| key.to_string(), |profile| profile.name.clone())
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
pub(crate) struct ProfileCreationController {
    state: Option<ProfileCreationState>,
    next_generation: u64,
}

impl ProfileCreationController {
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

    pub(crate) fn error(&self) -> Option<&str> {
        match self.state.as_ref()? {
            ProfileCreationState::Editing { error, .. } => error.as_deref(),
            ProfileCreationState::Creating { .. } => None,
        }
    }

    pub(crate) fn open(&mut self, target: ProfileCreationTarget) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.state = Some(ProfileCreationState::Editing {
            generation,
            target,
            error: None,
        });
        generation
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

    #[cfg(test)]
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
    profile_creation: &ProfileCreationController,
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

fn emoji_ramp(
    emoji: &'static str,
    font_size: gpui::Pixels,
    box_size: gpui::Pixels,
    color_alpha: f32,
    ink: gpui::Hsla,
) -> gpui::AnyElement {
    let layer = |grayscale: bool| {
        gpui::canvas(
            move |_bounds, window, _cx| {
                let text: gpui::SharedString = emoji.into();
                let run = gpui::TextRun {
                    len: text.len(),
                    font: window.text_style().font(),
                    color: ink,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_line(text, font_size, &[run], None)
            },
            move |bounds, line, window, cx| {
                let origin = gpui::point(
                    bounds.origin.x + (bounds.size.width - line.width) / 2.0,
                    bounds.origin.y + (bounds.size.height - font_size) / 2.0,
                );
                if grayscale {
                    let _ = line.paint_emoji_grayscale(origin, font_size, window, cx);
                } else {
                    let _ = line.paint(origin, font_size, gpui::TextAlign::Left, None, window, cx);
                }
            },
        )
        .absolute()
        .inset_0()
    };
    div()
        .relative()
        .size(box_size)
        .child(layer(true))
        // The color glyph is painted over the full-alpha grayscale glyph.
        // Element opacity therefore produces a real continuous saturation
        // ramp without fading the emoji silhouette away.
        .child(
            div()
                .absolute()
                .inset_0()
                .opacity(color_alpha)
                .child(layer(false)),
        )
        .into_any_element()
}

fn rotated_card_plate(
    angle_degrees: f32,
    fill: gpui::Hsla,
    corner_radius: gpui::Pixels,
) -> gpui::AnyElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let width: f32 = bounds.size.width.into();
            let height: f32 = bounds.size.height.into();
            let radius = f32::from(corner_radius).min(width * 0.5).min(height * 0.5);
            let centre = gpui::point(
                bounds.origin.x + bounds.size.width / 2.0,
                bounds.origin.y + bounds.size.height / 2.0,
            );
            let angle = angle_degrees.to_radians();
            let rotate = |x: f32, y: f32| {
                gpui::point(
                    centre.x + px(x * angle.cos() - y * angle.sin()),
                    centre.y + px(x * angle.sin() + y * angle.cos()),
                )
            };
            let left = -width * 0.5;
            let right = width * 0.5;
            let top = -height * 0.5;
            let bottom = height * 0.5;
            let k = radius * 0.552_284_8;
            let mut path = gpui::PathBuilder::fill();
            path.move_to(rotate(left + radius, top));
            path.line_to(rotate(right - radius, top));
            path.cubic_bezier_to(
                rotate(right, top + radius),
                rotate(right - radius + k, top),
                rotate(right, top + radius - k),
            );
            path.line_to(rotate(right, bottom - radius));
            path.cubic_bezier_to(
                rotate(right - radius, bottom),
                rotate(right, bottom - radius + k),
                rotate(right - radius + k, bottom),
            );
            path.line_to(rotate(left + radius, bottom));
            path.cubic_bezier_to(
                rotate(left, bottom - radius),
                rotate(left + radius - k, bottom),
                rotate(left, bottom - radius + k),
            );
            path.line_to(rotate(left, top + radius));
            path.cubic_bezier_to(
                rotate(left + radius, top),
                rotate(left, top + radius - k),
                rotate(left + radius - k, top),
            );
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, fill);
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The illustration's centre card answers "what am I making?": it is a
/// miniature of the draft space itself, its theme's own sidebar fill with
/// its icon on top, so every edit lands on it the same frame. A change of
/// icon or theme gives it a small spring pop, the only acknowledgement the
/// edit needs. Bouncier than [`LAYOUT_SPRING`]: this is a moment, not
/// layout.
const CARD_POP_SPRING: SpringConfig = SpringConfig {
    stiffness: 420.0,
    damping: 17.0,
    rest: 0.002,
};
/// The pop's initial outward speed, in card scales per second.
const CARD_POP_KICK: f32 = 2.4;
/// Hover fan duration (ms); the clock outlives it by one frame.
const ILLUSTRATION_FAN_MS: f32 = 200.0;

/// The identity of what the centre card shows: a change of either restarts
/// its pop.
fn card_identity(draft: &SpaceDraft) -> String {
    format!("{}|{:?}|{:?}", draft.icon, draft.theme.seed_colors, draft.theme.appearance)
}

/// A space's own sidebar fill (its gradient segments, top to bottom) as a
/// stack filling its parent: the swatch and the centre card both show the
/// draft theme as the sidebar will actually paint it.
fn space_fill(theme: &Theme) -> gpui::Div {
    div().absolute().inset_0().flex().flex_col().children(
        theme.sidebar_segments().into_iter().map(|(segment, weight)| {
            div().w_full().flex_1().flex_grow(weight).bg(segment)
        }),
    )
}

impl SidebarView {
    fn set_space_illustration_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.illustration_hovered == hovered {
            return;
        }
        self.illustration_hovered = hovered;
        self.illustration_hover_started = std::time::Instant::now();
        self.run_illustration_clock(cx);
    }

    /// One clock for both illustration motions (the hover fan and the card
    /// pop), so starting one can never cancel the other's frames.
    fn run_illustration_clock(&mut self, cx: &mut Context<Self>) {
        self.illustration_clock.start(cx, |view| {
            view.illustration_hover_started.elapsed().as_secs_f32() * 1000.0
                < ILLUSTRATION_FAN_MS + 20.0
                || !view.illustration_pop.is_at_rest()
        });
    }

    fn render_space_illustration(
        &mut self,
        draft: &SpaceDraft,
        resolved: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = resolved;
        let reduce_motion = cx.reduce_motion();
        let generation = self.space_draft.borrow().generation();
        let identity = (generation, card_identity(draft));
        if self.illustration_card.as_ref() != Some(&identity) {
            // The first sight of a draft is its rest pose; only an EDIT to
            // the same draft pops.
            let edited = self
                .illustration_card
                .as_ref()
                .is_some_and(|(shown, _)| *shown == generation);
            if edited && !reduce_motion {
                self.illustration_pop = Spring::at(1.0);
                self.illustration_pop.kick(CARD_POP_KICK);
                self.run_illustration_clock(cx);
            }
            self.illustration_card = Some(identity);
        }
        self.illustration_pop
            .step(std::time::Instant::now(), CARD_POP_SPRING, reduce_motion);
        let pop = self.illustration_pop.value();

        let t = eased_out_cubic(super::motion_progress(
            self.illustration_hover_started,
            ILLUSTRATION_FAN_MS,
            reduce_motion,
        ));
        let open = if self.illustration_hovered {
            t
        } else {
            1.0 - t
        };
        // Rest is already partially open; hover completes the fan. Keep
        // `open` itself unchanged for the grayscale-under-color ramp and the
        // centre-card lift.
        let spread = 0.5 + 0.5 * open;
        let illustration_width = theme.space.xl * 5.0;
        let illustration_height = theme.space.xl * 3.0 + theme.space.md;
        let illustration_center = illustration_width / 2.0;
        let side_card_size = px(components::FAVORITE_TILE_HEIGHT);
        let side = |emoji, x: gpui::Pixels, angle: f32| {
            div()
                .absolute()
                .left(illustration_center + x * spread - side_card_size / 2.0)
                .top(theme.space.sm + theme.space.xs * open)
                .w(side_card_size)
                .h(side_card_size + theme.space.lg)
                .rounded(theme.radius.lg)
                .flex()
                .items_center()
                .justify_center()
                .child(rotated_card_plate(angle, theme.badge_text, theme.radius.lg))
                .child(emoji_ramp(
                    emoji,
                    theme.text.greeting,
                    theme.space.xl * 2.0,
                    open,
                    theme.text_primary,
                ))
        };
        // The centre card grows about its own centre: its box is scaled and
        // re-centred, the one way to scale an element GPUI can lay out.
        let card_w = (side_card_size + theme.space.sm) * pop;
        let card_h = (side_card_size + theme.space.sm + theme.space.lg) * pop;
        let card_rest_h = side_card_size + theme.space.sm + theme.space.lg;
        let centre = div()
            .absolute()
            .left(illustration_center - card_w / 2.0)
            .top(theme.space.sm - theme.space.sm * open - (card_h - card_rest_h) / 2.0)
            .w(card_w)
            .h(card_h)
            .rounded(theme.radius.lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border_strong)
            .shadow(theme.panel_shadow())
            .child(space_fill(theme))
            .when(theme.grain > 0.0, |card| {
                card.child(components::grain_overlay(theme))
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::space_icon::render(
                        &draft.icon,
                        theme.text.greeting * pop,
                        theme.text_primary,
                    )),
            );
        div()
            .id("space-ftux-illustration")
            .debug_selector(|| "space-ftux-illustration".into())
            .relative()
            .flex_none()
            .w(illustration_width)
            .h(illustration_height)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.set_space_illustration_hover(*hovered, cx)
            }))
            // GPUI paints later siblings above earlier ones: both fanned side
            // cards paint first, then the centre card paints in front.
            .child(side(
                "🌴",
                -(theme.space.xl + theme.space.md),
                -9.0 - 8.0 * open,
            ))
            .child(side("📚", theme.space.xl + theme.space.md, 9.0 + 8.0 * open))
            .child(centre)
            .into_any_element()
    }

    pub(super) fn render_space_draft(
        &mut self,
        presentation: SpaceDraftPresentation,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let SpaceDraftPresentation {
            draft,
            submitting,
            can_submit,
            error,
        } = presentation;
        let resolved = Theme::resolve(&draft.theme);
        let profiles = BROWSER.with(|browser| browser.borrow().profiles.clone());
        let profile_menu_open = interactive && self.draft_profile_menu_open;
        let editable = interactive && !submitting;
        let info_open = editable && !profile_menu_open && self.draft_profile_info_hovered;

        // Every part keeps its own size (`flex_none`): when the column is
        // shorter than its content the column scrolls, it never squishes a
        // row. Widths come only from the column, so a resize reflows them.
        let row = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .relative()
                .flex_none()
                .w_full()
                .h(px(FTUX_ROW_HEIGHT))
                .px(resolved.space.md)
                .gap(resolved.space.md)
                .rounded(resolved.radius.sm)
                .bg(resolved.surface_hover)
                .flex()
                .items_center()
        };
        let lead_icon = |glyph: &'static str| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(FTUX_ROW_HEIGHT) - resolved.space.md)
                .child(crate::icons::icon(
                    glyph,
                    resolved.text.space_title,
                    resolved.text_secondary,
                ))
        };
        let illustration = self.render_space_illustration(&draft, &resolved, cx);

        let content = div()
            .flex()
            .flex_col()
            .items_center()
            .min_h_full()
            .px(resolved.space.lg)
            .pt(resolved.space.xl * 3.0)
            .pb(resolved.space.lg)
            .child(illustration)
            .child(
                div()
                    .debug_selector(|| "space-ftux-title".into())
                    .flex_none()
                    .mt(resolved.space.lg)
                    .text_size(resolved.text.greeting)
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(resolved.text_primary)
                    .child("Create a Space"),
            )
            .child(
                div()
                    .debug_selector(|| "space-ftux-subtitle".into())
                    .flex_none()
                    .mt(resolved.space.sm)
                    .max_w(resolved.space.xl * 14.0)
                    .text_center()
                    .text_size(resolved.text.sidebar_row)
                    .line_height(gpui::relative(1.35))
                    .text_color(resolved.text_secondary)
                    .child("Separate your tabs for life, work, projects, and more."),
            )
            .child(
                div()
                    .flex_none()
                    .mt(resolved.space.xl + resolved.space.lg)
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(resolved.space.md)
                    .child(
                        row("space-ftux-name")
                            .gap_0()
                            .pl(resolved.space.xs)
                            .when(editable, |row| {
                                row.cursor_text()
                                    .hover(|style| style.bg(resolved.surface_active))
                            })
                            .child(
                                div()
                                    .id("space-ftux-icon")
                                    .flex_none()
                                    .size(px(FTUX_ROW_HEIGHT) - resolved.space.sm)
                                    .rounded(resolved.radius.sm)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(editable, |icon| {
                                        icon.cursor_pointer()
                                            .hover(|style| style.bg(resolved.surface_active))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|_, _, _, cx| {
                                                    cx.emit(
                                                        SidebarEvent::OpenDraftIconPicker,
                                                    )
                                                }),
                                            )
                                    })
                                    .child(crate::space_icon::render(
                                        &draft.icon,
                                        resolved.text.space_title,
                                        resolved.text_primary,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .ml(resolved.space.sm)
                                    .text_color(resolved.text_primary)
                                    .child(crate::components::caret_follows_text())
                                    .child(
                                        Input::new(&self.space_name_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false)
                                            .disabled(submitting)
                                            .text_size(resolved.text.sidebar_row)
                                            .text_color(resolved.text_primary)
                                            .w_full(),
                                    ),
                            ),
                    )
                    // The profile row IS the picker: the chosen profile's
                    // name is the row's text, so it truncates with the row
                    // instead of a fixed-width pill overflowing it.
                    .child(
                        row("space-ftux-profile")
                            .when(editable, |row| {
                                row.cursor_pointer()
                                    .hover(|style| style.bg(resolved.surface_active))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.draft_profile_menu_open =
                                                !this.draft_profile_menu_open;
                                            cx.notify();
                                        }),
                                    )
                            })
                            .child(lead_icon(crate::icons::USER_ROUND))
                            .child(
                                div()
                                    .id("space-ftux-profile-picker")
                                    .debug_selector(|| "space-ftux-profile-picker".into())
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(resolved.space.sm)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(resolved.text.sidebar_row)
                                            .text_color(resolved.text_primary)
                                            .child(draft_profile_name(
                                                &profiles,
                                                &draft.profile_key,
                                            )),
                                    )
                                    .child(div().flex_none().child(crate::icons::icon(
                                        crate::icons::CHEVRON_DOWN,
                                        resolved.text.section_header,
                                        resolved.text_muted,
                                    ))),
                            )
                            .child(
                                div()
                                    .id("space-ftux-profile-info")
                                    .debug_selector(|| "space-ftux-profile-info".into())
                                    .flex_none()
                                    .size(px(FTUX_ROW_HEIGHT) - resolved.space.lg)
                                    .rounded(resolved.radius.full)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        if this.draft_profile_info_hovered != *hovered {
                                            this.draft_profile_info_hovered = *hovered;
                                            cx.notify();
                                        }
                                    }))
                                    .when(editable, |info| {
                                        info.cursor_pointer()
                                            .hover(|style| {
                                                style.bg(resolved.surface_hover)
                                            })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                |_, _, cx| cx.stop_propagation(),
                                            )
                                    })
                                    .child(crate::icons::icon(
                                        crate::icons::INFO,
                                        resolved.text.sidebar_row,
                                        resolved.text_muted,
                                    )),
                            )
                            // Both popovers hang off the ROW, edge to edge:
                            // they are as wide as the column allows at every
                            // sidebar width, never a fixed width spilling
                            // past it.
                            .when(info_open, |row| row.child(
                                components::menu_surface(&resolved)
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom(px(FTUX_ROW_HEIGHT) + resolved.space.sm)
                                    .p(resolved.space.md)
                                    .text_size(resolved.text.section_header)
                                    .text_color(resolved.text_secondary)
                                    .child(
                                        "Profiles keep browsing data separate. They do not sync between computers.",
                                    ),
                            ))
                            .children((profile_menu_open && !submitting).then(|| {
                                gpui::deferred(
                                    components::menu_surface(&resolved)
                                        .absolute()
                                        .top(px(FTUX_ROW_HEIGHT) + resolved.space.sm)
                                        .left_0()
                                        .right_0()
                                        .p(resolved.space.sm)
                                        .children(profiles.into_iter().map(|profile| {
                                            let chosen = profile.clone();
                                            let selected = profile.key == draft.profile_key;
                                            div()
                                                .id(ElementId::Name(
                                                    format!("space-ftux-profile-{}", profile.key)
                                                        .into(),
                                                ))
                                                .h(px(components::MENU_ROW_HEIGHT))
                                                .px(resolved.space.md)
                                                .gap(resolved.space.md)
                                                .rounded(resolved.radius.sm)
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .hover(|el| el.bg(resolved.surface_hover))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(profile.name),
                                                )
                                                .when(selected, |el| {
                                                    el.child(div().flex_none().child(
                                                        crate::icons::icon(
                                                            crate::icons::CHECK,
                                                            resolved.text.section_header,
                                                            resolved.text_secondary,
                                                        ),
                                                    ))
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.space_draft.borrow_mut().edit(
                                                            |draft| {
                                                                draft.profile_key =
                                                                    chosen.key.clone();
                                                            },
                                                        );
                                                        this.draft_profile_menu_open = false;
                                                        cx.notify();
                                                    }),
                                                )
                                        }))
                                        .child(
                                            div()
                                                .id("space-ftux-new-profile")
                                                .h(px(components::MENU_ROW_HEIGHT))
                                                .px(resolved.space.md)
                                                .border_t_1()
                                                .border_color(resolved.border)
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .hover(|el| el.bg(resolved.surface_hover))
                                                .text_color(resolved.text_secondary)
                                                .child("New Profile…")
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.draft_profile_menu_open = false;
                                                        cx.emit(SidebarEvent::OpenNewProfile);
                                                    }),
                                                ),
                                        ),
                                )
                                .with_priority(1)
                            })),
                    )
                    .child(
                        row("space-ftux-theme")
                            .when(editable, |row| {
                                row.cursor_pointer()
                                    .hover(|style| style.bg(resolved.surface_active))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SidebarEvent::OpenDraftThemePicker)
                                        }),
                                    )
                            })
                            .child(lead_icon(crate::icons::PALETTE))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(resolved.text.sidebar_row)
                                    .text_color(resolved.text_primary)
                                    .child("Choose a Theme"),
                            )
                            // The theme this space will wear, as a swatch of
                            // its own sidebar fill.
                            .child(
                                div()
                                    .flex_none()
                                    .size(resolved.text.space_title)
                                    .rounded(resolved.radius.full)
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(resolved.border_strong)
                                    .relative()
                                    .child(space_fill(&resolved)),
                            ),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .flex_none()
                    .mt(resolved.space.md)
                    .w_full()
                    .text_size(resolved.text.section_header)
                    .text_color(resolved.badge_bg)
                    .child(error)
            }))
            .child(
                div()
                    .debug_selector(|| "space-ftux-spacer".into())
                    .flex_1()
                    .min_h(resolved.space.xl),
            )
            .child(
                components::primary_button(
                    "space-ftux-create",
                    &resolved,
                    interactive && can_submit && !submitting,
                )
                .debug_selector(|| "space-ftux-create".into())
                .flex_none()
                .w_full()
                .h(px(FTUX_ROW_HEIGHT))
                .when(interactive && can_submit && !submitting, |button| {
                    button.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::SubmitSpaceDraft)),
                    )
                })
                .child(if submitting {
                    "Creating…"
                } else {
                    "Create Space"
                }),
            )
            .child(
                div()
                    .id("space-ftux-cancel")
                    .debug_selector(|| "space-ftux-cancel".into())
                    .flex_none()
                    .mt(resolved.space.md)
                    .h(px(FTUX_ROW_HEIGHT) - resolved.space.md)
                    .px(resolved.space.lg)
                    .rounded(resolved.radius.sm)
                    .text_color(if submitting {
                        resolved.text_disabled
                    } else {
                        resolved.text_muted
                    })
                    .when(editable, |button| {
                        button
                            .cursor_pointer()
                            .hover(|style| {
                                style.bg(resolved.surface_hover).text_color(resolved.text_primary)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _, _, cx| {
                                    cx.emit(SidebarEvent::CancelSpaceDraft)
                                }),
                            )
                    })
                    .flex()
                    .items_center()
                    .child("Cancel"),
            );

        div()
            .id("space-ftux")
            .debug_selector(|| "space-ftux".into())
            .size_full()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }
}

impl BrowserFrame {
    pub(crate) fn open_profile_creation(
        &mut self,
        target: ProfileCreationTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.profile_creation.borrow().is_open() {
            return;
        }
        self.close_transient_ui(cx);
        // Native hit-testing outranks GPUI. Empty the host zones in the same
        // deferred FIFO transition that opens the modal, before the sheet-open
        // event can become externally observable.
        drag_regions::push_drag_zones(&self.drag_regions, &self.bridge, Vec::new());
        self.profile_creation.borrow_mut().open(target);
        self.profile_name_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.emit(crate::host_event::HostEvent::ProfileCreationSheetOpened);
        cx.notify();
    }

    pub(crate) fn close_profile_creation(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.profile_creation.borrow_mut().close() {
            return false;
        }
        self.emit(crate::host_event::HostEvent::ProfileCreationSheetClosed);
        cx.notify();
        true
    }

    pub(crate) fn submit_profile_creation(&mut self, cx: &mut Context<Self>) {
        let name = self.profile_name_input.read(cx).value().to_string();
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
        cx.notify();
    }

    pub(crate) fn finish_profile_creation(
        &mut self,
        generation: u64,
        profile_key: Option<String>,
        profile_name: Option<String>,
        error: Option<String>,
        cx: &mut Context<Self>,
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
        cx.notify();
    }

    pub(crate) fn render_rebind_notice(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(notice) = self.rebind_notice.clone() else {
            return gpui::Empty.into_any_element();
        };
        let theme = self.theme.clone();
        div()
            .id("profile-rebind-notice")
            .absolute()
            .top(theme.metrics.top_bar_height + theme.space.xl)
            .right(theme.space.lg)
            .max_w(theme.space.xl * 22.0)
            .px(theme.space.lg)
            .py(theme.space.md)
            .rounded(theme.radius.lg)
            .bg(theme.palette_bg)
            .border_1()
            .border_color(theme.border_strong)
            .text_size(theme.text.sidebar_row)
            .text_color(theme.text_primary)
            .cursor_pointer()
            .hover(|style| style.bg(theme.surface_hover))
            .active(|style| style.bg(theme.surface_active))
            .child(notice)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.rebind_notice = None;
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    pub(crate) fn render_profile_creation_sheet(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let controller = self.profile_creation.borrow();
        if !controller.is_open() {
            return gpui::Empty.into_any_element();
        }
        let creating = controller.is_creating();
        let error = controller.error().map(str::to_string);
        drop(controller);
        let name_empty = self.profile_name_input.read(cx).value().trim().is_empty();
        let theme = self.theme.clone();
        div()
            .id("profile-creation-sheet-layer")
            .absolute()
            // The nested profile command modalizes the ENTIRE owning draft.
            // No draft edit/submit hit target remains reachable underneath.
            .inset_0()
            .bg(theme.overlay)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("profile-creation-sheet")
                    .w(theme.space.xl * 24.0)
                    .p(theme.space.xl + theme.space.md)
                    .rounded(theme.radius.lg)
                    .bg(theme.palette_bg)
                    .shadow(theme.panel_shadow())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(theme.text.greeting)
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme.text_primary)
                            .child("Create a Profile"),
                    )
                    .child(
                        div()
                            .mt(theme.space.md)
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_muted)
                            .child(
                                "Profiles keep browsing data separate. They do not sync between computers.",
                            ),
                    )
                    .child(
                        div()
                            .id("profile-creation-name")
                            .mt(theme.space.lg * 2.0)
                            .h(px(FTUX_ROW_HEIGHT))
                            .px(theme.space.lg)
                            .rounded(theme.radius.sm)
                            .bg(theme.surface_active)
                            .text_color(theme.text_primary)
                            .flex()
                            .items_center()
                            .when(!creating, |field| {
                                field
                                    .cursor_text()
                                    .hover(|style| style.bg(theme.surface_hover))
                            })
                            .child(crate::components::caret_follows_text())
                            .child(
                                Input::new(&self.profile_name_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .disabled(creating)
                                    .text_size(theme.text.sidebar_row)
                                    .text_color(theme.text_primary)
                                    .w_full(),
                            ),
                    )
                    .children(error.map(|error| {
                        div()
                            .mt(theme.space.md)
                            .text_size(theme.text.section_header)
                            .text_color(theme.badge_bg)
                            .child(error)
                    }))
                    .child(
                        div()
                            .mt(theme.space.lg * 2.0)
                            .flex()
                            .justify_end()
                            .gap(theme.space.md)
                            .child(
                                div()
                                    .id("profile-creation-cancel")
                                    .h(px(FTUX_ROW_HEIGHT))
                                    .px(theme.space.lg)
                                    .rounded(theme.radius.sm)
                                    .text_color(if creating {
                                        theme.text_disabled
                                    } else {
                                        theme.text_muted
                                    })
                                    .flex()
                                    .items_center()
                                    .when(!creating, |button| {
                                        button
                                            .cursor_pointer()
                                            .hover(|style| style.bg(theme.surface_hover))
                                            .active(|style| style.bg(theme.surface_active))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.close_profile_creation(cx);
                                                }),
                                            )
                                    })
                                    .child("Cancel"),
                            )
                            .child(
                                components::primary_button(
                                    "profile-creation-submit",
                                    &theme,
                                    !creating && !name_empty,
                                )
                                    .h(px(FTUX_ROW_HEIGHT))
                                    .px(theme.space.xl)
                                    .when(!creating && !name_empty, |button| {
                                        button.on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.submit_profile_creation(cx);
                                            }),
                                        )
                                    })
                                    .child(if creating {
                                        "Creating…"
                                    } else {
                                        "Create Profile"
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn open_space_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.space_draft.borrow().is_presented() {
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
        self.close_transient_ui(cx);
        self.close_palette(cx);
        self.history_panel
            .update(cx, |panel, cx| panel.force_close(cx));
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.force_close_library_for_space_draft(cx)
        });
        self.close_icon_picker(cx);
        self.theme_picker
            .update(cx, |picker, cx| picker.force_close(cx));
        // Acquire the command's layout effect before opening its controller:
        // the draft is never logically open while its owning surface can still
        // be collapsed, auto-hidden, or hidden by HTML5 fullscreen.
        {
            let mut state = self.state.borrow_mut();
            state.begin_space_draft_layout();
        }
        drag_regions::push_drag_zones(&self.drag_regions, &self.bridge, Vec::new());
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
        self.space_name_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.emit(crate::host_event::HostEvent::SpaceDraftOpened { generation });
        cx.notify();
    }

    pub(crate) fn discard_space_draft(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.space_draft.borrow().is_open() {
            return false;
        }
        self.close_space_draft_children(cx);
        let discarded = self.begin_space_draft_exit(false);
        cx.notify();
        discarded
    }

    fn close_space_draft_children(&mut self, cx: &mut Context<Self>) {
        // Child overlays are part of the draft lifecycle and cannot survive
        // the command they edit.
        self.state.borrow_mut().take_icon_picker();
        self.theme_picker
            .update(cx, |picker, cx| picker.close_for_draft(cx));
        if self.profile_creation.borrow().targets_draft() {
            self.close_profile_creation(cx);
        }
        self.sidebar.update(cx, |sidebar, cx| {
            if sidebar.draft_profile_menu_open {
                sidebar.draft_profile_menu_open = false;
                cx.notify();
            }
        });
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

    pub(crate) fn request_space_switch(
        &mut self,
        target: uuid::Uuid,
        cx: Option<&mut Context<Self>>,
    ) {
        let selects_current = self.state.borrow().active_space_id == Some(target);
        if let Some(cx) = cx {
            if self.space_draft.borrow().is_open() {
                self.close_space_draft_children(cx);
                self.begin_space_draft_exit(!selects_current);
                cx.notify();
            } else if selects_current && self.space_draft.borrow().is_presented() {
                self.state.borrow_mut().space_slide = Some(crate::state::SpaceSlide::new(
                    -1.0,
                    crate::state::SpaceSlideSurface::Draft,
                    crate::state::SpaceSlideSurface::Space,
                ));
                cx.notify();
            }
        } else {
            // Wheel-silence swipe completion runs from AnimClock without a
            // Context. Draft profile sheets cannot survive the gateway even
            // on that path; their next late callback is generation-stale.
            let closes_profile_sheet = self.profile_creation.borrow().targets_draft();
            if closes_profile_sheet && self.profile_creation.borrow_mut().close() {
                self.emit(crate::host_event::HostEvent::ProfileCreationSheetClosed);
            }
            self.state.borrow_mut().take_icon_picker();
            self.begin_space_draft_exit(!selects_current);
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

    pub(crate) fn submit_space_draft(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();
    }

    pub(crate) fn finish_space_draft(
        &mut self,
        generation: u64,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let success = error.is_none();
        if self.space_draft.borrow_mut().finish(generation, error) {
            if success {
                // The committed active-space push owns the exit direction and
                // starts the one Draft→destination slide. Keep the immutable
                // submitted snapshot presented if that push is still queued.
                self.emit(crate::host_event::HostEvent::SpaceDraftClosed);
            }
            cx.notify();
        }
    }

    pub(crate) fn on_active_space_pushed(
        &mut self,
        old_id: Option<uuid::Uuid>,
        new_id: uuid::Uuid,
        cx: &mut Context<Self>,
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
                self.close_space_draft_children(cx);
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
            cx.notify();
        }
    }

    pub(crate) fn on_space_selection_request_result(
        &mut self,
        target: uuid::Uuid,
        outcome: SpaceSelectionRequestOutcome,
        cx: &mut Context<Self>,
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
                    cx.notify();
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
                cx.notify();
            }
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
        assert_eq!(draft_profile_name(&renamed, &draft.profile_key), "Work");
        assert_eq!(draft_profile_name(&[], &draft.profile_key), "Default");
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
    fn production_ftux_has_no_literal_pixels_or_raw_colors() {
        let source = include_str!("space_ftux.rs");
        let production = source
            .split_once("\n#[cfg(test)]")
            .map(|(production, _)| production)
            .expect("the FTUX test module remains the source boundary");

        for (offset, _) in production.match_indices("px(") {
            let argument = production[offset + "px(".len()..].trim_start();
            let starts_numeric_literal = argument
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_digit() || first == '-' || first == '.');
            assert!(
                !starts_numeric_literal,
                "literal px() argument at source byte {offset}: {argument}"
            );
        }
        assert!(
            !production.contains(".rounded(px("),
            "FTUX radii must come from theme.radius"
        );
        assert!(
            !production.contains("gpui::hsla("),
            "FTUX colors must come from resolved theme tokens"
        );
    }

    #[test]
    fn both_ftux_primaries_share_the_app_button_treatment() {
        let source = include_str!("space_ftux.rs");
        let production = source
            .split_once("\n#[cfg(test)]")
            .map(|(production, _)| production)
            .expect("the FTUX test module remains the source boundary");
        assert_eq!(
            production.matches("components::primary_button(").count(),
            2,
            "Create Space and Create Profile must share one component"
        );
        assert!(!production.contains("resolved.on_accent.opacity("));
    }

    #[test]
    fn every_ftux_interaction_region_keeps_a_hover_treatment() {
        let source = include_str!("space_ftux.rs");
        let production = source
            .split_once("\n#[cfg(test)]")
            .map(|(production, _)| production)
            .expect("the FTUX test module remains the source boundary");
        let section = |start: &str, end: &str| {
            let tail = production
                .split_once(start)
                .unwrap_or_else(|| panic!("missing FTUX interaction marker {start}"))
                .1;
            tail.split_once(end)
                .unwrap_or_else(|| panic!("missing FTUX section end {end}"))
                .0
        };
        for (name, region, minimum_hovers) in [
            (
                "name row and icon",
                section("row(\"space-ftux-name\")", "row(\"space-ftux-profile\")"),
                2,
            ),
            (
                "profile row, menu, and info",
                section("row(\"space-ftux-profile\")", "row(\"space-ftux-theme\")"),
                4,
            ),
            (
                "theme row",
                section("row(\"space-ftux-theme\")", ".children(error.map"),
                1,
            ),
            (
                "draft cancel",
                section(".id(\"space-ftux-cancel\")", ".into_any_element()"),
                1,
            ),
            (
                "rebind notice",
                section(".id(\"profile-rebind-notice\")", ".into_any_element()"),
                1,
            ),
            (
                "profile text field",
                section(".id(\"profile-creation-name\")", ".children(error.map"),
                1,
            ),
            (
                "profile cancel",
                section(
                    ".id(\"profile-creation-cancel\")",
                    "components::primary_button(",
                ),
                1,
            ),
        ] {
            assert!(
                region.matches(".hover(").count() >= minimum_hovers,
                "{name} lost its hover treatment"
            );
        }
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
        let mut controller = ProfileCreationController::default();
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
        let mut controller = ProfileCreationController::default();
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
        let mut controller = ProfileCreationController::default();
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
        let mut profile_creation = ProfileCreationController::default();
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
        let mut profile_creation = ProfileCreationController::default();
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

/// The draft column at the production boundary: the real frame in a test
/// window, the draft opened through its one gateway, the sidebar resized
/// through the resize drag. Every part must reflow to the new width and keep
/// its own size: a squished row or a part spilling past the column edge is
/// the bug this guards.
#[cfg(test)]
mod draft_layout_tests {
    use super::super::test_window::{mount, tick, with_frame};
    use super::FTUX_ROW_HEIGHT;
    use crate::state::{BROWSER, ProfileOption, WindowState};
    use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Top to bottom: each part must sit wholly below the one before it.
    const STACK: [&str; 9] = [
        "space-ftux-illustration",
        "space-ftux-title",
        "space-ftux-subtitle",
        "space-ftux-name",
        "space-ftux-profile",
        "space-ftux-theme",
        "space-ftux-spacer",
        "space-ftux-create",
        "space-ftux-cancel",
    ];
    const ROWS: [&str; 4] = [
        "space-ftux-name",
        "space-ftux-profile",
        "space-ftux-theme",
        "space-ftux-create",
    ];

    fn bounds(cx: &mut VisualTestContext, part: &'static str) -> Bounds<Pixels> {
        cx.debug_bounds(part)
            .unwrap_or_else(|| panic!("{part} was not painted"))
    }

    fn open_draft(
        cx: &mut TestAppContext,
    ) -> (&mut VisualTestContext, Rc<RefCell<WindowState>>) {
        let (cx, state) = mount(cx, |_| {});
        BROWSER.with(|browser| {
            let mut browser = browser.borrow_mut();
            browser.profiles = vec![ProfileOption {
                key: "Default".into(),
                name: "A profile name long enough to need truncating".into(),
            }];
            browser.default_profile_key = "Default".into();
        });
        // The draft's entry slide is presentation; land it at once.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        with_frame(cx, |frame, window, cx| frame.open_space_draft(window, cx));
        (cx, state)
    }

    fn resize_sidebar(cx: &mut VisualTestContext, width: f32) {
        with_frame(cx, move |frame, _, cx| {
            frame.begin_sidebar_resize(cx);
            frame.update_sidebar_resize(px(width), cx);
        });
        tick(cx);
    }

    fn assert_reflowed(cx: &mut VisualTestContext, state: &RefCell<WindowState>, width: f32) {
        let column = bounds(cx, "space-ftux");
        assert!(
            (f32::from(column.size.width) - width).abs() < 0.5,
            "the draft column is {:?} wide in a {width}px sidebar",
            column.size.width
        );
        // The sidebar's clip and the page beside it follow the resize too:
        // the column starts at the window edge, wholly shown.
        assert_eq!(
            state.borrow().effective_sidebar_width(),
            px(width),
            "the sidebar clip / page placement kept a stale width"
        );
        assert!(
            f32::from(column.left()).abs() < 0.5,
            "the draft column starts at {:?}, not the window edge, in a {width}px sidebar",
            column.left()
        );
        for row in ROWS {
            let b = bounds(cx, row);
            assert!(
                (f32::from(b.size.height) - FTUX_ROW_HEIGHT).abs() < 0.5,
                "{row} is squished to {:?} at {width}px",
                b.size.height
            );
            assert!(
                b.left() >= column.left() && b.right() <= column.right(),
                "{row} {b:?} spills out of the column {column:?} at {width}px"
            );
        }
        let profile = bounds(cx, "space-ftux-profile");
        for part in ["space-ftux-profile-picker", "space-ftux-profile-info"] {
            let b = bounds(cx, part);
            assert!(
                b.left() >= profile.left() && b.right() <= profile.right(),
                "{part} {b:?} spills out of the profile row {profile:?} at {width}px"
            );
            assert!(
                f32::from(b.size.width) > 0.0,
                "{part} is squished to nothing at {width}px"
            );
        }
        let illustration = bounds(cx, "space-ftux-illustration");
        let space = crate::theme::Theme::default_dark().space;
        assert!(
            (f32::from(illustration.size.height) - f32::from(space.xl * 3.0 + space.md)).abs()
                < 0.5,
            "the illustration is squished to {:?} at {width}px",
            illustration.size.height
        );
        for pair in STACK.windows(2) {
            let (above, below) = (bounds(cx, pair[0]), bounds(cx, pair[1]));
            assert!(
                above.bottom() <= below.top() + px(0.5),
                "{} {above:?} overlaps {} {below:?} at {width}px",
                pair[0],
                pair[1]
            );
        }
    }

    #[gpui::test]
    fn the_draft_reflows_across_the_whole_resize_range(cx: &mut TestAppContext) {
        let (cx, state) = open_draft(cx);
        for width in [420.0, 160.0, 280.0] {
            resize_sidebar(cx, width);
            assert_reflowed(cx, &state, width);
        }
    }

    #[gpui::test]
    fn a_short_window_scrolls_the_draft_instead_of_squishing_it(cx: &mut TestAppContext) {
        let (cx, state) = open_draft(cx);
        cx.simulate_resize(size(px(1400.0), px(420.0)));
        for width in [160.0, 420.0] {
            resize_sidebar(cx, width);
            assert_reflowed(cx, &state, width);
        }
    }
}
