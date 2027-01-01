//! Tangent's browser chrome: the C FFI surface.
//!
//! Tabs and spaces are process-global; each host window is a viewport with its
//! own active tab, URL bar, and palette. The host (Chromium) drives every
//! window over FFI: frame ticks, input events, resizes, and state pushes.
//! Except for sync_request, functions run on the host's main (UI) thread: state
//! is thread-local.
//!
//! The event JSON contract is documented in include/tangent_gpui.h.
//!
//! Safety contract for every `unsafe extern "C" fn` here (in lieu of
//! per-function `# Safety` sections): use the thread specified in the C header;
//! pointers must satisfy the C header contract (valid NUL-terminated strings,
//! `count`-sized arrays, 16-byte UUID buffers, and window handles previously
//! returned by `tangent_gpui_create_window` and not yet destroyed).
#![allow(clippy::missing_safety_doc)]

use std::ffi::{c_char, c_void};
use std::ptr::{self, NonNull};

pub mod agent;
pub mod alerts;
pub mod commands;
pub mod components;
pub mod devtools_dock;
#[cfg(target_os = "macos")]
pub mod extension_refusal_alert;
pub mod extension_refusals;
pub mod ffi;
pub mod frame;
pub mod frame_wake;
pub mod generated;
pub mod host_event;
pub mod icons;
pub mod oklch;
pub mod onboarding;
pub mod space_icon;
pub mod state;
pub mod surfaces;
pub mod theme;
pub mod ui_types;
#[cfg(target_os = "macos")]
pub(crate) mod window_confirm;

use ffi::{bytes_to_uuid, c_str_to_string};
use frame::WindowEntry;
use state::{
    BROWSER, EventCallback, ExtensionAction, InstalledExtension, PageLayoutCallback, PaletteMode,
    PaletteSuggestion, PaletteSuggestionKind, SavedTab, Space, SpaceSlide, SpaceSlideSurface, Tab,
    WindowState,
};
use theme::{Appearance, SpaceTheme, hsla_from_rgba_u32};

/// Terminal host receipt for one `SpaceSelected` command. Discriminants are an
/// append-only C-FFI contract mirrored by
/// `tangent::SpaceSelectionRequestOutcome`; never renumber existing values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum SpaceSelectionRequestOutcome {
    Committed = 0,
    Superseded = 1,
    RejectedInvalidViewport = 2,
    RejectedSpaceMissing = 3,
    RejectedAlreadyPending = 4,
    RejectedInvalidRequest = 5,
    RejectedProfileLoadFailed = 6,
    RejectedHostPreparationFailed = 7,
    RejectedHostIdentityMismatch = 8,
    RejectedPresentationFailed = 9,
}

impl SpaceSelectionRequestOutcome {
    fn from_ffi(value: u8) -> Self {
        match value {
            0 => Self::Committed,
            1 => Self::Superseded,
            2 => Self::RejectedInvalidViewport,
            3 => Self::RejectedSpaceMissing,
            4 => Self::RejectedAlreadyPending,
            5 => Self::RejectedInvalidRequest,
            6 => Self::RejectedProfileLoadFailed,
            7 => Self::RejectedHostPreparationFailed,
            8 => Self::RejectedHostIdentityMismatch,
            9 => Self::RejectedPresentationFailed,
            // A newer host must fail closed with a live draft, never preserve
            // an inert snapshot merely because this dylib does not know the
            // added rejection detail yet.
            _ => Self::RejectedInvalidRequest,
        }
    }
}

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

/// The panic log's size cap. Past it the log moves to `<name>.1`, replacing
/// the previous generation, so the two together stay under twice this.
const PANIC_LOG_CAP_BYTES: u64 = 1 << 20;

/// Append a line to the panic log. Best-effort: any IO error is dropped so the
/// firewall itself can never panic or fail.
fn append_panic_log(msg: &str) {
    append_capped_log(&panic_log_path(), PANIC_LOG_CAP_BYTES, msg);
}

fn append_capped_log(path: &std::path::Path, cap_bytes: u64, msg: &str) {
    use std::io::Write as _;
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() >= cap_bytes) {
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        let _ = std::fs::rename(path, rotated);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
    {
        let _ = writeln!(file, "{msg}");
    }
}

#[cfg(test)]
mod panic_log_tests {
    /// Without a cap a crash loop would grow the panic log forever.
    #[test]
    fn the_panic_log_rotates_at_its_cap() {
        let dir = std::env::temp_dir().join(format!("tangent-panic-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("panic.log");
        for _ in 0..10 {
            super::append_capped_log(&path, 64, "0123456789abcdef0123456789");
        }
        let current = std::fs::metadata(&path).unwrap().len();
        let rotated = std::fs::metadata(dir.join("panic.log.1")).unwrap().len();
        assert!(current < 64 + 27, "the live log passed its cap: {current}");
        assert!(
            rotated >= 64,
            "the rotated generation should be the full one"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Install a process-wide panic hook that records the payload, source location,
/// and a forced backtrace (works even without `RUST_BACKTRACE`) to the panic
/// log, then chains to whatever hook was previously installed. Idempotent.
fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // First, before anything here can fail: a panic inside a dispatch
            // taints it, even if something inside the dispatch catches it.
            frame::note_panic();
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

/// Copy a host-owned PNG buffer (borrowed only for the duration of the call);
/// null / empty means "no image".
///
/// # Safety
/// `ptr` must point to `len` readable bytes when non-null.
unsafe fn copy_png(ptr: *const u8, len: usize) -> Option<crate::state::Png> {
    (!ptr.is_null() && len > 0).then(|| {
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        std::sync::Arc::new(crate::ui_types::PngImage::from_bytes(bytes))
    })
}

/// A complete live-tab identity from host input, or `None` when the host sent a
/// null/empty profile key or a nil UUID (ingress rejects, never panics).
///
/// # Safety
/// `profile_key` must be null or a valid NUL-terminated C string.
unsafe fn parse_tab_key(
    profile_key: *const c_char,
    id: uuid::Uuid,
) -> Option<crate::state::TabKey> {
    let profile = crate::state::ProfileKey::parse(unsafe { c_str_to_string(profile_key) })?;
    crate::state::TabKey::parse(profile, id)
}

/// A complete saved-row target from host input (see [`parse_tab_key`]).
///
/// # Safety
/// `profile_key` must be null or a valid NUL-terminated C string.
unsafe fn parse_saved_target(
    profile_key: *const c_char,
    space_id: uuid::Uuid,
    saved_id: uuid::Uuid,
) -> Option<crate::state::SavedTarget> {
    let profile = crate::state::ProfileKey::parse(unsafe { c_str_to_string(profile_key) })?;
    crate::state::SavedTarget::parse(profile, space_id, saved_id)
}

/// One host tab row, or `None` when its identity is malformed (an empty
/// profile key or a nil UUID): that row alone is rejected.
///
/// # Safety
/// The row's pointers must satisfy the `TabInfo` contract for this call.
unsafe fn parse_tab_row(tab: &TabInfo) -> Option<Tab> {
    unsafe {
        Some(Tab {
            key: parse_tab_key(tab.profile_key, bytes_to_uuid(tab.id))?,
            title: c_str_to_string(tab.title),
            url: c_str_to_string(tab.url),
            favicon_png: copy_png(tab.favicon_png, tab.favicon_png_len),
            is_loading: tab.is_loading,
            is_audible: tab.is_audible,
            is_muted: tab.is_muted,
            split_group: tab.split_group,
            space_id: bytes_to_uuid(tab.space_id),
            capture_flags: tab.capture_flags,
            can_go_back: tab.can_go_back,
            can_go_forward: tab.can_go_forward,
            security_level: crate::state::SecurityLevel::from_host(tab.security_level),
            url_bar_color: hsla_from_rgba_u32(tab.url_bar_color),
            split_stacked: tab.split_stacked,
            in_other_window: tab.in_other_window,
        })
    }
}

/// One host saved row, or `None` when its identity is malformed (an empty
/// profile key, or a nil row or space UUID). A nil `tab_id` is the documented
/// "never live" value, not a malformed row.
///
/// # Safety
/// The row's pointers must satisfy the `SavedTabInfo` contract for this call.
unsafe fn parse_saved_row(tab: &SavedTabInfo) -> Option<SavedTab> {
    unsafe {
        Some(SavedTab {
            target: parse_saved_target(
                tab.profile_key,
                bytes_to_uuid(tab.space_id),
                bytes_to_uuid(tab.id),
            )?,
            title: c_str_to_string(tab.title),
            url: c_str_to_string(tab.url),
            favicon_png: copy_png(tab.favicon_png, tab.favicon_png_len),
            tab_key: parse_tab_key(tab.profile_key, bytes_to_uuid(tab.tab_id)),
            is_favorite: tab.is_favorite,
            favorite_index: tab.favorite_index,
            icon: c_str_to_string(tab.icon),
            is_folder: tab.is_folder,
            folder_open: tab.is_folder && tab.folder_open,
            depth: tab.depth,
            has_peek: tab.has_peek,
            peek_is_loading: tab.peek_is_loading,
            peek_favicon_png: copy_png(tab.peek_favicon_png, tab.peek_favicon_png_len),
            split_layout: if tab.is_folder {
                crate::state::SplitLayout::from_host(tab.split_layout)
            } else {
                None
            },
        })
    }
}

/// Wrap a captured IOSurface in a CVPixelBuffer, the form the window's
/// content frame holds it in.
/// The buffer retains the surface, so the host's borrow may end after this.
fn pixel_buffer_over_io_surface(
    surface: &objc2_io_surface::IOSurfaceRef,
) -> Option<objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>> {
    let mut buffer = std::ptr::null_mut();
    // SAFETY: `surface` is live and `buffer` is a valid out-pointer.
    let status = unsafe {
        objc2_core_video::CVPixelBufferCreateWithIOSurface(
            None,
            surface,
            None,
            std::ptr::NonNull::from(&mut buffer),
        )
    };
    if status != objc2_core_video::kCVReturnSuccess {
        log::warn!("CVPixelBufferCreateWithIOSurface failed: {status}");
        return None;
    }
    // SAFETY: a successful Create call hands over a +1 reference.
    std::ptr::NonNull::new(buffer)
        .map(|buffer| unsafe { objc2_core_foundation::CFRetained::from_raw(buffer) })
}

/// A per-window state setter: panic firewall, handle validation, the
/// `borrow_mut` scope, and the trailing repaint are generated — none of them
/// can be forgotten or misnamed. The body receives `&mut WindowState` and
/// returns whether anything changed (`false` skips the repaint, which is the
/// dedup idiom for high-frequency pushes). The body is a closure, so an early
/// `return` leaves only the body and must say whether it changed anything: a
/// bare `return;` does not compile, and none can skip the repaint and
/// geometry report after a real change.
macro_rules! ffi_window_setter {
    (
        $(#[$attr:meta])*
        fn $name:ident($($arg:ident: $ty:ty),* $(,)?) => |$state:ident| $body:block
    ) => {
        $(#[$attr])*
        #[unsafe(no_mangle)]
        // Edition 2024 stops an `unsafe fn` body being implicitly unsafe, so
        // the body is wrapped here. It cannot be more precise than this: some
        // invocations dereference a raw pointer in their own `$body` and need
        // the marker, while others touch nothing unsafe and make it redundant.
        // A macro definition cannot know which it is expanding into, so the
        // redundancy is allowed at exactly this one site rather than papered
        // over crate-wide.
        #[allow(unused_unsafe)]
        pub unsafe extern "C" fn $name(handle: *mut c_void $(, $arg: $ty)*) { unsafe {
            ffi_guard(stringify!($name), || (), || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let (changed, report_content_bounds): (bool, bool) = {
                    let mut state_guard = handle.state.borrow_mut();
                    let changed = (|$state: &mut WindowState| -> bool { $body })(&mut state_guard);
                    let report = state_guard.content_bounds_report_pending;
                    state_guard.content_bounds_report_pending = false;
                    (changed, report)
                };
                if report_content_bounds {
                    WindowState::report_viewport_geometry(&handle.state);
                }
                if changed {
                    frame::notify_window(&handle);
                }
            })
        }}
    };
}

/// A per-window LIST setter: additionally generates the null/count guard and
/// the borrowed-slice copy, so the unsafe pointer handling lives here once.
/// `parse` maps one borrowed FFI row to an owned value, or `None` for a
/// malformed row: that row alone is rejected (and logged), the rest of the
/// push lands. `assign` stores the collected `Vec` (it runs inside the
/// state borrow and returns `changed`).
macro_rules! ffi_window_list_setter {
    (
        $(#[$attr:meta])*
        fn $name:ident($items:ident: *const $ffi_ty:ty, $count:ident: usize)
            => parse |$item:ident| $convert:expr_2021,
               assign |$state:ident, $list:ident| $assign:block
    ) => {
        $(#[$attr])*
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            handle: *mut c_void,
            $items: *const $ffi_ty,
            $count: usize,
        ) { unsafe {
            ffi_guard(stringify!($name), || (), || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                if $items.is_null() && $count > 0 {
                    return;
                }
                let rows: &[$ffi_ty] = if $count > 0 {
                    std::slice::from_raw_parts($items, $count)
                } else {
                    &[]
                };
                let parsed: Vec<Option<_>> = rows.iter().map(|$item| $convert).collect();
                let rejected = parsed.iter().filter(|row| row.is_none()).count();
                if rejected > 0 {
                    log::error!(
                        "{}: rejected {rejected} malformed row(s) of {}",
                        stringify!($name),
                        rows.len()
                    );
                }
                let $list: Vec<_> = parsed.into_iter().flatten().collect();
                let (changed, report_content_bounds): (bool, bool) = {
                    let mut state_guard = handle.state.borrow_mut();
                    let changed =
                        (move |$state: &mut WindowState| -> bool { $assign })(&mut state_guard);
                    let report = state_guard.content_bounds_report_pending;
                    state_guard.content_bounds_report_pending = false;
                    (changed, report)
                };
                if report_content_bounds {
                    WindowState::report_viewport_geometry(&handle.state);
                }
                if changed {
                    frame::notify_window(&handle);
                }
            })
        }}
    };
}

/// Tab information passed from the host. Each window receives a union of the
/// loaded profile domains it may render; active identity is per-window
/// (`tangent_gpui_window_set_active_tab`).
#[repr(C)]
pub struct TabInfo {
    /// Tab ID (UUID as 16 bytes)
    pub id: [u8; 16],
    /// Tab title (null-terminated UTF-8)
    pub title: *const c_char,
    /// Tab URL (null-terminated UTF-8)
    pub url: *const c_char,
    /// Favicon PNG bytes (may be null). Owned by the host only for the
    /// duration of the call — Rust copies before returning.
    pub favicon_png: *const u8,
    /// Length of `favicon_png` in bytes (0 when null).
    pub favicon_png_len: usize,
    /// Whether the tab's WebContents is currently loading.
    pub is_loading: bool,
    /// Whether the tab is currently producing audible sound.
    pub is_audible: bool,
    /// Whether the tab's audio is muted.
    pub is_muted: bool,
    /// Non-zero split group id: two tabs in the same side-by-side split carry
    /// the same value so the sidebar renders them as a grouped pair. 0 = the
    /// tab is not in any split. Appended last (natural alignment) to match the
    /// header's TangentTabInfo.
    pub split_group: u32,
    /// The owning space's UUID (16 bytes). The host pushes the union of the
    /// displayed profile's spaces' tabs so the space swipe can render
    /// neighbor columns; renders filter to the active space.
    pub space_id: [u8; 16],
    /// Runtime identity of the tab's owning Chromium Profile. This is the
    /// primitive profile half of live tab identity, not a conclusion derived
    /// from `space_id`. Appended LAST (append-only ABI).
    pub profile_key: *const c_char,
    /// `TANGENT_TAB_CAPTURE_*` bits: what the tab is capturing now, read from
    /// Chromium's capture indicator. Appended LAST (append-only ABI).
    pub capture_flags: u8,
    /// The tab's own NavigationController can go back / forward (a split
    /// pane's bar is its own tab's). Appended LAST, inside the padding.
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// The tab's own `security_state::SecurityLevel`.
    pub security_level: u8,
    /// The tab's own page colour, `0xRRGGBBAA` as
    /// `tangent_gpui_window_set_url_bar_color` takes it; 0 = unknown.
    pub url_bar_color: u32,
    /// The host split this tab is in stacks its panes. Appended LAST.
    pub split_stacked: bool,
    /// True when another Tangent window currently displays this live tab. Appended LAST.
    pub in_other_window: bool,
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
    /// Space identity: emoji or namespaced vector id such as `phosphor:house`.
    pub icon: *const c_char,
    /// Permanent profile UUID, also the directory name (null-terminated UTF-8)
    pub profile_id: *const c_char,
    /// Up to 3 seed colors packed as `0xRRGGBBAA`. `0` = unset. All-unset (or
    /// a leading unset) falls back to `SpaceTheme::default_dark`.
    pub seed_colors: [u32; 3],
    /// Grain (film-noise) amount, 0..=1.
    pub grain: f32,
    /// Resolved appearance: 0 = dark, 1 = light.
    pub appearance: u8,
    /// The one Glass strength, 0..=1.
    pub translucency: f32,
    /// Whether this space has a bound tab host.
    pub host_bound: u8,
}

/// One pane's placement, in window space (logical px), mirrored by
/// `TangentPaneLayout` in include/tangent_gpui.h. An absent pane or panel is
/// all zero; the divider is the gap between them.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaneLayoutInfo {
    pub page_x: i32,
    pub page_y: i32,
    pub page_w: i32,
    pub page_h: i32,
    pub devtools_x: i32,
    pub devtools_y: i32,
    pub devtools_w: i32,
    pub devtools_h: i32,
    /// `devtools_dock::CORNER_BOTTOM_LEFT` | `CORNER_BOTTOM_RIGHT` of the page card.
    pub page_corners: u32,
    /// The same, for the DevTools card.
    pub devtools_corners: u32,
}

/// The whole page placement of one viewport geometry, in window space
/// (logical px): the island and each pane in it. Crosses the FFI by pointer,
/// mirrored by `TangentPageLayout` in include/tangent_gpui.h.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageLayoutInfo {
    pub island_x: i32,
    pub island_y: i32,
    pub island_w: i32,
    pub island_h: i32,
    pub corner_radius: i32,
    pub panes: [PaneLayoutInfo; 4],
}

#[repr(C)]
pub struct ProfileInfo {
    pub key: *const c_char,
    pub name: *const c_char,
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
    /// The DURABLE tab identity this row binds (all-zero when it binds none).
    /// A fact. Whether that tab is live, and whether it is the one this window
    /// displays, are derived here from `tabs` and `active_tab_id` -- never
    /// pushed. See [`crate::state::WindowState::saved_is_loaded`].
    pub tab_id: [u8; 16],
    /// The persistent tab belongs in Favorites rather than the Saved section.
    pub is_favorite: bool,
    /// Position in the space registry's pinned prefix.
    pub favorite_index: u32,
    /// This row is a FOLDER in the space folder (its `id` is the folder
    /// node's uuid; `url` is empty). Appended LAST on both sides (append-only
    /// ABI, natural alignment).
    pub is_folder: bool,
    /// Nesting depth within the space folder (0 = direct child). With the
    /// flat depth-first push order this encodes the whole tree. Appended
    /// after `is_folder`.
    pub depth: u8,
    /// BookmarkNode `tangent.icon` value for folder rows (emoji or
    /// `phosphor:*`). Appended LAST; copied during the call.
    pub icon: *const c_char,
    /// Runtime identity of the BookmarkModel/Profile that owns this row.
    /// This cannot be reconstructed from `space_id` safely because spaces and
    /// saved rows are separate pushes and may momentarily carry different
    /// revisions during a profile rebind. Appended LAST (append-only ABI).
    pub profile_key: *const c_char,
    /// Pushed Peek badge facts. Exact 64-bit tail offsets: 112, 113, 120, 128.
    pub has_peek: bool,
    pub peek_is_loading: bool,
    pub peek_favicon_png: *const u8,
    pub peek_favicon_png_len: usize,
    /// Folder rows only: 0 an ordinary folder, 1 a saved split side by side,
    /// 2 a saved split stacked. Appended LAST.
    pub split_layout: u8,
    pub folder_open: bool,
}

#[repr(C)]
pub struct PeekInfo {
    pub generation: u64,
    pub anchor_tab_id: [u8; 16],
    pub peek_tab_id: [u8; 16],
    pub profile_key: *const c_char,
    pub title: *const c_char,
    pub url: *const c_char,
    pub favicon_png: *const u8,
    pub favicon_png_len: usize,
    pub is_loading: bool,
    pub is_audible: bool,
    pub is_muted: bool,
    /// Navigation facts for the Peek's OWN history. Appended LAST
    /// (append-only ABI).
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Where the Peek grows from: the click that opened it, in window-logical
    /// px. `has_origin` false means the host had no click to report.
    /// Appended LAST (append-only ABI).
    pub has_origin: bool,
    pub origin_x: i32,
    pub origin_y: i32,
    pub origin_width: i32,
    pub origin_height: i32,
    /// The Peek is still OPENING: no native page is attached below the card's
    /// page area yet, so the chrome paints an opaque placeholder there.
    /// Appended LAST (append-only ABI).
    pub is_opening: bool,
    /// 0xRRGGBBAA strip colour of the Peek PAGE (0 = unknown); see the header.
    pub strip_color_rgba: u32,
    /// PNG of the clicked link element's pixels at mouse-down, the card's first
    /// frame; NULL/0 when the host has none. Painted only while `is_opening`.
    /// Appended LAST (append-only ABI).
    pub origin_snapshot_png: *const u8,
    pub origin_snapshot_png_len: usize,
    /// `security_state::SecurityLevel` of the Peek's visible entry, describing
    /// `url`; see the header. Appended LAST (append-only ABI).
    pub security_level: u8,
}

/// A Reading List entry from the host. Matches `TangentReadingListEntryInfo`:
/// two char*, a bool, then an int64 — natural alignment, NOT packed.
#[repr(C)]
pub struct ReadingListEntryInfo {
    pub url: *const c_char,
    pub title: *const c_char,
    pub is_read: bool,
}

/// A History entry from the host. Matches `TangentHistoryEntryInfo` — natural
/// alignment, NOT packed.
#[repr(C)]
pub struct HistoryEntryInfo {
    pub url: *const c_char,
    pub title: *const c_char,
    pub host: *const c_char,
    pub visit_time_unix_sec: i64,
    /// The archive record of the visit's tab; null when it wasn't archived.
    pub archived_id: *const c_char,
    pub archived_unix_sec: i64,
}

/// One download row from the host, for both download pushes. Field order and
/// natural alignment MUST match `TangentDownloadRowInfo` (NOT packed). Strings
/// are only valid during the call — copy.
#[repr(C)]
pub struct DownloadRowInfo {
    pub filename: *const c_char,
    pub kind: *const c_char,
    pub host: *const c_char,
    pub time_unix_sec: i64,
    pub id: u32,
    /// 80px PNG: an image's middle or the file's icon (null/0 until the host
    /// has it).
    /// Appended LAST (ABI evolution rule); bytes only valid during the call.
    pub icon_png: *const u8,
    pub icon_png_len: usize,
    pub received_bytes: i64,
    /// Expected size; `<= 0` when the host does not know it.
    pub total_bytes: i64,
    /// `TANGENT_DOWNLOAD_STATE_*`.
    pub state: u8,
    /// `TANGENT_DOWNLOAD_ACTION_*` bits: the commands the host accepts now.
    pub actions: u8,
    /// Why a held download waits, in Chromium's words; empty for any other.
    /// Appended LAST (ABI evolution rule).
    pub reason: *const c_char,
}

/// An image file's picture for its Media tile. Matches
/// `TangentMediaPictureInfo` (NOT packed); bytes only valid during the call.
#[repr(C)]
pub struct MediaPictureInfo {
    pub id: u32,
    pub png: *const u8,
    pub png_len: usize,
}

/// `TANGENT_DOWNLOAD_STATE_IN_PROGRESS`.
const DOWNLOAD_STATE_IN_PROGRESS: u8 = 0;
/// `TANGENT_DOWNLOAD_STATE_PAUSED`.
const DOWNLOAD_STATE_PAUSED: u8 = 1;
/// `TANGENT_DOWNLOAD_STATE_COMPLETE`.
const DOWNLOAD_STATE_COMPLETE: u8 = 2;
/// `TANGENT_DOWNLOAD_STATE_CANCELLED`.
const DOWNLOAD_STATE_CANCELLED: u8 = 3;
/// `TANGENT_DOWNLOAD_STATE_INTERRUPTED`.
const DOWNLOAD_STATE_INTERRUPTED: u8 = 4;
const DOWNLOAD_STATE_HELD: u8 = 5;
/// `TANGENT_DOWNLOAD_ACTION_PAUSE`.
const DOWNLOAD_ACTION_PAUSE: u8 = 1 << 0;
/// `TANGENT_DOWNLOAD_ACTION_RESUME`.
const DOWNLOAD_ACTION_RESUME: u8 = 1 << 1;
/// `TANGENT_DOWNLOAD_ACTION_CANCEL`.
const DOWNLOAD_ACTION_CANCEL: u8 = 1 << 2;
/// `TANGENT_DOWNLOAD_ACTION_RETRY`.
const DOWNLOAD_ACTION_RETRY: u8 = 1 << 3;
/// `TANGENT_DOWNLOAD_ACTION_KEEP`.
const DOWNLOAD_ACTION_KEEP: u8 = 1 << 4;
/// `TANGENT_DOWNLOAD_ACTION_DISCARD`.
const DOWNLOAD_ACTION_DISCARD: u8 = 1 << 5;

/// A download row, or `None` when the host sent a state or an action bit
/// this build does not know: guessing would draw a control the host refuses.
unsafe fn download_row_from_ffi(row: &DownloadRowInfo) -> Option<crate::state::DownloadRow> {
    use crate::state::{DownloadActions, DownloadState};
    let state = match row.state {
        DOWNLOAD_STATE_IN_PROGRESS => DownloadState::InProgress,
        DOWNLOAD_STATE_PAUSED => DownloadState::Paused,
        DOWNLOAD_STATE_COMPLETE => DownloadState::Complete,
        DOWNLOAD_STATE_CANCELLED => DownloadState::Cancelled,
        DOWNLOAD_STATE_INTERRUPTED => DownloadState::Interrupted,
        DOWNLOAD_STATE_HELD => DownloadState::Held,
        _ => return None,
    };
    let known = DOWNLOAD_ACTION_PAUSE
        | DOWNLOAD_ACTION_RESUME
        | DOWNLOAD_ACTION_CANCEL
        | DOWNLOAD_ACTION_RETRY;
    // Only a held download has a question to answer.
    let answers = if state == DownloadState::Held {
        DOWNLOAD_ACTION_KEEP | DOWNLOAD_ACTION_DISCARD
    } else {
        0
    };
    if row.actions & !(known | answers) != 0 {
        return None;
    }
    let actions = DownloadActions {
        pause: row.actions & DOWNLOAD_ACTION_PAUSE != 0,
        resume: row.actions & DOWNLOAD_ACTION_RESUME != 0,
        cancel: row.actions & DOWNLOAD_ACTION_CANCEL != 0,
        retry: row.actions & DOWNLOAD_ACTION_RETRY != 0,
        keep: row.actions & DOWNLOAD_ACTION_KEEP != 0,
        discard: row.actions & DOWNLOAD_ACTION_DISCARD != 0,
    };
    Some(crate::state::DownloadRow {
        filename: unsafe { c_str_to_string(row.filename) },
        kind: unsafe { c_str_to_string(row.kind) },
        host: unsafe { c_str_to_string(row.host) },
        time_unix_sec: row.time_unix_sec,
        id: row.id,
        icon_png: unsafe { copy_png(row.icon_png, row.icon_png_len) },
        received_bytes: row.received_bytes.max(0),
        total_bytes: (row.total_bytes > 0).then_some(row.total_bytes),
        state,
        actions,
        reason: unsafe { c_str_to_string(row.reason) },
    })
}

/// Parse a host row array; malformed rows are dropped and logged, like
/// `ffi_window_list_setter!`. `None` for a null array with a nonzero count.
unsafe fn download_rows_from_ffi(
    name: &str,
    rows: *const DownloadRowInfo,
    count: usize,
) -> Option<Vec<crate::state::DownloadRow>> {
    if rows.is_null() && count > 0 {
        return None;
    }
    let rows: &[DownloadRowInfo] = if count > 0 {
        unsafe { std::slice::from_raw_parts(rows, count) }
    } else {
        &[]
    };
    let parsed: Vec<_> = rows
        .iter()
        .filter_map(|row| unsafe { download_row_from_ffi(row) })
        .collect();
    if parsed.len() != rows.len() {
        log::error!(
            "{name}: rejected {} malformed row(s) of {}",
            rows.len() - parsed.len(),
            rows.len()
        );
    }
    Some(parsed)
}

/// An extension toolbar action from the host. Matches
/// `TangentExtensionActionInfo`: two char*, a byte pointer + length, a char*,
/// then a trailing bool — natural alignment, NOT packed.
#[repr(C)]
pub struct ExtensionActionInfo {
    pub id: *const c_char,
    pub title: *const c_char,
    pub icon_png: *const u8,
    pub icon_png_len: usize,
    pub badge: *const c_char,
    pub pinned: bool,
}

pub const INSTALLED_EXTENSION_ENABLED: u32 = 1 << 0;
pub const INSTALLED_EXTENSION_PINNED: u32 = 1 << 1;
pub const INSTALLED_EXTENSION_CAN_PIN: u32 = 1 << 2;
pub const INSTALLED_EXTENSION_IS_UNPACKED: u32 = 1 << 3;
pub const INSTALLED_EXTENSION_CAN_DISABLE: u32 = 1 << 4;
pub const INSTALLED_EXTENSION_CAN_UNINSTALL: u32 = 1 << 5;

/// An installed extension from the host, powering `tangent://extensions`.
/// Matches `TangentInstalledExtensionInfo`: five pointers, a length, then a
/// u32 flags bitmask — natural alignment (size 56, align 8), NOT packed.
#[repr(C)]
pub struct InstalledExtensionInfo {
    pub id: *const c_char,
    pub name: *const c_char,
    pub version: *const c_char,
    pub description: *const c_char,
    pub icon_png: *const u8,
    pub icon_png_len: usize,
    pub flags: u32,
}

/// `TangentSitePermissionInfo`: two u32, two char* -- natural alignment.
#[repr(C)]
pub struct SitePermissionInfo {
    pub kind: u32,
    pub flags: u32,
    pub title: *const c_char,
    pub state: *const c_char,
}

pub const SITE_PERMISSION_ON: u32 = 1 << 0;
pub const SITE_PERMISSION_SETTABLE: u32 = 1 << 1;
pub const SITE_PERMISSION_IN_USE: u32 = 1 << 2;

/// `TangentSiteControlsInfo`: a u64, two pointers, a length, an i32, two
/// u8 and three bools -- natural alignment, NOT packed.
#[repr(C)]
pub struct SiteControlsInfo {
    pub generation: u64,
    pub site: *const c_char,
    pub permissions: *const SitePermissionInfo,
    pub permission_count: usize,
    pub cookie_sites_allowed: i32,
    pub security_level: u8,
    pub cookies: u8,
    pub cookies_enforced: bool,
    pub engine_remembered: bool,
    pub engine_switchable: bool,
}

#[cfg(test)]
mod site_controls_tests;

/// Copy one host push of site-menu facts. Host input is hostile: an unknown
/// cookie state reads as no control, an unknown kind as `Other`, an unknown
/// level as neutral.
///
/// # Safety
/// `info` is null or points to a valid `SiteControlsInfo` whose strings and
/// `permissions` (`permission_count` rows) are valid for the call.
unsafe fn site_controls_from_ffi(
    info: *const SiteControlsInfo,
) -> Option<crate::state::SiteControls> {
    use crate::state::{SiteControls, SiteCookies, SitePermission};
    let info = unsafe { info.as_ref() }?;
    let rows: &[SitePermissionInfo] = if info.permissions.is_null() || info.permission_count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(info.permissions, info.permission_count) }
    };
    Some(SiteControls {
        generation: info.generation,
        site: unsafe { c_str_to_string(info.site) },
        security_level: crate::state::SecurityLevel::from_host(info.security_level),
        cookies: match info.cookies {
            1 => SiteCookies::Blocked,
            2 => SiteCookies::Allowed,
            _ => SiteCookies::Hidden,
        },
        cookies_enforced: info.cookies_enforced,
        cookie_sites_allowed: u32::try_from(info.cookie_sites_allowed).ok(),
        engine_remembered: info.engine_remembered,
        engine_switchable: info.engine_switchable,
        permissions: rows
            .iter()
            .map(|row| SitePermission {
                kind: crate::surfaces::PermissionKind::from_wire(row.kind),
                title: unsafe { c_str_to_string(row.title) },
                state: unsafe { c_str_to_string(row.state) },
                on: row.flags & SITE_PERMISSION_ON != 0,
                settable: row.flags & SITE_PERMISSION_SETTABLE != 0,
                in_use: row.flags & SITE_PERMISSION_IN_USE != 0,
            })
            .collect(),
    })
}

/// One per-kind entry of a [`SurfaceInfo`] row. Matches `TangentSurfaceItem`:
/// two u32, a u64, a pointer -- natural alignment, NOT packed.
#[repr(C)]
pub struct SurfaceItemInfo {
    pub kind: u32,
    pub flags: u32,
    pub key: u64,
    pub text: *const c_char,
    pub png: *const u8,
    pub png_len: usize,
}

/// One command-table binding for the host. Matches
/// `TangentCommandBindingInfo`: i32, u16, two u8, a pointer -- natural
/// alignment, NOT packed.
#[repr(C)]
pub struct CommandBindingInfo {
    pub command: i32,
    pub key_code: u16,
    pub modifiers: u8,
    pub menu: u8,
    pub title: *const c_char,
}

/// `TangentFrameTickResult`: three bools then a u32 -- natural alignment, NOT
/// packed.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTickResult {
    pub alive: bool,
    pub mutated_ca: bool,
    pub wants_next_vsync: bool,
    pub wake_in_ms: u32,
}

/// One live owned surface from the host. Matches
/// `TangentSurfaceInfo`: one row shape for every surface kind; `kind` says how
/// the generic fields read, and [`surface_from_ffi`] parses each kind into
/// typed facts. u64, three u32, six pointers, a usize, a pointer, a usize --
/// natural alignment, NOT packed.
#[repr(C)]
pub struct SurfaceInfo {
    pub id: u64,
    pub pane: u32,
    pub kind: u32,
    pub flags: u32,
    pub origin: *const c_char,
    pub secondary_origin: *const c_char,
    pub title: *const c_char,
    pub primary_label: *const c_char,
    pub secondary_label: *const c_char,
    pub items: *const SurfaceItemInfo,
    pub item_count: usize,
    pub icon_png: *const u8,
    pub icon_png_len: usize,
}

/// `TANGENT_SURFACE_PANE_LEADING`.
const SURFACE_PANE_LEADING: u32 = 0;
/// `TANGENT_SURFACE_PANE_TRAILING`.
const SURFACE_PANE_TRAILING: u32 = 1;
/// `TANGENT_SURFACE_PANE_PEEK`.
const SURFACE_PANE_PEEK: u32 = 2;
const SURFACE_PANE_THIRD: u32 = 3;
const SURFACE_PANE_FOURTH: u32 = 4;
/// `TANGENT_SURFACE_KIND_PERMISSION`.
const SURFACE_KIND_PERMISSION: u32 = 1;
/// `TANGENT_SURFACE_KIND_EXTENSION_INSTALL`.
const SURFACE_KIND_EXTENSION_INSTALL: u32 = 2;
const SURFACE_KIND_FEDCM: u32 = 11;
const SURFACE_KIND_ADDRESS_SAVE: u32 = 12;
const SURFACE_FLAG_ADDRESS_UPDATE: u32 = 1;
const SURFACE_FLAG_ADDRESS_ACCOUNT: u32 = 2;
const SURFACE_FLAG_ADDRESS_MIGRATION: u32 = 4;
/// `TANGENT_SURFACE_KIND_DEVICE_CHOOSER`.
const SURFACE_KIND_DEVICE_CHOOSER: u32 = 3;
/// `TANGENT_SURFACE_KIND_HTTP_AUTH`.
const SURFACE_KIND_HTTP_AUTH: u32 = 4;
/// `TANGENT_SURFACE_KIND_DOWNLOAD_WARNING`.
const SURFACE_KIND_DOWNLOAD_WARNING: u32 = 5;
/// `TANGENT_SURFACE_KIND_INFOBAR`.
const SURFACE_KIND_INFOBAR: u32 = 6;
/// `TANGENT_SURFACE_KIND_FIND`.
const SURFACE_KIND_FIND: u32 = 7;
/// `TANGENT_SURFACE_KIND_PASSWORD_SAVE`.
const SURFACE_KIND_PASSWORD_SAVE: u32 = 8;
/// `TANGENT_SURFACE_KIND_SAD_TAB`.
const SURFACE_KIND_SAD_TAB: u32 = 9;
/// `TANGENT_SURFACE_KIND_CONTENT_CHIP`.
const SURFACE_KIND_CONTENT_CHIP: u32 = 10;
/// `TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION`.
const SURFACE_ITEM_EXTENSION_PERMISSION: u32 = 0;
/// `TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL`.
const SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL: u32 = 1;
/// `TANGENT_SURFACE_ITEM_CHOOSER_OPTION`.
const SURFACE_ITEM_CHOOSER_OPTION: u32 = 2;
/// `TANGENT_SURFACE_ITEM_CHOOSER_EMPTY_TEXT`.
const SURFACE_ITEM_CHOOSER_EMPTY_TEXT: u32 = 3;
/// `TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE`.
const SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE: u32 = 4;
/// `TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_LINK`.
const SURFACE_ITEM_CHOOSER_ADAPTER_LINK: u32 = 5;
/// `TANGENT_SURFACE_ITEM_AUTH_SAVED_CREDENTIAL`.
const SURFACE_ITEM_AUTH_SAVED_CREDENTIAL: u32 = 6;
/// `TANGENT_SURFACE_ITEM_DOWNLOAD_*`.
const SURFACE_ITEM_DOWNLOAD_SUMMARY: u32 = 7;
const SURFACE_ITEM_DOWNLOAD_DETAIL: u32 = 8;
const SURFACE_ITEM_DOWNLOAD_ACTION: u32 = 9;
/// `TANGENT_SURFACE_ITEM_INFOBAR_*`.
const SURFACE_ITEM_INFOBAR_MESSAGE: u32 = 10;
const SURFACE_ITEM_INFOBAR_LINK: u32 = 11;
/// `TANGENT_SURFACE_ITEM_FIND_*`.
const SURFACE_ITEM_FIND_TEXT: u32 = 12;
const SURFACE_ITEM_FIND_FOCUS: u32 = 13;
const SURFACE_ITEM_FIND_MATCHES: u32 = 14;
const SURFACE_ITEM_FIND_ACTIVE: u32 = 15;
/// `TANGENT_SURFACE_ITEM_PASSWORD_*`.
const SURFACE_ITEM_PASSWORD_USERNAME: u32 = 16;
const SURFACE_ITEM_PASSWORD_ACTION: u32 = 17;
/// `TANGENT_SURFACE_ITEM_SAD_TAB_*`.
const SURFACE_ITEM_SAD_TAB_MESSAGE: u32 = 18;
const SURFACE_ITEM_SAD_TAB_SUB_MESSAGE: u32 = 19;
const SURFACE_ITEM_SAD_TAB_ERROR_CODE: u32 = 20;
const SURFACE_ITEM_SAD_TAB_LINK: u32 = 21;
/// `TANGENT_SURFACE_ITEM_CHIP_*`.
const SURFACE_ITEM_CHIP_TOOLTIP: u32 = 22;
const SURFACE_ITEM_CHIP_MESSAGE: u32 = 23;
const SURFACE_ITEM_CHIP_ENTRY: u32 = 24;
const SURFACE_ITEM_CHIP_MANAGE: u32 = 25;
const SURFACE_ITEM_CHIP_DONE: u32 = 26;
/// `TANGENT_SURFACE_ITEM_SIGN_IN_*`.
const SURFACE_ITEM_SIGN_IN_ACCOUNT: u32 = 27;
const SURFACE_ITEM_SIGN_IN_ADDRESS: u32 = 28;
const SURFACE_ITEM_SIGN_IN_AT: u32 = 29;
const SURFACE_ITEM_SIGN_IN_SHARES: u32 = 30;
const SURFACE_ITEM_SIGN_IN_PRIVACY: u32 = 31;
const SURFACE_ITEM_SIGN_IN_TERMS: u32 = 32;
const SURFACE_ITEM_SIGN_IN_CONTINUE: u32 = 33;
const SURFACE_ITEM_SIGN_IN_OTHER: u32 = 34;
const SURFACE_ITEM_SIGN_IN_LOGIN: u32 = 35;
const SURFACE_ITEM_SIGN_IN_DETAILS: u32 = 36;
const SURFACE_ITEM_SIGN_IN_PROVIDER: u32 = 37;
/// `TANGENT_SURFACE_ITEM_FLAG_LAST_USED`.
const SURFACE_ITEM_FLAG_LAST_USED: u32 = 1 << 0;
/// `TANGENT_SURFACE_SIGN_IN_*`: a sign-in card's flags.
const SURFACE_SIGN_IN_CHOOSE: u32 = 0;
const SURFACE_SIGN_IN_CONFIRM: u32 = 1;
const SURFACE_SIGN_IN_VERIFYING: u32 = 2;
const SURFACE_SIGN_IN_CONNECTING: u32 = 3;
const SURFACE_SIGN_IN_SIGNED_OUT: u32 = 4;
const SURFACE_SIGN_IN_FAILED: u32 = 5;
const SURFACE_SIGN_IN_STATE_MASK: u32 = 0xF;
const SURFACE_SIGN_IN_CONTEXT_SHIFT: u32 = 4;
const SURFACE_SIGN_IN_CONTEXT_MASK: u32 = 0x3;
/// `TANGENT_SURFACE_ITEM_FLAG_CONNECTED`.
const SURFACE_ITEM_FLAG_CONNECTED: u32 = 1 << 0;
/// `TANGENT_SURFACE_ITEM_FLAG_PAIRED`.
const SURFACE_ITEM_FLAG_PAIRED: u32 = 1 << 1;
/// `TANGENT_SURFACE_ITEM_FLAG_PROMINENT`.
const SURFACE_ITEM_FLAG_PROMINENT: u32 = 1 << 2;
/// `TANGENT_SURFACE_ITEM_SIGNAL_SHIFT` / `_MASK`.
const SURFACE_ITEM_SIGNAL_SHIFT: u32 = 8;
const SURFACE_ITEM_SIGNAL_MASK: u32 = 0xF;
const SURFACE_FLAG_EXTENSION_INSTALLING: u32 = 1 << 0;
const SURFACE_FLAG_EXTENSION_INSTALLED: u32 = 1 << 1;
const SURFACE_FLAG_EXTENSION_FAILED: u32 = 1 << 2;

/// `TANGENT_SURFACE_FLAG_PERMISSION_ALLOW_ONCE`.
const SURFACE_FLAG_PERMISSION_ALLOW_ONCE: u32 = 1 << 0;
/// `TANGENT_SURFACE_FLAG_PERMISSION_QUIET`.
const SURFACE_FLAG_PERMISSION_QUIET: u32 = 1 << 1;
/// `TANGENT_SURFACE_FLAG_CHOOSER_*`.
const SURFACE_FLAG_CHOOSER_MULTIPLE: u32 = 1 << 0;
const SURFACE_FLAG_CHOOSER_CHOOSABLE: u32 = 1 << 1;
const SURFACE_FLAG_CHOOSER_OK_WITHOUT_CHOICE: u32 = 1 << 2;
const SURFACE_FLAG_CHOOSER_RESCAN: u32 = 1 << 3;
const SURFACE_FLAG_CHOOSER_SEARCHING: u32 = 1 << 4;
const SURFACE_FLAG_CHOOSER_ADAPTER_OFF: u32 = 1 << 5;
const SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED: u32 = 1 << 6;
/// `TANGENT_SURFACE_FLAG_AUTH_*`.
const SURFACE_FLAG_AUTH_PROXY: u32 = 1 << 0;
const SURFACE_FLAG_AUTH_NOT_PRIVATE: u32 = 1 << 1;
/// `TANGENT_SURFACE_FLAG_CHIP_*`.
const SURFACE_FLAG_CHIP_MODIFIABLE: u32 = 1 << 2;
const SURFACE_FLAG_CHIP_OPEN: u32 = 1 << 3;
const SURFACE_FLAG_CHIP_ALLOW_SELECTED: u32 = 1 << 4;
/// `TANGENT_SURFACE_FLAG_INFOBAR_CLOSEABLE`.
const SURFACE_FLAG_INFOBAR_CLOSEABLE: u32 = 1 << 0;
/// `TANGENT_SURFACE_FLAG_FIND_FINAL`.
const SURFACE_FLAG_FIND_FINAL: u32 = 1 << 0;

/// One owned copy of a [`SurfaceItemInfo`].
struct SurfaceItem {
    kind: u32,
    flags: u32,
    key: u64,
    text: String,
    png: Option<crate::state::Png>,
}

/// The row's items. A non-zero count with a null array is malformed: `None`,
/// and the row is dropped.
///
/// # Safety
/// `info.items` holds `item_count` valid entries (host contract).
unsafe fn surface_items(info: &SurfaceInfo) -> Option<Vec<SurfaceItem>> {
    let count = info.item_count;
    if count == 0 {
        return Some(Vec::new());
    }
    if info.items.is_null() {
        return None;
    }
    let items = unsafe { std::slice::from_raw_parts(info.items, count) };
    Some(
        items
            .iter()
            .map(|item| SurfaceItem {
                kind: item.kind,
                flags: item.flags,
                key: item.key,
                text: unsafe { c_str_to_string(item.text) },
                png: unsafe { copy_png(item.png, item.png_len) },
            })
            .collect(),
    )
}

/// A sign-in row's facts, or `None` when malformed: an unknown state, item or
/// field, an answer without a key or with another's, or an account's address
/// without its account.
///
/// # Safety
/// As [`surface_from_ffi`].
unsafe fn sign_in_from_ffi(info: &SurfaceInfo) -> Option<surfaces::SignIn> {
    use surfaces::{SharedField, SignIn, SignInAccount, SignInReason, SignInState};
    if info.flags >> (SURFACE_SIGN_IN_CONTEXT_SHIFT + 2) != 0 {
        return None;
    }
    let mut sheet = SignIn {
        state: match info.flags & SURFACE_SIGN_IN_STATE_MASK {
            SURFACE_SIGN_IN_CHOOSE => SignInState::Choose,
            SURFACE_SIGN_IN_CONFIRM => SignInState::Confirm,
            SURFACE_SIGN_IN_VERIFYING => SignInState::Verifying,
            SURFACE_SIGN_IN_CONNECTING => SignInState::Connecting,
            SURFACE_SIGN_IN_SIGNED_OUT => SignInState::SignedOut,
            SURFACE_SIGN_IN_FAILED => SignInState::Failed,
            _ => return None,
        },
        reason: match info.flags >> SURFACE_SIGN_IN_CONTEXT_SHIFT & SURFACE_SIGN_IN_CONTEXT_MASK {
            0 => SignInReason::SignIn,
            1 => SignInReason::SignUp,
            2 => SignInReason::Use,
            _ => SignInReason::Continue,
        },
        site: unsafe { c_str_to_string(info.origin) },
        embedder: unsafe { c_str_to_string(info.secondary_origin) },
        site_icon: unsafe { copy_png(info.icon_png, info.icon_png_len) },
        provider: String::new(),
        provider_icon: None,
        accounts: Vec::new(),
        shares: Vec::new(),
        privacy: None,
        terms: None,
        proceed: None,
        first_name: String::new(),
        logins: Vec::new(),
        others: Vec::new(),
        details: None,
    };
    for item in unsafe { surface_items(info) }? {
        let answer = (item.key != 0).then_some(item.key);
        match item.kind {
            SURFACE_ITEM_SIGN_IN_ACCOUNT => sheet.accounts.push(SignInAccount {
                key: item.key,
                name: item.text,
                address: String::new(),
                provider: String::new(),
                last_used: item.flags & SURFACE_ITEM_FLAG_LAST_USED != 0,
                picture: item.png,
            }),
            SURFACE_ITEM_SIGN_IN_ADDRESS => sheet.accounts.last_mut()?.address = item.text,
            SURFACE_ITEM_SIGN_IN_AT => sheet.accounts.last_mut()?.provider = item.text,
            SURFACE_ITEM_SIGN_IN_SHARES => sheet.shares.push(match item.flags {
                0 => SharedField::Name,
                1 => SharedField::Email,
                2 => SharedField::Username,
                3 => SharedField::Phone,
                4 => SharedField::Picture,
                _ => return None,
            }),
            SURFACE_ITEM_SIGN_IN_PRIVACY => sheet.privacy = Some(answer?),
            SURFACE_ITEM_SIGN_IN_TERMS => sheet.terms = Some(answer?),
            SURFACE_ITEM_SIGN_IN_CONTINUE => {
                sheet.proceed = Some(answer?);
                sheet.first_name = item.text;
            }
            SURFACE_ITEM_SIGN_IN_OTHER => sheet.others.push((answer?, item.text)),
            SURFACE_ITEM_SIGN_IN_LOGIN => sheet.logins.push((answer?, item.text)),
            SURFACE_ITEM_SIGN_IN_DETAILS => sheet.details = Some(answer?),
            SURFACE_ITEM_SIGN_IN_PROVIDER => {
                sheet.provider = item.text;
                sheet.provider_icon = item.png;
            }
            _ => return None,
        }
    }
    let mut keys = sheet.keys();
    let count = keys.len();
    keys.sort_unstable();
    keys.dedup();
    (keys.len() == count && !sheet.site.is_empty()).then_some(sheet)
}

/// A device-chooser row's facts, or `None` when malformed (an unknown item,
/// an unchoosable key, a repeated key, or two adapter states at once).
///
/// # Safety
/// As [`surface_from_ffi`].
unsafe fn device_chooser_from_ffi(info: &SurfaceInfo) -> Option<surfaces::DeviceChooser> {
    use surfaces::{AdapterNote, ChooserAdapter, ChooserOption, DeviceChooser};
    let mut options: Vec<ChooserOption> = Vec::new();
    let mut empty_text = String::new();
    let mut note = AdapterNote::default();
    for item in unsafe { surface_items(info) }? {
        match item.kind {
            SURFACE_ITEM_CHOOSER_OPTION => {
                if item.key == 0 || options.iter().any(|o| o.key == item.key) {
                    return None;
                }
                let signal = (item.flags >> SURFACE_ITEM_SIGNAL_SHIFT) & SURFACE_ITEM_SIGNAL_MASK;
                options.push(ChooserOption {
                    key: item.key,
                    label: item.text,
                    connected: item.flags & SURFACE_ITEM_FLAG_CONNECTED != 0,
                    paired: item.flags & SURFACE_ITEM_FLAG_PAIRED != 0,
                    signal: match signal {
                        0 => None,
                        1..=5 => Some((signal - 1) as u8),
                        _ => return None,
                    },
                });
            }
            SURFACE_ITEM_CHOOSER_EMPTY_TEXT => empty_text = item.text,
            SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE => note.message = item.text,
            SURFACE_ITEM_CHOOSER_ADAPTER_LINK => note.link = item.text,
            _ => return None,
        }
    }
    let adapter = match (
        info.flags & SURFACE_FLAG_CHOOSER_ADAPTER_OFF != 0,
        info.flags & SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED != 0,
    ) {
        (false, false) => ChooserAdapter::Ready,
        (true, false) => ChooserAdapter::Off(note),
        (false, true) => ChooserAdapter::Unauthorized(note),
        (true, true) => return None,
    };
    Some(DeviceChooser {
        title: unsafe { c_str_to_string(info.title) },
        options,
        empty_text,
        ok_label: unsafe { c_str_to_string(info.primary_label) },
        cancel_label: unsafe { c_str_to_string(info.secondary_label) },
        multiple: info.flags & SURFACE_FLAG_CHOOSER_MULTIPLE != 0,
        choosable: info.flags & SURFACE_FLAG_CHOOSER_CHOOSABLE != 0,
        ok_without_choice: info.flags & SURFACE_FLAG_CHOOSER_OK_WITHOUT_CHOICE != 0,
        rescan: info.flags & SURFACE_FLAG_CHOOSER_RESCAN != 0,
        searching: info.flags & SURFACE_FLAG_CHOOSER_SEARCHING != 0,
        adapter,
    })
}

/// An HTTP auth row's facts, or `None` when malformed (an unknown item, an
/// unchoosable credential, or more than one).
///
/// # Safety
/// As [`surface_from_ffi`].
unsafe fn http_auth_from_ffi(info: &SurfaceInfo) -> Option<surfaces::HttpAuth> {
    let mut saved = None;
    for item in unsafe { surface_items(info) }? {
        if item.kind != SURFACE_ITEM_AUTH_SAVED_CREDENTIAL || item.key == 0 || saved.is_some() {
            return None;
        }
        saved = Some(surfaces::SavedCredential {
            key: item.key,
            username: item.text,
        });
    }
    Some(surfaces::HttpAuth {
        origin: unsafe { c_str_to_string(info.origin) },
        proxy: info.flags & SURFACE_FLAG_AUTH_PROXY != 0,
        not_private: info.flags & SURFACE_FLAG_AUTH_NOT_PRIVATE != 0,
        saved,
    })
}

/// A download warning row: one summary, at most one detail, then Chromium's
/// buttons, in that order. A row with no button, a repeated or unchoosable
/// key, or a foreign item is malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn download_warning_from_ffi(info: &SurfaceInfo) -> Option<surfaces::DownloadWarning> {
    let mut summary = None;
    let mut detail = None;
    let mut actions: Vec<surfaces::SurfaceButton> = Vec::new();
    for item in unsafe { surface_items(info) }? {
        match item.kind {
            SURFACE_ITEM_DOWNLOAD_SUMMARY if summary.is_none() => summary = Some(item.text),
            SURFACE_ITEM_DOWNLOAD_DETAIL
                if summary.is_some() && detail.is_none() && actions.is_empty() =>
            {
                detail = Some(item.text)
            }
            SURFACE_ITEM_DOWNLOAD_ACTION
                if summary.is_some()
                    && item.key != 0
                    && !actions.iter().any(|action| action.key == item.key) =>
            {
                actions.push(surfaces::SurfaceButton {
                    key: item.key,
                    label: item.text,
                    prominent: item.flags & SURFACE_ITEM_FLAG_PROMINENT != 0,
                })
            }
            _ => return None,
        }
    }
    if actions.is_empty() {
        return None;
    }
    Some(surfaces::DownloadWarning {
        file_name: unsafe { c_str_to_string(info.title) },
        summary: summary?,
        detail,
        actions,
    })
}

/// A password save row: at most one username, then Chromium's buttons, in
/// that order. A row with no button, a repeated or unchoosable key, or a
/// foreign item is malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn password_save_from_ffi(info: &SurfaceInfo) -> Option<surfaces::PasswordSave> {
    let mut username = None;
    let mut actions: Vec<surfaces::SurfaceButton> = Vec::new();
    for item in unsafe { surface_items(info) }? {
        match item.kind {
            SURFACE_ITEM_PASSWORD_USERNAME if username.is_none() && actions.is_empty() => {
                username = Some(item.text)
            }
            SURFACE_ITEM_PASSWORD_ACTION
                if item.key != 0 && !actions.iter().any(|action| action.key == item.key) =>
            {
                actions.push(surfaces::SurfaceButton {
                    key: item.key,
                    label: item.text,
                    prominent: item.flags & SURFACE_ITEM_FLAG_PROMINENT != 0,
                })
            }
            _ => return None,
        }
    }
    if actions.is_empty() {
        return None;
    }
    let federation = unsafe { c_str_to_string(info.secondary_origin) };
    Some(surfaces::PasswordSave {
        title: unsafe { c_str_to_string(info.title) },
        origin: unsafe { c_str_to_string(info.origin) },
        username,
        federation: (!federation.is_empty()).then_some(federation),
        actions,
    })
}

/// An infobar row: one message, then at most one link. Anything else is
/// malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn infobar_from_ffi(info: &SurfaceInfo) -> Option<surfaces::InfoBar> {
    let mut items = unsafe { surface_items(info) }?.into_iter();
    let message = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_INFOBAR_MESSAGE => item.text,
        _ => return None,
    };
    let link = match items.next() {
        None => None,
        Some(item) if item.kind == SURFACE_ITEM_INFOBAR_LINK => Some(item.text),
        Some(_) => return None,
    };
    if items.next().is_some() {
        return None;
    }
    let label = |text: *const c_char| {
        let text = unsafe { c_str_to_string(text) };
        (!text.is_empty()).then_some(text)
    };
    Some(surfaces::InfoBar {
        title: label(info.title),
        message,
        link,
        ok_label: label(info.primary_label),
        cancel_label: label(info.secondary_label),
        closeable: info.flags & SURFACE_FLAG_INFOBAR_CLOSEABLE != 0,
    })
}

/// A sad tab row: the message, the advice lines, the error code, then the
/// link. Anything else, or no button, is malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn sad_tab_from_ffi(info: &SurfaceInfo) -> Option<surfaces::SadTab> {
    let mut items = unsafe { surface_items(info) }?.into_iter().peekable();
    let message = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_SAD_TAB_MESSAGE => item.text,
        _ => return None,
    };
    let mut advice = Vec::new();
    while let Some(item) = items.next_if(|item| item.kind == SURFACE_ITEM_SAD_TAB_SUB_MESSAGE) {
        advice.push(item.text);
    }
    let error_code = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_SAD_TAB_ERROR_CODE => item.text,
        _ => return None,
    };
    let link = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_SAD_TAB_LINK => item.text,
        _ => return None,
    };
    let button_label = unsafe { c_str_to_string(info.primary_label) };
    if items.next().is_some() || button_label.is_empty() {
        return None;
    }
    Some(surfaces::SadTab {
        title: unsafe { c_str_to_string(info.title) },
        message,
        advice,
        error_code,
        button_label,
        link,
    })
}

/// A content chip row. Closed: the tooltip alone, no title, labels or flags
/// but BLOCKED. Open: the tooltip, at most one message, the entries, at most
/// one manage label, at most one done label; the choice is both labels or
/// neither. Anything else is malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn content_chip_from_ffi(info: &SurfaceInfo) -> Option<surfaces::ContentChip> {
    let mut items = unsafe { surface_items(info) }?.into_iter().peekable();
    let tooltip = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_CHIP_TOOLTIP => item.text,
        _ => return None,
    };
    let title = unsafe { c_str_to_string(info.title) };
    let allow_label = unsafe { c_str_to_string(info.primary_label) };
    let block_label = unsafe { c_str_to_string(info.secondary_label) };
    if info.flags & SURFACE_FLAG_CHIP_OPEN == 0 {
        let closed = items.next().is_none()
            && title.is_empty()
            && allow_label.is_empty()
            && block_label.is_empty()
            && info.flags == 0;
        return closed.then_some(surfaces::ContentChip {
            tooltip,
            bubble: None,
        });
    }
    let message = items
        .next_if(|item| item.kind == SURFACE_ITEM_CHIP_MESSAGE)
        .map(|item| item.text);
    let mut entries = Vec::new();
    while let Some(item) = items.next_if(|item| item.kind == SURFACE_ITEM_CHIP_ENTRY) {
        if item.key == 0 {
            return None;
        }
        entries.push(surfaces::ChipEntry {
            key: item.key,
            title: item.text,
        });
    }
    let manage = items
        .next_if(|item| item.kind == SURFACE_ITEM_CHIP_MANAGE)
        .map(|item| item.text);
    let done = items
        .next_if(|item| item.kind == SURFACE_ITEM_CHIP_DONE)
        .map(|item| item.text);
    if items.next().is_some() {
        return None;
    }
    let choice = match (allow_label.is_empty(), block_label.is_empty()) {
        (true, true) => None,
        (false, false) => Some(surfaces::ChipChoice {
            allow_label,
            block_label,
            allow_selected: info.flags & SURFACE_FLAG_CHIP_ALLOW_SELECTED != 0,
            modifiable: info.flags & SURFACE_FLAG_CHIP_MODIFIABLE != 0,
        }),
        _ => return None,
    };
    Some(surfaces::ContentChip {
        tooltip,
        bubble: Some(surfaces::ChipBubble {
            title,
            message,
            entries,
            choice,
            manage,
            done,
        }),
    })
}

/// A find row: the text, the focus count, then the match count and the active
/// match together or not at all. Anything else is malformed.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn find_from_ffi(info: &SurfaceInfo) -> Option<surfaces::Find> {
    let mut items = unsafe { surface_items(info) }?.into_iter();
    let (text, text_serial) = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_FIND_TEXT => (item.text, item.key),
        _ => return None,
    };
    let focus_serial = match items.next() {
        Some(item) if item.kind == SURFACE_ITEM_FIND_FOCUS => item.key,
        _ => return None,
    };
    let result = match (items.next(), items.next()) {
        (None, None) => None,
        (Some(matches), Some(active))
            if matches.kind == SURFACE_ITEM_FIND_MATCHES
                && active.kind == SURFACE_ITEM_FIND_ACTIVE =>
        {
            Some(surfaces::FindResult {
                matches: matches.key,
                active: active.key,
            })
        }
        _ => return None,
    };
    if items.next().is_some() {
        return None;
    }
    Some(surfaces::Find {
        text,
        text_serial,
        focus_serial,
        result,
        final_update: info.flags & SURFACE_FLAG_FIND_FINAL != 0,
    })
}

/// Parse one host row into typed facts. Unknown kinds and malformed rows are
/// dropped (`None`): a newer host never breaks an older chrome.
///
/// # Safety
/// `info`'s pointers are valid for the duration of the call (host contract).
unsafe fn surface_from_ffi(info: &SurfaceInfo) -> Option<surfaces::Surface> {
    use surfaces::{
        ExtensionInstall, ExtensionPermission, Pane, PermissionKind, PermissionPrompt,
        PermissionRequest, Surface, SurfaceFacts, SurfaceId,
    };
    let facts = match info.kind {
        SURFACE_KIND_PERMISSION => {
            let requests = unsafe { surface_items(info) }?
                .into_iter()
                .map(|item| PermissionRequest {
                    kind: PermissionKind::from_wire(item.kind),
                    chromium_name: item.text,
                })
                .collect();
            let embedding_origin = unsafe { c_str_to_string(info.secondary_origin) };
            SurfaceFacts::Permission(PermissionPrompt {
                origin: unsafe { c_str_to_string(info.origin) },
                embedding_origin: (!embedding_origin.is_empty()).then_some(embedding_origin),
                requests,
                allow_once_available: info.flags & SURFACE_FLAG_PERMISSION_ALLOW_ONCE != 0,
                quiet: info.flags & SURFACE_FLAG_PERMISSION_QUIET != 0,
            })
        }
        SURFACE_KIND_EXTENSION_INSTALL => {
            let mut permissions: Vec<ExtensionPermission> = Vec::new();
            for item in unsafe { surface_items(info) }? {
                match item.kind {
                    SURFACE_ITEM_EXTENSION_PERMISSION => permissions.push(ExtensionPermission {
                        message: item.text,
                        details: Vec::new(),
                    }),
                    // A detail with no message before it is malformed.
                    SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL => {
                        permissions.last_mut()?.details.push(item.text)
                    }
                    _ => return None,
                }
            }
            let accept_label = unsafe { c_str_to_string(info.primary_label) };
            let icon_png = unsafe { copy_png(info.icon_png, info.icon_png_len) };
            SurfaceFacts::ExtensionInstall(ExtensionInstall {
                phase: match info.flags {
                    0 => surfaces::InstallPhase::Prompt,
                    SURFACE_FLAG_EXTENSION_INSTALLING => surfaces::InstallPhase::Installing,
                    SURFACE_FLAG_EXTENSION_INSTALLED => surfaces::InstallPhase::Installed,
                    SURFACE_FLAG_EXTENSION_FAILED => surfaces::InstallPhase::Failed,
                    _ => return None,
                },
                name: unsafe { c_str_to_string(info.origin) },
                title: unsafe { c_str_to_string(info.title) },
                permissions,
                accept_label: (!accept_label.is_empty()).then_some(accept_label),
                abort_label: unsafe { c_str_to_string(info.secondary_label) },
                icon_png,
            })
        }
        SURFACE_KIND_FEDCM => SurfaceFacts::FedCm(unsafe { sign_in_from_ffi(info) }?),
        SURFACE_KIND_DEVICE_CHOOSER => {
            SurfaceFacts::DeviceChooser(unsafe { device_chooser_from_ffi(info) }?)
        }
        SURFACE_KIND_HTTP_AUTH => SurfaceFacts::HttpAuth(unsafe { http_auth_from_ffi(info) }?),
        SURFACE_KIND_DOWNLOAD_WARNING => {
            SurfaceFacts::DownloadWarning(unsafe { download_warning_from_ffi(info) }?)
        }
        SURFACE_KIND_INFOBAR => SurfaceFacts::InfoBar(unsafe { infobar_from_ffi(info) }?),
        SURFACE_KIND_FIND => SurfaceFacts::Find(unsafe { find_from_ffi(info) }?),
        SURFACE_KIND_ADDRESS_SAVE => {
            let items = unsafe { surface_items(info) }?;
            if items.iter().any(|item| item.kind != 0) {
                return None;
            }
            SurfaceFacts::AddressSave(surfaces::AddressSave {
                address: unsafe { c_str_to_string(info.title) },
                phone: unsafe { c_str_to_string(info.primary_label) },
                email: unsafe { c_str_to_string(info.secondary_label) },
                update: info.flags & SURFACE_FLAG_ADDRESS_UPDATE != 0,
                account: info.flags & SURFACE_FLAG_ADDRESS_ACCOUNT != 0,
                migration: info.flags & SURFACE_FLAG_ADDRESS_MIGRATION != 0,
                previous: items.into_iter().map(|item| item.text).collect(),
            })
        }
        SURFACE_KIND_PASSWORD_SAVE => {
            SurfaceFacts::PasswordSave(unsafe { password_save_from_ffi(info) }?)
        }
        SURFACE_KIND_SAD_TAB => SurfaceFacts::SadTab(unsafe { sad_tab_from_ffi(info) }?),
        SURFACE_KIND_CONTENT_CHIP => {
            SurfaceFacts::ContentChip(unsafe { content_chip_from_ffi(info) }?)
        }
        _ => return None,
    };
    Some(Surface {
        id: SurfaceId(info.id),
        // A pane this chrome does not know drops the row rather than drawing
        // it in some other pane.
        pane: match info.pane {
            SURFACE_PANE_LEADING => Pane::Leading,
            SURFACE_PANE_TRAILING => Pane::Trailing,
            SURFACE_PANE_THIRD => Pane::Third,
            SURFACE_PANE_FOURTH => Pane::Fourth,
            SURFACE_PANE_PEEK => Pane::Peek,
            _ => return None,
        },
        facts,
    })
}

/// One command-palette omnibox autocomplete row from the host. Field order and
/// natural alignment MUST match `TangentPaletteSuggestion` (two pointers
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

/// Build a [`SpaceTheme`] from the FFI seed colors / grain / appearance. ALL
/// set seed words are kept, in order (a stored multi-seed theme must
/// round-trip intact — the read-side manifold projection is per-seed); unset
/// (`0`) words are dropped; an empty result yields the Midnight default via
/// [`SpaceTheme::default_dark`]'s resolve path. Gradient stop offsets do not
/// exist on the wire: they are always implicit (even spacing).
fn space_theme_from_ffi(
    seed_colors: &[u32; 3],
    grain: f32,
    appearance: u8,
    translucency: f32,
) -> SpaceTheme {
    let seeds: Vec<_> = seed_colors
        .iter()
        .filter_map(|word| hsla_from_rgba_u32(*word))
        .collect();
    let appearance = if appearance == 1 {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    let glass = translucency.clamp(0.0, 1.0);
    if seeds.is_empty() {
        // Preserve appearance/grain even when no seeds were supplied.
        let mut base = SpaceTheme::default_dark();
        base.grain = grain;
        base.appearance = appearance;
        base.translucency = glass;
        return base;
    }
    SpaceTheme {
        seed_colors: seeds,
        grain,
        appearance,
        translucency: glass,
    }
}

fn window_from(handle: *mut c_void) -> Option<WindowEntry> {
    // Generational lookup: null, stale, or destroyed handles all fail cleanly
    // (see frame::WindowRegistry) — a host call after destroy is a no-op, not
    // a use-after-free.
    frame::window_entry(handle as usize as u64)
}

// =============================================================================
// Global lifecycle + state
// =============================================================================

/// Initialize logging. Call once before anything else.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_init() -> i32 {
    ffi_guard(
        "tangent_gpui_init",
        || 0,
        || {
            // A default filter, not `set_var`: the host process is threaded,
            // and writing the environment races every reader of it.
            let _ =
                env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
                    .try_init();
            log::info!("tangent-ui initialized");
            frame::prewarm_secant();
            0
        },
    )
}

ffi_window_list_setter! {
    /// Replace ONE window's tab set: the union of the displayed profile's
    /// spaces' resolved tabs, each row tagged with its owning space; renders
    /// filter to the active space (the space swipe renders neighbor columns
    /// from the same push). Tabs are per-window because windows can host
    /// different profiles.
    fn tangent_gpui_window_set_tabs(tabs: *const TabInfo, count: usize)
        => parse |tab| parse_tab_row(tab),
        assign |state, list| {
            // A sealed window keeps only its OWN space's tabs. The host does
            // not resolve foreign profiles for a sealed viewport; this is the
            // second half of that boundary: a push already in flight when the
            // seal lands must not deposit another profile's titles, URLs and
            // favicon bytes in this window's memory.
            let next = state.sealed_tabs_only(list);
            if state.tabs == next {
                return false;
            }
            state.tabs = next;
            // A row in a closed folder is on screen while its tab is open.
            state.prune_saved_rename();
            state.prune_tab_selection();
            true
        }
}

/// Replace the global space set. Every window re-renders.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_set_spaces(spaces: *const SpaceInfo, count: usize) {
    unsafe {
        ffi_guard(
            "tangent_gpui_set_spaces",
            || (),
            || {
                if spaces.is_null() && count > 0 {
                    return;
                }
                let spaces_slice = if count > 0 {
                    std::slice::from_raw_parts(spaces, count)
                } else {
                    &[]
                };

                // The FFI carries seed colors only: gradient stop offsets are
                // always implicit (even spacing), so a host re-push is complete
                // in itself.
                let spaces: Vec<Space> = spaces_slice
                    .iter()
                    .map(|space| Space {
                        id: bytes_to_uuid(space.id),
                        name: c_str_to_string(space.name),
                        icon: c_str_to_string(space.icon),
                        profile_id: c_str_to_string(space.profile_id),
                        host_bound: space.host_bound != 0,
                        theme: space_theme_from_ffi(
                            &space.seed_colors,
                            space.grain,
                            space.appearance,
                            space.translucency,
                        ),
                    })
                    .collect();

                frame::publish_spaces(spaces);
            },
        )
    }
}

/// Replace the sorted, user-visible regular-profile projection.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_set_profiles(
    profiles: *const ProfileInfo,
    count: usize,
    default_profile_key: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_set_profiles",
            || (),
            || {
                if profiles.is_null() && count > 0 {
                    return;
                }
                let slice = if count == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(profiles, count)
                };
                let profiles = slice
                    .iter()
                    .map(|profile| crate::state::ProfileOption {
                        key: c_str_to_string(profile.key),
                        name: c_str_to_string(profile.name),
                    })
                    .collect();
                let default_profile_key = c_str_to_string(default_profile_key);
                let changed = BROWSER.with(|browser| {
                    let mut browser = browser.borrow_mut();
                    if browser.profiles == profiles
                        && browser.default_profile_key == default_profile_key
                    {
                        return false;
                    }
                    browser.profiles = profiles;
                    browser.default_profile_key = default_profile_key;
                    true
                });
                if changed {
                    frame::notify_all_windows();
                }
            },
        )
    }
}

/// A profile deletion the user asked for was cancelled: the profile
/// and its spaces survive. `reason` is a `TANGENT_PROFILE_DELETION_REFUSED_*`
/// code; an unknown code or a null key is dropped. Every window's top bar
/// shows it once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_profile_deletion_refused(
    profile_key: *const c_char,
    reason: u8,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_profile_deletion_refused",
            || (),
            || {
                let Some(reason) = crate::state::ProfileDeletionRefusal::from_wire(reason) else {
                    return;
                };
                if profile_key.is_null() {
                    return;
                }
                let profile_key = c_str_to_string(profile_key);
                BROWSER.with(|browser| {
                    let mut browser = browser.borrow_mut();
                    let generation = browser
                        .profile_deletion_refused
                        .as_ref()
                        .map_or(0, |refused| refused.generation)
                        + 1;
                    browser.profile_deletion_refused = Some(crate::state::ProfileDeletionRefused {
                        profile_key,
                        reason,
                        generation,
                    });
                });
                frame::notify_all_windows();
            },
        )
    }
}

/// Tangent refused an extension call. `kind` is a
/// `TANGENT_EXTENSION_REFUSED_*` code; an unknown code or a missing
/// extension id or API is dropped. `arguments_json` has URLs already reduced
/// to origins. Whether and how the user hears about it is
/// `extension_refusals`' decision; on macOS it is a native alert.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_extension_refused(
    kind: u8,
    extension_id: *const c_char,
    extension_name: *const c_char,
    extension_version: *const c_char,
    api: *const c_char,
    arguments_json: *const c_char,
    tangent_version: *const c_char,
    user_data_dir: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_extension_refused",
            || (),
            || {
                let Some(kind) = crate::extension_refusals::RefusalKind::from_wire(kind) else {
                    return;
                };
                let (Some(extension_id), Some(api)) = (non_empty(extension_id), non_empty(api))
                else {
                    return;
                };
                let refusal = crate::extension_refusals::ExtensionRefusal {
                    kind,
                    extension_name: non_empty(extension_name)
                        .unwrap_or_else(|| extension_id.clone()),
                    extension_id,
                    extension_version: c_str_to_string(extension_version),
                    api,
                    arguments: c_str_to_string(arguments_json),
                    tangent_version: c_str_to_string(tangent_version),
                    user_data_dir: c_str_to_string(user_data_dir).into(),
                };
                #[cfg(target_os = "macos")]
                crate::extension_refusal_alert::report(refusal);
                #[cfg(not(target_os = "macos"))]
                drop(refusal);
            },
        )
    }
}

/// The saved Spaces catalog could not be established this run: the host left
/// TangentSpaces.json untouched and creates or saves no Spaces until relaunch.
/// The host carries the fact to each window; the chrome presents its own alert
/// there, a native sheet, once per window. OK is its only answer and it decides
/// nothing, so nothing goes back.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_catalog_unavailable(
    handle: *mut c_void,
    older_schema: bool,
) {
    ffi_guard(
        "tangent_gpui_window_catalog_unavailable",
        || (),
        || {
            let Some(entry) = window_from(handle) else {
                return;
            };
            if entry.state.borrow().catalog_alert_presented {
                return;
            }
            // Presented outside every borrow: attaching a sheet moves key status,
            // which reaches the host and can call back in.
            #[cfg(target_os = "macos")]
            let presented = unsafe {
                alerts::present_sheet(
                    entry.window.ns_view(),
                    &alerts::catalog_unavailable(older_schema),
                    |_| {},
                )
            };
            #[cfg(not(target_os = "macos"))]
            let presented = false;
            if presented {
                entry.state.borrow_mut().catalog_alert_presented = true;
            }
        },
    )
}

/// Replace one window's singular Peek projection. Null clears only projection;
/// it destroys no logical Peek.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_peek(window: *mut c_void, info: *const PeekInfo) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_set_peek",
            || (),
            || {
                let Some(handle) = window_from(window) else {
                    return;
                };
                let snapshot = if info.is_null() {
                    None
                } else {
                    let info = &*info;
                    let anchor_id = bytes_to_uuid(info.anchor_tab_id);
                    let peek_tab_id = bytes_to_uuid(info.peek_tab_id);
                    if info.generation == 0 || peek_tab_id.is_nil() || anchor_id == peek_tab_id {
                        return;
                    }
                    let Some(anchor) = parse_tab_key(info.profile_key, anchor_id) else {
                        return;
                    };
                    Some(crate::state::PeekSnapshot {
                        generation: info.generation,
                        anchor,
                        peek_tab_id,
                        title: c_str_to_string(info.title),
                        url: c_str_to_string(info.url),
                        favicon_png: copy_png(info.favicon_png, info.favicon_png_len),
                        is_loading: info.is_loading,
                        is_audible: info.is_audible,
                        is_muted: info.is_muted,
                        can_go_back: info.can_go_back,
                        can_go_forward: info.can_go_forward,
                        // `has_origin` is the ONE "no reported element"
                        // signal; absent, the card appears settled with no
                        // growth. A zero-AREA rect with has_origin=true is
                        // still an origin — the host reports the click as a
                        // point (`gfx::Rect(x, y, 0, 0)`) and the card grows
                        // out of it; negative sizes clamp to zero rather
                        // than inverting the growth lerp.
                        origin: info.has_origin.then_some((
                            info.origin_x,
                            info.origin_y,
                            info.origin_width.max(0),
                            info.origin_height.max(0),
                            0,
                        )),
                        is_opening: info.is_opening,
                        strip_color: crate::theme::hsla_from_rgba_u32(info.strip_color_rgba),
                        origin_snapshot: copy_png(
                            info.origin_snapshot_png,
                            info.origin_snapshot_png_len,
                        ),
                        security_level: crate::state::SecurityLevel::from_host(info.security_level),
                    })
                };
                let changed = handle.state.borrow_mut().set_peek(snapshot);
                if changed {
                    frame::notify_window(&handle);
                }
            },
        )
    }
}

/// Install or clear the distinct generation-scoped Peek bounds callback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_peek_bounds_callback(
    window: *mut c_void,
    callback: Option<crate::state::PeekBoundsCallback>,
) {
    ffi_guard(
        "tangent_gpui_window_set_peek_bounds_callback",
        || (),
        || {
            let Some(handle) = window_from(window) else {
                return;
            };
            handle.state.borrow_mut().peek_bounds_callback = callback;
            WindowState::report_viewport_geometry(&handle.state);
        },
    )
}

ffi_window_setter! {
    /// The host's pane facts: whether the island shows a split and pane 0's
    /// share of it (`split_ratio`, read only when `split`), and which panes
    /// have DevTools docked (verified attachments). The layout follows.
    fn tangent_gpui_window_set_page_panes(
        pane_count: u32,
        split_ratio: f32,
        devtools_mask: u32,
        split_stacked: bool,
    ) => |state| {
        let split = (2..=4).contains(&pane_count);
        let facts = crate::devtools_dock::PaneFacts {
            split_ratio: split.then_some(split_ratio),
            pane_count: pane_count.clamp(1, 4) as usize,
            devtools: std::array::from_fn(|i| devtools_mask & (1 << i) != 0),
            stacked: split && split_stacked,
        };
        // The host's answer to a split-ratio request, or facts moved under
        // a live drag: either way the in-flight ratio is no longer shown.
        let dropped = state.answer_split_drag(facts);
        if state.page_panes == facts && !dropped {
            return false;
        }
        state.page_panes = facts;
        state.content_bounds_report_pending = true;
        true
    }
}

/// The profile's saved DevTools split, at window creation: the `Restore`
/// entry of the split gateway. An unknown side or a non-finite extent is
/// refused, leaving the default.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_restore_devtools_dock(
    window: *mut c_void,
    side: u32,
    width: f32,
    height: f32,
) {
    ffi_guard(
        "tangent_gpui_window_restore_devtools_dock",
        || (),
        || {
            let Some(handle) = window_from(window) else {
                return;
            };
            let Some(side) = crate::devtools_dock::DockSide::from_ffi(side) else {
                log::warn!("devtools dock restore refused: unknown side {side}");
                return;
            };
            let dock = crate::devtools_dock::DevToolsDock {
                side,
                width,
                height,
            };
            if !WindowState::commit_devtools_dock(
                &handle.state,
                crate::devtools_dock::DockCause::Restore,
                dock,
            ) {
                log::warn!("devtools dock restore refused: {dock:?}");
            }
            frame::notify_window(&handle);
        },
    )
}

/// The window's DevTools dock side (`DockSide` discriminant), or `u32::MAX`
/// for no window: what the host shows and pushes to every frontend it
/// presents, read from the fact itself.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_devtools_dock_side(window: *mut c_void) -> u32 {
    ffi_guard(
        "tangent_gpui_window_devtools_dock_side",
        || u32::MAX,
        || {
            window_from(window)
                .and_then(|handle| {
                    handle
                        .state
                        .try_borrow()
                        .ok()
                        .map(|state| state.devtools_dock.side as u32)
                })
                .unwrap_or(u32::MAX)
        },
    )
}

/// A side was chosen, from the divider's native menu or by a frontend the
/// window presents: the `Side` entry of the split gateway. The extents stay;
/// a change persists.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_choose_devtools_dock_side(
    window: *mut c_void,
    side: u32,
) {
    ffi_guard(
        "tangent_gpui_window_choose_devtools_dock_side",
        || (),
        || {
            let Some(handle) = window_from(window) else {
                return;
            };
            let Some(side) = crate::devtools_dock::DockSide::from_ffi(side) else {
                log::warn!("devtools dock side refused: unknown side {side}");
                return;
            };
            let dock = crate::devtools_dock::DevToolsDock {
                side,
                ..handle.state.borrow().devtools_dock
            };
            WindowState::commit_devtools_dock(
                &handle.state,
                crate::devtools_dock::DockCause::Side,
                dock,
            );
            frame::notify_window(&handle);
        },
    )
}

/// Install or clear the live Peek presentation reporter.
/// Storing it repaints the window so the next frame reports the current
/// facts; nothing is computed here (the frame owns the clocks).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_peek_presentation_callback(
    window: *mut c_void,
    callback: Option<crate::state::PeekPresentationCallback>,
) {
    ffi_guard(
        "tangent_gpui_window_set_peek_presentation_callback",
        || (),
        || {
            let Some(handle) = window_from(window) else {
                return;
            };
            handle.state.borrow_mut().peek_presentation_callback = callback;
            frame::notify_window(&handle);
        },
    )
}

/// Attach this window's paint-only UNDERLAY surface: a second surface rendered
/// into `parent_view`, sharing this window's state, painting only what sits
/// behind web content. No input, no listeners; at most one per window;
/// destroyed with the window.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_attach_underlay(
    window: *mut c_void,
    parent_view: *mut c_void,
) {
    ffi_guard(
        "tangent_gpui_window_attach_underlay",
        || (),
        || {
            let Some(handle) = window_from(window) else {
                return;
            };
            if parent_view.is_null() {
                return;
            }
            frame::attach_underlay(&handle, parent_view);
        },
    )
}

ffi_window_list_setter! {
    /// Replace ONE window's saved-tab set (all its profile's spaces; the sidebar
    /// filters to the window's active space).
    fn tangent_gpui_window_set_saved_tabs(tabs: *const SavedTabInfo, count: usize)
        => parse |tab| parse_saved_row(tab),
        assign |state, list| {
            let next = state.durable_only_rows(list);
            if state.saved_tabs == next {
                return false;
            }
            state.saved_tabs = next;
            state.saved_revision = state.saved_revision.wrapping_add(1);
            state.prune_saved_rename();
            state.prune_tab_selection();
            true
        }
}

ffi_window_list_setter! {
    /// Replace ONE window's Reading List (host-pushed newest-first from the
    /// profile's ReadingListModel). Strings are only valid for this call — copy.
    fn tangent_gpui_window_set_reading_list(entries: *const ReadingListEntryInfo, count: usize)
        => parse |e| Some(crate::state::ReadingListEntry {
            url: c_str_to_string(e.url),
            title: c_str_to_string(e.title),
            is_read: e.is_read,
        }),
        assign |state, list| {
            let next = state.durable_only_rows(list);
            if state.reading_list == next {
                return false;
            }
            state.reading_list = next;
            true
        }
}

ffi_window_setter! {
    /// Replace ONE window's History result set (host-pushed newest-first for the
    /// current query). `midnight_unix_sec` anchors the panel's date grouping;
    /// `has_more` says the host holds older visits for this query;
    /// `archive_unreadable` that the list of archived tabs can't be read.
    ///
    /// Uses the scalar macro (the extra anchor args don't fit the list macro's
    /// fixed signature) with the canonical null/count guard hand-inlined.
    fn tangent_gpui_window_set_history(
        entries: *const HistoryEntryInfo,
        count: usize,
        midnight_unix_sec: i64,
        generation: u64,
        has_more: bool,
        archive_unreadable: bool,
    ) => |state| {
        if entries.is_null() && count > 0 {
            return false;
        }
        // Results of an earlier query: never shown, never selectable.
        if generation != state.history_query_generation {
            return false;
        }
        let rows: &[HistoryEntryInfo] = if count > 0 {
            std::slice::from_raw_parts(entries, count)
        } else {
            &[]
        };
        state.history = rows
            .iter()
            .map(|e| crate::state::HistoryEntry {
                url: c_str_to_string(e.url),
                title: c_str_to_string(e.title),
                host: c_str_to_string(e.host),
                visit_time_unix_sec: e.visit_time_unix_sec,
                archived: (!e.archived_id.is_null()).then(|| crate::state::ArchivedMark {
                    id: c_str_to_string(e.archived_id),
                    unix_sec: e.archived_unix_sec,
                }),
            })
            .collect();
        state.history_midnight_unix_sec = midnight_unix_sec;
        state.history_has_more = has_more;
        state.history_loading = false;
        state.history_archive_unreadable = archive_unreadable;
        true
    }
}

ffi_window_setter! {
    /// Replace ONE window's Downloads-library rows (host-pushed, newest-first,
    /// already filtered by the current query). `total` counts every match;
    /// it exceeds `count` while the host holds more pages. Strings only
    /// valid for the call.
    ///
    /// Uses the scalar macro (`total` doesn't fit the list macro's fixed
    /// signature) with the canonical null/count guard in
    /// `download_rows_from_ffi`.
    fn tangent_gpui_window_set_downloads(
        rows: *const DownloadRowInfo,
        count: usize,
        total: usize,
    ) => |state| {
        let Some(list) = download_rows_from_ffi("tangent_gpui_window_set_downloads", rows, count)
        else {
            return false;
        };
        state.downloads_total = total.max(list.len());
        state.downloads_list = list;
        true
    }
}

ffi_window_list_setter! {
    /// Add or replace Media pictures this window asked for; none forgets
    /// every picture and every question.
    fn tangent_gpui_window_set_media_pictures(pictures: *const MediaPictureInfo, count: usize)
        => parse |picture| copy_png(picture.png, picture.png_len).map(|png| (picture.id, png)),
        assign |state, list| {
            if count == 0 {
                state.media_pictures.forget()
            } else {
                state.media_pictures.answer(list)
            }
        }
}

ffi_window_setter! {
    /// One line about something the window couldn't do; empty takes it back.
    fn tangent_gpui_window_set_notice(text: *const c_char) => |state| {
        let next = Some(c_str_to_string(text)).filter(|text| !text.is_empty());
        let changed = state.host_notice != next;
        state.host_notice = next;
        changed
    }
}

ffi_window_setter! {
    /// Unfiltered tray contents and an optional live completion.
    fn tangent_gpui_window_set_recent_downloads(
        rows: *const DownloadRowInfo,
        count: usize,
        completed_id: u32,
    ) => |state| {
        let Some(list) = download_rows_from_ffi("recent downloads", rows, count) else {
            return false;
        };
        state.set_recent_downloads(list, completed_id, frame::host_now());
        true
    }
}

ffi_window_list_setter! {
    /// Replace ONE window's in-flight downloads (every in-progress or paused
    /// download of its profile, newest first, never filtered by the Library
    /// query). Strings only valid for the call.
    fn tangent_gpui_window_set_active_downloads(rows: *const DownloadRowInfo, count: usize)
        => parse |row| download_row_from_ffi(row),
        assign |state, list| {
            state.set_active_downloads(list, frame::host_now())
        }
}

ffi_window_list_setter! {
    /// Replace ONE window's extension toolbar actions (host-pushed for the active
    /// tab). Storage + copy only; the URL strip renders the action buttons.
    fn tangent_gpui_window_set_extension_actions(actions: *const ExtensionActionInfo, count: usize)
        => parse |a| Some(ExtensionAction {
            id: c_str_to_string(a.id),
            title: c_str_to_string(a.title),
            icon_png: copy_png(a.icon_png, a.icon_png_len),
            badge: c_str_to_string(a.badge),
            pinned: a.pinned,
        }),
        assign |state, list| {
            if state.extension_actions == list {
                return false;
            }
            state.extension_actions = list;
            true
        }
}

ffi_window_setter! {
    /// Replace ONE window's installed extensions catalog and Developer Mode
    /// flag (host-pushed for the displayed space's profile, powering
    /// `tangent://extensions`).
    fn tangent_gpui_window_set_installed_extensions(
        extensions: *const InstalledExtensionInfo,
        count: usize,
        developer_mode: bool,
    ) => |state| {
        if extensions.is_null() && count > 0 {
            return false;
        }
        let rows: &[InstalledExtensionInfo] = if count > 0 {
            std::slice::from_raw_parts(extensions, count)
        } else {
            &[]
        };
        let list: Vec<InstalledExtension> = rows
            .iter()
            .filter_map(|e| {
                let id = c_str_to_string(e.id);
                if id.is_empty() {
                    return None;
                }
                Some(InstalledExtension {
                    id,
                    name: c_str_to_string(e.name),
                    version: c_str_to_string(e.version),
                    description: c_str_to_string(e.description),
                    icon_png: copy_png(e.icon_png, e.icon_png_len),
                    enabled: (e.flags & INSTALLED_EXTENSION_ENABLED) != 0,
                    pinned: (e.flags & INSTALLED_EXTENSION_PINNED) != 0,
                    can_pin: (e.flags & INSTALLED_EXTENSION_CAN_PIN) != 0,
                    is_unpacked: (e.flags & INSTALLED_EXTENSION_IS_UNPACKED) != 0,
                    can_disable: (e.flags & INSTALLED_EXTENSION_CAN_DISABLE) != 0,
                    can_uninstall: (e.flags & INSTALLED_EXTENSION_CAN_UNINSTALL) != 0,
                })
            })
            .collect();
        let changed = state.installed_extensions != list
            || state.extensions_developer_mode != developer_mode;
        state.installed_extensions = list;
        state.extensions_developer_mode = developer_mode;
        changed
    }
}

ffi_window_setter! {
    /// A private per-window presentation. A bad packet clears any previous reveal.
    fn tangent_gpui_window_set_saved_data(json: *const c_char, png: *const u8, len: usize) => |state| {
        let next = serde_json::from_str::<frame::secant_saved_data::Model>(&c_str_to_string(json))
            .ok()
            .map(|mut model| {
                if !png.is_null() && (1..=1_048_576).contains(&len) {
                    model.reveal = secant::prelude::Bitmap::from_png(std::slice::from_raw_parts(png, len)).ok();
                }
                std::rc::Rc::new(model)
            });
        let changed = state.saved_data != next;
        state.saved_data = next;
        changed
    }
}

ffi_window_setter! {
    /// Replace ONE window's Chromium-backed browser settings snapshot for the
    /// displayed space's profile (powering `tangent://settings`).
    fn tangent_gpui_window_set_browser_settings_json(json: *const c_char) => |state| {
        let raw = c_str_to_string(json);
        if raw.is_empty() {
            return false;
        }
        let Ok(parsed) = serde_json::from_str::<state::BrowserSettingsSnapshot>(&raw) else {
            return false;
        };
        let changed = state.browser_settings != parsed;
        state.browser_settings = parsed;
        changed
    }
}

ffi_window_list_setter! {
    /// Replace ONE window's live owned surfaces: every surface on every tab the
    /// window displays. The host pushes the whole list
    /// on every change; rows of unknown kind are dropped.
    fn tangent_gpui_window_set_surfaces(surfaces: *const SurfaceInfo, count: usize)
        => parse |s| surface_from_ffi(s),
        assign |state, list| {
            let changed = state.surfaces != list;
            // A find bar over the Peek is part of the Peek card's chrome, so
            // its arrival or departure moves the Peek page's top edge.
            let peek_chrome = state.peek_chrome_height();
            state.surfaces = list;
            if state.peek_chrome_height() != peek_chrome {
                state.content_bounds_report_pending = true;
            }
            changed
        }
}

ffi_window_setter! {
    /// Borrowed, NUL-terminated strings, copied during the call.
    fn tangent_gpui_window_set_update_notice(
        phase: *const c_char,
        build: *const c_char,
        version: *const c_char,
        automatic_checks: bool,
        automatic_downloads: bool,
        sidebar_visible: bool,
        percent: i32,
        can_check: bool,
    ) => |state| {
        use crate::state::{UpdateNotice, UpdatePhase};
        let phase = match c_str_to_string(phase).as_str() {
            "idle" => UpdatePhase::Idle,
            "checking" => UpdatePhase::Checking,
            "up-to-date" => UpdatePhase::UpToDate,
            "error" => UpdatePhase::Error,
            "downloading" => UpdatePhase::Downloading(u8::try_from(percent).ok().filter(|p| *p <= 100)),
            "preparing" => UpdatePhase::Preparing,
            "restarting" => UpdatePhase::Restarting,
            "waiting-for-quit" => UpdatePhase::WaitingForQuit,
            "quit-requested" => UpdatePhase::QuitRequested,
            "restart-failed" => UpdatePhase::RestartFailed,
            "available" => UpdatePhase::Available,
            "ready-on-quit" => UpdatePhase::Ready,
            "installed" => UpdatePhase::Installed,
            _ => return state.update_notice.take().is_some(),
        };
        let build = c_str_to_string(build);
        let notice = Some(UpdateNotice {
            sidebar_visible: sidebar_visible && !build.is_empty(),
            can_check,
            phase, build, version: c_str_to_string(version),
            automatic_downloads: automatic_checks.then_some(automatic_downloads),
        });
        let changed = state.update_notice != notice;
        state.update_notice = notice;
        changed
    }
}

ffi_window_setter! {
    /// Set ONE window's local hour (0–23) for the empty-state greeting. Pushed by
    /// the host on state syncs; 255 (or >23) leaves the greeting on its fallback.
    fn tangent_gpui_window_set_local_hour(hour: u8) => |state| {
        let changed = state.local_hour != hour;
        state.local_hour = hour;
        changed
    }
}

ffi_window_setter! {
    /// Set the zoom percent of the page ONE window shows (100 = default; an
    /// indicator shows only when != 100), and whether that page is the
    /// attached Peek's: then the Peek bar shows it and the window bar none.
    fn tangent_gpui_window_set_zoom(percent: i32, on_peek: bool) => |state| {
        let changed = state.zoom_percent != percent || state.zoom_on_peek != on_peek;
        state.zoom_percent = percent;
        state.zoom_on_peek = on_peek;
        changed
    }
}

ffi_window_setter! {
    /// Set which engine draws the page ONE window shows. Host input
    /// is hostile: anything but WebKit's value reads as Chromium.
    fn tangent_gpui_window_set_page_engine(engine: u8) => |state| {
        let engine = crate::state::PageEngine::from_host(engine);
        let changed = state.page_engine != engine;
        state.page_engine = engine;
        changed
    }
}

ffi_window_setter! {
    /// Replace ONE window's site-menu facts (one Chromium PageInfo session for
    /// the page the menu opened on). Stored whole; the menu renders a push
    /// only while its generation is the menu's own opening. NULL: the
    /// session ended; the facts stay for the menu's closing motion.
    fn tangent_gpui_window_set_site_controls(info: *const SiteControlsInfo) => |state| {
        let Some(controls) = (unsafe { site_controls_from_ffi(info) }) else {
            state.site_controls_ended += 1;
            return true;
        };
        let changed = state.site_controls.as_ref() != Some(&controls);
        state.site_controls = Some(controls);
        changed
    }
}

ffi_window_setter! {
    /// Replace ONE window's command-palette autocomplete rows (history + search
    /// suggestions + URL completion). The host runs a Chromium
    /// `AutocompleteController` on each `palette_query` and pushes the top
    /// matches here with that query's `generation`; an empty push (count 0)
    /// clears them (palette closed / input emptied). A push for any other
    /// generation is an earlier query's and is dropped, so a stale row is
    /// never selectable.
    fn tangent_gpui_window_set_palette_suggestions(
        items: *const PaletteSuggestionInfo,
        count: usize,
        generation: u64,
    ) => |state| {
        if items.is_null() && count > 0 {
            return false;
        }
        if generation != state.palette_query_generation {
            return false;
        }
        let rows: &[PaletteSuggestionInfo] = if count > 0 {
            std::slice::from_raw_parts(items, count)
        } else {
            &[]
        };
        state.palette_suggestions = rows
            .iter()
            .map(|item| PaletteSuggestion {
                title: c_str_to_string(item.title),
                url: c_str_to_string(item.url),
                kind: PaletteSuggestionKind::from_u8(item.kind),
            })
            .collect();
        true
    }
}

fn apply_active_space_projection(
    state: &mut WindowState,
    new_id: Option<uuid::Uuid>,
) -> Option<uuid::Uuid> {
    let old_id = state.active_space_id;
    if old_id != new_id {
        state.clear_tab_selection();
        if old_id.is_some() {
            // Leaving a committed space: clear the outgoing space's top-bar
            // facts immediately so its URL, page color, and nav buttons never
            // linger over the incoming space while its profile/host loads.
            // A synchronous commit calls `SyncTabs` right after this push.
            state.url_text.clear();
            state.url_bar_color = None;
            state.can_go_back = false;
            state.can_go_forward = false;
            state.displayed_is_loading = false;
            state.zoom_percent = 100;
        }
    }
    let Some(new_id) = new_id else {
        state.active_space_id = None;
        // A transition to no committed space has no destination surface.
        // Retaining either animation mirror would keep the deleted identity
        // reachable after the authoritative projection cleared it.
        state.space_slide = None;
        state.suppress_space_slide_for = None;
        return old_id;
    };
    if old_id != Some(new_id) {
        // Swipe-commit suppression: a matching push means the continuous
        // gesture already moved the sheet.
        let swipe_committed = state.suppress_space_slide_for == Some(new_id);
        if swipe_committed {
            state.suppress_space_slide_for = None;
        }
        if let Some(old_id) = old_id
            && !swipe_committed
        {
            let dir = BROWSER.with(|browser| {
                let browser = browser.borrow();
                let pos = |id: uuid::Uuid| browser.spaces.iter().position(|space| space.id == id);
                match (pos(old_id), pos(new_id)) {
                    (Some(from), Some(to)) if to > from => 1.0,
                    (Some(from), Some(to)) if to < from => -1.0,
                    _ => 0.0,
                }
            });
            if dir != 0.0 {
                state.space_slide = Some(SpaceSlide::new(
                    dir,
                    SpaceSlideSurface::Space,
                    SpaceSlideSurface::Space,
                ));
            }
        }
        state.active_space_id = Some(new_id);
    }
    old_id
}

/// Set or clear the space ONE window is showing. Hand-written because a
/// host-only selection must also notify the BrowserFrame-owned draft
/// controller after the WindowState borrow is released.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_active_space(
    handle: *mut c_void,
    space_id: *const u8,
) {
    ffi_guard(
        "tangent_gpui_window_set_active_space",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            let new_id = if space_id.is_null() {
                None
            } else {
                let id_bytes = unsafe { std::slice::from_raw_parts(space_id, 16) };
                let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
                Some(bytes_to_uuid(id))
            };
            let old_id = {
                let mut state = handle.state.borrow_mut();
                apply_active_space_projection(&mut state, new_id)
            };
            // The callback also receives same-space confirmations. A failed
            // requested switch republishes the unchanged committed space; that
            // receipt resolves an inert draft-exit snapshot back to the current
            // space instead of leaving it presented indefinitely.
            if let Some(new_id) = new_id {
                frame::update_frame_later(&handle, move |frame| {
                    frame.on_active_space_pushed(old_id, new_id)
                });
            }
            // Repaint even on a same-space push.
            frame::notify_window(&handle);
        },
    )
}

/// Commit one window created sealed (`sealed_ephemeral`) to its ephemeral
/// space. One-way: there is no unseal, a window created open refuses it, and
/// a sealed window keeps its first space (`WindowState::seal_to_space`).
/// Render and event gates consult [`state::Seal`], so later host pushes
/// cannot reach durable-only surfaces.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_seal_to_space(
    handle: *mut c_void,
    space_id: *const u8,
) {
    ffi_guard(
        "tangent_gpui_window_seal_to_space",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            if space_id.is_null() {
                return;
            }
            let id_bytes = unsafe { std::slice::from_raw_parts(space_id, 16) };
            let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
            let sealed = handle.state.borrow_mut().seal_to_space(bytes_to_uuid(id));
            if !sealed {
                log::error!("tangent_gpui_window_seal_to_space: refused");
                return;
            }
            frame::notify_window(&handle);
        },
    )
}

/// Terminal receipt for one chrome `SpaceSelected` command. Hand-written
/// because the FTUX draft controller lives on BrowserFrame, not WindowState.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_space_selection_request_result(
    handle: *mut c_void,
    space_id: *const c_char,
    outcome: u8,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_set_space_selection_request_result",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                if space_id.is_null() {
                    return;
                }
                let Ok(target) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
                    return;
                };
                let outcome = SpaceSelectionRequestOutcome::from_ffi(outcome);
                // The frame update may emit SpaceDraftOpened on rejection; the
                // host-call gateway keeps that callback queued until the
                // frame's borrow has been released.
                frame::update_frame_later(&handle, move |frame| {
                    frame.on_space_selection_request_result(target, outcome)
                });
            },
        )
    }
}

/// Complete one matching create-space submission. A null error means success.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_space_draft_result(
    handle: *mut c_void,
    generation: u64,
    error: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_set_space_draft_result",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let error = (!error.is_null()).then(|| c_str_to_string(error));
                frame::update_frame_later(&handle, move |frame| {
                    frame.finish_space_draft(generation, error)
                });
            },
        )
    }
}

/// Host entry point for Change Profile -> New Profile….
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_open_profile_creation(
    handle: *mut c_void,
    space_id: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_open_profile_creation",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let space_id = c_str_to_string(space_id);
                if space_id.is_empty() {
                    return;
                }
                frame::update_frame_later(&handle, move |frame| {
                    frame.open_profile_creation(frame::ProfileCreationTarget::Rebind { space_id })
                });
            },
        )
    }
}

/// Complete one matching profile-sheet generation. On draft success key/name
/// are copied into the draft. On rebind success `profile_name` carries an
/// optional non-blocking degradation notice; the host transaction is already
/// committed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_profile_creation_result(
    handle: *mut c_void,
    generation: u64,
    profile_key: *const c_char,
    profile_name: *const c_char,
    error: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_set_profile_creation_result",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let profile_key = (!profile_key.is_null()).then(|| c_str_to_string(profile_key));
                let profile_name = (!profile_name.is_null()).then(|| c_str_to_string(profile_name));
                let error = (!error.is_null()).then(|| c_str_to_string(error));
                frame::update_frame_later(&handle, move |frame| {
                    frame.finish_profile_creation(generation, profile_key, profile_name, error)
                });
            },
        )
    }
}

ffi_window_setter! {
    /// Previous entries for a single hold of Back, newest first.
    fn tangent_gpui_window_set_back_history(request: i32, rows: *const c_char) => |state| {
        state.back_history.receive(request, &c_str_to_string(rows))
    }
}

ffi_window_setter! {
    /// Update a window's nav-cluster state (active tab's back/forward stack).
    fn tangent_gpui_window_set_nav_state(can_go_back: bool, can_go_forward: bool) => |state| {
        let changed = state.can_go_back != can_go_back || state.can_go_forward != can_go_forward;
        state.can_go_back = can_go_back;
        state.can_go_forward = can_go_forward;
        changed
    }
}

ffi_window_setter! {
    /// Project loading from the WebContents this viewport actually displays.
    /// The load generation records each false→true edge for the breathing pill.
    /// The reload generation records only host-classified reload starts,
    /// preserving a twirl even if loading stops before the next paint.
    fn tangent_gpui_window_set_displayed_loading(
        loading: bool,
        is_reload: bool,
    ) => |state| {
        let changed = state.displayed_is_loading != loading;
        let started = loading && !state.displayed_is_loading;
        state.displayed_is_loading = loading;
        if started {
            state.displayed_loading_generation =
                state.displayed_loading_generation.wrapping_add(1);
        }
        if loading && is_reload {
            state.displayed_reload_generation =
                state.displayed_reload_generation.wrapping_add(1);
        }
        changed || (loading && is_reload)
    }
}

ffi_window_setter! {
    /// Toggle HTML5 fullscreen for a window: the chrome hides (both surfaces)
    /// and the reported content rect fills the window; clearing restores the
    /// normal frame.
    fn tangent_gpui_window_set_fullscreen(fullscreen: bool) => |state| {
        if state.fullscreen == fullscreen {
            return false;
        }
        state.fullscreen = fullscreen;
        // Re-report content bounds so the host reflows web content to full window
        // (or back to the island) immediately after the setter releases the
        // state borrow, like `tangent_gpui_window_resized`.
        state.content_bounds_report_pending = true;
        true
    }
}

ffi_window_setter! {
    /// Toggle macOS native window fullscreen (`NSWindowStyleMaskFullScreen`):
    /// browser chrome stays visible while traffic lights move to AppKit's
    /// auto-hiding menu bar, so the sidebar header reclaims their leading room.
    fn tangent_gpui_window_set_window_fullscreen(window_fullscreen: bool) => |state| {
        if state.window_fullscreen == window_fullscreen {
            return false;
        }
        state.window_fullscreen = window_fullscreen;
        true
    }
}

ffi_window_setter! {
    /// Set the page theme color tinting the URL strip (0xRRGGBBAA; 0 alpha or
    /// 0 = none, strip falls back to the neutral viewport-top tone).
    fn tangent_gpui_window_set_url_bar_color(rgba: u32) => |state| {
        let color = hsla_from_rgba_u32(rgba);
        let changed = state.url_bar_color != color;
        state.url_bar_color = color;
        changed
    }
}

ffi_window_setter! {
    /// The sidebar width (logical px) a new window starts with: the one last
    /// dragged, which the host remembers.
    fn tangent_gpui_window_set_sidebar_width(width: f64) => |state| {
        // Whole logical pixels (frame/sidebar.rs update_sidebar_resize): the
        // strip and the reported page edge must be one edge.
        let next = crate::ui_types::px((width as f32).round().clamp(160.0, 420.0));
        if state.sidebar_width == next {
            return false;
        }
        state.sidebar_width = next;
        // Reflow web content to the new island after the setter releases the
        // state borrow, like `tangent_gpui_window_resized`.
        state.content_bounds_report_pending = true;
        true
    }
}

// =============================================================================
// Window lifecycle
// =============================================================================

/// Create a browser-chrome window rendering into the host NSView.
/// Returns an opaque window handle, or null on failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_create_window(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
    scale_factor: f64,
    sealed_ephemeral: bool,
    user_data: *mut c_void,
    event_callback: Option<EventCallback>,
    page_layout_callback: Option<PageLayoutCallback>,
) -> *mut c_void {
    ffi_guard("tangent_gpui_create_window", ptr::null_mut, || {
        let Some(parent_view) = NonNull::new(parent_view) else {
            log::error!("tangent_gpui_create_window: parent_view is null");
            return ptr::null_mut();
        };

        match frame::create_window(
            parent_view,
            frame::CreateWindowOptions {
                width,
                height,
                scale_factor: scale_factor as f32,
                sealed_ephemeral,
            },
            user_data,
            event_callback,
            page_layout_callback,
        ) {
            Ok(handle) => handle as usize as *mut c_void,
            Err(error) => {
                log::error!("tangent_gpui_create_window failed: {error}");
                ptr::null_mut()
            }
        }
    })
}

/// Destroy a window created with tangent_gpui_create_window.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_destroy_window(handle: *mut c_void) {
    ffi_guard(
        "tangent_gpui_destroy_window",
        || (),
        || {
            frame::destroy_window(handle as usize as u64);
        },
    )
}

// =============================================================================
// Window events from the host
// =============================================================================

/// Drive one chrome frame; call at display cadence. Returns false once the
/// window is dead (a panic unwound through its frame: a draw, a host push): the
/// host should stop its frame timer for this window.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_on_frame(handle: *mut c_void) -> bool {
    // SAFETY: the same opaque handle, validated by the registry lookup.
    unsafe { tangent_gpui_window_on_frame_ex(handle) }.alive
}

/// Drive one frame and report what it did and what it still needs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_on_frame_ex(handle: *mut c_void) -> FrameTickResult {
    const DEAD: FrameTickResult = FrameTickResult {
        alive: false,
        mutated_ca: false,
        wants_next_vsync: false,
        wake_in_ms: 0,
    };
    ffi_guard(
        "tangent_gpui_window_on_frame_ex",
        || DEAD,
        || {
            let Some(handle) = window_from(handle) else {
                return DEAD;
            };
            frame::agent_overlay::follow_endpoint();
            // A host frame can arrive through a nested native run loop while
            // a dispatch holds the frame: tick_window skips that frame instead
            // of re-entering it, and reports the demand as still unmet.
            let tick = frame::tick_window(&handle);
            FrameTickResult {
                alive: tick.alive,
                mutated_ca: tick.mutated_ca,
                wants_next_vsync: tick.wants_next_vsync,
                wake_in_ms: tick.wake_in_ms,
            }
        },
    )
}

/// Prepare the new shell's Settings page without moving host callbacks,
/// input ownership or controls. A busy or stale window refuses the swap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_carry_settings_section(
    original: *mut c_void,
    replacement: *mut c_void,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_carry_settings_section",
        || false,
        || {
            let (Some(old), Some(new)) = (window_from(original), window_from(replacement)) else {
                return false;
            };
            let showing_settings = match old.state.try_borrow() {
                Ok(state) => state.tangent_settings_pane().is_some(),
                Err(_) => return false,
            };
            if !showing_settings {
                return true;
            }
            let (Some(old), Some(new)) = (old.secant_overlay(), new.secant_overlay()) else {
                return false;
            };
            let (Ok(old), Ok(mut new)) = (old.try_borrow(), new.try_borrow_mut()) else {
                return false;
            };
            frame::secant_settings::carry_section(old.read_ui(), new.root().ui())
        },
    )
}

/// Host window's on-screen state changed (occluded, minimized, shown).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_visible(handle: *mut c_void, visible: bool) {
    ffi_guard(
        "tangent_gpui_window_set_visible",
        || (),
        || {
            if let Some(handle) = window_from(handle) {
                frame::set_window_visible(&handle, visible);
            }
        },
    )
}

/// Install (or, with a null callback, clear) the host's frame wake. The
/// callback may run on any thread. Once a clear returns, it is not running.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_wake_callback(
    handle: *mut c_void,
    callback: Option<frame_wake::FrameWakeCallback>,
    context: *mut c_void,
) {
    ffi_guard(
        "tangent_gpui_window_set_wake_callback",
        || (),
        || {
            if let Some(handle) = window_from(handle) {
                frame::set_window_wake(&handle, callback.map(|callback| (callback, context)));
            }
        },
    )
}

/// Host window resized (logical points).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_resized(handle: *mut c_void, width: f64, height: f64) {
    ffi_guard(
        "tangent_gpui_window_resized",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            {
                let mut state = handle.state.borrow_mut();
                state.width = width;
                state.height = height;
            }
            WindowState::report_viewport_geometry(&handle.state);
            let scale_factor = handle.window.scale_factor();
            frame::set_window_size_and_scale(&handle, width, height, scale_factor);
            frame::notify_window(&handle);
        },
    )
}

/// Backing scale factor changed (display move).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_scale(handle: *mut c_void, scale_factor: f64) {
    ffi_guard(
        "tangent_gpui_window_set_scale",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            let (width, height) = {
                let state = handle.state.borrow();
                (state.width, state.height)
            };
            frame::set_window_size_and_scale(&handle, width, height, scale_factor as f32);
            // A presentation host can change bounds on the same display.
            frame::notify_window(&handle);
        },
    )
}

/// Host window activation changed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_active(handle: *mut c_void, active: bool) {
    ffi_guard(
        "tangent_gpui_window_set_active",
        || (),
        || {
            if let Some(handle) = window_from(handle) {
                if active {
                    frame::reread_accessibility();
                }
                handle.window.set_active(active);
                frame::overlay_view_focused(&handle, active);
            }
        },
    )
}

/// Light/dark system appearance changed (used to match native Chromium
/// surfaces such as the docked DevTools separator to DevTools' theme).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_appearance(handle: *mut c_void, dark: bool) {
    ffi_guard(
        "tangent_gpui_window_set_appearance",
        || (),
        || {
            if let Some(handle) = window_from(handle) {
                let changed = {
                    let mut state = handle.state.borrow_mut();
                    let prev = state.system_dark;
                    state.system_dark = dark;
                    prev != dark
                };
                if changed {
                    frame::notify_window(&handle);
                }
            }
        },
    )
}

/// Mouse event kinds: 0 = down, 1 = up, 2 = move, 3 = scroll (plain wheel
/// tick / fingers-down trackpad update), 4 = exited, 5 = scroll gesture began
/// (fingers down), 6 = scroll gesture ended/cancelled (fingers lifted),
/// 7 = momentum scroll update (system-generated fling tick).
/// Modifier bits: 1 = control, 2 = alt, 4 = shift, 8 = command, 16 = function.
/// Coordinates are view-local logical points, origin top-left.
/// Returns true when the chrome consumed the event.
#[unsafe(no_mangle)]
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
    ffi_guard(
        "tangent_gpui_window_handle_mouse",
        || false,
        || {
            let Some(handle) = window_from(handle) else {
                return false;
            };
            if kind == 4 {
                // The pointer left the forwarded frame region (into web
                // content): retract a peeked auto-hidden sidebar HERE, at the
                // one seam that reliably observes the exit (ignoring premature
                // exits inside the sidebar's lane while it is still sliding in).
                frame::pointer_left_chrome_at(&handle, x);
            }
            // The window's one hit-test tree. A dead window takes no input.
            let Some(overlay) = handle.secant_overlay() else {
                return false;
            };
            let took = frame::secant_overlay::dispatch(&overlay, |overlay| {
                overlay.root().handle_mouse(
                    kind,
                    x,
                    y,
                    button,
                    modifiers,
                    click_count,
                    delta_x,
                    delta_y,
                )
            });
            frame::run_overlay_requests(&handle, &overlay);
            took
        },
    )
}

/// Forward a key event. `key` is the key's name ("a", "enter", "escape",
/// "backspace", "left", ...); `key_char` is the text the key would type
/// (null when none, e.g. for cmd-chords or named keys).
/// Returns true when the chrome consumed the event.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_handle_key(
    handle: *mut c_void,
    is_down: bool,
    key: *const c_char,
    key_char: *const c_char,
    modifiers: u32,
    is_held: bool,
) -> bool {
    let _ = is_held;
    unsafe {
        ffi_guard(
            "tangent_gpui_window_handle_key",
            || false,
            || {
                let Some(handle) = window_from(handle) else {
                    return false;
                };
                if key.is_null() {
                    return false;
                }
                // A dead window takes no input.
                let Some(overlay) = handle.secant_overlay() else {
                    return false;
                };
                let name = c_str_to_string(key);
                let text = (!key_char.is_null()).then(|| c_str_to_string(key_char));
                let took = frame::secant_overlay::dispatch(&overlay, |overlay| {
                    overlay
                        .root()
                        .handle_key(is_down, &name, text.as_deref(), modifiers)
                });
                frame::run_overlay_requests(&handle, &overlay);
                took
            },
        )
    }
}

// =============================================================================
// Window state from the host
// =============================================================================

ffi_window_setter! {
    /// Set which global tab this window is viewing; null clears selection when
    /// the committed space host is empty. The URL bar is NOT derived here:
    /// `url_text` has one writer, `tangent_gpui_window_set_page`, which the
    /// host pushes in the same sync with that page's security level.
    fn tangent_gpui_window_set_active_tab(
        tab_id: *const u8,
        profile_key: *const c_char,
    ) => |state| {
        let next = if tab_id.is_null() {
            None
        } else {
            let id_bytes = std::slice::from_raw_parts(tab_id, 16);
            let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
            let key = parse_tab_key(profile_key, bytes_to_uuid(id));
            if key.is_none() {
                // An identity this window cannot name is no displayed tab.
                log::error!("set_active_tab: malformed tab identity; clearing selection");
            }
            key
        };
        if state.active_tab_id == next {
            return false;
        }
        state.active_tab_id = next;
        // Every other window derives "viewed elsewhere" from this fact at
        // render, so every window repaints, not just this one.
        frame::notify_all_windows();
        true
    }
}

ffi_window_setter! {
    /// Set or clear the latest controllable media session. All borrowed bytes
    /// are copied before returning; null `tab_id` clears the chip.
    fn tangent_gpui_window_set_media(
        tab_id: *const u8,
        profile_key: *const c_char,
        title: *const c_char,
        playing: bool,
        can_previous: bool,
        can_next: bool,
        artwork_png: *const u8,
        artwork_png_len: usize,
        can_mute: bool,
        player_muted: bool,
    ) => |state| {
        if tab_id.is_null() {
            return state.media.take().is_some();
        }
        let id_bytes = std::slice::from_raw_parts(tab_id, 16);
        let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
        let Some(key) = parse_tab_key(profile_key, bytes_to_uuid(id)) else {
            log::error!("set_media: malformed tab identity; clearing the chip");
            return state.media.take().is_some();
        };
        let prev = state.media.as_ref().filter(|m| m.key == key);
        let (duration_ms, position_ms, playback_rate, position_updated_at) = match prev {
            Some(m) => (m.duration_ms, m.position_ms, m.playback_rate, m.position_updated_at),
            None => (0, 0, 0.0, None),
        };
        let next = Some(crate::state::MediaStatus {
            key,
            title: c_str_to_string(title),
            playing,
            can_previous,
            can_next,
            player_muted: can_mute.then_some(player_muted),
            artwork_png: copy_png(artwork_png, artwork_png_len),
            duration_ms,
            position_ms,
            playback_rate,
            position_updated_at,
        });
        if state.media == next {
            return false;
        }
        state.media = next;
        true
    }
}

ffi_window_setter! {
    /// Update playback duration, position, and rate for the active media chip.
    fn tangent_gpui_window_set_media_position(
        duration_ms: u64,
        position_ms: u64,
        playback_rate: f64,
    ) => |state| {
        let Some(media) = state.media.as_mut() else {
            return false;
        };
        let clamped_pos = if duration_ms > 0 { position_ms.min(duration_ms) } else { position_ms };
        let rate = if playback_rate.is_finite() && playback_rate >= 0.0 { playback_rate } else { 0.0 };
        media.duration_ms = duration_ms;
        media.position_ms = clamped_pos;
        media.playback_rate = rate;
        media.position_updated_at = Some(std::time::Instant::now());
        true
    }
}

ffi_window_setter! {
    /// Set the page this window's top bar names: its visible URL and the
    /// `security_state::SecurityLevel` Chromium reports for that same entry.
    /// The only writer of either, so the two always describe one page.
    fn tangent_gpui_window_set_page(url: *const c_char, security_level: u8) => |state| {
        if url.is_null() {
            return false;
        }
        let url = c_str_to_string(url);
        let level = crate::state::SecurityLevel::from_host(security_level);
        if state.url_text == url && state.security_level == level {
            return false;
        }
        state.url_text = url;
        state.security_level = level;
        true
    }
}

ffi_window_setter! {
    /// Push the latest captured web-content frame for glass overlays to draw and
    /// blur. `io_surface` is a borrowed IOSurfaceRef, retained here for as long as
    /// the frame is displayed; null clears the frame when capture stops. The
    /// rect is where the captured page belongs in the window (points, top-down),
    /// and the content rect is the part of the buffer that holds it (buffer
    /// pixels): that part paints on that rect and nowhere else.
    fn tangent_gpui_window_set_content_frame(
        io_surface: *mut c_void,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        content_x: i32,
        content_y: i32,
        content_width: i32,
        content_height: i32,
    ) => |state| {
        let frame = std::ptr::NonNull::new(io_surface.cast::<objc2_io_surface::IOSurfaceRef>())
            .and_then(|surface| {
                // SAFETY: the host passes a live IOSurfaceRef borrowed for this call.
                let buffer = pixel_buffer_over_io_surface(unsafe { surface.as_ref() })?;
                let frame = crate::state::ContentFrame::new(
                    buffer,
                    (x, y, width, height),
                    (content_x, content_y, content_width, content_height),
                );
                if frame.is_none() {
                    log::warn!(
                        "content frame dropped: page {x},{y} {width}x{height}, \
                         content {content_x},{content_y} {content_width}x{content_height}"
                    );
                }
                frame
            });
        // Dedup the idle case: repeated null pushes while nothing is shown.
        if frame.is_none() && state.content_frame.is_none() {
            return false;
        }
        state.content_frame = frame;
        true
    }
}

// -----------------------------------------------------------------------------
// NSTextInputClient for the window's chrome. The focused field is the
// authority: the host asks, and holds no copy.
// -----------------------------------------------------------------------------

use frame::secant_text_input as text_input;

/// A host string for the input method's text. Text is never logged here.
fn text_input_string(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: non-null, a NUL-terminated string the host owns for this call.
    unsafe { std::ffi::CStr::from_ptr(text) }
        .to_str()
        .ok()
        .map(str::to_string)
}

/// Whether this window's chrome takes text through the host's input client.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_supported(handle: *mut c_void) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_supported",
        || false,
        || window_from(handle).is_some_and(|entry| text_input::supported(&entry)),
    )
}

/// Where an input method's candidates belong, in window points. False while
/// no chrome field holds the keyboard.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_rect(
    handle: *mut c_void,
    x: *mut f64,
    y: *mut f64,
    width: *mut f64,
    height: *mut f64,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_rect",
        || false,
        || {
            if x.is_null() || y.is_null() || width.is_null() || height.is_null() {
                return false;
            }
            let Some([rx, ry, rw, rh]) =
                window_from(handle).and_then(|entry| text_input::rect(&entry))
            else {
                return false;
            };
            // SAFETY: non-null out-pointers the host owns for this call.
            unsafe {
                *x = f64::from(rx);
                *y = f64::from(ry);
                *width = f64::from(rw);
                *height = f64::from(rh);
            }
            true
        },
    )
}

/// Whether the focused field is a password, which no input method may see.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_secure(handle: *mut c_void) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_secure",
        || false,
        || window_from(handle).is_some_and(|entry| text_input::secure(&entry)),
    )
}

/// A range of the focused field, in UTF-16 units. which: 0 the selection,
/// 1 the composition, 2 the whole text. False when there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_range(
    handle: *mut c_void,
    which: u32,
    location: *mut u32,
    length: *mut u32,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_range",
        || false,
        || {
            if location.is_null() || length.is_null() {
                return false;
            }
            let Some((start, count)) =
                window_from(handle).and_then(|entry| text_input::range(&entry, which))
            else {
                return false;
            };
            // SAFETY: non-null out-pointers the host owns for this call.
            unsafe {
                *location = start;
                *length = count;
            }
            true
        },
    )
}

/// The focused field's text in a UTF-16 range, as shown (a secure field's
/// bullets). Writes at most `capacity` units and returns how many; -1 when
/// the range is not in the text.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_substring(
    handle: *mut c_void,
    location: u32,
    length: u32,
    out: *mut u16,
    capacity: u32,
) -> i32 {
    ffi_guard(
        "tangent_gpui_window_text_input_substring",
        || -1,
        || {
            let Some(units) = window_from(handle)
                .and_then(|entry| text_input::substring(&entry, location, length))
            else {
                return -1;
            };
            let count = units.len().min(capacity as usize).min(i32::MAX as usize);
            if count > 0 {
                if out.is_null() {
                    return -1;
                }
                // SAFETY: the host owns `capacity` writable units at `out`,
                // and `count` is no more than that.
                unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), out, count) };
            }
            count as i32
        },
    )
}

/// Select a UTF-16 range of the focused field: the text sent next replaces it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_select(
    handle: *mut c_void,
    location: u32,
    length: u32,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_select",
        || false,
        || window_from(handle).is_some_and(|entry| text_input::select(&entry, location, length)),
    )
}

/// An input method's final text (UTF-8), into the focused field.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_commit(
    handle: *mut c_void,
    text: *const c_char,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_commit",
        || false,
        || {
            let Some(text) = text_input_string(text) else {
                return false;
            };
            window_from(handle).is_some_and(|entry| text_input::commit(&entry, &text))
        },
    )
}

/// An input method's text in progress (UTF-8); the selection is in UTF-16
/// units of it, location UINT32_MAX for none. Empty text cancels.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_compose(
    handle: *mut c_void,
    text: *const c_char,
    selection_location: u32,
    selection_length: u32,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_text_input_compose",
        || false,
        || {
            let Some(text) = text_input_string(text) else {
                return false;
            };
            let selection =
                (selection_location != u32::MAX).then_some((selection_location, selection_length));
            window_from(handle).is_some_and(|entry| text_input::compose(&entry, &text, selection))
        },
    )
}

/// Accept the composition as typed. Returns its length in UTF-16 units; 0
/// when nothing was being composed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_text_input_confirm(handle: *mut c_void) -> u32 {
    ffi_guard(
        "tangent_gpui_window_text_input_confirm",
        || 0,
        || window_from(handle).map_or(0, |entry| text_input::confirm(&entry)),
    )
}

/// Open the command palette. mode: 0 = navigate, 1 = new tab.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_open_palette(handle: *mut c_void, mode: u8) {
    ffi_guard(
        "tangent_gpui_window_open_palette",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            let mode = match mode {
                1 => PaletteMode::NewTab,
                _ => PaletteMode::Navigate,
            };
            frame::update_frame_later(&handle, move |frame| frame.open_palette(mode));
        },
    )
}

/// The build's pinned account service: 0 for none, 1 for the real one, 2 for tests.
/// Never take a URL from UI events.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_account_service() -> u8 {
    match commands::sync_origin() {
        Some(tangent_sync_browser::SERVICE) => 1,
        Some(_) => 2,
        None => 0,
    }
}

static ACCOUNT: std::sync::Mutex<Option<tangent_sync_browser::Browser>> =
    std::sync::Mutex::new(None);

/// This library owns both the engine and its processor subscriptions.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_sync_api() -> *const c_void {
    std::ptr::from_ref(&tangent_sync_browser::CONNECTION_API).cast()
}

/// Called by the account queue after a paused start. The coordinator owns
/// this incarnation until it closes and releases the port through sync_api.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_sync_port(changed: Option<extern "C" fn()>) -> *mut c_void {
    ffi_guard("sync_port", std::ptr::null_mut, || {
        ACCOUNT
            .lock()
            .ok()
            .and_then(|a| a.as_ref()?.observe(changed))
            .map_or(std::ptr::null_mut(), |port| {
                Box::into_raw(Box::new(port)).cast()
            })
    })
}

/// Private account coordinator, on the same serial queue as sync_request.
///
/// # Safety
/// Input buffers must be readable for their stated lengths. The callback
/// must consume its borrowed slice before returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_start_account(
    input: *const u8,
    length: usize,
    owner: *const u8,
    owner_len: usize,
    context: *mut c_void,
    reply: extern "C" fn(*mut c_void, *const u8, usize),
) {
    let result = ffi_guard(
        "start_account",
        || None,
        || {
            if input.is_null() || owner.is_null() || length > 16 << 20 || owner_len > 64 << 20 {
                return None;
            }
            let request =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(input, length) })
                    .ok()?;
            let private =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(owner, owner_len) })
                    .ok()?;
            let mut account = ACCOUNT.lock().ok()?;
            if account.is_none() {
                *account = tangent_sync_browser::Browser::new(commands::sync_origin()?);
            }
            serde_json::to_vec(&account.as_mut()?.native_start(request, private)).ok()
        },
    );
    if let Some(bytes) = result {
        reply(context, bytes.as_ptr(), bytes.len());
    }
}

/// Serial account queue only. The reply borrows the output for this call.
/// No window handle, UI state, or event queue participates in sync.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_sync_request(
    input: *const u8,
    length: usize,
    context: *mut c_void,
    reply: extern "C" fn(*mut c_void, *const u8, usize),
) {
    use tangent_sync_browser::Browser;
    let result = ffi_guard(
        "sync_request",
        || None,
        || {
            if input.is_null() || length > 16 << 20 {
                return None;
            }
            let bytes = unsafe { std::slice::from_raw_parts(input, length) };
            let request = serde_json::from_slice(bytes).ok()?;
            let mut account = ACCOUNT.lock().ok()?;
            if account.is_none() {
                *account = Browser::new(commands::sync_origin()?);
            }
            serde_json::to_vec(&account.as_mut()?.request(request)).ok()
        },
    );
    if let Some(bytes) = result {
        reply(context, bytes.as_ptr(), bytes.len());
    }
}

/// The command table's length: how many bindings the host installs.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_command_binding_count() -> u32 {
    ffi_guard(
        "tangent_gpui_command_binding_count",
        || 0,
        || u32::try_from(commands::bindings().len()).unwrap_or(0),
    )
}

/// One row of the command table for the host's menu bar: the command id it
/// claims, its key (`key_code` 0 = none) and, when it is a new menu item, its
/// menu and title. Strings are static; out of range or a null `out` = false.
///
/// # Safety
/// `out` is null or points to writable storage for one
/// [`CommandBindingInfo`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_command_binding_at(
    index: u32,
    out: *mut CommandBindingInfo,
) -> bool {
    ffi_guard(
        "tangent_gpui_command_binding_at",
        || false,
        || {
            let Some(out) = NonNull::new(out) else {
                return false;
            };
            let Some(binding) = commands::bindings().get(index as usize) else {
                return false;
            };
            let info = CommandBindingInfo {
                command: binding.command,
                key_code: binding.key.map_or(0, |key| key.code),
                modifiers: binding.key.map_or(0, |key| key.modifiers),
                menu: binding.menu,
                title: binding.title.map_or(ptr::null(), |title| title.as_ptr()),
            };
            // SAFETY: the caller hands one writable CommandBindingInfo.
            unsafe { out.as_ptr().write(info) };
            true
        },
    )
}

/// Typed replies to the presenting window. No source paths or URLs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_onboarding_update(
    handle: *mut c_void,
    json: *const c_char,
) {
    ffi_guard(
        "tangent_gpui_window_onboarding_update",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            // SAFETY: json is borrowed from the caller for this call only.
            let raw = unsafe { c_str_to_string(json) };
            let reply =
                serde_json::from_str(&raw).unwrap_or(crate::onboarding::transfer::Reply::Error {
                    message: "Couldn’t read the import result.".into(),
                });
            frame::update_frame_later(&handle, move |frame| frame.onboarding_import_reply(reply));
        },
    )
}

/// Called only for the initial regular viewport selected by the host.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_start_onboarding(handle: *mut c_void) -> bool {
    ffi_guard(
        "tangent_gpui_window_start_onboarding",
        || false,
        || {
            let Some(handle) = window_from(handle) else {
                return false;
            };
            frame::update_frame_later(&handle, |frame| frame.start_onboarding(true));
            true
        },
    )
}

/// Offer a Chromium command id to the command table. Every command
/// the host executes — menu item, accelerator or a direct call — reaches
/// here first; a claimed id runs in this window's one executor
/// ([`frame::BrowserFrame::run_command`]) and the host stops. False = not
/// Tangent's; the host's own handling continues. Find on a page Tangent
/// draws goes to that page's search field, if it has one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_run_command(
    handle: *mut c_void,
    command: i32,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_run_command",
        || false,
        || {
            let Some(command) = commands::claimed(command) else {
                let Some(handle) = window_from(handle).filter(|_| commands::is_find(command))
                else {
                    return false;
                };
                let searches = handle
                    .state
                    .try_borrow()
                    .is_ok_and(|state| frame::secant_overlay::DrawnPage::finds(&state));
                if searches {
                    frame::update_frame_later(&handle, |frame| frame.search_drawn_page());
                }
                return searches;
            };
            let Some(handle) = window_from(handle) else {
                // Claimed but no live window: still Tangent's, so the stock
                // handler must not run it either.
                return true;
            };
            frame::update_frame_later(&handle, move |frame| frame.run_command(command));
            true
        },
    )
}

/// What a Chromium or Tangent command id would do in this window now, for the
/// menu bar: one of `COMMAND_STATE_*`. Asking changes nothing. A window that is
/// busy drawing answers that the command acts, so nothing greys out for that.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_command_state(
    handle: *mut c_void,
    command: i32,
) -> i32 {
    ffi_guard(
        "tangent_gpui_window_command_state",
        || 0,
        || {
            commands::command_state(command, |command| {
                window_from(handle).is_some_and(|handle| {
                    handle
                        .state
                        .try_borrow()
                        .map_or(true, |state| command.acts_in(&state))
                })
            })
        },
    )
}

/// Close the command palette.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_close_palette(handle: *mut c_void) {
    ffi_guard(
        "tangent_gpui_window_close_palette",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            frame::update_frame_later(&handle, move |frame| frame.close_palette());
        },
    )
}

/// The extension action popup's page size while it shows; 0×0 once it
/// closed by itself, or when the click opened none (frame/extension_popup.rs).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_extension_popup(
    handle: *mut c_void,
    width: f32,
    height: f32,
) {
    ffi_guard(
        "tangent_gpui_window_set_extension_popup",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            let page = (width > 0.0 && height > 0.0).then(|| {
                crate::ui_types::size(crate::ui_types::px(width), crate::ui_types::px(height))
            });
            frame::update_frame_later(&handle, move |frame| frame.set_extension_popup(page));
        },
    )
}

/// Show (non-empty `extension_id`) or hide (null/empty) the native extension
/// side panel card on the right of the island, separated from the page by an
/// 8pt space-frame gap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_extension_side_panel(
    handle: *mut c_void,
    extension_id: *const c_char,
    title: *const c_char,
    icon_png: *const u8,
    icon_png_len: usize,
    width: f32,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_set_extension_side_panel",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let next = if extension_id.is_null() {
                    None
                } else {
                    let id = c_str_to_string(extension_id);
                    if id.is_empty() {
                        None
                    } else {
                        Some(crate::state::ExtensionSidePanelState {
                            extension_id: id,
                            title: if title.is_null() {
                                String::new()
                            } else {
                                c_str_to_string(title)
                            },
                            icon_png: copy_png(icon_png, icon_png_len),
                            width: if width.is_finite() && width > 0.0 {
                                width
                            } else {
                                360.0
                            },
                        })
                    }
                };
                let changed = handle.state.borrow_mut().set_extension_side_panel(next);
                if changed {
                    WindowState::report_viewport_geometry(&handle.state);
                    frame::notify_window(&handle);
                }
            },
        )
    }
}

ffi_window_setter! {
    /// Start the inline space-rename editor for `space_id` (host-driven, from
    /// the space context menu's Rename command). Seeds the edit buffer with the
    /// space's current name; the space header shows an editable field that
    /// takes the keys until it emits space_renamed or the editor closes.
    fn tangent_gpui_window_begin_space_rename(space_id: *const c_char) => |state| {
        let Ok(uuid) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
            return false;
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
        state.begin_rename(crate::state::Rename {
            target: crate::state::RenameTarget::Space(uuid),
            seed: name.unwrap_or_default(),
        });
        true
    }
}

/// Open the searchable emoji/Phosphor picker for a space.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_begin_space_icon_picker(
    handle: *mut c_void,
    space_id: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_begin_space_icon_picker",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
                    return;
                };
                frame::update_frame_later(&handle, move |frame| {
                    frame.open_icon_picker(crate::state::IconPickerTarget::Space(space_id))
                });
            },
        )
    }
}

/// Open the shared searchable emoji/Phosphor picker for a saved folder.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_begin_saved_folder_icon_picker(
    handle: *mut c_void,
    folder_id: *const c_char,
    profile_key: *const c_char,
    space_id: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_begin_saved_folder_icon_picker",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let Ok(folder_id) = uuid::Uuid::parse_str(&c_str_to_string(folder_id)) else {
                    return;
                };
                let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
                    return;
                };
                let Some(folder_target) = parse_saved_target(profile_key, space_id, folder_id)
                else {
                    return;
                };
                frame::update_frame_later(&handle, move |frame| {
                    frame.open_icon_picker(crate::state::IconPickerTarget::SavedFolder(
                        folder_target,
                    ))
                });
            },
        )
    }
}

/// The user chose "Delete folder and N items…" in the host's native folder
/// menu. The chrome asks in its own alert, a native sheet in its own words,
/// naming the folder and counting its items from this window's saved
/// projection. Only Delete answers, as saved_folder_delete_confirmed; a folder
/// this window does not show asks nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_confirm_saved_folder_delete(
    handle: *mut c_void,
    folder_id: *const c_char,
    profile_key: *const c_char,
    space_id: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_confirm_saved_folder_delete",
            || (),
            || {
                let Some(entry) = window_from(handle) else {
                    return;
                };
                let Ok(folder_id) = uuid::Uuid::parse_str(&c_str_to_string(folder_id)) else {
                    return;
                };
                let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
                    return;
                };
                let Some(target) = parse_saved_target(profile_key, space_id, folder_id) else {
                    return;
                };
                let Some((title, items)) = entry.state.borrow().saved_folder_contents(&target)
                else {
                    log::warn!("confirm_saved_folder_delete: the window does not show that folder");
                    return;
                };
                // Presented outside every borrow: attaching a sheet moves key
                // status, which reaches the host and can call back in.
                #[cfg(target_os = "macos")]
                {
                    let alert = alerts::delete_folder_with_contents(&title, items);
                    let window_id = handle as usize as u64;
                    alerts::present_sheet(entry.window.ns_view(), &alert, move |answer| {
                        if answer != Some(0) {
                            return;
                        }
                        // The window can close while its sheet is up.
                        let Some(entry) = frame::window_entry(window_id) else {
                            return;
                        };
                        frame::HostBridge::for_window(entry.state.clone()).emit(
                            crate::host_event::HostEvent::SavedFolderDeleteConfirmed { target },
                        );
                    });
                }
                #[cfg(not(target_os = "macos"))]
                let _ = (target, title, items);
            },
        )
    }
}

/// Chromium asks the user a question in this window (remove an extension,
/// reload for one, close with downloads running, a page's alert, confirm or
/// prompt). The chrome asks in its own alert, a native sheet on this window,
/// from the facts: `question` is a TANGENT_CONFIRM_*, `words` its `word_count`
/// words, `count` and `flags` as that kind says. A pressed button answers
/// confirm_answered with `id`. False when nothing was presented.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_confirm(
    handle: *mut c_void,
    id: u32,
    question: u32,
    words: *const *const c_char,
    word_count: usize,
    count: u32,
    flags: u32,
) -> bool {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_confirm",
            || false,
            || {
                let Some(entry) = window_from(handle) else {
                    return false;
                };
                let words = if words.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(words, word_count)
                        .iter()
                        .map(|word| c_str_to_string(*word))
                        .collect()
                };
                #[cfg(target_os = "macos")]
                {
                    let Some(question) =
                        window_confirm::Question::from_host(question, words, count, flags)
                    else {
                        log::warn!("tangent_gpui_window_confirm: unknown question {question}");
                        return false;
                    };
                    // Presented outside every borrow: attaching a sheet moves
                    // key status, which reaches the host and can call back in.
                    window_confirm::ask(handle as usize as u64, &entry, id, &question)
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = (entry, id, question, words, count, flags);
                    false
                }
            },
        )
    }
}

/// Takes question `id`'s sheet down unanswered: Chromium no longer asks, or
/// the window is closing.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_withdraw_confirm(id: u32) {
    ffi_guard(
        "tangent_gpui_withdraw_confirm",
        || (),
        || {
            #[cfg(target_os = "macos")]
            window_confirm::withdraw(id);
            #[cfg(not(target_os = "macos"))]
            let _ = id;
        },
    )
}

/// Open the theme picker for the space named by a native Space menu. The host
/// call is deferred through the same panic and re-entrancy firewall as the
/// palette and icon picker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_open_theme_picker(
    handle: *mut c_void,
    space_id: *const c_char,
) {
    unsafe {
        ffi_guard(
            "tangent_gpui_window_open_theme_picker",
            || (),
            || {
                let Some(handle) = window_from(handle) else {
                    return;
                };
                let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
                    return;
                };
                frame::update_frame_later(&handle, move |frame| {
                    frame.open_theme_picker_for_space(space_id)
                });
            },
        )
    }
}

ffi_window_setter! {
    /// Start the inline tab-rename editor for `tab_id` (host-driven, in
    /// response to the tab menu's Rename). Seeds the buffer with the tab's
    /// current title; the tab row shows an editable field that takes the keys
    /// until it emits tab_renamed or the editor closes.
    fn tangent_gpui_window_begin_tab_rename(
        tab_id: *const c_char,
        profile_key: *const c_char,
    ) => |state| {
        let Ok(uuid) = uuid::Uuid::parse_str(&c_str_to_string(tab_id)) else {
            return false;
        };
        let Some(key) = parse_tab_key(profile_key, uuid) else {
            return false;
        };
        // Seed with this exact profile-scoped tab's current title.
        let name = state
            .tabs
            .iter()
            .find(|t| t.key == key)
            .map(|t| t.title.clone());
        state.begin_rename(crate::state::Rename {
            target: crate::state::RenameTarget::Tab(key),
            seed: name.unwrap_or_default(),
        });
        true
    }
}

ffi_window_setter! {
    /// Start the inline saved-folder rename editor for `folder_id`
    /// (host-driven, right after the space menu's New Folder command creates
    /// one). Seeds the buffer with the folder row's current title; the folder
    /// row shows an editable field that takes the keys until it emits
    /// saved_folder_renamed or the editor closes.
    fn tangent_gpui_window_begin_saved_folder_rename(
        folder_id: *const c_char,
        profile_key: *const c_char,
        space_id: *const c_char,
    ) => |state| {
        let Ok(uuid) = uuid::Uuid::parse_str(&c_str_to_string(folder_id)) else {
            return false;
        };
        let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
            return false;
        };
        let Some(target) = parse_saved_target(profile_key, space_id, uuid) else {
            return false;
        };
        state.begin_saved_rename(target, true)
    }
}

ffi_window_setter! {
    /// Start the same inline saved-row editor for a saved URL row selected from
    /// its context menu. The complete target remains attached to the editor.
    fn tangent_gpui_window_begin_saved_tab_rename(
        saved_id: *const c_char,
        profile_key: *const c_char,
        space_id: *const c_char,
    ) => |state| {
        let Ok(uuid) = uuid::Uuid::parse_str(&c_str_to_string(saved_id)) else {
            return false;
        };
        let Ok(space_id) = uuid::Uuid::parse_str(&c_str_to_string(space_id)) else {
            return false;
        };
        let Some(target) = parse_saved_target(profile_key, space_id, uuid) else {
            return false;
        };
        state.begin_saved_rename(target, false)
    }
}

ffi_window_setter! {
    /// Project DisplayedPresentation::RemoteActive, including the bitmap used
    /// by the chrome-drawn overlay card.
    fn tangent_gpui_window_set_remote_active(
        profile_key: *const c_char,
        tab_uuid: *const c_char,
        title: *const c_char,
        favicon_png: *const u8,
        favicon_png_len: usize
    ) => |state| {
        if tab_uuid.is_null() {
            return false;
        }
        let Ok(tab_id) = c_str_to_string(tab_uuid).parse::<uuid::Uuid>() else {
            return false;
        };
        let Some(target) = parse_tab_key(profile_key, tab_id) else {
            return false;
        };
        let title = if title.is_null() {
            String::new()
        } else {
            c_str_to_string(title)
        };
        let preserved_snapshot = state
            .ghost
            .as_ref()
            .filter(|existing| existing.target == target)
            .and_then(|existing| existing.snapshot_png.clone());
        let next = Some(crate::state::RemoteActiveOverlay {
            target,
            title,
            favicon_png: copy_png(favicon_png, favicon_png_len),
            snapshot_png: preserved_snapshot,
        });
        if state.ghost == next {
            return false;
        }
        state.ghost = next;
        true
    }
}

ffi_window_setter! {
    /// Attach a captured page-contents PNG to the active RemoteActive overlay
    /// when it still names the same `(profile_key, tab_uuid)` target.
    fn tangent_gpui_window_set_remote_active_snapshot(
        profile_key: *const c_char,
        tab_uuid: *const c_char,
        snapshot_png: *const u8,
        snapshot_png_len: usize
    ) => |state| {
        if tab_uuid.is_null() {
            return false;
        }
        let Ok(tab_id) = c_str_to_string(tab_uuid).parse::<uuid::Uuid>() else {
            return false;
        };
        let Some(target) = parse_tab_key(profile_key, tab_id) else {
            return false;
        };
        let Some(ghost) = state.ghost.as_mut() else {
            return false;
        };
        if ghost.target != target {
            return false;
        }
        let next = copy_png(snapshot_png, snapshot_png_len);
        if ghost.snapshot_png == next {
            return false;
        }
        ghost.snapshot_png = next;
        true
    }
}

ffi_window_setter! {
    /// Hide the ghost viewport (a tab is active in this window again).
    fn tangent_gpui_window_clear_ghost() => |state| {
        state.ghost.take().is_some()
    }
}

/// Set/clear this window's no-NTP empty (zero-tab) state. When Landing goes
/// away, also release its inline input's keyboard claim. This is hand-written
/// rather than using `ffi_window_setter!` because the entity update must happen
/// only after the `WindowState` RefCell borrow is dropped and must go through
/// `update_frame_later` at the host→frame boundary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_empty(handle: *mut c_void, empty: bool) {
    ffi_guard(
        "tangent_gpui_window_set_empty",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            let changed = {
                let mut state = handle.state.borrow_mut();
                let changed = state.empty_state != empty;
                state.empty_state = empty;
                changed
            };
            if changed {
                frame::notify_window(&handle);
            }
            if !empty {
                frame::update_frame_later(&handle, move |frame| frame.release_landing_input());
            }
        },
    )
}

/// Project only the document that receives page commands.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_translation(
    window: *mut c_void,
    document: *const c_char,
    receipt: *const c_char,
    on_peek: bool,
) {
    ffi_guard(
        "tangent_gpui_window_set_translation",
        || (),
        || {
            let Some(entry) = window_from(window) else {
                return;
            };
            let document = unsafe { c_str_to_string(document) };
            let receipt = unsafe { c_str_to_string(receipt) };
            frame::update_frame_later(&entry, move |frame| {
                frame.project_translation(document, receipt, on_peek)
            });
        },
    );
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_translate_page(
    window: *mut c_void,
    parent: *mut c_void,
    json: *const c_char,
    context: *mut c_void,
    done: extern "C" fn(*mut c_void, *const c_char),
) {
    ffi_guard(
        "tangent_gpui_translate_page",
        || (),
        || {
            let reply = frame::translation::Reply::new(context, done);
            let Some(entry) = window_from(window) else {
                return;
            };
            let json = unsafe { c_str_to_string(json) };
            frame::update_frame_later(&entry, move |frame| {
                frame.open_translation(window as usize as u64, parent, json, reply);
            });
        },
    );
}

/// Bridge version.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_version() -> *const c_char {
    ffi_guard("tangent_gpui_version", ptr::null, || {
        static VERSION: &[u8] = b"0.15.0\0";
        VERSION.as_ptr() as *const c_char
    })
}

// Reviewed by tests/abi_drift.rs against the actual header and Rust exports.
// Any field/type/signature edit changes at least one value,
// which in turn changes the runtime fingerprint and rejects a stale peer.
pub const ABI_SOURCE_SCHEMA_HASHES: [u64; 4] = [
    0x6549_d0cb_4dfa_f3da,
    0x80ed_919d_f492_90d9,
    0xfb14_c15d_97d8_3cff,
    0xa974_4c92_23a4_0f24,
];

#[cfg(test)]
mod surface_ingress_tests {
    use super::*;
    use crate::surfaces::{ChooserAdapter, PermissionKind, SurfaceFacts};

    fn item(kind: u32, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind,
            flags: 0,
            key: 0,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    fn option(key: u64, flags: u32, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind: SURFACE_ITEM_CHOOSER_OPTION,
            flags,
            key,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    fn row(items: &[SurfaceItemInfo], count: usize, flags: u32) -> SurfaceInfo {
        SurfaceInfo {
            id: 42,
            pane: 1,
            kind: SURFACE_KIND_PERMISSION,
            flags,
            origin: c"meet.example.com".as_ptr(),
            secondary_origin: c"".as_ptr(),
            title: c"".as_ptr(),
            primary_label: c"".as_ptr(),
            secondary_label: c"".as_ptr(),
            items: if items.is_empty() {
                std::ptr::null()
            } else {
                items.as_ptr()
            },
            item_count: count,
            icon_png: std::ptr::null(),
            icon_png_len: 0,
        }
    }

    #[test]
    fn a_sign_in_row_parses_whole_or_not_at_all() {
        let keyed = |kind, key, text: &std::ffi::CStr| SurfaceItemInfo {
            key,
            ..item(kind, text)
        };
        let mut items = [
            item(SURFACE_ITEM_SIGN_IN_PROVIDER, c"google.com"),
            keyed(SURFACE_ITEM_SIGN_IN_ACCOUNT, 1, c"Ada"),
            item(SURFACE_ITEM_SIGN_IN_ADDRESS, c"ada@example.com"),
            keyed(SURFACE_ITEM_SIGN_IN_ACCOUNT, 2, c"Grace"),
            keyed(SURFACE_ITEM_SIGN_IN_OTHER, 3, c"google.com"),
        ];
        items[1].flags = SURFACE_ITEM_FLAG_LAST_USED;
        let parse = |items: &[SurfaceItemInfo], flags| {
            let mut info = row(items, items.len(), flags);
            info.kind = SURFACE_KIND_FEDCM;
            match unsafe { surface_from_ffi(&info) }.map(|s| s.facts) {
                Some(SurfaceFacts::FedCm(sheet)) => Some(sheet),
                _ => None,
            }
        };
        let sheet = parse(&items, 3 << SURFACE_SIGN_IN_CONTEXT_SHIFT).unwrap();
        assert_eq!(sheet.keys(), [1, 2, 3]);
        assert_eq!(sheet.reason, crate::surfaces::SignInReason::Continue);
        assert_eq!(
            (
                sheet.accounts[0].address.as_str(),
                sheet.accounts[0].last_used
            ),
            ("ada@example.com", true)
        );
        assert_eq!(
            (
                sheet.accounts[1].address.as_str(),
                sheet.accounts[1].last_used
            ),
            ("", false)
        );
        assert!(parse(&items, 6).is_none(), "an unknown state");
        assert!(
            parse(&items[2..], 0).is_none(),
            "an address without its account"
        );
        items[4].key = 2;
        assert!(parse(&items, 0).is_none(), "one key for two answers");
        items[4].key = 0;
        assert!(parse(&items, 0).is_none(), "an answer without a key");
    }

    fn chooser_row(items: &[SurfaceItemInfo], flags: u32) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_DEVICE_CHOOSER;
        info.title = c"example.com wants to connect".as_ptr();
        info.primary_label = c"Connect".as_ptr();
        info.secondary_label = c"Cancel".as_ptr();
        info
    }

    fn parse_chooser(info: &SurfaceInfo) -> Option<surfaces::DeviceChooser> {
        match unsafe { surface_from_ffi(info) }?.facts {
            SurfaceFacts::DeviceChooser(chooser) => Some(chooser),
            other => panic!("expected a device chooser, got {other:?}"),
        }
    }

    #[test]
    fn a_permission_row_parses_into_typed_facts() {
        let items = [item(1, c"Use your camera"), item(2, c"Use your microphone")];
        let info = row(&items, 2, SURFACE_FLAG_PERMISSION_ALLOW_ONCE);
        let surface = unsafe { surface_from_ffi(&info) }.expect("valid row");
        assert_eq!(surface.id.0, 42);
        assert_eq!(surface.pane, surfaces::Pane::Trailing);
        let SurfaceFacts::Permission(prompt) = surface.facts else {
            panic!("expected a permission prompt");
        };
        assert_eq!(prompt.origin, "meet.example.com");
        assert_eq!(prompt.embedding_origin, None);
        assert_eq!(prompt.requests[0].kind, PermissionKind::Camera);
        assert_eq!(prompt.requests[1].kind, PermissionKind::Microphone);
        assert!(prompt.allow_once_available);
        assert!(!prompt.quiet);
    }

    #[test]
    fn malformed_and_unknown_rows_are_dropped() {
        // A count with no array behind it.
        let info = row(&[], 3, 0);
        assert!(unsafe { surface_from_ffi(&info) }.is_none());
        // A kind this chrome does not know.
        let mut info = row(&[], 0, 0);
        info.kind = 999;
        assert!(unsafe { surface_from_ffi(&info) }.is_none());
    }

    fn auth_row(items: &[SurfaceItemInfo], flags: u32) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_HTTP_AUTH;
        info.origin = c"http://intranet.test".as_ptr();
        info
    }

    fn saved(key: u64, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind: SURFACE_ITEM_AUTH_SAVED_CREDENTIAL,
            flags: 0,
            key,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    #[test]
    fn an_auth_row_parses_with_and_without_a_saved_credential() {
        let info = auth_row(&[], SURFACE_FLAG_AUTH_NOT_PRIVATE);
        let SurfaceFacts::HttpAuth(auth) = unsafe { surface_from_ffi(&info) }.expect("valid").facts
        else {
            panic!("expected an auth challenge");
        };
        assert_eq!(auth.origin, "http://intranet.test");
        assert!(!auth.proxy);
        assert!(auth.not_private);
        assert_eq!(auth.saved, None);

        let items = [saved(9, c"ada")];
        let info = auth_row(&items, SURFACE_FLAG_AUTH_PROXY);
        let SurfaceFacts::HttpAuth(auth) = unsafe { surface_from_ffi(&info) }.expect("valid").facts
        else {
            panic!("expected an auth challenge");
        };
        assert!(auth.proxy);
        assert!(!auth.not_private);
        assert_eq!(
            auth.saved,
            Some(surfaces::SavedCredential {
                key: 9,
                username: "ada".into()
            })
        );
    }

    #[test]
    fn a_malformed_auth_row_is_dropped() {
        // An unchoosable credential, two credentials, a foreign item.
        for items in [
            vec![saved(0, c"ada")],
            vec![saved(1, c"ada"), saved(2, c"bob")],
            vec![item(SURFACE_ITEM_CHOOSER_OPTION, c"device")],
        ] {
            assert!(unsafe { surface_from_ffi(&auth_row(&items, 0)) }.is_none());
        }
    }

    fn download_row(items: &[SurfaceItemInfo], flags: u32) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_DOWNLOAD_WARNING;
        info.title = c"setup.pkg".as_ptr();
        info
    }

    fn download_action(key: u64, flags: u32, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind: SURFACE_ITEM_DOWNLOAD_ACTION,
            flags,
            key,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    #[test]
    fn a_download_warning_row_keeps_chromiums_words_and_order() {
        let items = [
            item(SURFACE_ITEM_DOWNLOAD_SUMMARY, c"This file may be dangerous"),
            item(
                SURFACE_ITEM_DOWNLOAD_DETAIL,
                c"Chrome blocks some downloads",
            ),
            download_action(1, SURFACE_ITEM_FLAG_PROMINENT, c"Delete from history"),
            download_action(2, 0, c"Download dangerous file"),
        ];
        let SurfaceFacts::DownloadWarning(warning) =
            unsafe { surface_from_ffi(&download_row(&items, 0)) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a download warning");
        };
        assert_eq!(warning.file_name, "setup.pkg");
        assert_eq!(warning.summary, "This file may be dangerous");
        assert_eq!(
            warning.detail.as_deref(),
            Some("Chrome blocks some downloads")
        );
        assert_eq!(
            warning.actions,
            [
                surfaces::SurfaceButton {
                    key: 1,
                    label: "Delete from history".into(),
                    prominent: true
                },
                surfaces::SurfaceButton {
                    key: 2,
                    label: "Download dangerous file".into(),
                    prominent: false
                },
            ]
        );

        // The detail line is optional.
        let items = [
            item(SURFACE_ITEM_DOWNLOAD_SUMMARY, c"Insecure download blocked"),
            download_action(1, 0, c"Delete"),
        ];
        let SurfaceFacts::DownloadWarning(warning) =
            unsafe { surface_from_ffi(&download_row(&items, 0)) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a download warning");
        };
        assert_eq!(warning.detail, None);
    }

    fn password_row(items: &[SurfaceItemInfo], federation: &std::ffi::CStr) -> SurfaceInfo {
        let mut info = row(items, items.len(), 0);
        info.kind = SURFACE_KIND_PASSWORD_SAVE;
        info.origin = c"example.com".as_ptr();
        info.secondary_origin = federation.as_ptr();
        info.title = c"Save password?".as_ptr();
        info
    }

    fn password_action(key: u64, flags: u32, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind: SURFACE_ITEM_PASSWORD_ACTION,
            flags,
            key,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    #[test]
    fn a_password_save_row_keeps_chromiums_words_and_order() {
        let items = [
            item(SURFACE_ITEM_PASSWORD_USERNAME, c"ada"),
            password_action(1, SURFACE_ITEM_FLAG_PROMINENT, c"Save"),
            password_action(2, 0, c"Never"),
        ];
        let SurfaceFacts::PasswordSave(prompt) =
            unsafe { surface_from_ffi(&password_row(&items, c"")) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a password prompt");
        };
        assert_eq!(prompt.title, "Save password?");
        assert_eq!(prompt.origin, "example.com");
        assert_eq!(prompt.username.as_deref(), Some("ada"));
        assert_eq!(prompt.federation, None);
        assert_eq!(
            prompt.actions,
            [
                surfaces::SurfaceButton {
                    key: 1,
                    label: "Save".into(),
                    prominent: true
                },
                surfaces::SurfaceButton {
                    key: 2,
                    label: "Never".into(),
                    prominent: false
                },
            ]
        );

        // A form with no username; a federated credential.
        let items = [password_action(1, SURFACE_ITEM_FLAG_PROMINENT, c"Save")];
        let SurfaceFacts::PasswordSave(prompt) =
            unsafe { surface_from_ffi(&password_row(&items, c"accounts.example")) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a password prompt");
        };
        assert_eq!(prompt.username, None);
        assert_eq!(prompt.federation.as_deref(), Some("accounts.example"));
    }

    #[test]
    fn a_malformed_password_save_row_is_dropped() {
        let username = || item(SURFACE_ITEM_PASSWORD_USERNAME, c"ada");
        for items in [
            // Nothing to choose.
            vec![username()],
            // An unchoosable and a repeated key.
            vec![password_action(0, 0, c"Save")],
            vec![
                password_action(1, 0, c"Save"),
                password_action(1, 0, c"Never"),
            ],
            // Out of order, doubled, or foreign.
            vec![password_action(1, 0, c"Save"), username()],
            vec![username(), username(), password_action(1, 0, c"Save")],
            vec![
                item(SURFACE_ITEM_DOWNLOAD_SUMMARY, c"x"),
                password_action(1, 0, c"Save"),
            ],
        ] {
            assert!(unsafe { surface_from_ffi(&password_row(&items, c"")) }.is_none());
        }
    }

    #[test]
    fn a_malformed_download_warning_row_is_dropped() {
        let summary = || item(SURFACE_ITEM_DOWNLOAD_SUMMARY, c"Dangerous");
        for items in [
            // Nothing to choose.
            vec![summary()],
            // No summary.
            vec![download_action(1, 0, c"Delete")],
            // An unchoosable and a repeated key.
            vec![summary(), download_action(0, 0, c"Delete")],
            vec![
                summary(),
                download_action(1, 0, c"Delete"),
                download_action(1, 0, c"Keep"),
            ],
            // Out of order, doubled, or foreign.
            vec![
                summary(),
                download_action(1, 0, c"Delete"),
                item(SURFACE_ITEM_DOWNLOAD_DETAIL, c"x"),
            ],
            vec![summary(), summary(), download_action(1, 0, c"Delete")],
            vec![
                summary(),
                item(SURFACE_ITEM_CHOOSER_OPTION, c"x"),
                download_action(1, 0, c"Delete"),
            ],
        ] {
            assert!(unsafe { surface_from_ffi(&download_row(&items, 0)) }.is_none());
        }
    }

    fn infobar_row(items: &[SurfaceItemInfo], flags: u32) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_INFOBAR;
        info.primary_label = c"Restore".as_ptr();
        info
    }

    #[test]
    fn an_infobar_row_parses_with_and_without_its_link() {
        let items = [
            item(
                SURFACE_ITEM_INFOBAR_MESSAGE,
                c"Chromium didn't shut down correctly.",
            ),
            item(SURFACE_ITEM_INFOBAR_LINK, c"Learn more"),
        ];
        let SurfaceFacts::InfoBar(infobar) =
            unsafe { surface_from_ffi(&infobar_row(&items, SURFACE_FLAG_INFOBAR_CLOSEABLE)) }
                .expect("valid row")
                .facts
        else {
            panic!("expected an infobar");
        };
        assert_eq!(infobar.message, "Chromium didn't shut down correctly.");
        assert_eq!(infobar.link.as_deref(), Some("Learn more"));
        assert_eq!(infobar.title, None);
        assert_eq!(infobar.ok_label.as_deref(), Some("Restore"));
        assert_eq!(infobar.cancel_label, None);
        assert!(infobar.closeable);

        let items = [item(SURFACE_ITEM_INFOBAR_MESSAGE, c"Pages may be slow")];
        let SurfaceFacts::InfoBar(infobar) = unsafe { surface_from_ffi(&infobar_row(&items, 0)) }
            .expect("valid row")
            .facts
        else {
            panic!("expected an infobar");
        };
        assert_eq!(infobar.link, None);
        assert!(!infobar.closeable);
    }

    #[test]
    fn a_malformed_infobar_row_is_dropped() {
        let message = || item(SURFACE_ITEM_INFOBAR_MESSAGE, c"m");
        let link = || item(SURFACE_ITEM_INFOBAR_LINK, c"l");
        for items in [
            vec![],
            vec![link()],
            vec![link(), message()],
            vec![message(), message()],
            vec![message(), link(), link()],
            vec![message(), item(SURFACE_ITEM_CHOOSER_OPTION, c"x")],
        ] {
            assert!(unsafe { surface_from_ffi(&infobar_row(&items, 0)) }.is_none());
        }
    }

    fn sad_tab_row(items: &[SurfaceItemInfo], button: &std::ffi::CStr) -> SurfaceInfo {
        let mut info = row(items, items.len(), 0);
        info.kind = SURFACE_KIND_SAD_TAB;
        info.title = c"Aw, Snap!".as_ptr();
        info.primary_label = button.as_ptr();
        info
    }

    #[test]
    fn a_sad_tab_row_keeps_chromiums_words_and_advice_in_order() {
        let items = [
            item(SURFACE_ITEM_SAD_TAB_MESSAGE, c"Something went wrong."),
            item(SURFACE_ITEM_SAD_TAB_SUB_MESSAGE, c"Close other tabs"),
            item(SURFACE_ITEM_SAD_TAB_SUB_MESSAGE, c"Restart Chromium"),
            item(SURFACE_ITEM_SAD_TAB_ERROR_CODE, c"Error code: SIGSEGV"),
            item(SURFACE_ITEM_SAD_TAB_LINK, c"Learn more"),
        ];
        let SurfaceFacts::SadTab(sad) =
            unsafe { surface_from_ffi(&sad_tab_row(&items, c"Reload")) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a sad tab");
        };
        assert_eq!(
            sad,
            surfaces::SadTab {
                title: "Aw, Snap!".into(),
                message: "Something went wrong.".into(),
                advice: vec!["Close other tabs".into(), "Restart Chromium".into()],
                error_code: "Error code: SIGSEGV".into(),
                button_label: "Reload".into(),
                link: "Learn more".into(),
            }
        );

        // A first crash has no advice.
        let items = [
            item(SURFACE_ITEM_SAD_TAB_MESSAGE, c"Something went wrong."),
            item(SURFACE_ITEM_SAD_TAB_ERROR_CODE, c"Error code: SIGSEGV"),
            item(SURFACE_ITEM_SAD_TAB_LINK, c"Learn more"),
        ];
        let SurfaceFacts::SadTab(sad) =
            unsafe { surface_from_ffi(&sad_tab_row(&items, c"Reload")) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a sad tab");
        };
        assert!(sad.advice.is_empty());
    }

    #[test]
    fn a_malformed_sad_tab_row_is_dropped() {
        let message = || item(SURFACE_ITEM_SAD_TAB_MESSAGE, c"m");
        let advice = || item(SURFACE_ITEM_SAD_TAB_SUB_MESSAGE, c"a");
        let code = || item(SURFACE_ITEM_SAD_TAB_ERROR_CODE, c"c");
        let link = || item(SURFACE_ITEM_SAD_TAB_LINK, c"l");
        for items in [
            vec![],
            vec![message(), code()],
            vec![message(), link()],
            vec![code(), message(), link()],
            vec![message(), code(), advice(), link()],
            vec![message(), code(), link(), link()],
            vec![
                message(),
                code(),
                link(),
                item(SURFACE_ITEM_INFOBAR_LINK, c"x"),
            ],
        ] {
            assert!(unsafe { surface_from_ffi(&sad_tab_row(&items, c"Reload")) }.is_none());
        }
        // No button: nothing for the card to offer.
        let items = [message(), code(), link()];
        assert!(unsafe { surface_from_ffi(&sad_tab_row(&items, c"")) }.is_none());
    }

    fn chip_row(
        items: &[SurfaceItemInfo],
        title: &std::ffi::CStr,
        allow: &std::ffi::CStr,
        block: &std::ffi::CStr,
        flags: u32,
    ) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_CONTENT_CHIP;
        info.title = title.as_ptr();
        info.primary_label = allow.as_ptr();
        info.secondary_label = block.as_ptr();
        info
    }

    fn chip(info: &SurfaceInfo) -> Option<surfaces::ContentChip> {
        match unsafe { surface_from_ffi(info) }?.facts {
            SurfaceFacts::ContentChip(chip) => Some(chip),
            other => panic!("expected a content chip, got {other:?}"),
        }
    }

    #[test]
    fn a_closed_content_chip_row_is_its_words_alone() {
        let items = [item(
            SURFACE_ITEM_CHIP_TOOLTIP,
            c"Pop-ups blocked on this page",
        )];
        assert_eq!(
            chip(&chip_row(&items, c"", c"", c"", 0)),
            Some(surfaces::ContentChip {
                tooltip: "Pop-ups blocked on this page".into(),
                bubble: None,
            })
        );
        // A closed chip carries nothing of a bubble.
        let more = [
            item(SURFACE_ITEM_CHIP_TOOLTIP, c"t"),
            keyed(SURFACE_ITEM_CHIP_ENTRY, 1, c"e"),
        ];
        assert_eq!(chip(&chip_row(&more, c"", c"", c"", 0)), None);
        assert_eq!(
            chip(&chip_row(&items, c"Pop-ups blocked:", c"", c"", 0)),
            None
        );
        assert_eq!(chip(&chip_row(&items, c"", c"a", c"b", 0)), None);
        assert_eq!(
            chip(&chip_row(
                &items,
                c"",
                c"",
                c"",
                SURFACE_FLAG_CHIP_MODIFIABLE
            )),
            None
        );
    }

    #[test]
    fn an_open_content_chip_row_keeps_chromiums_words_entries_and_radio() {
        let items = [
            item(SURFACE_ITEM_CHIP_TOOLTIP, c"Pop-ups blocked on this page"),
            keyed(SURFACE_ITEM_CHIP_ENTRY, 1, c"popup.test/1"),
            keyed(SURFACE_ITEM_CHIP_ENTRY, 2, c"popup.test/2"),
            item(SURFACE_ITEM_CHIP_MANAGE, c"Manage"),
            item(SURFACE_ITEM_CHIP_DONE, c"Done"),
        ];
        let flags = SURFACE_FLAG_CHIP_OPEN
            | SURFACE_FLAG_CHIP_ALLOW_SELECTED
            | SURFACE_FLAG_CHIP_MODIFIABLE;
        assert_eq!(
            chip(&chip_row(
                &items,
                c"Pop-ups blocked:",
                c"Always allow",
                c"Continue blocking",
                flags
            )),
            Some(surfaces::ContentChip {
                tooltip: "Pop-ups blocked on this page".into(),
                bubble: Some(surfaces::ChipBubble {
                    title: "Pop-ups blocked:".into(),
                    message: None,
                    entries: vec![
                        surfaces::ChipEntry {
                            key: 1,
                            title: "popup.test/1".into()
                        },
                        surfaces::ChipEntry {
                            key: 2,
                            title: "popup.test/2".into()
                        },
                    ],
                    choice: Some(surfaces::ChipChoice {
                        allow_label: "Always allow".into(),
                        block_label: "Continue blocking".into(),
                        allow_selected: true,
                        modifiable: true,
                    }),
                    manage: Some("Manage".into()),
                    done: Some("Done".into()),
                }),
            })
        );

        // No radio, entries, manage or done: still an open chip.
        let items = [item(SURFACE_ITEM_CHIP_TOOLTIP, c"t")];
        let bubble = chip(&chip_row(&items, c"t", c"", c"", SURFACE_FLAG_CHIP_OPEN))
            .and_then(|chip| chip.bubble)
            .expect("an open chip");
        assert_eq!(bubble.choice, None);
        assert!(bubble.entries.is_empty());
        assert_eq!((bubble.manage, bubble.done), (None, None));
    }

    #[test]
    fn a_malformed_open_content_chip_row_is_dropped() {
        let tooltip = || item(SURFACE_ITEM_CHIP_TOOLTIP, c"t");
        let entry = |key| keyed(SURFACE_ITEM_CHIP_ENTRY, key, c"e");
        let manage = || item(SURFACE_ITEM_CHIP_MANAGE, c"m");
        let done = || item(SURFACE_ITEM_CHIP_DONE, c"d");
        for items in [
            vec![],
            vec![entry(1)],
            vec![tooltip(), tooltip()],
            vec![tooltip(), entry(0)],
            vec![tooltip(), manage(), entry(1)],
            vec![tooltip(), manage(), manage()],
            vec![tooltip(), done(), manage()],
            vec![tooltip(), done(), done()],
            vec![tooltip(), item(SURFACE_ITEM_INFOBAR_LINK, c"x")],
        ] {
            assert_eq!(
                chip(&chip_row(&items, c"t", c"a", c"b", SURFACE_FLAG_CHIP_OPEN)),
                None
            );
        }
        // Half a radio.
        let items = [tooltip()];
        assert_eq!(
            chip(&chip_row(&items, c"t", c"a", c"", SURFACE_FLAG_CHIP_OPEN)),
            None
        );
        assert_eq!(
            chip(&chip_row(&items, c"t", c"", c"b", SURFACE_FLAG_CHIP_OPEN)),
            None
        );
    }

    fn keyed(kind: u32, key: u64, text: &std::ffi::CStr) -> SurfaceItemInfo {
        SurfaceItemInfo {
            kind,
            flags: 0,
            key,
            text: text.as_ptr(),
            png: std::ptr::null(),
            png_len: 0,
        }
    }

    fn find_row(items: &[SurfaceItemInfo], flags: u32) -> SurfaceInfo {
        let mut info = row(items, items.len(), flags);
        info.kind = SURFACE_KIND_FIND;
        info
    }

    #[test]
    fn a_find_row_parses_with_and_without_a_result() {
        let items = [
            keyed(SURFACE_ITEM_FIND_TEXT, 4, c"apple"),
            keyed(SURFACE_ITEM_FIND_FOCUS, 2, c""),
            keyed(SURFACE_ITEM_FIND_MATCHES, 12, c""),
            keyed(SURFACE_ITEM_FIND_ACTIVE, 3, c""),
        ];
        let SurfaceFacts::Find(find) =
            unsafe { surface_from_ffi(&find_row(&items, SURFACE_FLAG_FIND_FINAL)) }
                .expect("valid row")
                .facts
        else {
            panic!("expected a find");
        };
        assert_eq!(find.text, "apple");
        assert_eq!(find.text_serial, 4);
        assert_eq!(find.focus_serial, 2);
        assert_eq!(
            find.result,
            Some(crate::surfaces::FindResult {
                matches: 12,
                active: 3
            })
        );
        assert!(find.final_update);

        let items = [
            keyed(SURFACE_ITEM_FIND_TEXT, 0, c""),
            keyed(SURFACE_ITEM_FIND_FOCUS, 0, c""),
        ];
        let SurfaceFacts::Find(find) = unsafe { surface_from_ffi(&find_row(&items, 0)) }
            .expect("valid row")
            .facts
        else {
            panic!("expected a find");
        };
        assert_eq!(find.result, None);
        assert!(!find.final_update);
    }

    #[test]
    fn a_malformed_find_row_is_dropped() {
        let text = || keyed(SURFACE_ITEM_FIND_TEXT, 1, c"a");
        let focus = || keyed(SURFACE_ITEM_FIND_FOCUS, 1, c"");
        let matches = || keyed(SURFACE_ITEM_FIND_MATCHES, 3, c"");
        let active = || keyed(SURFACE_ITEM_FIND_ACTIVE, 1, c"");
        for items in [
            vec![],
            vec![text()],
            vec![focus(), text()],
            vec![text(), focus(), matches()],
            vec![text(), focus(), active(), matches()],
            vec![text(), focus(), matches(), active(), active()],
            vec![text(), focus(), item(SURFACE_ITEM_INFOBAR_MESSAGE, c"x")],
        ] {
            assert!(unsafe { surface_from_ffi(&find_row(&items, 0)) }.is_none());
        }
    }

    #[test]
    fn an_extension_row_groups_details_under_their_message() {
        let items = [
            item(
                SURFACE_ITEM_EXTENSION_PERMISSION,
                c"Read and change your data on some sites",
            ),
            item(SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL, c"a.test"),
            item(SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL, c"b.test"),
            item(SURFACE_ITEM_EXTENSION_PERMISSION, c"Manage your downloads"),
        ];
        let mut info = row(&items, 4, 0);
        info.kind = SURFACE_KIND_EXTENSION_INSTALL;
        info.origin = c"uBlock".as_ptr();
        info.primary_label = c"Add extension".as_ptr();
        info.secondary_label = c"Cancel".as_ptr();
        let SurfaceFacts::ExtensionInstall(prompt) =
            unsafe { surface_from_ffi(&info) }.expect("valid row").facts
        else {
            panic!("expected an extension prompt");
        };
        assert_eq!(prompt.name, "uBlock");
        assert_eq!(prompt.permissions.len(), 2);
        assert_eq!(prompt.permissions[0].details, ["a.test", "b.test"]);
        assert!(prompt.permissions[1].details.is_empty());
        assert_eq!(prompt.accept_label.as_deref(), Some("Add extension"));
        assert_eq!(prompt.icon_png, None);
    }

    #[test]
    fn install_status_never_offers_permission_actions() {
        use crate::surfaces::SurfaceAction;
        let mut info = row(&[], 0, 0);
        info.kind = SURFACE_KIND_EXTENSION_INSTALL;
        info.primary_label = c"Manage shortcuts".as_ptr();
        for (flag, actions) in [
            (SURFACE_FLAG_EXTENSION_INSTALLING, vec![]),
            (SURFACE_FLAG_EXTENSION_FAILED, vec![]),
            (
                SURFACE_FLAG_EXTENSION_INSTALLED,
                vec![SurfaceAction::FollowLink],
            ),
        ] {
            info.flags = flag;
            let SurfaceFacts::ExtensionInstall(status) =
                unsafe { surface_from_ffi(&info) }.unwrap().facts
            else {
                panic!("expected an extension status");
            };
            assert_eq!(status.actions(), actions);
        }
    }

    #[test]
    fn an_orphan_extension_detail_is_malformed() {
        let items = [item(SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL, c"a.test")];
        let mut info = row(&items, 1, 0);
        info.kind = SURFACE_KIND_EXTENSION_INSTALL;
        assert!(unsafe { surface_from_ffi(&info) }.is_none());
    }

    #[test]
    fn the_quiet_flag_is_its_own_bit() {
        let info = row(&[], 0, SURFACE_FLAG_PERMISSION_QUIET);
        let SurfaceFacts::Permission(prompt) =
            unsafe { surface_from_ffi(&info) }.expect("valid row").facts
        else {
            panic!("expected a permission prompt");
        };
        assert!(prompt.quiet);
        assert!(!prompt.allow_once_available);
    }

    #[test]
    fn a_chooser_row_parses_options_with_keys_status_and_signal() {
        let signal_3_bars = (3 + 1) << SURFACE_ITEM_SIGNAL_SHIFT;
        let items = [
            option(
                u64::MAX,
                SURFACE_ITEM_FLAG_PAIRED | signal_3_bars,
                c"Keyboard",
            ),
            option(7, SURFACE_ITEM_FLAG_CONNECTED, c"Headphones"),
            item(
                SURFACE_ITEM_CHOOSER_EMPTY_TEXT,
                c"No compatible devices found",
            ),
        ];
        let chooser = parse_chooser(&chooser_row(
            &items,
            SURFACE_FLAG_CHOOSER_CHOOSABLE | SURFACE_FLAG_CHOOSER_RESCAN,
        ))
        .expect("valid row");
        assert_eq!(chooser.title, "example.com wants to connect");
        assert_eq!(chooser.options.len(), 2);
        assert_eq!(chooser.options[0].key, u64::MAX);
        assert!(chooser.options[0].paired && !chooser.options[0].connected);
        assert_eq!(chooser.options[0].signal, Some(3));
        assert_eq!(chooser.options[1].signal, None);
        assert!(chooser.options[1].connected);
        assert_eq!(chooser.empty_text, "No compatible devices found");
        assert!(chooser.can_choose() && chooser.can_rescan() && !chooser.multiple);
        assert_eq!(chooser.adapter, ChooserAdapter::Ready);
    }

    #[test]
    fn unchoosable_or_repeated_keys_and_impossible_states_are_malformed() {
        let flags = SURFACE_FLAG_CHOOSER_CHOOSABLE;
        assert!(parse_chooser(&chooser_row(&[option(0, 0, c"a")], flags)).is_none());
        assert!(
            parse_chooser(&chooser_row(
                &[option(5, 0, c"a"), option(5, 0, c"b")],
                flags
            ))
            .is_none()
        );
        let bad_signal = 6 << SURFACE_ITEM_SIGNAL_SHIFT;
        assert!(parse_chooser(&chooser_row(&[option(5, bad_signal, c"a")], flags)).is_none());
        let both = SURFACE_FLAG_CHOOSER_ADAPTER_OFF | SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED;
        assert!(parse_chooser(&chooser_row(&[], both)).is_none());
    }

    #[test]
    fn an_adapter_problem_carries_chromiums_note_and_blocks_choosing() {
        let items = [
            item(
                SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE,
                c"Bluetooth is off. Turn it on.",
            ),
            item(SURFACE_ITEM_CHOOSER_ADAPTER_LINK, c"Turn it on"),
        ];
        let chooser = parse_chooser(&chooser_row(
            &items,
            SURFACE_FLAG_CHOOSER_CHOOSABLE | SURFACE_FLAG_CHOOSER_ADAPTER_OFF,
        ))
        .expect("valid row");
        let ChooserAdapter::Off(note) = &chooser.adapter else {
            panic!("expected the adapter-off state");
        };
        assert_eq!(note.link, "Turn it on");
        assert!(!chooser.can_choose() && !chooser.can_rescan());
    }
}

#[cfg(test)]
mod scoped_identity_ingress_tests {
    use super::*;

    #[test]
    fn null_or_empty_profile_key_cannot_form_a_scoped_identity() {
        let null_value = unsafe { c_str_to_string(std::ptr::null()) };
        assert!(crate::state::ProfileKey::parse(null_value).is_none());
        let empty = std::ffi::CString::new("").unwrap();
        assert!(unsafe { parse_tab_key(empty.as_ptr(), uuid::Uuid::from_u128(1)) }.is_none());
        assert!(unsafe { parse_tab_key(std::ptr::null(), uuid::Uuid::from_u128(1)) }.is_none());
    }

    #[test]
    fn nil_uuid_cannot_form_a_live_or_saved_key() {
        let profile = std::ffi::CString::new("profile").unwrap();
        assert!(unsafe { parse_tab_key(profile.as_ptr(), uuid::Uuid::nil()) }.is_none());
        let some = uuid::Uuid::from_u128(1);
        assert!(unsafe { parse_saved_target(profile.as_ptr(), uuid::Uuid::nil(), some) }.is_none());
        assert!(unsafe { parse_saved_target(profile.as_ptr(), some, uuid::Uuid::nil()) }.is_none());
        assert!(unsafe { parse_saved_target(profile.as_ptr(), some, some) }.is_some());
    }

    fn tab_row(profile: &std::ffi::CStr, id: u128) -> TabInfo {
        TabInfo {
            id: *uuid::Uuid::from_u128(id).as_bytes(),
            title: std::ptr::null(),
            url: std::ptr::null(),
            favicon_png: std::ptr::null(),
            favicon_png_len: 0,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            space_id: *uuid::Uuid::from_u128(0x5).as_bytes(),
            profile_key: profile.as_ptr(),
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: 0,
            url_bar_color: 0,
            split_stacked: false,
            in_other_window: false,
        }
    }

    #[test]
    fn tab_row_carries_capture_flags() {
        let profile = c"Default";
        let row = TabInfo {
            capture_flags: 0b0101,
            ..tab_row(profile, 0x7)
        };
        let tab = unsafe { parse_tab_row(&row) }.expect("valid row");
        assert_eq!(tab.capture_flags, 0b0101);
    }

    /// A split pane's bar reads its own tab's history, security and colour.
    #[test]
    fn tab_row_carries_its_own_nav_security_and_colour() {
        let profile = c"Default";
        let row = TabInfo {
            can_go_back: true,
            can_go_forward: false,
            security_level: 3,
            url_bar_color: 0x1020_30FF,
            ..tab_row(profile, 0x8)
        };
        let tab = unsafe { parse_tab_row(&row) }.expect("valid row");
        assert!(tab.can_go_back && !tab.can_go_forward);
        assert_eq!(
            tab.security_level,
            crate::state::SecurityLevel::from_host(3)
        );
        assert_eq!(tab.url_bar_color, hsla_from_rgba_u32(0x1020_30FF));
        let unknown = unsafe { parse_tab_row(&tab_row(profile, 0x9)) }.expect("valid row");
        assert_eq!(unknown.url_bar_color, None);
    }

    /// One malformed row (empty profile key, nil UUID) is rejected on its own:
    /// it neither panics inside the push nor drops the other rows.
    #[test]
    fn a_malformed_tab_row_is_rejected_alone() {
        let good = std::ffi::CString::new("Default").unwrap();
        let empty = std::ffi::CString::new("").unwrap();
        let rows = [
            tab_row(&good, 1),
            tab_row(&empty, 2),
            tab_row(&good, 0),
            tab_row(&good, 3),
        ];
        let parsed: Vec<_> = rows
            .iter()
            .map(|row| {
                std::panic::catch_unwind(|| unsafe { parse_tab_row(row) })
                    .ok()
                    .flatten()
            })
            .collect();
        let kept: Vec<_> = parsed
            .iter()
            .flatten()
            .map(|tab| tab.key.uuid().as_u128())
            .collect();
        assert_eq!(kept, vec![1, 3]);
    }

    #[test]
    fn a_malformed_saved_row_is_rejected_alone_and_a_nil_tab_id_is_not_malformed() {
        let good = std::ffi::CString::new("Default").unwrap();
        let row = |id: u128, space: u128, tab: u128| SavedTabInfo {
            id: *uuid::Uuid::from_u128(id).as_bytes(),
            title: std::ptr::null(),
            url: std::ptr::null(),
            favicon_png: std::ptr::null(),
            favicon_png_len: 0,
            space_id: *uuid::Uuid::from_u128(space).as_bytes(),
            tab_id: *uuid::Uuid::from_u128(tab).as_bytes(),
            is_favorite: false,
            favorite_index: 0,
            icon: std::ptr::null(),
            is_folder: false,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: std::ptr::null(),
            peek_favicon_png_len: 0,
            split_layout: 0,
            folder_open: false,
            profile_key: good.as_ptr(),
        };
        let rows = [row(1, 5, 0), row(0, 5, 0), row(2, 0, 0), row(3, 5, 9)];
        let parsed: Vec<_> = rows
            .iter()
            .map(|row| {
                std::panic::catch_unwind(|| unsafe { parse_saved_row(row) })
                    .ok()
                    .flatten()
            })
            .collect();
        let kept: Vec<_> = parsed
            .iter()
            .flatten()
            .map(|saved| saved.key().uuid().as_u128())
            .collect();
        assert_eq!(kept, vec![1, 3]);
        let unloaded = parsed[0].as_ref().unwrap();
        assert!(unloaded.tab_key.is_none());
        assert_eq!(
            parsed[3]
                .as_ref()
                .unwrap()
                .tab_key
                .as_ref()
                .unwrap()
                .uuid()
                .as_u128(),
            9
        );
    }
}

#[cfg(test)]
mod active_space_ingress_tests {
    use super::*;

    #[test]
    fn absent_projection_clears_deleted_space_and_animation_mirrors() {
        let deleted = uuid::Uuid::from_u128(0xA);
        let pending = uuid::Uuid::from_u128(0xB);
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.active_space_id = Some(deleted);
        state.space_slide = Some(SpaceSlide::new(
            1.0,
            SpaceSlideSurface::Space,
            SpaceSlideSurface::Space,
        ));
        state.suppress_space_slide_for = Some(pending);

        assert_eq!(
            apply_active_space_projection(&mut state, None),
            Some(deleted)
        );
        assert_eq!(state.active_space_id, None);
        assert!(state.space_slide.is_none());
        assert_eq!(state.suppress_space_slide_for, None);
    }
}

trait AbiFingerprintType {
    const TAG: u64;
}

macro_rules! abi_type_tag {
    ($tag:expr_2021, $($ty:ty),+ $(,)?) => {
        $(impl AbiFingerprintType for $ty {
            const TAG: u64 = $tag;
        })+
    };
}

abi_type_tag!(1, [u8; 16]);
abi_type_tag!(2, *const c_char);
abi_type_tag!(3, *const u8);
abi_type_tag!(4, usize);
abi_type_tag!(5, bool);
abi_type_tag!(6, u32);
abi_type_tag!(7, f32);
abi_type_tag!(8, u8);
abi_type_tag!(9, i64);
abi_type_tag!(10, [u32; 3]);
abi_type_tag!(11, u64);
abi_type_tag!(12, i32);
abi_type_tag!(13, *const SurfaceItemInfo);
abi_type_tag!(14, u16);

fn abi_field_type_tag<Struct, Field: AbiFingerprintType>(_field: fn(&Struct) -> &Field) -> u64 {
    Field::TAG
}

/// ABI fingerprint: FNV-1a over an explicit schema revision, the reviewed
/// source-schema hashes, and every FFI row's size/alignment plus each NAMED
/// field's actual offset and automatically derived type tag. A same-size field
/// swap or pointer-type drift therefore changes the fingerprint even when
/// total layout does not. Append new structs/fields at the END; never reorder.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_abi_fingerprint() -> u64 {
    ffi_guard(
        "tangent_gpui_abi_fingerprint",
        || 0,
        || {
            use std::mem::{align_of, offset_of, size_of};
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            let mut fold = |value: u64| {
                hash ^= value;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            };
            fold(4);
            for schema_hash in ABI_SOURCE_SCHEMA_HASHES {
                fold(schema_hash);
            }
            macro_rules! abi_struct {
                ($ty:ty { $($field:ident),+ $(,)? }) => {{
                    fold(size_of::<$ty>() as u64);
                    fold(align_of::<$ty>() as u64);
                    $(
                        fold(offset_of!($ty, $field) as u64);
                        fold(abi_field_type_tag::<$ty, _>(|value| &value.$field));
                    )+
                }};
            }
            abi_struct!(TabInfo {
                id,
                title,
                url,
                favicon_png,
                favicon_png_len,
                is_loading,
                is_audible,
                is_muted,
                split_group,
                space_id,
                profile_key,
                capture_flags,
                can_go_back,
                can_go_forward,
                security_level,
                url_bar_color,
                split_stacked,
                in_other_window,
            });
            abi_struct!(SpaceInfo {
                id,
                name,
                icon,
                profile_id,
                seed_colors,
                grain,
                appearance,
                translucency,
                host_bound,
            });
            abi_struct!(SavedTabInfo {
                id,
                title,
                url,
                favicon_png,
                favicon_png_len,
                space_id,
                tab_id,
                is_favorite,
                favorite_index,
                is_folder,
                depth,
                icon,
                profile_key,
                has_peek,
                peek_is_loading,
                peek_favicon_png,
                peek_favicon_png_len,
                split_layout,
                folder_open,
            });
            abi_struct!(PeekInfo {
                generation,
                anchor_tab_id,
                peek_tab_id,
                profile_key,
                title,
                url,
                favicon_png,
                favicon_png_len,
                is_loading,
                is_audible,
                is_muted,
                can_go_back,
                can_go_forward,
                has_origin,
                origin_x,
                origin_y,
                origin_width,
                origin_height,
                is_opening,
                strip_color_rgba,
                origin_snapshot_png,
                origin_snapshot_png_len,
                security_level,
            });
            abi_struct!(ReadingListEntryInfo {
                url,
                title,
                is_read,
            });
            abi_struct!(PaletteSuggestionInfo { title, url, kind });
            abi_struct!(ExtensionActionInfo {
                id,
                title,
                icon_png,
                icon_png_len,
                badge,
                pinned,
            });
            abi_struct!(InstalledExtensionInfo {
                id,
                name,
                version,
                description,
                icon_png,
                icon_png_len,
                flags,
            });
            abi_struct!(HistoryEntryInfo {
                url,
                title,
                host,
                visit_time_unix_sec,
                archived_id,
                archived_unix_sec,
            });
            abi_struct!(DownloadRowInfo {
                filename,
                kind,
                host,
                time_unix_sec,
                id,
                icon_png,
                icon_png_len,
                received_bytes,
                total_bytes,
                state,
                actions,
                reason,
            });
            abi_struct!(MediaPictureInfo { id, png, png_len });
            abi_struct!(ProfileInfo { key, name });
            abi_struct!(SurfaceItemInfo {
                kind,
                flags,
                key,
                text,
                png,
                png_len
            });
            abi_struct!(SurfaceInfo {
                id,
                pane,
                kind,
                flags,
                origin,
                secondary_origin,
                title,
                primary_label,
                secondary_label,
                items,
                item_count,
                icon_png,
                icon_png_len,
            });
            abi_struct!(CommandBindingInfo {
                command,
                key_code,
                modifiers,
                menu,
                title,
            });
            abi_struct!(FrameTickResult {
                alive,
                mutated_ca,
                wants_next_vsync,
                wake_in_ms,
            });
            hash
        },
    )
}

// =============================================================================
// Agent endpoint. One process-global block, appended last. The endpoint runs on
// its own threads behind its own unwind boundary; these entry points hand it
// facts and receipts and never block, and none of them touches chrome state.
// =============================================================================

/// Borrow `len` host-owned bytes for the call. Null with a length is refused.
///
/// # Safety
/// `ptr` must point to `len` readable bytes when non-null.
unsafe fn borrowed_bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    match (ptr.is_null(), len) {
        (_, 0) => Some(&[]),
        (true, _) => None,
        // SAFETY: the caller guarantees `len` readable bytes.
        (false, len) => Some(unsafe { std::slice::from_raw_parts(ptr, len) }),
    }
}

/// Non-empty UTF-8, or `None`.
///
/// # Safety
/// `ptr` is null or a NUL-terminated string.
unsafe fn non_empty(ptr: *const c_char) -> Option<String> {
    Some(unsafe { c_str_to_string(ptr) }).filter(|s| !s.is_empty())
}

/// Bind `<user_data_dir>/Tangent/agent/endpoint.sock` and start the endpoint.
/// The `tangent` shim beside this dylib is recognized as Tangent's own, so
/// the user pairs the app that started it. Returns 0 when started, 1 when
/// already running, 2 for a null argument, 3 when the socket or the pairing
/// store could not be opened (logged).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn tangent_gpui_agent_start(
    user_data_dir: *const c_char,
    product: *const c_char,
    revision: *const c_char,
    user_agent: *const c_char,
    js_version: *const c_char,
    attach: Option<agent::bridge::AttachFn>,
    dispatch: Option<agent::bridge::DispatchFn>,
    detach: Option<agent::bridge::DetachFn>,
    open_tab: Option<agent::bridge::OpenTabFn>,
    close_tab: Option<agent::bridge::CloseTabFn>,
) -> i32 {
    ffi_guard(
        "tangent_gpui_agent_start",
        || 3,
        || {
            let (Some(attach), Some(dispatch), Some(detach), Some(open_tab), Some(close_tab)) =
                (attach, dispatch, detach, open_tab, close_tab)
            else {
                return 2;
            };
            let Some(user_data_dir) = (unsafe { non_empty(user_data_dir) }) else {
                return 2;
            };
            let request = agent::bridge::StartRequest {
                user_data_dir: user_data_dir.into(),
                config_without_uploads: agent::endpoint::Config {
                    product: unsafe { c_str_to_string(product) },
                    revision: unsafe { c_str_to_string(revision) },
                    user_agent: unsafe { c_str_to_string(user_agent) },
                    js_version: unsafe { c_str_to_string(js_version) },
                    uploads_root: Default::default(),
                },
                shim: agent::bridge::own_image_dir().map(|dir| dir.join("tangent")),
                callbacks: agent::bridge::Callbacks {
                    attach,
                    dispatch,
                    detach,
                    open_tab,
                    close_tab,
                },
            };
            match agent::bridge::start(request) {
                agent::bridge::StartOutcome::Started => 0,
                agent::bridge::StartOutcome::AlreadyStarted => 1,
                agent::bridge::StartOutcome::Failed(e) => {
                    log::error!("agent endpoint did not start: {e}");
                    3
                }
            }
        },
    )
}

/// The ordinary tabs of every space, as a JSON array of
/// `{tab_id, space_id, profile, target_id, url, title, kind, displayed_size}`.
/// Each push replaces the last.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_set_tabs(json: *const u8, len: usize) {
    ffi_guard(
        "tangent_gpui_agent_set_tabs",
        || (),
        || {
            if let Some(json) = unsafe { borrowed_bytes(json, len) } {
                agent::bridge::set_tabs(json);
            }
        },
    )
}

/// Receipt for an attach callback: whether a client was attached.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_agent_attached(attach: u64, ok: bool) {
    ffi_guard(
        "tangent_gpui_agent_attached",
        || (),
        || agent::bridge::attached(attach, ok),
    )
}

/// A protocol message Chromium sent to the attached client (UTF-8 JSON).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_message(attach: u64, json: *const u8, len: usize) {
    ffi_guard(
        "tangent_gpui_agent_message",
        || (),
        || {
            if let Some(json) = unsafe { borrowed_bytes(json, len) } {
                agent::bridge::message(attach, json);
            }
        },
    )
}

/// Chromium closed an attached client (`AgentHostClosed`).
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_agent_detached(attach: u64) {
    ffi_guard(
        "tangent_gpui_agent_detached",
        || (),
        || agent::bridge::detached(attach),
    )
}

/// Receipt for an open_tab callback. A non-null `error` reports failure;
/// otherwise the three ids name the tab the workspace authority created.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_opened(
    request: u64,
    tab_id: *const c_char,
    target_id: *const c_char,
    space_id: *const c_char,
    error: *const c_char,
) {
    ffi_guard(
        "tangent_gpui_agent_opened",
        || (),
        || {
            let result = match unsafe { non_empty(error) } {
                Some(error) => Err(error),
                None => {
                    match unsafe { (non_empty(tab_id), non_empty(target_id), non_empty(space_id)) }
                    {
                        (Some(tab_id), Some(target_id), Some(space_id)) => {
                            Ok(agent::endpoint::OpenedTab {
                                tab_id,
                                target_id,
                                space_id,
                            })
                        }
                        _ => Err("the new tab has no identity".to_string()),
                    }
                }
            };
            agent::bridge::opened(request, result);
        },
    )
}

/// Receipt for a close_tab callback.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_agent_closed(request: u64, ok: bool) {
    ffi_guard(
        "tangent_gpui_agent_closed",
        || (),
        || agent::bridge::closed(request, ok),
    )
}

/// Answer a pairing prompt: grant `profile_key`, or decline with null.
/// `sealed` is true for a profile no client may be granted (incognito).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_answer_pairing(
    prompt: u64,
    profile_key: *const c_char,
    sealed: bool,
) {
    ffi_guard(
        "tangent_gpui_agent_answer_pairing",
        || (),
        || agent::bridge::answer_pairing(prompt, unsafe { non_empty(profile_key) }, sealed),
    )
}

/// The oldest pairing prompt waiting for an answer, or 0.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_agent_pending_prompt() -> u64 {
    ffi_guard(
        "tangent_gpui_agent_pending_prompt",
        || 0,
        agent::bridge::pending_prompt,
    )
}

/// The selection bounds of the widget of `target_id`'s contents, in view
/// DIPs, or none (`has_bounds` false). A fact C++ reads from Chromium.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_selection(
    target_id: *const c_char,
    has_bounds: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) {
    ffi_guard(
        "tangent_gpui_agent_selection",
        || (),
        || {
            let Some(target_id) = (unsafe { non_empty(target_id) }) else {
                return;
            };
            let finite = [x, y, width, height].iter().all(|v| v.is_finite());
            let rect = (has_bounds && finite).then_some(agent::indicators::Rect {
                x,
                y,
                width,
                height,
            });
            agent::bridge::selection(target_id, rect);
        },
    )
}

/// What the agent overlay draws for the tab whose contents is `target_id`:
/// JSON `{tab_id, target_id, cursor, element, selection}`, written to `out`
/// NUL-terminated when it fits in `capacity`. Returns the JSON's length, or
/// 0 while no agent drives that tab.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_agent_indicators(
    target_id: *const c_char,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    ffi_guard(
        "tangent_gpui_agent_indicators",
        || 0,
        || {
            let Some(target_id) = (unsafe { non_empty(target_id) }) else {
                return 0;
            };
            let Some(json) = agent::bridge::indicators_json(&target_id) else {
                return 0;
            };
            if !out.is_null() && json.len() < capacity {
                // SAFETY: the caller owns `capacity` writable bytes at `out`, and
                // the JSON plus its NUL fits in them.
                unsafe {
                    std::ptr::copy_nonoverlapping(json.as_ptr(), out.cast::<u8>(), json.len());
                    *out.add(json.len()) = 0;
                }
            }
            json.len()
        },
    )
}

/// The host's keyboard focus moved onto (`held`) or off the window's chrome:
/// its pane cycling reached the chrome, or the page or another pane took the
/// keyboard. Entering resumes on the control that had focus, else the first.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_chrome_keyboard(handle: *mut c_void, held: bool) {
    ffi_guard(
        "tangent_gpui_window_set_chrome_keyboard",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            frame::set_chrome_keyboard(&handle, held);
        },
    )
}

/// The host's keyboard focus moved onto (`held`) or off the page the chrome
/// draws in the active tab (Settings and the like).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tangent_gpui_window_set_page_keyboard(handle: *mut c_void, held: bool) {
    ffi_guard(
        "tangent_gpui_window_set_page_keyboard",
        || (),
        || {
            let Some(handle) = window_from(handle) else {
                return;
            };
            frame::set_page_keyboard(&handle, held);
        },
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_observed_api() -> *const c_void {
    std::ptr::from_ref(&tangent_sync_browser::OBSERVED_API).cast()
}

/// Views can query the cursor before dispatching a move, and again after
/// Secant has rebuilt. Never synthesize a move or reuse another window's hit.
#[unsafe(no_mangle)]
pub extern "C" fn tangent_gpui_window_points_at_control(
    window: *mut c_void,
    x: f64,
    y: f64,
) -> bool {
    ffi_guard(
        "tangent_gpui_window_points_at_control",
        || false,
        || {
            window_from(window)
                .and_then(|handle| handle.secant_overlay())
                .is_some_and(|overlay| {
                    overlay.try_borrow().is_ok_and(|surface| {
                        // Only text links opt into a native hand. Using cursor_at here
                        // would also apply every ordinary button's Secant cursor.
                        surface.read_ui().native_cursor_at(x as f32, y as f32)
                            == secant::Cursor::Pointer
                    })
                })
        },
    )
}
