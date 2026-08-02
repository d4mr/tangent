//! Spaces rail and space icon picker.
//!
//! Split by the E5a entity conversion: the RAIL (space dots + downloads
//! flank + '+') renders inside [`SidebarView`]; the icon picker is a
//! root-level overlay and stays `impl BrowserFrame`. Space SWITCHING by
//! gesture lives in frame/swipe.rs (the continuous swipe machine replaced
//! the old discrete `switch_space_relative` trigger).

use super::*;
use crate::host_event::HostEvent;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement;

const RAIL_ITEM_FULL: f32 = 28.0;
const RAIL_ITEM_TIGHT: f32 = 18.0;
const RAIL_GLYPH_FULL: f32 = 17.0;
const RAIL_GLYPH_TIGHT: f32 = 12.0;
const RAIL_DOT_SIZE: f32 = 5.0;
const RAIL_MORPH_MS: f32 = 150.0;
const RAIL_EMOJI_WASH_ALPHA: f32 = 0.07;

#[derive(Clone, Copy, Debug, PartialEq)]
enum RailTier {
    Roomy,
    Tight { pressure: f32 },
    Cramped,
}

#[derive(Clone, Copy, Debug)]
struct RailLayout {
    tier: RailTier,
    item_extent: f32,
    gap: f32,
    glyph_extent: f32,
    run_width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RailEntryKey {
    Space(uuid::Uuid),
    Draft,
}

#[derive(Debug, Default)]
pub(super) struct RailRevealState {
    hovered: Option<RailEntryKey>,
    from: Option<uuid::Uuid>,
    to: Option<uuid::Uuid>,
    seeded: bool,
}

fn lerp_metric(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t.clamp(0.0, 1.0)
}

/// Pure rail fit model. Tier 2 is one continuous line from today's geometry
/// to the compact geometry; tier 3 gives every entry an equal share of the
/// complete center run so dots never bunch toward the middle.
fn rail_layout(
    available_width: f32,
    entry_count: usize,
    full_gap: f32,
    tight_gap: f32,
) -> RailLayout {
    if entry_count == 0 {
        return RailLayout {
            tier: RailTier::Roomy,
            item_extent: RAIL_ITEM_FULL,
            gap: full_gap,
            glyph_extent: RAIL_GLYPH_FULL,
            run_width: 0.0,
        };
    }

    let available_width = available_width.max(0.0);
    let count = entry_count as f32;
    let gaps = entry_count.saturating_sub(1) as f32;
    let roomy_width = count * RAIL_ITEM_FULL + gaps * full_gap;
    let tight_width = count * RAIL_ITEM_TIGHT + gaps * tight_gap;

    if available_width >= roomy_width {
        return RailLayout {
            tier: RailTier::Roomy,
            item_extent: RAIL_ITEM_FULL,
            gap: full_gap,
            glyph_extent: RAIL_GLYPH_FULL,
            run_width: roomy_width,
        };
    }
    if available_width >= tight_width {
        let pressure =
            ((roomy_width - available_width) / (roomy_width - tight_width)).clamp(0.0, 1.0);
        let item_extent = lerp_metric(RAIL_ITEM_FULL, RAIL_ITEM_TIGHT, pressure);
        let gap = lerp_metric(full_gap, tight_gap, pressure);
        return RailLayout {
            tier: RailTier::Tight { pressure },
            item_extent,
            gap,
            glyph_extent: lerp_metric(RAIL_GLYPH_FULL, RAIL_GLYPH_TIGHT, pressure),
            run_width: count * item_extent + gaps * gap,
        };
    }

    RailLayout {
        tier: RailTier::Cramped,
        item_extent: available_width / count,
        gap: 0.0,
        glyph_extent: RAIL_GLYPH_TIGHT,
        run_width: available_width,
    }
}

fn rail_center_available(sidebar_width: f32, horizontal_padding: f32) -> f32 {
    // Equal left/right flank reservations preserve the dead-center anchor
    // while keeping Downloads and New Space out of the center run.
    (sidebar_width - horizontal_padding * 2.0 - RAIL_ITEM_FULL * 2.0).max(0.0)
}

fn cramped_revealed_space(
    entries: &[RailEntryKey],
    active_space_id: Option<uuid::Uuid>,
    hovered: Option<RailEntryKey>,
) -> Option<uuid::Uuid> {
    let navigable = |id| entries.contains(&RailEntryKey::Space(id));
    match hovered {
        Some(RailEntryKey::Space(id)) if navigable(id) => Some(id),
        // The draft is display-only: it can occupy a slot, but never wins
        // the navigable reveal target.
        Some(RailEntryKey::Draft) | None | Some(RailEntryKey::Space(_)) => {
            active_space_id.filter(|id| navigable(*id))
        }
    }
}

/// Every rail entry carries the slightest shade of its OWN space's theme, at
/// an emphasis that follows the dot↔icon morph.
///
/// This is a ROLE LOOKUP, not a derivation. It used to build the tint here —
/// the frame's ink lightness, the seed's hue, and a private chroma cap plus
/// gamut headroom invented at this call site — which is exactly the kind of
/// one-off the identity ramp exists to abolish: those two constants were a
/// local opinion about vividness that no other identity mark in the product
/// shared or could see. The ramp answers the same question once per theme
/// ([`crate::theme::IdentityRamp`]), and every small identity mark asks it.
///
/// The role is resolved against the FRAME's surface lightness, not the
/// entry's own appearance: these marks sit on the shared rail, so they must
/// read against the surface they are painted on rather than against the space
/// they name.
fn rail_entry_tint(
    space_theme: &crate::theme::SpaceTheme,
    frame_theme: &Theme,
    prominence: f32,
) -> gpui::Hsla {
    let (seed, s) = space_theme.manifold_seed();
    crate::theme::IdentityRamp::resolve(seed, s).mark_at(frame_theme.surface_l(), prominence)
}

/// The colour a rail mark actually paints.
///
/// Two independent things are being said, and they are carried by two
/// independent channels so that neither can eat the other:
///
/// - **Emphasis** (which space is active) is LIGHTNESS, taken from the ink
///   ramp: muted at rest, primary when active. The ramp is contrast-managed
///   per theme, so the active mark separates by the same amount on a light
///   frame as on a dark one.
/// - **Identity** (which space this is) is HUE, and it appears only while the
///   entry is hovered. The rail is a persistent strip
///   of a dozen marks; every one carrying its own space's hue at rest is a
///   permanent smear of unrelated colour nobody is reading, and the question
///   it answers only gets asked when the pointer is on it.
///
/// The first version of this took the identity tint and zeroed its chroma.
/// That looked right in isolation and was wrong: [`rail_entry_tint`] spends
/// much of its emphasis budget ON chroma, so removing chroma removed most of
/// the active/inactive difference too -- badly enough on a light frame that
/// the active space stopped being identifiable. Emphasis has to come from a
/// channel hover does not touch.
fn rail_entry_mark(
    space_theme: &crate::theme::SpaceTheme,
    frame_theme: &Theme,
    prominence: f32,
    hovered: bool,
) -> gpui::Hsla {
    let prominence = prominence.clamp(0.0, 1.0);
    let rest = crate::oklch::Oklch::from_hsla(frame_theme.text_muted);
    let active = crate::oklch::Oklch::from_hsla(frame_theme.text_primary);
    let l = rest.l + (active.l - rest.l) * prominence;
    let (c, h_deg) = if hovered {
        let tint =
            crate::oklch::Oklch::from_hsla(rail_entry_tint(space_theme, frame_theme, prominence));
        // Cap the hue's chroma at what this LIGHTNESS can actually hold. The
        // ramp chose its chroma for its own lightness; re-hanging it at the
        // ink ramp's lightness can leave sRGB, and the clip back into gamut
        // comes out of lightness -- which would make hover shift emphasis by
        // the back door, the one thing this must not do.
        (tint.c.min(crate::oklch::c_max(l, tint.h_deg)), tint.h_deg)
    } else {
        (0.0, 0.0)
    };
    crate::oklch::Oklch { l, c, h_deg }.to_hsla()
}

fn rail_icon(
    icon: &str,
    extent: f32,
    color: gpui::Hsla,
    activity: f32,
    radius: gpui::Pixels,
) -> gpui::AnyElement {
    let extent = extent.max(0.0);
    let emoji_text = extent * (14.0 / RAIL_GLYPH_FULL);
    let emoji_sprite = extent * (11.0 / RAIL_GLYPH_FULL);
    match crate::space_icon::parse(icon) {
        crate::space_icon::SpaceIconValue::Phosphor(glyph) => {
            crate::icons::space_icon(glyph, px(extent), color).into_any_element()
        }
        crate::space_icon::SpaceIconValue::Emoji(emoji) if activity >= 1.0 => div()
            .size(px(extent))
            .rounded(radius)
            .bg(color.alpha(RAIL_EMOJI_WASH_ALPHA))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(emoji_text))
            .child(emoji.to_string())
            .into_any_element(),
        crate::space_icon::SpaceIconValue::Emoji(emoji) if activity <= 0.0 => div()
            .size(px(extent))
            .rounded(radius)
            .bg(color.alpha(RAIL_EMOJI_WASH_ALPHA))
            .flex()
            .items_center()
            .justify_center()
            .child(components::mono_emoji(
                emoji.to_string().into(),
                px(emoji_sprite),
                px(emoji_text),
                0.55,
            ))
            .into_any_element(),
        crate::space_icon::SpaceIconValue::Emoji(emoji) => div()
            .relative()
            .size(px(extent))
            .rounded(radius)
            .bg(color.alpha(RAIL_EMOJI_WASH_ALPHA))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(components::mono_emoji(
                        emoji.to_string().into(),
                        px(emoji_sprite),
                        px(emoji_text),
                        0.55 * (1.0 - activity),
                    )),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(emoji_text))
                    .opacity(activity)
                    .child(emoji.to_string()),
            )
            .into_any_element(),
        crate::space_icon::SpaceIconValue::Empty => div().size(px(extent)).into_any_element(),
    }
}

fn rail_entry_visual(
    icon: &str,
    layout: RailLayout,
    icon_progress: f32,
    tint: gpui::Hsla,
    activity: f32,
    radius: gpui::Pixels,
) -> gpui::AnyElement {
    let icon_progress = icon_progress.clamp(0.0, 1.0);
    let dot_extent = RAIL_DOT_SIZE.min(layout.glyph_extent);
    let morph_extent = lerp_metric(dot_extent, layout.glyph_extent, icon_progress);
    div()
        .relative()
        .size(px(layout.glyph_extent))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(1.0 - icon_progress)
                .child(div().size(px(morph_extent)).rounded(radius).bg(tint)),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(icon_progress)
                .child(rail_icon(icon, morph_extent, tint, activity, radius)),
        )
        .into_any_element()
}

impl BrowserFrame {
    pub fn open_icon_picker(
        &mut self,
        target: crate::state::IconPickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_transient_ui(cx);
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
                .find(|row| row.is_folder && &row.key == folder_id)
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
        state.icon_picker_target = Some(target);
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
        self.reset_icon_picker_search(window, cx);
        cx.notify();
    }

    pub(super) fn close_icon_picker(&mut self, cx: &mut Context<Self>) {
        let target = self.state.borrow_mut().icon_picker_target.take();
        self.state.borrow_mut().icon_picker_query.clear();
        if let Some(target) = target {
            if target != crate::state::IconPickerTarget::Draft {
                self.emit(HostEvent::RenameEnded);
            }
            cx.notify();
        }
    }

    pub(super) fn choose_icon(&mut self, value: &str, cx: &mut Context<Self>) {
        let target = self.state.borrow().icon_picker_target.clone();
        match target {
            Some(crate::state::IconPickerTarget::Space(space_id)) => {
                self.emit(HostEvent::SpaceIconChanged {
                    space_id: space_id.to_string(),
                    value: value.to_string(),
                });
            }
            Some(crate::state::IconPickerTarget::SavedFolder(folder_id)) => {
                self.emit(HostEvent::SavedFolderIconChanged {
                    folder_id: folder_id.uuid().to_string(),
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
        self.close_icon_picker(cx);
    }

    fn reset_icon_picker_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.state.borrow().icon_picker_tab;
        let placeholder = match tab {
            crate::state::IconPickerTab::Icons => "Search 1,500+ icons…",
            crate::state::IconPickerTab::Emoji => "Search every emoji…",
        };
        self.icon_picker_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }

    fn set_icon_picker_tab(
        &mut self,
        tab: crate::state::IconPickerTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            state.icon_picker_tab = tab;
            state.icon_picker_query.clear();
        }
        self.reset_icon_picker_search(window, cx);
        cx.notify();
    }

    pub(super) fn handle_icon_picker_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.close_icon_picker(cx),
            "tab" => {
                let tab = match self.state.borrow().icon_picker_tab {
                    crate::state::IconPickerTab::Icons => crate::state::IconPickerTab::Emoji,
                    crate::state::IconPickerTab::Emoji => crate::state::IconPickerTab::Icons,
                };
                self.set_icon_picker_tab(tab, window, cx);
            }
            // InputState owns text editing and Enter submission.
            _ => {}
        }
    }
}

impl SidebarView {
    fn set_space_rail_hover(
        &mut self,
        space_id: uuid::Uuid,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let next = if hovered {
            Some(RailEntryKey::Space(space_id))
        } else if self.rail_reveal.hovered == Some(RailEntryKey::Space(space_id)) {
            None
        } else {
            self.rail_reveal.hovered
        };
        if self.rail_reveal.hovered != next {
            self.rail_reveal.hovered = next;
            cx.notify();
        }
    }

    pub(super) fn sync_space_rail_reveal(
        &mut self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        draft_presented: bool,
        sidebar_width: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) {
        let mut entries: Vec<RailEntryKey> = spaces
            .iter()
            .map(|space| RailEntryKey::Space(space.id))
            .collect();
        if draft_presented {
            entries.push(RailEntryKey::Draft);
        }
        let layout = rail_layout(
            rail_center_available(sidebar_width, f32::from(theme.space.md)),
            entries.len(),
            f32::from(theme.space.sm),
            f32::from(theme.space.xs),
        );
        let active = cramped_revealed_space(&entries, active_space_id, None);

        if layout.tier != RailTier::Cramped {
            self.rail_reveal.from = active;
            self.rail_reveal.to = active;
            self.rail_reveal.seeded = true;
            self.rail_morph_clock.stop();
            return;
        }

        let desired = cramped_revealed_space(&entries, active_space_id, self.rail_reveal.hovered);
        if !self.rail_reveal.seeded {
            self.rail_reveal.from = desired;
            self.rail_reveal.to = desired;
            self.rail_reveal.seeded = true;
            self.rail_morph_clock.stop();
            return;
        }

        if self.rail_morph_clock.progress(RAIL_MORPH_MS) >= 1.0 {
            self.rail_reveal.from = self.rail_reveal.to;
            self.rail_morph_clock.stop();
        }
        if desired != self.rail_reveal.to {
            // A quick pointer reversal inherits the visually dominant end of
            // the in-flight exchange; the new pair still shares one clock.
            let outgoing = if self.rail_morph_clock.progress(RAIL_MORPH_MS) < 0.5 {
                self.rail_reveal.from
            } else {
                self.rail_reveal.to
            };
            self.rail_reveal.from = outgoing;
            self.rail_reveal.to = desired;
            self.rail_morph_clock.start(cx, |view| {
                view.rail_morph_clock.progress(RAIL_MORPH_MS) < 1.0
            });
        } else if self.rail_reveal.from != self.rail_reveal.to {
            self.rail_morph_clock.ensure_running(cx, |view| {
                view.rail_morph_clock.progress(RAIL_MORPH_MS) < 1.0
            });
        }
    }

    pub(super) fn render_media_chip(
        &self,
        media: &crate::state::MediaStatus,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let (profile_key, media_uuid) = media.key.host_parts();
        let profile_key = profile_key.to_string();
        let tab_id = media_uuid.to_string();
        let image = media.artwork_png.as_ref().map(|png| self.cached_image(png));
        let control_button = |id: String,
                              glyph: &'static str,
                              control: &'static str,
                              enabled: bool,
                              cx: &mut Context<Self>| {
            let tab_id = tab_id.clone();
            let profile_key = profile_key.clone();
            let mut button = div()
                .id(ElementId::Name(id.into()))
                .flex()
                .items_center()
                .justify_center()
                .size(px(22.0))
                .rounded(theme.radius.sm)
                .child(crate::icons::icon(
                    glyph,
                    px(12.0),
                    if enabled {
                        theme.text_secondary
                    } else {
                        theme.text_muted.alpha(0.32)
                    },
                ));
            if enabled {
                button = button
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.bridge.emit(HostEvent::MediaControl {
                                profile_key: profile_key.clone(),
                                tab_id: tab_id.clone(),
                                control,
                            });
                        }),
                    );
            }
            button
        };

        div()
            .h(px(super::sidebar::MEDIA_CHIP_HEIGHT))
            .px(theme.space.xs)
            .pb(theme.space.xs)
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .h(px(36.0))
                    .px(theme.space.sm)
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .rounded(theme.radius.md)
                    .bg(theme.surface_active)
                    .child(
                        div()
                            .id("media-tab-select")
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(25.0))
                            .rounded(theme.radius.sm)
                            .overflow_hidden()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let profile_key = profile_key.clone();
                                    let tab_id = tab_id.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.bridge.emit(HostEvent::MediaTabSelected {
                                            profile_key: profile_key.clone(),
                                            tab_id: tab_id.clone(),
                                        });
                                    }
                                }),
                            )
                            .child(if let Some(image) = image {
                                img(image).size(px(25.0)).into_any_element()
                            } else {
                                crate::icons::icon(
                                    crate::icons::VOLUME_2,
                                    px(14.0),
                                    theme.text_secondary,
                                )
                                .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_secondary)
                            .child(if media.title.is_empty() {
                                "Playing media".to_string()
                            } else {
                                media.title.clone()
                            }),
                    )
                    .children(media.can_previous.then(|| {
                        control_button(
                            format!("media-prev-{media_uuid}"),
                            crate::icons::SKIP_BACK,
                            "previous",
                            true,
                            cx,
                        )
                    }))
                    .child(control_button(
                        format!("media-play-{media_uuid}"),
                        if media.playing {
                            crate::icons::PAUSE
                        } else {
                            crate::icons::PLAY
                        },
                        if media.playing { "pause" } else { "play" },
                        true,
                        cx,
                    ))
                    .children(media.can_next.then(|| {
                        control_button(
                            format!("media-next-{media_uuid}"),
                            crate::icons::SKIP_FORWARD,
                            "next",
                            true,
                            cx,
                        )
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_spaces_rail(
        &self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let draft = self.space_draft.borrow().presentation();
        let draft_presented = draft.is_some();
        let entry_count = spaces.len() + usize::from(draft_presented);
        let sidebar_width = f32::from(self.state.borrow().sidebar_width);
        let layout = rail_layout(
            rail_center_available(sidebar_width, f32::from(theme.space.md)),
            entry_count,
            f32::from(theme.space.sm),
            f32::from(theme.space.xs),
        );
        let morph_eased = eased_out_cubic(self.rail_morph_clock.progress(RAIL_MORPH_MS));
        // Which entry the pointer is on, recorded by each entry's own
        // `on_hover` (see `set_space_rail_hover`). Identity colour is a hover
        // reveal, so the mark colour reads it -- a `group_hover` style could
        // not, because the colour is chosen in Rust from the space's theme.
        let rail_hovered = match self.rail_reveal.hovered {
            Some(RailEntryKey::Space(space_id)) => Some(space_id),
            Some(RailEntryKey::Draft) | None => None,
        };
        let icon_progress = |space_id: uuid::Uuid| match layout.tier {
            RailTier::Roomy | RailTier::Tight { .. } => 1.0,
            RailTier::Cramped if self.rail_reveal.from == self.rail_reveal.to => {
                f32::from(self.rail_reveal.to == Some(space_id))
            }
            RailTier::Cramped if self.rail_reveal.from == Some(space_id) => 1.0 - morph_eased,
            RailTier::Cramped if self.rail_reveal.to == Some(space_id) => morph_eased,
            RailTier::Cramped => 0.0,
        };
        // Swipe-blended activity (T5): while a swipe is live the anchor's
        // indicator carries 1-|p| and the sign-direction rail neighbor |p|,
        // so the rail's "active" brightness crosses over in lockstep with
        // the sheet; steady state falls back to the plain binary. Snapshot
        // under a scoped borrow — the cell is the root machine's.
        let (swipe_anchor, swipe_neighbor, swipe_p): (Option<uuid::Uuid>, Option<uuid::Uuid>, f32) = {
            let cell = self.swipe_ui.borrow();
            match cell.as_ref() {
                Some(swipe) => {
                    let p = swipe.display_progress();
                    let neighbor = spaces
                        .iter()
                        .position(|space| space.id == swipe.anchor)
                        .and_then(|pos| {
                            if p >= 0.0 {
                                spaces.get(pos + 1)
                            } else {
                                pos.checked_sub(1).and_then(|i| spaces.get(i))
                            }
                        })
                        .map(|space| space.id);
                    (Some(swipe.anchor), neighbor, p)
                }
                None => (None, None, 0.0),
            }
        };
        div()
            .flex()
            .items_center()
            .h(px(super::sidebar::SPACES_RAIL_HEIGHT))
            .py(theme.space.sm)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_start()
                    .children(self.render_downloads_control(cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(layout.run_width))
                    .gap(px(layout.gap))
                    .children(spaces.iter().map(|space| {
                        let is_active = Some(space.id) == active_space_id;
                        // How "active" this space's indicator renders, 0..1. Binary
                        // at rest; during a swipe the anchor and the incoming
                        // neighbor share it linearly in |progress| (the crossfade
                        // below), everyone else is fully at rest.
                        let activity: f32 = match swipe_anchor {
                            Some(anchor) => {
                                if space.id == anchor {
                                    1.0 - swipe_p.abs()
                                } else if Some(space.id) == swipe_neighbor {
                                    swipe_p.abs()
                                } else {
                                    0.0
                                }
                            }
                            None => {
                                if is_active {
                                    1.0
                                } else {
                                    0.0
                                }
                            }
                        };
                        let space_id_string = space.id.to_string();
                        let space_uuid = space.id;
                        let space_id_for_menu = space_id_string.clone();
                        // Captured for the interim alt-click theme-cycle affordance.
                        let space_theme = space.theme.clone();

                        let space_group: gpui::SharedString =
                            format!("space-dot-{}", space.id).into();
                        let entry_height = if layout.tier == RailTier::Cramped {
                            RAIL_ITEM_FULL
                        } else {
                            layout.item_extent
                        };
                        let mut space_element = div()
                            .id(ElementId::Name(format!("space-{}", space.id).into()))
                            .group(space_group.clone())
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(layout.item_extent))
                            .h(px(entry_height))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                this.set_space_rail_hover(space_uuid, *hovered, cx);
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    // INTERIM affordance (real theme picker is a later
                                    // feature): alt/option-click cycles the space
                                    // through theme.rs's preset ring; a plain click
                                    // selects the space as usual.
                                    if event.modifiers.alt {
                                        let next = space_theme.next_preset();
                                        this.bridge.emit(HostEvent::SpaceThemeChanged {
                                            space_id: space_id_string.clone(),
                                            colors: next
                                                .seed_colors
                                                .iter()
                                                .map(|c| crate::theme::hsla_to_rgb_hex(*c))
                                                .collect(),
                                            grain: next.grain,
                                            appearance: next.appearance,
                                            translucency: next.translucency,
                                        });
                                    } else {
                                        cx.emit(SidebarEvent::RequestSpaceSwitch {
                                            space_id: space_uuid,
                                            source: space_ftux::SpaceSwitchSource::Rail,
                                        });
                                    }
                                }),
                            )
                            // Right-click: host shows the space menu (rename, icon,
                            // switch profile).
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, _cx| {
                                    this.bridge.emit(HostEvent::SpaceMenuRequested {
                                        space_id: space_id_for_menu.clone(),
                                    });
                                }),
                            )
                            .child({
                                // Empty icon values fall back to the shared
                                // curated defaults (crate::space_icon).
                                let icon: String = if space.icon.trim().is_empty() {
                                    crate::space_icon::default_emoji(&space.id).to_string()
                                } else {
                                    space.icon.clone()
                                };
                                rail_entry_visual(
                                    &icon,
                                    layout,
                                    icon_progress(space.id),
                                    rail_entry_mark(
                                        &space.theme,
                                        theme,
                                        activity,
                                        rail_hovered == Some(space.id),
                                    ),
                                    activity,
                                    theme.radius.full,
                                )
                            })
                            // Hover tip: the space's name floating above the rail.
                            .child(
                                components::menu_surface(theme)
                                    .absolute()
                                    .bottom(px(32.0))
                                    .left(px(-4.0))
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(theme.radius.sm)
                                    .whitespace_nowrap()
                                    .text_size(theme.text.section_header)
                                    .text_color(theme.text_secondary)
                                    .invisible()
                                    .group_hover(space_group.clone(), |s| s.visible())
                                    .child(space.name.clone()),
                            );

                        space_element = space_element.hover(|s| s.bg(theme.surface_hover));
                        if draft_presented {
                            space_element = space_element.opacity(0.58);
                        }
                        space_element
                    }))
                    // Product-ruled preview chip: render-only from ephemeral
                    // draft state. It has no ElementId, listener, cursor,
                    // drag probe, or keyboard/swipe participation.
                    .children(draft.map(|presentation| {
                        let draft = presentation.draft;
                        let tint = rail_entry_tint(&draft.theme, theme, 0.72);
                        let draft_slot = div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(layout.item_extent))
                            .h(px(if layout.tier == RailTier::Cramped {
                                RAIL_ITEM_FULL
                            } else {
                                layout.item_extent
                            }));
                        if layout.tier == RailTier::Cramped {
                            draft_slot.child(
                                div()
                                    .size(px(RAIL_DOT_SIZE.min(layout.item_extent)))
                                    .rounded(theme.radius.full)
                                    .border_1()
                                    .border_dashed()
                                    .border_color(tint),
                            )
                        } else {
                            draft_slot.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(layout.item_extent))
                                    .rounded(theme.radius.md)
                                    .border_1()
                                    .border_dashed()
                                    .border_color(tint)
                                    .child(rail_icon(
                                        &draft.icon,
                                        layout.glyph_extent,
                                        tint,
                                        0.72,
                                        theme.radius.full,
                                    )),
                            )
                        }
                    })),
            )
            // (Theme picker opens from the space header's hover palette
            // button, not a standalone rail icon.)
            // Right flank mirrors the left so the icon run stays centered;
            // '+' docks at its far right edge.
            .child(
                div().flex_1().flex().items_center().justify_end().child(
                    div()
                        .id("new-space")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(RAIL_ITEM_FULL))
                        .rounded(theme.radius.md)
                        .cursor_pointer()
                        .text_color(theme.text_muted)
                        .hover(|s| s.bg(theme.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.emit(SidebarEvent::OpenSpaceDraft);
                            }),
                        )
                        .child(crate::icons::icon(
                            crate::icons::PLUS,
                            px(RAIL_GLYPH_FULL - 1.0),
                            theme.text_muted,
                        )),
                ),
            )
    }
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

    pub(super) fn render_space_icon_picker(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let (query, tab, emoji_group, picker_target, sidebar_width) = {
            let state = self.state.borrow();
            (
                state.icon_picker_query.clone(),
                state.icon_picker_tab,
                state.icon_picker_emoji_group,
                state.icon_picker_target.clone(),
                f32::from(state.effective_sidebar_width()),
            )
        };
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
                    .find(|row| row.is_folder && row.key == folder_id)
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
        let rail_step = 28.0 + f32::from(theme.space.sm);
        let anchor_x = sidebar_width / 2.0
            - (rail_count.saturating_sub(1) as f32 * rail_step / 2.0)
            + rail_position as f32 * rail_step;
        let panel_width = 352.0;
        let panel_left = (anchor_x - panel_width / 2.0).max(12.0);
        let pointer_left = (anchor_x - panel_left - 10.0).clamp(20.0, panel_width - 40.0);

        let icon_results =
            (tab == crate::state::IconPickerTab::Icons).then(|| filtered_phosphor_icons(&query));
        let emoji_results = (tab == crate::state::IconPickerTab::Emoji)
            .then(|| filtered_emojis(&query, emoji_group));

        let grid = match tab {
            crate::state::IconPickerTab::Icons => {
                let choices = icon_results.unwrap_or_default();
                if choices.is_empty() {
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_muted)
                        .child("No icons found")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .gap(px(4.0))
                        .children(choices.into_iter().map(|icon| {
                            let stored_value = format!("phosphor:{}", icon.name);
                            let is_selected = stored_value == selected;
                            let name = icon.name;
                            div()
                                .id(ElementId::Name(format!("space-icon-{name}").into()))
                                .size(px(34.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.md)
                                .cursor_pointer()
                                .when(is_selected, |cell| cell.bg(theme.surface_active))
                                .hover(|cell| cell.bg(theme.surface_hover))
                                .active(|cell| cell.bg(theme.surface_active))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.choose_icon(&stored_value, cx);
                                    }),
                                )
                                .child(crate::icons::space_icon(
                                    name,
                                    px(19.0),
                                    if is_selected {
                                        theme.text_primary
                                    } else {
                                        theme.text_secondary
                                    },
                                ))
                        }))
                        .into_any_element()
                }
            }
            crate::state::IconPickerTab::Emoji => {
                let choices = emoji_results.unwrap_or_default();
                if choices.is_empty() {
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_muted)
                        .child("No emoji found")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .gap(px(4.0))
                        .children(choices.into_iter().map(|emoji| {
                            let value = emoji.value;
                            let is_selected = value == selected;
                            div()
                                .id(ElementId::Name(
                                    format!("space-emoji-{}", emoji.name).into(),
                                ))
                                .size(px(34.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.md)
                                .cursor_pointer()
                                .when(is_selected, |cell| cell.bg(theme.surface_active))
                                .hover(|cell| cell.bg(theme.surface_hover))
                                .active(|cell| cell.bg(theme.surface_active))
                                .text_size(px(20.0))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.choose_icon(value, cx);
                                    }),
                                )
                                .child(value)
                        }))
                        .into_any_element()
                }
            }
        };

        let categories: [(&str, u8); 9] = [
            ("smiley", 0),
            ("user-circle", 1),
            ("paw-print", 2),
            ("hamburger", 3),
            ("airplane-tilt", 4),
            ("trophy", 5),
            ("lightbulb", 6),
            ("heart", 7),
            ("flag", 8),
        ];

        components::dismiss_backdrop("space-icon-picker-layer")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_icon_picker(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.close_icon_picker(cx)),
            )
            // The picker is modal over the rail. In particular, consume
            // horizontal trackpad deltas here so they cannot bubble into the
            // sidebar's space-swipe listener underneath.
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                components::menu_surface(theme)
                    .absolute()
                    .left(px(panel_left))
                    .bottom(px(40.0))
                    .w(px(panel_width))
                    .h(if tab == crate::state::IconPickerTab::Emoji {
                        px(452.0)
                    } else {
                        px(418.0)
                    })
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .rounded(px(20.0))
                    // Flex children with large wrap content must never paint
                    // past the rounded callout; the scroll viewport below is
                    // the only overflow owner.
                    .overflow_hidden()
                    .bg(theme.palette_bg.alpha(0.96))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(34.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .relative()
                            .child(
                                div()
                                    .h(px(34.0))
                                    .p(px(3.0))
                                    .flex()
                                    .items_center()
                                    .rounded(theme.radius.md)
                                    .bg(theme.input_bg)
                                    .children(
                                        [
                                            (crate::state::IconPickerTab::Icons, "Icon"),
                                            (crate::state::IconPickerTab::Emoji, "Emoji"),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(candidate, label)| {
                                                let active = tab == candidate;
                                                div()
                                                    .id(ElementId::Name(
                                                        format!("space-picker-tab-{label}").into(),
                                                    ))
                                                    .w(px(82.0))
                                                    .h(px(28.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .rounded(px(7.0))
                                                    .cursor_pointer()
                                                    .text_size(theme.text.sidebar_row)
                                                    .text_color(if active {
                                                        theme.text_primary
                                                    } else {
                                                        theme.text_muted
                                                    })
                                                    .when(active, |button| button.bg(theme.accent))
                                                    .hover(|button| {
                                                        if active {
                                                            button
                                                        } else {
                                                            button.bg(theme.surface_hover)
                                                        }
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, window, cx| {
                                                            this.set_icon_picker_tab(
                                                                candidate, window, cx,
                                                            );
                                                        }),
                                                    )
                                                    .child(label)
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("space-picker-clear")
                                    .absolute()
                                    .right_0()
                                    .size(px(30.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(theme.radius.md)
                                    .cursor_pointer()
                                    .hover(|button| button.bg(theme.surface_hover))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.choose_icon("", cx);
                                        }),
                                    )
                                    .child(crate::icons::icon(
                                        crate::icons::TRASH,
                                        px(18.0),
                                        theme.text_secondary,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .h(px(38.0))
                            .px(px(11.0))
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .rounded(px(11.0))
                            .bg(theme.input_bg)
                            .child(crate::icons::icon(
                                crate::icons::SEARCH,
                                px(15.0),
                                theme.text_muted,
                            ))
                            .child(
                                div()
                                    .id("space-picker-production-input")
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(theme.text.sidebar_row)
                                    .text_color(theme.text_primary)
                                    .child(
                                        Input::new(&self.icon_picker_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .focus_bordered(false)
                                            .w_full(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("space-picker-grid-scroll")
                            .flex_1()
                            .min_h_0()
                            // Reserve a real gutter for the scrollbar so the
                            // final icon column cannot sit underneath it.
                            .pr(px(10.0))
                            .child(grid)
                            .overflow_y_scrollbar(),
                    )
                    .when(tab == crate::state::IconPickerTab::Emoji, |surface| {
                        surface.child(
                            div()
                                .pt(px(7.0))
                                .border_t_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .children(categories.into_iter().map(|(glyph, group)| {
                                    let active = emoji_group == group;
                                    div()
                                        .id(ElementId::Name(
                                            format!("emoji-category-{group}").into(),
                                        ))
                                        .size(px(29.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(theme.radius.md)
                                        .cursor_pointer()
                                        .when(active, |button| button.bg(theme.surface_active))
                                        .hover(|button| button.bg(theme.surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                {
                                                    let mut state = this.state.borrow_mut();
                                                    state.icon_picker_emoji_group = group;
                                                    state.icon_picker_query.clear();
                                                }
                                                this.reset_icon_picker_search(window, cx);
                                            }),
                                        )
                                        .child(crate::icons::space_icon(
                                            glyph,
                                            px(16.0),
                                            if active {
                                                theme.text_primary
                                            } else {
                                                theme.text_muted
                                            },
                                        ))
                                })),
                        )
                    }),
            )
            // Paint the callout AFTER the panel so its one-pixel overlap can
            // never be covered by the surface. The tip reaches the edited
            // rail icon instead of floating in the gap above the rail.
            .child(
                div()
                    .absolute()
                    .left(px(panel_left + pointer_left))
                    .bottom(px(30.0))
                    .child(
                        crate::icons::icon(crate::icons::POPOVER_CARET, px(20.0), theme.palette_bg)
                            .w(px(20.0))
                            .h(px(10.0)),
                    ),
            )
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-4, "{actual} != {expected}");
    }

    #[test]
    fn rail_tier_boundaries_use_fit_width() {
        let count = 4;
        let roomy = count as f32 * RAIL_ITEM_FULL + (count - 1) as f32 * 4.0;
        let tight = count as f32 * RAIL_ITEM_TIGHT + (count - 1) as f32 * 2.0;

        assert_eq!(rail_layout(roomy, count, 4.0, 2.0).tier, RailTier::Roomy);
        assert!(matches!(
            rail_layout(roomy - 0.01, count, 4.0, 2.0).tier,
            RailTier::Tight { .. }
        ));
        assert!(matches!(
            rail_layout(tight, count, 4.0, 2.0).tier,
            RailTier::Tight { pressure } if (pressure - 1.0).abs() < 1e-4
        ));
        assert_eq!(
            rail_layout(tight - 0.01, count, 4.0, 2.0).tier,
            RailTier::Cramped
        );
    }

    #[test]
    fn tight_tier_interpolates_slot_gap_and_glyph_together() {
        let count = 5;
        let roomy = count as f32 * RAIL_ITEM_FULL + (count - 1) as f32 * 4.0;
        let tight = count as f32 * RAIL_ITEM_TIGHT + (count - 1) as f32 * 2.0;
        let layout = rail_layout((roomy + tight) * 0.5, count, 4.0, 2.0);

        assert_eq!(layout.tier, RailTier::Tight { pressure: 0.5 });
        close(layout.item_extent, (RAIL_ITEM_FULL + RAIL_ITEM_TIGHT) * 0.5);
        close(layout.gap, 3.0);
        close(
            layout.glyph_extent,
            (RAIL_GLYPH_FULL + RAIL_GLYPH_TIGHT) * 0.5,
        );
        close(layout.run_width, (roomy + tight) * 0.5);
    }

    #[test]
    fn cramped_reveal_has_exactly_one_navigable_icon() {
        let active = uuid::Uuid::from_u128(1);
        let hovered = uuid::Uuid::from_u128(2);
        let entries = [
            RailEntryKey::Space(active),
            RailEntryKey::Space(hovered),
            RailEntryKey::Space(uuid::Uuid::from_u128(3)),
        ];

        assert_eq!(
            cramped_revealed_space(&entries, Some(active), None),
            Some(active)
        );
        assert_eq!(
            cramped_revealed_space(&entries, Some(active), Some(RailEntryKey::Space(hovered))),
            Some(hovered)
        );
    }

    #[test]
    fn draft_can_never_be_the_cramped_hover_reveal() {
        let active = uuid::Uuid::from_u128(1);
        let entries = [RailEntryKey::Space(active), RailEntryKey::Draft];
        assert_eq!(
            cramped_revealed_space(&entries, Some(active), Some(RailEntryKey::Draft)),
            Some(active)
        );
    }

    /// The rail tint is the identity ramp's mark role: it carries the SPACE's
    /// hue (two spaces never resolve to the same tint), it gets more prominent
    /// as an entry morphs from dot to icon, and at BOTH emphases it stays
    /// legible on the frame it is painted on. The old version of this test
    /// asserted a chroma cap invented at the call site; the ceiling now comes
    /// from the aesthetic budget at the ramp's own lightness, which is the
    /// same ceiling every other identity mark answers to.
    /// Identity colour on the rail is a HOVER REVEAL,
    /// and emphasis must survive it. The first version desaturated the
    /// identity tint, which also stripped the active/inactive difference --
    /// on a light frame the active space became unidentifiable.
    #[test]
    fn rail_marks_are_neutral_until_hovered_and_still_show_which_is_active() {
        let space = crate::theme::SpaceTheme {
            seed_colors: vec![crate::oklch::constrain(0.3, 0.85, 25.0).to_hsla()],
            ..crate::theme::SpaceTheme::default_dark()
        };
        // EVERY preset, not two. The first version of this test used only
        // default_dark and Linen, which both happen to have a wide identity
        // ramp -- so it passed while the rail went unreadable on the owner's
        // own theme, where mark_at spends ALL its emphasis on chroma (0.88 vs
        // 0.88 in lightness). A contrast floor asserted on a sample is not a
        // floor.
        for frame in crate::theme::SpaceTheme::preset_ring()
            .iter()
            .map(Theme::resolve)
        {
            for hovered in [false, true] {
                let rest =
                    crate::oklch::Oklch::from_hsla(rail_entry_mark(&space, &frame, 0.0, hovered));
                let active =
                    crate::oklch::Oklch::from_hsla(rail_entry_mark(&space, &frame, 1.0, hovered));
                // The whole point of the report: the active mark has to be
                // findable at a glance, in BOTH appearances, hovered or not.
                assert!(
                    (active.l - rest.l).abs() > 0.12,
                    "active and inactive marks must separate in lightness \
                     (appearance {}, hovered {hovered}): {} vs {}",
                    frame.appearance as u8,
                    rest.l,
                    active.l
                );
            }

            for prominence in [0.0, 0.5, 1.0] {
                let rest = crate::oklch::Oklch::from_hsla(rail_entry_mark(
                    &space, &frame, prominence, false,
                ));
                let hovered = crate::oklch::Oklch::from_hsla(rail_entry_mark(
                    &space, &frame, prominence, true,
                ));
                // Not exactly 0: the neutral is built in OKLCH and handed back
                // as HSL, and that round trip leaves ~1e-8 of chroma.
                assert!(
                    rest.c < 1e-6,
                    "an un-hovered rail mark must carry no identity colour, got c={}",
                    rest.c
                );
                assert!(
                    hovered.c > 0.0,
                    "hover is what reveals the space's identity colour"
                );
                assert!(
                    (rest.l - hovered.l).abs() < 1e-4,
                    "hover reveals hue, never emphasis: L moved {} -> {}",
                    rest.l,
                    hovered.l
                );
            }
        }
    }

    #[test]
    fn rail_tint_is_a_per_space_identity_role() {
        let seeded = |h_deg, appearance| crate::theme::SpaceTheme {
            seed_colors: vec![crate::oklch::constrain(0.3, 0.85, h_deg).to_hsla()],
            appearance,
            ..crate::theme::SpaceTheme::default_dark()
        };
        for frame in [
            Theme::default_dark(),
            Theme::resolve(&crate::theme::SpaceTheme::preset_sand()),
        ] {
            let warm = seeded(25.0, frame.appearance);
            let cool = seeded(230.0, frame.appearance);
            let warm_rest = crate::oklch::Oklch::from_hsla(rail_entry_tint(&warm, &frame, 0.0));
            let cool_rest = crate::oklch::Oklch::from_hsla(rail_entry_tint(&cool, &frame, 0.0));
            assert!(
                (warm_rest.h_deg - cool_rest.h_deg).abs() > 100.0,
                "two spaces must not resolve to the same tint"
            );

            for space in [&warm, &cool] {
                let rest = crate::oklch::Oklch::from_hsla(rail_entry_tint(space, &frame, 0.0));
                let active = crate::oklch::Oklch::from_hsla(rail_entry_tint(space, &frame, 1.0));
                assert!(rest.c > 0.0 && active.c > 0.0, "identity must be visible");
                assert!(
                    rest.c <= crate::oklch::c_max(rest.l, rest.h_deg) + 1e-4
                        && active.c <= crate::oklch::c_max(active.l, active.h_deg) + 1e-4,
                    "the ramp stays inside the aesthetic budget"
                );
                // Prominence must push the mark AWAY from the frame, whichever
                // polarity that is.
                let frame_l = crate::oklch::Oklch::from_hsla(frame.frame_base).l;
                assert!(
                    (active.l - frame_l).abs() > (rest.l - frame_l).abs(),
                    "the active mark must read stronger than the resting one"
                );
                // Both emphases stay above the UI-component contrast bar on
                // the opaque frame.
                for mark in [rest, active] {
                    let lc = crate::oklch::worst_case_lc(frame_l, 1.0, mark.l);
                    assert!(lc >= crate::oklch::LC_UI_MIN, "rail mark contrast {lc}");
                }
            }
        }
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
