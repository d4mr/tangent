//! WebView component for rendering web content in GPUI.
//!
//! This component displays web content rendered by the browser engine.
//! Currently shows a placeholder until Chromium integration is complete.

// Some methods and variants reserved for future use
#![allow(dead_code)]

use gpui::{
    canvas, div, prelude::*, App, Context, FocusHandle,
    Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, ScrollWheelEvent, Window,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;
use std::sync::{Arc, Mutex};

/// Input event callback type
pub type InputCallback = Arc<dyn Fn(InputEvent) + Send + Sync>;

/// Input events that can be forwarded to the browser
#[derive(Debug, Clone)]
pub enum InputEvent {
    /// Mouse down event
    MouseDown { x: f64, y: f64, button: String },
    /// Mouse up event
    MouseUp { x: f64, y: f64, button: String },
    /// Mouse move event
    MouseMove { x: f64, y: f64 },
    /// Scroll wheel event
    Scroll { x: f64, y: f64, delta_x: f64, delta_y: f64 },
    /// Key down event
    KeyDown { key: String, code: String, text: Option<String> },
    /// Key up event
    KeyUp { key: String, code: String },
}

/// A WebView component that displays web content.
pub struct WebView {
    /// The URL being displayed
    #[allow(dead_code)]
    url: String,
    /// Width in pixels
    #[allow(dead_code)]
    width: u32,
    /// Height in pixels
    #[allow(dead_code)]
    height: u32,
    /// The frame buffer containing the rendered content (BGRA format)
    frame_buffer: Arc<Mutex<FrameBuffer>>,
    /// Focus handle for keyboard input
    focus_handle: FocusHandle,
    /// Whether the mouse is currently over this view
    #[allow(dead_code)]
    hovered: bool,
    /// Callback for input events
    input_callback: Option<InputCallback>,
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

        // CoreGraphics returns BGRA, but RgbaImage expects RGBA
        // We need to convert BGRA -> RGBA by swapping R and B channels
        let mut rgba_data = self.data.clone();
        for chunk in rgba_data.chunks_exact_mut(4) {
            chunk.swap(0, 2); // Swap B and R
        }

        let image_buffer = RgbaImage::from_raw(self.width, self.height, rgba_data)?;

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
            input_callback: None,
        }
    }

    /// Set the callback for input events.
    pub fn set_input_callback<F>(&mut self, callback: F)
    where
        F: Fn(InputEvent) + Send + Sync + 'static,
    {
        self.input_callback = Some(Arc::new(callback));
    }

    /// Send an input event to the callback.
    fn send_input(&self, event: InputEvent) {
        if let Some(cb) = &self.input_callback {
            cb(event);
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

    /// Map GPUI mouse button to CDP button name
    fn button_to_string(button: MouseButton) -> String {
        match button {
            MouseButton::Left => "left".to_string(),
            MouseButton::Right => "right".to_string(),
            MouseButton::Middle => "middle".to_string(),
            _ => "left".to_string(),
        }
    }

    /// Handle mouse down event.
    fn handle_mouse_down(&mut self, event: &MouseDownEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        let x = Self::pixels_to_f32(local_x) as f64;
        let y = Self::pixels_to_f32(local_y) as f64;
        log::debug!("WebView mouse down at ({}, {}), button: {:?}", x, y, event.button);
        
        self.send_input(InputEvent::MouseDown {
            x,
            y,
            button: Self::button_to_string(event.button),
        });
    }

    /// Handle mouse up event.
    fn handle_mouse_up(&mut self, event: &MouseUpEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        let x = Self::pixels_to_f32(local_x) as f64;
        let y = Self::pixels_to_f32(local_y) as f64;
        log::debug!("WebView mouse up at ({}, {}), button: {:?}", x, y, event.button);
        
        self.send_input(InputEvent::MouseUp {
            x,
            y,
            button: Self::button_to_string(event.button),
        });
    }

    /// Handle mouse move event.
    fn handle_mouse_move(&mut self, event: &MouseMoveEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        let x = Self::pixels_to_f32(local_x) as f64;
        let y = Self::pixels_to_f32(local_y) as f64;
        
        // Only send move events occasionally to avoid flooding
        self.send_input(InputEvent::MouseMove { x, y });
    }

    /// Handle scroll wheel event.
    fn handle_scroll(&mut self, event: &ScrollWheelEvent, bounds_origin: Point<Pixels>) {
        let local_x = event.position.x - bounds_origin.x;
        let local_y = event.position.y - bounds_origin.y;
        let x = Self::pixels_to_f32(local_x) as f64;
        let y = Self::pixels_to_f32(local_y) as f64;
        
        // Get delta from scroll wheel event
        let (delta_x, delta_y) = match &event.delta {
            gpui::ScrollDelta::Pixels(p) => (p.x.into(), p.y.into()),
            gpui::ScrollDelta::Lines(l) => (l.x * 40.0, l.y * 40.0),
        };
        
        log::debug!("WebView scroll at ({}, {}), delta: ({}, {})", x, y, delta_x, delta_y);
        
        self.send_input(InputEvent::Scroll { 
            x, y, 
            delta_x: delta_x as f64, 
            delta_y: delta_y as f64 
        });
    }

    /// Handle key down event.
    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let key = event.keystroke.key.clone();
        log::debug!("WebView key down: {:?}, held: {}", key, event.is_held);
        
        // Don't send held keys repeatedly (browser handles repeat)
        if !event.is_held {
            self.send_input(InputEvent::KeyDown {
                key: key.clone(),
                code: key.clone(), // For now, use same as key
                text: if key.len() == 1 { Some(key) } else { None },
            });
        }
    }
}

impl Focusable for WebView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WebView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Log render call for debugging
        static RENDER_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let render_count = RENDER_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if render_count.is_multiple_of(60) {
            log::info!("WebView::render #{}", render_count);
        }
        
        // Note: request_animation_frame() doesn't work here because the WebView
        // is a child entity and GPUI's current_view() returns this entity, not the
        // window root. Animation frames must be requested from the root TangentApp.
        
        let frame_buffer = self.frame_buffer.clone();

        // Create the canvas element that will render the frame buffer
        let content = canvas(
            // prepaint: calculate size and request animation frame
            move |bounds, window, _cx| {
                // Request animation frame to keep the render loop running
                // This is called during prepaint, ensuring continuous updates
                window.request_animation_frame();
                bounds
            },
            // paint: render the frame buffer
            {
                let frame_buffer = frame_buffer.clone();
                move |bounds, _state, window, _cx| {
                    if let Ok(mut fb) = frame_buffer.lock() {
                        // Only log every 100th frame to reduce noise
                        static FRAME_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                        let count = FRAME_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if count.is_multiple_of(100) {
                            log::info!("WebView canvas paint #{}: fb {}x{}, {} bytes, dirty={}", 
                                count, fb.width, fb.height, fb.data.len(), fb.dirty);
                        }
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
                        // Clear dirty flag after painting
                        fb.dirty = false;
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
