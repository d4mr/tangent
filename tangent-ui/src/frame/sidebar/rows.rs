//! The sidebar's row builders: the Today insert line, saved rows and
//! folders, split pairs, Today tabs and favourite tiles. The column and
//! card layout that places them stays in `sidebar.rs`.

use super::*;

impl SidebarView {
    /// The insertion-slot indicator shown between Today rows while a dragged
    /// tab hovers the list — [`components::insert_line`].
    pub(super) fn render_insert_line(&self) -> impl IntoElement + use<> {
        components::insert_line(&self.theme_tokens())
    }

    /// One saved-tab row: favicon + title; click opens/focuses the URL. Saved
    /// tabs are "listed, not loaded" so there's no active/loading treatment.
    pub(super) fn render_saved_tab_row(
        &self,
        saved: &crate::state::SavedTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let title = if saved.title.is_empty() {
            saved.url.clone()
        } else {
            saved.title.clone()
        };
        let url = saved.url.clone();

        let favicon_slot = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(theme.space.md);
        // Favicon, derived: the live instance's icon when the row is loaded,
        // the host's URL-keyed bytes otherwise. See
        // `WindowState::saved_favicon` -- a row saved while its page was still
        // loading has no cached bytes and never gains any.
        let row_favicon = self.state.borrow().saved_favicon(saved);
        let favicon: gpui::AnyElement = if let Some(png) = &row_favicon {
            let image = png.clone();
            favicon_slot
                .child(img(image).size(px(16.0)).rounded(theme.radius.xs))
                .into_any_element()
        } else {
            favicon_slot
                .child(crate::icons::icon(
                    crate::icons::GLOBE,
                    px(14.0),
                    theme.text_muted,
                ))
                .into_any_element()
        };

        let saved_for_drag = saved.clone();
        // Derived, not pushed: "loaded" is this row's durable binding resolved
        // against the live tab list, and "active" resolves it against what
        // THIS window displays. Both read the same state every other section
        // reads, so a bookmark change and a tab change are equally visible.
        let (is_loaded, is_active) = {
            let state = self.state.borrow();
            (state.saved_is_loaded(saved), state.saved_is_active(saved))
        };
        let control_id = saved.target();
        let context_id = control_id.clone();
        let mut row = components::sidebar_row(
            ElementId::Name(format!("saved-{}", saved.key().uuid()).into()),
            &theme,
            is_active,
        )
        // The row's group comes from `sidebar_row` (SIDEBAR_ROW_GROUP): its
        // squircle hover plate keys off it, and the hover control below
        // shares it. Setting a per-caller group here would REPLACE it.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                // Arm a drag candidate only; ACTIVATION happens on click-up in
                // `end_tab_drag` (so dragging a saved tab out doesn't also
                // open it). Dragging out of the saved area unsaves. The drag
                // machine is root-owned — hand the payload up.
                cx.emit(SidebarEvent::BeginTabDrag {
                    identity: crate::state::DragIdentity::Saved(saved_for_drag.target()),
                    title: saved_for_drag.title.clone(),
                    url: url.clone(),
                    favicon_png: row_favicon.clone(),
                    source: crate::state::DragSource::Saved,
                    position: event.position,
                });
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.bridge.emit(HostEvent::SavedTabContextRequested {
                    target: context_id.clone(),
                });
            }),
        )
        .child(favicon);
        let renaming = self
            .state
            .borrow()
            .rename()
            .is_some_and(|rename| rename.is_saved(&saved.key(), false));
        if renaming {
            row = row.child(self.rename_editor(theme.text_primary));
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(is_active, !is_loaded, false)))
                    .child(title),
            );
        }
        // Hover control: "−" unloads a LOADED saved tab (closes its contents,
        // the row stays); "✕" removes an UNLOADED one from saved.
        row = row.child(
            div()
                .id(ElementId::Name(
                    format!("saved-ctl-{}", control_id.uuid()).into(),
                ))
                .group("saved-ctl")
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .ml(theme.space.sm)
                .rounded(theme.radius.sm)
                .invisible()
                .group_hover(components::SIDEBAR_ROW_GROUP, |s| s.visible())
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let event = if is_loaded {
                            HostEvent::SavedTabUnloaded {
                                target: control_id.clone(),
                            }
                        } else {
                            HostEvent::SavedTabRemoved {
                                target: control_id.clone(),
                            }
                        };
                        this.bridge.emit(event);
                    }),
                )
                .child(
                    crate::icons::icon(
                        if is_loaded {
                            crate::icons::MINUS
                        } else {
                            crate::icons::X
                        },
                        px(13.0),
                        theme.text_muted,
                    )
                    .group_hover("saved-ctl", |s| s.text_color(theme.text_primary)),
                ),
        );
        row
    }

    /// One saved-section FOLDER row: chevron + name + descendant count, on
    /// the shared [`components::sidebar_row`] geometry. Click toggles this
    /// window's collapse of the folder (GPUI-local per-window state —
    /// `WindowState::collapsed_saved_folders`; this view is its only
    /// WRITER, the root drag machine reads it through the shared
    /// `visible_saved_rows` walk). While a Saved/SavedFavorite drag hovers
    /// the row's middle band (`DragUi::saved_folder_target`) the row lights
    /// with the selected plate — the drop moves the dragged row INTO it.
    pub(super) fn render_saved_folder_row(
        &self,
        folder: &crate::state::SavedTab,
        collapsed: bool,
        child_count: usize,
        drop_target: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let folder_id = folder.key().clone();
        let folder_label = folder_id.uuid();
        let collapse_folder_id = folder_id.clone();
        let context_folder_id = folder.target();
        let title = if folder.title.is_empty() {
            "New Folder".to_string()
        } else {
            folder.title.clone()
        };
        let mut row = components::sidebar_row(
            ElementId::Name(format!("saved-folder-{folder_label}").into()),
            &theme,
            // The drop-target highlight reuses the selected plate — the same
            // "this is where it lands" light the saved zone uses.
            drop_target,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                {
                    let mut state = this.state.borrow_mut();
                    if !state.collapsed_saved_folders.remove(&collapse_folder_id) {
                        state
                            .collapsed_saved_folders
                            .insert(collapse_folder_id.clone());
                    }
                }
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.bridge.emit(HostEvent::SavedFolderContextRequested {
                    target: context_folder_id.clone(),
                });
            }),
        )
        // Leading slot: chevron on the row-favicon axis (16px + md gutter),
        // pointing right when collapsed — the "there's more here" tell.
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .mr(theme.space.md)
                .child(crate::icons::icon(
                    if collapsed {
                        crate::icons::CHEVRON_RIGHT
                    } else {
                        crate::icons::CHEVRON_DOWN
                    },
                    px(13.0),
                    theme.text_muted,
                )),
        );
        if !folder.icon.is_empty() {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .mr(theme.space.md)
                    .child(crate::space_icon::render(
                        &folder.icon,
                        px(16.0),
                        theme.text_secondary,
                    )),
            );
        }
        // Name, or the inline rename editor (buffer + caret) when this
        // folder is the rename target — the same machinery as tab renames,
        // seeded host-side by begin_saved_folder_rename after New Folder.
        let renaming = self
            .state
            .borrow()
            .rename()
            .is_some_and(|rename| rename.is_saved(&folder_id, true));
        if renaming {
            row = row.child(self.rename_editor(theme.text_primary));
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(drop_target, false, false)))
                    .child(title),
            );
        }
        // Trailing descendant count, quiet — the collapse affordance's scale.
        if child_count > 0 {
            row = row.child(
                div()
                    .ml(theme.space.sm)
                    .text_size(theme.text.section_header)
                    .text_color(theme.text_muted)
                    .child(child_count.to_string()),
            );
        }
        row
    }

    /// The split-pair wrapper: the two same-group rows
    /// render inside one plate (`input_bg`) with a single accent rail spanning
    /// both — one space-colored object, not two accented rows. A seam-centered
    /// unsplit button appears on pair hover: a button ON the join reads
    /// "break this join".
    pub(super) fn render_split_pair(
        &self,
        group: u32,
        target: crate::state::TabTarget,
        top: gpui::AnyElement,
        bottom: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme_tokens();
        let accent = self.space_accent.unwrap_or(theme.text_secondary);
        let _ = group; // Phase-2 host contract will carry this in tab_unsplit.
        div()
            .id(ElementId::Name(format!("split-pair-{group}").into()))
            .group("split-pair")
            .relative()
            .flex()
            .flex_col()
            // The pair plate is a painted surface: its edges sit on the
            // shared sidebar gutter line like every other plate.
            .mx(components::sidebar_gutter_inset(&theme))
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            // 2px rail + 4px gap: the rows sit right of the bracket.
            .pl(px(6.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(accent),
            )
            .child(top)
            // 1px seam shows the plate between the rows.
            .child(div().h(px(1.0)))
            .child(bottom)
            // Unsplit control straddling the seam at the right edge; punch-out
            // ring (badge grammar) so it reads die-cut from the rows beneath.
            .child(
                div()
                    .id(ElementId::Name(format!("pair-unsplit-{group}").into()))
                    .absolute()
                    .right(px(6.0))
                    .top(px(19.5))
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.sm)
                    .bg(theme.palette_bg)
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .invisible()
                    .group_hover("split-pair", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            // Phase-1 host verb (dissolve, keep both tabs);
                            // becomes tab_unsplit{group} with the Phase-2
                            // host contract.
                            this.bridge.emit(HostEvent::SplitClose {
                                target: target.clone(),
                            });
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(
                        crate::icons::SPLIT,
                        px(13.0),
                        theme.text_muted,
                    )),
            )
            .into_any_element()
    }

    pub(super) fn render_tab(
        &self,
        tab: &crate::state::Tab,
        active_tab_id: Option<&crate::state::TabKey>,
        viewed_elsewhere: bool,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let is_active = Some(&tab.key) == active_tab_id;
        let close_id = tab.key.clone();
        let title = tab.title.clone();
        let tab_for_drag = tab.clone();
        let select_key = tab.key.clone();

        let mut tab_element = components::chrome_control(
            components::sidebar_row(
                ElementId::Name(format!("tab-{}", tab.key.uuid()).into()),
                &theme,
                is_active,
            )
            .role(gpui::Role::Tab)
            .aria_label(title.clone())
            .aria_selected(is_active),
            components::activation(cx, move |this, _, _| {
                this.bridge.emit(HostEvent::TabSelected {
                    target: select_key.clone(),
                })
            }),
        )
        // Group comes from `sidebar_row` (SIDEBAR_ROW_GROUP) — the squircle
        // hover plate and the close control both key off it.
        .justify_between()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                // Select immediately on press (snappy, and independent
                // of the drag machinery), then arm a drag candidate:
                // it only becomes a drag past the movement threshold.
                this.bridge.emit(HostEvent::TabSelected {
                    target: tab_for_drag.key.clone(),
                });
                cx.emit(SidebarEvent::BeginTabDrag {
                    identity: crate::state::DragIdentity::Live(tab_for_drag.key.clone()),
                    title: tab_for_drag.title.clone(),
                    url: tab_for_drag.url.clone(),
                    favicon_png: tab_for_drag.favicon_png.clone(),
                    source: crate::state::DragSource::List,
                    position: event.position,
                });
                cx.notify();
            }),
        );
        // Right-click a row: open the tab context menu (Split / Rename / Copy /
        // Close) anchored at the cursor. The menu rows carry the actions;
        // right-click no longer directly splits. Routed through the root so
        // close_transient_ui runs first (menus are root-owned).
        {
            let menu_tab_id = tab.key.clone();
            tab_element = tab_element.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, _, _, cx| {
                    cx.emit(SidebarEvent::TabContextRequested {
                        target: menu_tab_id.clone(),
                    });
                }),
            );
        }
        // Split members carry no per-row treatment: the Today loop fuses the
        // two contiguous same-group rows inside render_split_pair's plate+rail
        // wrapper — the PAIR is the accented object.
        let _ = ix;
        // The selected row fill is sufficient. The former colored leading
        // rail competed with favicons and looked like a stray drag marker.

        tab_element = tab_element.child(self.render_favicon_slot(tab, true));
        // Title, or an inline editable field + caret when this tab is being
        // renamed (mirrors the space-header rename editor).
        let renaming_tab = self
            .state
            .borrow()
            .rename()
            .is_some_and(|rename| rename.is_tab(&tab.key));
        if renaming_tab {
            tab_element = tab_element.child(self.rename_editor(theme.ink(InkRole::RowTitleActive)));
        } else {
            tab_element = tab_element.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(is_active, false, viewed_elsewhere)))
                    .child(title),
            );
        }
        if viewed_elsewhere && !is_active {
            // Compact icon indicator (no wrapping text): this tab is the active
            // tab of another window.
            tab_element = tab_element.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .child(crate::icons::icon(
                        crate::icons::EXTERNAL,
                        px(13.0),
                        theme.text_muted,
                    )),
            );
        }
        if crate::frame::agent_overlay::is_driven(&tab.key) {
            // An agent session is attached: how the user finds a background
            // tab an agent is driving.
            tab_element = tab_element.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .child(crate::icons::icon(crate::icons::AGENT, px(13.0), theme.accent)),
            );
        }
        // Audio indicator: persistent (not hover-gated) speaker for an audible
        // tab, slashed speaker for a muted one. Click toggles mute; it must
        // stop_propagation on mouse_down so the row's select+drag-arm handler
        // (also on mouse_down) does not fire — same guard the close button uses.
        if tab.is_audible || tab.is_muted {
            let mute_id = tab.key.clone();
            let a11y_mute_id = tab.key.clone();
            let audio_icon = if tab.is_muted {
                crate::icons::VOLUME_X
            } else {
                crate::icons::VOLUME_2
            };
            tab_element = tab_element.child(
                div()
                    .id(ElementId::Name(
                        format!("tab-audio-{}", tab.key.uuid()).into(),
                    ))
                    .role(gpui::Role::Button)
                    .aria_label(if tab.is_muted {
                        format!("Unmute {}", tab.title)
                    } else {
                        format!("Mute {}", tab.title)
                    })
                    .on_a11y_action(
                        gpui::AccessibleAction::Click,
                        components::a11y_press(cx, move |this, _, _| {
                            this.bridge.emit(HostEvent::TabMuteToggled {
                                target: a11y_mute_id.clone(),
                            });
                        }),
                    )
                    .group("tab-audio-ctl")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .rounded(theme.radius.sm)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.bridge.emit(HostEvent::TabMuteToggled {
                                target: mute_id.clone(),
                            });
                        }),
                    )
                    .child(
                        crate::icons::icon(audio_icon, px(13.0), theme.text_muted)
                            .group_hover("tab-audio-ctl", |s| s.text_color(theme.text_primary)),
                    ),
            );
        }
        tab_element.child(
            div()
                .id(ElementId::Name(
                    format!("tab-close-{}", tab.key.uuid()).into(),
                ))
                // Not a keyboard stop of its own: the row is. A screen reader
                // still reaches and presses it.
                .role(gpui::Role::Button)
                .aria_label(format!("Close {}", tab.title))
                .on_a11y_action(gpui::AccessibleAction::Click, {
                    let close_id = close_id.clone();
                    components::a11y_press(cx, move |this, _, _| {
                        this.bridge.emit(HostEvent::TabClosed {
                            target: close_id.clone(),
                        });
                    })
                })
                .group("tab-close-ctl")
                .flex()
                .items_center()
                .justify_center()
                // P1-5: 18px box + 13px glyph so the hover pill has inset
                // breathing room instead of clipping the strokes.
                .size(px(18.0))
                .ml(theme.space.sm)
                .rounded(theme.radius.sm)
                .opacity(0.0)
                .group_hover(components::SIDEBAR_ROW_GROUP, |s| s.opacity(1.0))
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.bridge.emit(HostEvent::TabClosed {
                            target: close_id.clone(),
                        });
                    }),
                )
                .child(
                    crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted)
                        .group_hover("tab-close-ctl", |s| s.text_color(theme.text_primary)),
                ),
        )
    }

    pub(super) fn render_favorite_tab(
        &self,
        favorite: &FavoriteItem,
        palette: &[gpui::Hsla],
        // Reorder-preview placeholder: this cell shows where the dragged
        // tile lands; it renders dimmed under the tile ghost.
        preview: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let is_active = favorite.is_active;
        // The grid sits at the very top of the sidebar, so the surface under
        // the tiles is the space gradient's FIRST stop (frame_base averages
        // the whole sweep and can land on the wrong side of mid-luminance
        // for a strongly vertical gradient).
        let backdrop = theme
            .frame_stops
            .first()
            .copied()
            .unwrap_or(theme.frame_base);
        let style = components::favorite_tile_style(&theme, backdrop, palette);
        let identity = favorite.identity.clone();
        let click_identity = identity.clone();
        let favicon_identity = identity.clone();
        let live_tab_target = match &identity {
            FavoriteIdentity::Live(key) => Some(key.clone()),
            FavoriteIdentity::Saved(_) => None,
        };
        let favorite_for_drag = favorite.clone();
        let badge_visual = peek_badge_visual(favorite);
        let peek_badge = (badge_visual != PeekBadgeVisual::Hidden).then(|| {
            let image = (badge_visual == PeekBadgeVisual::Favicon)
                .then(|| favorite.peek_favicon_png.as_ref().map(|png| png.clone()))
                .flatten();
            div()
                .absolute()
                .top(px(-4.0))
                .right(px(-4.0))
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.palette_bg)
                .border_1()
                .border_color(theme.border)
                .child(
                    components::FaviconSlot::new(
                        &theme,
                        ElementId::Name(format!("peek-loader-{}", favorite.title).into()),
                    )
                    .image(image)
                    .loading(badge_visual == PeekBadgeVisual::Loading)
                    .gutter(false),
                )
        });
        let tile = div()
            .id(ElementId::Name(
                match &identity {
                    FavoriteIdentity::Live(key) => format!("pinned-{}", key.uuid()),
                    FavoriteIdentity::Saved(key) => {
                        format!("saved-favorite-{}", key.uuid())
                    }
                }
                .into(),
            ))
            .group("favorite-tile")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(components::FAVORITE_TILE_HEIGHT))
            .rounded(px(components::FAVORITE_TILE_RADIUS))
            // The plate is a squircle path (crate::squircle), not a quad bg.
            // Active tab rests one alpha step up; hover meets it there and
            // both read on light and dark fills (the steps are alpha-only,
            // so the lighten/darken direction is preserved). Hover REPLACES
            // the rest fill (visibility swap), never stacks on it.
            .map(|tile| {
                let radius = px(components::FAVORITE_TILE_RADIUS);
                let tile = if is_active {
                    tile.child(crate::squircle::plate(
                        radius,
                        Some(style.fill_active),
                        None,
                    ))
                } else {
                    tile.child(crate::squircle::rest_plate(
                        "favorite-tile",
                        radius,
                        Some(style.fill),
                        None,
                    ))
                    .child(crate::squircle::hover_plate(
                        "favorite-tile",
                        radius,
                        Some(style.fill_hover),
                        None,
                    ))
                };
                // The favicon-derived stroke is the ACTIVE indicator, and the
                // only outline a tile ever wears. Achromatic favicons have no
                // usable border stops, so active falls back to the ring
                // color (favicon-normalized, else accent): an active tile is
                // never outline-less.
                if !is_active {
                    tile
                } else if style.border_colors.is_empty() {
                    tile.child(crate::squircle::palette_stroke(
                        radius,
                        px(components::FAVORITE_TILE_BORDER_WIDTH),
                        vec![style.ring],
                    ))
                } else {
                    tile.child(crate::squircle::palette_stroke(
                        radius,
                        px(components::FAVORITE_TILE_BORDER_WIDTH),
                        style.border_colors.clone(),
                    ))
                }
            })
            // No `.active()` pressed fill, same rationale as sidebar_row:
            // activating a tile hands focus to the web contents, so the
            // mouse-up that clears the pressed state may never reach GPUI
            // and the fill would stick.
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    // Cmd-click DEMOTES a loaded favourite: the instance
                    // becomes an ordinary tab in the space with its page
                    // state intact, and the tile stays put, unbound. Only a
                    // BOUND row can demote (`favorite_demote_target`), and a
                    // loaded favourite is always a Saved tile — the gesture
                    // must therefore return BEFORE the drag machine arms:
                    // its click-up completes SavedFavorite clicks as
                    // activate with no modifier check (frame/drag.rs), which
                    // would reopen the instance this event just moved.
                    if let Some(target) =
                        favorite_demote_target(&favorite_for_drag, event.modifiers.platform)
                    {
                        this.bridge.emit(HostEvent::FavoriteDemoted { target });
                        cx.notify();
                        return;
                    }
                    if let FavoriteIdentity::Live(tab_key) = &click_identity {
                        // Plain click (cmd or not — a Live tile has nothing
                        // to demote): select the pinned tab.
                        this.bridge.emit(HostEvent::TabSelected {
                            target: tab_key.clone(),
                        });
                    }
                    let identity = match &favorite_for_drag.identity {
                        FavoriteIdentity::Live(key) => {
                            crate::state::DragIdentity::Live(key.clone())
                        }
                        FavoriteIdentity::Saved(key) => {
                            crate::state::DragIdentity::Saved(key.clone())
                        }
                    };
                    cx.emit(SidebarEvent::BeginTabDrag {
                        identity,
                        title: favorite_for_drag.title.clone(),
                        url: favorite_for_drag.url.clone(),
                        favicon_png: favorite_for_drag.favicon_png.clone(),
                        source: match &favorite_for_drag.identity {
                            FavoriteIdentity::Live(_) => crate::state::DragSource::Favorites,
                            FavoriteIdentity::Saved(_) => crate::state::DragSource::SavedFavorite,
                        },
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .when_some(live_tab_target, |tile, target| {
                tile.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.bridge.emit(HostEvent::TabContextRequested {
                            target: target.clone(),
                        });
                    }),
                )
            })
            // Tile: centered, no row gutter.
            .child({
                let image = if favorite.is_loading {
                    None
                } else {
                    favorite.favicon_png.as_ref().map(|png| png.clone())
                };
                components::FaviconSlot::new(
                    &theme,
                    ElementId::Name(
                        match &favicon_identity {
                            FavoriteIdentity::Live(key) => {
                                format!("favicon-loader-{}", key.uuid())
                            }
                            FavoriteIdentity::Saved(key) => {
                                format!("saved-favorite-loader-{}", key.uuid())
                            }
                        }
                        .into(),
                    ),
                )
                .image(image)
                .loading(favorite.is_loading)
                .gutter(false)
            })
            .children(peek_badge);
        // Wrapper: spacing-only. It keeps the historical gap + border
        // GEOMETRY (so the cell metrics never changed) but the border no
        // longer paints for any state — the active indicator is the tile's
        // own favicon stroke above, and painting here too was the doubled
        // outline. `flex_1` is what stretches each cell to fill its row (the
        // grid fill contract).
        div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(components::FAVORITE_RING_GAP))
            .border(px(components::FAVORITE_RING_WIDTH))
            .rounded(px(components::FAVORITE_RING_RADIUS))
            .border_color(gpui::transparent_black())
            .when(preview, |cell| cell.opacity(0.35))
            .child(tile)
    }
}
