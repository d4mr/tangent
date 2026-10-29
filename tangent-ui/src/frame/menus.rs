//! Transient menus: the site controls.

use super::*;
use crate::host_event::HostEvent;

impl BrowserFrame {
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
                    tile = tile.child(img(png.clone()).size(px(22.0)).rounded(theme.radius.xs));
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
                    // The labeled quick action spans the available row width.
                    div().flex().gap(theme.space.sm).child(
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
                                this.emit(HostEvent::SiteSettingsRequested {
                                    page: None,
                                    anchor: None,
                                });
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
                        cx.listener(|this, _, window, cx| {
                            this.close_transient_ui(cx);
                            this.run_command(crate::commands::Command::DeveloperTools, window, cx);
                        }),
                    ),
                )
                .child(components::menu_section_header(theme, "Settings").mt(theme.space.sm))
                .child(
                    menu_row("menu-find", "Find in Page", crate::icons::SEARCH, theme)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.close_transient_ui(cx);
                                this.run_command(crate::commands::Command::FindInPage, window, cx);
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
}
