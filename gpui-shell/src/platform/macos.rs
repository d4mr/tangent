//! macOS-specific utilities for forcing app activation and window redraws.

use cocoa::appkit::{NSApp, NSApplication, NSApplicationActivationPolicy};
use cocoa::base::nil;
use objc::runtime::YES;
use objc::sel;
use objc::sel_impl;

/// Force the application to become active, ignoring other apps.
/// This is needed when running from a terminal to ensure the display link fires.
pub fn force_app_active() {
    unsafe {
        let app = NSApp();
        // Set activation policy to regular (windowed app)
        app.setActivationPolicy_(NSApplicationActivationPolicy::NSApplicationActivationPolicyRegular);
        // Activate ignoring other apps
        let _: () = objc::msg_send![app, activateIgnoringOtherApps: YES];
        
        // Make all windows key and order them front
        let windows: cocoa::base::id = objc::msg_send![app, windows];
        let count: usize = objc::msg_send![windows, count];
        for i in 0..count {
            let window: cocoa::base::id = objc::msg_send![windows, objectAtIndex: i];
            if window != nil {
                let _: () = objc::msg_send![window, makeKeyAndOrderFront: nil];
            }
        }
    }
    log::info!("Forced app activation via NSApplication");
}

/// Force all windows to redraw by triggering display on their layers.
/// This bypasses the CVDisplayLink and directly invokes the display callback.
pub fn force_windows_redraw() {
    unsafe {
        let app = NSApp();
        let windows: cocoa::base::id = objc::msg_send![app, windows];
        let count: usize = objc::msg_send![windows, count];
        
        for i in 0..count {
            let window: cocoa::base::id = objc::msg_send![windows, objectAtIndex: i];
            if window != nil {
                let content_view: cocoa::base::id = objc::msg_send![window, contentView];
                if content_view != nil {
                    // Get the backing layer
                    let layer: cocoa::base::id = objc::msg_send![content_view, layer];
                    if layer != nil {
                        // Mark the layer as needing display
                        let _: () = objc::msg_send![layer, setNeedsDisplay];
                        // Force synchronous display - this should trigger displayLayer:
                        let _: () = objc::msg_send![layer, displayIfNeeded];
                    }
                    
                    // Also try the view's display methods
                    let _: () = objc::msg_send![content_view, setNeedsDisplay: YES];
                    let _: () = objc::msg_send![content_view, display];
                }
            }
        }
    }
}

/// Start a timer that periodically forces window redraws.
/// This is a workaround for the CVDisplayLink not firing when the app
/// is not actively in focus.
pub fn start_redraw_timer(interval_ms: u64) {
    std::thread::spawn(move || {
        let interval = std::time::Duration::from_millis(interval_ms);
        loop {
            std::thread::sleep(interval);
            force_windows_redraw();
        }
    });
    log::info!("Started redraw timer with {}ms interval", interval_ms);
}
