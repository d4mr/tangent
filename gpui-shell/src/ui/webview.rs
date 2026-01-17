//! WebView component for rendering web content in GPUI.
//!
//! This component displays web content rendered by the browser engine.
//! Currently shows a placeholder until Chromium integration is complete.

use gpui::{
    canvas, div, prelude::*, App, Context, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, ScrollWheelEvent, Window,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use std::sync::{Arc, Mutex};

/// A WebView component that displays web content.
pub struct WebView {
    /// The URL being displayed
    url: String,
    /// Width in pixels
    width: u32,
    /// Height in pixels
    height: u32,
    /// The frame buffer containing the rendered content (BGRA format)
    frame_buffer: Arc<Mutex<FrameBuffer>>,
    /// Focus handle for keyboard input
    focus_handle: FocusHandle,
    /// Whether the mouse is currently over this view
    hovered: bool,
}

/// Frame buffer containing rendered web content.
#[derive(Debug)]
pub struct FrameBuffer {
    /// Raw BGRA pixel data
    pub data: Vec<u8>,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Whether the buffer has been updated since last render
    pub dirty: bool,
}

impl FrameBuffer {
    /// Create a new frame buffer with the given dimensions.
    pub fn new(width: u32, height: u32) -> Self {
        let size = (width * height * 4) as usize; // BGRA = 4 bytes per pixel
        Self {
            data: vec![128; size], // Gray background initially
            width,
            height,
            dirty: true,
        }
    }

    /// Create a RenderImage from the frame buffer for GPUI rendering.
    pub fn to_render_image(&self) -> Option<Arc<gpui::RenderImage>> {
        if self.data.is_empty() || self.width == 0 || self.height == 0 {
            return None;
        }

        // GPUI expects BGRA data
        let image_buffer = RgbaImage::from_raw(self.width, self.height, self.data.clone())?;

        // Wrap in a Frame and then RenderImage
        let frame = Frame::new(image_buffer);
        Some(Arc::new(gpui::RenderImage::new(SmallVec::from_elem(frame, 1))))
    }
}

impl WebView {
    /// Create a new WebView with the given URL and dimensions.
    pub fn new(url: String, width: u32, height: u32, cx: &mut Context<Self>) -> Self {
        let frame_buffer = Arc::new(Mutex::new(FrameBuffer::new(width, height)));

        // Create a placeholder pattern to verify the rendering pipeline
        Self::create_placeholder_pattern(&frame_buffer, width, height);

        Self {
            url,
            width,
            height,
            frame_buffer,
            focus_handle: cx.focus_handle(),
            hovered: false,
        }
    }

    /// Create a placeholder pattern showing "Chromium integration pending"
    fn create_placeholder_pattern(frame_buffer: &Arc<Mutex<FrameBuffer>>, width: u32, height: u32) {
        if let Ok(mut fb) = frame_buffer.lock() {
            for y in 0..height {
                for x in 0..width {
                    let idx = ((y * width + x) * 4) as usize;
                    if idx + 3 < fb.data.len() {
                        // Create a subtle gradient pattern
                        let base = 40u8; // Dark background
                        let gradient_x = ((x as f32 / width as f32) * 15.0) as u8;
                        let gradient_y = ((y as f32 / height as f32) * 15.0) as u8;
                        
                        fb.data[idx] = base + gradient_x;     // B
                        fb.data[idx + 1] = base + gradient_y; // G
                        fb.data[idx + 2] = base;              // R
                        fb.data[idx + 3] = 255;               // A
                    }
                }
            }
            fb.dirty = true;
        }
    }

    /// Get the frame buffer for updating.
    pub fn frame_buffer(&self) -> Arc<Mutex<FrameBuffer>> {
        self.frame_buffer.clone()
    }

    /// Update the frame buffer with new content.
    pub fn update_frame(&mut self, data: &[u8], width: u32, height: u32) {
        if let Ok(mut fb) = self.frame_buffer.lock() {
            if fb.width == width && fb.height == height && data.len() == fb.data.len() {
                fb.data.copy_from_slice(data);
                fb.dirty = true;
            }
        }
    }

    /// Resize the webview.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        if let Ok(mut fb) = self.frame_buffer.lock() {
            *fb = FrameBuffer::new(width, height);
        }
        Self::create_placeholder_pattern(&self.frame_buffer, width, height);
    }

    /// Convert Pixels to f32 for logging.
    fn pixels_to_f32(p: Pixels) -> f32 {
        p.into()
    }

    /// Handle mouse down event.
    fn handle_mouse_down(&mut self, event: &MouseDownEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        log::debug!(
            "WebView mouse down at ({}, {}), button: {:?}",
            Self::pixels_to_f32(local_x),
            Self::pixels_to_f32(local_y),
            event.button
        );
        // TODO: Forward to Chromium when integrated
    }

    /// Handle mouse up event.
    fn handle_mouse_up(&mut self, event: &MouseUpEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        log::debug!(
            "WebView mouse up at ({}, {}), button: {:?}",
            Self::pixels_to_f32(local_x),
            Self::pixels_to_f32(local_y),
            event.button
        );
        // TODO: Forward to Chromium when integrated
    }

    /// Handle mouse move event.
    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        log::trace!(
            "WebView mouse move at ({}, {})",
            Self::pixels_to_f32(local_x),
            Self::pixels_to_f32(local_y)
        );
        // TODO: Forward to Chromium when integrated
    }

    /// Handle scroll wheel event.
    fn handle_scroll(&mut self, event: &ScrollWheelEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        log::debug!(
            "WebView scroll at ({}, {}), delta: {:?}",
            Self::pixels_to_f32(local_x),
            Self::pixels_to_f32(local_y),
            event.delta
        );
        // TODO: Forward to Chromium when integrated
    }

    /// Handle key down event.
    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        log::debug!(
            "WebView key down: {:?}, held: {}",
            event.keystroke,
            event.is_held
        );
        // TODO: Forward to Chromium when integrated
    }
}

impl Focusable for WebView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WebView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame_buffer = self.frame_buffer.clone();

        // Create the canvas element that will render the frame buffer
        let content = canvas(
            // prepaint: calculate size and create hitbox
            move |bounds, _window, _cx| {
                bounds
            },
            // paint: render the frame buffer
            {
                let frame_buffer = frame_buffer.clone();
                move |bounds, _state, window, _cx| {
                    if let Ok(fb) = frame_buffer.lock() {
                        if let Some(render_image) = fb.to_render_image() {
                            window
                                .paint_image(
                                    bounds,
                                    gpui::Corners::default(),
                                    render_image,
                                    0,
                                    false,
                                )
                                .ok();
                        }
                    }
                }
            },
        )
        .size_full();

        div()
            .id("webview")
            .size_full()
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event, _window, cx| {
                this.handle_mouse_down(event, Point::default());
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event, _window, cx| {
                this.handle_mouse_up(event, Point::default());
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, event, _window, _cx| {
                this.handle_mouse_move(event, Point::default());
            }))
            .on_scroll_wheel(cx.listener(|this, event, _window, _cx| {
                this.handle_scroll(event, Point::default());
            }))
            .on_key_down(cx.listener(|this, event, window, cx| {
                this.handle_key_down(event, window, cx);
            }))
            .child(content)
    }
}
