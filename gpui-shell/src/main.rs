use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, size, App, Application, Bounds, Context, ElementId, Entity,
    WeakEntity, AsyncApp, Window, WindowBounds, WindowOptions,
};
use tangent_cef::{Cef, CefSettings, BrowserSettings};

mod state;
mod ui;

use state::BrowserState;
use ui::colors::Colors;
use ui::webview::WebView;

/// Global CEF instance - must live for the duration of the application
static mut CEF_INSTANCE: Option<Arc<Cef>> = None;

struct TangentApp {
    browser_state: BrowserState,
    webview: Option<Entity<WebView>>,
    cef: Option<Arc<Cef>>,
    cef_init_attempted: bool,
}

impl TangentApp {
    fn pump_cef_messages(&mut self, cx: &mut Context<Self>) {
        // CEF INITIALIZATION IS CURRENTLY DISABLED
        //
        // CEF's cef_initialize() blocks on macOS waiting for helper subprocess IPC.
        // The IPC requires the main run loop to be running, but cef_initialize blocks
        // the main thread, creating a deadlock.
        //
        // BLOCKER: Need to restructure to either:
        // 1. Let CEF own the run loop and integrate GPUI as callbacks
        // 2. Run CEF in a separate process with IPC to GPUI
        // 3. Use synchronous initialization before GPUI (requires NSApp changes)
        //
        // For now, the UI works but web content shows a test pattern instead of
        // actual web pages. See IMPLEMENTATION_PLAN.md for details.
        
        if !self.cef_init_attempted {
            self.cef_init_attempted = true;
            log::warn!("CEF disabled: initialization blocks on macOS. UI will work but no web content.");
        }
        
        // Pump CEF messages if CEF is available (currently never)
        if let Some(ref cef) = self.cef {
            cef.do_message_loop_work();
        }
        
        // Schedule next pump for when CEF is eventually enabled
        self.schedule_next_pump(cx);
    }
    
    fn schedule_next_pump(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async |this: WeakEntity<TangentApp>, cx: &mut AsyncApp| {
            // Pump CEF messages at ~60fps
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let _ = this.update(cx, |this, cx| {
                this.pump_cef_messages(cx);
                cx.notify();
            });
        }).detach();
    }
}

impl Render for TangentApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.browser_state.active_tab();
        let (title, url) = if let Some(tab) = active_tab {
            (tab.title.clone(), tab.url.clone())
        } else {
            ("New Tab".to_string(), "about:blank".to_string())
        };

        let tabs: Vec<_> = self.browser_state.tabs.values().cloned().collect();
        let active_tab_id = self.browser_state.active_tab;

        // Create webview if it doesn't exist
        if self.webview.is_none() {
            let cef = self.cef.clone();
            let webview_url = url.clone();
            let webview = cx.new(|cx| {
                let mut webview = WebView::new(webview_url.clone(), 800, 600, cx);
                
                // If CEF is available, create a browser
                if let Some(ref cef) = cef {
                    let settings = BrowserSettings::new(&webview_url).with_size(800, 600);
                    match cef.create_browser(settings) {
                        Ok(browser) => {
                            log::info!("Created CEF browser for URL: {}", webview_url);
                            webview.set_cef_browser(browser);
                        }
                        Err(e) => {
                            log::error!("Failed to create CEF browser: {}", e);
                        }
                    }
                }
                
                webview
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
                                                        .child("Web content will render here via CEF"),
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

/// Initialize CEF.
fn initialize_cef() -> Option<Arc<Cef>> {
    log::info!("Initializing CEF...");
    
    let cef_settings = CefSettings {
        log_severity: tangent_cef::LogSeverity::Info,
        remote_debugging_port: 0, // Disable remote debugging for now to avoid KVO conflicts
        ..Default::default()
    };
    
    // Log helper path for debugging
    if let Some(ref helper) = cef_settings.browser_subprocess_path {
        log::info!("CEF helper path: {:?}", helper);
    } else {
        log::warn!("No CEF helper found. Build with: cd tangent-cef-helper && cargo build");
    }
    
    match Cef::initialize(cef_settings) {
        Ok(cef) => {
            log::info!("CEF initialized successfully");
            Some(Arc::new(cef))
        }
        Err(e) => {
            log::warn!("Failed to initialize CEF: {}. Running without CEF.", e);
            None
        }
    }
}

fn main() {
    env_logger::init();

    log::info!("Starting application...");
    
    // NOTE: CEF initialization currently hangs on macOS because it needs the run loop
    // to be running for subprocess IPC. We start GPUI first (which owns the run loop),
    // then initialize CEF lazily on the first message pump.
    //
    // This works because:
    // 1. GPUI creates NSApplication and starts the run loop
    // 2. On first message pump, we call cef_initialize() 
    // 3. The run loop is now running, so subprocess IPC works
    // 4. cef_initialize() returns and we proceed normally
    
    Application::new().run(move |cx: &mut App| {
        log::info!("Inside GPUI run closure");
        
        let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);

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

                let app_entity = cx.new(|cx| {
                    let mut app = TangentApp {
                        browser_state,
                        webview: None,
                        cef: None, // Will be initialized on first message pump
                        cef_init_attempted: false,
                    };
                    
                    // Start CEF message pump (will also initialize CEF on first call)
                    app.pump_cef_messages(cx);
                    
                    app
                });
                
                app_entity
            },
        )
        .unwrap();

        cx.activate(true);
    });
    
    // CEF will be shut down when the Arc is dropped
    log::info!("Application exiting");
}
