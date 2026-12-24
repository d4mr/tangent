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
const BACKDROP_H: &str = include_str!("../../tangent-chromium/browser/ui/views/tangent_backdrop_luminance.h");
const COMMANDS_RS: &str = include_str!("../src/commands.rs");
const SPACE_FTUX_RS: &str = include_str!("../src/frame/space_ftux.rs");

const EXPECTED_HEADER_STRUCT_SCHEMA_HASH: u64 = 0x750e_9fda_33db_3c6e;
const EXPECTED_RUST_STRUCT_SCHEMA_HASH: u64 = 0x2d3e_f324_ffba_a933;
const EXPECTED_HEADER_FUNCTION_SCHEMA_HASH: u64 = 0xfb14_c15d_97d8_3cff;
const EXPECTED_RUST_FUNCTION_SCHEMA_HASH: u64 = 0xa974_4c92_23a4_0f24;

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The C++ bridge: the loader .mm, the header that shares its function-pointer
/// table, and the other translation units that call it.
fn cpp_host() -> String {
    let views =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tangent-chromium/browser/ui/views");
    [
        "tangent_browser_view_mac.mm",
        "tangent_gpui_bridge_mac_internal.h",
        "tangent_browser_view_mac_push.mm",
        "tangent_browser_view_mac_window.mm",
        "tangent_gpui_host_views_mac.mm",
    ]
    .iter()
    .map(|name| {
        std::fs::read_to_string(views.join(name))
            .unwrap_or_else(|error| panic!("failed to read the C++ bridge {name}: {error}"))
    })
    .collect::<Vec<_>>()
    .join("\n")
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
        "PaneLayoutInfo",
        "PageLayoutInfo",
        "ProfileInfo",
        "SavedTabInfo",
        "PeekInfo",
        "ReadingListEntryInfo",
        "HistoryEntryInfo",
        "DownloadRowInfo",
        "MediaPictureInfo",
        "ExtensionActionInfo",
        "InstalledExtensionInfo",
        "SitePermissionInfo",
        "SiteControlsInfo",
        "PaletteSuggestionInfo",
        "SurfaceItemInfo",
        "SurfaceInfo",
        "CommandBindingInfo",
        "FrameTickResult",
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

/// A surface constant's value: `2u`, `0xFu`, `(1u << 3)`, `1 << 3`, `5`.
fn surface_constant_value(expr: &str) -> u32 {
    let expr = expr.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let literal = |text: &str| -> u32 {
        let text = text.trim().trim_end_matches('u');
        match text.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => text.parse(),
        }
        .unwrap_or_else(|_| panic!("unparsed surface constant literal {text:?}"))
    };
    match expr.split_once("<<") {
        Some((base, shift)) => literal(base) << literal(shift),
        None => literal(expr),
    }
}

/// `TANGENT_SURFACE_*` defines in the header, by name without `TANGENT_`.
fn header_surface_constants(header: &str) -> std::collections::BTreeMap<String, u32> {
    strip_c_comments(header)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("#define TANGENT_SURFACE_"))
        .map(|rest| {
            let (name, value) = rest.split_once(char::is_whitespace).expect("define has a value");
            (format!("SURFACE_{name}"), surface_constant_value(value))
        })
        .collect()
}

/// `const SURFACE_*: u32` items in lib.rs.
fn rust_surface_constants(src: &str) -> std::collections::BTreeMap<String, u32> {
    src.lines()
        .filter_map(|line| line.trim().strip_prefix("const SURFACE_"))
        .map(|rest| {
            let (name, value) = rest.split_once(": u32 =").expect("surface const is a u32");
            (format!("SURFACE_{name}"), surface_constant_value(value.trim_end_matches(';')))
        })
        .collect()
}

/// The surface kinds, item kinds and flags have no struct layout to freeze:
/// a value changed on one side only reads a row as the wrong kind. Every
/// header define must exist in lib.rs with the same value, and vice versa.
#[test]
fn surface_constants_agree_across_the_boundary() {
    let header = header_surface_constants(HEADER);
    let rust = rust_surface_constants(LIB_RS);
    assert!(header.len() >= 20, "parsed only {} header surface constants", header.len());
    assert_eq!(header, rust);
}

/// A fresh profile's first space (seeded by the host) and a drafted space
/// (seeded here) start at the same Glass.
#[test]
fn default_translucency_agrees_across_the_boundary() {
    let header = strip_c_comments(HEADER);
    let host: f32 = header
        .lines()
        .find_map(|line| line.trim().strip_prefix("#define TANGENT_DEFAULT_TRANSLUCENCY"))
        .expect("the header defines the default translucency")
        .trim()
        .trim_end_matches('f')
        .parse()
        .expect("the default translucency is a float literal");
    let draft: f32 = SPACE_FTUX_RS
        .lines()
        .find_map(|line| line.trim().strip_prefix("const DRAFT_DEFAULT_TRANSLUCENCY: f32 ="))
        .expect("the draft has a default translucency")
        .trim()
        .trim_end_matches(';')
        .parse()
        .expect("the draft's default translucency is a float literal");
    assert_eq!(host, draft);
}

/// The desktop behind the window is blurred by the host as much as the page
/// behind a card is by the kit.
#[test]
fn the_backdrops_blur_is_the_cards() {
    let header = strip_c_comments(BACKDROP_H);
    let number = |name: &str| -> f32 {
        let (_, rest) = header.split_once(&format!("{name} = ")).expect("the header names the blur");
        rest.split_once(';').unwrap().0.trim_end_matches('f').parse().expect("a float literal")
    };
    assert_eq!(number("kDarkBackdropBlur"), secant_kit::chrome::frame_blur(true));
    assert_eq!(number("kLightBackdropBlur"), secant_kit::chrome::frame_blur(false));
}

/// The command table's ids, modifier bits and menus: the host
/// installs menu items and dispatches by these numbers, and its static_asserts
/// pin the IDC values against Chromium. Every header define must exist in
/// commands.rs with the same value, and vice versa.
#[test]
fn command_constants_agree_across_the_boundary() {
    let header: std::collections::BTreeMap<String, u32> = strip_c_comments(HEADER)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("#define TANGENT_COMMAND_"))
        .map(|rest| {
            let (name, value) = rest.split_once(char::is_whitespace).expect("define has a value");
            (format!("COMMAND_{name}"), surface_constant_value(value))
        })
        .collect();
    let rust: std::collections::BTreeMap<String, u32> = COMMANDS_RS
        .lines()
        .filter_map(|line| line.trim().strip_prefix("const COMMAND_"))
        .map(|rest| {
            let (name, value) = rest.split_once(':').expect("command const has a type");
            let value = value.split_once('=').expect("command const has a value").1;
            (format!("COMMAND_{name}"), surface_constant_value(value.trim().trim_end_matches(';')))
        })
        .collect();
    assert!(header.len() >= 30, "parsed only {} header command constants", header.len());
    assert_eq!(header, rust);
}

/// A download row's state and action bits: a value moved on one side
/// only would draw Pause on a paused download, or a control the host
/// refuses. Every header define must exist in lib.rs with the same value,
/// and vice versa.
#[test]
fn download_constants_agree_across_the_boundary() {
    let header: std::collections::BTreeMap<String, u32> = strip_c_comments(HEADER)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("#define TANGENT_DOWNLOAD_"))
        .map(|rest| {
            let (name, value) = rest.split_once(char::is_whitespace).expect("define has a value");
            (format!("DOWNLOAD_{name}"), surface_constant_value(value))
        })
        .collect();
    let rust: std::collections::BTreeMap<String, u32> = LIB_RS
        .lines()
        .filter_map(|line| line.trim().strip_prefix("const DOWNLOAD_"))
        .map(|rest| {
            let (name, value) = rest.split_once(':').expect("download const has a type");
            let value = value.split_once('=').expect("download const has a value").1;
            (format!("DOWNLOAD_{name}"), surface_constant_value(value.trim().trim_end_matches(';')))
        })
        .collect();
    assert_eq!(header.len(), 10, "parsed {} header download constants", header.len());
    assert_eq!(header, rust);
}

#[test]
fn surface_constant_parser_reads_every_spelling() {
    assert_eq!(surface_constant_value("2u"), 2);
    assert_eq!(surface_constant_value("0xFu"), 15);
    assert_eq!(surface_constant_value("(1u << 3)"), 8);
    assert_eq!(surface_constant_value("1 << 6"), 64);
    assert_eq!(surface_constant_value("0xF"), 15);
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

/// The names in the header's `TANGENT_GPUI_FOR_EACH_ENTRY_POINT(X)` list.
fn header_entry_point_list(header: &str) -> Vec<String> {
    let src = strip_c_comments(header);
    let marker = "#define TANGENT_GPUI_FOR_EACH_ENTRY_POINT(X)";
    let start = src
        .find(marker)
        .expect("missing TANGENT_GPUI_FOR_EACH_ENTRY_POINT")
        + marker.len();
    let mut names = Vec::new();
    // The rest of the #define line is its continuation backslash.
    for line in src[start..].lines().skip(1) {
        let line = line.trim();
        let Some(item) = line.strip_prefix("X(") else {
            break;
        };
        let name: String = item.chars().take_while(|c| is_ident_char(*c)).collect();
        names.push(name);
        if !line.ends_with('\\') {
            break;
        }
    }
    names
}

#[test]
fn browser_loader_requires_and_enforces_the_abi_handshake() {
    let cpp_host = cpp_host();
    // The loader's function table and its required-symbol list are both
    // expanded from the header's one entry-point list, which must name every
    // declared entry point exactly once.
    let list = header_entry_point_list(HEADER);
    let listed: BTreeSet<String> = list.iter().cloned().collect();
    assert_eq!(list.len(), listed.len(), "an entry point is listed twice");
    let declared: BTreeSet<String> = header_declared_fns(HEADER)
        .into_iter()
        .map(|name| name.trim_start_matches("tangent_gpui_").to_string())
        .collect();
    assert!(
        !listed.is_empty(),
        "parsed zero entry points from the header list"
    );
    assert_eq!(
        listed, declared,
        "TANGENT_GPUI_FOR_EACH_ENTRY_POINT must list every declared tangent_gpui_* function"
    );
    assert!(
        cpp_host.contains("TANGENT_GPUI_FOR_EACH_ENTRY_POINT(TANGENT_GPUI_API_MEMBER)")
            && cpp_host.contains("TANGENT_GPUI_FOR_EACH_ENTRY_POINT(TANGENT_GPUI_SYMBOL)"),
        "the loader must build both TangentGpuiApi and kApiSymbols from the header list"
    );
    // A dylib without the fingerprint can still export the core entry points.
    // Making either handshake optional would let such an image interpret
    // current struct arrays with an obsolete stride before any schema check can
    // run.
    assert!(
        ["version", "abi_fingerprint", "window_seal_to_space"]
            .iter()
            .all(|name| listed.contains(*name)),
        "the exact-version loader must resolve both handshake symbols and every state push"
    );
    assert!(
        !cpp_host.contains("is_required")
            && !cpp_host.contains("bool required")
            && !cpp_host.contains("missing optional symbol")
            && cpp_host.contains("if (!all_symbols_resolved) {")
            && cpp_host.contains("GPUI bridge missing required symbol:"),
        "every symbol must be required; an optional-symbol path can bridge an incomplete ABI"
    );
    assert!(
        cpp_host.contains("if (!dylib_version || dylib_version != kExpectedVersion) {")
            && cpp_host.contains("GPUI bridge version mismatch")
            && cpp_host.contains("refusing to bridge."),
        "a stale version must fail closed rather than merely log and initialize"
    );
}

/// The quoted literal following `marker` in `src` (text up to the next `"`).
fn quoted_literal_after<'a>(src: &'a str, marker: &str) -> &'a str {
    let start = src
        .find(marker)
        .unwrap_or_else(|| panic!("missing {marker:?}"))
        + marker.len();
    let end = src[start..]
        .find('"')
        .unwrap_or_else(|| panic!("unterminated literal after {marker:?}"));
    &src[start..start + end]
}

/// The handshake compares the dylib's `tangent_gpui_version()` string against
/// the loader's `kExpectedVersion`, and both are bare literals: bumping one
/// without the other makes every load fail closed (or, worse, lets a
/// deliberate bump ship unenforced). Pin the two source literals to each
/// other so the pair can only move together.
#[test]
fn rust_version_literal_matches_the_cpp_expected_version() {
    // lib.rs: `static VERSION: &[u8] = b"0.12.0\0";` — strip the explicit
    // NUL escape, which is C-string plumbing rather than version.
    let rust_version =
        quoted_literal_after(LIB_RS, "static VERSION: &[u8] = b\"").trim_end_matches("\\0");
    // tangent_browser_view_mac.mm:
    // `constexpr std::string_view kExpectedVersion = "0.12.0";`
    let cpp_host = cpp_host();
    let cpp_version = quoted_literal_after(&cpp_host, "kExpectedVersion = \"");

    assert!(
        !rust_version.is_empty() && rust_version.chars().all(|c| c.is_ascii_digit() || c == '.'),
        "parsed a non-version Rust literal: {rust_version:?}"
    );
    assert_eq!(
        rust_version, cpp_version,
        "tangent_gpui_version's literal (lib.rs) and kExpectedVersion \
         (tangent_browser_view_mac.mm) have drifted; bump them together"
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
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("target"));
    let dylib = target.join("release/libtangent_ui.dylib");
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
        CommandBindingInfo, DownloadRowInfo, ExtensionActionInfo, FrameTickResult, HistoryEntryInfo,
        InstalledExtensionInfo, MediaPictureInfo, PaletteSuggestionInfo,
        PageLayoutInfo, PaneLayoutInfo, PeekInfo,
        ProfileInfo, ReadingListEntryInfo, SavedTabInfo, SiteControlsInfo, SitePermissionInfo,
        SpaceInfo, SurfaceInfo, SurfaceItemInfo,
        TabInfo,
    };

    // header: TangentTabInfo
    assert_layout!(TabInfo {
        size: 96, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_png: 32, favicon_png_len: 40,
            is_loading: 48, is_audible: 49, is_muted: 50,
            split_group: 52, space_id: 56, profile_key: 72, capture_flags: 80,
            can_go_back: 81, can_go_forward: 82, security_level: 83, url_bar_color: 84,
            split_stacked: 88,
        }
    });

    // header: TangentSpaceInfo
    assert_layout!(SpaceInfo {
        size: 72, align: 8,
        offsets: {
            id: 0, name: 16, icon: 24, profile_id: 32,
            seed_colors: 40, grain: 52, appearance: 56, translucency: 60, host_bound: 64,
        }
    });

    // header: TangentPaneLayout
    assert_layout!(PaneLayoutInfo {
        size: 40, align: 4,
        offsets: {
            page_x: 0, page_y: 4, page_w: 8, page_h: 12,
            devtools_x: 16, devtools_y: 20, devtools_w: 24, devtools_h: 28,
            page_corners: 32, devtools_corners: 36,
        }
    });

    // header: TangentPageLayout
    assert_layout!(PageLayoutInfo {
        size: 180, align: 4,
        offsets: {
            island_x: 0, island_y: 4, island_w: 8, island_h: 12,
            corner_radius: 16, panes: 20,
        }
    });

    // header: TangentProfileInfo
    assert_layout!(ProfileInfo {
        size: 16, align: 8,
        offsets: { key: 0, name: 8 }
    });

    // header: TangentSavedTabInfo
    assert_layout!(SavedTabInfo {
        size: 144, align: 8,
        offsets: {
            id: 0, title: 16, url: 24, favicon_png: 32, favicon_png_len: 40,
            space_id: 48, tab_id: 64, is_favorite: 80,
            favorite_index: 84, is_folder: 88, depth: 89, icon: 96,
            profile_key: 104, has_peek: 112, peek_is_loading: 113,
            peek_favicon_png: 120, peek_favicon_png_len: 128,
            split_layout: 136, folder_open: 137,
        }
    });

    // header: TangentPeekInfo
    assert_layout!(PeekInfo {
        size: 136, align: 8,
        offsets: {
            generation: 0, anchor_tab_id: 8, peek_tab_id: 24,
            profile_key: 40, title: 48, url: 56, favicon_png: 64,
            favicon_png_len: 72, is_loading: 80,
            is_audible: 81, is_muted: 82,
            can_go_back: 83, can_go_forward: 84, has_origin: 85,
            origin_x: 88, origin_y: 92,
            origin_width: 96, origin_height: 100,
            is_opening: 104, strip_color_rgba: 108,
            origin_snapshot_png: 112, origin_snapshot_png_len: 120,
            security_level: 128,
        }
    });

    // header: TangentReadingListEntryInfo
    assert_layout!(ReadingListEntryInfo {
        size: 24, align: 8,
        offsets: { url: 0, title: 8, is_read: 16 }
    });

    // header: TangentHistoryEntryInfo
    assert_layout!(HistoryEntryInfo {
        size: 48, align: 8,
        offsets: {
            url: 0, title: 8, host: 16, visit_time_unix_sec: 24,
            archived_id: 32, archived_unix_sec: 40,
        }
    });

    // header: TangentDownloadRowInfo
    assert_layout!(DownloadRowInfo {
        size: 80, align: 8,
        offsets: {
            filename: 0, kind: 8, host: 16, time_unix_sec: 24,
            id: 32, icon_png: 40, icon_png_len: 48, received_bytes: 56,
            total_bytes: 64, state: 72, actions: 73,
        }
    });

    // header: TangentMediaPictureInfo
    assert_layout!(MediaPictureInfo {
        size: 24, align: 8,
        offsets: { id: 0, png: 8, png_len: 16 }
    });

    // header: TangentExtensionActionInfo
    assert_layout!(ExtensionActionInfo {
        size: 48, align: 8,
        offsets: {
            id: 0, title: 8, icon_png: 16, icon_png_len: 24, badge: 32,
            pinned: 40,
        }
    });

    // header: TangentInstalledExtensionInfo
    assert_layout!(InstalledExtensionInfo {
        size: 56, align: 8,
        offsets: {
            id: 0, name: 8, version: 16, description: 24,
            icon_png: 32, icon_png_len: 40, flags: 48,
        }
    });

    // header: TangentSitePermissionInfo
    assert_layout!(SitePermissionInfo {
        size: 24, align: 8,
        offsets: { kind: 0, flags: 4, title: 8, state: 16 }
    });

    // header: TangentSiteControlsInfo
    assert_layout!(SiteControlsInfo {
        size: 48, align: 8,
        offsets: {
            generation: 0, site: 8, permissions: 16, permission_count: 24,
            cookie_sites_allowed: 32, security_level: 36, cookies: 37,
            cookies_enforced: 38, engine_remembered: 39, engine_switchable: 40,
        }
    });

    // header: TangentPaletteSuggestion
    assert_layout!(PaletteSuggestionInfo {
        size: 24, align: 8,
        offsets: { title: 0, url: 8, kind: 16 }
    });

    // header: TangentSurfaceItem
    assert_layout!(SurfaceItemInfo {
        size: 40, align: 8,
        offsets: { kind: 0, flags: 4, key: 8, text: 16, png: 24, png_len: 32 }
    });

    // header: TangentSurfaceInfo
    assert_layout!(SurfaceInfo {
        size: 96, align: 8,
        offsets: {
            id: 0, pane: 8, kind: 12, flags: 16, origin: 24,
            secondary_origin: 32, title: 40, primary_label: 48,
            secondary_label: 56, items: 64, item_count: 72,
            icon_png: 80, icon_png_len: 88,
        }
    });

    // header: TangentCommandBindingInfo
    assert_layout!(CommandBindingInfo {
        size: 16, align: 8,
        offsets: { command: 0, key_code: 4, modifiers: 6, menu: 7, title: 8 }
    });

    // header: TangentFrameTickResult
    assert_layout!(FrameTickResult {
        size: 8, align: 4,
        offsets: { alive: 0, mutated_ca: 1, wants_next_vsync: 2, wake_in_ms: 4 }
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
                assert!(
                    !name.is_empty(),
                    "unparsed #[repr(C)] struct near {ahead:?}"
                );
                names.insert(name);
                break;
            }
        }
    }
    names
}

/// An additional `#[repr(C)]` struct must not be able to cross the FFI unfrozen.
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
        "CommandBindingInfo",
        "DownloadRowInfo",
        "ExtensionActionInfo",
        "FrameTickResult",
        "HistoryEntryInfo",
        "InstalledExtensionInfo",
        "MediaPictureInfo",
        "PageLayoutInfo",
        "PaletteSuggestionInfo",
        "PaneLayoutInfo",
        "PeekInfo",
        "ProfileInfo",
        "ReadingListEntryInfo",
        "SavedTabInfo",
        "SiteControlsInfo",
        "SitePermissionInfo",
        "SpaceInfo",
        "SurfaceInfo",
        "SurfaceItemInfo",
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

/// Reaching the dylib through `g_api` requires first establishing that the
/// bridge LOADED.
///
/// After a successful handshake the dylib matched an exact version string AND
/// an exact ABI fingerprint, so every symbol is present. A dylib that FAILS the
/// handshake zeroes `g_api` and closes the image while the browser carries on
/// with the stock BrowserView, so a call through `g_api` then is a null
/// function-pointer call, not a silent no-op.
///
/// Per-WINDOW entry points are safe implicitly: a non-zero window handle can
/// only exist after a successful load. Process-global ones have no handle, so
/// they must ask `GpuiBridgeReady()`. No runtime test covers a rejected load;
/// this gate does.
#[test]
fn every_process_global_ffi_call_guards_on_bridge_readiness() {
    let src = strip_c_comments(&cpp_host());
    let mut offenders: BTreeSet<String> = BTreeSet::new();
    let mut cursor = 0usize;
    while let Some(found) = src[cursor..].find("g_api.") {
        let at = cursor + found;
        cursor = at + "g_api.".len();
        // Everything since the previous top-level definition closed: this
        // call's enclosing function header plus the body preceding the call.
        let start = src[..at].rfind("\n}").map(|index| index + 1).unwrap_or(0);
        let preceding = &src[start..at];
        // The loader itself performs the handshake it would otherwise be
        // asked to have already passed.
        if preceding.contains("dlsym") || preceding.contains("kApiSymbols") {
            continue;
        }
        // A window handle stands in for a successful load.
        if preceding.contains("handle") || preceding.contains("GpuiBridgeReady") {
            continue;
        }
        let call: String = src[at + "g_api.".len()..]
            .chars()
            .take_while(|c| is_ident_char(*c))
            .collect();
        offenders.insert(call);
    }
    assert!(
        offenders.is_empty(),
        "these g_api calls have neither a window handle nor a GpuiBridgeReady() \
         guard, so a rejected dylib makes them null function-pointer calls: {offenders:?}"
    );
}
