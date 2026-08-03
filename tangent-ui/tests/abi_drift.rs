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
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

const LIB_RS: &str = include_str!("../src/lib.rs");
const HEADER: &str = include_str!("../include/tangent_gpui.h");

const EXPECTED_HEADER_STRUCT_SCHEMA_HASH: u64 = 0xde41_ee99_7457_87a0;
const EXPECTED_RUST_STRUCT_SCHEMA_HASH: u64 = 0xff49_981e_1efd_703f;
const EXPECTED_HEADER_FUNCTION_SCHEMA_HASH: u64 = 0x7b21_5857_20c8_c8c9;
const EXPECTED_RUST_FUNCTION_SCHEMA_HASH: u64 = 0x6bcd_8b36_3371_3f23;

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn cpp_host() -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../tangent-chromium/browser/ui/views/tangent_browser_view_mac.mm"),
    )
    .expect("failed to read the C++ GPUI loader")
}

fn normalize_schema(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn matching_delimiter(src: &str, open: usize, left: u8, right: u8) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    for (index, byte) in bytes.iter().enumerate().skip(open) {
        if *byte == left {
            depth += 1;
        } else if *byte == right {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn header_struct_schema(header: &str) -> String {
    let src = strip_c_comments(header);
    let mut rows = Vec::new();
    let mut at = 0;
    while let Some(relative) = src[at..].find("typedef struct") {
        let start = at + relative;
        let Some(open) = src[start..].find('{').map(|value| start + value) else {
            break;
        };
        let Some(close) = matching_delimiter(&src, open, b'{', b'}') else {
            break;
        };
        let tail = &src[close + 1..];
        let name: String = tail
            .trim_start()
            .chars()
            .take_while(|character| is_ident_char(*character))
            .collect();
        at = close + 1;
        if name.starts_with("Tangent") {
            rows.push(normalize_schema(&format!("{name} {}", &src[open..=close])));
        }
    }
    rows.join("\n")
}

fn rust_struct_schema(src: &str) -> String {
    let src = strip_c_comments(src);
    let names = [
        "TabInfo",
        "SpaceInfo",
        "ProfileInfo",
        "SavedTabInfo",
        "PeekInfo",
        "ArchivedTabInfo",
        "ReadingListEntryInfo",
        "HistoryEntryInfo",
        "DownloadRowInfo",
        "ExtensionActionInfo",
        "PaletteSuggestionInfo",
    ];
    names
        .iter()
        .map(|name| {
            let needle = format!("pub struct {name}");
            let start = src
                .find(&needle)
                .unwrap_or_else(|| panic!("missing {needle}"));
            let open = src[start..]
                .find('{')
                .map(|value| start + value)
                .expect("Rust struct has no body");
            let close =
                matching_delimiter(&src, open, b'{', b'}').expect("unclosed Rust struct body");
            normalize_schema(&format!("{name} {}", &src[open..=close]))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn header_function_schema(header: &str) -> String {
    let src = strip_c_comments(header);
    src.split(';')
        .filter(|statement| statement.contains("tangent_gpui_") && statement.contains('('))
        .map(|statement| format!("{};", normalize_schema(statement)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn rust_function_schema(src: &str) -> String {
    let src = strip_c_comments(src);
    let mut rows = Vec::new();
    let mut at = 0;
    while let Some(relative) = src[at..].find("fn tangent_gpui_") {
        let start = at + relative;
        let open = src[start..]
            .find('(')
            .map(|value| start + value)
            .expect("Rust FFI function has no parameters");
        let close =
            matching_delimiter(&src, open, b'(', b')').expect("unclosed Rust FFI parameters");
        let suffix = &src[close + 1..];
        let end = suffix
            .find(['{', '='])
            .map(|value| close + 1 + value)
            .unwrap_or(close + 1);
        rows.push(normalize_schema(&src[start..end]));
        at = close + 1;
    }
    rows.join("\n")
}

fn assert_schema_hash(label: &str, schema: String, expected: u64) {
    let actual = fnv1a(&schema);
    assert_eq!(
        actual, expected,
        "{label} ABI schema drifted: actual hash = 0x{actual:016x}\n\
         Review the field/function names, order, and types below. ABI changes \
         are append-only; after a legitimate append, update the matching \
         golden hash and the runtime fingerprint on both sides.\n\n{schema}"
    );
}

#[test]
fn struct_field_names_order_and_types_are_frozen_on_both_sides() {
    assert_schema_hash(
        "C header structs",
        header_struct_schema(HEADER),
        EXPECTED_HEADER_STRUCT_SCHEMA_HASH,
    );
    assert_schema_hash(
        "Rust repr(C) structs",
        rust_struct_schema(LIB_RS),
        EXPECTED_RUST_STRUCT_SCHEMA_HASH,
    );
}

#[test]
fn function_parameter_names_order_and_types_are_frozen() {
    assert_schema_hash(
        "C header functions",
        header_function_schema(HEADER),
        EXPECTED_HEADER_FUNCTION_SCHEMA_HASH,
    );
    assert_schema_hash(
        "Rust exported functions",
        rust_function_schema(LIB_RS),
        EXPECTED_RUST_FUNCTION_SCHEMA_HASH,
    );
}

fn cpp_runtime_schema_hashes(src: &str) -> Vec<u64> {
    let marker = "kAbiSourceSchemaHashes[] =";
    let start = src.find(marker).expect("missing C++ ABI source hash array");
    let open = src[start..]
        .find('{')
        .map(|value| start + value)
        .expect("C++ ABI source hash array has no body");
    let close =
        matching_delimiter(src, open, b'{', b'}').expect("C++ ABI source hash array is unclosed");
    src[open + 1..close]
        .split(',')
        .filter_map(|value| {
            let value = value.trim().trim_end_matches("ull");
            (!value.is_empty()).then(|| {
                u64::from_str_radix(value.trim_start_matches("0x"), 16)
                    .expect("invalid C++ ABI source hash")
            })
        })
        .collect()
}

#[test]
fn runtime_fingerprint_source_hashes_track_all_reviewed_schemas() {
    let cpp_host = cpp_host();
    let actual = [
        fnv1a(&header_struct_schema(HEADER)),
        fnv1a(&rust_struct_schema(LIB_RS)),
        fnv1a(&header_function_schema(HEADER)),
        fnv1a(&rust_function_schema(LIB_RS)),
    ];
    assert_eq!(tangent_ui::ABI_SOURCE_SCHEMA_HASHES, actual);
    assert_eq!(cpp_runtime_schema_hashes(&cpp_host), actual);
}

#[test]
fn browser_loader_requires_and_enforces_the_abi_handshake() {
    let cpp_host = cpp_host();
    // A dylib without the fingerprint can still export the core entry points.
    // Making either handshake optional would let such an image interpret
    // current struct arrays with an obsolete stride before any schema check can
    // run.
    assert!(
        cpp_host.contains("TANGENT_GPUI_SYMBOL(version, /*is_required=*/true)"),
        "the browser loader must reject a dylib without the version handshake"
    );
    assert!(
        cpp_host.contains("TANGENT_GPUI_SYMBOL(abi_fingerprint, /*is_required=*/true)"),
        "the browser loader must reject a dylib without the ABI fingerprint"
    );
    assert!(
        cpp_host.contains("TANGENT_GPUI_SYMBOL(window_set_sealed_space, /*is_required=*/true)"),
        "the browser loader must reject a dylib that cannot install the committed incognito seal"
    );
    assert!(
        cpp_host.contains("if (!dylib_version || dylib_version != kExpectedVersion) {")
            && cpp_host.contains("GPUI bridge version mismatch")
            && cpp_host.contains("refusing to bridge."),
        "a stale version must fail closed rather than merely log and initialize"
    );
}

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

#[test]
fn release_dylib_exports_every_exact_unmangled_symbol() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dylib = manifest.join("target/release/libtangent_ui.dylib");
    assert!(
        dylib.is_file(),
        "missing release dylib at {}. Build the artifact under test first: \
         ./scripts/build-ui.sh",
        dylib.display()
    );

    // A stale artifact can preserve yesterday's good export after today's
    // `#[no_mangle]` removal. Timestamp freshness is part of the receipt:
    // this test reports only on bytes built from the current FFI source.
    let dylib_mtime = dylib
        .metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let source_mtime = manifest
        .join("src/lib.rs")
        .metadata()
        .and_then(|metadata| metadata.modified())
        .expect("read src/lib.rs mtime");
    assert!(
        dylib_mtime >= source_mtime,
        "{} is older than src/lib.rs. Rebuild it with ./scripts/build-ui.sh",
        dylib.display()
    );

    let output = Command::new("nm")
        .args(["-gjU"])
        .arg(&dylib)
        .output()
        .expect("run nm on release dylib");
    assert!(
        output.status.success(),
        "nm failed for {}: {}",
        dylib.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let exported: BTreeSet<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|symbol| symbol.strip_prefix('_'))
        .filter(|symbol| symbol.starts_with("tangent_gpui_"))
        .map(str::to_owned)
        .collect();
    let declared = header_declared_fns(HEADER);

    assert_eq!(
        exported, declared,
        "the built release dylib's exact unmangled tangent_gpui_* exports \
         differ from the C header. A source-level function-name parser cannot \
         prove this contract; restore #[no_mangle] and extern \"C\", rebuild, \
         and inspect the nm diff above"
    );
}

/// Pin one struct's layout. Any failure means the C header and the Rust type
/// no longer agree — fix BOTH together. Remember the append-only ABI rule:
/// new fields go LAST, so existing offsets never change; an append updates
/// only the size constant here plus the header struct and its layout comment.
macro_rules! assert_layout {
    (
        $ty:ty { size: $size:expr_2021, align: $align:expr_2021,
                 offsets: { $($field:ident: $offset:expr_2021),+ $(,)? } }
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
        ArchivedTabInfo, DownloadRowInfo, ExtensionActionInfo, HistoryEntryInfo,
        PaletteSuggestionInfo, PeekInfo, ProfileInfo, ReadingListEntryInfo, SavedTabInfo,
        SpaceInfo, TabInfo,
    };

    // header: TangentTabInfo
    assert_layout!(TabInfo {
        size: 96, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_url: 32, favicon_png: 40,
            favicon_png_len: 48, is_pinned: 56, is_loading: 57, is_audible: 58,
            is_muted: 59, split_group: 60, is_reader: 64, space_id: 65,
            profile_key: 88,
        }
    });

    // header: TangentSpaceInfo
    assert_layout!(SpaceInfo {
        size: 72, align: 8,
        offsets: {
            id: 0, name: 16, icon: 24, profile_id: 32, profile_name: 40,
            seed_colors: 48, grain: 60, appearance: 64, translucency: 68,
        }
    });

    // header: TangentProfileInfo
    assert_layout!(ProfileInfo {
        size: 16, align: 8,
        offsets: { key: 0, name: 8 }
    });

    // header: TangentSavedTabInfo
    assert_layout!(SavedTabInfo {
        size: 136, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_png: 32, favicon_png_len: 40,
            space_id: 48, tab_id: 64, is_favorite: 80,
            favorite_index: 84, is_folder: 88, depth: 89, icon: 96,
            profile_key: 104, has_peek: 112, peek_is_loading: 113,
            peek_favicon_png: 120, peek_favicon_png_len: 128,
        }
    });

    // header: TangentPeekInfo
    assert_layout!(PeekInfo {
        size: 88, align: 8,
        offsets: {
            generation: 0, anchor_tab_id: 8, peek_tab_id: 24,
            profile_key: 40, title: 48, url: 56, favicon_png: 64,
            favicon_png_len: 72, is_loading: 80,
            is_audible: 81, is_muted: 82,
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

/// Every `#[repr(C)]` struct in lib.rs, discovered from the source rather than
/// listed by hand.
fn repr_c_struct_names(src: &str) -> BTreeSet<String> {
    let src = strip_c_comments(src);
    let lines: Vec<&str> = src.lines().collect();
    let mut names = BTreeSet::new();
    for (index, line) in lines.iter().enumerate() {
        if !line.contains("#[repr(C)]") {
            continue;
        }
        // Skip any intervening attributes (`#[derive(..)]`) to the item itself.
        for ahead in lines.iter().skip(index + 1).take(6) {
            if ahead.contains("pub enum ") {
                break;
            }
            if let Some(rest) = ahead.split("pub struct ").nth(1) {
                let name: String = rest.chars().take_while(|c| is_ident_char(*c)).collect();
                assert!(!name.is_empty(), "unparsed #[repr(C)] struct near {ahead:?}");
                names.insert(name);
                break;
            }
        }
    }
    names
}

/// A twelfth `#[repr(C)]` struct must not be able to cross the FFI unfrozen.
///
/// Every other assertion in this file is keyed BY NAME off a hand-maintained
/// list -- `rust_struct_schema`'s `names`, and the `assert_layout!` calls in
/// `repr_c_struct_layouts_are_frozen`. A struct absent from those lists is not
/// caught by them; it is simply not looked at. It would ship with no layout
/// freeze and no schema hash, and the runtime fingerprint would not move.
///
/// This is the exhaustiveness those lists cannot state about themselves.
#[test]
fn every_repr_c_struct_is_layout_frozen_and_schema_hashed() {
    let frozen: BTreeSet<String> = [
        "ArchivedTabInfo",
        "DownloadRowInfo",
        "ExtensionActionInfo",
        "HistoryEntryInfo",
        "PaletteSuggestionInfo",
        "PeekInfo",
        "ProfileInfo",
        "ReadingListEntryInfo",
        "SavedTabInfo",
        "SpaceInfo",
        "TabInfo",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    assert_eq!(
        repr_c_struct_names(LIB_RS),
        frozen,
        "a #[repr(C)] struct was added or removed. Every one must ALSO be added \
         to `rust_struct_schema`'s name list, to `header_struct_schema`'s header \
         counterpart, and to an `assert_layout!` in \
         `repr_c_struct_layouts_are_frozen` -- then regenerate the golden hashes."
    );
}
