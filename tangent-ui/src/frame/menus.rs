//! Transient menus: site controls, space/tab context menus.

use super::*;
use crate::host_event::HostEvent;

impl BrowserFrame {
    pub(super) fn close_tab_menu(&mut self, cx: &mut Context<Self>) {
        let was_open = self.state.borrow_mut().tab_menu.take().is_some();
        if was_open {
            self.emit(HostEvent::TransientUiClosed);
            cx.notify();
        }
    }

    pub(super) fn toggle_site_menu(&mut self, cx: &mut Context<Self>) {
        if self.site_menu_open {
            self.close_transient_ui(cx);
            return;
        }
        self.close_transient_ui(cx);
        self.site_menu_open = true;
        self.emit(HostEvent::TransientUiOpened);
        cx.notify();
    }

    /// Rhythm: the surface pads `space.md`, rows/tiles sit `space.sm` apart,
    /// and each section header carries an extra `space.sm` of lead-in — so
    /// intra-section gaps read as 4px and section breaks as 8px, everywhere.
    pub(super) fn render_site_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let state = self.state.borrow();
        let actions = state.extension_actions.clone();
        let sealed = state.durable_surfaces_refused;
        drop(state);
        let menu_row = components::menu_row;
        let tile_w = components::MENU_TILE_W;
        let tile_h = components::MENU_TILE_H;

        let extension_tiles: Vec<gpui::AnyElement> = actions
            .into_iter()
            .map(|action| {
                let id = action.id.clone();
                let is_pending = self.extension_pending_id.as_deref() == Some(action.id.as_str());
                let tooltip = if action.title.is_empty() {
                    String::from("Extension")
                } else {
                    action.title.clone()
                };
                let mut tile = components::menu_tile_base(
                    ElementId::Name(format!("menu-ext-{}", action.id).into()),
                    tooltip,
                    theme,
                )
                .relative()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let bx = f32::from(event.position.x) - tile_w / 2.0;
                        let by = f32::from(event.position.y) - tile_h / 2.0;
                        this.extension_pending_id = Some(id.clone());
                        cx.notify();
                        this.emit(HostEvent::ExtensionActionClicked {
                            id: id.clone(),
                            x: bx.round(),
                            y: by.round(),
                            w: tile_w,
                            h: tile_h,
                        });
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let id = action.id.clone();
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.emit(HostEvent::ExtensionContextRequested { id: id.clone() });
                        }
                    }),
                );
                if is_pending {
                    tile = tile.child(
                        crate::icons::icon(crate::icons::LOADER, px(18.0), theme.accent)
                            .with_animation(
                                ElementId::Name(format!("extension-loader-{}", action.id).into()),
                                Animation::new(Duration::from_millis(820)).repeat(),
                                |icon, delta| {
                                    icon.with_transformation(Transformation::rotate(percentage(
                                        delta,
                                    )))
                                },
                            ),
                    );
                } else if let Some(png) = &action.icon_png {
                    tile = tile.child(
                        img(self.cached_image(png))
                            .size(px(22.0))
                            .rounded(theme.radius.xs),
                    );
                } else {
                    tile = tile.child(crate::icons::icon(
                        crate::icons::PUZZLE,
                        px(18.0),
                        theme.text_secondary,
                    ));
                }
                if !action.badge.is_empty() {
                    tile = tile.child(
                        div()
                            .absolute()
                            .right(px(5.0))
                            .bottom(px(5.0))
                            .min_w(px(14.0))
                            .h(px(14.0))
                            .px(px(3.0))
                            .rounded_full()
                            .bg(theme.badge_bg)
                            .text_size(px(8.0))
                            .text_color(theme.badge_text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(action.badge),
                    );
                }
                let pin_id = action.id.clone();
                let pin_color = if action.pinned {
                    theme.accent
                } else {
                    theme.text_muted
                };
                tile = tile.child(
                    div()
                        .id(ElementId::Name(
                            format!("menu-ext-pin-{}", action.id).into(),
                        ))
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.0))
                        .rounded(theme.radius.xs)
                        .cursor_pointer()
                        .when(action.pinned, |el| el.bg(theme.surface_active))
                        .hover(|el| el.bg(theme.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.emit(HostEvent::ExtensionPinToggled { id: pin_id.clone() });
                            }),
                        )
                        .child(crate::icons::icon(crate::icons::PIN, px(11.0), pin_color)),
                );
                tile.into_any_element()
            })
            .collect();

        components::dismiss_backdrop_on(
            "site-menu-backdrop",
            cx.listener(|this, _, _, cx| this.close_transient_ui(cx)),
        )
        .child(
            components::menu_surface(theme)
                .absolute()
                .top(px(42.0))
                .right(px(14.0))
                .w(px(296.0))
                .p(theme.space.md)
                .flex()
                .flex_col()
                .gap(theme.space.sm)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(overlay_glass::panel_probe(
                    self.overlay_glass.clone(),
                    overlay_glass::OverlayGlassSurface::SiteMenu,
                    theme.radius.lg,
                ))
                .child(
                    div()
                        .flex()
                        .gap(theme.space.sm)
                        .when(!sealed, |row| {
                            row.child(
                                components::menu_action_tile(
                                    "menu-boost",
                                    "Boost",
                                    crate::icons::SPARKLES,
                                    theme,
                                )
                                .flex_1()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.close_transient_ui(cx);
                                        this.emit(HostEvent::BoostEditorRequested);
                                    }),
                                ),
                            )
                        })
                        .child(
                            components::menu_action_tile(
                                "menu-page-info",
                                "Page Info",
                                crate::icons::INFO,
                                theme,
                            )
                            .flex_1()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.close_transient_ui(cx);
                                    this.emit(HostEvent::SiteSettingsRequested);
                                }),
                            ),
                        ),
                )
                .child(components::menu_section_header(theme, "Extensions").mt(theme.space.sm))
                .child(if extension_tiles.is_empty() {
                    // Empty state: one coherent block on the ROW grid, not a
                    // message floating beside a lone "+" tile. An inert
                    // placeholder row (muted chip + label, exact menu_row
                    // geometry) states the fact; a full-width quiet row
                    // beneath it is the affordance.
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme.space.sm)
                        .child(
                            div()
                                .h(px(components::MENU_ROW_HEIGHT))
                                .flex()
                                .items_center()
                                .gap(theme.space.md)
                                .px(theme.space.md)
                                .text_size(px(components::MENU_ROW_TEXT))
                                .text_color(theme.text_muted)
                                .child(components::menu_row_chip(
                                    crate::icons::PUZZLE,
                                    theme.text_muted,
                                    theme,
                                ))
                                .child("No extensions installed"),
                        )
                        .child(
                            menu_row(
                                "menu-manage-extensions",
                                "Add Extension",
                                crate::icons::PLUS,
                                theme,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.close_transient_ui(cx);
                                    this.emit(HostEvent::ExtensionsManage);
                                }),
                            ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme.space.sm)
                        .children(extension_tiles)
                        .child(
                            components::menu_tile(
                                "menu-manage-extensions",
                                "Manage Extensions",
                                crate::icons::PLUS,
                                theme,
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.close_transient_ui(cx);
                                    this.emit(HostEvent::ExtensionsManage);
                                }),
                            ),
                        )
                        .into_any_element()
                })
                .child(
                    menu_row(
                        "menu-developer-tools",
                        "Developer Tools",
                        crate::icons::SETTINGS,
                        theme,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_transient_ui(cx);
                            this.emit(HostEvent::GeneralCommand {
                                command: "devtools",
                            });
                        }),
                    ),
                )
                .child(components::menu_section_header(theme, "Settings").mt(theme.space.sm))
                .child(
                    menu_row("menu-find", "Find in Page", crate::icons::SEARCH, theme)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_transient_ui(cx);
                                this.emit(HostEvent::GeneralCommand { command: "find" });
                            }),
                        ),
                )
                .child(
                    menu_row(
                        "menu-extensions-page",
                        "Manage Extensions…",
                        crate::icons::PUZZLE,
                        theme,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.close_transient_ui(cx);
                            this.emit(HostEvent::ExtensionsManage);
                        }),
                    ),
                ),
        )
    }

    pub(super) fn render_space_menu(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        active_space_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let space_id = active_space_id.map(|id| id.to_string()).unwrap_or_default();
        let row = |id: &'static str, label: &'static str, glyph: &'static str| {
            components::menu_row(id, label, glyph, theme)
        };

        // Left-only dismiss (unlike the site/tab menus, right-click here is
        // inert by design — preserved from the pre-extraction behavior).
        components::dismiss_backdrop("space-menu-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_transient_ui(cx)),
            )
            .child(
                components::menu_surface(theme)
                    .absolute()
                    .left(px(12.0))
                    .top(pos.y + px(10.0))
                    .w(px(216.0))
                    .p(theme.space.sm)
                    .flex()
                    .flex_col()
                    .gap(theme.space.xs)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(overlay_glass::panel_probe(
                        self.overlay_glass.clone(),
                        overlay_glass::OverlayGlassSurface::SpaceMenu,
                        theme.radius.lg,
                    ))
                    .child(
                        row("space-menu-theme", "Appearance", crate::icons::PALETTE).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_transient_ui(cx);
                                this.toggle_theme_picker(cx);
                            }),
                        ),
                    )
                    .child(
                        row("space-menu-rename", "Rename Space", crate::icons::EXTERNAL)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let space_id = space_id.clone();
                                    move |this, _, _, cx| {
                                        this.close_transient_ui(cx);
                                        this.emit(HostEvent::SpaceRenameRequested {
                                            space_id: space_id.clone(),
                                        });
                                    }
                                }),
                            ),
                    )
                    .child(
                        row("space-menu-more", "Space Settings…", crate::icons::SETTINGS)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let space_id = space_id.clone();
                                    move |this, _, _, cx| {
                                        this.close_transient_ui(cx);
                                        this.emit(HostEvent::SpaceMenuRequested {
                                            space_id: space_id.clone(),
                                        });
                                    }
                                }),
                            ),
                    ),
            )
    }

    /// Right-click tab context menu (Split / Rename / Copy URL / Close) over a
    /// transparent dismiss backdrop, anchored at the click position.
    pub(super) fn render_tab_context_menu(
        &self,
        tab_key: crate::state::TabKey,
        pos: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        // Split-slot variant data: the item shifts
        // between "Split with active tab" / "Unsplit" / absent based on the
        // TARGET's and the ACTIVE tab's split membership.
        let (url, target_group, active_splittable, is_active_target) = {
            let s = self.state.borrow();
            let target = s.tabs.iter().find(|t| t.key == tab_key);
            let active = s
                .active_tab_id
                .as_ref()
                .and_then(|active_key| s.tabs.iter().find(|t| &t.key == active_key));
            (
                target.map(|t| t.url.clone()).unwrap_or_default(),
                target.map(|t| t.split_group).unwrap_or(0),
                active.is_some_and(|t| t.split_group == 0),
                s.active_tab_id.as_ref() == Some(&tab_key),
            )
        };
        let split_close_target = tab_key.clone();
        let split_create_target = tab_key.clone();
        let rename_target = tab_key.clone();
        let close_target = tab_key;

        // (label, glyph) — same height/text as [`components::menu_row`], kept
        // local because the ids are formatted from the label and because a
        // context menu keeps the plain glyph (no icon chip): chips are for
        // anchored panel menus, context menus stay dense.
        let row = |label: &'static str, glyph: &'static str, theme: &Theme| {
            div()
                .id(ElementId::Name(format!("tabmenu-{label}").into()))
                .flex()
                .items_center()
                .gap(theme.space.md)
                .h(px(components::MENU_ROW_HEIGHT))
                .px(theme.space.md)
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(px(components::MENU_ROW_TEXT))
                .text_color(theme.text_secondary)
                .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                .active(|s| s.bg(theme.surface_active))
                .child(crate::icons::icon(glyph, px(15.0), theme.text_muted))
                .child(div().child(label))
        };

        components::dismiss_backdrop_on(
            "tab-menu-backdrop",
            cx.listener(|this, _, _, cx| {
                this.close_tab_menu(cx);
            }),
        )
        .child(
            components::menu_surface(theme)
                .absolute()
                .left(pos.x)
                .top(pos.y)
                .w(px(210.0))
                .flex()
                .flex_col()
                .gap(theme.space.xs)
                .p(theme.space.sm)
                // Clicks inside the menu must not reach the dismiss backdrop.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Split slot: the only LAYOUT action, so it leads.
                // Absent (not disabled) when it can't apply — a disabled
                // row teaches nothing here.
                .when(target_group != 0, |menu| {
                    menu.child(row("Unsplit", crate::icons::SPLIT, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            // split_close = Phase-1 host verb for dissolve-
                            // keep-both; renames to tab_unsplit when the
                            // Phase-2 host contract lands.
                            this.emit(HostEvent::SplitClose {
                                target: split_close_target.clone(),
                            });
                            this.close_tab_menu(cx);
                        }),
                    ))
                })
                .when(
                    target_group == 0 && !is_active_target && active_splittable,
                    |menu| {
                        menu.child(
                            row("Split with active tab", crate::icons::SPLIT, theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let target = split_create_target.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.emit(HostEvent::SplitCreate {
                                            target: target.clone(),
                                        });
                                        this.close_tab_menu(cx);
                                    }
                                }),
                            ),
                        )
                    },
                )
                .child(
                    row("Rename Tab", crate::icons::EXTERNAL, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let target = rename_target.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                // Round-trips to the host, which seeds the editor
                                // (begin_tab_rename) + steals key focus.
                                this.emit(HostEvent::TabRenameRequested {
                                    target: target.clone(),
                                });
                                this.close_tab_menu(cx);
                            }
                        }),
                    ),
                )
                .child(row("Copy URL", crate::icons::LINK, theme).on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let url = url.clone();
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !url.is_empty() {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                            }
                            this.close_tab_menu(cx);
                        }
                    }),
                ))
                .child(row("Close Tab", crate::icons::X, theme).on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let target = close_target.clone();
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.emit(HostEvent::TabClosed {
                                target: target.clone(),
                            });
                            this.close_tab_menu(cx);
                        }
                    }),
                )),
        )
    }
}
