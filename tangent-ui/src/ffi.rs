//! FFI utilities for C interop

use std::ffi::{CStr, c_char};

/// Convert a C string to a Rust String
/// Returns an empty string if the pointer is null or invalid
/// # Safety
/// `ptr` must be null or a valid NUL-terminated C string.
pub unsafe fn c_str_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }

    unsafe { CStr::from_ptr(ptr).to_str().unwrap_or("").to_string() }
}

/// Convert 16-byte UUID to Uuid type
pub fn bytes_to_uuid(bytes: [u8; 16]) -> uuid::Uuid {
    uuid::Uuid::from_bytes(bytes)
}

/// Convert Uuid to 16-byte array
pub fn uuid_to_bytes(uuid: uuid::Uuid) -> [u8; 16] {
    *uuid.as_bytes()
}
