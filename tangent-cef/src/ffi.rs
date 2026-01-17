//! Raw FFI bindings to CEF C API.
//!
//! These are manually written bindings for the core CEF functions we need.
//! CEF uses a C API with structs containing function pointers for callbacks.

#![allow(non_camel_case_types)]
#![allow(non_snake_case)]
#![allow(dead_code)]

use std::os::raw::{c_char, c_int, c_void};

// ============================================================================
// Basic Types
// ============================================================================

pub type size_t = usize;

/// CEF string type (UTF-16)
#[repr(C)]
#[derive(Debug, Clone)]
pub struct cef_string_t {
    pub str_: *mut u16,
    pub length: size_t,
    pub dtor: Option<unsafe extern "C" fn(*mut u16)>,
}

impl Default for cef_string_t {
    fn default() -> Self {
        Self {
            str_: std::ptr::null_mut(),
            length: 0,
            dtor: None,
        }
    }
}

/// CEF string type (UTF-8) - used for some APIs
#[repr(C)]
pub struct cef_string_utf8_t {
    pub str_: *mut c_char,
    pub length: size_t,
    pub dtor: Option<unsafe extern "C" fn(*mut c_char)>,
}

/// CEF rectangle
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct cef_rect_t {
    pub x: c_int,
    pub y: c_int,
    pub width: c_int,
    pub height: c_int,
}

/// CEF size
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct cef_size_t {
    pub width: c_int,
    pub height: c_int,
}

/// CEF point
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct cef_point_t {
    pub x: c_int,
    pub y: c_int,
}

/// CEF range
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct cef_range_t {
    pub from: u32,
    pub to: u32,
}

// ============================================================================
// Enums
// ============================================================================

/// Log severity
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_log_severity_t {
    LOGSEVERITY_DEFAULT = 0,
    LOGSEVERITY_VERBOSE = 1,
    LOGSEVERITY_INFO = 2,
    LOGSEVERITY_WARNING = 3,
    LOGSEVERITY_ERROR = 4,
    LOGSEVERITY_FATAL = 5,
    LOGSEVERITY_DISABLE = 99,
}

/// Paint element type
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_paint_element_type_t {
    PET_VIEW = 0,
    PET_POPUP = 1,
}

/// Mouse button type
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_mouse_button_type_t {
    MBT_LEFT = 0,
    MBT_MIDDLE = 1,
    MBT_RIGHT = 2,
}

/// Key event type
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_key_event_type_t {
    KEYEVENT_RAWKEYDOWN = 0,
    KEYEVENT_KEYDOWN = 1,
    KEYEVENT_KEYUP = 2,
    KEYEVENT_CHAR = 3,
}

/// State setting
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_state_t {
    STATE_DEFAULT = 0,
    STATE_ENABLED = 1,
    STATE_DISABLED = 2,
}

/// Runtime style
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_runtime_style_t {
    CEF_RUNTIME_STYLE_DEFAULT = 0,
    CEF_RUNTIME_STYLE_CHROME = 1,
    CEF_RUNTIME_STYLE_ALLOY = 2,
}

/// Text input mode
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_text_input_mode_t {
    CEF_TEXT_INPUT_MODE_DEFAULT = 0,
    CEF_TEXT_INPUT_MODE_NONE = 1,
    CEF_TEXT_INPUT_MODE_TEXT = 2,
    CEF_TEXT_INPUT_MODE_TEL = 3,
    CEF_TEXT_INPUT_MODE_URL = 4,
    CEF_TEXT_INPUT_MODE_EMAIL = 5,
    CEF_TEXT_INPUT_MODE_NUMERIC = 6,
    CEF_TEXT_INPUT_MODE_DECIMAL = 7,
    CEF_TEXT_INPUT_MODE_SEARCH = 8,
}

/// Horizontal alignment
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_horizontal_alignment_t {
    CEF_HORIZONTAL_ALIGNMENT_LEFT = 0,
    CEF_HORIZONTAL_ALIGNMENT_CENTER = 1,
    CEF_HORIZONTAL_ALIGNMENT_RIGHT = 2,
}

/// Drag operations mask
pub type cef_drag_operations_mask_t = u32;
pub const DRAG_OPERATION_NONE: cef_drag_operations_mask_t = 0;
pub const DRAG_OPERATION_COPY: cef_drag_operations_mask_t = 1;
pub const DRAG_OPERATION_LINK: cef_drag_operations_mask_t = 2;
pub const DRAG_OPERATION_MOVE: cef_drag_operations_mask_t = 8;

/// Event flags
pub type cef_event_flags_t = u32;
pub const EVENTFLAG_NONE: cef_event_flags_t = 0;
pub const EVENTFLAG_CAPS_LOCK_ON: cef_event_flags_t = 1 << 0;
pub const EVENTFLAG_SHIFT_DOWN: cef_event_flags_t = 1 << 1;
pub const EVENTFLAG_CONTROL_DOWN: cef_event_flags_t = 1 << 2;
pub const EVENTFLAG_ALT_DOWN: cef_event_flags_t = 1 << 3;
pub const EVENTFLAG_LEFT_MOUSE_BUTTON: cef_event_flags_t = 1 << 4;
pub const EVENTFLAG_MIDDLE_MOUSE_BUTTON: cef_event_flags_t = 1 << 5;
pub const EVENTFLAG_RIGHT_MOUSE_BUTTON: cef_event_flags_t = 1 << 6;
pub const EVENTFLAG_COMMAND_DOWN: cef_event_flags_t = 1 << 7;

// ============================================================================
// Event Types
// ============================================================================

/// Mouse event
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct cef_mouse_event_t {
    pub x: c_int,
    pub y: c_int,
    pub modifiers: cef_event_flags_t,
}

/// Key event
#[repr(C)]
#[derive(Debug, Clone)]
pub struct cef_key_event_t {
    pub type_: cef_key_event_type_t,
    pub modifiers: cef_event_flags_t,
    pub windows_key_code: c_int,
    pub native_key_code: c_int,
    pub is_system_key: c_int,
    pub character: u16,
    pub unmodified_character: u16,
    pub focus_on_editable_field: c_int,
}

/// Touch event
#[repr(C)]
#[derive(Debug, Clone)]
pub struct cef_touch_event_t {
    pub id: c_int,
    pub x: f32,
    pub y: f32,
    pub radius_x: f32,
    pub radius_y: f32,
    pub rotation_angle: f32,
    pub pressure: f32,
    pub type_: c_int,
    pub modifiers: cef_event_flags_t,
    pub pointer_type: c_int,
}

// ============================================================================
// Screen/Display Info
// ============================================================================

#[repr(C)]
#[derive(Debug, Clone)]
pub struct cef_screen_info_t {
    pub device_scale_factor: f32,
    pub depth: c_int,
    pub depth_per_component: c_int,
    pub is_monochrome: c_int,
    pub rect: cef_rect_t,
    pub available_rect: cef_rect_t,
}

impl Default for cef_screen_info_t {
    fn default() -> Self {
        Self {
            device_scale_factor: 1.0,
            depth: 32,
            depth_per_component: 8,
            is_monochrome: 0,
            rect: cef_rect_t::default(),
            available_rect: cef_rect_t::default(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Default)]
pub struct cef_touch_handle_state_t {
    pub touch_handle_id: c_int,
    pub flags: u32,
    pub enabled: c_int,
    pub orientation: c_int,
    pub mirror_vertical: c_int,
    pub mirror_horizontal: c_int,
    pub origin: cef_point_t,
    pub alpha: f32,
}

// ============================================================================
// Base Ref Counted
// ============================================================================

/// Base structure for ref-counted objects
#[repr(C)]
pub struct cef_base_ref_counted_t {
    pub size: size_t,
    pub add_ref: Option<unsafe extern "C" fn(*mut cef_base_ref_counted_t)>,
    pub release: Option<unsafe extern "C" fn(*mut cef_base_ref_counted_t) -> c_int>,
    pub has_one_ref: Option<unsafe extern "C" fn(*mut cef_base_ref_counted_t) -> c_int>,
    pub has_at_least_one_ref: Option<unsafe extern "C" fn(*mut cef_base_ref_counted_t) -> c_int>,
}

// ============================================================================
// Main Args and Settings
// ============================================================================

/// Main arguments for macOS
#[repr(C)]
pub struct cef_main_args_t {
    pub argc: c_int,
    pub argv: *mut *mut c_char,
}

/// CEF settings
#[repr(C)]
pub struct cef_settings_t {
    pub size: size_t,
    pub no_sandbox: c_int,
    pub browser_subprocess_path: cef_string_t,
    pub framework_dir_path: cef_string_t,
    pub main_bundle_path: cef_string_t,
    pub multi_threaded_message_loop: c_int,
    pub external_message_pump: c_int,
    pub windowless_rendering_enabled: c_int,
    pub command_line_args_disabled: c_int,
    pub cache_path: cef_string_t,
    pub root_cache_path: cef_string_t,
    pub persist_session_cookies: c_int,
    pub user_agent: cef_string_t,
    pub user_agent_product: cef_string_t,
    pub locale: cef_string_t,
    pub log_file: cef_string_t,
    pub log_severity: cef_log_severity_t,
    pub log_items: c_int,
    pub javascript_flags: cef_string_t,
    pub resources_dir_path: cef_string_t,
    pub locales_dir_path: cef_string_t,
    pub remote_debugging_port: c_int,
    pub uncaught_exception_stack_size: c_int,
    pub background_color: u32,
    pub accept_language_list: cef_string_t,
    pub cookieable_schemes_list: cef_string_t,
    pub cookieable_schemes_exclude_defaults: c_int,
    pub chrome_policy_id: cef_string_t,
    pub chrome_app_icon_id: c_int,
    pub disable_signal_handlers: c_int,
}

/// Window info for macOS
#[repr(C)]
pub struct cef_window_info_t {
    pub size: size_t,
    pub window_name: cef_string_t,
    pub bounds: cef_rect_t,
    pub hidden: c_int,
    pub parent_view: *mut c_void,  // NSView*
    pub windowless_rendering_enabled: c_int,
    pub shared_texture_enabled: c_int,
    pub external_begin_frame_enabled: c_int,
    pub view: *mut c_void,  // NSView*
    pub runtime_style: cef_runtime_style_t,
}

/// Browser settings
#[repr(C)]
pub struct cef_browser_settings_t {
    pub size: size_t,
    pub windowless_frame_rate: c_int,
    pub standard_font_family: cef_string_t,
    pub fixed_font_family: cef_string_t,
    pub serif_font_family: cef_string_t,
    pub sans_serif_font_family: cef_string_t,
    pub cursive_font_family: cef_string_t,
    pub fantasy_font_family: cef_string_t,
    pub default_font_size: c_int,
    pub default_fixed_font_size: c_int,
    pub minimum_font_size: c_int,
    pub minimum_logical_font_size: c_int,
    pub default_encoding: cef_string_t,
    pub remote_fonts: cef_state_t,
    pub javascript: cef_state_t,
    pub javascript_close_windows: cef_state_t,
    pub javascript_access_clipboard: cef_state_t,
    pub javascript_dom_paste: cef_state_t,
    pub image_loading: cef_state_t,
    pub image_shrink_standalone_to_fit: cef_state_t,
    pub text_area_resize: cef_state_t,
    pub tab_to_links: cef_state_t,
    pub local_storage: cef_state_t,
    pub databases: cef_state_t,
    pub webgl: cef_state_t,
    pub background_color: u32,
    pub chrome_status_bubble: cef_state_t,
    pub chrome_zoom_bubble: cef_state_t,
}

// ============================================================================
// Forward Declarations for Handler Types
// ============================================================================

#[repr(C)]
pub struct cef_browser_t {
    pub base: cef_base_ref_counted_t,
    // Function pointers
    pub is_valid: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub get_host: Option<unsafe extern "C" fn(*mut cef_browser_t) -> *mut cef_browser_host_t>,
    pub can_go_back: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub go_back: Option<unsafe extern "C" fn(*mut cef_browser_t)>,
    pub can_go_forward: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub go_forward: Option<unsafe extern "C" fn(*mut cef_browser_t)>,
    pub is_loading: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub reload: Option<unsafe extern "C" fn(*mut cef_browser_t)>,
    pub reload_ignore_cache: Option<unsafe extern "C" fn(*mut cef_browser_t)>,
    pub stop_load: Option<unsafe extern "C" fn(*mut cef_browser_t)>,
    pub get_identifier: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub is_same: Option<unsafe extern "C" fn(*mut cef_browser_t, *mut cef_browser_t) -> c_int>,
    pub is_popup: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub has_document: Option<unsafe extern "C" fn(*mut cef_browser_t) -> c_int>,
    pub get_main_frame: Option<unsafe extern "C" fn(*mut cef_browser_t) -> *mut cef_frame_t>,
    pub get_focused_frame: Option<unsafe extern "C" fn(*mut cef_browser_t) -> *mut cef_frame_t>,
    pub get_frame_by_identifier: Option<unsafe extern "C" fn(*mut cef_browser_t, *const cef_string_t) -> *mut cef_frame_t>,
    pub get_frame_by_name: Option<unsafe extern "C" fn(*mut cef_browser_t, *const cef_string_t) -> *mut cef_frame_t>,
    pub get_frame_count: Option<unsafe extern "C" fn(*mut cef_browser_t) -> size_t>,
    pub get_frame_identifiers: Option<unsafe extern "C" fn(*mut cef_browser_t, *mut size_t, *mut cef_string_t)>,
    pub get_frame_names: Option<unsafe extern "C" fn(*mut cef_browser_t, *mut size_t, *mut cef_string_t)>,
}

#[repr(C)]
pub struct cef_browser_host_t {
    pub base: cef_base_ref_counted_t,
    // Function pointers
    pub get_browser: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut cef_browser_t>,
    pub close_browser: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub try_close_browser: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub is_ready_to_be_closed: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub set_focus: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub get_window_handle: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut c_void>,
    pub get_opener_window_handle: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut c_void>,
    pub has_view: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub get_client: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut cef_client_t>,
    pub get_request_context: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut cef_request_context_t>,
    pub can_zoom: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int) -> c_int>,
    pub zoom: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub get_default_zoom_level: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> f64>,
    pub get_zoom_level: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> f64>,
    pub set_zoom_level: Option<unsafe extern "C" fn(*mut cef_browser_host_t, f64)>,
    pub run_file_dialog: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int, *const cef_string_t, *const cef_string_t, *mut c_void, *mut c_void)>,
    pub start_download: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t)>,
    pub download_image: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t, c_int, u32, c_int, *mut c_void)>,
    pub print: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub print_to_pdf: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t, *const c_void, *mut c_void)>,
    pub find: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t, c_int, c_int, c_int)>,
    pub stop_finding: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub show_dev_tools: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_window_info_t, *mut cef_client_t, *const cef_browser_settings_t, *const cef_point_t)>,
    pub close_dev_tools: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub has_dev_tools: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub send_dev_tools_message: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const c_void, size_t) -> c_int>,
    pub execute_dev_tools_method: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int, *const cef_string_t, *mut cef_dictionary_value_t) -> c_int>,
    pub add_dev_tools_message_observer: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *mut c_void) -> *mut c_void>,
    pub get_navigation_entries: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *mut c_void, c_int)>,
    pub replace_misspelling: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t)>,
    pub add_word_to_dictionary: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t)>,
    pub is_window_rendering_disabled: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub was_resized: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub was_hidden: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub notify_screen_info_changed: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub invalidate: Option<unsafe extern "C" fn(*mut cef_browser_host_t, cef_paint_element_type_t)>,
    pub send_external_begin_frame: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub send_key_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_key_event_t)>,
    pub send_mouse_click_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_mouse_event_t, cef_mouse_button_type_t, c_int, c_int)>,
    pub send_mouse_move_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_mouse_event_t, c_int)>,
    pub send_mouse_wheel_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_mouse_event_t, c_int, c_int)>,
    pub send_touch_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_touch_event_t)>,
    pub send_capture_lost_event: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub notify_move_or_resize_started: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub get_windowless_frame_rate: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub set_windowless_frame_rate: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub ime_set_composition: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t, size_t, *const c_void, *const cef_range_t, *const cef_range_t)>,
    pub ime_commit_text: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_string_t, *const cef_range_t, c_int)>,
    pub ime_finish_composing_text: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub ime_cancel_composition: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub drag_target_drag_enter: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *mut cef_drag_data_t, *const cef_mouse_event_t, cef_drag_operations_mask_t)>,
    pub drag_target_drag_over: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_mouse_event_t, cef_drag_operations_mask_t)>,
    pub drag_target_drag_leave: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub drag_target_drop: Option<unsafe extern "C" fn(*mut cef_browser_host_t, *const cef_mouse_event_t)>,
    pub drag_source_ended_at: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int, c_int, cef_drag_operations_mask_t)>,
    pub drag_source_system_drag_ended: Option<unsafe extern "C" fn(*mut cef_browser_host_t)>,
    pub get_visible_navigation_entry: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> *mut c_void>,
    pub set_accessibility_state: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub set_auto_resize_enabled: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int, *const cef_size_t, *const cef_size_t)>,
    pub set_audio_muted: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub is_audio_muted: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub is_fullscreen: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub exit_fullscreen: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int)>,
    pub can_execute_chrome_command: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int) -> c_int>,
    pub execute_chrome_command: Option<unsafe extern "C" fn(*mut cef_browser_host_t, c_int, c_int)>,
    pub is_render_process_unresponsive: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> c_int>,
    pub get_runtime_style: Option<unsafe extern "C" fn(*mut cef_browser_host_t) -> cef_runtime_style_t>,
}

#[repr(C)]
pub struct cef_frame_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_command_line_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_scheme_registrar_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_drag_data_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_accessibility_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_dictionary_value_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_request_context_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_process_message_t {
    pub base: cef_base_ref_counted_t,
}

pub type cef_process_id_t = c_int;

// Handler types (forward declarations)
#[repr(C)]
pub struct cef_resource_bundle_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_browser_process_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_render_process_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_audio_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_command_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_context_menu_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_dialog_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_display_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_download_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_drag_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_find_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_focus_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_frame_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_permission_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_jsdialog_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_keyboard_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_life_span_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_load_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_print_handler_t {
    pub base: cef_base_ref_counted_t,
}

#[repr(C)]
pub struct cef_request_handler_t {
    pub base: cef_base_ref_counted_t,
}

// ============================================================================
// Color types for accelerated paint
// ============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum cef_color_type_t {
    CEF_COLOR_TYPE_RGBA_8888 = 0,
    CEF_COLOR_TYPE_BGRA_8888 = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Default)]
pub struct cef_accelerated_paint_info_common_t {
    pub info_type: c_int,
}

#[repr(C)]
#[derive(Debug, Clone)]
pub struct cef_accelerated_paint_info_t {
    pub size: size_t,
    pub shared_texture_io_surface: *mut c_void,  // IOSurface*
    pub format: cef_color_type_t,
    pub extra: cef_accelerated_paint_info_common_t,
}

// ============================================================================
// CefApp
// ============================================================================

#[repr(C)]
pub struct cef_app_t {
    pub base: cef_base_ref_counted_t,
    pub on_before_command_line_processing: Option<
        unsafe extern "C" fn(
            *mut cef_app_t,
            *const cef_string_t,
            *mut cef_command_line_t,
        ),
    >,
    pub on_register_custom_schemes: Option<
        unsafe extern "C" fn(*mut cef_app_t, *mut cef_scheme_registrar_t),
    >,
    pub get_resource_bundle_handler: Option<
        unsafe extern "C" fn(*mut cef_app_t) -> *mut cef_resource_bundle_handler_t,
    >,
    pub get_browser_process_handler: Option<
        unsafe extern "C" fn(*mut cef_app_t) -> *mut cef_browser_process_handler_t,
    >,
    pub get_render_process_handler: Option<
        unsafe extern "C" fn(*mut cef_app_t) -> *mut cef_render_process_handler_t,
    >,
}

// ============================================================================
// CefRenderHandler
// ============================================================================

#[repr(C)]
pub struct cef_render_handler_t {
    pub base: cef_base_ref_counted_t,
    pub get_accessibility_handler: Option<
        unsafe extern "C" fn(*mut cef_render_handler_t) -> *mut cef_accessibility_handler_t,
    >,
    pub get_root_screen_rect: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *mut cef_rect_t,
        ) -> c_int,
    >,
    pub get_view_rect: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *mut cef_rect_t,
        ),
    >,
    pub get_screen_point: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            c_int,
            c_int,
            *mut c_int,
            *mut c_int,
        ) -> c_int,
    >,
    pub get_screen_info: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *mut cef_screen_info_t,
        ) -> c_int,
    >,
    pub on_popup_show: Option<
        unsafe extern "C" fn(*mut cef_render_handler_t, *mut cef_browser_t, c_int),
    >,
    pub on_popup_size: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *const cef_rect_t,
        ),
    >,
    pub on_paint: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            cef_paint_element_type_t,
            size_t,
            *const cef_rect_t,
            *const c_void,
            c_int,
            c_int,
        ),
    >,
    pub on_accelerated_paint: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            cef_paint_element_type_t,
            size_t,
            *const cef_rect_t,
            *const cef_accelerated_paint_info_t,
        ),
    >,
    pub get_touch_handle_size: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            cef_horizontal_alignment_t,
            *mut cef_size_t,
        ),
    >,
    pub on_touch_handle_state_changed: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *const cef_touch_handle_state_t,
        ),
    >,
    pub start_dragging: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *mut cef_drag_data_t,
            cef_drag_operations_mask_t,
            c_int,
            c_int,
        ) -> c_int,
    >,
    pub update_drag_cursor: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            cef_drag_operations_mask_t,
        ),
    >,
    pub on_scroll_offset_changed: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            f64,
            f64,
        ),
    >,
    pub on_ime_composition_range_changed: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *const cef_range_t,
            size_t,
            *const cef_rect_t,
        ),
    >,
    pub on_text_selection_changed: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            *const cef_string_t,
            *const cef_range_t,
        ),
    >,
    pub on_virtual_keyboard_requested: Option<
        unsafe extern "C" fn(
            *mut cef_render_handler_t,
            *mut cef_browser_t,
            cef_text_input_mode_t,
        ),
    >,
}

// ============================================================================
// CefClient
// ============================================================================

#[repr(C)]
pub struct cef_client_t {
    pub base: cef_base_ref_counted_t,
    pub get_audio_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_audio_handler_t,
    >,
    pub get_command_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_command_handler_t,
    >,
    pub get_context_menu_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_context_menu_handler_t,
    >,
    pub get_dialog_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_dialog_handler_t,
    >,
    pub get_display_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_display_handler_t,
    >,
    pub get_download_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_download_handler_t,
    >,
    pub get_drag_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_drag_handler_t,
    >,
    pub get_find_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_find_handler_t,
    >,
    pub get_focus_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_focus_handler_t,
    >,
    pub get_frame_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_frame_handler_t,
    >,
    pub get_permission_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_permission_handler_t,
    >,
    pub get_jsdialog_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_jsdialog_handler_t,
    >,
    pub get_keyboard_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_keyboard_handler_t,
    >,
    pub get_life_span_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_life_span_handler_t,
    >,
    pub get_load_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_load_handler_t,
    >,
    pub get_print_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_print_handler_t,
    >,
    pub get_render_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_render_handler_t,
    >,
    pub get_request_handler: Option<
        unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_request_handler_t,
    >,
    pub on_process_message_received: Option<
        unsafe extern "C" fn(
            *mut cef_client_t,
            *mut cef_browser_t,
            *mut cef_frame_t,
            cef_process_id_t,
            *mut cef_process_message_t,
        ) -> c_int,
    >,
}

// ============================================================================
// CEF Library Functions
// ============================================================================

#[link(name = "Chromium Embedded Framework", kind = "framework")]
extern "C" {
    /// Initialize CEF
    pub fn cef_initialize(
        args: *const cef_main_args_t,
        settings: *const cef_settings_t,
        application: *mut cef_app_t,
        windows_sandbox_info: *mut c_void,
    ) -> c_int;

    /// Shutdown CEF
    pub fn cef_shutdown();

    /// Execute process (for helper processes)
    pub fn cef_execute_process(
        args: *const cef_main_args_t,
        application: *mut cef_app_t,
        windows_sandbox_info: *mut c_void,
    ) -> c_int;

    /// Do message loop work (for external message pump)
    pub fn cef_do_message_loop_work();

    /// Run the CEF message loop
    pub fn cef_run_message_loop();

    /// Quit the CEF message loop
    pub fn cef_quit_message_loop();

    /// Create a browser
    pub fn cef_browser_host_create_browser(
        window_info: *const cef_window_info_t,
        client: *mut cef_client_t,
        url: *const cef_string_t,
        settings: *const cef_browser_settings_t,
        extra_info: *mut cef_dictionary_value_t,
        request_context: *mut cef_request_context_t,
    ) -> c_int;

    /// Create a browser synchronously
    pub fn cef_browser_host_create_browser_sync(
        window_info: *const cef_window_info_t,
        client: *mut cef_client_t,
        url: *const cef_string_t,
        settings: *const cef_browser_settings_t,
        extra_info: *mut cef_dictionary_value_t,
        request_context: *mut cef_request_context_t,
    ) -> *mut cef_browser_t;

    /// String functions
    pub fn cef_string_utf8_to_utf16(
        src: *const c_char,
        src_len: size_t,
        output: *mut cef_string_t,
    ) -> c_int;

    pub fn cef_string_utf16_to_utf8(
        src: *const u16,
        src_len: size_t,
        output: *mut cef_string_utf8_t,
    ) -> c_int;

    pub fn cef_string_utf16_clear(str_: *mut cef_string_t);
    pub fn cef_string_utf16_set(
        src: *const u16,
        src_len: size_t,
        output: *mut cef_string_t,
        copy: c_int,
    ) -> c_int;
}

// ============================================================================
// Helper functions for string conversion
// ============================================================================

impl cef_string_t {
    /// Create a CEF string from a Rust string slice
    pub fn from_str(s: &str) -> Self {
        let mut result = Self::default();
        if !s.is_empty() {
            let utf16: Vec<u16> = s.encode_utf16().collect();
            unsafe {
                cef_string_utf16_set(utf16.as_ptr(), utf16.len(), &mut result, 1);
            }
        }
        result
    }

    /// Convert to Rust String
    pub fn to_string(&self) -> String {
        if self.str_.is_null() || self.length == 0 {
            return String::new();
        }
        unsafe {
            let slice = std::slice::from_raw_parts(self.str_, self.length);
            String::from_utf16_lossy(slice)
        }
    }

    /// Clear the string
    pub fn clear(&mut self) {
        unsafe {
            cef_string_utf16_clear(self);
        }
    }
}

impl Drop for cef_string_t {
    fn drop(&mut self) {
        if let Some(dtor) = self.dtor {
            if !self.str_.is_null() {
                unsafe {
                    dtor(self.str_);
                }
            }
        }
    }
}

// ============================================================================
// Helper for creating zeroed settings
// ============================================================================

impl Default for cef_settings_t {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

impl cef_settings_t {
    pub fn new() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}

impl Default for cef_window_info_t {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

impl cef_window_info_t {
    pub fn new() -> Self {
        let mut w: Self = unsafe { std::mem::zeroed() };
        w.size = std::mem::size_of::<Self>();
        w
    }
}

impl Default for cef_browser_settings_t {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

impl cef_browser_settings_t {
    pub fn new() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.size = std::mem::size_of::<Self>();
        s
    }
}
