//! The per-window GPUI view (sidebar, URL bar, command palette) and the
//! window registry.
//!
//! Rendering reads the global [`BrowserState`] plus this window's
//! [`WindowState`]; any FFI mutation calls [`notify_window`]/[`notify_all_windows`]
//! so GPUI redraws on the next host frame tick.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use gpui::{
    App, AppContext, Application, ApplicationHandle, Bounds, Context, ElementId, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Styled,
    Window, WindowBounds, WindowHandle, WindowOptions, div, px,
};

use crate::embedded_platform::TangentPlatform;
use crate::embedded_window::EmbeddedWindowInner;
use crate::state::{BROWSER, ContentBoundsCallback, EventCallback, PaletteMode, WindowState};

thread_local! {
    /// One GPUI application per process, created lazily on the host's UI
    /// thread and kept alive for the process lifetime.
    static GPUI_APP: RefCell<Option<(ApplicationHandle, Rc<TangentPlatform>)>> =
        const { RefCell::new(None) };

    /// Live windows, for state-change notification fan-out.
    static WINDOWS: RefCell<Vec<WindowEntry>> = const { RefCell::new(Vec::new()) };

    /// Nonzero while a host->GPUI dispatch (frame tick, input, resize) is on
    /// the stack. GPUI's app state is a RefCell; re-entering `app.update`
    /// from an event callback (GPUI input -> host event -> host calls FFI)
    /// double-borrows and panics. Work needing the app while dispatching is
    /// queued and drained when the outermost dispatch unwinds.
    static DISPATCH_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static DEFERRED_HOST_WORK: RefCell<Vec<Box<dyn FnOnce()>>> =
        const { RefCell::new(Vec::new()) };
}

pub(crate) struct DispatchGuard;

impl DispatchGuard {
    pub(crate) fn enter() -> DispatchGuard {
        DISPATCH_DEPTH.with(|depth| depth.set(depth.get() + 1));
        DispatchGuard
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        let depth = DISPATCH_DEPTH.with(|depth| {
            let value = depth.get() - 1;
            depth.set(value);
            value
        });
        if depth == 0 {
            // Drain queued work now that GPUI's borrow is released. Work may
            // queue more work (guarded again inside), so loop.
            loop {
                let next = DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().pop());
                match next {
                    Some(work) => work(),
                    None => break,
                }
            }
        }
    }
}

/// Run now when safe, or queue until the current GPUI dispatch unwinds.
pub(crate) fn run_or_defer(work: impl FnOnce() + 'static) {
    if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
        DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push(Box::new(work)));
    } else {
        work();
    }
}

#[derive(Clone)]
pub struct WindowEntry {
    pub window: Rc<EmbeddedWindowInner>,
    pub gpui_window: WindowHandle<BrowserFrame>,
    pub state: Rc<RefCell<WindowState>>,
}

/// Opaque handle passed through FFI, one per host window.
pub struct TangentWindowHandle {
    pub entry: WindowEntry,
}

pub(crate) fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    GPUI_APP.with(|slot| {
        let slot = slot.borrow();
        slot.as_ref().map(|(app, _)| app.update(f))
    })
}

/// Redraw one window on its next frame tick.
pub fn notify_window(entry: &WindowEntry) {
    let handle = entry.gpui_window;
    run_or_defer(move || {
        with_app(|cx| {
            handle.update(cx, |_, _, cx| cx.notify()).ok();
        });
    });
}

/// Redraw every window (global state changed).
pub fn notify_all_windows() {
    run_or_defer(|| {
        let entries = WINDOWS.with(|windows| windows.borrow().clone());
        with_app(|cx| {
            for entry in &entries {
                entry.gpui_window.update(cx, |_, _, cx| cx.notify()).ok();
            }
        });
    });
}

pub fn create_window(
    parent_view: NonNull<c_void>,
    width: f64,
    height: f64,
    scale_factor: f32,
    user_data: *mut c_void,
    event_callback: Option<EventCallback>,
    content_bounds_callback: Option<ContentBoundsCallback>,
) -> Result<Box<TangentWindowHandle>, String> {
    let state = Rc::new(RefCell::new(WindowState::new(
        width,
        height,
        user_data,
        event_callback,
        content_bounds_callback,
    )));

    let entry = GPUI_APP.with(|app_slot| -> Result<WindowEntry, String> {
        let mut app_slot = app_slot.borrow_mut();
        if app_slot.is_none() {
            let platform = TangentPlatform::new();
            let app = Application::with_platform(platform.clone()).run_embedded(|_cx| {});
            *app_slot = Some((app, platform));
        }
        let (app, platform) = app_slot.as_ref().expect("initialized above");

        platform.set_next_parent_view(parent_view, scale_factor);

        let state_for_view = state.clone();
        let gpui_window = app.update(|cx: &mut App| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::Point::default(),
                        gpui::Size {
                            width: px(width as f32),
                            height: px(height as f32),
                        },
                    ))),
                    titlebar: None,
                    focus: false,
                    show: true,
                    ..Default::default()
                },
                move |_window, cx| {
                    let focus_handle = cx.focus_handle();
                    cx.new(|_cx| BrowserFrame {
                        state: state_for_view.clone(),
                        focus_handle,
                    })
                },
            )
            .map_err(|e| format!("failed to open embedded window: {e:?}"))
        })?;

        let window = platform
            .take_last_window()
            .ok_or_else(|| "platform did not record the opened window".to_string())?;

        Ok(WindowEntry {
            window,
            gpui_window,
            state,
        })
    })?;

    WINDOWS.with(|windows| windows.borrow_mut().push(entry.clone()));

    entry.state.borrow().report_content_bounds();
    Ok(Box::new(TangentWindowHandle { entry }))
}

pub fn destroy_window(handle: TangentWindowHandle) {
    handle.entry.state.borrow_mut().clear_callbacks();
    handle.entry.window.clear_callbacks();

    let target = handle.entry.gpui_window;
    WINDOWS.with(|windows| {
        windows
            .borrow_mut()
            .retain(|entry| entry.gpui_window != target)
    });
    with_app(|cx| {
        target.update(cx, |_, window, _| window.remove_window()).ok();
    });
}

/// The root GPUI view for one window's browser chrome.
pub struct BrowserFrame {
    state: Rc<RefCell<WindowState>>,
    focus_handle: FocusHandle,
}

impl BrowserFrame {
    fn send_event(&self, event_json: &str) {
        // Copy the callback out and DROP the borrow before invoking: the host
        // reacts synchronously (e.g. tab_selected -> ActivateTabAt -> observer
        // -> set_active_tab FFI) and that re-entry needs to borrow_mut this
        // same RefCell. Holding the borrow across the callback aborts.
        let (callback, user_data) = {
            let state = self.state.borrow();
            (state.event_callback, state.user_data)
        };
        if let Some(callback) = callback {
            if let Ok(c_str) = std::ffi::CString::new(event_json) {
                callback(user_data, c_str.as_ptr());
            }
        }
    }

    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            state.palette_mode = mode;
            state.palette_input.clear();
        }
        window.focus(&self.focus_handle, cx);
        self.send_event(r#"{"type":"palette_opened"}"#);
        cx.notify();
    }

    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().palette_mode = PaletteMode::Closed;
        self.send_event(r#"{"type":"palette_closed"}"#);
        cx.notify();
    }

    fn submit_palette(&mut self, cx: &mut Context<Self>) {
        let (mode, input) = {
            let state = self.state.borrow();
            (state.palette_mode, state.palette_input.clone())
        };
        if input.is_empty() {
            self.close_palette(cx);
            return;
        }
        let target = match mode {
            PaletteMode::NewTab => "new_tab",
            _ => "active",
        };
        let event = format!(
            r#"{{"type":"navigate","target":"{}","input":"{}"}}"#,
            target,
            json_escape(&input)
        );
        self.send_event(&event);
        self.close_palette(cx);
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow().palette_mode == PaletteMode::Closed {
            return;
        }
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => self.close_palette(cx),
            "enter" => self.submit_palette(cx),
            "backspace" => {
                self.state.borrow_mut().palette_input.pop();
                cx.notify();
            }
            _ => {
                // Ignore chords (cmd-, ctrl-) — those are commands, not text.
                if keystroke.modifiers.platform || keystroke.modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    self.state.borrow_mut().palette_input.push_str(key_char);
                    cx.notify();
                }
            }
        }
    }
}

mod theme {
    use gpui::{Hsla, hsla};

    const FRAME_HUE: f32 = 255.0 / 360.0;

    pub fn frame_bg() -> Hsla {
        hsla(FRAME_HUE, 0.18, 0.14, 1.0)
    }
    pub fn sidebar_bg() -> Hsla {
        frame_bg()
    }
    pub fn top_bar_bg() -> Hsla {
        frame_bg()
    }
    pub fn edge() -> Hsla {
        frame_bg()
    }
    pub fn input_bg() -> Hsla {
        hsla(0.0, 0.0, 1.0, 0.08)
    }
    pub fn surface_hover() -> Hsla {
        hsla(0.0, 0.0, 1.0, 0.06)
    }
    pub fn surface_active() -> Hsla {
        hsla(0.0, 0.0, 1.0, 0.14)
    }
    pub fn text_primary() -> Hsla {
        hsla(0.0, 0.0, 0.95, 1.0)
    }
    pub fn text_secondary() -> Hsla {
        hsla(0.0, 0.0, 0.78, 1.0)
    }
    pub fn text_muted() -> Hsla {
        hsla(0.0, 0.0, 0.55, 1.0)
    }
    pub fn overlay() -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.45)
    }
    pub fn palette_bg() -> Hsla {
        hsla(FRAME_HUE, 0.14, 0.13, 1.0)
    }
    pub fn border() -> Hsla {
        hsla(0.0, 0.0, 1.0, 0.10)
    }
}

impl Render for BrowserFrame {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (active_tab_id, url_text, palette_mode, palette_input, sidebar_width, ghost) = {
            let state = self.state.borrow();
            (
                state.active_tab_id,
                format_url(&state.url_text),
                state.palette_mode,
                state.palette_input.clone(),
                state.sidebar_width,
                state.ghost.clone(),
            )
        };
        let own_state = Rc::as_ptr(&self.state);
        let other_active_tabs: Vec<uuid::Uuid> = WINDOWS.with(|windows| {
            windows
                .borrow()
                .iter()
                .filter(|entry| !std::ptr::eq(Rc::as_ptr(&entry.state), own_state))
                .filter_map(|entry| {
                    entry.state.try_borrow().ok().and_then(|s| s.active_tab_id)
                })
                .collect()
        });
        let (tabs, spaces, active_space_id) = BROWSER.with(|browser| {
            let browser = browser.borrow();
            (
                browser.tabs.clone(),
                browser.spaces.clone(),
                browser.active_space_id,
            )
        });

        let url_bar_height = 28.0_f32;
        let edge_padding = 6.0_f32;

        let mut root = div()
            .id("browser-frame")
            .size_full()
            .font_family(".SystemUIFont")
            .text_xs()
            .text_color(theme::text_primary())
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            // No root background: the content region stays transparent — web
            // content (a native view BEHIND the GPUI layer) shows through it.
            // Sidebar column.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(sidebar_width)
                    .h_full()
                    .bg(theme::sidebar_bg()),
            )
            // Top bar strip over the content area.
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right_0()
                    .h(px(url_bar_height))
                    .bg(theme::top_bar_bg()),
            )
            // URL "bar" (click to open the palette).
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right_0()
                    .h(px(url_bar_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("url-bar")
                            .min_w(px(200.0))
                            .max_w(px(400.0))
                            .h(px(18.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .bg(theme::input_bg())
                            .hover(|s| s.bg(theme::surface_hover()))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.open_palette(PaletteMode::Navigate, window, cx);
                                }),
                            )
                            .child(url_text),
                    ),
            )
            // Sidebar content: new-tab button + global tabs list.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(url_bar_height))
                    .w(sidebar_width)
                    .bottom_0()
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .pt(px(4.0))
                    .gap(px(1.0))
                    .child(self.render_new_tab_button(palette_mode, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .pt(px(8.0))
                            .gap(px(1.0))
                            .overflow_hidden()
                            .children(tabs.iter().map(|tab| {
                                let viewed_elsewhere =
                                    other_active_tabs.contains(&tab.id);
                                self.render_tab(tab, active_tab_id, viewed_elsewhere, cx)
                            })),
                    )
                    .child(self.render_spaces_rail(&spaces, active_space_id, cx)),
            )
            // Right + bottom frame edges.
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top(px(url_bar_height))
                    .w(px(edge_padding))
                    .bottom_0()
                    .bg(theme::edge()),
            )
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .bottom_0()
                    .right_0()
                    .h(px(edge_padding))
                    .bg(theme::edge()),
            )
            // Rounded-corner ring around the content hole: the hole is a
            // rectangle but the web-content layer clips to rounded corners
            // (radius 8), so the four corner notches would otherwise show the
            // desktop wallpaper through the transparent window. A border ring
            // inflated by the radius has its inner edge exactly on the
            // island's rounded outline and paints those notches frame-color.
            .child({
                let radius = 8.0_f32;
                let mut ring = div()
                    .absolute()
                    .left(sidebar_width - px(radius))
                    .top(px(url_bar_height - radius))
                    .right(px(edge_padding - radius))
                    .bottom(px(edge_padding - radius))
                    .rounded(px(radius * 2.0))
                    .border_color(theme::frame_bg());
                let border_width: gpui::AbsoluteLength = px(radius).into();
                let style = ring.style();
                style.border_widths.top = Some(border_width);
                style.border_widths.bottom = Some(border_width);
                style.border_widths.left = Some(border_width);
                style.border_widths.right = Some(border_width);
                ring
            });

        if let Some((ghost_tab_id, ghost_title)) = ghost {
            root = root.child(self.render_ghost(
                ghost_tab_id,
                &ghost_title,
                sidebar_width,
                px(url_bar_height),
                cx,
            ));
        }

        if palette_mode != PaletteMode::Closed {
            root = root.child(self.render_command_palette(palette_mode, &palette_input, cx));
        }

        root
    }
}

impl BrowserFrame {
    fn render_new_tab_button(
        &self,
        palette_mode: PaletteMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = palette_mode == PaletteMode::NewTab;

        let mut button = div()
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
                cx.listener(|this, _, window, cx| {
                    this.open_palette(PaletteMode::NewTab, window, cx);
                }),
            );

        if is_active {
            button = button
                .bg(theme::surface_active())
                .text_color(theme::text_primary());
        } else {
            button = button.hover(|s| s.bg(theme::surface_hover()));
        }

        button.child("+ New Tab")
    }

    fn render_tab(
        &self,
        tab: &crate::state::Tab,
        active_tab_id: Option<uuid::Uuid>,
        viewed_elsewhere: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = Some(tab.id) == active_tab_id;
        let tab_id_string = tab.id.to_string();
        let title = tab.title.clone();

        let mut tab_element = div()
            .id(ElementId::Name(format!("tab-{}", tab.id).into()))
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _cx| {
                    let event =
                        format!(r#"{{"type":"tab_selected","tab_id":"{tab_id_string}"}}"#);
                    this.send_event(&event);
                }),
            );

        if is_active {
            tab_element = tab_element.bg(theme::surface_active());
        } else {
            tab_element = tab_element.hover(|s| s.bg(theme::surface_hover()));
        }
        if viewed_elsewhere && !is_active {
            tab_element = tab_element.text_color(theme::text_muted());
        }

        let close_id = tab.id.to_string();
        tab_element = tab_element.child(
            div()
                .flex_1()
                .overflow_hidden()
                .child(title),
        );
        if viewed_elsewhere && !is_active {
            tab_element = tab_element.child(
                div()
                    .text_color(theme::text_muted())
                    .text_xs()
                    .child("◷ other window"),
            );
        }
        tab_element.child(
            div()
                .id(ElementId::Name(format!("tab-close-{}", tab.id).into()))
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .ml(px(4.0))
                .rounded(px(4.0))
                .text_color(theme::text_muted())
                .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text_primary()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let event =
                            format!(r#"{{"type":"tab_closed","tab_id":"{close_id}"}}"#);
                        this.send_event(&event);
                    }),
                )
                .child("✕"),
        )
    }

    fn render_spaces_rail(
        &self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .h(px(36.0))
            .gap(px(4.0))
            .py(px(4.0))
            .children(spaces.iter().map(|space| {
                let is_active = Some(space.id) == active_space_id;
                let space_id_string = space.id.to_string();
                let space_id_for_menu = space_id_string.clone();

                let mut space_element = div()
                    .id(ElementId::Name(format!("space-{}", space.id).into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _cx| {
                            let event = format!(
                                r#"{{"type":"space_selected","space_id":"{space_id_string}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    // Right-click: host shows the space menu (rename, icon,
                    // switch profile).
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, _cx| {
                            let event = format!(
                                r#"{{"type":"space_menu_requested","space_id":"{space_id_for_menu}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    .child(space.icon.clone());

                if is_active {
                    space_element = space_element.bg(theme::surface_active());
                } else {
                    space_element = space_element.hover(|s| s.bg(theme::surface_hover()));
                }
                space_element
            }))
            .child(
                div()
                    .id("new-space")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::surface_hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _cx| {
                            this.send_event(r#"{"type":"space_create_requested"}"#);
                        }),
                    )
                    .child("+"),
            )
    }

    fn render_ghost(
        &self,
        tab_id: uuid::Uuid,
        title: &str,
        sidebar_width: gpui::Pixels,
        url_bar_height: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab_id_string = tab_id.to_string();
        let display_title = if title.is_empty() {
            "This tab".to_string()
        } else {
            title.to_string()
        };
        // Covers the (empty) content region. TODO(tangent): render the tab's
        // last snapshot blurred behind this once snapshot capture lands; a
        // solid frame tone stands in until then.
        div()
            .id("ghost-viewport")
            .absolute()
            .left(sidebar_width)
            .top(url_bar_height)
            .right_0()
            .bottom_0()
            .bg(theme::palette_bg())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_primary())
                    .child(display_title),
            )
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child("Open in another window"),
            )
            .child(
                div()
                    .id("ghost-bring-back")
                    .mt(px(6.0))
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(theme::surface_active())
                    .hover(|s| s.bg(theme::input_bg()))
                    .cursor_pointer()
                    .text_color(theme::text_primary())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _cx| {
                            let event = format!(
                                r#"{{"type":"tab_bring_back","tab_id":"{tab_id_string}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    .child("Bring it back"),
            )
    }

    fn render_command_palette(
        &self,
        mode: PaletteMode,
        input: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("palette-overlay")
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
                    this.close_palette(cx);
                }),
            )
            .child(
                div()
                    .id("palette")
                    .w(px(480.0))
                    .bg(theme::palette_bg())
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::border())
                    .overflow_hidden()
                    // Clicks inside the palette must not reach the overlay's
                    // close-on-click handler.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(44.0))
                            .px(px(14.0))
                            .text_sm()
                            .text_color(if input.is_empty() {
                                theme::text_muted()
                            } else {
                                theme::text_primary()
                            })
                            .child(if input.is_empty() {
                                match mode {
                                    PaletteMode::Navigate => "Enter URL or search...".to_string(),
                                    PaletteMode::NewTab => "New tab URL...".to_string(),
                                    PaletteMode::Closed => String::new(),
                                }
                            } else {
                                input.to_string()
                            })
                            // Text caret.
                            .child(
                                div()
                                    .w(px(2.0))
                                    .h(px(16.0))
                                    .ml(px(1.0))
                                    .rounded(px(1.0))
                                    .bg(theme::text_primary()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(14.0))
                            .border_t_1()
                            .border_color(theme::border())
                            .text_color(theme::text_muted())
                            .child(match mode {
                                PaletteMode::Navigate => "Navigate",
                                PaletteMode::NewTab => "New Tab",
                                PaletteMode::Closed => "",
                            })
                            .child("↵ Go  ⎋ Close"),
                    ),
            )
    }
}

fn format_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    url::Url::parse(url)
        .ok()
        .map(|parsed| {
            let host = parsed.host_str().unwrap_or("");
            host.strip_prefix("www.").unwrap_or(host).to_string()
        })
        .unwrap_or_else(|| url.to_string())
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped
}
