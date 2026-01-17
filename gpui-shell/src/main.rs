use gpui::{
    div, prelude::*, px, size, App, Application, Bounds, Context, ElementId, Entity,
    Window, WindowBounds, WindowOptions,
};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use tokio::sync::mpsc;

mod browser;
mod platform;
mod state;
mod ui;

use browser::{ChromiumBrowser, ChromiumConfig, WindowCapture};
use state::BrowserState;
use ui::colors::Colors;
use ui::url_bar::UrlBar;
use ui::webview::WebView;
use ui::InputEvent;

/// Message sent from Chromium to update the UI
enum BrowserMessage {
    /// New frame available (BGRA data, width, height)
    Frame(Vec<u8>, u32, u32),
    /// Page info updated (title, URL)
    PageInfo(String, String),
    /// Error occurred
    Error(String),
    /// Browser connected
    Connected,
}

impl From<(String, String)> for BrowserMessage {
    fn from((title, url): (String, String)) -> Self {
        BrowserMessage::PageInfo(title, url)
    }
}

/// Commands sent to the browser
#[derive(Debug, Clone)]
enum BrowserCommand {
    /// Navigate to a URL
    Navigate(String),
    /// Go back
    GoBack,
    /// Go forward
    GoForward,
    /// Reload
    Reload,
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
}

struct TangentApp {
    browser_state: BrowserState,
    #[allow(dead_code)]
    webview: Option<Entity<WebView>>,
    /// URL bar entity
    url_bar: Option<Entity<UrlBar>>,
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
            browser_rx: Some(browser_rx),
            browser_cmd_tx: Some(browser_cmd_tx),
            browser_connected: Arc::new(AtomicBool::new(false)),
            has_frame: false,
            status_message: "Connecting to Chromium...".to_string(),
        }
    }

    /// Send a navigation command to the browser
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
                            log::info!("Received frame: {}x{}, {} bytes", width, height, bgra_data.len());
                            // Update the webview with BGRA data directly
                            // Note: refresh_windows() must be called within the update context
                            // so effects are properly flushed
                            cx.update(|cx| {
                                let update_result = this.update(cx, |app, cx| {
                                    let was_false = !app.has_frame;
                                    app.has_frame = true;
                                    if was_false {
                                        log::info!("First frame received, has_frame set to true");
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
                                            // Notify the WebView entity that it needs to re-render
                                            cx.notify();
                                        });
                                    } else {
                                        log::warn!("Frame received but webview not yet created");
                                    }
                                    // Also notify the app needs to re-render
                                    cx.notify();
                                });
                                if let Err(e) = update_result {
                                    log::error!("Failed to update TangentApp entity: {:?}", e);
                                }
                            });
                            // Force window refresh from async context
                            log::info!("Calling cx.refresh()");
                            cx.refresh();
                        }
                        BrowserMessage::Connected => {
                            connected.store(true, Ordering::SeqCst);
                            log::info!("Browser connected notification received");
                            let _ = this.update(cx, |app, cx| {
                                app.status_message = "Connected to Chromium\n\nBrowser controls work:\n- Type URL in the bar and press Enter\n- Use Back/Forward/Reload buttons\n\nChrome window is visible alongside this UI.\n(Frame capture in GPUI coming soon)".to_string();
                                cx.notify();
                            });
                        }
                        BrowserMessage::PageInfo(title, url) => {
                            log::info!("Page info: title='{}', url='{}'", title, url);
                            let _ = this.update(cx, |app, cx| {
                                // Update the active tab with the new page info
                                let url_clone = url.clone();
                                if let Some(tab_id) = app.browser_state.active_tab {
                                    if let Some(tab) = app.browser_state.tabs.get_mut(&tab_id) {
                                        tab.title = title;
                                        tab.url = url;
                                    }
                                }
                                // Update the URL bar
                                if let Some(url_bar) = &app.url_bar {
                                    url_bar.update(cx, |bar, cx| {
                                        bar.set_url(&url_clone, cx);
                                    });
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
}

/// Decode JPEG data to BGRA
fn decode_jpeg(jpeg_data: &[u8]) -> Result<Vec<u8>, String> {
    use image::io::Reader as ImageReader;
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
        let (title, url) = if let Some(tab) = active_tab {
            (tab.title.clone(), tab.url.clone())
        } else {
            ("New Tab".to_string(), "about:blank".to_string())
        };

        let tabs: Vec<_> = self.browser_state.tabs.values().cloned().collect();
        let active_tab_id = self.browser_state.active_tab;
        let status_message = self.status_message.clone();
        let browser_connected = self.browser_connected.load(Ordering::SeqCst);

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
                            InputEvent::Scroll { x, y, delta_x, delta_y } => {
                                // Scroll is sent as mouseWheel event
                                let _ = tx.send(BrowserCommand::MouseEvent {
                                    event_type: "mouseWheel".to_string(),
                                    x, y,
                                    button: None,
                                    click_count: None,
                                });
                                // Note: CDP uses deltaX/deltaY differently, would need to add scroll parameters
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

        div()
            .id("tangent-window")
            .size_full()
            .bg(Colors::bg_primary())
            .text_color(Colors::text_primary())
            .flex()
            .flex_row()
            // Sidebar
            .child(
                div()
                    .id("sidebar")
                    .h_full()
                    .w(px(260.0))
                    .bg(Colors::bg_secondary())
                    .border_r_1()
                    .border_color(Colors::border_subtle())
                    .flex()
                    .flex_col()
                    // Traffic light space
                    .child(div().h(px(52.0)).w_full())
                    // Tab list
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .px(px(8.0))
                            .py(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(tabs.iter().map(|tab| {
                                let is_active = Some(tab.id) == active_tab_id;
                                let tab_title = tab.title.clone();

                                div()
                                    .id(ElementId::Name(format!("tab-{}", tab.id).into()))
                                    .w_full()
                                    .h(px(32.0))
                                    .px(px(12.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .when(is_active, |el| el.bg(Colors::bg_active()))
                                    .hover(|el| el.bg(Colors::bg_hover()))
                                    .child(
                                        // Favicon placeholder
                                        div()
                                            .size(px(16.0))
                                            .rounded(px(4.0))
                                            .bg(Colors::bg_tertiary()),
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
                            .child(
                                div()
                                    .id("new-tab-button")
                                    .w_full()
                                    .h(px(32.0))
                                    .px(px(12.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .hover(|el| el.bg(Colors::bg_hover()))
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(Colors::text_secondary())
                                            .child("+ New Tab"),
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
                    // Web content area with WebView - always render webview
                    .child(
                        div()
                            .id("web-content")
                            .flex_1()
                            .w_full()
                            .overflow_hidden()
                            .child(
                                // Always render the webview - it will show placeholder if no frames
                                if let Some(webview) = &self.webview {
                                    webview.clone().into_any_element()
                                } else {
                                    // Fallback if webview not created yet
                                    div()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(Colors::bg_tertiary())
                                        .child("Loading...")
                                        .into_any_element()
                                }
                            ),
                    ),
            )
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

/// Spawn Chromium browser in a background thread with its own Tokio runtime
fn spawn_chromium_browser(
    initial_url: String,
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

                    // Navigate to the initial URL
                    if let Err(e) = browser.navigate(&initial_url).await {
                        log::error!("Failed to navigate: {}", e);
                        let _ = tx.send(BrowserMessage::Error(e));
                    }

                    // Wait for page to load
                    tokio::time::sleep(tokio::time::Duration::from_millis(1000)).await;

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
                                if frame_count % 100 == 0 {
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

                    // Start page info polling
                    log::info!("Starting page info polling...");
                    browser.start_page_info_polling(tx.clone()).await;
                    log::info!("Page info polling started");

                    // Main loop: handle commands and keep browser alive
                    loop {
                        tokio::select! {
                            cmd = cmd_rx.recv() => {
                                match cmd {
                                    Some(BrowserCommand::Navigate(url)) => {
                                        log::info!("Navigation command received: {}", url);
                                        if let Err(e) = browser.navigate(&url).await {
                                            log::error!("Failed to navigate: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::GoBack) => {
                                        log::info!("Go back command received");
                                        if let Err(e) = browser.go_back().await {
                                            log::warn!("Failed to go back: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::GoForward) => {
                                        log::info!("Go forward command received");
                                        if let Err(e) = browser.go_forward().await {
                                            log::warn!("Failed to go forward: {}", e);
                                        }
                                    }
                                    Some(BrowserCommand::Reload) => {
                                        log::info!("Reload command received");
                                        if let Err(e) = browser.reload(false).await {
                                            log::error!("Failed to reload: {}", e);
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
                                    None => {
                                        log::info!("Command channel closed");
                                        break;
                                    }
                                }
                            }
                            _ = tokio::time::sleep(tokio::time::Duration::from_secs(1)) => {
                                if !browser.is_connected().await {
                                    log::warn!("Browser disconnected");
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

        // Spawn Chromium in a background thread
        spawn_chromium_browser("https://example.com".to_string(), browser_tx, cmd_rx);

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
                let mut browser_state = BrowserState::new();
                // Create initial tabs
                let tab1 = browser_state.create_tab("https://example.com".to_string());
                browser_state.create_tab("https://google.com".to_string());
                browser_state.active_tab = Some(tab1.id);

                cx.new(|cx| {
                    let mut app = TangentApp::new(browser_state, browser_rx, cmd_tx);
                    app.start_browser_polling(cx);
                    app.start_render_loop(cx);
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
