//! macOS Window Capture
//!
//! Captures the Chrome window content using CGWindowListCreateImage.
//! This bypasses CDP limitations by capturing directly from the compositor.

use core_foundation::base::TCFType;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::{
    CGRect, CGPoint, CGSize,
    kCGWindowListOptionIncludingWindow, kCGWindowImageBoundsIgnoreFraming,
};
use core_graphics::window::{
    CGWindowID, kCGNullWindowID, 
    CGWindowListCopyWindowInfo, kCGWindowListOptionAll,
};
use core_foundation::dictionary::CFDictionary;
use core_foundation::array::CFArray;
use std::ffi::c_void;

/// Window capture configuration
pub struct WindowCapture {
    /// The window ID to capture
    window_id: Option<CGWindowID>,
    /// Process ID of the target window
    target_pid: Option<i32>,
    /// Window name pattern to match
    window_name_pattern: String,
}

impl WindowCapture {
    /// Create a new WindowCapture targeting Chrome/Content Shell
    pub fn new() -> Self {
        Self {
            window_id: None,
            target_pid: None,
            window_name_pattern: "Content Shell".to_string(),
        }
    }

    /// Set the target process ID
    pub fn set_pid(&mut self, pid: i32) {
        self.target_pid = Some(pid);
        self.window_id = None; // Reset window ID to re-search
    }

    /// Find the target window
    pub fn find_window(&mut self) -> Option<CGWindowID> {
        // Get all windows
        let window_list: CFArray<CFDictionary<CFString, *const c_void>> = unsafe {
            let list = CGWindowListCopyWindowInfo(
                kCGWindowListOptionAll,
                kCGNullWindowID,
            );
            if list.is_null() {
                return None;
            }
            CFArray::wrap_under_create_rule(list)
        };

        // Search for our target window
        // If we have a PID, find the largest window from that process
        // Otherwise, search by name pattern
        let mut best_window: Option<(CGWindowID, i32, String)> = None; // (id, area, name)
        
        for window_dict in window_list.iter() {
            // Get window owner PID
            let pid_key = CFString::new("kCGWindowOwnerPID");
            let Some(pid_ref) = window_dict.find(&pid_key) else { continue };
            let pid_num: CFNumber = unsafe { 
                CFNumber::wrap_under_get_rule(*pid_ref as *const _) 
            };
            let Some(pid) = pid_num.to_i32() else { continue };
            
            // If we have a target PID, check it matches
            if let Some(target_pid) = self.target_pid {
                if pid != target_pid {
                    continue;
                }
            }

            // Get window bounds to calculate area
            let bounds_key = CFString::new("kCGWindowBounds");
            let Some(bounds_ref) = window_dict.find(&bounds_key) else { continue };
            let bounds_dict: CFDictionary<CFString, *const c_void> = unsafe {
                CFDictionary::wrap_under_get_rule(*bounds_ref as *const _)
            };
            
            let width_key = CFString::new("Width");
            let height_key = CFString::new("Height");
            
            let width = bounds_dict.find(&width_key)
                .and_then(|v| {
                    let num: CFNumber = unsafe { CFNumber::wrap_under_get_rule(*v as *const _) };
                    num.to_i32()
                })
                .unwrap_or(0);
            let height = bounds_dict.find(&height_key)
                .and_then(|v| {
                    let num: CFNumber = unsafe { CFNumber::wrap_under_get_rule(*v as *const _) };
                    num.to_i32()
                })
                .unwrap_or(0);
            
            let area = width * height;
            
            // Skip tiny windows (likely UI elements, not main content)
            if area < 10000 {
                continue;
            }
            
            // Get window name
            let name_key = CFString::new("kCGWindowName");
            let name_str = window_dict.find(&name_key)
                .map(|name_ref| {
                    let name: CFString = unsafe {
                        CFString::wrap_under_get_rule(*name_ref as *const _)
                    };
                    name.to_string()
                })
                .unwrap_or_default();
            
            // Get window ID
            let id_key = CFString::new("kCGWindowNumber");
            let Some(id_ref) = window_dict.find(&id_key) else { continue };
            let id_num: CFNumber = unsafe {
                CFNumber::wrap_under_get_rule(*id_ref as *const _)
            };
            let Some(window_id) = id_num.to_i32() else { continue };
            
            // Check if this is a better candidate
            // If we have a PID match, take the largest window
            // Otherwise check name pattern
            let is_match = if self.target_pid.is_some() {
                true // PID already filtered above
            } else {
                name_str.contains(&self.window_name_pattern) 
                    || name_str.contains("Chromium")
                    || name_str.contains("Chrome")
            };
            
            if is_match {
                let is_better = match &best_window {
                    None => true,
                    Some((_, best_area, _)) => area > *best_area,
                };
                
                if is_better {
                    best_window = Some((window_id as CGWindowID, area, name_str));
                }
            }
        }

        if let Some((window_id, area, name)) = best_window {
            log::info!(
                "Found target window: '{}' (area={}, wid={})",
                name, area, window_id
            );
            self.window_id = Some(window_id);
            return Some(window_id);
        }

        log::warn!("Could not find Chrome/Content Shell window");
        None
    }

    /// Capture the window content as BGRA image data
    /// Returns (width, height, data) or None if capture failed
    pub fn capture(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        // Find window if we don't have one cached
        let window_id = match self.window_id {
            Some(id) => id,
            None => self.find_window()?,
        };

        // Capture the window
        let image = {
            // CGRectNull (all zeros) tells the API to use the minimum rect 
            // that encloses the specified window
            let rect = CGRect::new(
                &CGPoint::new(0.0, 0.0),
                &CGSize::new(0.0, 0.0),
            );
            
            // kCGWindowImageBoundsIgnoreFraming captures just the window content
            // without the title bar and window decorations
            core_graphics::display::CGDisplay::screenshot(
                rect,
                kCGWindowListOptionIncludingWindow,
                window_id,
                kCGWindowImageBoundsIgnoreFraming,
            )
        };

        let image = image?;

        // Get image dimensions
        let width = image.width() as u32;
        let height = image.height() as u32;
        
        if width == 0 || height == 0 {
            log::warn!("Captured image has zero dimensions");
            return None;
        }

        // Get raw pixel data
        let data = image.data();
        let bytes_per_row = image.bytes_per_row();
        let bits_per_pixel = image.bits_per_pixel();

        log::debug!(
            "Captured window: {}x{}, bpr={}, bpp={}",
            width, height, bytes_per_row, bits_per_pixel
        );

        if bits_per_pixel != 32 {
            log::warn!("Unexpected bits per pixel: {}", bits_per_pixel);
            return None;
        }

        // Copy data to a Vec<u8>
        // CoreGraphics uses BGRA format which is what GPUI expects
        let mut pixel_data = Vec::with_capacity((width * height * 4) as usize);

        // Copy row by row (in case of padding)
        for y in 0..height as usize {
            let row_start = y * bytes_per_row;
            let row_end = row_start + (width as usize * 4);
            pixel_data.extend_from_slice(&data.bytes()[row_start..row_end]);
        }

        Some((width, height, pixel_data))
    }
}

impl Default for WindowCapture {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_windows() {
        let mut capture = WindowCapture::new();
        // This will fail without a Chrome window, but shouldn't panic
        let _ = capture.find_window();
    }
}
