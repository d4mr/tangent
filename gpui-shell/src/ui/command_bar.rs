//! Command Bar component for Tangent browser

// Some methods and variants reserved for future use (search mode, command mode)
#![allow(dead_code)]

use gpui::{
    div, prelude::*, px, App, Context, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, Render, Window,
};

use super::colors::Colors;

/// Callback type for navigation
pub type OnNavigateCallback = Box<dyn Fn(&str) + Send + Sync + 'static>;

/// Callback type for dismiss
pub type OnDismissCallback = Box<dyn Fn() + Send + Sync + 'static>;

/// Mode the command bar is in
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBarMode {
    /// Navigate to URL or search
    Navigate,
    /// Search within page
    Search,
    /// Execute command
    Command,
}

pub struct CommandBar {
    /// The current input text
    text: String,
    /// Cursor position (byte index)
    cursor: usize,
    /// Focus handle for keyboard events
    focus_handle: FocusHandle,
    /// Current mode
    mode: CommandBarMode,
    /// Callback when navigation is requested
    on_navigate: Option<OnNavigateCallback>,
    /// Callback when dismissed
    on_dismiss: Option<OnDismissCallback>,
    /// Placeholder text based on mode
    placeholder: String,
}

impl CommandBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self {
            text: String::new(),
            cursor: 0,
            focus_handle: focus,
            mode: CommandBarMode::Navigate,
            on_navigate: None,
            on_dismiss: None,
            placeholder: "Enter URL or search...".to_string(),
        }
    }

    /// Set the callback for navigation
    pub fn set_on_navigate<F>(&mut self, callback: F)
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        self.on_navigate = Some(Box::new(callback));
    }

    /// Set the callback for dismiss
    pub fn set_on_dismiss<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.on_dismiss = Some(Box::new(callback));
    }

    /// Set the mode and update placeholder
    pub fn set_mode(&mut self, mode: CommandBarMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.placeholder = match mode {
            CommandBarMode::Navigate => "Enter URL or search...".to_string(),
            CommandBarMode::Search => "Search in page...".to_string(),
            CommandBarMode::Command => "Run command...".to_string(),
        };
        cx.notify();
    }

    /// Show the command bar with optional initial text
    pub fn show(&mut self, initial_text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = initial_text {
            self.text = text.to_string();
            self.cursor = self.text.len();
        } else {
            self.text.clear();
            self.cursor = 0;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Hide the command bar
    pub fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text.clear();
        self.cursor = 0;
        window.blur();
        if let Some(on_dismiss) = &self.on_dismiss {
            on_dismiss();
        }
        cx.notify();
    }

    /// Get the current text
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Handle key down events
    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        
        match keystroke.key.as_str() {
            "enter" => {
                let text = self.text.clone();
                log::info!("Command bar submit: {}", text);
                
                // Process based on mode
                match self.mode {
                    CommandBarMode::Navigate => {
                        // Check if it looks like a URL
                        let url = if text.contains('.') && !text.contains(' ') {
                            // Looks like a URL - add https:// if no protocol
                            if text.starts_with("http://") || text.starts_with("https://") {
                                text
                            } else {
                                format!("https://{}", text)
                            }
                        } else {
                            // Treat as search query - use DuckDuckGo
                            format!("https://duckduckgo.com/?q={}", urlencoding::encode(&text))
                        };
                        
                        if let Some(on_navigate) = &self.on_navigate {
                            on_navigate(&url);
                        }
                    }
                    CommandBarMode::Search => {
                        // TODO: Implement in-page search
                        log::info!("Search for: {}", text);
                    }
                    CommandBarMode::Command => {
                        // TODO: Implement command execution
                        log::info!("Command: {}", text);
                    }
                }
                
                self.hide(window, cx);
                return;
            }
            "escape" => {
                self.hide(window, cx);
                return;
            }
            "backspace" => {
                if self.cursor > 0 {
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
                // Cmd+A - select all (move cursor to end)
                self.cursor = self.text.len();
                cx.notify();
                return;
            }
            _ => {}
        }

        // Handle text input
        if let Some(key_char) = &keystroke.key_char {
            if !keystroke.modifiers.control 
                && !keystroke.modifiers.platform 
                && !key_char.is_empty()
            {
                self.text.insert_str(self.cursor, key_char);
                self.cursor += key_char.len();
                cx.notify();
            }
        }
    }
}

impl Focusable for CommandBar {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CommandBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_focused = self.focus_handle.is_focused(window);
        let text = self.text.clone();
        let cursor = self.cursor.min(text.len());
        let placeholder = self.placeholder.clone();
        let is_empty = text.is_empty();
        
        // Split text at cursor for rendering
        let (before_cursor, after_cursor) = if cursor <= text.len() {
            text.split_at(cursor)
        } else {
            (text.as_str(), "")
        };

        // Modal overlay container
        div()
            .id("command-bar-overlay")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(100.0)) // Position near top of screen
            .bg(gpui::rgba(0x00000080)) // Semi-transparent backdrop
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _event, window, cx| {
                // Click on backdrop dismisses
                this.hide(window, cx);
            }))
            .child(
                // Command bar container
                div()
                    .id("command-bar")
                    .track_focus(&self.focus_handle)
                    .w(px(600.0))
                    .min_h(px(48.0))
                    .max_h(px(400.0))
                    .bg(Colors::bg_secondary())
                    .border_1()
                    .border_color(Colors::border())
                    .rounded(px(12.0))
                    .shadow_lg()
                    .overflow_hidden()
                    .on_mouse_down(gpui::MouseButton::Left, |_event, _window, _cx| {
                        // Clicks on the bar don't dismiss (handled by parent click)
                    })
                    .on_key_down(cx.listener(Self::handle_key_down))
                    .child(
                        // Input area
                        div()
                            .id("command-bar-input")
                            .w_full()
                            .h(px(48.0))
                            .px(px(16.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            // Search/navigate icon
                            .child(
                                div()
                                    .text_lg()
                                    .text_color(Colors::text_muted())
                                    .child("⌘")
                            )
                            // Text input area
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .text_base()
                                    .when(is_empty, |el| {
                                        el.text_color(Colors::text_muted())
                                            .child(placeholder)
                                    })
                                    .when(!is_empty, |el| {
                                        el.text_color(Colors::text_primary())
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .child(before_cursor.to_string())
                                                    // Cursor
                                                    .when(is_focused, |el| {
                                                        el.child(
                                                            div()
                                                                .w(px(2.0))
                                                                .h(px(18.0))
                                                                .bg(Colors::accent())
                                                        )
                                                    })
                                                    .child(after_cursor.to_string())
                                            )
                                    })
                            )
                            // Mode indicator
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(Colors::text_muted())
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(Colors::bg_tertiary())
                                    .child("Esc to close")
                            )
                    )
            )
    }
}
