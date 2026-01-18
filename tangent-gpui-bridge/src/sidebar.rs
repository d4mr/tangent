//! Sidebar view implementation using GPUI
//!
//! This module creates a GPUI-rendered sidebar that can be embedded
//! inside a Chromium window via NSView embedding.
//!
//! The approach:
//! 1. Create a hidden GPUI window off-screen
//! 2. Get its content view (which has a CAMetalLayer)
//! 3. Reparent that view as a subview of the Chromium-provided container
//! 4. GPUI continues to render to its Metal layer, now visible in Chromium

use std::ffi::{c_char, c_void, CString};
use std::ptr;
use std::sync::{Arc, Mutex};

use cocoa::base::{id, nil, YES, NO};
use cocoa::foundation::{NSRect, NSPoint, NSSize, NSAutoreleasePool};
use objc::{class, msg_send, sel, sel_impl, runtime::Object};

use crate::ffi::{c_str_to_string, bytes_to_uuid};
use crate::{TabInfo, SpaceInfo, EventCallback};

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

/// Sidebar state shared between FFI and GPUI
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

/// Handle to an embedded sidebar view
pub struct SidebarHandle {
    /// The GPUI window handle (hidden, offscreen)
    /// We keep this alive to maintain GPUI's render loop
    #[allow(dead_code)]
    gpui_window: *mut c_void,
    /// The NSView we extracted from GPUI and reparented
    gpui_view: id,
    /// The parent container from Chromium
    parent_view: id,
    /// State for this sidebar
    state: Arc<Mutex<SidebarState>>,
}

/// Create a GPUI sidebar view embedded in the given parent NSView
pub fn create_sidebar_view(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
) -> Result<*mut c_void, String> {
    log::info!("Creating sidebar view: {}x{}", width, height);
    
    // For now, we'll create a simple colored NSView as a placeholder
    // The full GPUI integration requires more complex setup that we'll
    // implement incrementally.
    //
    // Phase 1 (current): Simple placeholder view to verify NSView embedding works
    // Phase 2: Create GPUI window and reparent its content view
    // Phase 3: Full GPUI sidebar UI with tabs/spaces
    
    unsafe {
        let pool = NSAutoreleasePool::new(nil);
        
        let parent = parent_view as id;
        
        // Create a simple NSView as placeholder
        // This proves the embedding mechanism works before we add GPUI
        let view_class = class!(NSView);
        let view: id = msg_send![view_class, alloc];
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(width, height),
        );
        let view: id = msg_send![view, initWithFrame:frame];
        
        // Make it layer-backed for better performance
        let _: () = msg_send![view, setWantsLayer:YES];
        
        // Set autoresizing to fill parent
        // NSViewWidthSizable | NSViewHeightSizable = 0b10 | 0b10000 = 18
        let autoresizing_mask: u64 = 18;
        let _: () = msg_send![view, setAutoresizingMask:autoresizing_mask];
        
        // Get the layer and set a dark background color
        let layer: id = msg_send![view, layer];
        if layer != nil {
            // Create a dark gray color (RGB 25, 25, 25)
            let cg_color_space: id = msg_send![class!(NSColorSpace), deviceRGBColorSpace];
            let color_space: id = msg_send![cg_color_space, CGColorSpace];
            let components: [f64; 4] = [25.0/255.0, 25.0/255.0, 25.0/255.0, 1.0];
            let cg_color: id = CGColorCreate(color_space, components.as_ptr());
            let _: () = msg_send![layer, setBackgroundColor:cg_color];
            CGColorRelease(cg_color);
        }
        
        // Add some placeholder content - a label
        let label_class = class!(NSTextField);
        let label: id = msg_send![label_class, alloc];
        let label_frame = NSRect::new(
            NSPoint::new(10.0, height - 30.0),
            NSSize::new(width - 20.0, 20.0),
        );
        let label: id = msg_send![label, initWithFrame:label_frame];
        
        // Configure label
        let _: () = msg_send![label, setBezeled:NO];
        let _: () = msg_send![label, setDrawsBackground:NO];
        let _: () = msg_send![label, setEditable:NO];
        let _: () = msg_send![label, setSelectable:NO];
        
        // Set text
        let text = CString::new("GPUI Sidebar (placeholder)").unwrap();
        let ns_string: id = msg_send![class!(NSString), stringWithUTF8String:text.as_ptr()];
        let _: () = msg_send![label, setStringValue:ns_string];
        
        // Set text color to white
        let white_color: id = msg_send![class!(NSColor), whiteColor];
        let _: () = msg_send![label, setTextColor:white_color];
        
        // Add label to view
        let _: () = msg_send![view, addSubview:label];
        
        // Add our view to the parent
        let _: () = msg_send![parent, addSubview:view];
        
        // Create and store the handle
        let state = crate::SIDEBAR_STATE.get()
            .map(|s| s.clone())
            .unwrap_or_else(|| Arc::new(Mutex::new(SidebarState::new())));
            
        let handle = Box::new(SidebarHandle {
            gpui_window: ptr::null_mut(),
            gpui_view: view,
            parent_view: parent,
            state,
        });
        
        let _: () = msg_send![pool, drain];
        
        log::info!("Sidebar view created successfully (placeholder)");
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
        if handle.gpui_view != nil {
            let _: () = msg_send![handle.gpui_view, removeFromSuperview];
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
    
    unsafe {
        let handle = &*(handle as *mut SidebarHandle);
        
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(width, height),
        );
        let _: () = msg_send![handle.gpui_view, setFrame:frame];
    }
}

/// Update tabs in the sidebar
pub fn set_tabs(handle: *mut c_void, tabs: &[TabInfo]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &*(handle as *mut SidebarHandle) };
    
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
    
    if let Ok(mut state) = handle.state.lock() {
        state.tabs = tabs;
    }
    
    // TODO: Trigger GPUI re-render
}

/// Update spaces in the sidebar
pub fn set_spaces(handle: *mut c_void, spaces: &[SpaceInfo]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &*(handle as *mut SidebarHandle) };
    
    let spaces: Vec<Space> = spaces.iter().map(|s| Space {
        id: bytes_to_uuid(s.id),
        name: c_str_to_string(s.name),
        icon: c_str_to_string(s.icon),
        is_active: s.is_active,
    }).collect();
    
    if let Ok(mut state) = handle.state.lock() {
        state.spaces = spaces;
    }
    
    // TODO: Trigger GPUI re-render
}

/// Set the active tab
pub fn set_active_tab(handle: *mut c_void, tab_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &*(handle as *mut SidebarHandle) };
    let uuid = bytes_to_uuid(tab_id);
    
    if let Ok(mut state) = handle.state.lock() {
        state.active_tab_id = Some(uuid);
    }
    
    // TODO: Trigger GPUI re-render
}

/// Set the active space
pub fn set_active_space(handle: *mut c_void, space_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &*(handle as *mut SidebarHandle) };
    let uuid = bytes_to_uuid(space_id);
    
    if let Ok(mut state) = handle.state.lock() {
        state.active_space_id = Some(uuid);
    }
    
    // TODO: Trigger GPUI re-render
}

/// Set collapsed state
pub fn set_collapsed(handle: *mut c_void, collapsed: bool) {
    if handle.is_null() {
        return;
    }
    
    let handle = unsafe { &*(handle as *mut SidebarHandle) };
    
    if let Ok(mut state) = handle.state.lock() {
        state.collapsed = collapsed;
    }
    
    // TODO: Trigger GPUI re-render
}

// CoreGraphics color functions (linked from framework)
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorCreate(space: id, components: *const f64) -> id;
    fn CGColorRelease(color: id);
}
