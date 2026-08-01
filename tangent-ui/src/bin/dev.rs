//! Development harness for tangent-ui
//!
//! Run with: cargo run --bin tangent-ui-dev

use gpui::{
    App, AppContext, Application, Bounds, Context, CursorStyle, ElementId, FocusHandle, Focusable,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent,
    ParentElement, Pixels, Render, Styled, Window, WindowBounds, WindowOptions, div, hsla, px,
    size,
};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    log::info!("Starting tangent-ui dev harness");

    let platform = std::rc::Rc::new(gpui_macos::MacPlatform::new(false));
    Application::with_platform(platform).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);

        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: true,
                show: true,
                ..Default::default()
            },
            |_window, cx| cx.new(TangentDevApp::new),
        )
        .expect("Failed to open window");

        cx.activate(true);
    });
}

mod theme {
    use super::Hsla;
    use gpui::hsla;

    pub fn bg() -> Hsla {
        hsla(220.0 / 360.0, 0.08, 0.09, 1.0)
    }

    pub fn surface_hover() -> Hsla {
        hsla(220.0 / 360.0, 0.08, 0.16, 1.0)
    }

    pub fn surface_active() -> Hsla {
        hsla(220.0 / 360.0, 0.10, 0.22, 1.0)
    }

    pub fn content_background() -> Hsla {
        hsla(0.0, 0.0, 0.98, 1.0)
    }

    pub fn text_primary() -> Hsla {
        hsla(0.0, 0.0, 0.92, 1.0)
    }

    pub fn text_secondary() -> Hsla {
        hsla(0.0, 0.0, 0.55, 1.0)
    }

    pub fn text_muted() -> Hsla {
        hsla(0.0, 0.0, 0.38, 1.0)
    }

    pub fn overlay() -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.6)
    }

    pub fn input_bg() -> Hsla {
        hsla(220.0 / 360.0, 0.06, 0.12, 1.0)
    }

    pub fn cursor() -> Hsla {
        hsla(210.0 / 360.0, 0.8, 0.6, 1.0)
    }
}

/// A tab in the sidebar
#[derive(Clone, Debug)]
struct Tab {
    title: String,
    url: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommandPaletteMode {
    Navigate,
    NewTab,
}

/// Dev app state
struct TangentDevApp {
    tabs: Vec<Tab>,
    active_tab: usize,
    command_palette_open: bool,
    command_palette_mode: CommandPaletteMode,
    command_input: String,
    cursor_position: usize,
    focus_handle: FocusHandle,
    sidebar_width: Pixels,
    resizing_sidebar: bool,
}

impl TangentDevApp {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tabs: vec![
                Tab {
                    title: "GitHub".into(),
                    url: "https://github.com".into(),
                },
                Tab {
                    title: "Hacker News".into(),
                    url: "https://news.ycombinator.com".into(),
                },
                Tab {
                    title: "Rust Docs".into(),
                    url: "https://doc.rust-lang.org".into(),
                },
            ],
            active_tab: 0,
            command_palette_open: false,
            command_palette_mode: CommandPaletteMode::Navigate,
            command_input: String::new(),
            cursor_position: 0,
            focus_handle: cx.focus_handle(),
            sidebar_width: px(200.0),
            resizing_sidebar: false,
        }
    }

    fn current_url(&self) -> &str {
        self.tabs
            .get(self.active_tab)
            .map(|t| t.url.as_str())
            .unwrap_or("")
    }

    fn open_command_palette(&mut self, mode: CommandPaletteMode, cx: &mut Context<Self>) {
        self.command_palette_mode = mode;
        self.command_palette_open = true;
        self.command_input = match mode {
            CommandPaletteMode::Navigate => self.current_url().to_string(),
            CommandPaletteMode::NewTab => String::new(),
        };
        self.cursor_position = self.command_input.len();
        cx.notify();
    }

    fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        self.command_palette_open = false;
        cx.notify();
    }

    fn navigate_to(&mut self, url: String, cx: &mut Context<Self>) {
        let url = if url.contains('.') && !url.starts_with("http") {
            format!("https://{}", url)
        } else if !url.contains('.') {
            format!("https://duckduckgo.com/?q={}", urlencoding::encode(&url))
        } else {
            url
        };

        match self.command_palette_mode {
            CommandPaletteMode::Navigate => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.url = url.clone();
                    tab.title = extract_domain(&url);
                }
            }
            CommandPaletteMode::NewTab => {
                self.tabs.push(Tab {
                    title: extract_domain(&url),
                    url: url.clone(),
                });
                self.active_tab = self.tabs.len() - 1;
            }
        }
        self.close_command_palette(cx);
    }

    fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active_tab = index;
            cx.notify();
        }
    }

    fn handle_input_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();

        match key {
            "escape" => self.close_command_palette(cx),
            "enter" => {
                let input = self.command_input.clone();
                if !input.is_empty() {
                    self.navigate_to(input, cx);
                }
            }
            "backspace" => {
                if self.cursor_position > 0 {
                    self.command_input.remove(self.cursor_position - 1);
                    self.cursor_position -= 1;
                    cx.notify();
                }
            }
            "left" => {
                if self.cursor_position > 0 {
                    self.cursor_position -= 1;
                    cx.notify();
                }
            }
            "right" => {
                if self.cursor_position < self.command_input.len() {
                    self.cursor_position += 1;
                    cx.notify();
                }
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.control
                {
                    self.command_input.insert_str(self.cursor_position, ch);
                    self.cursor_position += ch.len();
                    cx.notify();
                }
            }
        }
    }
}

fn extract_domain(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|s| s.strip_prefix("www.").unwrap_or(s).to_string())
        })
        .unwrap_or_else(|| url.to_string())
}

fn format_url_for_display(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .map(|u| {
            let host = u.host_str().unwrap_or("");
            let host = host.strip_prefix("www.").unwrap_or(host);
            let path = u.path();
            if path == "/" || path.is_empty() {
                host.to_string()
            } else {
                format!("{}{}", host, path)
            }
        })
        .unwrap_or_else(|| url.to_string())
}

impl Focusable for TangentDevApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TangentDevApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs.clone();
        let active_tab = self.active_tab;
        let url_display = format_url_for_display(self.current_url());
        let command_palette_open = self.command_palette_open;
        let command_palette_mode = self.command_palette_mode;
        let command_input = self.command_input.clone();
        let cursor_position = self.cursor_position;
        let sidebar_width = self.sidebar_width;

        let mut root = div()
            .id("root")
            .track_focus(&self.focus_handle)
            .size_full()
            .font_family(".SystemUIFont")
            .text_xs()
            .bg(theme::bg())
            .text_color(theme::text_primary())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if this.resizing_sidebar {
                    let new_width = event.position.x.max(px(120.0)).min(px(400.0));
                    this.sidebar_width = new_width;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing_sidebar {
                        this.resizing_sidebar = false;
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if this.command_palette_open {
                    this.handle_input_key(event, cx);
                } else {
                    let key = event.keystroke.key.as_str();
                    if key == "l" && event.keystroke.modifiers.platform {
                        this.open_command_palette(CommandPaletteMode::Navigate, cx);
                    } else if key == "t" && event.keystroke.modifiers.platform {
                        this.open_command_palette(CommandPaletteMode::NewTab, cx);
                    }
                }
            }))
            .flex()
            .flex_col()
            // Tiny URL bar strip at very top
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(28.0))
                    .child(div().w(px(70.0))) // Traffic light spacer
                    .child(
                        div()
                            .id("url-bar")
                            .flex_1()
                            .max_w(px(400.0))
                            .h(px(18.0))
                            .mx(px(12.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .bg(theme::input_bg())
                            .hover(|s| s.bg(theme::surface_hover()))
                            .cursor_pointer()
                            .text_color(theme::text_secondary())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.open_command_palette(CommandPaletteMode::Navigate, cx);
                                }),
                            )
                            .child(url_display),
                    )
                    .child(div().w(px(70.0))),
            )
            // Main content row
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    // Sidebar
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .h_full()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w(sidebar_width)
                                    .h_full()
                                    .px(px(8.0))
                                    .pt(px(4.0))
                                    .gap(px(1.0))
                                    // New Tab button at TOP
                                    .child(render_new_tab_button(
                                        command_palette_open,
                                        command_palette_mode,
                                        cx,
                                    ))
                                    // Tabs list
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .pt(px(8.0))
                                            .gap(px(1.0))
                                            .children(tabs.iter().enumerate().map(|(i, tab)| {
                                                render_tab(i, &tab.title, i == active_tab, cx)
                                            })),
                                    ),
                            )
                            // Resize handle
                            .child(
                                div()
                                    .id("resize-handle")
                                    .w(px(4.0))
                                    .h_full()
                                    .cursor(CursorStyle::ResizeLeftRight)
                                    .hover(|s| s.bg(theme::surface_hover()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.resizing_sidebar = true;
                                            cx.notify();
                                        }),
                                    ),
                            ),
                    )
                    // Content area
                    .child(
                        div().flex_1().h_full().pr(px(6.0)).pb(px(6.0)).child(
                            div()
                                .size_full()
                                .rounded(px(8.0))
                                .bg(theme::content_background())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(hsla(0.0, 0.0, 0.5, 1.0))
                                .child(format!("Web content: {}", self.current_url())),
                        ),
                    ),
            );

        // Command palette overlay
        if command_palette_open {
            root = root.child(render_command_palette(
                command_palette_mode,
                &command_input,
                cursor_position,
                cx,
            ));
        }

        root
    }
}

fn render_new_tab_button(
    palette_open: bool,
    palette_mode: CommandPaletteMode,
    cx: &mut Context<TangentDevApp>,
) -> impl IntoElement + use<> {
    let is_active = palette_open && palette_mode == CommandPaletteMode::NewTab;

    let mut btn = div()
        .id("new-tab")
        .flex()
        .items_center()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .text_color(theme::text_secondary())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.open_command_palette(CommandPaletteMode::NewTab, cx);
            }),
        );

    if is_active {
        btn = btn
            .bg(theme::surface_active())
            .text_color(theme::text_primary());
    } else {
        btn = btn.hover(|s| s.bg(theme::surface_hover()));
    }

    btn.child("+ New Tab")
}

fn render_tab(
    index: usize,
    title: &str,
    is_active: bool,
    cx: &mut Context<TangentDevApp>,
) -> impl IntoElement + use<> {
    let title = title.to_string();

    let mut tab = div()
        .id(ElementId::Name(format!("tab-{}", index).into()))
        .flex()
        .items_center()
        .w_full()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.switch_tab(index, cx);
            }),
        );

    if is_active {
        tab = tab.bg(theme::surface_active());
    } else {
        tab = tab.hover(|s| s.bg(theme::surface_hover()));
    }

    tab.child(title)
}

fn render_command_palette(
    mode: CommandPaletteMode,
    input: &str,
    cursor_pos: usize,
    cx: &mut Context<TangentDevApp>,
) -> impl IntoElement + use<> {
    let input = input.to_string();

    div()
        .id("overlay")
        .absolute()
        .inset_0()
        .bg(theme::overlay())
        .flex()
        .flex_col()
        .items_center()
        .pt(px(80.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.close_command_palette(cx);
            }),
        )
        .child(
            div()
                .id("palette")
                .w(px(480.0))
                .bg(theme::bg())
                .rounded(px(8.0))
                .border_1()
                .border_color(hsla(0.0, 0.0, 0.2, 1.0))
                .overflow_hidden()
                // Clicking inside palette shouldn't close it - but we can't stop propagation
                // so we handle it differently: the palette input area captures focus
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(44.0))
                        .px(px(14.0))
                        .on_mouse_down(MouseButton::Left, |_, _, _| {
                            // Capture click, don't propagate
                        })
                        .child(render_input_with_cursor(&input, cursor_pos)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(28.0))
                        .px(px(14.0))
                        .border_t_1()
                        .border_color(hsla(0.0, 0.0, 0.15, 1.0))
                        .text_color(theme::text_muted())
                        .on_mouse_down(MouseButton::Left, |_, _, _| {})
                        .child(match mode {
                            CommandPaletteMode::Navigate => "Navigate",
                            CommandPaletteMode::NewTab => "New Tab",
                        })
                        .child("↵ Go  ⎋ Close"),
                ),
        )
}

fn render_input_with_cursor(text: &str, cursor_pos: usize) -> impl IntoElement + use<> {
    let before = &text[..cursor_pos.min(text.len())];
    let after = &text[cursor_pos.min(text.len())..];

    div()
        .flex()
        .items_center()
        .flex_1()
        .text_sm()
        .child(
            div()
                .text_color(theme::text_primary())
                .child(before.to_string()),
        )
        .child(div().w(px(1.5)).h(px(16.0)).bg(theme::cursor()))
        .child(
            div()
                .text_color(theme::text_primary())
                .child(after.to_string()),
        )
}
