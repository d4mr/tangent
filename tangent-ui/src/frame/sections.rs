//! Sidebar list sections: the shared section disclosure, the Favourites
//! empty state, the reading list — [`SidebarView`] render helpers (E5a).
//! Section collapse/overflow flags live on the view.

use super::*;
use crate::host_event::HostEvent;
use crate::theme::InkRole;

impl SidebarView {
    /// A section's disclosure row: small-caps label, a count chip when
    /// `count` is nonzero, and a chevron the hover reveals. The caller
    /// attaches the toggle.
    pub(super) fn section_header(
        &self,
        id: &'static str,
        label: &'static str,
        collapsed: bool,
        count: usize,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme_tokens();
        div()
            .id(id)
            .group(id)
            .flex()
            .items_center()
            .h(px(24.0))
            .px(theme.space.md)
            .cursor_pointer()
            .child(
                div()
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .group_hover(id, |s| s.text_color(theme.text_secondary))
                    .child(label),
            )
            .when(count > 0, |header| {
                header.child(
                    div()
                        .ml(theme.space.sm)
                        .h(px(14.0))
                        .min_w(px(14.0))
                        .px(theme.space.sm)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme.radius.full)
                        .bg(theme.surface_hover)
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_secondary)
                        .child(format!("{count}")),
                )
            })
            .child(div().flex_1())
            .child(
                crate::icons::icon(
                    if collapsed {
                        crate::icons::CHEVRON_RIGHT
                    } else {
                        crate::icons::CHEVRON_DOWN
                    },
                    px(12.0),
                    theme.text_muted,
                )
                .invisible()
                .group_hover(id, |s| s.visible()),
            )
    }

    /// An expanded section with nothing in it says so, one quiet line on
    /// the header's axis.
    pub(super) fn section_empty(&self, label: &'static str) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        div()
            .flex()
            .items_center()
            .h(px(24.0))
            .px(theme.space.md)
            .text_size(theme.text.sidebar_row)
            .text_color(theme.text_disabled)
            .child(label)
    }

    pub(super) fn render_reading_list_section(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // Per-column tokens (theme_tokens): the reading list renders inside a
        // swipe-sheet column and must carry that COLUMN's ink.
        let theme = self.theme_tokens();
        let theme = &theme;
        let list = self.state.borrow().reading_list.clone();
        if list.is_empty() {
            return div();
        }
        let unread = list.iter().filter(|e| !e.is_read).count();
        let collapsed = self.rl_collapsed;
        let cap = 6usize;
        let show_all = self.rl_show_all;
        let overflow = list.len().saturating_sub(cap);

        let header = self
            .section_header("rl-header", "READING LIST", collapsed, unread)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.rl_collapsed = !this.rl_collapsed;
                    if this.rl_collapsed {
                        this.rl_show_all = false;
                    }
                    cx.notify();
                }),
            );

        // flex_none: this section is a scroll-region child now — it must
        // keep its content height, never compress to fit the viewport.
        // LEADING pad (separation from the saved rows above), never
        // trailing: the divider beneath owns its own symmetric spacing and
        // a section pb would stack on it (vertical rhythm).
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .pt(theme.space.md)
            .child(header);
        if !collapsed {
            let visible = if show_all {
                list.len()
            } else {
                cap.min(list.len())
            };
            for entry in list.iter().take(visible) {
                section = section.child(self.render_reading_list_row(entry, cx));
            }
            if overflow > 0 && !show_all {
                section = section.child(
                    div()
                        .id("rl-overflow")
                        .h(px(24.0))
                        .px(theme.space.md)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_secondary))
                        .child(format!("＋ {overflow} more"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.rl_show_all = true;
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        section
    }

    /// One reading-list entry row: favicon/monogram + title + host, with hover
    /// ✓/✕ controls. Read entries dim one ramp step; the row click opens.
    pub(super) fn render_reading_list_row(
        &self,
        entry: &crate::state::ReadingListEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let theme = &theme;
        let is_read = entry.is_read;
        let url = entry.url.clone();
        let host = format_url(&url);
        let title = if entry.title.is_empty() {
            url.clone()
        } else {
            entry.title.clone()
        };
        let mono = host
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let (title_role, host_ink, fav_op) = if is_read {
            (InkRole::RowTitleDormant, theme.text_disabled, 0.45)
        } else {
            (InkRole::RowTitleInactive, theme.text_muted, 1.0)
        };

        // Favicon slot (monogram fallback — never the globe) with unread dot.
        let mut slot = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(theme.space.md)
            .child(
                div()
                    .size(px(16.0))
                    .rounded_full()
                    .bg(theme.surface_hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(fav_op)
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child(mono),
            );
        if !is_read {
            slot = slot.child(
                div()
                    .absolute()
                    .top(px(-1.0))
                    .right(px(-1.0))
                    .size(px(4.0))
                    .rounded_full()
                    .bg(theme.accent),
            );
        }

        let url_open = url.clone();
        let url_read = url.clone();
        let url_remove = url.clone();
        div()
            .id(ElementId::Name(format!("rl-{url}").into()))
            .group("rl-row")
            .relative()
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            // Same plate geometry as components::sidebar_row: edges on the
            // shared sidebar gutter line, content topped back up to md.
            .mx(components::sidebar_gutter_inset(theme))
            .px(theme.space.md - components::sidebar_gutter_inset(theme))
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .hover(|s| s.bg(theme.surface_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.bridge.emit(HostEvent::ReadingListOpen {
                        url: url_open.clone(),
                    });
                }),
            )
            .child(slot)
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(theme.ink(title_role))
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .ml(theme.space.sm)
                    .max_w(px(88.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(theme.text.section_header)
                    .text_color(host_ink)
                    .group_hover("rl-row", |s| s.invisible())
                    .child(host),
            )
            // Hover controls: ✓ mark read/unread, ✕ remove. right() is
            // relative to the gutter-inset row edge, so md - gutter keeps
            // the controls on the same absolute axis as before.
            .child(
                div()
                    .absolute()
                    .right(theme.space.md - components::sidebar_gutter_inset(theme))
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    .invisible()
                    .group_hover("rl-row", |s| s.visible())
                    .child(
                        components::row_control(
                            theme,
                            "rl-read",
                            crate::icons::CHECK,
                            if is_read {
                                theme.accent
                            } else {
                                theme.text_muted
                            },
                        )
                        .group("rl-read-ctl")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.bridge.emit(HostEvent::ReadingListMarkRead {
                                    url: url_read.clone(),
                                    read: !is_read,
                                });
                            }),
                        ),
                    )
                    .child(
                        components::row_control(
                            theme,
                            "rl-remove",
                            crate::icons::X,
                            theme.text_muted,
                        )
                        .group("rl-remove-ctl")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.bridge.emit(HostEvent::ReadingListRemove {
                                    url: url_remove.clone(),
                                });
                            }),
                        ),
                    ),
            )
    }
}
