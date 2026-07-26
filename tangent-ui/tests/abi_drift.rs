//! ABI drift tests: keep `include/tangent_gpui.h` (the contract-of-record for
//! the C FFI surface) in lockstep with `src/lib.rs`.
//!
//! Two guards:
//! 1. Symbol parity — every `tangent_gpui_*` function exported from lib.rs
//!    (plain `#[no_mangle] extern "C" fn` items AND the `fn tangent_gpui_...`
//!    inside `ffi_window_setter!`/`ffi_window_list_setter!` invocations) must
//!    be declared in the header, and vice versa.
//! 2. Layout freeze — `size_of`/`align_of`/`offset_of` of every `#[repr(C)]`
//!    struct is pinned to the constants documented in the header. The ABI is
//!    APPEND-ONLY: inserting a field in the middle moves later offsets and
//!    fails this test; appending changes only the size constant. When a
//!    legitimate append happens, update the size constant here AND the header
//!    struct (with its layout comment) together.

use std::collections::BTreeSet;
use std::mem::{align_of, offset_of, size_of};

const LIB_RS: &str = include_str!("../src/lib.rs");
const HEADER: &str = include_str!("../include/tangent_gpui.h");

/// True for characters valid inside a C/Rust identifier.
fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Extract every exported FFI function name from lib.rs: any identifier
/// starting with `tangent_gpui_` that directly follows `fn `. This covers both
/// plain `#[no_mangle] pub unsafe extern "C" fn tangent_gpui_*` items and the
/// `fn tangent_gpui_*` headers inside the ffi_window_setter! /
/// ffi_window_list_setter! macro invocations (the macros generate the
/// `#[no_mangle] extern "C"` item with `handle: *mut c_void` prepended).
fn lib_exported_fns(src: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let needle = "fn tangent_gpui_";
    let mut at = 0;
    while let Some(pos) = src[at..].find(needle) {
        let start = at + pos + "fn ".len();
        // Skip matches inside comments/strings by requiring `fn` to be a
        // standalone token (preceded by whitespace or start-of-file).
        let before = src[..at + pos].chars().next_back();
        at = start;
        if before.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let name: String = src[start..]
            .chars()
            .take_while(|&c| is_ident_char(c))
            .collect();
        names.insert(name);
    }
    names
}

/// Strip C block comments (`/* ... */`) and line comments (`// ...`) from the
/// header so prose mentioning function names can't produce false positives.
fn strip_c_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// Extract every declared `tangent_gpui_*` function from the (comment-
/// stripped) header: an identifier with that prefix immediately followed by
/// an open paren (ignoring whitespace).
fn header_declared_fns(header: &str) -> BTreeSet<String> {
    let src = strip_c_comments(header);
    let mut names = BTreeSet::new();
    let needle = "tangent_gpui_";
    let mut at = 0;
    while let Some(pos) = src[at..].find(needle) {
        let start = at + pos;
        // Must not be the tail of a longer identifier (e.g. a hypothetical
        // `x_tangent_gpui_y`).
        let boundary = src[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_ident_char(c));
        let name: String = src[start..]
            .chars()
            .take_while(|&c| is_ident_char(c))
            .collect();
        at = start + name.len();
        if !boundary {
            continue;
        }
        let rest = src[at..].trim_start();
        if rest.starts_with('(') {
            names.insert(name);
        }
    }
    names
}

#[test]
fn header_declares_exactly_the_exported_symbols() {
    let exported = lib_exported_fns(LIB_RS);
    let declared = header_declared_fns(HEADER);

    assert!(
        !exported.is_empty(),
        "parsed zero exported fns from src/lib.rs — the extraction pattern \
         ('fn tangent_gpui_*') no longer matches; fix tests/abi_drift.rs"
    );

    let missing: Vec<_> = exported.difference(&declared).collect();
    let extra: Vec<_> = declared.difference(&exported).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "include/tangent_gpui.h has drifted from src/lib.rs.\n\
         Exported in lib.rs but MISSING from the header: {missing:#?}\n\
         Declared in the header but NOT exported by lib.rs: {extra:#?}\n\
         The header is the contract-of-record: declare every exported \
         `tangent_gpui_*` function there (and delete stale declarations)."
    );
}

/// Pin one struct's layout. Any failure means the C header and the Rust type
/// no longer agree — fix BOTH together. Remember the append-only ABI rule:
/// new fields go LAST, so existing offsets never change; an append updates
/// only the size constant here plus the header struct and its layout comment.
macro_rules! assert_layout {
    (
        $ty:ty { size: $size:expr, align: $align:expr,
                 offsets: { $($field:ident: $offset:expr),+ $(,)? } }
    ) => {{
        assert_eq!(
            size_of::<$ty>(), $size,
            "size_of::<{}>() changed (header says {}). Append-only ABI: if a \
             field was APPENDED, update this size constant AND the header \
             struct (with its layout comment) together; if a field was \
             inserted or reordered, that is an ABI break — move it to the end.",
            stringify!($ty), $size,
        );
        assert_eq!(
            align_of::<$ty>(), $align,
            "align_of::<{}>() changed (header says {})",
            stringify!($ty), $align,
        );
        $(
            assert_eq!(
                offset_of!($ty, $field), $offset,
                "offset_of!({}, {}) moved (header says {}). A field was \
                 inserted, removed, or reordered before it — that is an ABI \
                 break. The ABI is append-only: new fields go LAST.",
                stringify!($ty), stringify!($field), $offset,
            );
        )+
    }};
}

/// Layouts below are the 64-bit natural-alignment layouts documented in
/// include/tangent_gpui.h, struct by struct, in header order.
#[test]
fn repr_c_struct_layouts_are_frozen() {
    use tangent_ui::{
        ArchivedTabInfo, BoostRowInfo, DownloadRowInfo, ExtensionActionInfo, HistoryEntryInfo,
        PaletteSuggestionInfo, ProfileInfo, ReadingListEntryInfo, SavedTabInfo, SpaceInfo, TabInfo,
    };

    // header: TangentTabInfo
    assert_layout!(TabInfo {
        size: 88, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_url: 32, favicon_png: 40,
            favicon_png_len: 48, is_pinned: 56, is_loading: 57, is_audible: 58,
            is_muted: 59, split_group: 60, is_reader: 64, space_id: 65,
        }
    });

    // header: TangentSpaceInfo
    assert_layout!(SpaceInfo {
        size: 88, align: 8,
        offsets: {
            id: 0, name: 16, icon: 24, profile_id: 32, profile_name: 40,
            seed_colors: 48, grain: 64, appearance: 68, translucency: 72,
            sidebar_glass: 76, palette_glass: 80,
        }
    });

    // header: TangentProfileInfo
    assert_layout!(ProfileInfo {
        size: 16, align: 8,
        offsets: { key: 0, name: 8 }
    });

    // header: TangentSavedTabInfo
    assert_layout!(SavedTabInfo {
        size: 88, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_png: 32, favicon_png_len: 40,
            space_id: 48, is_loaded: 64, is_active: 65, is_favorite: 66,
            favorite_index: 68, is_folder: 72, depth: 73, icon: 80,
        }
    });

    // header: TangentArchivedTabInfo
    assert_layout!(ArchivedTabInfo {
        size: 32, align: 8,
        offsets: { title: 0, url: 8, favicon_png: 16, favicon_png_len: 24 }
    });

    // header: TangentReadingListEntryInfo
    assert_layout!(ReadingListEntryInfo {
        size: 32, align: 8,
        offsets: { url: 0, title: 8, is_read: 16, added_time_unix_sec: 24 }
    });

    // header: TangentHistoryEntryInfo
    assert_layout!(HistoryEntryInfo {
        size: 32, align: 8,
        offsets: { url: 0, title: 8, host: 16, visit_time_unix_sec: 24 }
    });

    // header: TangentDownloadRowInfo
    assert_layout!(DownloadRowInfo {
        size: 64, align: 8,
        offsets: {
            filename: 0, kind: 8, host: 16, path: 24, time_unix_sec: 32,
            id: 40, icon_png: 48, icon_png_len: 56,
        }
    });

    // header: TangentBoostRowInfo
    assert_layout!(BoostRowInfo {
        size: 24, align: 8,
        offsets: { origin: 0, enabled: 8, css_preview: 16 }
    });

    // header: TangentExtensionActionInfo
    assert_layout!(ExtensionActionInfo {
        size: 48, align: 8,
        offsets: {
            id: 0, title: 8, icon_png: 16, icon_png_len: 24, badge: 32,
            has_popup: 40, pinned: 41,
        }
    });

    // header: TangentPaletteSuggestion
    assert_layout!(PaletteSuggestionInfo {
        size: 24, align: 8,
        offsets: { title: 0, url: 8, kind: 16 }
    });
}
