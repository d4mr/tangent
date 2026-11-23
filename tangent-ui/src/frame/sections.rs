//! Sidebar list sections: the reading list — [`SidebarView`] render
//! helpers (E5a). Section collapse/overflow flags live on the view.

use super::*;
use crate::host_event::HostEvent;
use crate::theme::InkRole;

/// The section's accessible name (and its header's).
pub(super) const READING_LIST_LABEL: &str = "Reading list";

/// How many rows the section shows until "more" is pressed.
const READING_LIST_CAP: usize = 6;

/// The rows the section shows of `len`, and what its "more" row offers.
fn reading_list_extent(len: usize, show_all: bool) -> (usize, Option<usize>) {
    if show_all {
        return (len, None);
    }
    (READING_LIST_CAP.min(len), Some(len.saturating_sub(READING_LIST_CAP)).filter(|more| *more > 0))
}

/// A row's mark-read control, named for what a press does.
pub(super) fn reading_mark_label(title: &str, is_read: bool) -> String {
    format!("Mark {title} as {}", if is_read { "unread" } else { "read" })
}

pub(super) fn reading_remove_label(title: &str) -> String {
    format!("Remove {title} from Reading list")
}

/// What a row shows: the title (its URL while it has none), the host and
/// the host's first letter.
fn reading_row_text(entry: &crate::state::ReadingListEntry) -> (String, String, String) {
    let host = format_url(&entry.url);
    let title = if entry.title.is_empty() { entry.url.clone() } else { entry.title.clone() };
    let monogram = host.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    (title, host, monogram)
}

/// A press on the section the sidebar view keeps the state of.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ReadingListPress {
    ToggleCollapsed,
    ShowAll,
}

/// The section as it is drawn.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingListProjection {
    pub collapsed: bool,
    pub unread: usize,
    pub rows: Vec<ReadingListRow>,
    pub more: Option<usize>,
}

#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadingListRow {
    pub url: String,
    pub title: String,
    pub host: String,
    pub monogram: String,
    pub is_read: bool,
}

impl SidebarView {
    /// The header's press: fold or unfold, a fold forgetting "more".
    fn toggle_reading_list(&mut self, cx: &mut Context<Self>) {
        self.rl_collapsed = !self.rl_collapsed;
        if self.rl_collapsed {
            self.rl_show_all = false;
        }
        cx.notify();
    }

    fn show_all_reading_list(&mut self, cx: &mut Context<Self>) {
        self.rl_show_all = true;
        cx.notify();
    }

    /// The section for the sidebar: none while it has nothing to show, or in a
    /// sealed window (no durable surfaces).
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn reading_list_projection(&self) -> Option<ReadingListProjection> {
        let state = self.state.borrow();
        if state.reading_list.is_empty() || state.seal.refuses_durable() {
            return None;
        }
        let list = &state.reading_list;
        let (visible, more) = reading_list_extent(list.len(), self.rl_show_all);
        let rows = list
            .iter()
            .take(visible)
            .map(|entry| {
                let (title, host, monogram) = reading_row_text(entry);
                ReadingListRow { url: entry.url.clone(), title, host, monogram, is_read: entry.is_read }
            })
            .collect();
        Some(ReadingListProjection {
            collapsed: self.rl_collapsed,
            unread: list.iter().filter(|entry| !entry.is_read).count(),
            rows,
            more,
        })
    }

    #[cfg(feature = "secant-overlay")]
    pub(crate) fn reading_list_from_chrome(&mut self, press: ReadingListPress, cx: &mut Context<Self>) {
        match press {
            ReadingListPress::ToggleCollapsed => self.toggle_reading_list(cx),
            ReadingListPress::ShowAll => self.show_all_reading_list(cx),
        }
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
            return div().id("rl-section");
        }
        let unread = list.iter().filter(|e| !e.is_read).count();
        let collapsed = self.rl_collapsed;
        let (visible, more) = reading_list_extent(list.len(), self.rl_show_all);

        // Header: label + unread chip + hover chevron; whole row toggles collapse.
        let mut header = div()
            .id("rl-header")
            .role(gpui::Role::Button)
            .aria_label(READING_LIST_LABEL)
            .aria_expanded(!collapsed)
            .group("rl-header")
            .flex()
            .items_center()
            .h(px(24.0))
            .px(theme.space.md)
            .cursor_pointer()
            .child(
                components::section_header(theme, "Reading list")
                    .group_hover("rl-header", |s| s.text_color(theme.text_secondary)),
            );
        if unread > 0 {
            header = header.child(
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
                    .text_size(theme.text.caption)
                    .text_color(theme.text_secondary)
                    .child(format!("{unread}")),
            );
        }
        header = header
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
                .group_hover("rl-header", |s| s.visible()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_reading_list(cx)),
            );

        // flex_none: this section is a scroll-region child now — it must
        // keep its content height, never compress to fit the viewport.
        // LEADING pad (separation from the saved rows above), never
        // trailing: the divider beneath owns its own symmetric spacing and
        // a section pb would stack on it (vertical rhythm).
        let mut section = div()
            .id("rl-section")
            .role(gpui::Role::Group)
            .aria_label(READING_LIST_LABEL)
            .flex_none()
            .flex()
            .flex_col()
            .pt(theme.space.md)
            .child(header);
        if !collapsed {
            for entry in list.iter().take(visible) {
                section = section.child(self.render_reading_list_row(entry, cx));
            }
            if let Some(overflow) = more {
                section = section.child(
                    div()
                        .id("rl-overflow")
                        .role(gpui::Role::Button)
                        .aria_label(format!("{overflow} more"))
                        .h(px(24.0))
                        .px(theme.space.md)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme.text.caption)
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_secondary))
                        .child(format!("＋ {overflow} more"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.show_all_reading_list(cx)),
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
        let (title, host, mono) = reading_row_text(entry);
        let (mark_label, remove_label) = (reading_mark_label(&title, is_read), reading_remove_label(&title));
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
                    .text_size(theme.text.caption)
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
            .role(gpui::Role::Button)
            .aria_label(title.clone())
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
                    .text_size(theme.text.caption)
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
                        .role(gpui::Role::Button)
                        .aria_label(mark_label)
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
                        .role(gpui::Role::Button)
                        .aria_label(remove_label)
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
