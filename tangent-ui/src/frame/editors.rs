//! Note and boost editors (open/save/close + rendering).

use super::*;
use crate::host_event::HostEvent;

impl BrowserFrame {
    /// Keystrokes while the boost (per-site CSS) editor is open. Cmd+Enter or
    /// Cmd+S saves; Escape closes without saving; Enter inserts a newline;
    /// printable chars + Backspace edit the CSS buffer.
    pub(super) fn handle_boost_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => self.close_boost_editor(cx),
            "enter" | "return" if modifiers.platform => self.save_boost(cx),
            "s" if modifiers.platform => self.save_boost(cx),
            "enter" | "return" => {
                if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                    b.css.push('\n');
                }
                cx.notify();
            }
            "backspace" => {
                if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                    b.css.pop();
                }
                cx.notify();
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                        b.css.push_str(key_char);
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Commit the boost editor: emit boost_saved (host persists + re-injects
    /// live). §1.5 — the panel STAYS open; the seeded baseline advances (Save
    /// goes inert again) and the button flashes "Saved" for 800ms. The page
    /// updating live is the real confirmation.
    pub(super) fn save_boost(&mut self, cx: &mut Context<Self>) {
        let payload = {
            let mut state = self.state.borrow_mut();
            state.boost_editor.as_mut().map(|b| {
                b.seeded_css = b.css.clone();
                b.saved_flash = Some(std::time::Instant::now());
                (b.origin.clone(), b.css.clone(), b.enabled)
            })
        };
        if let Some((origin, css, enabled)) = payload {
            self.emit(HostEvent::BoostSaved {
                origin,
                css,
                enabled,
            });
        }
        cx.notify();
    }

    /// Close the boost editor without saving; hand key focus back to the page.
    pub(super) fn close_boost_editor(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().boost_editor = None;
        self.emit(HostEvent::RenameEnded);
        cx.notify();
    }

    // --- Notes (per-space quick capture) ------------------------------------

    /// Open the capture panel for a note whose body GPUI already holds — instant,
    /// no round-trip. Closes the boost panel first (one floating panel at a time).
    pub(super) fn open_note_local(&mut self, id: uuid::Uuid, cx: &mut Context<Self>) {
        let seed = {
            let s = self.state.borrow();
            s.notes.iter().find(|n| n.id == id).map(|n| {
                if n.body.is_empty() {
                    n.title.clone()
                } else {
                    format!("{}\n{}", n.title, n.body)
                }
            })
        };
        let Some(seed) = seed else { return };
        {
            let mut s = self.state.borrow_mut();
            s.boost_editor = None;
            s.note_editor = Some(crate::state::NoteEditor {
                id,
                flushed: seed.clone(),
                buffer: seed,
                opened_at: std::time::Instant::now(),
                last_edit: None,
                save_pulse: None,
                closing: None,
            });
        }
        // Grab key focus for the note (a DEDICATED event — NOT
        // boost_editor_requested, which would open a competing boost panel that
        // steals keys since on_key_down checks boost before note).
        self.blink_on = true;
        self.start_caret_blink(cx);
        self.emit(HostEvent::NoteFocusRequested);
        self.emit(HostEvent::NoteOpen { id: id.to_string() });
        cx.notify();
    }

    /// Emit note_save for the open editor if its buffer diverged from `flushed`,
    /// splitting title (first line, trimmed) from body. Advances `flushed`.
    pub(super) fn flush_note(&mut self) {
        let payload = {
            let mut s = self.state.borrow_mut();
            match s.note_editor.as_mut() {
                Some(e) if e.buffer != e.flushed => {
                    e.flushed = e.buffer.clone();
                    e.last_edit = None;
                    e.save_pulse = Some(std::time::Instant::now());
                    let (title, body) = match e.buffer.split_once('\n') {
                        Some((t, b)) => (t.trim().to_string(), b.to_string()),
                        None => (e.buffer.trim().to_string(), String::new()),
                    };
                    Some((e.id, title, body))
                }
                _ => None,
            }
        };
        if let Some((id, title, body)) = payload {
            self.emit(HostEvent::NoteSave {
                id: id.to_string(),
                title,
                body,
            });
        }
    }

    /// Close the capture panel: flush first, then hand key focus back. A
    /// pristine-empty note (never saved, all whitespace) is deleted, not saved.
    pub(super) fn close_note_editor(&mut self, cx: &mut Context<Self>) {
        let pristine_empty = {
            let s = self.state.borrow();
            s.note_editor
                .as_ref()
                .map(|e| e.buffer.trim().is_empty() && e.flushed.trim().is_empty())
                .unwrap_or(false)
        };
        let id = self.state.borrow().note_editor.as_ref().map(|e| e.id);
        if pristine_empty {
            if let Some(id) = id {
                self.emit(HostEvent::NoteDelete { id: id.to_string() });
            }
        } else {
            self.flush_note();
        }
        self.state.borrow_mut().note_editor = None;
        self.emit(HostEvent::RenameEnded);
        cx.notify();
    }

    /// Delete a note (row ✕ / footer). Closes the panel if it held that id.
    pub(super) fn delete_note(&mut self, id: uuid::Uuid, cx: &mut Context<Self>) {
        let closes_panel = self
            .state
            .borrow()
            .note_editor
            .as_ref()
            .map(|e| e.id == id)
            .unwrap_or(false);
        self.emit(HostEvent::NoteDelete { id: id.to_string() });
        if closes_panel {
            self.state.borrow_mut().note_editor = None;
            self.emit(HostEvent::RenameEnded);
        }
        cx.notify();
    }

    /// Keystrokes while the note capture panel is open (append-at-EOF, the boost
    /// contract). ⌘↵/⌘S/⎋ flush + close; Enter inserts newline; edits touch the
    /// buffer + arm the autosave debounce.
    pub(super) fn handle_note_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => {
                self.close_note_editor(cx);
                return;
            }
            "enter" | "return" if modifiers.platform => {
                self.close_note_editor(cx);
                return;
            }
            "s" if modifiers.platform => {
                self.close_note_editor(cx);
                return;
            }
            "enter" | "return" => {
                if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                    e.buffer.push('\n');
                    e.last_edit = Some(std::time::Instant::now());
                }
            }
            "backspace" => {
                if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                    e.buffer.pop();
                    e.last_edit = Some(std::time::Instant::now());
                }
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                        e.buffer.push_str(key_char);
                        e.last_edit = Some(std::time::Instant::now());
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn render_boost_editor(
        &self,
        editor: &crate::state::BoostEditor,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let top = edge + theme.metrics.top_bar_height + px(12.0);
        let origin = editor.origin.clone();
        let enabled = editor.enabled;
        let caret_on = self.blink_on;
        // §1.6 open bloom: fade 0→1 and rise 8px over 140ms EASE_OUT_CUBIC; the
        // identity bar unfurls its insets from the panel's mid-line to 12px.
        let t = (editor.opened_at.elapsed().as_secs_f32() * 1000.0 / 140.0).min(1.0);
        let bloom_e = eased_out_cubic(t);
        let rise = px(8.0 * (1.0 - bloom_e));
        let bar_inset = px(12.0 + 150.0 * (1.0 - bloom_e));
        // §1.5 Save affordances: pristine (nothing changed since the seed) makes
        // Save inert; a fresh save flashes "Saved" for 800ms.
        let dirty = editor.css != editor.seeded_css;
        let saved_flash = editor
            .saved_flash
            .map(|s| s.elapsed().as_millis() < 800)
            .unwrap_or(false);
        components::menu_surface(theme)
            .absolute()
            .right(edge + px(12.0))
            .top(top + rise)
            .w(px(420.0))
            .opacity(bloom_e)
            .rounded(theme.radius.lg)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Accent identity bar — the same vocabulary as split-group / drop caret.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(bar_inset)
                    .bottom(bar_inset)
                    .w(px(2.0))
                    .rounded_full()
                    .bg(theme.accent),
            )
            // Header: BOOST kicker + origin + enable toggle.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .h(px(52.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::icons::icon(
                        crate::icons::SLIDERS,
                        px(15.0),
                        theme.accent,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme.text.section_header)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child("BOOST"),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(theme.text.space_title)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(format_url(&origin)),
                            ),
                    )
                    // Enable toggle — a 32×18 pill with a punched-through knob
                    //. Flipping emits boost_toggled immediately (host
                    // reinjects live); it does not wait for Save.
                    .child(
                        div()
                            .id("boost-toggle")
                            .flex()
                            .items_center()
                            .w(px(32.0))
                            .h(px(18.0))
                            .p(px(2.0))
                            .rounded(theme.radius.full)
                            .cursor_pointer()
                            .when(enabled, |s| s.justify_end().bg(theme.accent))
                            .when(!enabled, |s| {
                                s.bg(theme.input_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let origin = origin.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let now = !enabled;
                                        if let Some(b) =
                                            this.state.borrow_mut().boost_editor.as_mut()
                                        {
                                            b.enabled = now;
                                        }
                                        this.emit(HostEvent::BoostToggled {
                                            origin: origin.clone(),
                                            enabled: now,
                                        });
                                        cx.notify();
                                    }
                                }),
                            )
                            // Knob: the panel's own surface punched through the
                            // track — self-contrasting in both appearances.
                            .child(div().size(px(14.0)).rounded_full().bg(theme.palette_bg)),
                    ),
            )
            // CSS code field (mono, editable). §1.4: quiet input bg, 1.5 line
            // height, rendered line-by-line with the caret riding the end of the
            // buffer (this is an append editor — the cursor is always at EOF).
            .child({
                let mut field = div()
                    .mx(px(14.0))
                    .my(px(12.0))
                    .p(px(10.0))
                    .h(px(220.0))
                    .flex()
                    .flex_col()
                    .rounded(theme.radius.md)
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(if editor.css.is_empty() {
                        theme.border
                    } else {
                        theme.accent.alpha(0.55)
                    })
                    .overflow_hidden()
                    .font_family("SF Mono")
                    .text_size(theme.text.code_text)
                    .line_height(px(18.0));
                let caret = |on: bool| {
                    div().w(px(2.0)).h(px(14.0)).rounded(px(1.0)).bg(if on {
                        theme.text_primary
                    } else {
                        theme.text_primary.alpha(0.0)
                    })
                };
                if editor.css.is_empty() {
                    // Placeholder: a real, working example that teaches the
                    // feature in five words. Caret sits before it.
                    field = field
                        .text_color(theme.text_muted)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(caret(caret_on))
                                .child("/* CSS for every page on this origin */"),
                        )
                        .child("img { filter: grayscale(1); }");
                } else {
                    field = field.text_color(theme.text_primary);
                    let lines: Vec<&str> = editor.css.split('\n').collect();
                    let last = lines.len().saturating_sub(1);
                    for (i, line) in lines.iter().enumerate() {
                        let mut row = div().flex().items_center().child(line.to_string());
                        if i == last {
                            row = row.child(caret(caret_on));
                        }
                        field = field.child(row);
                    }
                }
                field
            })
            // Footer: hint + Close + Save.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(40.0))
                    .px(px(14.0))
                    .border_t_1()
                    .border_color(theme.border)
                    // Keycap hints (review #3 P2-14): each key in a chip.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(components::Keycap::new("⌘↵ Save", theme))
                            .child(components::Keycap::new("⎋ Close", theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.md)
                            .child(
                                div()
                                    .id("boost-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .rounded(theme.radius.md)
                                    .cursor_pointer()
                                    .text_size(theme.text.sidebar_row)
                                    .text_color(theme.text_secondary)
                                    .hover(|s| {
                                        s.bg(theme.surface_hover).text_color(theme.text_primary)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.close_boost_editor(cx);
                                        }),
                                    )
                                    .child("Close"),
                            )
                            .child({
                                // Save is the sole filled button; inert when
                                // there's nothing to persist (pristine), and it
                                // flashes "Saved" for 800ms after a commit.
                                let active = dirty || saved_flash;
                                let mut save = div()
                                    .id("boost-save")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(28.0))
                                    .px(px(14.0))
                                    .rounded(theme.radius.md)
                                    .text_size(theme.text.sidebar_row)
                                    .font_weight(gpui::FontWeight::SEMIBOLD);
                                if active {
                                    save = save
                                        .cursor_pointer()
                                        .bg(theme.accent)
                                        .text_color(theme.on_accent)
                                        .hover(|s| s.bg(theme.accent_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.save_boost(cx);
                                            }),
                                        );
                                } else {
                                    save = save.bg(theme.input_bg).text_color(theme.text_disabled);
                                }
                                save.child(if saved_flash { "Saved" } else { "Save" })
                            }),
                    ),
            )
    }

    pub(super) fn render_note_editor(
        &self,
        editor: &crate::state::NoteEditor,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let top = edge + theme.metrics.top_bar_height + px(12.0);
        let caret_on = self.blink_on;
        let id = editor.id;
        // Open bloom (or close exit): fade + rise + identity-bar unfurl.
        let (op, rise, bar_inset) = if let Some(started) = editor.closing {
            let t = (started.elapsed().as_secs_f32() * 1000.0 / 100.0).min(1.0);
            let e = t * t * t; // ease-in
            (1.0 - e, px(8.0 * e), px(12.0))
        } else {
            let t = (editor.opened_at.elapsed().as_secs_f32() * 1000.0 / 140.0).min(1.0);
            let e = eased_out_cubic(t);
            (e, px(8.0 * (1.0 - e)), px(12.0 + 120.0 * (1.0 - e)))
        };
        // Save pulse: the identity bar softens toward accent_soft then settles.
        let bar_color = match editor.save_pulse {
            Some(started) if started.elapsed().as_millis() < 160 => {
                let t = (started.elapsed().as_secs_f32() * 1000.0 / 160.0).min(1.0);
                let e = eased_out_cubic(t);
                crate::theme::lerp_hsla(theme.accent_soft, theme.accent, e)
            }
            _ => theme.accent,
        };
        // Save-state caption.
        let dirty = editor.buffer != editor.flushed;
        let just_saved = editor
            .save_pulse
            .map(|s| s.elapsed().as_millis() < 800)
            .unwrap_or(false);
        let caption = if dirty {
            "Editing"
        } else if just_saved {
            "Saved"
        } else {
            ""
        };

        components::menu_surface(theme)
            .absolute()
            .right(edge + px(12.0))
            .top(top + rise)
            .w(px(420.0))
            .opacity(op)
            .rounded(theme.radius.lg)
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(bar_inset)
                    .bottom(bar_inset)
                    .w(px(2.0))
                    .rounded_full()
                    .bg(bar_color),
            )
            // Header: sticky glyph + NOTE kicker + save caption.
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(36.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::icons::icon(
                        crate::icons::STICKY_NOTE,
                        px(15.0),
                        theme.accent,
                    ))
                    .child(
                        div()
                            .ml(theme.space.md)
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("NOTE"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(caption),
                    ),
            )
            // Field: prose directly on the panel, per-line, title weight-bold.
            .child({
                let mut field = div()
                    .flex()
                    .flex_col()
                    .px(px(14.0))
                    .py(px(12.0))
                    .min_h(px(196.0))
                    .max_h(px(364.0))
                    .overflow_hidden()
                    .text_size(theme.text.palette_input)
                    .line_height(px(21.0))
                    .text_color(theme.text_primary);
                let caret = |on: bool| {
                    div().w(px(2.0)).h(px(16.0)).rounded(px(1.0)).bg(if on {
                        theme.text_primary
                    } else {
                        theme.text_primary.alpha(0.0)
                    })
                };
                if editor.buffer.is_empty() {
                    field = field
                        .text_color(theme.text_muted)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(caret(caret_on))
                                .child("New note"),
                        )
                        .child("First line becomes the title");
                } else {
                    let lines: Vec<&str> = editor.buffer.split('\n').collect();
                    let last = lines.len().saturating_sub(1);
                    for (i, line) in lines.iter().enumerate() {
                        let mut row = div().flex().items_center();
                        if i == 0 {
                            row = row.font_weight(gpui::FontWeight::SEMIBOLD);
                        }
                        row = row.child(line.to_string());
                        if i == last {
                            row = row.child(caret(caret_on));
                        }
                        field = field.child(row);
                    }
                }
                field
            })
            // Footer: keycap hints + Delete.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(40.0))
                    .px(px(14.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(components::Keycap::new("⌘↵ Done", theme))
                            .child(components::Keycap::new("⎋ Close", theme)),
                    )
                    .child(
                        div()
                            .id("nt-delete")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_note(id, cx);
                                }),
                            )
                            .child("Delete"),
                    ),
            )
    }
}
