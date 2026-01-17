//! CEF Helper subprocess for Tangent browser.
//!
//! This is a minimal executable that CEF uses for renderer, GPU, and other
//! subprocesses. It must call cef_execute_process() on startup.
//!
//! On macOS, CEF requires helper apps to be at a specific path relative to
//! the main application bundle:
//!   <app>.app/Contents/Frameworks/<name> Helper.app/Contents/MacOS/<name> Helper

use std::os::raw::{c_char, c_int, c_void};
use std::io::Write;

// ============================================================================
// Minimal FFI types needed for cef_execute_process
// ============================================================================

#[repr(C)]
struct CefMainArgs {
    argc: c_int,
    argv: *mut *mut c_char,
}

#[link(name = "Chromium Embedded Framework", kind = "framework")]
extern "C" {
    fn cef_execute_process(
        args: *const CefMainArgs,
        application: *mut c_void,
        windows_sandbox_info: *mut c_void,
    ) -> c_int;
}

fn main() {
    // Log arguments to a file for debugging
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/tangent-helper.log")
    {
        let _ = writeln!(file, "--- Helper started at {:?} ---", std::time::SystemTime::now());
        for (i, arg) in std::env::args().enumerate() {
            let _ = writeln!(file, "  arg[{}]: {}", i, arg);
        }
        let _ = file.flush();
    }
    
    // Get command line arguments
    let args: Vec<std::ffi::CString> = std::env::args()
        .map(|s| std::ffi::CString::new(s).unwrap())
        .collect();
    
    let mut argv: Vec<*mut c_char> = args
        .iter()
        .map(|s| s.as_ptr() as *mut c_char)
        .collect();
    
    let main_args = CefMainArgs {
        argc: argv.len() as c_int,
        argv: argv.as_mut_ptr(),
    };
    
    // Call cef_execute_process
    // For the browser process, this returns -1 immediately.
    // For helper processes, this blocks until the process should exit.
    let exit_code = unsafe {
        cef_execute_process(
            &main_args,
            std::ptr::null_mut(),  // No custom app
            std::ptr::null_mut(),  // No sandbox info
        )
    };
    
    // Log exit code
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/tangent-helper.log")
    {
        let _ = writeln!(file, "  exit_code: {}", exit_code);
    }
    
    // If this is the browser process, cef_execute_process returns -1
    // Otherwise, it returns the subprocess exit code
    if exit_code >= 0 {
        std::process::exit(exit_code);
    }
    
    // If we get here, this is the browser process (shouldn't happen for helper)
    // Just exit normally
    std::process::exit(0);
}
