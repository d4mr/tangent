use gpui::{
    div, prelude::*, px, size, App, Application, Bounds, Context, ElementId, Entity,
    MouseButton, Pixels, Point, Window, WindowBounds, WindowOptions,
};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use tokio::sync::mpsc;

mod browser;
mod platform;
mod state;
mod ui;

use browser::{ChromiumBrowser, ChromiumConfig, WindowCapture, TabManager, TabManagerEvent};

#[allow(unused_imports)]
use browser::cdp::CdpClient;
use state::tab::TabId;
use state::space::{SpaceId, SpaceIcon};
use state::split::{SplitLayout, SplitDirection, PaneId};
use state::{BrowserState, load_state_or_default, save_state};
use ui::colors::Colors;
use ui::command_bar::{CommandBar, CommandBarMode, Suggestion};
use ui::url_bar::UrlBar;
use ui::webview::WebView;
use ui::InputEvent;

/// Data transferred during tab drag operations
#[derive(Clone)]
struct DraggedTab {
    tab_id: TabId,
    title: String,
    favicon_letter: String,
}

/// Render implementation for drag preview
impl Render for DraggedTab {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.0))
            .py(px(6.0))
            .bg(Colors::bg_active())
            .border_1()
            .border_color(Colors::accent())
            .rounded(px(6.0))
            .shadow_lg()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .size(px(16.0))
                    .rounded(px(4.0))
                    .bg(Colors::bg_tertiary())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(Colors::text_primary())
                    .child(self.favicon_letter.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(Colors::text_primary())
                    .child(self.title.clone()),
            )
    }
}

/// Message sent from Chromium to update the UI
enum BrowserMessage {
    /// New frame available (BGRA data, width, height)
    Frame(Vec<u8>, u32, u32),
    /// Page info updated (tab_id, title, URL, favicon_url)
    PageInfo(TabId, String, String, Option<String>),
    /// Error occurred
    Error(String),
    /// Browser connected
    Connected,
    /// Tab created in Chrome (tab_id, target_id)
    TabCreated(TabId),
    /// Tab closed
    TabClosed(TabId),
    /// Tab switched (active tab changed)
    TabSwitched(TabId),
}

/// Commands sent to the browser
#[derive(Debug, Clone)]
enum BrowserCommand {
    /// Navigate the active tab to a URL
    Navigate(String),
    /// Go back in active tab
    GoBack,
    /// Go forward in active tab
    GoForward,
    /// Reload active tab
    Reload,
    /// Create a new tab with URL and specified tab ID
    NewTab(TabId, String),
    /// Close a tab
    CloseTab(TabId),
    /// Switch to a tab
    SwitchTab(TabId),
    /// Mouse event (type, x, y, button, click_count)
    MouseEvent {
        event_type: String,
        x: f64,
        y: f64,
        button: Option<String>,
        click_count: Option<i32>,
    },
    /// Key event (type, key, text, code)
    KeyEvent {
        event_type: String,
        key: Option<String>,
        text: Option<String>,
        code: Option<String>,
    },
    /// Find in page (query, forward - true for next, false for prev)
    FindInPage {
        query: String,
        forward: bool,
    },
    /// Clear find highlight
    ClearFind,
}

// For backwards compatibility with single-tab page info polling
// This creates a PageInfo with a nil UUID (will be matched to active tab)
impl From<(String, String)> for BrowserMessage {
    fn from((title, url): (String, String)) -> Self {
        // Use a nil UUID as placeholder - the polling loop will apply to active tab
        BrowserMessage::PageInfo(uuid::Uuid::nil(), title, url, None)
    }
}

struct TangentApp {
    browser_state: BrowserState,
    #[allow(dead_code)]
    webview: Option<Entity<WebView>>,
    /// URL bar entity
    url_bar: Option<Entity<UrlBar>>,
    /// Command bar entity (Cmd+L)
    command_bar: Option<Entity<CommandBar>>,
    /// Whether command bar is visible
    command_bar_visible: bool,
    /// Whether sidebar is collapsed (narrow icon-only mode)
    sidebar_collapsed: bool,
    /// Channel to receive messages from Chromium
    browser_rx: Option<mpsc::UnboundedReceiver<BrowserMessage>>,
    /// Channel to send commands to Chromium
    browser_cmd_tx: Option<mpsc::UnboundedSender<BrowserCommand>>,
    /// Whether Chromium is connected
    browser_connected: Arc<AtomicBool>,
    /// Whether we've received at least one frame
    #[allow(dead_code)]
    has_frame: bool,
    /// Status message for web content area
    status_message: String,
}

impl TangentApp {
    fn new(
        browser_state: BrowserState, 
        browser_rx: mpsc::UnboundedReceiver<BrowserMessage>,
        browser_cmd_tx: mpsc::UnboundedSender<BrowserCommand>,
    ) -> Self {
        Self {
            browser_state,
            webview: None,
            url_bar: None,
            command_bar: None,
            command_bar_visible: false,
            sidebar_collapsed: false,
            browser_rx: Some(browser_rx),
            browser_cmd_tx: Some(browser_cmd_tx),
            browser_connected: Arc::new(AtomicBool::new(false)),
            has_frame: false,
            status_message: "Connecting to Chromium...".to_string(),
        }
    }

    /// Show the command bar in navigate mode
    fn show_command_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_bar_visible = true;
        if let Some(command_bar) = &self.command_bar {
            // Get current URL as initial text
            let initial_url = self.browser_state.active_tab()
                .map(|t| t.url.clone());
            
            command_bar.update(cx, |bar, cx| {
                bar.set_mode(CommandBarMode::Navigate, cx);
                bar.show(initial_url.as_deref(), window, cx);
            });
        }
        cx.notify();
    }

    /// Show the command bar in tab switch mode
    fn show_command_bar_tab_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_bar_visible = true;
        if let Some(command_bar) = &self.command_bar {
            // Build tab suggestions from all tabs across all spaces
            let suggestions: Vec<Suggestion> = self.browser_state.tabs
                .values()
                .map(|tab| {
                    // Get favicon letter from domain
                    let icon = url::Url::parse(&tab.url)
                        .ok()
                        .and_then(|u| u.host_str().map(|s| s.to_string()))
                        .and_then(|domain| {
                            let domain = domain.strip_prefix("www.").unwrap_or(&domain);
                            domain.chars().next().map(|c| c.to_uppercase().to_string())
                        })
                        .unwrap_or_else(|| "?".to_string());
                    
                    Suggestion {
                        id: tab.id,
                        title: tab.title.clone(),
                        subtitle: tab.url.clone(),
                        icon,
                        suggestion_type: ui::command_bar::SuggestionType::Tab,
                    }
                })
                .collect();
            
            command_bar.update(cx, |bar, cx| {
                bar.set_tabs(suggestions);
                bar.set_mode(CommandBarMode::TabSwitch, cx);
                bar.show(None, window, cx);
            });
        }
        cx.notify();
    }

    /// Show the command bar in search mode (find in page)
    fn show_command_bar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_bar_visible = true;
        if let Some(command_bar) = &self.command_bar {
            command_bar.update(cx, |bar, cx| {
                bar.set_mode(CommandBarMode::Search, cx);
                bar.show(None, window, cx);
            });
        }
        cx.notify();
    }

    /// Hide the command bar
    #[allow(dead_code)]
    fn hide_command_bar(&mut self, cx: &mut Context<Self>) {
        self.command_bar_visible = false;
        cx.notify();
    }

    /// Send a navigation command to the browser
    #[allow(dead_code)]
    fn navigate(&self, url: &str) {
        if let Some(tx) = &self.browser_cmd_tx {
            let _ = tx.send(BrowserCommand::Navigate(url.to_string()));
        }
    }

    /// Start a render loop that periodically triggers re-renders
    /// This is needed because GPUI's animation frames may not fire when the window
    /// is not being actively interacted with (CVDisplayLink stops when window is occluded).
    /// 
    /// We use smol::Timer for periodic redraws combined with cx.notify() to mark dirty.
    fn start_render_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let interval = std::time::Duration::from_millis(33); // ~30fps to reduce overhead
            loop {
                // Use smol timer (same as GPUI uses internally)
                smol::Timer::after(interval).await;
                
                // Force a window refresh which should trigger a redraw
                let should_continue = cx.update(|cx| {
                    this.update(cx, |_app, cx| {
                        cx.notify();
                    }).is_ok()
                });
                
                if !should_continue {
                    break;
                }
            }
            log::info!("Render loop ended");
        }).detach();
    }
    
    /// Start polling for browser messages
    fn start_browser_polling(&mut self, cx: &mut Context<Self>) {
        if let Some(mut rx) = self.browser_rx.take() {
            let connected = self.browser_connected.clone();
            
            cx.spawn(async move |this, cx| {
                while let Some(msg) = rx.recv().await {
                    match msg {
                        BrowserMessage::Frame(bgra_data, width, height) => {
                            // Only log every 100th frame to reduce noise
                            static FRAME_LOG_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                            let count = FRAME_LOG_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if count.is_multiple_of(100) {
                                log::debug!("Received frame #{}: {}x{}, {} bytes", count, width, height, bgra_data.len());
                            }
                            // Update the webview with BGRA data directly
                            cx.update(|cx| {
                                let update_result = this.update(cx, |app, cx| {
                                    let was_false = !app.has_frame;
                                    app.has_frame = true;
                                    if was_false {
                                        log::info!("First frame received");
                                    }
                                    app.status_message = "Rendering...".to_string();
                                    if let Some(webview) = &app.webview {
                                        let data_for_webview = bgra_data.clone();
                                        webview.update(cx, |wv, cx| {
                                            // Update frame buffer with BGRA data
                                            if let Ok(mut fb) = wv.frame_buffer().lock() {
                                                // Resize buffer if needed
                                                if fb.width != width || fb.height != height {
                                                    log::info!("Resizing frame buffer from {}x{} to {}x{}", 
                                                        fb.width, fb.height, width, height);
                                                    fb.width = width;
                                                    fb.height = height;
                                                    fb.data = data_for_webview;
                                                } else {
                                                    fb.data = data_for_webview;
                                                }
                                                fb.dirty = true;
                                            }
                                            cx.notify();
                                        });
                                    }
                                    cx.notify();
                                });
                                if let Err(e) = update_result {
                                    log::error!("Failed to update TangentApp entity: {:?}", e);
                                }
                            });
                            cx.refresh();
                        }
                        BrowserMessage::Connected => {
                            connected.store(true, Ordering::SeqCst);
                            log::info!("Browser connected");
                            let _ = this.update(cx, |app, cx| {
                                app.status_message = "Connected".to_string();
                                cx.notify();
                            });
                        }
                        BrowserMessage::PageInfo(tab_id, title, url, favicon_url) => {
                            log::debug!("Page info for tab {}: title='{}', url='{}', favicon={:?}", 
                                tab_id, title, url, favicon_url);
                            let _ = this.update(cx, |app, cx| {
                                // If tab_id is nil (from old single-tab polling), use active tab
                                let effective_tab_id = if tab_id.is_nil() {
                                    app.browser_state.active_tab
                                } else {
                                    Some(tab_id)
                                };
                                
                                // Update the specific tab
                                if let Some(tid) = effective_tab_id {
                                    if let Some(tab) = app.browser_state.tabs.get_mut(&tid) {
                                        if !title.is_empty() {
                                            tab.title = title;
                                        }
                                        if !url.is_empty() {
                                            tab.url = url.clone();
                                        }
                                        // Update favicon URL
                                        tab.favicon_url = favicon_url;
                                    }
                                    
                                    // Update URL bar only if this is the active tab
                                    if app.browser_state.active_tab == Some(tid) {
                                        if let Some(url_bar) = &app.url_bar {
                                            if !url.is_empty() {
                                                url_bar.update(cx, |bar, cx| {
                                                    bar.set_url(&url, cx);
                                                });
                                            }
                                        }
                                    }
                                }
                                cx.notify();
                            });
                        }
                        BrowserMessage::TabCreated(tab_id) => {
                            log::info!("Tab {} created in browser", tab_id);
                        }
                        BrowserMessage::TabClosed(tab_id) => {
                            log::info!("Tab {} closed", tab_id);
                            let _ = this.update(cx, |app, cx| {
                                app.browser_state.close_tab(tab_id);
                                cx.notify();
                            });
                        }
                        BrowserMessage::TabSwitched(tab_id) => {
                            log::info!("Tab {} switched", tab_id);
                            let _ = this.update(cx, |app, cx| {
                                app.browser_state.active_tab = Some(tab_id);
                                // Update URL bar
                                if let Some(tab) = app.browser_state.tabs.get(&tab_id) {
                                    let tab_url = tab.url.clone();
                                    if let Some(url_bar) = &app.url_bar {
                                        url_bar.update(cx, |bar, cx| {
                                            bar.set_url(&tab_url, cx);
                                        });
                                    }
                                }
                                cx.notify();
                            });
                        }
                        BrowserMessage::Error(e) => {
                            log::error!("Browser error: {}", e);
                            let _ = this.update(cx, |app, cx| {
                                app.status_message = format!("Error: {}", e);
                                cx.notify();
                            });
                        }
                    }
                }
            }).detach();
        }
    }
    
    /// Start periodic state persistence
    fn start_state_persistence(&mut self, cx: &mut Context<Self>) {
        // Save state every 30 seconds
        cx.spawn(async move |this, cx| {
            let interval = std::time::Duration::from_secs(30);
            loop {
                smol::Timer::after(interval).await;
                
                let should_continue = cx.update(|cx| {
                    this.update(cx, |app, _cx| {
                        if let Err(e) = save_state(&app.browser_state) {
                            log::error!("Failed to save state: {}", e);
                        } else {
                            log::debug!("Periodic state save complete");
                        }
                    }).is_ok()
                });
                
                if !should_continue {
                    // App closed, save one final time
                    log::info!("State persistence loop ending");
                    break;
                }
            }
        }).detach();
    }
}

/// Decode JPEG data to BGRA (used for CDP screenshot/screencast)
#[allow(dead_code)]
fn decode_jpeg(jpeg_data: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageReader;
    use std::io::Cursor;
    
    let reader = ImageReader::new(Cursor::new(jpeg_data))
        .with_guessed_format()
        .map_err(|e| format!("Failed to guess format: {}", e))?;
    
    let img = reader.decode()
        .map_err(|e| format!("Failed to decode: {}", e))?;
    
    let rgba = img.to_rgba8();
    
    // Convert RGBA to BGRA for GPUI
    let mut bgra: Vec<u8> = Vec::with_capacity(rgba.len());
    for chunk in rgba.chunks(4) {
        bgra.push(chunk[2]); // B
        bgra.push(chunk[1]); // G
        bgra.push(chunk[0]); // R
        bgra.push(chunk[3]); // A
    }
    
    Ok(bgra)
}

impl Render for TangentApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Log render count for debugging
        static RENDER_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let render_count = RENDER_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        log::info!("TangentApp::render #{}", render_count);
        
        // Request continuous animation frames for smooth rendering
        // This is needed because the WebView canvas doesn't participate in GPUI's
        // change detection and needs to be redrawn when new browser frames arrive.
        window.request_animation_frame();
        
        log::debug!("TangentApp::render called, has_frame={}, webview={}", 
            self.has_frame, self.webview.is_some());
        let active_tab = self.browser_state.active_tab();
        let (_title, url) = if let Some(tab) = active_tab {
            (tab.title.clone(), tab.url.clone())
        } else {
            ("New Tab".to_string(), "about:blank".to_string())
        };

        // Split tabs into pinned and unpinned (from current space)
        let pinned_tabs: Vec<_> = self.browser_state.pinned_tabs().into_iter().cloned().collect();
        let unpinned_tabs: Vec<_> = self.browser_state.unpinned_tabs().into_iter().cloned().collect();
        let active_tab_id = self.browser_state.active_tab;
        let _status_message = self.status_message.clone();
        let browser_connected = self.browser_connected.load(Ordering::SeqCst);
        let sidebar_collapsed = self.sidebar_collapsed;
        let sidebar_width = if sidebar_collapsed { px(52.0) } else { px(260.0) };
        
        // Get spaces for the space switcher
        let spaces: Vec<_> = self.browser_state.spaces_ordered()
            .into_iter()
            .map(|s| (s.id, s.name.clone(), s.icon.clone(), s.tab_count()))
            .collect();
        let active_space_id = self.browser_state.active_space;

        // Create webview if it doesn't exist
        if self.webview.is_none() {
            let webview_url = url.clone();
            let cmd_tx_input = self.browser_cmd_tx.clone();
            let webview = cx.new(|cx| {
                let mut wv = WebView::new(webview_url, 800, 600, cx);
                // Set up input forwarding
                if let Some(tx) = cmd_tx_input {
                    wv.set_input_callback(move |event| {
                        match event {
                            InputEvent::MouseDown { x, y, button } => {
                                let _ = tx.send(BrowserCommand::MouseEvent {
                                    event_type: "mousePressed".to_string(),
                                    x, y,
                                    button: Some(button),
                                    click_count: Some(1),
                                });
                            }
                            InputEvent::MouseUp { x, y, button } => {
                                let _ = tx.send(BrowserCommand::MouseEvent {
                                    event_type: "mouseReleased".to_string(),
                                    x, y,
                                    button: Some(button),
                                    click_count: Some(1),
                                });
                            }
                            InputEvent::MouseMove { x, y } => {
                                let _ = tx.send(BrowserCommand::MouseEvent {
                                    event_type: "mouseMoved".to_string(),
                                    x, y,
                                    button: None,
                                    click_count: None,
                                });
                            }
                            InputEvent::Scroll { x, y, delta_x: _, delta_y: _ } => {
                                // Scroll is sent as mouseWheel event
                                // Note: CDP uses deltaX/deltaY in the event, we'd need to extend BrowserCommand
                                let _ = tx.send(BrowserCommand::MouseEvent {
                                    event_type: "mouseWheel".to_string(),
                                    x, y,
                                    button: None,
                                    click_count: None,
                                });
                            }
                            InputEvent::KeyDown { key, code, text } => {
                                let _ = tx.send(BrowserCommand::KeyEvent {
                                    event_type: "keyDown".to_string(),
                                    key: Some(key),
                                    text,
                                    code: Some(code),
                                });
                            }
                            InputEvent::KeyUp { key, code } => {
                                let _ = tx.send(BrowserCommand::KeyEvent {
                                    event_type: "keyUp".to_string(),
                                    key: Some(key),
                                    text: None,
                                    code: Some(code),
                                });
                            }
                        }
                    });
                }
                wv
            });
            self.webview = Some(webview);
        }

        // Create URL bar if it doesn't exist
        if self.url_bar.is_none() {
            let initial_url = url.clone();
            let cmd_tx = self.browser_cmd_tx.clone();
            let url_bar = cx.new(|cx| {
                let mut bar = UrlBar::new(cx);
                bar.set_url(&initial_url, cx);
                // Set up navigation callback
                if let Some(tx) = cmd_tx {
                    bar.set_on_submit(move |url| {
                        let _ = tx.send(BrowserCommand::Navigate(url.to_string()));
                    });
                }
                bar
            });
            self.url_bar = Some(url_bar);
        }

        // Create command bar if it doesn't exist
        if self.command_bar.is_none() {
            let cmd_tx = self.browser_cmd_tx.clone();
            let cmd_tx_switch = self.browser_cmd_tx.clone();
            let cmd_tx_find = self.browser_cmd_tx.clone();
            let cmd_tx_clear = self.browser_cmd_tx.clone();
            // We need to get a WeakEntity to notify the app when command bar dismisses
            // For now, just create without dismiss callback (will add later with proper entity communication)
            let command_bar = cx.new(|cx| {
                let mut bar = CommandBar::new(cx);
                // Set up navigation callback
                if let Some(tx) = cmd_tx {
                    bar.set_on_navigate(move |url| {
                        log::info!("Command bar navigate to: {}", url);
                        let _ = tx.send(BrowserCommand::Navigate(url.to_string()));
                    });
                }
                // Set up tab switch callback
                if let Some(tx) = cmd_tx_switch {
                    bar.set_on_tab_switch(move |tab_id| {
                        log::info!("Command bar switch to tab: {}", tab_id);
                        let _ = tx.send(BrowserCommand::SwitchTab(tab_id));
                    });
                }
                // Set up find in page callback
                if let Some(tx) = cmd_tx_find {
                    bar.set_on_find(move |query, forward| {
                        log::info!("Command bar find: query='{}', forward={}", query, forward);
                        let _ = tx.send(BrowserCommand::FindInPage {
                            query: query.to_string(),
                            forward,
                        });
                    });
                }
                // Set up clear find callback
                if let Some(tx) = cmd_tx_clear {
                    bar.set_on_clear_find(move || {
                        log::info!("Command bar clear find");
                        let _ = tx.send(BrowserCommand::ClearFind);
                    });
                }
                bar
            });
            self.command_bar = Some(command_bar);
        }
        
        // Check if command bar was dismissed (focus lost) and hide it
        // This is a workaround until we have proper entity communication
        if self.command_bar_visible {
            if let Some(command_bar) = &self.command_bar {
                // Read the command bar and check its internal focus handle
                let cb = command_bar.read(cx);
                // Get App from context via deref
                let is_focused = gpui::Focusable::focus_handle(cb, cx).is_focused(window);
                if !is_focused {
                    // Command bar lost focus, hide it
                    self.command_bar_visible = false;
                }
            }
        }

        // Get command bar visibility for rendering
        let command_bar_visible = self.command_bar_visible;
        let command_bar_entity = self.command_bar.clone();

        div()
            .id("tangent-window")
            .size_full()
            .bg(Colors::bg_primary())
            .text_color(Colors::text_primary())
            // Handle global keyboard shortcuts
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                // Cmd+L to open command bar (navigate mode)
                if keystroke.key.as_str() == "l" && keystroke.modifiers.platform {
                    log::info!("Cmd+L pressed, opening command bar");
                    this.show_command_bar(window, cx);
                }
                // Cmd+K to open command bar (tab switch mode)
                else if keystroke.key.as_str() == "k" && keystroke.modifiers.platform {
                    log::info!("Cmd+K pressed, opening tab switcher");
                    this.show_command_bar_tab_switch(window, cx);
                }
                // Cmd+T for new tab
                else if keystroke.key.as_str() == "t" && keystroke.modifiers.platform {
                    log::info!("Cmd+T pressed, creating new tab");
                    let new_tab = this.browser_state.create_tab("about:blank".to_string());
                    let new_tab_id = new_tab.id;
                    this.browser_state.active_tab = Some(new_tab_id);
                    if let Some(url_bar) = &this.url_bar {
                        url_bar.update(cx, |bar, cx| {
                            bar.set_url("about:blank", cx);
                        });
                    }
                    if let Some(tx) = &this.browser_cmd_tx {
                        let _ = tx.send(BrowserCommand::NewTab(new_tab_id, "about:blank".to_string()));
                    }
                    cx.notify();
                }
                // Cmd+W to close current tab
                else if keystroke.key.as_str() == "w" && keystroke.modifiers.platform {
                    if let Some(tab_id) = this.browser_state.active_tab {
                        log::info!("Cmd+W pressed, closing tab");
                        if let Some(tx) = &this.browser_cmd_tx {
                            let _ = tx.send(BrowserCommand::CloseTab(tab_id));
                        }
                        this.browser_state.close_tab(tab_id);
                        // Update URL bar if we still have an active tab
                        if let Some(active_tab) = this.browser_state.active_tab() {
                            let tab_url = active_tab.url.clone();
                            if let Some(url_bar) = &this.url_bar {
                                url_bar.update(cx, |bar, cx| {
                                    bar.set_url(&tab_url, cx);
                                });
                            }
                        }
                        cx.notify();
                    }
                }
                // Cmd+B to toggle sidebar
                else if keystroke.key.as_str() == "b" && keystroke.modifiers.platform {
                    log::info!("Cmd+B pressed, toggling sidebar");
                    this.sidebar_collapsed = !this.sidebar_collapsed;
                    cx.notify();
                }
                // Cmd+D to split view horizontally
                else if keystroke.key.as_str() == "d" && keystroke.modifiers.platform && !keystroke.modifiers.shift {
                    log::info!("Cmd+D pressed, splitting horizontally");
                    if this.browser_state.split_horizontal() {
                        log::info!("Split created, now {} panes", this.browser_state.pane_count());
                        cx.notify();
                    }
                }
                // Cmd+Shift+D to close split
                else if keystroke.key.as_str() == "d" && keystroke.modifiers.platform && keystroke.modifiers.shift {
                    log::info!("Cmd+Shift+D pressed, closing split");
                    if this.browser_state.close_active_pane() {
                        log::info!("Split closed, now {} panes", this.browser_state.pane_count());
                        cx.notify();
                    }
                }
                // Cmd+Shift+\ for vertical split
                else if keystroke.key.as_str() == "\\" && keystroke.modifiers.platform && keystroke.modifiers.shift {
                    log::info!("Cmd+Shift+\\ pressed, splitting vertically");
                    if this.browser_state.split_vertical() {
                        log::info!("Vertical split created, now {} panes", this.browser_state.pane_count());
                        cx.notify();
                    }
                }
                // Cmd+F for find in page
                else if keystroke.key.as_str() == "f" && keystroke.modifiers.platform {
                    log::info!("Cmd+F pressed, opening find in page");
                    this.show_command_bar_search(window, cx);
                }
            }))
            .relative()
            .flex()
            .flex_row()
            // Sidebar
            .child(
                div()
                    .id("sidebar")
                    .h_full()
                    .w(sidebar_width)
                    .bg(Colors::bg_secondary())
                    .border_r_1()
                    .border_color(Colors::border_subtle())
                    .flex()
                    .flex_col()
                    // Traffic light space with collapse toggle
                    .child(
                        div()
                            .h(px(52.0))
                            .w_full()
                            .flex()
                            .items_end()
                            .justify_end()
                            .px(px(8.0))
                            .pb(px(4.0))
                            .child(
                                div()
                                    .id("sidebar-toggle")
                                    .size(px(24.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|el| el.bg(Colors::bg_hover()))
                                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _event: &gpui::MouseDownEvent, _window, cx| {
                                        this.sidebar_collapsed = !this.sidebar_collapsed;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(Colors::text_muted())
                                            .child(if sidebar_collapsed { ">" } else { "<" })
                                    )
                            )
                    )
                    .child(
                        div()
                            .id("space-switcher")
                            .w_full()
                            .px(px(8.0))
                            .py(px(8.0))
                            .flex()
                            .when(sidebar_collapsed, |el| el.flex_col().items_center().gap(px(4.0)))
                            .when(!sidebar_collapsed, |el| el.flex_row().flex_wrap().gap(px(4.0)))
                            .border_b_1()
                            .border_color(Colors::border_subtle())
                            .children(spaces.iter().map(|(space_id, name, icon, tab_count)| {
                                let space_id = *space_id;
                                let is_active = active_space_id == Some(space_id);
                                let icon_text = match icon {
                                    SpaceIcon::Emoji(e) => e.clone(),
                                    SpaceIcon::Symbol(s) => s.clone(),
                                };
                                let name = name.clone();
                                let tab_count = *tab_count;
                                // Can delete if: not the only space AND (not active OR no tabs)
                                let can_delete = spaces.len() > 1 && (!is_active || tab_count == 0);
                                
                                if sidebar_collapsed {
                                    // Collapsed: just show icon with delete on hover
                                    div()
                                        .id(ElementId::Name(format!("space-{}", space_id).into()))
                                        .size(px(32.0))
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .relative()
                                        .group("space-item")
                                        .when(is_active, |el| el.bg(Colors::accent()).text_color(Colors::bg_primary()))
                                        .when(!is_active, |el| el.hover(|e| e.bg(Colors::bg_hover())))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                            this.browser_state.switch_space(space_id);
                                            // Update URL bar if active tab changed
                                            if let Some(tab) = this.browser_state.active_tab() {
                                                let tab_url = tab.url.clone();
                                                if let Some(url_bar) = &this.url_bar {
                                                    url_bar.update(cx, |bar, cx| {
                                                        bar.set_url(&tab_url, cx);
                                                    });
                                                }
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_base()
                                                .child(icon_text)
                                        )
                                        // Delete button overlay (appears on hover)
                                        // Note: GPUI doesn't support stop_propagation, so the delete
                                        // action happens and then the space switch, but delete takes
                                        // precedence since it removes the space
                                        .when(can_delete, |el| {
                                            el.child(
                                                div()
                                                    .id(ElementId::Name(format!("delete-space-{}", space_id).into()))
                                                    .absolute()
                                                    .top(px(-4.0))
                                                    .right(px(-4.0))
                                                    .size(px(14.0))
                                                    .rounded_full()
                                                    .bg(Colors::bg_tertiary())
                                                    .border_1()
                                                    .border_color(Colors::border())
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .invisible()
                                                    .group_hover("space-item", |el| el.visible())
                                                    .hover(|el| el.bg(gpui::rgb(0xef4444)))
                                                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                                        this.browser_state.delete_space(space_id);
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(Colors::text_primary())
                                                            .child("x")
                                                    )
                                            )
                                        })
                                        .into_any_element()
                                } else {
                                    // Expanded: show icon, name, tab count, and delete button on hover
                                    div()
                                        .id(ElementId::Name(format!("space-{}", space_id).into()))
                                        .flex_1()
                                        .min_w(px(60.0))
                                        .h(px(36.0))
                                        .px(px(8.0))
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .relative()
                                        .group("space-item-expanded")
                                        .when(is_active, |el| el.bg(Colors::accent()).text_color(Colors::bg_primary()))
                                        .when(!is_active, |el| el.hover(|e| e.bg(Colors::bg_hover())))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                            this.browser_state.switch_space(space_id);
                                            // Update URL bar if active tab changed
                                            if let Some(tab) = this.browser_state.active_tab() {
                                                let tab_url = tab.url.clone();
                                                if let Some(url_bar) = &this.url_bar {
                                                    url_bar.update(cx, |bar, cx| {
                                                        bar.set_url(&tab_url, cx);
                                                    });
                                                }
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_base()
                                                .child(icon_text)
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_sm()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .when(is_active, |el| el.text_color(Colors::bg_primary()))
                                                .when(!is_active, |el| el.text_color(Colors::text_primary()))
                                                .child(name)
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .when(is_active, |el| el.text_color(Colors::bg_secondary()))
                                                .when(!is_active, |el| el.text_color(Colors::text_muted()))
                                                .child(format!("{}", tab_count))
                                        )
                                        // Delete button (appears on hover)
                                        .when(can_delete, |el| {
                                            el.child(
                                                div()
                                                    .id(ElementId::Name(format!("delete-space-exp-{}", space_id).into()))
                                                    .size(px(16.0))
                                                    .rounded(px(4.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .invisible()
                                                    .group_hover("space-item-expanded", |el| el.visible())
                                                    .hover(|el| el.bg(gpui::rgb(0xef4444)))
                                                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                                        this.browser_state.delete_space(space_id);
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(Colors::text_muted())
                                                            .child("x")
                                                    )
                                            )
                                        })
                                        .into_any_element()
                                }
                            }))
                            // New Space button
                            .child(
                                if sidebar_collapsed {
                                    div()
                                        .id("new-space-button")
                                        .size(px(32.0))
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .border_1()
                                        .border_color(Colors::border_subtle())
                                        .hover(|el| el.bg(Colors::bg_hover()).border_color(Colors::border()))
                                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _event: &gpui::MouseDownEvent, _window, cx| {
                                            // Create a new space with a default name
                                            let space_num = this.browser_state.spaces.len() + 1;
                                            let space = this.browser_state.create_space(format!("Space {}", space_num));
                                            let space_id = space.id;
                                            // Switch to the new space
                                            this.browser_state.switch_space(space_id);
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(Colors::text_muted())
                                                .child("+")
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .id("new-space-button")
                                        .h(px(36.0))
                                        .px(px(8.0))
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .border_1()
                                        .border_color(Colors::border_subtle())
                                        .hover(|el| el.bg(Colors::bg_hover()).border_color(Colors::border()))
                                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _event: &gpui::MouseDownEvent, _window, cx| {
                                            // Create a new space with a default name
                                            let space_num = this.browser_state.spaces.len() + 1;
                                            let space = this.browser_state.create_space(format!("Space {}", space_num));
                                            let space_id = space.id;
                                            // Switch to the new space
                                            this.browser_state.switch_space(space_id);
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(Colors::text_muted())
                                                .child("+")
                                        )
                                        .into_any_element()
                                }
                            )
                    )
                    // Pinned tabs section (compact icons)
                    .when(!pinned_tabs.is_empty(), |el| {
                        el.child(
                            div()
                                .id("pinned-tabs")
                                .w_full()
                                .px(px(8.0))
                                .py(px(8.0))
                                .flex()
                                .flex_wrap()
                                .gap(px(4.0))
                                .border_b_1()
                                .border_color(Colors::border_subtle())
                                .children(pinned_tabs.iter().map(|tab| {
                                    let is_active = Some(tab.id) == active_tab_id;
                                    let tab_id = tab.id;
                                    
                                    // Get favicon letter from domain
                                    let favicon_letter = url::Url::parse(&tab.url)
                                        .ok()
                                        .and_then(|u| u.host_str().map(|s| s.to_string()))
                                        .and_then(|domain| {
                                            let domain = domain.strip_prefix("www.").unwrap_or(&domain);
                                            domain.chars().next().map(|c| c.to_uppercase().to_string())
                                        })
                                        .unwrap_or_else(|| "?".to_string());

                                    div()
                                        .id(ElementId::Name(format!("pinned-tab-{}", tab.id).into()))
                                        .size(px(32.0))
                                        .rounded(px(8.0))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(is_active, |el| el.bg(Colors::bg_active()))
                                        .hover(|el| el.bg(Colors::bg_hover()))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event, _window, cx| {
                                            this.browser_state.active_tab = Some(tab_id);
                                            if let Some(tab) = this.browser_state.tabs.get(&tab_id) {
                                                let tab_url = tab.url.clone();
                                                if let Some(url_bar) = &this.url_bar {
                                                    url_bar.update(cx, |bar, cx| {
                                                        bar.set_url(&tab_url, cx);
                                                    });
                                                }
                                            }
                                            if let Some(tx) = &this.browser_cmd_tx {
                                                let _ = tx.send(BrowserCommand::SwitchTab(tab_id));
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .size(px(20.0))
                                                .rounded(px(4.0))
                                                .bg(Colors::bg_tertiary())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(if is_active {
                                                    Colors::text_primary()
                                                } else {
                                                    Colors::text_secondary()
                                                })
                                                .child(favicon_letter),
                                        )
                                }))
                        )
                    })
                    // Unpinned tabs list
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .px(px(8.0))
                            .py(px(4.0))
                            .flex()
                            .when(sidebar_collapsed, |el| el.flex_col().items_center().gap(px(4.0)))
                            .when(!sidebar_collapsed, |el| el.flex_col().gap(px(2.0)))
                            .children(unpinned_tabs.iter().map(|tab| {
                                let is_active = Some(tab.id) == active_tab_id;
                                let tab_title = tab.title.clone();
                                let tab_id = tab.id;
                                
                                // Get favicon letter from domain
                                let favicon_letter = url::Url::parse(&tab.url)
                                    .ok()
                                    .and_then(|u| u.host_str().map(|s| s.to_string()))
                                    .and_then(|domain| {
                                        // Skip www prefix
                                        let domain = domain.strip_prefix("www.").unwrap_or(&domain);
                                        domain.chars().next().map(|c| c.to_uppercase().to_string())
                                    })
                                    .unwrap_or_else(|| "?".to_string());

                                if sidebar_collapsed {
                                    // Collapsed: show only icon
                                    let drag_data = DraggedTab {
                                        tab_id,
                                        title: tab_title.clone(),
                                        favicon_letter: favicon_letter.clone(),
                                    };
                                    
                                    div()
                                        .id(ElementId::Name(format!("tab-{}", tab.id).into()))
                                        .size(px(32.0))
                                        .rounded(px(8.0))
                                        .cursor_grab()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(is_active, |el| el.bg(Colors::bg_active()))
                                        .hover(|el| el.bg(Colors::bg_hover()))
                                        // Drag-drop support
                                        .on_drag(drag_data, |data, _offset: Point<Pixels>, _window, cx| {
                                            cx.new(|_| data.clone())
                                        })
                                        .drag_over::<DraggedTab>(|style, _, _, _| {
                                            style
                                                .bg(Colors::bg_hover())
                                                .border_l_2()
                                                .border_color(Colors::accent())
                                        })
                                        .on_drop(cx.listener(move |this, dragged: &DraggedTab, _window, cx| {
                                            if let Some(target_index) = this.browser_state.tab_order
                                                .iter()
                                                .position(|id| *id == tab_id) 
                                            {
                                                this.browser_state.reorder_tab(dragged.tab_id, target_index);
                                                cx.notify();
                                            }
                                        }))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event, _window, cx| {
                                            this.browser_state.active_tab = Some(tab_id);
                                            if let Some(tab) = this.browser_state.tabs.get(&tab_id) {
                                                let tab_url = tab.url.clone();
                                                if let Some(url_bar) = &this.url_bar {
                                                    url_bar.update(cx, |bar, cx| {
                                                        bar.set_url(&tab_url, cx);
                                                    });
                                                }
                                            }
                                            if let Some(tx) = &this.browser_cmd_tx {
                                                let _ = tx.send(BrowserCommand::SwitchTab(tab_id));
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .size(px(20.0))
                                                .rounded(px(4.0))
                                                .bg(Colors::bg_tertiary())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(if is_active {
                                                    Colors::text_primary()
                                                } else {
                                                    Colors::text_secondary()
                                                })
                                                .child(favicon_letter),
                                        )
                                        .into_any_element()
                                } else {
                                    // Expanded: show full row with title and buttons
                                    let drag_data = DraggedTab {
                                        tab_id,
                                        title: tab_title.clone(),
                                        favicon_letter: favicon_letter.clone(),
                                    };
                                    
                                    div()
                                        .id(ElementId::Name(format!("tab-{}", tab.id).into()))
                                        .w_full()
                                        .h(px(32.0))
                                        .px(px(12.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .rounded(px(6.0))
                                        .cursor_grab()
                                        .when(is_active, |el| el.bg(Colors::bg_active()))
                                        .hover(|el| el.bg(Colors::bg_hover()))
                                        // Drag-drop support
                                        .on_drag(drag_data, |data, _offset: Point<Pixels>, _window, cx| {
                                            cx.new(|_| data.clone())
                                        })
                                        .drag_over::<DraggedTab>(|style, _, _, _| {
                                            style
                                                .bg(Colors::bg_hover())
                                                .border_t_2()
                                                .border_color(Colors::accent())
                                        })
                                        .on_drop(cx.listener(move |this, dragged: &DraggedTab, _window, cx| {
                                            // Find the index of the drop target tab
                                            if let Some(target_index) = this.browser_state.tab_order
                                                .iter()
                                                .position(|id| *id == tab_id) 
                                            {
                                                // Reorder the dragged tab to this position
                                                this.browser_state.reorder_tab(dragged.tab_id, target_index);
                                                cx.notify();
                                            }
                                        }))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event, _window, cx| {
                                            // Update local state
                                            this.browser_state.active_tab = Some(tab_id);
                                            
                                            // Also update URL bar to show this tab's URL
                                            if let Some(tab) = this.browser_state.tabs.get(&tab_id) {
                                                let tab_url = tab.url.clone();
                                                if let Some(url_bar) = &this.url_bar {
                                                    url_bar.update(cx, |bar, cx| {
                                                        bar.set_url(&tab_url, cx);
                                                    });
                                                }
                                            }
                                            
                                            // Send command to browser
                                            if let Some(tx) = &this.browser_cmd_tx {
                                                let _ = tx.send(BrowserCommand::SwitchTab(tab_id));
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            // Favicon placeholder with domain initial
                                            div()
                                                .size(px(16.0))
                                                .rounded(px(4.0))
                                                .bg(Colors::bg_tertiary())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(Colors::text_muted())
                                                .child(favicon_letter),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_sm()
                                                .text_color(if is_active {
                                                    Colors::text_primary()
                                                } else {
                                                    Colors::text_secondary()
                                                })
                                                .child(tab_title),
                                        )
                                        // Pin button
                                        .child(
                                            div()
                                                .id(ElementId::Name(format!("pin-tab-{}", tab_id).into()))
                                                .size(px(16.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(4.0))
                                                .cursor_pointer()
                                                .hover(|el| el.bg(Colors::bg_tertiary()))
                                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                                    // Toggle pin state
                                                    this.browser_state.toggle_pin(tab_id);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(Colors::text_muted())
                                                        .child("📌")
                                                )
                                        )
                                        // Close button
                                        .child(
                                            div()
                                                .id(ElementId::Name(format!("close-tab-{}", tab_id).into()))
                                                .size(px(16.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(4.0))
                                                .cursor_pointer()
                                                .hover(|el| el.bg(Colors::bg_tertiary()))
                                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _event: &gpui::MouseDownEvent, _window, cx| {
                                                    // Close button was clicked
                                                    
                                                    // Send command to browser first
                                                    if let Some(tx) = &this.browser_cmd_tx {
                                                        let _ = tx.send(BrowserCommand::CloseTab(tab_id));
                                                    }
                                                    
                                                    // Update local state
                                                    this.browser_state.close_tab(tab_id);
                                                    
                                                    // Update URL bar if we still have an active tab
                                                    if let Some(active_tab) = this.browser_state.active_tab() {
                                                        let tab_url = active_tab.url.clone();
                                                        if let Some(url_bar) = &this.url_bar {
                                                            url_bar.update(cx, |bar, cx| {
                                                                bar.set_url(&tab_url, cx);
                                                            });
                                                        }
                                                    }
                                                    
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(Colors::text_muted())
                                                        .child("x")
                                                )
                                        )
                                        .into_any_element()
                                }
                            })),
                    )
                    // New tab button
                    .child(
                        div()
                            .h(px(48.0))
                            .w_full()
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .when(sidebar_collapsed, |el| el.justify_center())
                            .child(
                                div()
                                    .id("new-tab-button")
                                    .when(sidebar_collapsed, |el| el.size(px(32.0)).justify_center())
                                    .when(!sidebar_collapsed, |el| el.w_full().h(px(32.0)).px(px(12.0)).gap(px(8.0)))
                                    .flex()
                                    .items_center()
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .hover(|el| el.bg(Colors::bg_hover()))
                                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _event, _window, cx| {
                                        // Create a new tab in local state
                                        let new_tab = this.browser_state.create_tab("about:blank".to_string());
                                        let new_tab_id = new_tab.id;
                                        this.browser_state.active_tab = Some(new_tab_id);
                                        
                                        // Update URL bar
                                        if let Some(url_bar) = &this.url_bar {
                                            url_bar.update(cx, |bar, cx| {
                                                bar.set_url("about:blank", cx);
                                            });
                                        }
                                        
                                        // Send command to browser
                                        if let Some(tx) = &this.browser_cmd_tx {
                                            let _ = tx.send(BrowserCommand::NewTab(new_tab_id, "about:blank".to_string()));
                                        }
                                        
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(Colors::text_secondary())
                                            .child(if sidebar_collapsed { "+" } else { "+ New Tab" }),
                                    ),
                            ),
                    ),
            )
            // Content area
            .child(
                div()
                    .id("content-area")
                    .flex_1()
                    .h_full()
                    .bg(Colors::bg_primary())
                    .flex()
                    .flex_col()
                    // Toolbar
                    .child(
                        div()
                            .id("toolbar")
                            .h(px(52.0))
                            .w_full()
                            .px(px(16.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .border_b_1()
                            .border_color(Colors::border_subtle())
                            // Navigation buttons
                            .child({
                                let cmd_tx_back = self.browser_cmd_tx.clone();
                                let cmd_tx_forward = self.browser_cmd_tx.clone();
                                let cmd_tx_reload = self.browser_cmd_tx.clone();
                                
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        nav_button_clickable("back-btn", "<", move || {
                                            if let Some(tx) = &cmd_tx_back {
                                                let _ = tx.send(BrowserCommand::GoBack);
                                            }
                                        })
                                    )
                                    .child(
                                        nav_button_clickable("forward-btn", ">", move || {
                                            if let Some(tx) = &cmd_tx_forward {
                                                let _ = tx.send(BrowserCommand::GoForward);
                                            }
                                        })
                                    )
                                    .child(
                                        nav_button_clickable("reload-btn", "R", move || {
                                            if let Some(tx) = &cmd_tx_reload {
                                                let _ = tx.send(BrowserCommand::Reload);
                                            }
                                        })
                                    )
                            })
                            // URL bar
                            .child(
                                if let Some(url_bar) = &self.url_bar {
                                    url_bar.clone().into_any_element()
                                } else {
                                    // Fallback static URL bar
                                    div()
                                        .id("url-bar")
                                        .flex_1()
                                        .h(px(32.0))
                                        .px(px(12.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(8.0))
                                        .bg(Colors::bg_tertiary())
                                        .border_1()
                                        .border_color(Colors::border())
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(Colors::text_secondary())
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(url),
                                        )
                                        .into_any_element()
                                },
                            )
                            // Connection status
                            .child(
                                div()
                                    .px(px(8.0))
                                    .text_xs()
                                    .text_color(if browser_connected {
                                        Colors::text_secondary()
                                    } else {
                                        Colors::text_muted()
                                    })
                                    .child(if browser_connected { "Connected" } else { "Connecting..." }),
                            ),
                    )
                    // Web content area with split view support
                    .child({
                        let layout = &self.browser_state.layout;
                        let active_pane = self.browser_state.active_pane;
                        let tabs = &self.browser_state.tabs;
                        let webview = &self.webview;
                        
                        div()
                            .id("web-content")
                            .flex_1()
                            .w_full()
                            .overflow_hidden()
                            .child(render_split_layout(layout, active_pane, webview, tabs))
                    }),
            )
            // Command bar overlay (rendered on top when visible)
            .when(command_bar_visible, |el| {
                if let Some(command_bar) = command_bar_entity {
                    el.child(command_bar)
                } else {
                    el
                }
            })
    }
}

fn nav_button_clickable<F>(id: &'static str, label: &'static str, on_click: F) -> impl IntoElement
where
    F: Fn() + 'static,
{
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|el| el.bg(Colors::bg_hover()))
        .on_mouse_down(gpui::MouseButton::Left, move |_event, _window, _cx| {
            on_click();
        })
        .child(div().text_sm().text_color(Colors::text_muted()).child(label))
}

/// Render split layout recursively
/// Active pane shows the webview, other panes show placeholder with tab title
fn render_split_layout(
    layout: &SplitLayout,
    active_pane: Option<PaneId>,
    webview: &Option<Entity<WebView>>,
    tabs: &std::collections::HashMap<TabId, state::tab::Tab>,
) -> gpui::AnyElement {
    match layout {
        SplitLayout::Pane(pane) => {
            let is_active = active_pane == Some(pane.id);
            let pane_id = pane.id;
            
            if is_active {
                // Active pane shows the webview
                if let Some(wv) = webview {
                    div()
                        .id(ElementId::Name(format!("pane-{}", pane_id).into()))
                        .size_full()
                        .border_2()
                        .border_color(Colors::accent())
                        .child(wv.clone())
                        .into_any_element()
                } else {
                    div()
                        .id(ElementId::Name(format!("pane-{}", pane_id).into()))
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(Colors::bg_tertiary())
                        .border_2()
                        .border_color(Colors::accent())
                        .child("Loading...")
                        .into_any_element()
                }
            } else {
                // Inactive pane shows placeholder with tab title
                let tab_title = pane.tab_id
                    .and_then(|tid| tabs.get(&tid))
                    .map(|t| t.title.clone())
                    .unwrap_or_else(|| "Empty".to_string());
                
                div()
                    .id(ElementId::Name(format!("pane-{}", pane_id).into()))
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .bg(Colors::bg_secondary())
                    .border_1()
                    .border_color(Colors::border_subtle())
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(Colors::text_secondary())
                            .child(tab_title)
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(Colors::text_muted())
                            .child("Click to focus")
                    )
                    .into_any_element()
            }
        }
        SplitLayout::Split { direction, first, second, ratio } => {
            let ratio = *ratio;
            let first_el = render_split_layout(first, active_pane, webview, tabs);
            let second_el = render_split_layout(second, active_pane, webview, tabs);
            
            match direction {
                SplitDirection::Horizontal => {
                    // Left/Right split
                    div()
                        .size_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .h_full()
                                .flex_basis(gpui::relative(ratio))
                                .child(first_el)
                        )
                        .child(
                            div()
                                .w(px(4.0))
                                .h_full()
                                .bg(Colors::border_subtle())
                                .cursor_col_resize()
                        )
                        .child(
                            div()
                                .h_full()
                                .flex_1()
                                .child(second_el)
                        )
                        .into_any_element()
                }
                SplitDirection::Vertical => {
                    // Top/Bottom split
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .flex_basis(gpui::relative(ratio))
                                .child(first_el)
                        )
                        .child(
                            div()
                                .h(px(4.0))
                                .w_full()
                                .bg(Colors::border_subtle())
                                .cursor_row_resize()
                        )
                        .child(
                            div()
                                .w_full()
                                .flex_1()
                                .child(second_el)
                        )
                        .into_any_element()
                }
            }
        }
    }
}

/// Spawn Chromium browser in a background thread with its own Tokio runtime
/// Now uses TabManager for proper multi-tab support via CDP Target API
fn spawn_chromium_browser(
    initial_url: String,
    initial_tab_id: TabId,
    tx: mpsc::UnboundedSender<BrowserMessage>,
    mut cmd_rx: mpsc::UnboundedReceiver<BrowserCommand>,
) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime");

        rt.block_on(async move {
            // Configure Chromium
            let mut config = ChromiumConfig::default();
            config.initial_url = initial_url.clone();
            config.width = 1280;
            config.height = 720;
            // GUI mode - Chrome window will be visible
            // Frame capture via screencast or screenshot
            config.headless = false;

            // Adjust path to be relative to the project root
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()));
            
            // Content Shell paths - preferred for now (better network support)
            let content_shell_paths = [
                // From cargo run in gpui-shell directory
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("../chromium/src/out/Tangent/Content Shell.app/Contents/MacOS/Content Shell")),
                // From project root
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("chromium/src/out/Tangent/Content Shell.app/Contents/MacOS/Content Shell")),
                // Relative to executable
                exe_dir.clone().map(|p| p.join("../../chromium/src/out/Tangent/Content Shell.app/Contents/MacOS/Content Shell")),
            ];
            
            // Full Chrome paths - fallback (has network issues in single-process mode)
            let chrome_paths = [
                // From cargo run in gpui-shell directory
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("../chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium")),
                // From project root
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium")),
                // Relative to executable
                exe_dir.map(|p| p.join("../../chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium")),
            ];

            // First try Content Shell (better network support, no single-process needed)
            let mut found_shell = false;
            for path in content_shell_paths.iter().flatten() {
                if path.exists() {
                    config.chromium_path = path.clone();
                    log::info!("Found Content Shell at: {:?}", path);
                    found_shell = true;
                    break;
                }
            }
            
            // Fall back to full Chrome if Content Shell not found
            if !found_shell {
                for path in chrome_paths.iter().flatten() {
                    if path.exists() {
                        config.chromium_path = path.clone();
                        log::warn!("Found full Chrome at: {:?}", path);
                        log::warn!("Note: Full Chrome may have network issues in single-process mode");
                        break;
                    }
                }
            }

            log::info!("Launching Chromium with config: path={:?}, url={}", 
                config.chromium_path, config.initial_url);

            let mut browser = ChromiumBrowser::new(config);

            // Set up frame callback
            let tx_frame = tx.clone();
            browser.on_frame(move |data, width, height| {
                let _ = tx_frame.send(BrowserMessage::Frame(data, width, height));
            });

            // Launch the browser
            match browser.launch().await {
                Ok(()) => {
                    log::info!("Chromium launched successfully");
                    let _ = tx.send(BrowserMessage::Connected);

                    // Create TabManager event channel
                    let (tab_event_tx, mut tab_event_rx) = mpsc::unbounded_channel();
                    
                    // Create TabManager with CDP client
                    let cdp_client = browser.cdp_client();
                    let tab_manager = std::sync::Arc::new(TabManager::new(cdp_client.clone(), tab_event_tx));
                    
                    // Initialize TabManager (enable Target domain)
                    if let Err(e) = tab_manager.initialize().await {
                        log::error!("Failed to initialize TabManager: {}", e);
                        let _ = tx.send(BrowserMessage::Error(e));
                    }
                    
                    // Register the initial tab (Chrome creates one page on launch)
                    match browser.get_initial_target().await {
                        Ok((target_id, session_id, title, url)) => {
                            log::info!("Registering initial tab: target={}, session={}", target_id, session_id);
                            if let Err(e) = tab_manager.register_existing_tab(
                                initial_tab_id,
                                target_id,
                                session_id,
                                url.clone(),
                                title.clone(),
                            ).await {
                                log::error!("Failed to register initial tab: {}", e);
                            } else {
                                // Navigate to the initial URL if it's different
                                if url != initial_url {
                                    if let Err(e) = tab_manager.navigate(initial_tab_id, &initial_url).await {
                                        log::error!("Failed to navigate initial tab: {}", e);
                                    }
                                }
                                let _ = tx.send(BrowserMessage::TabCreated(initial_tab_id));
                            }
                        }
                        Err(e) => {
                            log::error!("Failed to get initial target: {}", e);
                            let _ = tx.send(BrowserMessage::Error(e));
                        }
                    }
                    
                    // Start TabManager's page info polling
                    tab_manager.start_page_info_polling();

                    // Start window capture polling (macOS native capture)
                    log::info!("Starting window capture...");
                    let tx_capture = tx.clone();
                    let browser_pid = browser.pid();
                    std::thread::spawn(move || {
                        let mut capture = WindowCapture::new();
                        // Set the target PID if we have it
                        if let Some(pid) = browser_pid {
                            capture.set_pid(pid as i32);
                            log::info!("Window capture targeting PID {}", pid);
                        }
                        // Wait a bit for the Chrome window to appear
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        
                        let interval = std::time::Duration::from_millis(100); // ~10 FPS
                        let mut frame_count = 0u64;
                        
                        loop {
                            if let Some((width, height, data)) = capture.capture() {
                                frame_count += 1;
                                if frame_count.is_multiple_of(100) {
                                    log::debug!("Captured {} frames, {}x{}", frame_count, width, height);
                                }
                                if tx_capture.send(BrowserMessage::Frame(data, width, height)).is_err() {
                                    log::info!("Frame channel closed, stopping capture");
                                    break;
                                }
                            }
                            std::thread::sleep(interval);
                        }
                    });
                    log::info!("Window capture started");

                    // Clone tab_manager for the event handler task
                    let tx_events = tx.clone();
                    tokio::spawn(async move {
                        while let Some(event) = tab_event_rx.recv().await {
                            match event {
                                TabManagerEvent::TabUpdated(tab_id, title, url, favicon) => {
                                    let _ = tx_events.send(BrowserMessage::PageInfo(tab_id, title, url, favicon));
                                }
                                TabManagerEvent::TabLoaded(tab_id) => {
                                    log::debug!("Tab {} finished loading", tab_id);
                                }
                                TabManagerEvent::TabClosed(tab_id) => {
                                    let _ = tx_events.send(BrowserMessage::TabClosed(tab_id));
                                }
                                TabManagerEvent::TabError(tab_id, error) => {
                                    log::error!("Tab {} error: {}", tab_id, error);
                                }
                            }
                        }
                    });

                    // Main loop: handle commands through TabManager
                    loop {
                        tokio::select! {
                            cmd = cmd_rx.recv() => {
                                match cmd {
                                    Some(BrowserCommand::Navigate(url)) => {
                                        log::info!("Navigation command received: {}", url);
                                        if let Some(tab_id) = tab_manager.active_tab().await {
                                            if let Err(e) = tab_manager.navigate(tab_id, &url).await {
                                                log::error!("Failed to navigate: {}", e);
                                            }
                                        } else {
                                            log::warn!("No active tab for navigation");
                                        }
                                    }
                                    Some(BrowserCommand::GoBack) => {
                                        log::info!("Go back command received");
                                        if let Some(tab_id) = tab_manager.active_tab().await {
                                            if let Err(e) = tab_manager.go_back(tab_id).await {
                                                log::warn!("Failed to go back: {}", e);
                                            }
                                        }
                                    }
                                    Some(BrowserCommand::GoForward) => {
                                        log::info!("Go forward command received");
                                        if let Some(tab_id) = tab_manager.active_tab().await {
                                            if let Err(e) = tab_manager.go_forward(tab_id).await {
                                                log::warn!("Failed to go forward: {}", e);
                                            }
                                        }
                                    }
                                    Some(BrowserCommand::Reload) => {
                                        log::info!("Reload command received");
                                        if let Some(tab_id) = tab_manager.active_tab().await {
                                            if let Err(e) = tab_manager.reload(tab_id, false).await {
                                                log::error!("Failed to reload: {}", e);
                                            }
                                        }
                                    }
                                    Some(BrowserCommand::NewTab(tab_id, url)) => {
                                        log::info!("New tab command received: {} -> {}", tab_id, url);
                                        match tab_manager.create_tab_with_id(tab_id, &url).await {
                                            Ok(()) => {
                                                log::info!("Created new tab: {}", tab_id);
                                                let _ = tx.send(BrowserMessage::TabCreated(tab_id));
                                                // Activate the new tab
                                                if let Err(e) = tab_manager.switch_to_tab(tab_id).await {
                                                    log::warn!("Failed to switch to new tab: {}", e);
                                                }
                                            }
                                            Err(e) => {
                                                log::error!("Failed to create new tab: {}", e);
                                            }
                                        }
                                    }
                                    Some(BrowserCommand::CloseTab(tab_id)) => {
                                        log::info!("Close tab command received: {}", tab_id);
                                        if let Err(e) = tab_manager.close_tab(tab_id).await {
                                            log::error!("Failed to close tab: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::SwitchTab(tab_id)) => {
                                        log::info!("Switch tab command received: {}", tab_id);
                                        if let Err(e) = tab_manager.switch_to_tab(tab_id).await {
                                            log::error!("Failed to switch tab: {}", e);
                                        } else {
                                            // Notify UI that tab was switched
                                            let _ = tx.send(BrowserMessage::TabSwitched(tab_id));
                                        }
                                    }
                                    Some(BrowserCommand::MouseEvent { event_type, x, y, button, click_count }) => {
                                        log::debug!("Mouse event: {} at ({}, {})", event_type, x, y);
                                        if let Err(e) = browser.send_mouse_event(
                                            &event_type, x, y, 
                                            button.as_deref(), 
                                            click_count
                                        ).await {
                                            log::warn!("Failed to send mouse event: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::KeyEvent { event_type, key, text, code }) => {
                                        log::debug!("Key event: {} key={:?}", event_type, key);
                                        if let Err(e) = browser.send_key_event(
                                            &event_type,
                                            key.as_deref(),
                                            text.as_deref(),
                                            code.as_deref()
                                        ).await {
                                            log::warn!("Failed to send key event: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::FindInPage { query, forward }) => {
                                        log::debug!("Find in page: query='{}', forward={}", query, forward);
                                        let cdp_arc = browser.cdp_client();
                                        let cdp_guard = cdp_arc.lock().await;
                                        if let Some(cdp) = cdp_guard.as_ref() {
                                            if let Err(e) = cdp.find_in_page(&query, false, forward).await {
                                                log::warn!("Failed to find in page: {}", e);
                                            }
                                        }
                                    }
                                    Some(BrowserCommand::ClearFind) => {
                                        log::debug!("Clear find");
                                        let cdp_arc = browser.cdp_client();
                                        let cdp_guard = cdp_arc.lock().await;
                                        if let Some(cdp) = cdp_guard.as_ref() {
                                            if let Err(e) = cdp.clear_find().await {
                                                log::warn!("Failed to clear find: {}", e);
                                            }
                                        }
                                    }
                                    None => {
                                        log::info!("Command channel closed");
                                        tab_manager.shutdown().await;
                                        break;
                                    }
                                }
                            }
                            _ = tokio::time::sleep(tokio::time::Duration::from_secs(1)) => {
                                if !browser.is_connected().await {
                                    log::warn!("Browser disconnected");
                                    tab_manager.shutdown().await;
                                    break;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    log::error!("Failed to launch Chromium: {}", e);
                    let _ = tx.send(BrowserMessage::Error(e));
                }
            }
        });
    });
}

fn main() {
    env_logger::init();

    log::info!("Starting Tangent...");
    
    Application::new().run(move |cx: &mut App| {
        log::info!("Inside GPUI run closure");
        
        // Force app activation to ensure display link fires
        // This is needed when running from terminal
        platform::force_app_active();
        
        let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);

        // Create channels for browser communication
        let (browser_tx, browser_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

        // Load persisted state or create fresh
        let mut browser_state = load_state_or_default();
        
        // Determine initial tab: use active tab from state or create new
        let (initial_tab_id, initial_url) = if let Some(tab) = browser_state.active_tab() {
            log::info!("Restoring active tab: {} - {}", tab.title, tab.url);
            (tab.id, tab.url.clone())
        } else {
            // No active tab, create a new one
            let tab_id = uuid::Uuid::new_v4();
            let url = "https://example.com".to_string();
            
            browser_state.tabs.insert(tab_id, state::tab::Tab {
                id: tab_id,
                title: "Loading...".to_string(),
                url: url.clone(),
                loading: true,
                can_go_back: false,
                can_go_forward: false,
                favicon_url: None,
                pinned: false,
            });
            browser_state.tab_order.push(tab_id);
            browser_state.active_tab = Some(tab_id);
            
            // Add to active space
            if let Some(space) = browser_state.active_space_mut() {
                space.add_tab(tab_id);
            }
            
            log::info!("Created new initial tab: {}", tab_id);
            (tab_id, url)
        };

        // Spawn Chromium in a background thread with TabManager
        spawn_chromium_browser(initial_url.clone(), initial_tab_id, browser_tx, cmd_rx);

        cx.open_window(
            WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(12.0), px(12.0))),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    let mut app = TangentApp::new(browser_state, browser_rx, cmd_tx);
                    app.start_browser_polling(cx);
                    app.start_render_loop(cx);
                    app.start_state_persistence(cx);
                    app
                })
            },
        )
        .unwrap();

        // Activate the app and bring windows to front
        cx.activate(true);
        
        // Force activation again after a short delay to ensure window is visible
        // This is needed because the window might not exist yet when force_app_active is first called
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            platform::force_app_active();
            log::info!("Delayed force_app_active called");
        });
        
        // Start a background timer to force window redraws
        // This works around CVDisplayLink not firing when app isn't fully active
        platform::start_redraw_timer(33); // ~30 FPS
    });
    
    log::info!("Application exiting");
}
