//! Sidebar list sections: reading list and notes — [`SidebarView`] render
//! helpers (E5a). Section collapse/overflow flags live on the view; note
//! open/delete route to the root (editors.rs owns the capture panel) via
//! [`SidebarEvent`].

use super::*;
use crate::host_event::HostEvent;

impl SidebarView {
    pub(super) fn render_reading_list_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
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

        // Header: label + unread chip + hover chevron; whole row toggles collapse.
        let mut header = div()
            .id("rl-header")
            .group("rl-header")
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
                    .group_hover("rl-header", |s| s.text_color(theme.text_secondary))
                    .child("READING LIST"),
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
                    .text_size(theme.text.section_header)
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
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .pb(theme.space.md)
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
    ) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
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
        let (title_ink, host_ink, fav_op) = if is_read {
            (theme.text_muted, theme.text_disabled, 0.45)
        } else {
            (theme.text_secondary, theme.text_muted, 1.0)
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
            .px(theme.space.md)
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
                    .text_color(title_ink)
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
            // Hover controls: ✓ mark read/unread, ✕ remove.
            .child(
                div()
                    .absolute()
                    .right(theme.space.md)
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    .invisible()
                    .group_hover("rl-row", |s| s.visible())
                    .child(
                        div()
                            .id("rl-read")
                            .group("rl-read-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::CHECK,
                                px(13.0),
                                if is_read {
                                    theme.accent
                                } else {
                                    theme.text_muted
                                },
                            ))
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
                        div()
                            .id("rl-remove")
                            .group("rl-remove-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::X,
                                px(13.0),
                                theme.text_muted,
                            ))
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

    pub(super) fn render_notes_section(
        &self,
        space_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        // The shelf lists ONE space's notes — `state.notes` is the whole
        // displayed profile's union, space-tagged; the swipe sheet renders a
        // neighbor space's column from the same pool, so the column's space
        // id arrives as a parameter rather than reading active_space_id.
        let notes: Vec<crate::state::Note> = {
            let state = self.state.borrow();
            space_id
                .map(|id| {
                    state
                        .notes
                        .iter()
                        .filter(|note| note.space_id == id)
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        if notes.is_empty() {
            return div();
        }
        let collapsed = self.nt_collapsed;
        let cap = 4usize;
        let show_all = self.nt_show_all;
        let overflow = notes.len().saturating_sub(cap);
        let open_id = self.state.borrow().note_editor.as_ref().map(|e| e.id);

        // Header: NOTES label + hover ＋ (create) + hover chevron (collapse).
        let header = div()
            .id("nt-header")
            .group("nt-header")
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
                    .group_hover("nt-header", |s| s.text_color(theme.text_secondary))
                    .child("NOTES"),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("nt-new")
                    .group("nt-new-ctl")
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.sm)
                    .invisible()
                    .group_hover("nt-header", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .child(crate::icons::icon(
                        crate::icons::PLUS,
                        px(13.0),
                        theme.text_muted,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.bridge.emit(HostEvent::NoteCreate);
                        }),
                    ),
            )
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
                .group_hover("nt-header", |s| s.visible()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.nt_collapsed = !this.nt_collapsed;
                    if this.nt_collapsed {
                        this.nt_show_all = false;
                    }
                    cx.notify();
                }),
            );

        // flex_none: this section is a scroll-region child now — it must
        // keep its content height, never compress to fit the viewport.
        let mut section = div()
            .flex_none()
            .flex()
            .flex_col()
            .pb(theme.space.md)
            .child(header);
        if !collapsed {
            let visible = if show_all {
                notes.len()
            } else {
                cap.min(notes.len())
            };
            for note in notes.iter().take(visible) {
                section = section.child(self.render_note_row(note, open_id == Some(note.id), cx));
            }
            if overflow > 0 && !show_all {
                section = section.child(
                    div()
                        .id("nt-overflow")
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
                                this.nt_show_all = true;
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        section
    }

    /// One note row: sticky-note glyph + title (Untitled fallback), hover ✕
    /// delete. Click opens the capture panel locally + notifies the host. The
    /// row whose panel is open wears the loaded-tab `surface_active` treatment.
    pub(super) fn render_note_row(
        &self,
        note: &crate::state::Note,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let id = note.id;
        let title = if note.title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            note.title.clone()
        };
        let title_ink = if note.title.trim().is_empty() {
            theme.text_muted
        } else {
            theme.text_secondary
        };
        let mut row = div()
            .id(ElementId::Name(format!("nt-{id}").into()))
            .group("nt-row")
            .relative()
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            .px(theme.space.md)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| {
                    // The capture panel is root-owned (editors.rs).
                    cx.emit(SidebarEvent::OpenNote(id));
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .mr(theme.space.md)
                    .child(crate::icons::icon(
                        crate::icons::STICKY_NOTE,
                        px(13.0),
                        theme.text_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(title_ink)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .ml(theme.space.sm)
                    .flex()
                    .items_center()
                    .invisible()
                    .group_hover("nt-row", |s| s.visible())
                    .child(
                        div()
                            .id("nt-del")
                            .group("nt-del-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::X,
                                px(13.0),
                                theme.text_muted,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    // Root-owned: also closes the capture
                                    // panel if this note is open in it.
                                    cx.emit(SidebarEvent::DeleteNote(id));
                                }),
                            ),
                    ),
            );
        if selected {
            row = row.bg(theme.surface_active);
        } else {
            row = row.hover(|s| s.bg(theme.surface_hover));
        }
        row
    }
}
