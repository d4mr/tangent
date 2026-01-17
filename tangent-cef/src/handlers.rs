//! CEF handler implementations.
//!
//! This module contains the Rust implementations of CEF callback handlers.
//! These handlers are wrapped in C-compatible structs to be called by CEF.

use std::os::raw::{c_int, c_void};
use std::sync::{Arc, Mutex};

use crate::ffi::{
    self, cef_base_ref_counted_t, cef_browser_t, cef_client_t, cef_paint_element_type_t,
    cef_rect_t, cef_render_handler_t, cef_screen_info_t, cef_size_t,
    cef_horizontal_alignment_t, cef_touch_handle_state_t, cef_drag_data_t,
    cef_drag_operations_mask_t, cef_range_t, cef_string_t, cef_text_input_mode_t,
    cef_accessibility_handler_t,
};
use crate::types::FrameBuffer;

// ============================================================================
// Reference Counting Helpers
// ============================================================================

/// Helper to implement reference counting for handler structs
#[repr(C)]
pub struct RefCounted<T> {
    pub base: cef_base_ref_counted_t,
    pub ref_count: std::sync::atomic::AtomicI32,
    pub data: T,
}

impl<T> RefCounted<T> {
    pub fn new(data: T) -> Box<Self> {
        Box::new(Self {
            base: cef_base_ref_counted_t {
                size: std::mem::size_of::<Self>(),
                add_ref: Some(add_ref::<T>),
                release: Some(release::<T>),
                has_one_ref: Some(has_one_ref::<T>),
                has_at_least_one_ref: Some(has_at_least_one_ref::<T>),
            },
            ref_count: std::sync::atomic::AtomicI32::new(1),
            data,
        })
    }
}

unsafe extern "C" fn add_ref<T>(base: *mut cef_base_ref_counted_t) {
    let ptr = base as *mut RefCounted<T>;
    (*ptr).ref_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

unsafe extern "C" fn release<T>(base: *mut cef_base_ref_counted_t) -> c_int {
    let ptr = base as *mut RefCounted<T>;
    let old_count = (*ptr).ref_count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    if old_count == 1 {
        // Drop the box
        let _ = Box::from_raw(ptr);
        1
    } else {
        0
    }
}

unsafe extern "C" fn has_one_ref<T>(base: *mut cef_base_ref_counted_t) -> c_int {
    let ptr = base as *mut RefCounted<T>;
    if (*ptr).ref_count.load(std::sync::atomic::Ordering::SeqCst) == 1 {
        1
    } else {
        0
    }
}

unsafe extern "C" fn has_at_least_one_ref<T>(base: *mut cef_base_ref_counted_t) -> c_int {
    let ptr = base as *mut RefCounted<T>;
    if (*ptr).ref_count.load(std::sync::atomic::Ordering::SeqCst) >= 1 {
        1
    } else {
        0
    }
}

// ============================================================================
// Render Handler
// ============================================================================

/// Paint callback type
pub type PaintCallback = Box<dyn Fn(i32, PaintInfo) + Send + Sync>;

/// Information passed to paint callback
#[derive(Debug)]
pub struct PaintInfo {
    pub element_type: PaintElementType,
    pub dirty_rects: Vec<crate::Rect>,
    pub buffer: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Paint element type (view or popup)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintElementType {
    View,
    Popup,
}

impl From<cef_paint_element_type_t> for PaintElementType {
    fn from(t: cef_paint_element_type_t) -> Self {
        match t {
            cef_paint_element_type_t::PET_VIEW => PaintElementType::View,
            cef_paint_element_type_t::PET_POPUP => PaintElementType::Popup,
        }
    }
}

/// Data stored in render handler
pub struct RenderHandlerData {
    pub width: u32,
    pub height: u32,
    pub frame_buffer: Arc<Mutex<FrameBuffer>>,
    pub on_paint: Option<PaintCallback>,
}

/// Render handler wrapper
#[repr(C)]
pub struct RenderHandler {
    pub handler: cef_render_handler_t,
    pub ref_count: std::sync::atomic::AtomicI32,
    pub data: RenderHandlerData,
}

impl RenderHandler {
    /// Create a new render handler
    pub fn new(width: u32, height: u32) -> Box<Self> {
        let frame_buffer = Arc::new(Mutex::new(FrameBuffer::new(width, height)));

        Box::new(Self {
            handler: cef_render_handler_t {
                base: cef_base_ref_counted_t {
                    size: std::mem::size_of::<Self>(),
                    add_ref: Some(render_handler_add_ref),
                    release: Some(render_handler_release),
                    has_one_ref: Some(render_handler_has_one_ref),
                    has_at_least_one_ref: Some(render_handler_has_at_least_one_ref),
                },
                get_accessibility_handler: Some(render_handler_get_accessibility_handler),
                get_root_screen_rect: Some(render_handler_get_root_screen_rect),
                get_view_rect: Some(render_handler_get_view_rect),
                get_screen_point: Some(render_handler_get_screen_point),
                get_screen_info: Some(render_handler_get_screen_info),
                on_popup_show: Some(render_handler_on_popup_show),
                on_popup_size: Some(render_handler_on_popup_size),
                on_paint: Some(render_handler_on_paint),
                on_accelerated_paint: None, // We use software rendering for simplicity
                get_touch_handle_size: Some(render_handler_get_touch_handle_size),
                on_touch_handle_state_changed: Some(render_handler_on_touch_handle_state_changed),
                start_dragging: Some(render_handler_start_dragging),
                update_drag_cursor: Some(render_handler_update_drag_cursor),
                on_scroll_offset_changed: Some(render_handler_on_scroll_offset_changed),
                on_ime_composition_range_changed: Some(render_handler_on_ime_composition_range_changed),
                on_text_selection_changed: Some(render_handler_on_text_selection_changed),
                on_virtual_keyboard_requested: Some(render_handler_on_virtual_keyboard_requested),
            },
            ref_count: std::sync::atomic::AtomicI32::new(1),
            data: RenderHandlerData {
                width,
                height,
                frame_buffer,
                on_paint: None,
            },
        })
    }

    /// Get the frame buffer
    pub fn frame_buffer(&self) -> Arc<Mutex<FrameBuffer>> {
        self.data.frame_buffer.clone()
    }

    /// Set the paint callback
    pub fn set_paint_callback(&mut self, callback: PaintCallback) {
        self.data.on_paint = Some(callback);
    }

    /// Resize the render handler
    pub fn resize(&mut self, width: u32, height: u32) {
        self.data.width = width;
        self.data.height = height;
        if let Ok(mut fb) = self.data.frame_buffer.lock() {
            *fb = FrameBuffer::new(width, height);
        }
    }
}

// Render handler C callbacks

unsafe extern "C" fn render_handler_add_ref(base: *mut cef_base_ref_counted_t) {
    let handler = base as *mut RenderHandler;
    (*handler).ref_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

unsafe extern "C" fn render_handler_release(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut RenderHandler;
    let old_count = (*handler).ref_count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    if old_count == 1 {
        let _ = Box::from_raw(handler);
        1
    } else {
        0
    }
}

unsafe extern "C" fn render_handler_has_one_ref(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut RenderHandler;
    if (*handler).ref_count.load(std::sync::atomic::Ordering::SeqCst) == 1 { 1 } else { 0 }
}

unsafe extern "C" fn render_handler_has_at_least_one_ref(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut RenderHandler;
    if (*handler).ref_count.load(std::sync::atomic::Ordering::SeqCst) >= 1 { 1 } else { 0 }
}

unsafe extern "C" fn render_handler_get_accessibility_handler(
    _handler: *mut cef_render_handler_t,
) -> *mut cef_accessibility_handler_t {
    std::ptr::null_mut()
}

unsafe extern "C" fn render_handler_get_root_screen_rect(
    handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    rect: *mut cef_rect_t,
) -> c_int {
    let handler = handler as *mut RenderHandler;
    if !rect.is_null() {
        (*rect).x = 0;
        (*rect).y = 0;
        (*rect).width = (*handler).data.width as c_int;
        (*rect).height = (*handler).data.height as c_int;
        1
    } else {
        0
    }
}

unsafe extern "C" fn render_handler_get_view_rect(
    handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    rect: *mut cef_rect_t,
) {
    let handler = handler as *mut RenderHandler;
    if !rect.is_null() {
        (*rect).x = 0;
        (*rect).y = 0;
        (*rect).width = (*handler).data.width as c_int;
        (*rect).height = (*handler).data.height as c_int;
    }
}

unsafe extern "C" fn render_handler_get_screen_point(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    view_x: c_int,
    view_y: c_int,
    screen_x: *mut c_int,
    screen_y: *mut c_int,
) -> c_int {
    // For off-screen rendering, view coordinates are screen coordinates
    if !screen_x.is_null() {
        *screen_x = view_x;
    }
    if !screen_y.is_null() {
        *screen_y = view_y;
    }
    1
}

unsafe extern "C" fn render_handler_get_screen_info(
    handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    screen_info: *mut cef_screen_info_t,
) -> c_int {
    let handler = handler as *mut RenderHandler;
    if !screen_info.is_null() {
        (*screen_info).device_scale_factor = 2.0; // Retina display
        (*screen_info).depth = 32;
        (*screen_info).depth_per_component = 8;
        (*screen_info).is_monochrome = 0;
        (*screen_info).rect.x = 0;
        (*screen_info).rect.y = 0;
        (*screen_info).rect.width = (*handler).data.width as c_int;
        (*screen_info).rect.height = (*handler).data.height as c_int;
        (*screen_info).available_rect = (*screen_info).rect;
        1
    } else {
        0
    }
}

unsafe extern "C" fn render_handler_on_popup_show(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _show: c_int,
) {
    // Handle popup show/hide
}

unsafe extern "C" fn render_handler_on_popup_size(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _rect: *const cef_rect_t,
) {
    // Handle popup size change
}

unsafe extern "C" fn render_handler_on_paint(
    handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    element_type: cef_paint_element_type_t,
    dirty_rects_count: ffi::size_t,
    dirty_rects: *const cef_rect_t,
    buffer: *const c_void,
    width: c_int,
    height: c_int,
) {
    let handler = handler as *mut RenderHandler;

    // Copy dirty rects
    let dirty_rects_slice = if dirty_rects_count > 0 && !dirty_rects.is_null() {
        std::slice::from_raw_parts(dirty_rects, dirty_rects_count)
    } else {
        &[]
    };

    let rects: Vec<crate::Rect> = dirty_rects_slice
        .iter()
        .map(|r| crate::Rect {
            x: r.x,
            y: r.y,
            width: r.width as u32,
            height: r.height as u32,
        })
        .collect();

    // Copy buffer data
    let buffer_size = (width * height * 4) as usize; // BGRA = 4 bytes per pixel
    let buffer_slice = std::slice::from_raw_parts(buffer as *const u8, buffer_size);

    // Update frame buffer
    if let Ok(mut fb) = (*handler).data.frame_buffer.lock() {
        if fb.width == width as u32 && fb.height == height as u32 {
            fb.data.copy_from_slice(buffer_slice);
            fb.dirty_rects = rects.clone();
        }
    }

    // Call user callback
    if let Some(ref callback) = (*handler).data.on_paint {
        let info = PaintInfo {
            element_type: element_type.into(),
            dirty_rects: rects,
            buffer: buffer_slice.to_vec(),
            width: width as u32,
            height: height as u32,
        };
        callback(0, info); // browser_id placeholder
    }
}

unsafe extern "C" fn render_handler_get_touch_handle_size(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _orientation: cef_horizontal_alignment_t,
    size: *mut cef_size_t,
) {
    if !size.is_null() {
        (*size).width = 24;
        (*size).height = 24;
    }
}

unsafe extern "C" fn render_handler_on_touch_handle_state_changed(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _state: *const cef_touch_handle_state_t,
) {
    // Handle touch handle state change
}

unsafe extern "C" fn render_handler_start_dragging(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _drag_data: *mut cef_drag_data_t,
    _allowed_ops: cef_drag_operations_mask_t,
    _x: c_int,
    _y: c_int,
) -> c_int {
    0 // Return 0 to abort drag (we don't support drag yet)
}

unsafe extern "C" fn render_handler_update_drag_cursor(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _operation: cef_drag_operations_mask_t,
) {
    // Handle drag cursor update
}

unsafe extern "C" fn render_handler_on_scroll_offset_changed(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _x: f64,
    _y: f64,
) {
    // Handle scroll offset change
}

unsafe extern "C" fn render_handler_on_ime_composition_range_changed(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _selected_range: *const cef_range_t,
    _character_bounds_count: ffi::size_t,
    _character_bounds: *const cef_rect_t,
) {
    // Handle IME composition range change
}

unsafe extern "C" fn render_handler_on_text_selection_changed(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _selected_text: *const cef_string_t,
    _selected_range: *const cef_range_t,
) {
    // Handle text selection change
}

unsafe extern "C" fn render_handler_on_virtual_keyboard_requested(
    _handler: *mut cef_render_handler_t,
    _browser: *mut cef_browser_t,
    _input_mode: cef_text_input_mode_t,
) {
    // Handle virtual keyboard request
}

// ============================================================================
// Client Handler
// ============================================================================

/// Data stored in client handler
pub struct ClientHandlerData {
    pub render_handler: *mut RenderHandler,
}

/// Client handler wrapper
#[repr(C)]
pub struct ClientHandler {
    pub client: cef_client_t,
    pub ref_count: std::sync::atomic::AtomicI32,
    pub data: ClientHandlerData,
}

impl ClientHandler {
    /// Create a new client handler with a render handler
    pub fn new(render_handler: Box<RenderHandler>) -> Box<Self> {
        let render_handler_ptr = Box::into_raw(render_handler);

        Box::new(Self {
            client: cef_client_t {
                base: cef_base_ref_counted_t {
                    size: std::mem::size_of::<Self>(),
                    add_ref: Some(client_handler_add_ref),
                    release: Some(client_handler_release),
                    has_one_ref: Some(client_handler_has_one_ref),
                    has_at_least_one_ref: Some(client_handler_has_at_least_one_ref),
                },
                get_audio_handler: None,
                get_command_handler: None,
                get_context_menu_handler: None,
                get_dialog_handler: None,
                get_display_handler: None,
                get_download_handler: None,
                get_drag_handler: None,
                get_find_handler: None,
                get_focus_handler: None,
                get_frame_handler: None,
                get_permission_handler: None,
                get_jsdialog_handler: None,
                get_keyboard_handler: None,
                get_life_span_handler: None,
                get_load_handler: None,
                get_print_handler: None,
                get_render_handler: Some(client_handler_get_render_handler),
                get_request_handler: None,
                on_process_message_received: None,
            },
            ref_count: std::sync::atomic::AtomicI32::new(1),
            data: ClientHandlerData {
                render_handler: render_handler_ptr,
            },
        })
    }

    /// Get the render handler
    pub fn render_handler(&self) -> &RenderHandler {
        unsafe { &*self.data.render_handler }
    }

    /// Get the render handler mutably
    pub fn render_handler_mut(&mut self) -> &mut RenderHandler {
        unsafe { &mut *self.data.render_handler }
    }
}

impl Drop for ClientHandler {
    fn drop(&mut self) {
        // Release the render handler
        unsafe {
            if !self.data.render_handler.is_null() {
                let _ = Box::from_raw(self.data.render_handler);
            }
        }
    }
}

// Client handler C callbacks

unsafe extern "C" fn client_handler_add_ref(base: *mut cef_base_ref_counted_t) {
    let handler = base as *mut ClientHandler;
    (*handler).ref_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

unsafe extern "C" fn client_handler_release(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut ClientHandler;
    let old_count = (*handler).ref_count.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    if old_count == 1 {
        let _ = Box::from_raw(handler);
        1
    } else {
        0
    }
}

unsafe extern "C" fn client_handler_has_one_ref(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut ClientHandler;
    if (*handler).ref_count.load(std::sync::atomic::Ordering::SeqCst) == 1 { 1 } else { 0 }
}

unsafe extern "C" fn client_handler_has_at_least_one_ref(base: *mut cef_base_ref_counted_t) -> c_int {
    let handler = base as *mut ClientHandler;
    if (*handler).ref_count.load(std::sync::atomic::Ordering::SeqCst) >= 1 { 1 } else { 0 }
}

unsafe extern "C" fn client_handler_get_render_handler(
    client: *mut cef_client_t,
) -> *mut cef_render_handler_t {
    let handler = client as *mut ClientHandler;

    // Add a reference to the render handler
    if !(*handler).data.render_handler.is_null() {
        (*(*handler).data.render_handler).ref_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (*handler).data.render_handler as *mut cef_render_handler_t
    } else {
        std::ptr::null_mut()
    }
}
