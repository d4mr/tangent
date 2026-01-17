use gpui::{
    div, prelude::*, px, size, App, Application, Bounds, Context, ElementId, Entity,
    Window, WindowBounds, WindowOptions,
};

mod state;
mod ui;

use state::BrowserState;
use ui::colors::Colors;
use ui::webview::WebView;

struct TangentApp {
    browser_state: BrowserState,
    webview: Option<Entity<WebView>>,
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

fn main() {
    env_logger::init();

    log::info!("Starting Tangent...");
    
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

                cx.new(|_cx| {
                    TangentApp {
                        browser_state,
                        webview: None,
                    }
                })
            },
        )
        .unwrap();

        cx.activate(true);
    });
    
    log::info!("Application exiting");
}
