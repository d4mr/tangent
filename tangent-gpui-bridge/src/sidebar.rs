//! Sidebar view implementation using Metal rendering
//!
//! This module creates a Metal-backed NSView that can be embedded
//! inside a Chromium window via NSView embedding.
//!
//! Architecture:
//! 1. Create a custom NSView subclass with CAMetalLayer backing
//! 2. Set up Metal rendering pipeline
//! 3. Render the sidebar UI (tabs, spaces) using Metal
//! 4. Handle events and forward to Chromium via callback

use std::ffi::{c_char, c_void, CString};
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex, OnceLock};

use cocoa::base::{id, nil, YES, NO};
use cocoa::foundation::{NSRect, NSPoint, NSSize, NSAutoreleasePool};
use cocoa::quartzcore::AutoresizingMask;
use objc::{class, msg_send, sel, sel_impl, runtime::{Object, Class, Sel, BOOL, YES as OBJC_YES}};
use objc::declare::ClassDecl;
use core_graphics_types::geometry::CGSize;
use foreign_types::ForeignType;
use metal::{CAMetalLayer, CommandQueue, Device, MTLPixelFormat, MTLClearColor};

use crate::ffi::{c_str_to_string, bytes_to_uuid};
use crate::{TabInfo, SpaceInfo, EventCallback};

const SIDEBAR_VIEW_STATE_IVAR: &str = "sidebarState";

/// Register our custom NSView subclass
static VIEW_CLASS: OnceLock<&'static Class> = OnceLock::new();

fn get_view_class() -> &'static Class {
    VIEW_CLASS.get_or_init(|| {
        let superclass = class!(NSView);
        let mut decl = ClassDecl::new("TangentSidebarView", superclass).unwrap();
        
        // Add instance variable to store our state pointer
        decl.add_ivar::<*mut c_void>(SIDEBAR_VIEW_STATE_IVAR);
        
        unsafe {
            // Override wantsLayer to return YES
            decl.add_method(
                sel!(wantsLayer),
                wants_layer as extern "C" fn(&Object, Sel) -> BOOL,
            );
            
            // Override makeBackingLayer to return our CAMetalLayer
            decl.add_method(
                sel!(makeBackingLayer),
                make_backing_layer as extern "C" fn(&Object, Sel) -> id,
            );
            
            // Handle mouse events
            decl.add_method(
                sel!(mouseDown:),
                handle_mouse_down as extern "C" fn(&Object, Sel, id),
            );
            
            decl.add_method(
                sel!(mouseUp:),
                handle_mouse_up as extern "C" fn(&Object, Sel, id),
            );
            
            // Handle draw rect for initial setup
            decl.add_method(
                sel!(viewDidMoveToWindow),
                view_did_move_to_window as extern "C" fn(&Object, Sel),
            );
            
            // Handle resize
            decl.add_method(
                sel!(setFrameSize:),
                set_frame_size as extern "C" fn(&Object, Sel, NSSize),
            );
        }
        
        decl.register()
    })
}

extern "C" fn wants_layer(_this: &Object, _sel: Sel) -> BOOL {
    OBJC_YES
}

extern "C" fn make_backing_layer(this: &Object, _sel: Sel) -> id {
    unsafe {
        let state_ptr: *mut c_void = *this.get_ivar(SIDEBAR_VIEW_STATE_IVAR);
        if state_ptr.is_null() {
            log::error!("make_backing_layer: state is null");
            return nil;
        }
        let state = &*(state_ptr as *const SidebarViewState);
        state.layer.as_ptr() as id
    }
}

extern "C" fn handle_mouse_down(this: &Object, _sel: Sel, event: id) {
    unsafe {
        let state_ptr: *mut c_void = *this.get_ivar(SIDEBAR_VIEW_STATE_IVAR);
        if state_ptr.is_null() {
            return;
        }
        let state = &*(state_ptr as *const SidebarViewState);
        
        // Get click location
        let location: NSPoint = msg_send![event, locationInWindow];
        let local_point: NSPoint = msg_send![this, convertPoint:location fromView:nil];
        
        log::debug!("Mouse down at ({}, {})", local_point.x, local_point.y);
        
        // TODO: Hit test tabs and send events
        if let Some(callback) = state.event_callback {
            let event = format!(r#"{{"type":"mouseDown","x":{},"y":{}}}"#, local_point.x, local_point.y);
            if let Ok(c_str) = CString::new(event) {
                callback(c_str.as_ptr());
            }
        }
    }
}

extern "C" fn handle_mouse_up(_this: &Object, _sel: Sel, _event: id) {
    // Handle mouse up if needed
}

extern "C" fn view_did_move_to_window(this: &Object, _sel: Sel) {
    unsafe {
        let state_ptr: *mut c_void = *this.get_ivar(SIDEBAR_VIEW_STATE_IVAR);
        if state_ptr.is_null() {
            return;
        }
        let state = &mut *(state_ptr as *mut SidebarViewState);
        
        // Request initial draw
        state.needs_display = true;
        state.draw();
    }
}

extern "C" fn set_frame_size(this: &Object, _sel: Sel, size: NSSize) {
    log::info!("setFrameSize: {}x{}", size.width, size.height);
    
    unsafe {
        // Call super
        let _: () = msg_send![super(this, class!(NSView)), setFrameSize: size];
        
        let state_ptr: *mut c_void = *this.get_ivar(SIDEBAR_VIEW_STATE_IVAR);
        if state_ptr.is_null() {
            return;
        }
        let state = &mut *(state_ptr as *mut SidebarViewState);
        
        // Update layer drawable size
        let scale_factor = state.scale_factor;
        let drawable_width = size.width * scale_factor;
        let drawable_height = size.height * scale_factor;
        log::info!("Setting drawable size: {}x{}", drawable_width, drawable_height);
        
        state.layer.set_drawable_size(CGSize {
            width: drawable_width,
            height: drawable_height,
        });
        
        state.width = size.width;
        state.height = size.height;
        state.needs_display = true;
        state.draw();
    }
}

/// Internal tab representation
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: uuid::Uuid,
    pub title: String,
    pub url: String,
    pub favicon_url: Option<String>,
    pub is_pinned: bool,
    pub is_active: bool,
}

/// Internal space representation
#[derive(Clone, Debug)]
pub struct Space {
    pub id: uuid::Uuid,
    pub name: String,
    pub icon: String,
    pub is_active: bool,
}

/// Sidebar state shared between FFI and rendering
pub struct SidebarState {
    pub tabs: Vec<Tab>,
    pub spaces: Vec<Space>,
    pub active_tab_id: Option<uuid::Uuid>,
    pub active_space_id: Option<uuid::Uuid>,
    pub collapsed: bool,
    pub event_callback: Option<EventCallback>,
}

impl SidebarState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            spaces: Vec::new(),
            active_tab_id: None,
            active_space_id: None,
            collapsed: false,
            event_callback: None,
        }
    }
    
    pub fn set_event_callback(&mut self, callback: EventCallback) {
        self.event_callback = Some(callback);
    }
    
    /// Send an event to Chromium via the callback
    pub fn send_event(&self, event_json: &str) {
        if let Some(callback) = self.event_callback {
            if let Ok(c_str) = CString::new(event_json) {
                callback(c_str.as_ptr());
            }
        }
    }
}

/// State for a single sidebar view instance
struct SidebarViewState {
    device: Device,
    layer: metal::MetalLayer,
    command_queue: CommandQueue,
    width: f64,
    height: f64,
    scale_factor: f64,
    needs_display: bool,
    event_callback: Option<EventCallback>,
    
    // UI state
    tabs: Vec<Tab>,
    spaces: Vec<Space>,
    active_tab_id: Option<uuid::Uuid>,
    collapsed: bool,
}

impl SidebarViewState {
    fn new(width: f64, height: f64) -> Self {
        let device = Device::system_default().expect("No Metal device found");
        let layer = metal::MetalLayer::new();
        
        layer.set_device(&device);
        layer.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
        layer.set_opaque(true);
        layer.set_maximum_drawable_count(3);
        
        // Get scale factor (will be updated when view moves to window)
        let scale_factor = 2.0; // Retina default
        layer.set_drawable_size(CGSize {
            width: width * scale_factor,
            height: height * scale_factor,
        });
        
        unsafe {
            let layer_ref: id = layer.as_ptr() as id;
            let _: () = msg_send![layer_ref, setContentsScale: scale_factor];
            let _: () = msg_send![
                layer_ref,
                setAutoresizingMask: AutoresizingMask::WIDTH_SIZABLE | AutoresizingMask::HEIGHT_SIZABLE
            ];
        }
        
        let command_queue = device.new_command_queue();
        
        Self {
            device,
            layer,
            command_queue,
            width,
            height,
            scale_factor,
            needs_display: true,
            event_callback: None,
            tabs: Vec::new(),
            spaces: Vec::new(),
            active_tab_id: None,
            collapsed: false,
        }
    }
    
    fn draw(&mut self) {
        if !self.needs_display {
            return;
        }
        
        let Some(drawable) = self.layer.next_drawable() else {
            log::warn!("No drawable available");
            return;
        };
        
        let render_pass_descriptor = metal::RenderPassDescriptor::new();
        let color_attachment = render_pass_descriptor.color_attachments().object_at(0).unwrap();
        color_attachment.set_texture(Some(drawable.texture()));
        color_attachment.set_load_action(metal::MTLLoadAction::Clear);
        color_attachment.set_store_action(metal::MTLStoreAction::Store);
        
        // Dark sidebar background color (RGB 25, 25, 25)
        color_attachment.set_clear_color(MTLClearColor {
            red: 25.0 / 255.0,
            green: 25.0 / 255.0,
            blue: 25.0 / 255.0,
            alpha: 1.0,
        });
        
        let command_buffer = self.command_queue.new_command_buffer();
        let encoder = command_buffer.new_render_command_encoder(render_pass_descriptor);
        
        // TODO: Draw tabs, spaces, and other UI elements
        // For now, just clear to dark background
        
        encoder.end_encoding();
        
        command_buffer.present_drawable(drawable);
        command_buffer.commit();
        
        self.needs_display = false;
    }
}

/// Handle to an embedded sidebar view
pub struct SidebarHandle {
    /// The NSView we created
    view: id,
    /// State for this sidebar (boxed and pinned for stable address)
    state: Box<SidebarViewState>,
}

/// Create a GPUI sidebar view embedded in the given parent NSView
pub fn create_sidebar_view(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
) -> Result<*mut c_void, String> {
    log::info!("Creating Metal sidebar view: {}x{}", width, height);
    
    unsafe {
        let pool = NSAutoreleasePool::new(nil);
        let parent = parent_view as id;
        
        // Create our state first
        let state = Box::new(SidebarViewState::new(width, height));
        let state_ptr = &*state as *const SidebarViewState as *mut c_void;
        
        // Create the view using our custom class
        let view_class = get_view_class();
        let view: id = msg_send![view_class, alloc];
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(width, height),
        );
        let view: id = msg_send![view, initWithFrame:frame];
        
        if view == nil {
            return Err("Failed to create NSView".to_string());
        }
        
        // Store state pointer in ivar
        (*view).set_ivar(SIDEBAR_VIEW_STATE_IVAR, state_ptr);
        
        // Configure the view
        let _: () = msg_send![view, setWantsLayer:YES];
        
        // Set autoresizing to fill parent
        // NSViewWidthSizable | NSViewHeightSizable = 2 | 16 = 18
        let autoresizing_mask: u64 = 18;
        let _: () = msg_send![view, setAutoresizingMask:autoresizing_mask];
        
        // Add to parent
        let _: () = msg_send![parent, addSubview:view];
        
        // Create handle
        let handle = Box::new(SidebarHandle {
            view,
            state,
        });
        
        let _: () = msg_send![pool, drain];
        
        log::info!("Metal sidebar view created successfully");
        Ok(Box::into_raw(handle) as *mut c_void)
    }
}

/// Destroy a sidebar view
pub fn destroy_sidebar_view(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    
    unsafe {
        let handle = Box::from_raw(handle as *mut SidebarHandle);
        
        // Remove view from parent
        if handle.view != nil {
            let _: () = msg_send![handle.view, removeFromSuperview];
        }
        
        // Handle will be dropped here, cleaning up
        log::info!("Sidebar view destroyed");
    }
}

/// Resize a sidebar view
pub fn resize_sidebar_view(handle: *mut c_void, width: f64, height: f64) {
    if handle.is_null() {
        return;
    }
    
    log::info!("resize_sidebar_view: {}x{}", width, height);
    
    unsafe {
        let handle = &mut *(handle as *mut SidebarHandle);
        
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(width, height),
        );
        let _: () = msg_send![handle.view, setFrame:frame];
        
        // Force a draw after resize
        handle.state.needs_display = true;
        handle.state.draw();
    }
}

/// Update tabs in the sidebar
pub fn set_tabs(handle: *mut c_void, tabs: &[TabInfo]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    
    let tabs: Vec<Tab> = tabs.iter().map(|t| Tab {
        id: bytes_to_uuid(t.id),
        title: c_str_to_string(t.title),
        url: c_str_to_string(t.url),
        favicon_url: if t.favicon_url.is_null() { 
            None 
        } else { 
            Some(c_str_to_string(t.favicon_url)) 
        },
        is_pinned: t.is_pinned,
        is_active: t.is_active,
    }).collect();
    
    handle.state.tabs = tabs;
    handle.state.needs_display = true;
    handle.state.draw();
}

/// Update spaces in the sidebar
pub fn set_spaces(handle: *mut c_void, spaces: &[SpaceInfo]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    
    let spaces: Vec<Space> = spaces.iter().map(|s| Space {
        id: bytes_to_uuid(s.id),
        name: c_str_to_string(s.name),
        icon: c_str_to_string(s.icon),
        is_active: s.is_active,
    }).collect();
    
    handle.state.spaces = spaces;
    handle.state.needs_display = true;
    handle.state.draw();
}

/// Set the active tab
pub fn set_active_tab(handle: *mut c_void, tab_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    let uuid = bytes_to_uuid(tab_id);
    
    handle.state.active_tab_id = Some(uuid);
    handle.state.needs_display = true;
    handle.state.draw();
}

/// Set the active space
pub fn set_active_space(handle: *mut c_void, space_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    let _uuid = bytes_to_uuid(space_id);
    
    // TODO: Handle space switching
    handle.state.needs_display = true;
    handle.state.draw();
}

/// Set collapsed state
pub fn set_collapsed(handle: *mut c_void, collapsed: bool) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    
    handle.state.collapsed = collapsed;
    handle.state.needs_display = true;
    handle.state.draw();
}
