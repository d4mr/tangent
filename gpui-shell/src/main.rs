use gpui::{
    div, prelude::*, px, size, App, Application, Bounds, Context, ElementId, Entity,
    Window, WindowBounds, WindowOptions,
};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use tokio::sync::mpsc;

mod browser;
mod state;
mod ui;

use browser::{ChromiumBrowser, ChromiumConfig};
use state::BrowserState;
use ui::colors::Colors;
use ui::url_bar::UrlBar;
use ui::webview::WebView;

/// Message sent from Chromium to update the UI
enum BrowserMessage {
    /// New frame available (JPEG data, width, height)
    Frame(Vec<u8>, u32, u32),
    /// Page info updated (title, URL)
    PageInfo(String, String),
    /// Navigation completed
    NavigationComplete(String),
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
}

struct TangentApp {
    browser_state: BrowserState,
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

    /// Start polling for browser messages
    fn start_browser_polling(&mut self, cx: &mut Context<Self>) {
        if let Some(mut rx) = self.browser_rx.take() {
            let connected = self.browser_connected.clone();
            
            cx.spawn(async move |this, cx| {
                while let Some(msg) = rx.recv().await {
                    match msg {
                        BrowserMessage::Frame(jpeg_data, width, height) => {
                            log::info!("Received frame: {}x{}, {} bytes", width, height, jpeg_data.len());
                            // Decode JPEG and update the webview
                            if let Ok(decoded) = decode_jpeg(&jpeg_data) {
                                log::debug!("Decoded frame to {} bytes BGRA", decoded.len());
                                let _ = this.update(cx, |app, cx| {
                                    app.has_frame = true;
                                    app.status_message = "Rendering...".to_string();
                                    if let Some(webview) = &app.webview {
                                        let decoded_for_webview = decoded.clone();
                                        webview.update(cx, |wv, cx| {
                                            // Update frame buffer with BGRA data
                                            if let Ok(mut fb) = wv.frame_buffer().lock() {
                                                if fb.width == width && fb.height == height {
                                                    fb.data = decoded_for_webview;
                                                    fb.dirty = true;
                                                }
                                            }
                                            cx.notify();
                                        });
                                    }
                                    cx.notify();
                                });
                            }
                        }
                        BrowserMessage::Connected => {
                            connected.store(true, Ordering::SeqCst);
                            log::info!("Browser connected notification received");
                            let _ = this.update(cx, |app, cx| {
                                app.status_message = "Connected to Chromium\n\nNavigation works - try typing a URL and press Enter.\nBack/Forward/Reload buttons work.\n\nNote: Content Shell has limited screenshot support.\nTo see web content rendered here, build full Chrome:\n./scripts/build-chromium.sh chrome".to_string();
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
                        BrowserMessage::NavigationComplete(url) => {
                            log::info!("Navigation complete: {}", url);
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.browser_state.active_tab();
        let (title, url) = if let Some(tab) = active_tab {
            (tab.title.clone(), tab.url.clone())
        } else {
            ("New Tab".to_string(), "about:blank".to_string())
        };

        let tabs: Vec<_> = self.browser_state.tabs.values().cloned().collect();
        let active_tab_id = self.browser_state.active_tab;
        let status_message = self.status_message.clone();
        let has_frame = self.has_frame;
        let browser_connected = self.browser_connected.load(Ordering::SeqCst);

        // Create webview if it doesn't exist
        if self.webview.is_none() {
            let webview_url = url.clone();
            let webview = cx.new(|cx| {
                WebView::new(webview_url, 800, 600, cx)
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
                    // Web content area with WebView
                    .child(
                        div()
                            .id("web-content")
                            .flex_1()
                            .w_full()
                            .overflow_hidden()
                            .child(
                                if has_frame {
                                    // Show the webview when we have frames
                                    if let Some(webview) = &self.webview {
                                        webview.clone().into_any_element()
                                    } else {
                                        div().into_any_element()
                                    }
                                } else {
                                    // Show status when no frames yet
                                    div()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(Colors::bg_tertiary())
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(16.0))
                                                .max_w(px(500.0))
                                                .child(
                                                    div()
                                                        .text_xl()
                                                        .text_color(Colors::text_primary())
                                                        .child(title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(Colors::text_muted())
                                                        .text_center()
                                                        .line_height(px(20.0))
                                                        .child(status_message),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(Colors::text_muted())
                                                        .child("Content Shell visible in separate window"),
                                                ),
                                        )
                                        .into_any_element()
                                }
                            ),
                    ),
            )
    }
}

fn nav_button(_id: &'static str, label: &'static str) -> impl IntoElement {
    div()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|el| el.bg(Colors::bg_hover()))
        .child(div().text_sm().text_color(Colors::text_muted()).child(label))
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
            // Content Shell doesn't support headless mode properly
            // It will show a window, but we use screencast to capture frames
            config.headless = false;

            // Adjust path to be relative to the project root
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()));
            
            // Try multiple possible locations - prefer full Chrome over Content Shell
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
                exe_dir.clone().map(|p| p.join("../../chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium")),
            ];
            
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
                exe_dir.map(|p| p.join("../../chromium/src/out/Tangent/Content Shell.app/Contents/MacOS/Content Shell")),
            ];

            // First try full Chrome (supports screenshot capture)
            let mut found_chrome = false;
            for path in chrome_paths.iter().flatten() {
                if path.exists() {
                    config.chromium_path = path.clone();
                    log::info!("Found full Chromium at: {:?}", path);
                    found_chrome = true;
                    break;
                }
            }
            
            // Fall back to Content Shell if Chrome not found
            if !found_chrome {
                for path in content_shell_paths.iter().flatten() {
                    if path.exists() {
                        config.chromium_path = path.clone();
                        log::warn!("Found Content Shell at: {:?}", path);
                        log::warn!("Screenshot capture may not work. Build full Chrome: ./scripts/build-chromium.sh chrome");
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

                    // Use screenshot polling instead of screencast
                    // (screencast requires the window to be visible, which doesn't work well)
                    log::info!("Starting screenshot polling...");
                    browser.start_screenshot_polling(100).await; // ~10 FPS
                    log::info!("Screenshot polling started");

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
                    app
                })
            },
        )
        .unwrap();

        cx.activate(true);
    });
    
    log::info!("Application exiting");
}
