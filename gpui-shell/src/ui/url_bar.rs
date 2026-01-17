//! URL bar component for Tangent browser
//!
//! A simple editable text input for URL entry and navigation.

// Some methods reserved for future use
#![allow(dead_code)]

use gpui::{
    div, prelude::*, px, App, Context, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, Render, Window,
};

use super::colors::Colors;

/// Callback type for URL submission
pub type OnSubmitCallback = Box<dyn Fn(&str) + Send + Sync + 'static>;

/// A simple URL bar component with basic text editing
pub struct UrlBar {
    /// The current URL text
    text: String,
    /// Cursor position (byte index)
    cursor: usize,
    /// Focus handle for keyboard events
    focus_handle: FocusHandle,
    /// Whether we're in editing mode
    editing: bool,
    /// Callback when Enter is pressed
    on_submit: Option<OnSubmitCallback>,
}

impl UrlBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            focus_handle: cx.focus_handle(),
            editing: false,
            on_submit: None,
        }
    }

    /// Set the callback for when the URL is submitted (Enter pressed)
    pub fn set_on_submit<F>(&mut self, callback: F)
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.on_submit = Some(Box::new(callback));
    }

    /// Set the URL text (without triggering navigation)
    pub fn set_url(&mut self, url: &str, cx: &mut Context<Self>) {
        // Only update if not currently editing
        if !self.editing {
            self.text = url.to_string();
            self.cursor = self.text.len();
            cx.notify();
        }
    }

    /// Get the current text
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Handle key down events
    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        
        // Handle special keys
        match keystroke.key.as_str() {
            "enter" => {
                self.editing = false;
                log::info!("URL bar submit: {}", self.text);
                // Call the submit callback
                if let Some(on_submit) = &self.on_submit {
                    on_submit(&self.text);
                }
                // Blur the focus
                window.blur();
                cx.notify();
                return;
            }
            "escape" => {
                self.editing = false;
                window.blur();
                cx.notify();
                return;
            }
            "backspace" => {
                if self.cursor > 0 {
                    // Find the previous character boundary
                    let prev_boundary = self.text[..self.cursor]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    self.text.replace_range(prev_boundary..self.cursor, "");
                    self.cursor = prev_boundary;
                    cx.notify();
                }
                return;
            }
            "delete" => {
                if self.cursor < self.text.len() {
                    // Find the next character boundary
                    let next_boundary = self.text[self.cursor..]
                        .chars()
                        .next()
                        .map(|c| self.cursor + c.len_utf8())
                        .unwrap_or(self.text.len());
                    self.text.replace_range(self.cursor..next_boundary, "");
                    cx.notify();
                }
                return;
            }
            "left" => {
                if self.cursor > 0 {
                    self.cursor = self.text[..self.cursor]
                        .char_indices()
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    cx.notify();
                }
                return;
            }
            "right" => {
                if self.cursor < self.text.len() {
                    self.cursor = self.text[self.cursor..]
                        .chars()
                        .next()
                        .map(|c| self.cursor + c.len_utf8())
                        .unwrap_or(self.text.len());
                    cx.notify();
                }
                return;
            }
            "a" if keystroke.modifiers.platform => {
                // Cmd+A - select all (just move cursor to end for now)
                self.cursor = self.text.len();
                cx.notify();
                return;
            }
            _ => {}
        }

        // Handle text input via key_char (for IME and regular character input)
        if let Some(key_char) = &keystroke.key_char {
            // Skip if modifiers are held (except shift for capital letters)
            if !keystroke.modifiers.control 
                && !keystroke.modifiers.platform 
                && !key_char.is_empty()
            {
                self.editing = true;
                self.text.insert_str(self.cursor, key_char);
                self.cursor += key_char.len();
                cx.notify();
            }
        }
    }

    /// Handle click to focus
    fn handle_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = true;
        // Select all text when clicked
        self.cursor = self.text.len();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }
}

impl Focusable for UrlBar {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for UrlBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        let text = self.text.clone();
        let cursor = self.cursor.min(text.len());
        
        // Split text at cursor for rendering
        let (before_cursor, after_cursor) = if cursor <= text.len() {
            text.split_at(cursor)
        } else {
            (text.as_str(), "")
        };

        div()
            .id("url-bar-input")
            .track_focus(&self.focus_handle)
            .flex_1()
            .h(px(32.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .rounded(px(8.0))
            .bg(Colors::bg_tertiary())
            .border_1()
            .border_color(if is_focused {
                Colors::accent()
            } else {
                Colors::border()
            })
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _event, window, cx| {
                this.handle_click(window, cx);
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(
                div()
                    .text_sm()
                    .text_color(if is_focused {
                        Colors::text_primary()
                    } else {
                        Colors::text_secondary()
                    })
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(before_cursor.to_string())
                    // Cursor indicator when focused
                    .when(is_focused, |el| {
                        el.child(
                            div()
                                .w(px(2.0))
                                .h(px(14.0))
                                .bg(Colors::accent())
                        )
                    })
                    .child(after_cursor.to_string())
            )
    }
}
