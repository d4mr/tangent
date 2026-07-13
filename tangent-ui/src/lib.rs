//! Tangent's browser chrome: the C FFI surface.
//!
//!
//! The event JSON contract is documented in include/tangent_gpui.h.
//!
//! Safety contract for every `unsafe extern "C" fn` here (in lieu of
//! per-function `# Safety` sections): call on the host UI thread only;
//! pointers must satisfy the C header contract (valid NUL-terminated strings,
//! `count`-sized arrays, 16-byte UUID buffers, and window handles previously
//! returned by `tangent_gpui_create_window` and not yet destroyed).
#![allow(clippy::missing_safety_doc)]

use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};

pub mod components;
pub mod embedded_platform;
pub mod embedded_window;
pub mod ffi;
pub mod frame;
pub mod icons;
pub mod state;
pub mod theme;

use ffi::{bytes_to_uuid, c_str_to_string};
use frame::TangentWindowHandle;
use state::{
    ArchivedTab, BROWSER, BoostEditor, ContentBoundsCallback, DownloadStatus, EventCallback,
    ExtensionAction, PaletteMode, PaletteSuggestion, PaletteSuggestionKind, SavedTab, Space, Tab,
};
use theme::{Appearance, SpaceTheme, hsla_from_rgba_u32};

// =============================================================================
// FFI panic firewall
// =============================================================================
//
// A Rust panic that unwinds across an `extern "C"` boundary aborts the whole
// process (`panic_cannot_unwind`). The host (Chromium) calls into us on every
// frame; one bad frame must never kill the browser. Every exported function
// runs its body inside [`ffi_guard`], which catches the unwind, logs it, and
// returns a safe default. A process-wide panic hook (installed once, lazily,
// from the first guarded call) captures the payload, location, and a full
// backtrace to a log file before the guard swallows the unwind.

/// Ensures the panic hook is installed exactly once, no matter which FFI entry
/// point the host happens to call first.
static PANIC_HOOK_ONCE: std::sync::Once = std::sync::Once::new();

/// Where panic diagnostics are appended (best-effort; IO errors ignored):
/// `~/Library/Logs/tangent_ui_panic.log`, resolved from `$HOME` at runtime.
fn panic_log_path() -> std::path::PathBuf {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    home.unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
        .join("Library/Logs/tangent_ui_panic.log")
}

/// Append a line to the panic log. Best-effort: any IO error is dropped so the
/// firewall itself can never panic or fail.
fn append_panic_log(msg: &str) {
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(panic_log_path())
    {
        let _ = writeln!(file, "{msg}");
    }
}

/// Install a process-wide panic hook that records the payload, source location,
/// and a forced backtrace (works even without `RUST_BACKTRACE`) to the panic
/// log, then chains to whatever hook was previously installed. Idempotent.
fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = info.payload();
            let message = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown location>".to_string());
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let backtrace = std::backtrace::Backtrace::force_capture();
            append_panic_log(&format!(
                "\n=== tangent-ui panic @ {ts}ms (unix) ===\n\
                 location: {location}\n\
                 payload:  {message}\n\
                 backtrace:\n{backtrace}"
            ));
            // Chain to the previous hook (e.g. the default one).
            prev(info);
        }));
    });
}

/// Run `f` behind a panic firewall. If `f` unwinds, log that the panic was
/// caught in `name` and return `default()` instead of letting the unwind cross
/// the `extern "C"` boundary (which would abort the process). Also guarantees
/// the panic hook is installed before `f` runs.
fn ffi_guard<R>(name: &'static str, default: impl FnOnce() -> R, f: impl FnOnce() -> R) -> R {
    install_panic_hook();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            append_panic_log(&format!("FFI panic caught in {name}"));
            default()
        }
    }
}

/// Tab information passed from the host. Tabs are global; whether a tab is
/// active is per-window (`tangent_gpui_window_set_active_tab`).
#[repr(C)]
pub struct TabInfo {
    /// Tab ID (UUID as 16 bytes)
    pub id: [u8; 16],
    /// Tab title (null-terminated UTF-8)
    pub title: *const c_char,
    /// Tab URL (null-terminated UTF-8)
    pub url: *const c_char,
    /// Favicon URL (null-terminated UTF-8, may be null)
    pub favicon_url: *const c_char,
    /// Favicon PNG bytes (may be null). Owned by the host only for the
    /// duration of the call — Rust copies before returning.
    pub favicon_png: *const u8,
    /// Length of `favicon_png` in bytes (0 when null).
    pub favicon_png_len: usize,
    /// Whether the tab is pinned
    pub is_pinned: bool,
    /// Whether the tab's WebContents is currently loading.
    pub is_loading: bool,
    /// Whether the tab is currently producing audible sound.
    pub is_audible: bool,
    /// Whether the tab's audio is muted.
    pub is_muted: bool,
    /// Non-zero split group id: two tabs in the same side-by-side split carry
    /// the same value so the sidebar renders them as a grouped pair. 0 = the
    /// tab is not in any split. Appended last (natural alignment) to match the
    /// host's FFITabInfo.
    pub split_group: u32,
    /// True when the tab is showing the distilled reader view
    /// (chrome-distiller:// URL). Drives the URL-strip reader toggle's active
    /// state. Appended last, after split_group (natural alignment).
    pub is_reader: bool,
}

/// Space (workspace) information passed from the host. Every space is pinned
/// to a Chrome profile; switching a space's profile is a host-side operation
/// that re-pushes the space list.
#[repr(C)]
pub struct SpaceInfo {
    /// Space ID (UUID as 16 bytes)
    pub id: [u8; 16],
    /// Space name (null-terminated UTF-8)
    pub name: *const c_char,
    /// Space icon/emoji (null-terminated UTF-8)
    pub icon: *const c_char,
    /// Chrome profile directory key (null-terminated UTF-8, e.g. "Profile 1")
    pub profile_id: *const c_char,
    /// Human-readable profile name (null-terminated UTF-8)
    pub profile_name: *const c_char,
    /// Up to 4 seed colors packed as `0xRRGGBBAA`. `0` = unset. All-unset (or
    /// a leading unset) falls back to `SpaceTheme::default_dark`.
    pub seed_colors: [u32; 4],
    /// Grain (film-noise) amount, 0..=1.
    pub grain: f32,
    /// Resolved appearance: 0 = dark, 1 = light.
    pub appearance: u8,
}

/// A saved tab belonging to a space's SavedTabGroup. Pushed as a bitmap
/// favicon, mirroring [`TabInfo`].
#[repr(C)]
pub struct SavedTabInfo {
    /// Saved-tab UUID (the SavedTabGroupTab `saved_tab_guid` bytes)
    pub id: [u8; 16],
    /// Title (null-terminated UTF-8)
    pub title: *const c_char,
    /// URL (null-terminated UTF-8)
    pub url: *const c_char,
    /// Favicon PNG bytes (may be null); copied during the call.
    pub favicon_png: *const u8,
    /// Length of `favicon_png` in bytes (0 when null).
    pub favicon_png_len: usize,
    /// The owning space's UUID (16 bytes); the sidebar shows the active one's.
    pub space_id: [u8; 16],
    /// A live WebContents currently materializes this saved tab.
    pub is_loaded: bool,
    /// The materialization is the window's current active tab.
    pub is_active: bool,
}

#[repr(C)]
pub struct ArchivedTabInfo {
    pub title: *const c_char,
    pub url: *const c_char,
    pub favicon_png: *const u8,
    pub favicon_png_len: usize,
}

/// A Reading List entry from the host. Matches the C++ `FFIReadingListEntry`:
/// two char*, a bool, then an int64 — natural alignment, NOT packed.
#[repr(C)]
pub struct ReadingListEntryInfo {
    pub url: *const c_char,
    pub title: *const c_char,
    pub is_read: bool,
    pub added_time_unix_sec: i64,
}

/// A Note from the host. Matches the C++ `FFINote`: three char* (id uuid string,
/// title, body) then an int64 — natural alignment, NOT packed.
#[repr(C)]
pub struct NoteInfo {
    pub id: *const c_char,
    pub title: *const c_char,
    pub body: *const c_char,
    pub updated_time_unix_sec: i64,
}

/// A History entry from the host. Matches the C++ `FFIHistoryEntry`: three
/// char* (url, title, host) then an int64 — natural alignment, NOT packed.
#[repr(C)]
pub struct HistoryEntryInfo {
    pub url: *const c_char,
    pub title: *const c_char,
    pub host: *const c_char,
    pub visit_time_unix_sec: i64,
}

/// One Downloads-library row from the host. Field order and natural alignment
/// MUST match the C++ `FFIDownloadRow` (four pointers, an i64, then a u32; NOT
/// packed). Strings are only valid during the call — copy.
#[repr(C)]
pub struct DownloadRowInfo {
    pub filename: *const c_char,
    pub kind: *const c_char,
    pub host: *const c_char,
    pub path: *const c_char,
    pub time_unix_sec: i64,
    pub id: u32,
    /// 32px PNG of the file-type icon (null/0 when the host has none).
    /// Appended LAST (ABI evolution rule); bytes only valid during the call.
    pub icon_png: *const u8,
    pub icon_png_len: usize,
}

/// One Boosts-library row from the host. Matches the C++ `FFIBoostRow`
/// (pointer, bool, pointer — natural alignment, NOT packed).
#[repr(C)]
pub struct BoostRowInfo {
    pub origin: *const c_char,
    pub enabled: bool,
    pub css_preview: *const c_char,
}

/// An extension toolbar action from the host. Matches the C++
/// `FFIExtensionActionInfo`: two char*, a byte pointer + length, a char*, then a
/// trailing bool — natural alignment, NOT packed.
#[repr(C)]
pub struct ExtensionActionInfo {
    pub id: *const c_char,
    pub title: *const c_char,
    pub icon_png: *const u8,
    pub icon_png_len: usize,
    pub badge: *const c_char,
    pub has_popup: bool,
}

/// One command-palette omnibox autocomplete row from the host. Field order and
/// natural alignment MUST match the C++ `FFIPaletteSuggestion` (two pointers
/// then a `u8`; NOT packed).
#[repr(C)]
pub struct PaletteSuggestionInfo {
    /// Display title (null-terminated UTF-8).
    pub title: *const c_char,
    /// Exact destination URL to navigate to when chosen (null-terminated UTF-8).
    pub url: *const c_char,
    /// 0 = url, 1 = search, 2 = history.
    pub kind: u8,
}

/// Build a [`SpaceTheme`] from the FFI seed colors / grain / appearance. Unset
/// (`0`) seed words are dropped; an empty result yields the default violet via
/// [`SpaceTheme::default_dark`]'s resolve path.
fn space_theme_from_ffi(seed_colors: &[u32; 4], grain: f32, appearance: u8) -> SpaceTheme {
    let seeds: Vec<_> = seed_colors
        .iter()
        .filter_map(|word| hsla_from_rgba_u32(*word))
        .collect();
    let appearance = if appearance == 1 {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    if seeds.is_empty() {
        // Preserve appearance/grain even when no seeds were supplied.
        let mut base = SpaceTheme::default_dark();
        base.grain = grain;
        base.appearance = appearance;
        return base;
    }
    SpaceTheme {
        seed_colors: seeds,
        // The FFI is colors-only; stop offsets are GPUI-local and re-applied
        // from the prior in-memory space in `tangent_gpui_set_spaces`.
        stop_offsets: Vec::new(),
        grain,
        appearance,
    }
}

fn window_from(handle: *mut c_void) -> Option<&'static TangentWindowHandle> {
    if handle.is_null() {
        return None;
    }
    Some(unsafe { &*(handle as *const TangentWindowHandle) })
}

// =============================================================================
// Global lifecycle + state
// =============================================================================

/// Initialize logging. Call once before anything else.
#[no_mangle]
pub extern "C" fn tangent_gpui_init() -> i32 {
    ffi_guard("tangent_gpui_init", || 0, || {
        if std::env::var("RUST_LOG").is_err() {
            std::env::set_var("RUST_LOG", "info");
        }
        let _ = env_logger::try_init();
        log::info!("tangent-ui initialized");
        0
})
}

/// Replace ONE window's tab set (the union of its profile's windows). Tabs
/// are per-window because windows can host different profiles — a global
/// list poisoned the other windows' sidebars on cross-profile space
/// switches.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_tabs(
    handle: *mut c_void,
    tabs: *const TabInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_tabs", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if tabs.is_null() && count > 0 {
            return;
        }
        let tabs_slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(tabs, count) }
        } else {
            &[]
        };

        let tabs: Vec<Tab> = tabs_slice
            .iter()
            .map(|tab| Tab {
                id: bytes_to_uuid(tab.id),
                title: c_str_to_string(tab.title),
                url: c_str_to_string(tab.url),
                favicon_url: (!tab.favicon_url.is_null()).then(|| c_str_to_string(tab.favicon_url)),
                // Copy the PNG bytes now: the host owns the buffer only for this
                // call (mirrors how strings are copied via c_str_to_string).
                favicon_png: (!tab.favicon_png.is_null() && tab.favicon_png_len > 0).then(|| {
                    std::sync::Arc::new(
                        unsafe {
                            std::slice::from_raw_parts(tab.favicon_png, tab.favicon_png_len)
                        }
                        .to_vec(),
                    )
                }),
                is_pinned: tab.is_pinned,
                is_loading: tab.is_loading,
                is_audible: tab.is_audible,
                is_muted: tab.is_muted,
                split_group: tab.split_group,
                is_reader: tab.is_reader,
            })
            .collect();

        handle.entry.state.borrow_mut().tabs = tabs;
        frame::notify_window(&handle.entry);
})
}

/// Replace the global space set. Every window re-renders.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_set_spaces(spaces: *const SpaceInfo, count: usize) {
    ffi_guard("tangent_gpui_set_spaces", || (), || {
        if spaces.is_null() && count > 0 {
            return;
        }
        let spaces_slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(spaces, count) }
        } else {
            &[]
        };

        let mut spaces: Vec<Space> = spaces_slice
            .iter()
            .map(|space| Space {
                id: bytes_to_uuid(space.id),
                name: c_str_to_string(space.name),
                icon: c_str_to_string(space.icon),
                profile_id: c_str_to_string(space.profile_id),
                profile_name: c_str_to_string(space.profile_name),
                theme: space_theme_from_ffi(&space.seed_colors, space.grain, space.appearance),
            })
            .collect();

        // Stop offsets are GPUI-local (the FFI carries colors only). When the host
        // re-pushes the space list — e.g. right after we emit `space_theme_changed`
        // on a picker edit — re-apply the offsets the user arranged in-session,
        // matching by space id AND seed count so a stop add/remove correctly resets
        // to even spacing.
        BROWSER.with(|browser| {
            let browser = browser.borrow();
            for space in spaces.iter_mut() {
                if let Some(prev) = browser.spaces.iter().find(|old| old.id == space.id) {
                    if !prev.theme.stop_offsets.is_empty()
                        && prev.theme.stop_offsets.len() == space.theme.seed_colors.len()
                    {
                        space.theme.stop_offsets = prev.theme.stop_offsets.clone();
                    }
                }
            }
        });

        BROWSER.with(|browser| browser.borrow_mut().spaces = spaces);
        frame::notify_all_windows();
})
}

/// Replace ONE window's saved-tab set (all its profile's spaces; the sidebar
/// filters to the window's active space).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_saved_tabs(
    handle: *mut c_void,
    tabs: *const SavedTabInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_saved_tabs", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if tabs.is_null() && count > 0 {
            return;
        }
        let tabs_slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(tabs, count) }
        } else {
            &[]
        };

        let saved_tabs: Vec<SavedTab> = tabs_slice
            .iter()
            .map(|tab| SavedTab {
                id: bytes_to_uuid(tab.id),
                title: c_str_to_string(tab.title),
                url: c_str_to_string(tab.url),
                // Copy the PNG bytes now: the host owns the buffer only for the
                // duration of this call (mirrors set_tabs).
                favicon_png: (!tab.favicon_png.is_null() && tab.favicon_png_len > 0).then(|| {
                    std::sync::Arc::new(
                        unsafe { std::slice::from_raw_parts(tab.favicon_png, tab.favicon_png_len) }
                            .to_vec(),
                    )
                }),
                space_id: bytes_to_uuid(tab.space_id),
                is_loaded: tab.is_loaded,
                is_active: tab.is_active,
            })
            .collect();

        handle.entry.state.borrow_mut().saved_tabs = saved_tabs;
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's archived-tabs list (host-pushed for the active space).
/// Storage + copy only; the palette renders reopen rows.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_archived_tabs(
    handle: *mut c_void,
    tabs: *const ArchivedTabInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_archived_tabs", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if tabs.is_null() && count > 0 {
            return;
        }
        let tabs_slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(tabs, count) }
        } else {
            &[]
        };

        let archived: Vec<ArchivedTab> = tabs_slice
            .iter()
            .map(|tab| ArchivedTab {
                title: c_str_to_string(tab.title),
                url: c_str_to_string(tab.url),
                favicon_png: (!tab.favicon_png.is_null() && tab.favicon_png_len > 0).then(|| {
                    std::sync::Arc::new(
                        unsafe { std::slice::from_raw_parts(tab.favicon_png, tab.favicon_png_len) }
                            .to_vec(),
                    )
                }),
            })
            .collect();

        handle.entry.state.borrow_mut().archived_tabs = archived;
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's Reading List (host-pushed newest-first from the
/// profile's ReadingListModel). Strings are only valid for this call — copy.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_reading_list(
    handle: *mut c_void,
    entries: *const ReadingListEntryInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_reading_list", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if entries.is_null() && count > 0 {
            return;
        }
        let slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(entries, count) }
        } else {
            &[]
        };
        let list: Vec<crate::state::ReadingListEntry> = slice
            .iter()
            .map(|e| crate::state::ReadingListEntry {
                url: c_str_to_string(e.url),
                title: c_str_to_string(e.title),
                is_read: e.is_read,
                added_time_unix_sec: e.added_time_unix_sec,
            })
            .collect();
        handle.entry.state.borrow_mut().reading_list = list;
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's Notes (host-pushed newest-created-first for the active
/// space). Bodies ride the push so a row-click opens with zero round-trip.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_notes(
    handle: *mut c_void,
    notes: *const NoteInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_notes", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if notes.is_null() && count > 0 {
            return;
        }
        let slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(notes, count) }
        } else {
            &[]
        };
        let list: Vec<crate::state::Note> = slice
            .iter()
            .map(|n| crate::state::Note {
                id: uuid::Uuid::parse_str(&c_str_to_string(n.id)).unwrap_or_default(),
                title: c_str_to_string(n.title),
                body: c_str_to_string(n.body),
                updated_time_unix_sec: n.updated_time_unix_sec,
            })
            .collect();
        handle.entry.state.borrow_mut().notes = list;
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's History result set (host-pushed newest-first for the
/// current query). `midnight_unix`/`today_ymd` anchor the panel's date grouping.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_history(
    handle: *mut c_void,
    entries: *const HistoryEntryInfo,
    count: usize,
    midnight_unix_sec: i64,
    today_ymd: u32,
) {
    ffi_guard("tangent_gpui_window_set_history", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let slice = if !entries.is_null() && count > 0 {
            unsafe { std::slice::from_raw_parts(entries, count) }
        } else {
            &[]
        };
        let list: Vec<crate::state::HistoryEntry> = slice
            .iter()
            .map(|e| crate::state::HistoryEntry {
                url: c_str_to_string(e.url),
                title: c_str_to_string(e.title),
                host: c_str_to_string(e.host),
                visit_time_unix_sec: e.visit_time_unix_sec,
            })
            .collect();
        {
            let mut state = handle.entry.state.borrow_mut();
            state.history = list;
            state.history_midnight_unix_sec = midnight_unix_sec;
            state.history_today_ymd = today_ymd;
        }
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's Downloads-library rows (host-pushed, newest-first,
/// already filtered by the current query). Strings only valid for the call.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_downloads(
    handle: *mut c_void,
    rows: *const DownloadRowInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_downloads", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let slice = if !rows.is_null() && count > 0 {
            unsafe { std::slice::from_raw_parts(rows, count) }
        } else {
            &[]
        };
        let list: Vec<crate::state::DownloadRow> = slice
            .iter()
            .map(|row| crate::state::DownloadRow {
                filename: c_str_to_string(row.filename),
                kind: c_str_to_string(row.kind),
                host: c_str_to_string(row.host),
                path: c_str_to_string(row.path),
                time_unix_sec: row.time_unix_sec,
                id: row.id,
                icon_png: if !row.icon_png.is_null() && row.icon_png_len > 0 {
                    Some(std::sync::Arc::new(
                        unsafe {
                            std::slice::from_raw_parts(row.icon_png, row.icon_png_len)
                        }
                        .to_vec(),
                    ))
                } else {
                    None
                },
            })
            .collect();
        handle.entry.state.borrow_mut().downloads_list = list;
        frame::notify_window(&handle.entry);
    })
}

/// Replace ONE window's Boosts-library rows (host-pushed on library open and
/// after every boost save). Strings only valid for the call.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_boosts(
    handle: *mut c_void,
    rows: *const BoostRowInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_boosts", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let slice = if !rows.is_null() && count > 0 {
            unsafe { std::slice::from_raw_parts(rows, count) }
        } else {
            &[]
        };
        let list: Vec<crate::state::BoostRow> = slice
            .iter()
            .map(|row| crate::state::BoostRow {
                origin: c_str_to_string(row.origin),
                enabled: row.enabled,
                css_preview: c_str_to_string(row.css_preview),
            })
            .collect();
        handle.entry.state.borrow_mut().boosts_list = list;
        frame::notify_window(&handle.entry);
    })
}

/// Set ONE window's Google account state (host-pushed per profile). Strings
/// only valid for the call — copy. `sync_state`: 0=off 1=on 2=paused 3=error.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_account(
    handle: *mut c_void,
    signed_in: bool,
    email: *const c_char,
    name: *const c_char,
    avatar_png: *const u8,
    avatar_len: usize,
    sync_state: u8,
) {
    ffi_guard("tangent_gpui_window_set_account", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let account = crate::state::Account {
            signed_in,
            name: c_str_to_string(name),
            email: c_str_to_string(email),
            avatar_png: (!avatar_png.is_null() && avatar_len > 0).then(|| {
                std::sync::Arc::new(
                    unsafe { std::slice::from_raw_parts(avatar_png, avatar_len) }.to_vec(),
                )
            }),
            sync_state: crate::state::SyncState::from_u8(sync_state),
        };
        handle.entry.state.borrow_mut().account = Some(account);
        frame::notify_window(&handle.entry);
})
}

/// Open the note capture panel for `id` (the create round-trip / deep-link
/// path). GPUI seeds the editor from the already-pushed note, so the host must
/// push state (set_notes) BEFORE calling this.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_open_note(
    handle: *mut c_void,
    id: *const c_char,
) {
    ffi_guard("tangent_gpui_window_open_note", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let id = match uuid::Uuid::parse_str(&c_str_to_string(id)) {
            Ok(id) => id,
            Err(_) => return,
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            let seed = state
                .notes
                .iter()
                .find(|n| n.id == id)
                .map(|n| {
                    if n.body.is_empty() {
                        n.title.clone()
                    } else {
                        format!("{}\n{}", n.title, n.body)
                    }
                })
                .unwrap_or_default();
            state.note_editor = Some(crate::state::NoteEditor {
                id,
                flushed: seed.clone(),
                buffer: seed,
                opened_at: std::time::Instant::now(),
                last_edit: None,
                save_pulse: None,
                closing: None,
            });
        }
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's extension toolbar actions (host-pushed for the active
/// tab). Storage + copy only; the URL strip renders the action buttons.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_extension_actions(
    handle: *mut c_void,
    actions: *const ExtensionActionInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_extension_actions", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if actions.is_null() && count > 0 {
            return;
        }
        let slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(actions, count) }
        } else {
            &[]
        };

        let actions: Vec<ExtensionAction> = slice
            .iter()
            .map(|a| ExtensionAction {
                id: c_str_to_string(a.id),
                title: c_str_to_string(a.title),
                icon_png: (!a.icon_png.is_null() && a.icon_png_len > 0).then(|| {
                    std::sync::Arc::new(
                        unsafe { std::slice::from_raw_parts(a.icon_png, a.icon_png_len) }.to_vec(),
                    )
                }),
                badge: c_str_to_string(a.badge),
                has_popup: a.has_popup,
            })
            .collect();

        handle.entry.state.borrow_mut().extension_actions = actions;
        frame::notify_window(&handle.entry);
})
}

/// Open the boost editor for ONE window, seeded with the active origin's current
/// CSS + enabled state (host-driven from the "Boost this site" trigger).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_open_boost_editor(
    handle: *mut c_void,
    origin: *const c_char,
    css: *const c_char,
    enabled: bool,
) {
    ffi_guard("tangent_gpui_window_open_boost_editor", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let css = c_str_to_string(css);
        let editor = BoostEditor {
            origin: c_str_to_string(origin),
            seeded_css: css.clone(),
            css,
            enabled,
            opened_at: std::time::Instant::now(),
            saved_flash: None,
        };
        handle.entry.state.borrow_mut().boost_editor = Some(editor);
        frame::notify_window(&handle.entry);
})
}

/// Set ONE window's local hour (0–23) for the empty-state greeting. Pushed by
/// the host on state syncs; 255 (or >23) leaves the greeting on its fallback.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_local_hour(handle: *mut c_void, hour: u8) {
    ffi_guard("tangent_gpui_window_set_local_hour", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            if state.local_hour == hour {
                return;
            }
            state.local_hour = hour;
        }
        frame::notify_window(&handle.entry);
})
}

/// Set the active tab's zoom percent for ONE window (100 = default; the URL
/// strip shows a reset indicator only when != 100).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_zoom(handle: *mut c_void, percent: i32) {
    ffi_guard("tangent_gpui_window_set_zoom", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            if state.zoom_percent == percent {
                return;
            }
            state.zoom_percent = percent;
        }
        frame::notify_window(&handle.entry);
})
}

/// Replace ONE window's command-palette autocomplete rows (history + search
/// suggestions + URL completion). The host runs a Chromium
/// `AutocompleteController` on each `palette_query` and pushes the top matches
/// here; an empty push (count 0) clears them (palette closed / input emptied).
/// Storage + copy only — the frame renders these rows.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_palette_suggestions(
    handle: *mut c_void,
    items: *const PaletteSuggestionInfo,
    count: usize,
) {
    ffi_guard("tangent_gpui_window_set_palette_suggestions", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if items.is_null() && count > 0 {
            return;
        }
        let items_slice = if count > 0 {
            unsafe { std::slice::from_raw_parts(items, count) }
        } else {
            &[]
        };

        let suggestions: Vec<PaletteSuggestion> = items_slice
            .iter()
            .map(|item| PaletteSuggestion {
                title: c_str_to_string(item.title),
                url: c_str_to_string(item.url),
                kind: PaletteSuggestionKind::from_u8(item.kind),
            })
            .collect();

        handle.entry.state.borrow_mut().palette_suggestions = suggestions;
        frame::notify_window(&handle.entry);
})
}

/// Set the space ONE window is showing.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_active_space(
    handle: *mut c_void,
    space_id: *const u8,
) {
    ffi_guard("tangent_gpui_window_set_active_space", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if space_id.is_null() {
            return;
        }
        let id_bytes = unsafe { std::slice::from_raw_parts(space_id, 16) };
        let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
        let new_id = bytes_to_uuid(id);
        {
            let mut state = handle.entry.state.borrow_mut();
            let old_id = state.active_space_id;
            if old_id != Some(new_id) {
                if let Some(old_id) = old_id {
                    let dir = BROWSER.with(|browser| {
                        let browser = browser.borrow();
                        let pos = |id: uuid::Uuid| {
                            browser.spaces.iter().position(|space| space.id == id)
                        };
                        match (pos(old_id), pos(new_id)) {
                            (Some(from), Some(to)) if to > from => 1.0,
                            (Some(from), Some(to)) if to < from => -1.0,
                            _ => 0.0,
                        }
                    });
                    if dir != 0.0 {
                        state.space_slide = Some((dir, std::time::Instant::now()));
                    }
                }
                state.active_space_id = Some(new_id);
            }
        }
        frame::notify_window(&handle.entry);
})
}

/// Update a window's nav-cluster state (active tab's back/forward stack).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_nav_state(
    handle: *mut c_void,
    can_go_back: bool,
    can_go_forward: bool,
) {
    ffi_guard("tangent_gpui_window_set_nav_state", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            if state.can_go_back == can_go_back && state.can_go_forward == can_go_forward {
                return;
            }
            state.can_go_back = can_go_back;
            state.can_go_forward = can_go_forward;
        }
        frame::notify_window(&handle.entry);
})
}

/// Toggle HTML5 fullscreen for a window: GPUI hides all chrome and the
/// content hole fills the window; clearing restores the normal frame.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_fullscreen(
    handle: *mut c_void,
    fullscreen: bool,
) {
    ffi_guard("tangent_gpui_window_set_fullscreen", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            if state.fullscreen == fullscreen {
                return;
            }
            state.fullscreen = fullscreen;
        }
        // Re-report content bounds so the host reflows web content to full window
        // (or back to the island) immediately.
        handle.entry.state.borrow().report_content_bounds();
        frame::notify_window(&handle.entry);
})
}

/// Set the page theme color tinting the URL strip (0xRRGGBBAA; 0 alpha or
/// 0 = none, strip falls back to the neutral viewport-top tone).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_url_bar_color(
    handle: *mut c_void,
    rgba: u32,
) {
    ffi_guard("tangent_gpui_window_set_url_bar_color", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let color = hsla_from_rgba_u32(rgba);
        {
            let mut state = handle.entry.state.borrow_mut();
            if state.url_bar_color == color {
                return;
            }
            state.url_bar_color = color;
        }
        frame::notify_window(&handle.entry);
})
}

/// Restore a window's sidebar width (logical px) — used by the space-switch
/// handoff so the target window keeps the source's layout.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_sidebar_width(handle: *mut c_void, width: f64) {
    ffi_guard("tangent_gpui_window_set_sidebar_width", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            state.sidebar_width = gpui::px((width as f32).clamp(160.0, 420.0));
        }
        handle.entry.state.borrow().report_content_bounds();
        frame::notify_window(&handle.entry);
})
}

/// Set (or clear) this window's download indicator. `state`: 0 in-progress,
/// 1 complete, 2 cancelled, 3 none (clears the pill; `filename`/`progress`
/// ignored). `progress` is a `0..=1` fraction, or `-1` when indeterminate.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_download(
    handle: *mut c_void,
    filename: *const c_char,
    progress: f32,
    state: u8,
) {
    ffi_guard("tangent_gpui_window_set_download", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut win = handle.entry.state.borrow_mut();
            if state == 3 {
                win.download = None;
            } else {
                let filename = if filename.is_null() {
                    String::new()
                } else {
                    c_str_to_string(filename)
                };
                let status = DownloadStatus {
                    filename: filename.clone(),
                    progress,
                    state,
                };
                // On completion, remember it for the downloads popover (newest
                // first, deduped by filename, capped).
                if state == 1 && !filename.is_empty() {
                    win.download_history.retain(|d| d.filename != filename);
                    win.download_history.insert(0, status.clone());
                    win.download_history.truncate(8);
                }
                win.download = Some(status);
            }
        }
        frame::notify_window(&handle.entry);
})
}

// =============================================================================
// Window lifecycle
// =============================================================================

/// Create a browser-chrome window rendering into the host NSView.
/// Returns an opaque window handle, or null on failure.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_create_window(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
    scale_factor: f64,
    user_data: *mut c_void,
    event_callback: Option<EventCallback>,
    content_bounds_callback: Option<ContentBoundsCallback>,
) -> *mut c_void {
    ffi_guard("tangent_gpui_create_window", || ptr::null_mut(), || {
        let Some(parent_view) = NonNull::new(parent_view) else {
            log::error!("tangent_gpui_create_window: parent_view is null");
            return ptr::null_mut();
        };

        match frame::create_window(
            parent_view,
            width,
            height,
            scale_factor as f32,
            user_data,
            event_callback,
            content_bounds_callback,
        ) {
            Ok(handle) => Box::into_raw(handle) as *mut c_void,
            Err(error) => {
                log::error!("tangent_gpui_create_window failed: {error}");
                ptr::null_mut()
            }
        }
})
}

/// Destroy a window created with tangent_gpui_create_window.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_destroy_window(handle: *mut c_void) {
    ffi_guard("tangent_gpui_destroy_window", || (), || {
        if handle.is_null() {
            return;
        }
        let handle = unsafe { Box::from_raw(handle as *mut TangentWindowHandle) };
        frame::destroy_window(*handle);
})
}

// =============================================================================
// Window events from the host
// =============================================================================

/// Drive one GPUI frame; call at display cadence.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_on_frame(handle: *mut c_void) {
    ffi_guard("tangent_gpui_window_on_frame", || (), || {
        if let Some(handle) = window_from(handle) {
            handle.entry.window.fire_frame();
        }
})
}

/// Host window resized (logical points).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_resized(handle: *mut c_void, width: f64, height: f64) {
    ffi_guard("tangent_gpui_window_resized", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            state.width = width;
            state.height = height;
            state.report_content_bounds();
        }
        let scale_factor = handle.entry.window.scale_factor();
        handle.entry.window.set_size_and_scale(width, height, scale_factor);
        frame::notify_window(&handle.entry);
})
}

/// Backing scale factor changed (display move).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_scale(handle: *mut c_void, scale_factor: f64) {
    ffi_guard("tangent_gpui_window_set_scale", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let (width, height) = {
            let state = handle.entry.state.borrow();
            (state.width, state.height)
        };
        handle
            .entry
            .window
            .set_size_and_scale(width, height, scale_factor as f32);
})
}

/// Host window activation changed.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_active(handle: *mut c_void, active: bool) {
    ffi_guard("tangent_gpui_window_set_active", || (), || {
        if let Some(handle) = window_from(handle) {
            handle.entry.window.set_active(active);
        }
})
}

/// Light/dark appearance changed.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_appearance(handle: *mut c_void, dark: bool) {
    ffi_guard("tangent_gpui_window_set_appearance", || (), || {
        if let Some(handle) = window_from(handle) {
            handle.entry.window.set_appearance(dark);
        }
})
}

/// Mouse event kinds: 0 = down, 1 = up, 2 = move, 3 = scroll, 4 = exited.
/// Modifier bits: 1 = control, 2 = alt, 4 = shift, 8 = command, 16 = function.
/// Coordinates are view-local logical points, origin top-left.
/// Returns true when GPUI consumed the event.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_handle_mouse(
    handle: *mut c_void,
    kind: u32,
    x: f64,
    y: f64,
    button: u32,
    modifiers: u32,
    click_count: u32,
    delta_x: f64,
    delta_y: f64,
) -> bool {
    ffi_guard("tangent_gpui_window_handle_mouse", || false, || {
        let Some(handle) = window_from(handle) else {
            return false;
        };

        let position = gpui::point(gpui::px(x as f32), gpui::px(y as f32));
        let modifiers = modifiers_from_bits(modifiers);

        let input = match kind {
            0 => gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: mouse_button_from_index(button),
                position,
                modifiers,
                click_count: click_count.max(1) as usize,
                first_mouse: false,
            }),
            1 => gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: mouse_button_from_index(button),
                position,
                modifiers,
                click_count: click_count.max(1) as usize,
            }),
            2 => gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                pressed_button: (button != u32::MAX && click_count > 0)
                    .then(|| mouse_button_from_index(button)),
                modifiers,
            }),
            3 => gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Pixels(gpui::point(
                    gpui::px(delta_x as f32),
                    gpui::px(delta_y as f32),
                )),
                modifiers,
                touch_phase: gpui::TouchPhase::Moved,
            }),
            4 => gpui::PlatformInput::MouseExited(gpui::MouseExitEvent {
                position,
                pressed_button: None,
                modifiers,
            }),
            _ => return false,
        };

        handle.entry.window.dispatch_input(input)
})
}

/// Forward a key event. `key` is the gpui key name ("a", "enter", "escape",
/// "backspace", "left", ...); `key_char` is the text the key would type
/// (null when none, e.g. for cmd-chords or named keys).
/// Returns true when GPUI consumed the event.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_handle_key(
    handle: *mut c_void,
    is_down: bool,
    key: *const c_char,
    key_char: *const c_char,
    modifiers: u32,
    is_held: bool,
) -> bool {
    ffi_guard("tangent_gpui_window_handle_key", || false, || {
        let Some(handle) = window_from(handle) else {
            return false;
        };
        if key.is_null() {
            return false;
        }

        let keystroke = gpui::Keystroke {
            modifiers: modifiers_from_bits(modifiers),
            key: c_str_to_string(key),
            key_char: (!key_char.is_null()).then(|| c_str_to_string(key_char)),
        };

        let input = if is_down {
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke,
                is_held,
                // Mac has no AltGr-style modifier ambiguity; mirror MacWindow.
                prefer_character_input: false,
            })
        } else {
            gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke })
        };

        handle.entry.window.dispatch_input(input)
})
}

// =============================================================================
// Window state from the host
// =============================================================================

/// Set which global tab this window is viewing; updates the URL bar too.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_active_tab(handle: *mut c_void, tab_id: *const u8) {
    ffi_guard("tangent_gpui_window_set_active_tab", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if tab_id.is_null() {
            return;
        }
        let id_bytes = unsafe { std::slice::from_raw_parts(tab_id, 16) };
        let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
        let tab_id = bytes_to_uuid(id);

        {
            let mut state = handle.entry.state.borrow_mut();
            state.active_tab_id = Some(tab_id);
            if let Some(url) = state
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
                .map(|tab| tab.url.clone())
            {
                state.url_text = url;
            }
        }
        frame::notify_window(&handle.entry);
})
}

/// Set the URL bar text for this window (e.g. during navigation).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_url_text(handle: *mut c_void, url: *const c_char) {
    ffi_guard("tangent_gpui_window_set_url_text", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if url.is_null() {
            return;
        }
        handle.entry.state.borrow_mut().url_text = c_str_to_string(url);
        frame::notify_window(&handle.entry);
})
}

/// Open the command palette. mode: 0 = navigate, 1 = new tab.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_open_palette(handle: *mut c_void, mode: u8) {
    ffi_guard("tangent_gpui_window_open_palette", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let mode = match mode {
            1 => PaletteMode::NewTab,
            _ => PaletteMode::Navigate,
        };
        let gpui_window = handle.entry.gpui_window;
        frame::run_or_defer(move || {
            frame::with_app(|cx| {
                gpui_window
                    .update(cx, |frame, window, cx| frame.open_palette(mode, window, cx))
                    .ok();
            });
        });
})
}

/// Close the command palette.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_close_palette(handle: *mut c_void) {
    ffi_guard("tangent_gpui_window_close_palette", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let gpui_window = handle.entry.gpui_window;
        frame::run_or_defer(move || {
            frame::with_app(|cx| {
                gpui_window
                    .update(cx, |frame, _, cx| frame.close_palette(cx))
                    .ok();
            });
        });
})
}

/// Start the inline space-rename editor for `space_id` (host-driven, from the
/// space context menu's Rename command). Seeds the edit buffer with the space's
/// current name; GPUI shows an editable field in the space header and routes
/// keys until it emits space_renamed / rename_ended.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_begin_space_rename(
    handle: *mut c_void,
    space_id: *const c_char,
) {
    ffi_guard("tangent_gpui_window_begin_space_rename", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let id_str = c_str_to_string(space_id);
        let Ok(uuid) = uuid::Uuid::parse_str(&id_str) else {
            return;
        };
        // Seed with the current name from the global space list.
        let name = BROWSER.with(|browser| {
            browser
                .borrow()
                .spaces
                .iter()
                .find(|s| s.id == uuid)
                .map(|s| s.name.clone())
        });
        handle.entry.state.borrow_mut().rename_space = Some((uuid, name.unwrap_or_default()));
        frame::notify_window(&handle.entry);
})
}

/// Start the inline tab-rename editor for `tab_id` (host-driven, in response to
/// the GPUI tab menu's Rename). Seeds the buffer with the tab's current title;
/// GPUI shows an editable field in the tab row and routes keys until it emits
/// tab_renamed / rename_ended.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_begin_tab_rename(
    handle: *mut c_void,
    tab_id: *const c_char,
) {
    ffi_guard("tangent_gpui_window_begin_tab_rename", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        let id_str = c_str_to_string(tab_id);
        let Ok(uuid) = uuid::Uuid::parse_str(&id_str) else {
            return;
        };
        // Seed with this tab's current title from the window's tab list.
        let name = {
            let state = handle.entry.state.borrow();
            state
                .tabs
                .iter()
                .find(|t| t.id == uuid)
                .map(|t| t.title.clone())
        };
        handle.entry.state.borrow_mut().rename_tab = Some((uuid, name.unwrap_or_default()));
        frame::notify_window(&handle.entry);
})
}

/// Show the ghost viewport: another window took this window's last tab.
/// `tab_uuid` is the tab's UUID string; `title` its last known title.
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_ghost(
    handle: *mut c_void,
    tab_uuid: *const c_char,
    title: *const c_char,
) {
    ffi_guard("tangent_gpui_window_set_ghost", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        if tab_uuid.is_null() {
            return;
        }
        let Ok(tab_id) = c_str_to_string(tab_uuid).parse::<uuid::Uuid>() else {
            return;
        };
        let title = if title.is_null() {
            String::new()
        } else {
            c_str_to_string(title)
        };
        handle.entry.state.borrow_mut().ghost = Some((tab_id, title));
        frame::notify_window(&handle.entry);
})
}

/// Hide the ghost viewport (a tab is active in this window again).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_clear_ghost(handle: *mut c_void) {
    ffi_guard("tangent_gpui_window_clear_ghost", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        handle.entry.state.borrow_mut().ghost = None;
        frame::notify_window(&handle.entry);
})
}

/// Set/clear this window's no-NTP empty (zero-tab) state. Stored only; no
/// rendering yet (a future empty-state surface reads `empty_state`).
#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_set_empty(handle: *mut c_void, empty: bool) {
    ffi_guard("tangent_gpui_window_set_empty", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        handle.entry.state.borrow_mut().empty_state = empty;
        frame::notify_window(&handle.entry);
})
}

#[no_mangle]
pub unsafe extern "C" fn tangent_gpui_window_toggle_sidebar(handle: *mut c_void) {
    ffi_guard("tangent_gpui_window_toggle_sidebar", || (), || {
        let Some(handle) = window_from(handle) else {
            return;
        };
        {
            let mut state = handle.entry.state.borrow_mut();
            state.sidebar_collapsed = !state.sidebar_collapsed;
            state.report_content_bounds();
        }
        frame::notify_window(&handle.entry);
})
}

/// Bridge version.
#[no_mangle]
pub extern "C" fn tangent_gpui_version() -> *const c_char {
    ffi_guard("tangent_gpui_version", || ptr::null(), || {
        static VERSION: &[u8] = b"0.2.0\0";
        VERSION.as_ptr() as *const c_char
})
}

fn modifiers_from_bits(bits: u32) -> gpui::Modifiers {
    gpui::Modifiers {
        control: bits & 1 != 0,
        alt: bits & 2 != 0,
        shift: bits & 4 != 0,
        platform: bits & 8 != 0,
        function: bits & 16 != 0,
    }
}

fn mouse_button_from_index(index: u32) -> gpui::MouseButton {
    match index {
        1 => gpui::MouseButton::Right,
        2 => gpui::MouseButton::Middle,
        _ => gpui::MouseButton::Left,
    }
}
