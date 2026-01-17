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
use ui::webview::WebView;

/// Message sent from Chromium to update the UI
enum BrowserMessage {
    /// New frame available (JPEG data, width, height)
    Frame(Vec<u8>, u32, u32),
    /// Navigation completed
    NavigationComplete(String),
    /// Error occurred
    Error(String),
    /// Browser connected
    Connected,
}

struct TangentApp {
    browser_state: BrowserState,
    webview: Option<Entity<WebView>>,
    /// Channel to receive messages from Chromium
    browser_rx: Option<mpsc::UnboundedReceiver<BrowserMessage>>,
    /// Whether Chromium is connected
    browser_connected: Arc<AtomicBool>,
}

impl TangentApp {
    fn new(browser_state: BrowserState, browser_rx: mpsc::UnboundedReceiver<BrowserMessage>) -> Self {
        Self {
            browser_state,
            webview: None,
            browser_rx: Some(browser_rx),
            browser_connected: Arc::new(AtomicBool::new(false)),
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
                                });
                            }
                        }
                        BrowserMessage::Connected => {
                            connected.store(true, Ordering::SeqCst);
                            log::info!("Browser connected notification received");
                            let _ = this.update(cx, |_app, cx| {
                                cx.notify();
                            });
                        }
                        BrowserMessage::NavigationComplete(url) => {
                            log::info!("Navigation complete: {}", url);
                        }
                        BrowserMessage::Error(e) => {
                            log::error!("Browser error: {}", e);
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
        let browser_connected = self.browser_connected.load(Ordering::SeqCst);

        // Create webview if it doesn't exist
        if self.webview.is_none() {
            let webview_url = url.clone();
            let webview = cx.new(|cx| {
                WebView::new(webview_url, 800, 600, cx)
            });
            self.webview = Some(webview);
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
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(nav_button("back-btn", "<"))
                                    .child(nav_button("forward-btn", ">"))
                                    .child(nav_button("reload-btn", "R")),
                            )
                            // URL bar
                            .child(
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
                                    ),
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
                                if let Some(webview) = &self.webview {
                                    webview.clone().into_any_element()
                                } else {
                                    // Fallback placeholder
                                    div()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .gap(px(16.0))
                                                .child(div().text_xl().text_color(Colors::text_primary()).child(title))
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .text_color(Colors::text_muted())
                                                        .child("Web content will render here via Chromium"),
                                                ),
                                        )
                                        .into_any_element()
                                }
                            ),
                    ),
            )
    }
}

fn nav_button(id: &'static str, label: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|el| el.bg(Colors::bg_hover()))
        .child(div().text_sm().text_color(Colors::text_muted()).child(label))
}

/// Spawn Chromium browser in a background thread with its own Tokio runtime
fn spawn_chromium_browser(
    initial_url: String,
    tx: mpsc::UnboundedSender<BrowserMessage>,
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
            
            // Try multiple possible locations for Content Shell
            let possible_paths = [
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

            for path in possible_paths.iter().flatten() {
                if path.exists() {
                    config.chromium_path = path.clone();
                    log::info!("Found Chromium at: {:?}", path);
                    break;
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

                    // Keep the browser alive
                    loop {
                        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
                        if !browser.is_connected().await {
                            log::warn!("Browser disconnected");
                            break;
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

        // Create channel for browser communication
        let (browser_tx, browser_rx) = mpsc::unbounded_channel();

        // Spawn Chromium in a background thread
        spawn_chromium_browser("https://example.com".to_string(), browser_tx);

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
                    let mut app = TangentApp::new(browser_state, browser_rx);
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
