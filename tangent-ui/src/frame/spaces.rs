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

impl BrowserFrame {
    pub fn open_icon_picker(
        &mut self,
        target: crate::state::IconPickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_transient_ui(cx);
        let current_icon = match target {
            crate::state::IconPickerTarget::Space(space_id) => BROWSER.with(|browser| {
                browser
                    .borrow()
                    .spaces
                    .iter()
                    .find(|space| space.id == space_id)
                    .map(|space| space.icon.clone())
                    .unwrap_or_default()
            }),
            crate::state::IconPickerTarget::SavedFolder(folder_id) => self
                .state
                .borrow()
                .saved_tabs
                .iter()
                .find(|row| row.is_folder && row.id == folder_id)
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
        let target = self.state.borrow().icon_picker_target;
        match target {
            Some(crate::state::IconPickerTarget::Space(space_id)) => {
                self.emit(HostEvent::SpaceIconChanged {
                    space_id: space_id.to_string(),
                    value: value.to_string(),
                });
            }
            Some(crate::state::IconPickerTarget::SavedFolder(folder_id)) => {
                self.emit(HostEvent::SavedFolderIconChanged {
                    folder_id: folder_id.to_string(),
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
    pub(super) fn render_media_chip(
        &self,
        media: &crate::state::MediaStatus,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let tab_id = media.tab_id.to_string();
        let image = media.artwork_png.as_ref().map(|png| self.cached_image(png));
        let control_button = |id: String,
                              glyph: &'static str,
                              control: &'static str,
                              enabled: bool,
                              cx: &mut Context<Self>| {
            let tab_id = tab_id.clone();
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
                                    let tab_id = tab_id.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.bridge.emit(HostEvent::MediaTabSelected {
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
                            format!("media-prev-{}", media.tab_id),
                            crate::icons::SKIP_BACK,
                            "previous",
                            true,
                            cx,
                        )
                    }))
                    .child(control_button(
                        format!("media-play-{}", media.tab_id),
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
                            format!("media-next-{}", media.tab_id),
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
    ) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let draft = self.space_draft.borrow().draft().cloned();
        let draft_open = draft.is_some();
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
                    .gap(theme.space.sm)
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
                        let mut space_element = div()
                            .id(ElementId::Name(format!("space-{}", space.id).into()))
                            .group(space_group.clone())
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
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
                                            sidebar_glass: next.sidebar_glass,
                                            palette_glass: next.palette_glass,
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
                                let vector_color = crate::theme::lerp_hsla(
                                    theme.text_muted,
                                    theme.text_primary,
                                    activity,
                                );
                                match crate::space_icon::parse(&icon) {
                                    crate::space_icon::SpaceIconValue::Phosphor(glyph) => {
                                        crate::icons::space_icon(glyph, px(17.0), vector_color)
                                            .into_any_element()
                                    }
                                    crate::space_icon::SpaceIconValue::Lucide(glyph) => {
                                        crate::icons::icon(glyph, px(16.0), vector_color)
                                            .into_any_element()
                                    }
                                    crate::space_icon::SpaceIconValue::Emoji(emoji)
                                        if activity >= 1.0 =>
                                    {
                                        // Full color is the selected-space tell.
                                        div()
                                            .size(px(18.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.0))
                                            .child(emoji.to_string())
                                            .into_any_element()
                                    }
                                    crate::space_icon::SpaceIconValue::Emoji(emoji)
                                        if activity <= 0.0 =>
                                    {
                                        components::mono_emoji(
                                            emoji.to_string().into(),
                                            px(11.0),
                                            px(14.0),
                                            0.55,
                                        )
                                        .into_any_element()
                                    }
                                    crate::space_icon::SpaceIconValue::Emoji(emoji) => div()
                                        .relative()
                                        .size(px(18.0))
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(components::mono_emoji(
                                                    emoji.to_string().into(),
                                                    px(11.0),
                                                    px(14.0),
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
                                                .text_size(px(14.0))
                                                .opacity(activity)
                                                .child(emoji.to_string()),
                                        )
                                        .into_any_element(),
                                    crate::space_icon::SpaceIconValue::Empty => {
                                        div().size(px(18.0)).into_any_element()
                                    }
                                }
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
                        if draft_open {
                            space_element = space_element.opacity(0.58);
                        }
                        space_element
                    }))
                    // Product-ruled preview chip: render-only from ephemeral
                    // draft state. It has no ElementId, listener, cursor,
                    // drag probe, or keyboard/swipe participation.
                    .children(draft.map(|draft| {
                        let draft_theme = Theme::resolve(&draft.theme);
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(theme.radius.md)
                            .border_1()
                            .border_dashed()
                            .border_color(draft_theme.accent.alpha(0.82))
                            .child(crate::space_icon::render(
                                &draft.icon,
                                px(15.0),
                                draft_theme.text_primary,
                            ))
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
                        .size(px(28.0))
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
                            px(16.0),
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

    pub(super) fn render_space_icon_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let (query, tab, emoji_group, picker_target, sidebar_width) = {
            let state = self.state.borrow();
            (
                state.icon_picker_query.clone(),
                state.icon_picker_tab,
                state.icon_picker_emoji_group,
                state.icon_picker_target,
                f32::from(state.effective_sidebar_width()),
            )
        };
        let (selected, rail_position, rail_count) = match picker_target {
            Some(crate::state::IconPickerTarget::Space(space_id)) => {
                BROWSER.with(|browser| {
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
                })
            }
            Some(crate::state::IconPickerTarget::SavedFolder(folder_id)) => {
                let selected = self
                    .state
                    .borrow()
                    .saved_tabs
                    .iter()
                    .find(|row| row.is_folder && row.id == folder_id)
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
        assert!(results
            .iter()
            .all(|icon| icon.search.contains("travel") && icon.search.contains("map")));
    }

    #[test]
    fn full_catalog_and_emoji_data_are_present() {
        assert!(crate::generated::space_icons::ALL.len() > 1_400);
        assert!(crate::generated::emojis::ALL.len() > 3_500);
    }
}
