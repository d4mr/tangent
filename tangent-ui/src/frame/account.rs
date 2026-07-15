//! Account chip and account popover — [`SidebarView`] surfaces (E5a). The
//! popover open-latch (`acct_popover`) lives on the view; note that its
//! dismiss backdrop now clips to the sidebar (the chip is parked dead code,
//! so the surface is currently unreachable — see the render note in
//! sidebar.rs).

use super::*;
use crate::host_event::HostEvent;

impl SidebarView {
    #[allow(dead_code)]
    pub(super) fn render_account_chip(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let account = self.state.borrow().account.clone();
        let held = self.acct_popover;

        let mut chip = div()
            .id("account-chip")
            .group("account-chip")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.0))
            .rounded(theme.radius.md);
        if held {
            chip = chip.bg(theme.surface_active);
        } else {
            chip = chip.hover(|s| s.bg(theme.surface_hover));
        }

        let Some(account) = account else {
            // Loading: an inert seat disc, no glyph, no cursor, no listeners.
            return chip
                .child(div().size(px(18.0)).rounded_full().bg(theme.surface_hover))
                .into_any_element();
        };

        if !account.signed_in {
            // Signed-out seat + hover popover explaining the side effect.
            return chip
                .cursor_pointer()
                .child(crate::icons::icon(
                    crate::icons::USER_ROUND,
                    px(16.0),
                    theme.text_muted,
                ))
                .child(
                    components::menu_surface(theme)
                        .absolute()
                        .bottom(px(30.0))
                        .left_0()
                        .px(px(10.0))
                        .py(theme.space.sm)
                        .invisible()
                        .group_hover("account-chip", |s| s.visible())
                        // One quiet line — not a two-line pitch (review #4 P1).
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_size(theme.text.sidebar_row)
                                .text_color(theme.text_secondary)
                                .child("Sign in to sync"),
                        ),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| {
                        this.bridge.emit(HostEvent::AccountSignin);
                    }),
                )
                .into_any_element();
        }

        // Signed in: avatar or monogram, plus a Paused/Error dot.
        let mono = account
            .name
            .chars()
            .next()
            .or_else(|| account.email.chars().next())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let face: gpui::AnyElement = if let Some(png) = &account.avatar_png {
            let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            img(image)
                .size(px(18.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .into_any_element()
        } else {
            div()
                .size(px(18.0))
                .rounded_full()
                .bg(theme.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text.section_header)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(mono)
                .into_any_element()
        };
        chip = chip.cursor_pointer().child(face).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.acct_popover = !this.acct_popover;
                cx.notify();
            }),
        );
        if matches!(
            account.sync_state,
            crate::state::SyncState::Paused | crate::state::SyncState::Error
        ) {
            chip = chip.child(
                div()
                    .absolute()
                    .bottom(px(2.0))
                    .right(px(2.0))
                    .size(px(6.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.edge_bg)
                    .bg(theme.badge_bg),
            );
        }
        chip.into_any_element()
    }

    pub(super) fn render_account_popover(
        &self,
        account: &crate::state::Account,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let profile_name = BROWSER.with(|b| {
            let b = b.borrow();
            let aid = self.state.borrow().active_space_id;
            b.spaces
                .iter()
                .find(|s| Some(s.id) == aid)
                .map(|s| s.profile_name.clone())
                .unwrap_or_default()
        });
        let mono = account
            .name
            .chars()
            .next()
            .or_else(|| account.email.chars().next())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let (dot, sync_label, sync_action): (gpui::Hsla, &str, Option<HostEvent>) =
            match account.sync_state {
                crate::state::SyncState::On => (theme.accent, "Sync on", None),
                crate::state::SyncState::Off => (theme.text_disabled, "Sync off", None),
                crate::state::SyncState::Paused => (
                    theme.badge_bg,
                    "Sync paused — sign in again",
                    Some(HostEvent::AccountSignin),
                ),
                crate::state::SyncState::Error => (
                    theme.badge_bg,
                    "Sync error — check settings",
                    Some(HostEvent::AccountSettings),
                ),
            };
        let avatar: gpui::AnyElement = if let Some(png) = &account.avatar_png {
            let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            img(image)
                .size(px(32.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .into_any_element()
        } else {
            div()
                .size(px(32.0))
                .rounded_full()
                .bg(theme.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text.space_title)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(mono)
                .into_any_element()
        };
        let name_line = if account.name.is_empty() {
            account.email.clone()
        } else {
            account.name.clone()
        };

        // Full-window dismiss backdrop (left-only, preserved).
        components::dismiss_backdrop("acct-popover-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.acct_popover = false;
                    cx.notify();
                }),
            )
            .child(
                components::menu_surface(theme)
                    .absolute()
                    .left(theme.space.md)
                    .bottom(px(44.0))
                    .w(px(260.0))
                    .flex()
                    .flex_col()
                    .p(theme.space.xs)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Identity block.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.md)
                            .h(px(52.0))
                            .px(px(10.0))
                            .child(avatar)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(theme.text.sidebar_row)
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(name_line),
                                    )
                                    .when(!account.name.is_empty(), |c| {
                                        c.child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(theme.text.section_header)
                                                .text_color(theme.text_muted)
                                                .child(account.email.clone()),
                                        )
                                    }),
                            ),
                    )
                    .child(components::separator(theme))
                    // Sync status row.
                    .child({
                        let mut row = div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(theme.radius.sm)
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_secondary)
                            .child(div().size(px(6.0)).rounded_full().bg(dot))
                            .child(sync_label.to_string());
                        if let Some(action) = sync_action {
                            row = row
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.bridge.emit(action.clone());
                                        this.acct_popover = false;
                                        cx.notify();
                                    }),
                                );
                        }
                        row
                    })
                    // Account settings.
                    .child(
                        div()
                            .id("acct-settings")
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_secondary)
                            .child(crate::icons::icon(
                                crate::icons::SETTINGS,
                                px(13.0),
                                theme.text_muted,
                            ))
                            .child("Account settings")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.bridge.emit(HostEvent::AccountSettings);
                                    this.acct_popover = false;
                                    cx.notify();
                                }),
                            ),
                    )
                    // Profile caption — the account↔profile reconciliation line.
                    .when(!profile_name.is_empty(), |p| {
                        p.child(
                            div()
                                .h(px(22.0))
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(format!("For the \u{201c}{profile_name}\u{201d} profile")),
                        )
                    }),
            )
    }
}
