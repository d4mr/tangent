//! FFI utilities for C interop

use std::ffi::{c_char, CStr, CString};

/// Convert a C string to a Rust String
/// Returns an empty string if the pointer is null or invalid
/// # Safety
/// `ptr` must be null or a valid NUL-terminated C string.
pub unsafe fn c_str_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    
    unsafe {
        CStr::from_ptr(ptr)
            .to_str()
            .unwrap_or("")
            .to_string()
    }
}

/// Convert a Rust string to a C string
/// The caller is responsible for freeing the memory
pub fn string_to_c_str(s: &str) -> *mut c_char {
    match CString::new(s) {
        Ok(cs) => cs.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Free a C string allocated by string_to_c_str
#[no_mangle]
/// # Safety
/// `ptr` must be null or a pointer returned by string_to_c_str.
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn tangent_gpui_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

/// Convert 16-byte UUID to Uuid type
pub fn bytes_to_uuid(bytes: [u8; 16]) -> uuid::Uuid {
    uuid::Uuid::from_bytes(bytes)
}

/// Convert Uuid to 16-byte array
pub fn uuid_to_bytes(uuid: uuid::Uuid) -> [u8; 16] {
    *uuid.as_bytes()
}
