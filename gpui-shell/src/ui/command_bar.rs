//! Command Bar component for Tangent browser

// Some methods and variants reserved for future use (search mode, command mode)
#![allow(dead_code)]

use gpui::{
    div, prelude::*, px, App, Context, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, Render, Window, MouseButton,
};

use super::colors::Colors;

use uuid::Uuid;

/// Popular sites for autocomplete suggestions
const POPULAR_SITES: &[(&str, &str, &str)] = &[
    // Search engines
    ("google.com", "Google", "Search engine"),
    ("duckduckgo.com", "DuckDuckGo", "Privacy-focused search"),
    ("bing.com", "Bing", "Microsoft search"),
    // Social
    ("twitter.com", "X (Twitter)", "Social media"),
    ("facebook.com", "Facebook", "Social network"),
    ("instagram.com", "Instagram", "Photo sharing"),
    ("linkedin.com", "LinkedIn", "Professional network"),
    ("reddit.com", "Reddit", "Communities"),
    // Video
    ("youtube.com", "YouTube", "Video platform"),
    ("twitch.tv", "Twitch", "Live streaming"),
    ("netflix.com", "Netflix", "Streaming service"),
    // Dev/Tech
    ("github.com", "GitHub", "Code hosting"),
    ("stackoverflow.com", "Stack Overflow", "Developer Q&A"),
    ("docs.rs", "docs.rs", "Rust documentation"),
    ("crates.io", "crates.io", "Rust packages"),
    ("npmjs.com", "npm", "JavaScript packages"),
    ("developer.mozilla.org", "MDN", "Web docs"),
    // News
    ("news.ycombinator.com", "Hacker News", "Tech news"),
    ("techcrunch.com", "TechCrunch", "Tech news"),
    ("theverge.com", "The Verge", "Tech news"),
    // Productivity
    ("example.com", "Gmail", "Email"),
    ("drive.google.com", "Google Drive", "Cloud storage"),
    ("notion.so", "Notion", "Notes & docs"),
    ("figma.com", "Figma", "Design tool"),
    ("slack.com", "Slack", "Team chat"),
    ("discord.com", "Discord", "Chat platform"),
    // Shopping
    ("amazon.com", "Amazon", "Shopping"),
    ("ebay.com", "eBay", "Marketplace"),
    // Reference
    ("wikipedia.org", "Wikipedia", "Encyclopedia"),
    ("medium.com", "Medium", "Blogging platform"),
];

/// URL suggestion type
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SuggestionType {
    /// An open tab
    Tab,
    /// A URL from history or popular sites
    Url,
    /// A search query
    Search,
    /// URL completion (e.g., adding .com)
    UrlCompletion,
}

/// Callback type for navigation
pub type OnNavigateCallback = Box<dyn Fn(&str) + Send + Sync + 'static>;

/// Callback type for dismiss
pub type OnDismissCallback = Box<dyn Fn() + Send + Sync + 'static>;

/// Callback type for tab switch
pub type OnTabSwitchCallback = Box<dyn Fn(Uuid) + Send + Sync + 'static>;

/// Callback type for find in page (query, forward)
pub type OnFindCallback = Box<dyn Fn(&str, bool) + Send + Sync + 'static>;

/// Callback type for clear find
pub type OnClearFindCallback = Box<dyn Fn() + Send + Sync + 'static>;

/// A suggestion item in the command bar
#[derive(Debug, Clone)]
pub struct Suggestion {
    /// Unique identifier (tab ID for tabs, or hash of URL for URLs)
    pub id: Uuid,
    /// Primary text (tab title or site name)
    pub title: String,
    /// Secondary text (URL or description)
    pub subtitle: String,
    /// Icon/emoji
    pub icon: String,
    /// Type of suggestion
    pub suggestion_type: SuggestionType,
}

impl Suggestion {
    /// Create a URL suggestion from a popular site
    pub fn from_popular_site(domain: &str, name: &str, _description: &str) -> Self {
        Self {
            id: Uuid::new_v5(&Uuid::NAMESPACE_URL, domain.as_bytes()),
            title: name.to_string(),
            subtitle: format!("https://{}", domain),
            icon: domain.chars().next().unwrap_or('🌐').to_uppercase().to_string(),
            suggestion_type: SuggestionType::Url,
        }
    }
    
    /// Create a URL completion suggestion
    pub fn url_completion(_base: &str, completed: &str) -> Self {
        Self {
            id: Uuid::new_v5(&Uuid::NAMESPACE_URL, completed.as_bytes()),
            title: completed.to_string(),
            subtitle: format!("https://{}", completed),
            icon: "→".to_string(),
            suggestion_type: SuggestionType::UrlCompletion,
        }
    }
    
    /// Create a search suggestion
    pub fn search_query(query: &str) -> Self {
        Self {
            id: Uuid::new_v5(&Uuid::NAMESPACE_URL, query.as_bytes()),
            title: format!("Search for \"{}\"", query),
            subtitle: "DuckDuckGo".to_string(),
            icon: "🔍".to_string(),
            suggestion_type: SuggestionType::Search,
        }
    }
}

/// Mode the command bar is in
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBarMode {
    /// Navigate to URL or search
    Navigate,
    /// Search within page
    Search,
    /// Execute command
    Command,
    /// Switch to a tab
    TabSwitch,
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
    /// Callback when tab switch is requested
    on_tab_switch: Option<OnTabSwitchCallback>,
    /// Callback when find in page is requested
    on_find: Option<OnFindCallback>,
    /// Callback when find should be cleared
    on_clear_find: Option<OnClearFindCallback>,
    /// Placeholder text based on mode
    placeholder: String,
    /// Current suggestions (filtered tabs)
    suggestions: Vec<Suggestion>,
    /// All available tabs (set from outside)
    all_tabs: Vec<Suggestion>,
    /// Currently selected suggestion index
    selected_index: usize,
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
            on_tab_switch: None,
            on_find: None,
            on_clear_find: None,
            placeholder: "Enter URL or search...".to_string(),
            suggestions: Vec::new(),
            all_tabs: Vec::new(),
            selected_index: 0,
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

    /// Set the callback for tab switch
    pub fn set_on_tab_switch<F>(&mut self, callback: F)
    where
        F: Fn(Uuid) + Send + Sync + 'static,
    {
        self.on_tab_switch = Some(Box::new(callback));
    }

    /// Set the callback for find in page
    pub fn set_on_find<F>(&mut self, callback: F)
    where
        F: Fn(&str, bool) + Send + Sync + 'static,
    {
        self.on_find = Some(Box::new(callback));
    }

    /// Set the callback for clearing find
    pub fn set_on_clear_find<F>(&mut self, callback: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.on_clear_find = Some(Box::new(callback));
    }

    /// Update the list of available tabs
    pub fn set_tabs(&mut self, tabs: Vec<Suggestion>) {
        self.all_tabs = tabs;
        self.filter_suggestions();
    }

    /// Filter suggestions based on current text and mode
    fn filter_suggestions(&mut self) {
        let query = self.text.to_lowercase().trim().to_string();
        
        match self.mode {
            CommandBarMode::TabSwitch => {
                // Filter tabs by title or URL
                if query.is_empty() {
                    self.suggestions = self.all_tabs.clone();
                } else {
                    self.suggestions = self.all_tabs
                        .iter()
                        .filter(|s| {
                            s.title.to_lowercase().contains(&query) ||
                            s.subtitle.to_lowercase().contains(&query)
                        })
                        .cloned()
                        .collect();
                }
            }
            CommandBarMode::Navigate => {
                self.suggestions.clear();
                
                if query.is_empty() {
                    // No suggestions when empty in navigate mode
                    return;
                }
                
                // First, check if input looks like a URL
                let looks_like_url = query.contains('.') && !query.contains(' ');
                let looks_like_partial_domain = !query.contains('.') && !query.contains(' ') && query.len() >= 2;
                
                // Add matching popular sites
                let matching_sites: Vec<Suggestion> = POPULAR_SITES
                    .iter()
                    .filter(|(domain, name, _)| {
                        domain.to_lowercase().contains(&query) ||
                        name.to_lowercase().contains(&query)
                    })
                    .take(5) // Limit popular site suggestions
                    .map(|(domain, name, desc)| Suggestion::from_popular_site(domain, name, desc))
                    .collect();
                
                self.suggestions.extend(matching_sites);
                
                // Add URL completion suggestions for partial domains
                if looks_like_partial_domain && !looks_like_url {
                    // Suggest common TLDs
                    for tld in &[".com", ".org", ".io", ".dev", ".net"] {
                        let completed = format!("{}{}", query, tld);
                        // Only add if not already a popular site match
                        if !self.suggestions.iter().any(|s| s.subtitle.contains(&completed)) {
                            self.suggestions.push(Suggestion::url_completion(&query, &completed));
                        }
                    }
                }
                
                // If it looks like a URL already, add "Go to" suggestion
                if looks_like_url {
                    let url = if query.starts_with("http://") || query.starts_with("https://") {
                        query.clone()
                    } else {
                        format!("https://{}", query)
                    };
                    
                    // Add as first suggestion
                    self.suggestions.insert(0, Suggestion {
                        id: Uuid::new_v5(&Uuid::NAMESPACE_URL, url.as_bytes()),
                        title: format!("Go to {}", query),
                        subtitle: url,
                        icon: "→".to_string(),
                        suggestion_type: SuggestionType::Url,
                    });
                }
                
                // Add search suggestion at the end if there's any text
                if !query.is_empty() {
                    self.suggestions.push(Suggestion::search_query(&self.text));
                }
            }
            _ => {
                // Other modes don't have suggestions yet
                self.suggestions.clear();
            }
        }
        
        // Reset selection if out of bounds
        if self.selected_index >= self.suggestions.len() {
            self.selected_index = 0;
        }
    }

    /// Move selection up
    fn select_previous(&mut self) {
        if !self.suggestions.is_empty() && self.selected_index > 0 {
            self.selected_index -= 1;
        }
    }

    /// Move selection down
    fn select_next(&mut self) {
        if !self.suggestions.is_empty() && self.selected_index < self.suggestions.len() - 1 {
            self.selected_index += 1;
        }
    }

    /// Set the mode and update placeholder
    pub fn set_mode(&mut self, mode: CommandBarMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.placeholder = match mode {
            CommandBarMode::Navigate => "Enter URL or search...".to_string(),
            CommandBarMode::Search => "Search in page...".to_string(),
            CommandBarMode::Command => "Run command...".to_string(),
            CommandBarMode::TabSwitch => "Switch to tab...".to_string(),
        };
        
        // In TabSwitch mode, show all tabs initially
        if mode == CommandBarMode::TabSwitch {
            self.filter_suggestions();
        }
        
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
                        // Check if we have a selected suggestion
                        let url = if let Some(suggestion) = self.suggestions.get(self.selected_index) {
                            match suggestion.suggestion_type {
                                SuggestionType::Url | SuggestionType::UrlCompletion => {
                                    // Use the suggestion's URL (in subtitle)
                                    suggestion.subtitle.clone()
                                }
                                SuggestionType::Search => {
                                    // Search query
                                    format!("https://duckduckgo.com/?q={}", urlencoding::encode(&text))
                                }
                                SuggestionType::Tab => {
                                    // Shouldn't happen in navigate mode, but handle it
                                    suggestion.subtitle.clone()
                                }
                            }
                        } else {
                            // No suggestion selected, use original logic
                            if text.contains('.') && !text.contains(' ') {
                                if text.starts_with("http://") || text.starts_with("https://") {
                                    text
                                } else {
                                    format!("https://{}", text)
                                }
                            } else {
                                format!("https://duckduckgo.com/?q={}", urlencoding::encode(&text))
                            }
                        };
                        
                        if let Some(on_navigate) = &self.on_navigate {
                            on_navigate(&url);
                        }
                    }
                    CommandBarMode::Search => {
                        // Find next match in page
                        if !text.is_empty() {
                            log::info!("Find in page: {}", text);
                            if let Some(on_find) = &self.on_find {
                                on_find(&text, true); // true = forward/next
                            }
                        }
                        // Don't hide - keep searching
                        return;
                    }
                    CommandBarMode::Command => {
                        // TODO: Implement command execution
                        log::info!("Command: {}", text);
                    }
                    CommandBarMode::TabSwitch => {
                        // Switch to selected tab
                        if let Some(suggestion) = self.suggestions.get(self.selected_index) {
                            let tab_id = suggestion.id;
                            log::info!("Switching to tab: {} - {}", tab_id, suggestion.title);
                            if let Some(on_tab_switch) = &self.on_tab_switch {
                                on_tab_switch(tab_id);
                            }
                        }
                    }
                }
                
                self.hide(window, cx);
                return;
            }
            "escape" => {
                // Clear find highlight when closing in search mode
                if self.mode == CommandBarMode::Search {
                    if let Some(on_clear_find) = &self.on_clear_find {
                        on_clear_find();
                    }
                }
                self.hide(window, cx);
                return;
            }
            "up" => {
                if self.mode == CommandBarMode::Search {
                    // In search mode, up means previous match
                    if !self.text.is_empty() {
                        if let Some(on_find) = &self.on_find {
                            on_find(&self.text, false); // false = backward/prev
                        }
                    }
                } else {
                    self.select_previous();
                }
                cx.notify();
                return;
            }
            "down" => {
                if self.mode == CommandBarMode::Search {
                    // In search mode, down means next match
                    if !self.text.is_empty() {
                        if let Some(on_find) = &self.on_find {
                            on_find(&self.text, true); // true = forward/next
                        }
                    }
                } else {
                    self.select_next();
                }
                cx.notify();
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
                    self.filter_suggestions();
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
                    self.filter_suggestions();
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
                self.filter_suggestions();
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
        let mode = self.mode;
        let suggestions = self.suggestions.clone();
        let selected_index = self.selected_index;
        let show_suggestions = (mode == CommandBarMode::TabSwitch || mode == CommandBarMode::Navigate) && !suggestions.is_empty();
        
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
                    .flex()
                    .flex_col()
                    .on_mouse_down(gpui::MouseButton::Left, |_event, _window, _cx| {
                        // Clicks on the bar don't dismiss (handled by parent click)
                    })
                    .on_key_down(cx.listener(Self::handle_key_down))
                    // Input area
                    .child(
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
                                    .child(if mode == CommandBarMode::TabSwitch { "→" } else { "⌘" })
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
                                    .child(if mode == CommandBarMode::TabSwitch { "↑↓ Enter" } else { "Esc to close" })
                            )
                    )
                    // Suggestions list (for TabSwitch and Navigate modes)
                    .when(show_suggestions, |el| {
                        el.child(
                            div()
                                .id("suggestions-list")
                                .w_full()
                                .max_h(px(300.0))
                                .overflow_y_scroll()
                                .border_t_1()
                                .border_color(Colors::border_subtle())
                                .children(suggestions.iter().enumerate().map(|(idx, suggestion)| {
                                    let is_selected = idx == selected_index;
                                    let title = suggestion.title.clone();
                                    let subtitle = suggestion.subtitle.clone();
                                    let icon = suggestion.icon.clone();
                                    let suggestion_type = suggestion.suggestion_type.clone();
                                    let suggestion_id = suggestion.id;
                                    
                                    div()
                                        .id(gpui::ElementId::Name(format!("suggestion-{}", idx).into()))
                                        .w_full()
                                        .h(px(44.0))
                                        .px(px(16.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(12.0))
                                        .cursor_pointer()
                                        .when(is_selected, |e| e.bg(Colors::bg_active()))
                                        .when(!is_selected, |e| e.hover(|h| h.bg(Colors::bg_hover())))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, window, cx| {
                                            // Handle click on suggestion
                                            match suggestion_type {
                                                SuggestionType::Tab => {
                                                    if let Some(on_tab_switch) = &this.on_tab_switch {
                                                        on_tab_switch(suggestion_id);
                                                    }
                                                }
                                                SuggestionType::Url | SuggestionType::UrlCompletion => {
                                                    // Navigate to the URL
                                                    if let Some(s) = this.suggestions.get(idx) {
                                                        if let Some(on_navigate) = &this.on_navigate {
                                                            on_navigate(&s.subtitle);
                                                        }
                                                    }
                                                }
                                                SuggestionType::Search => {
                                                    // Perform search
                                                    let query = &this.text;
                                                    let url = format!("https://duckduckgo.com/?q={}", urlencoding::encode(query));
                                                    if let Some(on_navigate) = &this.on_navigate {
                                                        on_navigate(&url);
                                                    }
                                                }
                                            }
                                            this.hide(window, cx);
                                        }))
                                        // Icon
                                        .child(
                                            div()
                                                .size(px(24.0))
                                                .rounded(px(6.0))
                                                .bg(Colors::bg_tertiary())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_sm()
                                                .child(icon)
                                        )
                                        // Title and subtitle
                                        .child(
                                            div()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(2.0))
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(Colors::text_primary())
                                                        .text_ellipsis()
                                                        .child(title)
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(Colors::text_muted())
                                                        .text_ellipsis()
                                                        .child(subtitle)
                                                )
                                        )
                                        // Type indicator on the right
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(Colors::text_muted())
                                                .child(match suggestion_type {
                                                    SuggestionType::Tab => "Tab",
                                                    SuggestionType::Url => "URL",
                                                    SuggestionType::UrlCompletion => "Go",
                                                    SuggestionType::Search => "Search",
                                                })
                                        )
                                }))
                        )
                    })
            )
    }
}
