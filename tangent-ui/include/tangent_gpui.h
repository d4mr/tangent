/*
 * Tangent's browser chrome - C FFI
 *
 * Spaces are PROCESS-GLOBAL; each host window is a viewport with its own
 * tab set, active tab, URL bar, and palette. (Tabs, saved tabs, and the
 * active space are PER-WINDOW because windows can host different Chrome
 * profiles.) All functions must be called on the
 * host's main (UI) thread.
 *
 * Lifecycle:
 * 1. tangent_gpui_init() once at startup
 * 2. tangent_gpui_create_window() per browser window (user_data routes
 *    callbacks back to the host's window object)
 * 3. Push global state with tangent_gpui_set_spaces(); per-window state
 *    with tangent_gpui_window_set_tabs()/window_set_active_tab()/
 *    window_set_page()/...
 * 4. Drive with window_on_frame() at display cadence; forward input with
 *    window_handle_mouse()/window_handle_key()
 * 5. tangent_gpui_destroy_window() when the host window closes
 *
 * Event contract (TangentEventCallback):
 *   Every chrome->host event is a serde-serialized `HostEvent` variant
 *   (see src/host_event.rs), one JSON object per callback, shaped as
 *   `{"type":"snake_case_variant", ...fields}`. The C++ side dispatches
 *   on the `type` string. Examples:
 *     {"type":"tab_selected","tab_id":"<uuid>"}      user clicked a tab
 *     {"type":"space_selected","space_id":"<uuid>"}  user clicked a space
 *     {"type":"navigate","target":"active"|"new_tab","input":"<text>"}
 *     {"type":"keyboard_claim_changed","claimed":true|false}
 *       Start/stop forwarding key events. Optional "keyboard_only":true
 *       leaves page pointer events with Chromium during docked search.
 *   Field names are part of the contract; adding a message means adding a
 *   HostEvent variant in Rust and a handler in the C++ dispatch table.
 *
 * ABI rules:
 *   All structs use natural (default) alignment — NEVER pack(1); Rust's
 *   #[repr(C)] mirrors are not packed. Struct evolution is APPEND-ONLY:
 *   new fields go last so the leading layout never moves. Field order
 *   below matches the Rust declaration order exactly; the layout is
 *   frozen by tests/abi_drift.rs.
 */

#ifndef TANGENT_GPUI_H
#define TANGENT_GPUI_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ===== Structs (mirror src/lib.rs #[repr(C)] types by layout) ===== */

/* One tab row (Rust: TabInfo). Whether a tab is active is per-window
 * (tangent_gpui_window_set_active_tab), not part of the tab.
 * Layout (64-bit): size 96, align 8. */
typedef struct {
    uint8_t id[16];             /* tab UUID bytes */
    const char* title;          /* null-terminated UTF-8 */
    const char* url;            /* null-terminated UTF-8 */
    const uint8_t* favicon_png; /* favicon PNG bytes, may be NULL; owned by
                                 * the host only for the duration of the
                                 * call — Rust copies before returning */
    size_t favicon_png_len;     /* 0 when favicon_png is NULL */
    bool is_loading;            /* WebContents is currently loading */
    bool is_audible;            /* tab is producing audible sound */
    bool is_muted;              /* tab audio is muted */
    uint32_t split_group;       /* non-zero split group id: two tabs in the
                                 * same side-by-side split carry the same
                                 * value so the sidebar renders them as a
                                 * grouped pair; 0 = not in any split */
    uint8_t space_id[16];       /* owning space UUID bytes. The host pushes
                                 * the union of the displayed profile's
                                 * spaces' tabs (space swipe renders neighbor
                                 * columns); the chrome filters renders to
                                 * the active space. Appended LAST (append-only
                                 * ABI). */
    const char* profile_key;    /* runtime identity of the tab's owning
                                 * Chromium Profile. Together with id this is
                                 * the only live-tab key. Appended LAST
                                 * (append-only ABI); copied during the call. */
    uint8_t capture_flags;      /* TANGENT_TAB_CAPTURE_* bits: what the tab is
                                 * capturing now, read from Chromium's
                                 * MediaStreamCaptureIndicator. Appended LAST
                                 * (append-only ABI). */
    bool can_go_back;           /* the tab's own NavigationController (a */
    bool can_go_forward;        /* split pane's bar is its own tab's).
                                 * Appended LAST, inside the padding. */
    uint8_t security_level;     /* the tab's own security_state::SecurityLevel */
    uint32_t url_bar_color;     /* the tab's own page colour, 0xRRGGBBAA as
                                 * tangent_gpui_window_set_url_bar_color takes
                                 * it; 0 = unknown */
    bool split_stacked;         /* the host split this tab is in lays out one
                                 * pane above the other (SplitTabLayout::
                                 * kStacked); false outside a split. Appended
                                 * LAST (append-only ABI). */
    bool in_other_window;       /* true when another Tangent window currently
                                 * displays this live tab. Appended LAST
                                 * (append-only ABI). */
} TangentTabInfo;

#define TANGENT_TAB_CAPTURE_CAMERA 1
#define TANGENT_TAB_CAPTURE_MICROPHONE 2
#define TANGENT_TAB_CAPTURE_SCREEN 4   /* a tab, window or display */
#define TANGENT_TAB_CAPTURE_MIRRORED 8 /* this tab is the captured source */

/* The Glass strength a fresh profile's first space starts at. The dark frame
 * cover is 1 - 0.82 * translucency (theme.rs), so 0.46 is Secant's 62% cover.
 * Only a newly seeded catalog uses it: a saved 0.0 is an intentional opaque
 * choice and is never rewritten. */
#define TANGENT_DEFAULT_TRANSLUCENCY 0.46f

/* Global space (workspace) info (Rust: SpaceInfo). Every space is pinned to
 * one Chrome profile; profiles give full isolation and independent
 * per-profile sync. Switching a space's profile is a host-side operation
 * that re-pushes the space list.
 * Layout (64-bit): size 72, align 8. */
typedef struct {
    uint8_t id[16];            /* space UUID bytes */
    const char* name;          /* null-terminated UTF-8 */
    const char* icon;          /* null-terminated UTF-8: emoji or namespaced
                                * vector id, e.g. "phosphor:house" */
    const char* profile_id;    /* permanent profile UUID (directory name) */
    uint32_t seed_colors[3];   /* per-space theme: up to 3 seed colors packed
                                * 0xRRGGBBAA; 0 = unset (all-unset falls back
                                * to the default dark theme) */
    float grain;               /* film-noise amount, 0..1 */
    uint8_t appearance;        /* 0 = dark, 1 = light */
    float translucency;        /* the one Glass strength, 0..1 */
    uint8_t host_bound;        /* workspace has bound this space's tab host */
} TangentSpaceInfo;

/* One pane's placement in window space, logical px (Rust: PaneLayoutInfo,
 * crate::devtools_dock): the page and its docked DevTools. Rust computes it;
 * the host places the views where told. The chrome draws the divider in the gap.
 * An absent pane or panel is all zero. Layout: size 40, align 4. */
typedef struct {
    int32_t page_x, page_y, page_w, page_h;
    int32_t devtools_x, devtools_y, devtools_w, devtools_h;
    uint32_t page_corners;      /* 1 = bottom-left, 2 = bottom-right: the
                                 * island's outer corners this card owns */
    uint32_t devtools_corners;  /* the same, for the DevTools card */
} TangentPaneLayout;

/* The whole page placement of one viewport geometry (Rust: PageLayoutInfo):
 * the island and each pane in it, window space, logical px.
 * Layout: size 180, align 4. */
typedef struct {
    int32_t island_x, island_y, island_w, island_h;
    int32_t corner_radius;
    TangentPaneLayout panes[4];
} TangentPageLayout;

/* One user-visible regular Chromium profile. Sorted for display by the host;
 * omitted and sign-in-required profiles are excluded. Layout: size 16,
 * align 8. */
typedef struct {
    const char* key;   /* permanent profile UUID (directory name) */
    const char* name;  /* human-readable local profile name */
} TangentProfileInfo;

/* A saved tab belonging to a space's SavedTabGroup
 * (Rust: SavedTabInfo). Layout (64-bit): size 144, align 8. */
typedef struct {
    uint8_t id[16];             /* SavedTabGroupTab saved_tab_guid bytes */
    const char* title;          /* null-terminated UTF-8 */
    const char* url;            /* null-terminated UTF-8 */
    const uint8_t* favicon_png; /* PNG bytes, may be NULL; copied during call */
    size_t favicon_png_len;     /* 0 when NULL */
    uint8_t space_id[16];       /* owning space UUID bytes; the sidebar shows
                                 * the active space's saved tabs */
    uint8_t tab_id[16];         /* durable tab identity this row binds, or all
                                 * zero. A FACT: whether that tab is live, and
                                 * whether it is the one this window displays,
                                 * are DERIVED in Rust from the pushed tab list
                                 * and the pushed active id, never pushed. */
    bool is_favorite;           /* persistent Favorite stratum; remains true
                                 * while the WebContents is unloaded */
    uint32_t favorite_index;    /* position in the registry's pinned prefix */
    bool is_folder;             /* row is a FOLDER in the space folder (id =
                                 * folder node uuid, url empty). Appended LAST
                                 * (append-only ABI, natural alignment). */
    uint8_t depth;              /* nesting depth in the space folder (0 =
                                 * direct child); with the flat depth-first
                                 * push order this encodes the tree. Appended
                                 * after is_folder. */
    const char* icon;           /* folder tangent.icon value (emoji or
                                 * phosphor:*); appended LAST and copied */
    const char* profile_key;    /* runtime identity of the owning BookmarkModel
                                 * profile; appended LAST and copied. It is a
                                 * primitive row-domain fact: saved rows and
                                 * spaces cross separate push boundaries, so a
                                 * rebind cannot safely join their revisions. */
    bool has_peek;              /* exact anchor-keyed Peek exists */
    bool peek_is_loading;       /* exact Peek WebContents loading fact */
    const uint8_t* peek_favicon_png; /* badge PNG; never a palette input */
    size_t peek_favicon_png_len;     /* 0 may coexist with has_peek=true */
    uint8_t split_layout;       /* folder rows only: 0 = an ordinary folder,
                                 * 1 = a saved split laid side by side,
                                 * 2 = a saved split stacked. A folder is a
                                 * saved split only when it carries the split
                                 * meta-info AND exactly two URL rows; a
                                 * malformed one projects 0, untouched.
                                 * Appended LAST (append-only ABI). */
    bool folder_open;          /* local profile disclosure, false if unknown */
} TangentSavedTabInfo;

/* Projected Peek overlay detail for one viewport. Layout (64-bit): size 136,
 * align 8. Strings and PNG bytes are copied during the setter call. */
typedef struct {
    uint64_t generation;
    uint8_t anchor_tab_id[16];
    uint8_t peek_tab_id[16];
    const char* profile_key;
    const char* title;
    const char* url;
    const uint8_t* favicon_png;
    size_t favicon_png_len;
    bool is_loading;
    bool is_audible;
    bool is_muted;
    /* Navigation facts for the Peek's OWN history, for its bar. */
    bool can_go_back;
    bool can_go_forward;
    /* Where the Peek grows from: the click that opened it, in window-logical
     * px. `has_origin` is false when the host had no click to report, in
     * which case the Peek grows from its own settled rect. A dedicated flag
     * rather than a zero-area sentinel: (0,0,0,0) is a legal rect. Width
     * and height are the clicked LINK element's size when the renderer
     * reported it and 0 when the host knows only the point. Rust owns the
     * animation. */
    bool has_origin;
    int32_t origin_x;
    int32_t origin_y;
    int32_t origin_width;
    int32_t origin_height;
    /* The Peek is still OPENING: its contents are not
     * attached to this viewport yet, so the card's page area has NO native
     * view behind its hole and the chrome must paint an opaque placeholder there.
     * Appended after the origin (append-only ABI). */
    bool is_opening;
    /* The Peek PAGE's strip colour, 0xRRGGBBAA (alpha forced 0xFF), derived
     * by the same rule as tangent_gpui_window_set_url_bar_color's: the
     * renderer's opaque document background, else <meta theme-color>, else
     * the last confident colour for this Peek tab; 0 = unknown (the
     * chrome paints the neutral viewport-top tone). The Peek bar is the page
     * card's cap exactly like the window bar. */
    uint32_t strip_color_rgba;
    /* PNG of the clicked LINK element's pixels at mouse-down, in device px,
     * the card's first frame (the Peek opens from within the link). The
     * chrome paints it only while is_opening (no native Peek page exists
     * yet); from the attach on, the host's Peek page LAYER carries its own
     * copy at the alpha the chrome reports.
     * NULL/0 when the host has none (no link rect under the click, or the
     * capture had not landed yet; a later projection may carry it). When
     * present, origin_* is that element's rect. Copied during the setter
     * call. Appended LAST. */
    const uint8_t* origin_snapshot_png;
    size_t origin_snapshot_png_len;
    /* security_state::SecurityLevel of the Peek's visible entry, encoded as
     * for tangent_gpui_window_set_page and describing `url` above. Appended
     * LAST (append-only ABI). */
    uint8_t security_level;
} TangentPeekInfo;

/* A Reading List entry (Rust: ReadingListEntryInfo). Strings are only valid
 * for the duration of the call. Layout (64-bit): size 24, align 8. */
typedef struct {
    const char* url;            /* null-terminated UTF-8 */
    const char* title;          /* null-terminated UTF-8 */
    bool is_read;               /* entry has been marked read */
} TangentReadingListEntryInfo;

/* A History entry (Rust: HistoryEntryInfo). Layout: size 48, align 8. */
typedef struct {
    const char* url;            /* null-terminated UTF-8 */
    const char* title;          /* null-terminated UTF-8 */
    const char* host;           /* null-terminated UTF-8 (display host) */
    int64_t visit_time_unix_sec;/* visit time (unix seconds); when only
                                 * archived tabs are listed, archived_unix_sec */
    const char* archived_id;    /* the archive record's uuid when the visit's
                                 * tab was archived; NULL otherwise */
    int64_t archived_unix_sec;  /* when that was (unix seconds) */
} TangentHistoryEntryInfo;

/* One download row (Rust: DownloadRowInfo), used by both download pushes:
 * the Library list (tangent_gpui_window_set_downloads) and the in-flight set
 * (tangent_gpui_window_set_active_downloads). Strings and icon bytes are only
 * valid during the call — Rust copies.
 * Layout (64-bit): size 80, align 8. */
typedef struct {
    const char* filename;       /* null-terminated UTF-8 */
    const char* kind;           /* file-kind label, null-terminated UTF-8 */
    const char* host;           /* originating host, null-terminated UTF-8 */
    int64_t time_unix_sec;      /* download time (unix seconds) */
    uint32_t id;                /* host-side download id */
    const uint8_t* icon_png;    /* 80px PNG: an image's middle or the file's
                                 * icon (NULL until the host has it). Appended
                                 * LAST (append-only ABI). */
    size_t icon_png_len;        /* 0 when NULL */
    int64_t received_bytes;     /* bytes written so far */
    int64_t total_bytes;        /* expected size; <= 0 when unknown */
    uint8_t state;              /* TANGENT_DOWNLOAD_STATE_* */
    uint8_t actions;            /* TANGENT_DOWNLOAD_ACTION_* bits: the commands
                                 * the host accepts for this row right now */
} TangentDownloadRowInfo;

/* An image file's picture for its tile in Library > Media (Rust:
 * MediaPictureInfo), in the picture's own shape. `id` is the download's. The
 * bytes are only valid during the call. Layout (64-bit): size 24, align 8. */
typedef struct {
    uint32_t id;
    const uint8_t* png;
    size_t png_len;
} TangentMediaPictureInfo;

/* TangentDownloadRowInfo::state. The host's DownloadItem state, with a paused
 * in-progress download as its own value. Append-only. */
#define TANGENT_DOWNLOAD_STATE_IN_PROGRESS 0u
#define TANGENT_DOWNLOAD_STATE_PAUSED 1u
#define TANGENT_DOWNLOAD_STATE_COMPLETE 2u
#define TANGENT_DOWNLOAD_STATE_CANCELLED 3u
#define TANGENT_DOWNLOAD_STATE_INTERRUPTED 4u
#define TANGENT_DOWNLOAD_STATE_HELD 5u /* Awaiting a safety decision. */

/* TangentDownloadRowInfo::actions. Each bit is one downloads_command the
 * host will execute for the row; it refuses a command whose bit is clear. */
#define TANGENT_DOWNLOAD_ACTION_PAUSE (1u << 0)
#define TANGENT_DOWNLOAD_ACTION_RESUME (1u << 1)
#define TANGENT_DOWNLOAD_ACTION_CANCEL (1u << 2)
#define TANGENT_DOWNLOAD_ACTION_RETRY (1u << 3)

/* An extension toolbar action (Rust: ExtensionActionInfo). Layout (64-bit):
 * size 48, align 8. Fields are append-only. */
typedef struct {
    const char* id;             /* extension id, null-terminated UTF-8 */
    const char* title;          /* action title, null-terminated UTF-8 */
    const uint8_t* icon_png;    /* action icon PNG bytes, may be NULL;
                                 * copied during the call */
    size_t icon_png_len;        /* 0 when NULL */
    const char* badge;          /* badge text, null-terminated UTF-8 */
    bool pinned;                /* pinned in Chromium ToolbarActionsModel */
} TangentExtensionActionInfo;

/* An installed extension shown on Tangent's native `tangent://extensions`
 * page (Rust: InstalledExtensionInfo). Layout (64-bit): size 56, align 8.
 * Fields are append-only. */
#define TANGENT_EXTENSION_FLAG_ENABLED       (1u << 0)
#define TANGENT_EXTENSION_FLAG_PINNED        (1u << 1)
#define TANGENT_EXTENSION_FLAG_CAN_PIN       (1u << 2)
#define TANGENT_EXTENSION_FLAG_IS_UNPACKED   (1u << 3)
#define TANGENT_EXTENSION_FLAG_CAN_DISABLE   (1u << 4)
#define TANGENT_EXTENSION_FLAG_CAN_UNINSTALL (1u << 5)
typedef struct {
    const char* id;             /* extension id, null-terminated UTF-8 */
    const char* name;           /* extension name, null-terminated UTF-8 */
    const char* version;        /* version string, null-terminated UTF-8 */
    const char* description;    /* description, null-terminated UTF-8 */
    const uint8_t* icon_png;    /* rasterized icon PNG bytes, may be NULL;
                                 * copied during the call */
    size_t icon_png_len;        /* 0 when NULL */
    uint32_t flags;             /* TANGENT_EXTENSION_FLAG_* */
} TangentInstalledExtensionInfo;

/* One permission row of the site menu (Rust: SitePermissionInfo): Chromium's
 * PageInfo row, its strings verbatim. Layout (64-bit): size 24, align 8.
 * Fields are append-only. */
#define TANGENT_SITE_PERMISSION_ON       (1u << 0) /* PageInfoUI::IsToggleOn */
#define TANGENT_SITE_PERMISSION_SETTABLE (1u << 1) /* the row has a toggle */
#define TANGENT_SITE_PERMISSION_IN_USE   (1u << 2) /* the page uses it now */
typedef struct {
    uint32_t kind;              /* TangentPermissionKind wire value (glyph) */
    uint32_t flags;             /* TANGENT_SITE_PERMISSION_* */
    const char* title;          /* PermissionTypeToUIString */
    const char* state;          /* PermissionStateToUIString or the reason
                                 * Chromium blocks it automatically */
} TangentSitePermissionInfo;

/* The site menu's per-page facts (Rust: SiteControlsInfo), from one Chromium
 * PageInfo session for the page the menu opened on. Layout (64-bit): size
 * 48, align 8. Fields are append-only. */
typedef struct {
    uint64_t generation;        /* the opening's (site_controls_opened) */
    const char* site;           /* PageInfo::GetSubjectNameForDisplay */
    const TangentSitePermissionInfo* permissions;
    size_t permission_count;
    int32_t cookie_sites_allowed; /* -1 until Chromium has counted */
    uint8_t security_level;     /* security_state::SecurityLevel */
    uint8_t cookies;            /* 0 hidden, 1 third-party blocked, 2 allowed */
    bool cookies_enforced;      /* policy/extension/setting owns the toggle */
    bool engine_remembered;     /* this origin always opens in WebKit */
    bool engine_switchable;     /* a WebKit page that can go back to Chromium */
} TangentSiteControlsInfo;

/* Owned surfaces. Which presentation of the window
 * holds the surface's tab (TangentSurfaceInfo::pane); append-only. PEEK is
 * the attached Peek's page, a native layer above the overlay: its surfaces
 * render in the Peek card, not over the page. */
#define TANGENT_SURFACE_PANE_LEADING 0u  /* the only pane, or a split's left */
#define TANGENT_SURFACE_PANE_TRAILING 1u /* a split's right pane */
#define TANGENT_SURFACE_PANE_PEEK 2u
#define TANGENT_SURFACE_PANE_THIRD 3u
#define TANGENT_SURFACE_PANE_FOURTH 4u

/* Surface kinds; append-only. */
#define TANGENT_SURFACE_KIND_PERMISSION 1u
#define TANGENT_SURFACE_KIND_EXTENSION_INSTALL 2u
#define TANGENT_SURFACE_KIND_DEVICE_CHOOSER 3u
#define TANGENT_SURFACE_KIND_HTTP_AUTH 4u
#define TANGENT_SURFACE_KIND_DOWNLOAD_WARNING 5u
#define TANGENT_SURFACE_KIND_INFOBAR 6u
#define TANGENT_SURFACE_KIND_FIND 7u
#define TANGENT_SURFACE_KIND_PASSWORD_SAVE 8u
#define TANGENT_SURFACE_KIND_SAD_TAB 9u
#define TANGENT_SURFACE_KIND_CONTENT_CHIP 10u

#define TANGENT_SURFACE_KIND_FEDCM 11u
/* A sign-in card's `flags`: its state in bits 0..3, and why the site asks in
 * bits 4..5 (0 sign in, 1 sign up, 2 use, 3 continue). */
#define TANGENT_SURFACE_SIGN_IN_CHOOSE 0u     /* the accounts are choosable */
#define TANGENT_SURFACE_SIGN_IN_CONFIRM 1u    /* one account, to agree to */
#define TANGENT_SURFACE_SIGN_IN_VERIFYING 2u  /* one account, nothing to do */
#define TANGENT_SURFACE_SIGN_IN_CONNECTING 3u /* no account known yet */
#define TANGENT_SURFACE_SIGN_IN_SIGNED_OUT 4u /* of the provider */
#define TANGENT_SURFACE_SIGN_IN_FAILED 5u
#define TANGENT_SURFACE_SIGN_IN_STATE_MASK 0xFu
#define TANGENT_SURFACE_SIGN_IN_CONTEXT_SHIFT 4u
#define TANGENT_SURFACE_SIGN_IN_CONTEXT_MASK 0x3u
#define TANGENT_SURFACE_KIND_ADDRESS_SAVE 12u
#define TANGENT_SURFACE_FLAG_ADDRESS_UPDATE 1u
#define TANGENT_SURFACE_FLAG_ADDRESS_ACCOUNT 2u
#define TANGENT_SURFACE_FLAG_ADDRESS_MIGRATION 4u

/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_EXTENSION_INSTALL. */
#define TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION 0u
#define TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL 1u
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_DEVICE_CHOOSER. */
#define TANGENT_SURFACE_ITEM_CHOOSER_OPTION 2u         /* key = option key */
#define TANGENT_SURFACE_ITEM_CHOOSER_EMPTY_TEXT 3u     /* "no devices found" */
#define TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE 4u /* why nothing can be
                                                        * listed */
#define TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_LINK 5u   /* label of the action
                                                        * that fixes it */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_HTTP_AUTH. */
#define TANGENT_SURFACE_ITEM_AUTH_SAVED_CREDENTIAL 6u /* key = the credential's
                                                       * key; text = its
                                                       * username */

/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_DOWNLOAD_WARNING. */
#define TANGENT_SURFACE_ITEM_DOWNLOAD_SUMMARY 7u /* the verdict sentence */
#define TANGENT_SURFACE_ITEM_DOWNLOAD_DETAIL 8u  /* Chromium's second line */
#define TANGENT_SURFACE_ITEM_DOWNLOAD_ACTION 9u  /* a button: key = the
                                                  * command it runs, text =
                                                  * its label */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_INFOBAR. */
#define TANGENT_SURFACE_ITEM_INFOBAR_MESSAGE 10u
#define TANGENT_SURFACE_ITEM_INFOBAR_LINK 11u /* "follow_link" follows it */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_FIND. Their keys are
 * numbers, not choices. */
#define TANGENT_SURFACE_ITEM_FIND_TEXT 12u    /* text = the find text; key =
                                               * its serial (adopt on change) */
#define TANGENT_SURFACE_ITEM_FIND_FOCUS 13u   /* key = focus requests since
                                               * the surface appeared */
#define TANGENT_SURFACE_ITEM_FIND_MATCHES 14u /* key = match count */
#define TANGENT_SURFACE_ITEM_FIND_ACTIVE 15u  /* key = active match, 1-based */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_PASSWORD_SAVE. */
#define TANGENT_SURFACE_ITEM_PASSWORD_USERNAME 16u /* the username to save */
#define TANGENT_SURFACE_ITEM_PASSWORD_ACTION 17u   /* a button: key = the
                                                    * answer it runs, text =
                                                    * its label */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_SAD_TAB. */
#define TANGENT_SURFACE_ITEM_SAD_TAB_MESSAGE 18u
#define TANGENT_SURFACE_ITEM_SAD_TAB_SUB_MESSAGE 19u /* one line of advice */
#define TANGENT_SURFACE_ITEM_SAD_TAB_ERROR_CODE 20u  /* Chromium's "Error
                                                    * code: ..." line */
#define TANGENT_SURFACE_ITEM_SAD_TAB_LINK 21u        /* "follow_link" opens
                                                    * Chromium's help page */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_CONTENT_CHIP. */
#define TANGENT_SURFACE_ITEM_CHIP_TOOLTIP 22u /* the chip's words */
#define TANGENT_SURFACE_ITEM_CHIP_MESSAGE 23u /* the bubble's message */
#define TANGENT_SURFACE_ITEM_CHIP_ENTRY 24u   /* key = the entry's key
                                              * ("choose" opens it) */
#define TANGENT_SURFACE_ITEM_CHIP_MANAGE 25u  /* "open_settings" label */
#define TANGENT_SURFACE_ITEM_CHIP_DONE 26u    /* "done" label */
/* TangentSurfaceItem.kind for TANGENT_SURFACE_KIND_FEDCM. */
#define TANGENT_SURFACE_ITEM_SIGN_IN_ACCOUNT 27u  /* text = its name; key = 0
                                                   * unless choosable; png =
                                                   * its picture */
#define TANGENT_SURFACE_ITEM_SIGN_IN_ADDRESS 28u  /* of the account before */
#define TANGENT_SURFACE_ITEM_SIGN_IN_AT 29u       /* the provider of the account
                                                   * before, among several */
#define TANGENT_SURFACE_ITEM_SIGN_IN_SHARES 30u   /* flags = one field the site
                                                   * gets: 0 name, 1 email,
                                                   * 2 username, 3 phone,
                                                   * 4 picture */
#define TANGENT_SURFACE_ITEM_SIGN_IN_PRIVACY 31u  /* key opens the policy */
#define TANGENT_SURFACE_ITEM_SIGN_IN_TERMS 32u    /* key opens the terms */
#define TANGENT_SURFACE_ITEM_SIGN_IN_CONTINUE 33u /* text = the first name */
#define TANGENT_SURFACE_ITEM_SIGN_IN_OTHER 34u    /* another account; text = the
                                                   * provider, "" for the list */
#define TANGENT_SURFACE_ITEM_SIGN_IN_LOGIN 35u    /* text = the provider */
#define TANGENT_SURFACE_ITEM_SIGN_IN_DETAILS 36u
#define TANGENT_SURFACE_ITEM_SIGN_IN_PROVIDER 37u /* text = the provider ("" for
                                                   * several); png = its icon */
/* TangentSurfaceItem.flags for TANGENT_SURFACE_ITEM_SIGN_IN_ACCOUNT. */
#define TANGENT_SURFACE_ITEM_FLAG_LAST_USED (1u << 0)
/* TangentSurfaceItem.flags for TANGENT_SURFACE_ITEM_CHOOSER_OPTION. */
#define TANGENT_SURFACE_ITEM_FLAG_CONNECTED (1u << 0)
#define TANGENT_SURFACE_ITEM_FLAG_PAIRED (1u << 1)
/* TangentSurfaceItem.flags for TANGENT_SURFACE_ITEM_DOWNLOAD_ACTION and
 * TANGENT_SURFACE_ITEM_PASSWORD_ACTION. */
#define TANGENT_SURFACE_ITEM_FLAG_PROMINENT (1u << 2) /* Chromium's emphasised
                                                       * button */
/* Bits 8..11: signal strength + 1 (0 = this chooser shows no signal; 1..5 =
 * 0..4 bars). */
#define TANGENT_SURFACE_ITEM_SIGNAL_SHIFT 8u
#define TANGENT_SURFACE_ITEM_SIGNAL_MASK 0xFu

/* Extension install state, zero while asking for permission. */
#define TANGENT_SURFACE_FLAG_EXTENSION_INSTALLING (1u << 0)
#define TANGENT_SURFACE_FLAG_EXTENSION_INSTALLED (1u << 1)
#define TANGENT_SURFACE_FLAG_EXTENSION_FAILED (1u << 2)
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_PERMISSION. */
#define TANGENT_SURFACE_FLAG_PERMISSION_ALLOW_ONCE (1u << 0) /* every request
                                                              * supports a
                                                              * temporary grant */
#define TANGENT_SURFACE_FLAG_PERMISSION_QUIET (1u << 1) /* Chromium selected its
                                                         * quiet UI */
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_DEVICE_CHOOSER. */
#define TANGENT_SURFACE_FLAG_CHOOSER_MULTIPLE (1u << 0)  /* choose several */
#define TANGENT_SURFACE_FLAG_CHOOSER_CHOOSABLE (1u << 1) /* options can be
                                                          * chosen at all */
#define TANGENT_SURFACE_FLAG_CHOOSER_OK_WITHOUT_CHOICE (1u << 2) /* "allow"
                                                                  * needs no
                                                                  * choice */
#define TANGENT_SURFACE_FLAG_CHOOSER_RESCAN (1u << 3)    /* offers "rescan" */
#define TANGENT_SURFACE_FLAG_CHOOSER_SEARCHING (1u << 4) /* enumeration still
                                                          * running */
#define TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_OFF (1u << 5)
#define TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED (1u << 6)
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_HTTP_AUTH. */
#define TANGENT_SURFACE_FLAG_AUTH_PROXY (1u << 0)       /* a proxy asks */
#define TANGENT_SURFACE_FLAG_AUTH_NOT_PRIVATE (1u << 1) /* credentials would
                                                         * travel in the
                                                         * clear */
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_INFOBAR. */
#define TANGENT_SURFACE_FLAG_INFOBAR_CLOSEABLE (1u << 0) /* "dismiss" closes */
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_CONTENT_CHIP. */
#define TANGENT_SURFACE_FLAG_CHIP_MODIFIABLE (1u << 2) /* the choice can be
                                                     * changed (not policy) */
#define TANGENT_SURFACE_FLAG_CHIP_OPEN (1u << 3)       /* the bubble is open */
#define TANGENT_SURFACE_FLAG_CHIP_ALLOW_SELECTED (1u << 4) /* the allow
                                                     * choice is selected */
/* TangentSurfaceInfo.flags for TANGENT_SURFACE_KIND_FIND. */
#define TANGENT_SURFACE_FLAG_FIND_FINAL (1u << 0) /* the result is final: 0
                                                   * matches means none */

/* One per-kind entry of a surface row (Rust: SurfaceItemInfo).
 * Layout (64-bit): size 40, align 8. Fields are append-only. */
typedef struct {
    uint32_t kind;     /* per-kind TANGENT_SURFACE_ITEM_* (or PermissionKind) */
    uint32_t flags;    /* per-item TANGENT_SURFACE_ITEM_FLAG_* bits */
    uint64_t key;      /* stable per-item key echoed back in surface_action
                        * choices; 0 when the item cannot be chosen */
    const char* text;  /* never null */
    const uint8_t* png; /* the item's picture; NULL when it has none */
    size_t png_len;
} TangentSurfaceItem;

/* One live surface on a tab this window displays (Rust: SurfaceInfo). ONE row
 * shape for every surface kind: `kind` says how Rust reads the generic fields,
 * and Rust parses each kind into typed facts at the boundary (rows that do not
 * parse are dropped). Facts only: Rust derives all copy, icons and layout.
 * Strings are null-terminated UTF-8 ("" when absent, never null).
 *
 * Per kind:
 *   PERMISSION  origin = requesting origin; secondary_origin = embedding origin
 *               when cross-origin; items = one per request: kind =
 *               tangent::surfaces::PermissionKind, text = Chromium's localized
 *               permission name; flags = TANGENT_SURFACE_FLAG_PERMISSION_*.
 *   EXTENSION_INSTALL
 *               origin = the extension's name; title = Chromium's dialog
 *               title; primary_label / secondary_label = Chromium's accept /
 *               abort labels (primary "" = no accept offered); items =
 *               permission messages (ITEM_EXTENSION_PERMISSION) each followed
 *               by its detail lines (ITEM_EXTENSION_PERMISSION_DETAIL);
 *               icon_png = the extension icon.
 *   DEVICE_CHOOSER
 *               title = Chromium's title (it embeds the requesting origin);
 *               primary_label / secondary_label = Chromium's OK / cancel
 *               labels; items = ITEM_CHOOSER_* (options in Chromium's order);
 *               flags = TANGENT_SURFACE_FLAG_CHOOSER_*.
 *   HTTP_AUTH   origin = the challenger (server origin, or the proxy with its
 *               scheme); items = at most one ITEM_AUTH_SAVED_CREDENTIAL (the
 *               password manager's match, by username: choosing its key signs
 *               in with it, and the password never crosses);
 *               flags = TANGENT_SURFACE_FLAG_AUTH_*.
 *   DOWNLOAD_WARNING
 *               title = the file name; items = one ITEM_DOWNLOAD_SUMMARY, at
 *               most one ITEM_DOWNLOAD_DETAIL, then Chromium's buttons
 *               (ITEM_DOWNLOAD_ACTION, primary first: choosing a key runs that
 *               command); flags = TANGENT_SURFACE_FLAG_DOWNLOAD_*.
 *   INFOBAR     title = Chromium's title ("" when none); primary_label /
 *               secondary_label = Chromium's OK / Cancel labels ("" = that
 *               button is not offered: "allow" / "deny"); items = one
 *               ITEM_INFOBAR_MESSAGE, then at most one ITEM_INFOBAR_LINK;
 *               flags = TANGENT_SURFACE_FLAG_INFOBAR_*.
 *   FIND        the tab's find in page. items = one ITEM_FIND_TEXT, one
 *               ITEM_FIND_FOCUS, then, when Chromium has a result to show,
 *               ITEM_FIND_MATCHES and ITEM_FIND_ACTIVE. The field is the
 *               user's: Rust replaces its text with ITEM_FIND_TEXT only when
 *               the surface appears or the item's key (Chromium's serial)
 *               changes, and focuses it when ITEM_FIND_FOCUS's key rises.
 *               Answers: "find" (with the typed text), "find_next",
 *               "find_previous", "dismiss". flags = TANGENT_SURFACE_FLAG_FIND_*.
 *   ADDRESS_SAVE
 *               title = formatted address, primary_label = phone,
 *               secondary_label = email. Items (kind 0) are previous values.
 *               FLAG_ADDRESS_* describes the offer. Allow accepts, deny
 *               declines, dismiss closes without deciding.
 *   PASSWORD_SAVE
 *               the password manager's save / update prompt. title =
 *               Chromium's title; origin = the site, security-formatted;
 *               secondary_origin = the identity provider of a federated
 *               credential ("" otherwise); items = at most one
 *               ITEM_PASSWORD_USERNAME, then Chromium's buttons
 *               (ITEM_PASSWORD_ACTION, primary first: choosing a key runs
 *               that answer). The password itself never crosses.
 *   SAD_TAB     the tab's renderer is gone. title = Chromium's title;
 *               primary_label = its button ("allow" reloads); items = one
 *               ITEM_SAD_TAB_MESSAGE, Chromium's advice
 *               (ITEM_SAD_TAB_SUB_MESSAGE, in order), one
 *               ITEM_SAD_TAB_ERROR_CODE, then one ITEM_SAD_TAB_LINK. No
 *               "dismiss": the card goes when the renderer comes back.
 *   CONTENT_CHIP
 *               a location-bar content-setting chip (blocked pop-ups) and,
 *               while FLAG_CHIP_OPEN, its bubble. Closed: items = one
 *               ITEM_CHIP_TOOLTIP, title / labels "", flags 0; "open"
 *               opens it. Open: title = the
 *               bubble's title; primary_label / secondary_label = its
 *               allow / keep-blocking radio (both "" when it has none:
 *               "allow" / "deny" select one, committed on close);
 *               items = one ITEM_CHIP_TOOLTIP, at most one
 *               ITEM_CHIP_MESSAGE, the entries (ITEM_CHIP_ENTRY, in
 *               Chromium's order; "choose" opens one), at most one
 *               ITEM_CHIP_MANAGE ("open_settings"), at most one
 *               ITEM_CHIP_DONE ("done"); "close" closes it. flags =
 *               TANGENT_SURFACE_FLAG_CHIP_*. No "dismiss": the chip goes
 *               when Chromium's icon would.
 *
 * Layout (64-bit): size 96, align 8. Fields are append-only. */
typedef struct {
    uint64_t id;                  /* process-unique surface id; echoed back in
                                   * the surface_action event */
    uint32_t pane;                /* TANGENT_SURFACE_PANE_* */
    uint32_t kind;                /* TANGENT_SURFACE_KIND_* */
    uint32_t flags;               /* per-kind TANGENT_SURFACE_FLAG_* bits */
    const char* origin;           /* security-formatted origin or authority;
                                   * shown verbatim */
    const char* secondary_origin; /* per kind (see above) */
    const char* title;            /* Chromium-authored heading, per kind */
    const char* primary_label;    /* Chromium-authored button labels, for kinds */
    const char* secondary_label;  /* whose answers Chromium names */
    const TangentSurfaceItem* items; /* item_count per-kind entries */
    size_t item_count;
    const uint8_t* icon_png;      /* PNG bytes, or null */
    size_t icon_png_len;
} TangentSurfaceInfo;

/* One command-palette omnibox autocomplete row (Rust: PaletteSuggestionInfo):
 * history / search-suggestion / URL-completion match.
 * Layout (64-bit): two pointers then a uint8_t; size 24, align 8. */
typedef struct {
    const char* title;          /* display title, null-terminated UTF-8 */
    const char* url;            /* exact destination URL to navigate to when
                                 * chosen, null-terminated UTF-8 */
    uint8_t kind;               /* 0 = url, 1 = search, 2 = history */
} TangentPaletteSuggestion;

/* ===== Callbacks ===== */

/* Callbacks carry the user_data given to tangent_gpui_create_window, so the
 * host can route events without global lookups. */
typedef void (*TangentEventCallback)(void* user_data, const char* event_json);
/* Places the page (see TangentPageLayout): the island and each pane's page
 * and docked DevTools. Called on every viewport geometry delivery; `layout`
 * is valid for the call only. */
typedef void (*TangentPageLayoutCallback)(void* user_data,
                                          const TangentPageLayout* layout);
typedef void (*TangentPeekBoundsCallback)(void* user_data,
                                          int32_t x, int32_t y,
                                          int32_t width, int32_t height,
                                          int32_t corner_radius);
/* Reports the Peek's LIVE presentation facts for the host's native layer
 * effects. The chrome owns the animation clocks; the host applies and never interprets:
 *   recede      0..1 — where the island recede is THIS frame; the host
 *               scales the island's content layers in by PEEK_RECEDE_INSET
 *               * recede on every edge (a layer transform, never a relayout).
 *   scrim_argb  the colour of the scrim the host lays between the anchor
 *               page and the Peek page, alpha already scaled by the recede
 *               (0 alpha = no scrim).
 *   present_*   the Peek PAGE's PRESENTED rect in window-logical px: the
 *               host shows the full settled page scaled-to-fill (uniform,
 *               cover, anchored at the page's top-left) into this rect and
 *               clipped to it — the open growth and the close melt; equals the reported Peek page
 *               rect once settled; all-zero = identity (no Peek page).
 *               Behind the page the host keeps an opaque plate (the page
 *               colour when known, else black) under the same transform, so
 *               the page never reads transparent.
 *   snapshot_alpha  opacity 0..1 of the link snapshot over the page (the
 *               open's first frames fading into the plate / the page);
 *               0 = none. The chrome computes it from its growth clock; the
 *               host's Peek page LAYER applies it to its own copy of the
 *               snapshot.
 *   plate_argb  the OPAQUE plate under the page and under the fading
 *               snapshot this tick, 0xAARRGGBB (alpha always 0xFF): the
 *               page colour when known, else black, and during the open
 *               growth a blend from the clicked link's own background.
 *               The chrome derives it (it holds the snapshot and the page
 *               colour); the host's page layer paints it and nothing else
 *               decides a plate.
 * Fired on every animation tick and at the lifecycle edges. */
typedef void (*TangentPeekPresentationCallback)(void* user_data,
                                                float recede,
                                                uint32_t scrim_argb,
                                                int32_t present_x,
                                                int32_t present_y,
                                                int32_t present_width,
                                                int32_t present_height,
                                                float snapshot_alpha,
                                                uint32_t plate_argb);

/* ===== Global ===== */

/* Initialize logging. Call once before anything else. Returns 0. */
int32_t tangent_gpui_init(void);

/* Replace the global space set. Every window re-renders. */
void tangent_gpui_set_spaces(const TangentSpaceInfo* spaces, size_t count);

/* Bridge version string (static, never freed). */
const char* tangent_gpui_version(void);

/* ABI fingerprint: FNV-1a over reviewed struct/function schema hashes and
 * every row struct's size/alignment plus every named field's actual offset and
 * type tag, in fixed ABI order. Same-size field/type drift therefore rejects
 * at dlopen. Append new structs/fields at the END and update the goldens. */
uint64_t tangent_gpui_abi_fingerprint(void);

/* ===== Window lifecycle ===== */

/*
 * Create browser chrome rendering into parent_view (NSView*).
 * width/height in logical points; scale_factor = backingScaleFactor.
 * sealed_ephemeral refuses every durable projection from the first frame;
 * the committed ephemeral SpaceId arrives through window_seal_to_space.
 * Returns an opaque window handle, or NULL on failure.
 */
void* tangent_gpui_create_window(
    void* parent_view,
    double width,
    double height,
    double scale_factor,
    bool sealed_ephemeral,
    void* user_data,
    TangentEventCallback event_callback,
    TangentPageLayoutCallback page_layout_callback
);

/* Destroy a window created with tangent_gpui_create_window. */
void tangent_gpui_destroy_window(void* window);

/* ===== Window events from the host ===== */

/* Drive one chrome frame; call at display cadence (e.g. 120Hz timer).
 * Returns false once the window is dead (a panic unwound through any
 * update of it) — stop the frame timer for this window. */
bool tangent_gpui_window_on_frame(void* window);

/* What one frame did, and what the window needs next. */
typedef struct {
  bool alive;            /* false: the window is dead, stop ticking it. */
  bool mutated_ca;       /* The frame wrote into Core Animation's transaction. */
  bool wants_next_vsync; /* Unmet demand: tick again at the next vsync. */
  uint32_t wake_in_ms;   /* Timed work due in this many ms; 0 for none. */
} TangentFrameTickResult;

/* Asks the host for a frame. Called from ANY thread, possibly during a frame:
 * it must only post to the host's UI thread and return. */
typedef void (*TangentFrameWakeCallback)(void* context);

/* Drive one chrome frame and report its result. */
TangentFrameTickResult tangent_gpui_window_on_frame_ex(void* window);
/* Prepare the selected Settings section on a replacement shell. */
bool tangent_gpui_window_carry_settings_section(void* original,
                                                 void* replacement);
/* The host window's on-screen fact (occluded or minimized = false). While
 * false the host sends no frames; an owed present is held until shown. */
void tangent_gpui_window_set_visible(void* window, bool visible);
/* Install the frame wake, or clear it with a null callback. Requests coalesce
 * to one call per consumed frame. Once a clear returns, the callback is not
 * running, so the host may free `context`. */
void tangent_gpui_window_set_wake_callback(void* window,
                                           TangentFrameWakeCallback callback,
                                           void* context);

/* Host window resized (logical points). */
void tangent_gpui_window_resized(void* window, double width, double height);
/* Backing scale factor changed (display move). */
void tangent_gpui_window_set_scale(void* window, double scale_factor);
/* Host window activation changed. */
void tangent_gpui_window_set_active(void* window, bool active);
/* Light/dark appearance changed. */
void tangent_gpui_window_set_appearance(void* window, bool dark);

/* Mouse kinds. Scroll transport: SCROLL (3) is a fingers-down trackpad
 * update. Kinds 5/6/7 carry the
 * trackpad gesture phase (NSEvent phase/momentumPhase, which the host's
 * views-tree wheel fallback would otherwise drop) so the chrome can tell
 * fingers-down scrolling from system momentum: a trackpad gesture forwards
 * as SCROLL_BEGAN, SCROLL*, SCROLL_ENDED [, SCROLL_MOMENTUM*, SCROLL_ENDED]
 * — the trailing ENDED closes the momentum stream when one ran; begins and
 * ends carry zero deltas. Kinds 5/6/7 dispatch the same scroll-wheel
 * event as 3, with touch_phase Started/Ended/Moved respectively (7 also
 * flags the dispatch as momentum for phase-aware listeners).
 *
 * Kinds 8/9 are a mouse wheel, which has no gesture: each event stands alone
 * and nothing ends it. Sent as a 3 it would be a finger that never lifts.
 * WHEEL_TICKS' deltas count AppKit's wheel ticks (NSEvent deltaX/deltaY, 0.1
 * for one slow notch), WHEEL_POINTS' are points (a mouse that reports precise
 * deltas without phases). */
typedef enum {
    TANGENT_MOUSE_DOWN = 0,
    TANGENT_MOUSE_UP = 1,
    TANGENT_MOUSE_MOVE = 2,
    TANGENT_MOUSE_SCROLL = 3,
    TANGENT_MOUSE_EXITED = 4,
    TANGENT_MOUSE_SCROLL_BEGAN = 5,    /* scroll gesture began (fingers down) */
    TANGENT_MOUSE_SCROLL_ENDED = 6,    /* gesture ended/cancelled (fingers up) */
    TANGENT_MOUSE_SCROLL_MOMENTUM = 7, /* system-generated fling tick */
    TANGENT_MOUSE_WHEEL_TICKS = 8,     /* mouse wheel, deltas in ticks */
    TANGENT_MOUSE_WHEEL_POINTS = 9,    /* mouse wheel, deltas in points */
} TangentMouseEventKind;

/* Modifier bitmask: 1=control, 2=alt/option, 4=shift, 8=command, 16=fn. */

/*
 * Forward a mouse event in view-local logical points (origin top-left).
 * button: 0=left, 1=right, 2=middle, UINT32_MAX=none (moves).
 * click_count: for down/up; nonzero on moves means a drag (tells which
 * button is held during the move).
 * Returns true when the chrome consumed the event.
 */
bool tangent_gpui_window_handle_mouse(
    void* window,
    uint32_t kind,
    double x,
    double y,
    uint32_t button,
    uint32_t modifiers,
    uint32_t click_count,
    double delta_x,
    double delta_y
);

/*
 * Forward a key event. `key` is the key's name: single lowercase chars
 * ("a", "1", "-"), or named keys ("enter", "escape", "backspace", "tab",
 * "space", "delete", "left", "right", "up", "down", "home", "end",
 * "pageup", "pagedown", "f1".."f12"). `key_char` is the text the key types
 * (NULL when none, e.g. cmd-chords or named keys).
 * Returns true when the chrome consumed the event.
 */
bool tangent_gpui_window_handle_key(
    void* window,
    bool is_down,
    const char* key,
    const char* key_char,
    uint32_t modifiers,
    bool is_held
);

/* ===== Window state from the host: lists ===== */

/* Replace ONE window's tab set (the union of its profile's windows). */
void tangent_gpui_window_set_tabs(void* window,
                                  const TangentTabInfo* tabs,
                                  size_t count);

/* Replace ONE window's saved-tab set (all its profile's spaces; the sidebar
 * filters to the window's active space). */
void tangent_gpui_window_set_saved_tabs(void* window,
                                        const TangentSavedTabInfo* tabs,
                                        size_t count);

/* Set/clear this window's attached Peek projection. NULL clears only the
 * projection; it does not destroy the logical Peek. */
void tangent_gpui_window_set_peek(void* window,
                                  const TangentPeekInfo* info);
/* Install/clear the distinct unconditional Peek bounds reporter. */
void tangent_gpui_window_set_peek_bounds_callback(
    void* window,
    TangentPeekBoundsCallback callback);
/* Install/clear the live Peek presentation reporter (recede / scrim /
 * presented rect — see TangentPeekPresentationCallback). Appended LAST. */
void tangent_gpui_window_set_peek_presentation_callback(
    void* window,
    TangentPeekPresentationCallback callback);
/* Attach this window's UNDERLAY: a second, paint-only surface rendered
 * into `parent_view` (an NSView the host has sorted BELOW the views
 * compositor). It shares the window's state and paints
 * only what must sit behind web content — the frame fill, the island plate
 * and its shadow. It registers no listeners and takes no input; the window
 * created by tangent_gpui_create_window remains the only input target.
 * At most one underlay per window; destroyed with the window. Appended
 * LAST. */
void tangent_gpui_window_attach_underlay(void* window, void* parent_view);

/* Replace ONE window's Reading List (host-pushed newest-first from the
 * profile's ReadingListModel). Strings are only valid for this call. */
void tangent_gpui_window_set_reading_list(
    void* window,
    const TangentReadingListEntryInfo* entries,
    size_t count);

/* Replace ONE window's History result set (host-pushed newest-first for the
 * current query). midnight_unix_sec = start of today in local time (unix
 * seconds); it lets the chrome bucket by day without any timezone logic (host owns
 * local time). has_more = the host holds older visits for this query; a
 * history_query event with `more` loads the next page, answered by a push of
 * the whole loaded window under the same generation. archive_unreadable = the
 * list of archived tabs can't be read, so none are marked or listed. */
void tangent_gpui_window_set_history(void* window,
                                     const TangentHistoryEntryInfo* entries,
                                     size_t count,
                                     int64_t midnight_unix_sec,
                                     uint64_t generation,
                                     bool has_more,
                                     bool archive_unreadable);

/* Replace ONE window's Downloads-library rows (host-pushed, newest-first,
 * already filtered by the current query). `total` is how many downloads
 * match the query; it exceeds `count` when the host holds more pages. */
void tangent_gpui_window_set_downloads(void* window,
                                       const TangentDownloadRowInfo* rows,
                                       size_t count,
                                       size_t total);

/* Add or replace Media pictures ONE window asked for (the downloads_pictures
 * event names the tiles in view without one). `count` 0 forgets every picture
 * and every question: the ids mean other files from here. */
void tangent_gpui_window_set_media_pictures(
    void* window,
    const TangentMediaPictureInfo* pictures,
    size_t count);

/* One line under the window's top bar about something it couldn't do, until it
 * is pressed. Null-terminated UTF-8, copied; empty takes it back. */
void tangent_gpui_window_set_notice(void* window, const char* text);

/* Newest completed downloads, independent of search and paging. A nonzero
 * completed_id identifies a live completion, never a history replay. */
void tangent_gpui_window_set_recent_downloads(
    void* window,
    const TangentDownloadRowInfo* rows,
    size_t count,
    uint32_t completed_id);

/* Replace ONE window's in-flight downloads: every download of the window's
 * profile in progress, paused or held, excluding transient items. Newest first. */
void tangent_gpui_window_set_active_downloads(
    void* window,
    const TangentDownloadRowInfo* rows,
    size_t count);

/* Replace ONE window's extension toolbar actions (host-pushed for the
 * active tab). */
void tangent_gpui_window_set_extension_actions(
    void* window,
    const TangentExtensionActionInfo* actions,
    size_t count);

/* Replace ONE window's installed extensions catalog and Developer Mode state
 * (host-pushed for the displayed space's profile, powering tangent://extensions). */
void tangent_gpui_window_set_installed_extensions(
    void* window,
    const TangentInstalledExtensionInfo* extensions,
    size_t count,
    bool developer_mode);

/* Push ONE window's Chromium-backed browser settings snapshot as UTF-8 JSON
 * (TemplateURLService default search engines, search suggestions, startup,
 * downloads, default zoom, performance, privacy & autofill prefs). */
void tangent_gpui_window_set_browser_settings_json(void* window,
                                                   const char* json);
/* Owner-scoped display metadata and optional ephemeral rendered text.
 * Neither payload contains a plaintext credential. Empty JSON dismisses. */
void tangent_gpui_window_set_saved_data(void* window, const char* json,
                                         const uint8_t* png, size_t len);


/* The active document's translation receipt, empty for original text. */
void tangent_gpui_window_set_translation(void* window, const char* document,
                                         const char* receipt, bool on_peek);

/* Open Secant's translation controls for a document or show an error.
 * Parent is used only by the platform translation service.
 * Exactly one main-thread reply with the new pair and values, a restore
 * request, or NULL for cancellation. JSON is borrowed only during each call. */
void tangent_gpui_translate_page(void* window, void* parent, const char* json,
                                 void* context,
                                 void (*done)(void*, const char*));

/* Replace ONE window's live surfaces: every surface of every tab the window
 * displays, in registration order per pane (count 0 clears them). */
void tangent_gpui_window_set_surfaces(void* window,
                                      const TangentSurfaceInfo* surfaces,
                                      size_t count);

/* Omnibox autocomplete rows for the open palette (count 0 clears them),
 * answering the palette_query whose `generation` they echo; any other
 * generation is stale and dropped. History pushes echo theirs the same way.
 * Pushed by the host on each `palette_query` event. */
void tangent_gpui_window_set_palette_suggestions(
    void* window,
    const TangentPaletteSuggestion* items,
    size_t count,
    uint64_t generation);

/* Replace the global visible-profile projection and validated default key. */
void tangent_gpui_set_profiles(const TangentProfileInfo* profiles,
                               size_t count,
                               const char* default_profile_key);

/* A profile deletion the user asked for was cancelled: the profile
 * and its spaces survive. The host carries the fact; the chrome owns the
 * wording. Every window's top bar shows it once. */
#define TANGENT_PROFILE_DELETION_REFUSED_NO_PROFILE_FOR_SPACES 1u
#define TANGENT_PROFILE_DELETION_REFUSED_SPACE_COULD_NOT_MOVE 2u
#define TANGENT_PROFILE_DELETION_REFUSED_WINDOW_COULD_NOT_MOVE 3u
#define TANGENT_PROFILE_DELETION_REFUSED_DELETION_IN_PROGRESS 4u
void tangent_gpui_profile_deletion_refused(const char* profile_key,
                                           uint8_t reason);

/* Tangent refused an extension call. The host carries the fact: which
 * refusal, which extension, which API, and its arguments as JSON exactly as
 * the extension sent them, plus the Tangent version and the user data dir a
 * saved report goes under. The chrome decides whether the user hears about it (on
 * macOS a native alert, once per extension per API per session) and reduces
 * the arguments before anything is shown or saved. An unknown
 * kind or a NULL/empty extension id or API is dropped. */
#define TANGENT_EXTENSION_REFUSED_NEW_WINDOW 1u
#define TANGENT_EXTENSION_REFUSED_INCOGNITO_WINDOW 2u
#define TANGENT_EXTENSION_REFUSED_POPUP_TAKES_TAB 3u
#define TANGENT_EXTENSION_REFUSED_SPLIT 4u
#define TANGENT_EXTENSION_REFUSED_MULTI_SELECTION 5u
#define TANGENT_EXTENSION_REFUSED_GROUPS 6u
#define TANGENT_EXTENSION_REFUSED_INSERTION 7u
#define TANGENT_EXTENSION_REFUSED_DISPLAYED_DISCARD 8u
#define TANGENT_EXTENSION_REFUSED_FAVORITE_OR_PEEK 9u
#define TANGENT_EXTENSION_REFUSED_MOVE 10u
#define TANGENT_EXTENSION_REFUSED_UNRESOLVED 11u
void tangent_gpui_extension_refused(uint8_t kind,
                                    const char* extension_id,
                                    const char* extension_name,
                                    const char* extension_version,
                                    const char* api,
                                    const char* arguments_json,
                                    const char* tangent_version,
                                    const char* user_data_dir);
/* The saved Spaces catalog could not be established this run: the host left
 * TangentSpaces.json untouched and creates or saves no Spaces until
 * relaunch. The chrome presents its own alert on the window, a native sheet
 * in its own words, once per window; nothing
 * comes back. */
void tangent_gpui_window_catalog_unavailable(void* window, bool older_schema);

/* ===== Window state from the host: scalars ===== */

/* Which profile-scoped tab this window is viewing (16 UUID bytes plus the
 * owning runtime profile key). The URL bar is set only by
 * tangent_gpui_window_set_page. Both pointers are NULL to clear selection. */
void tangent_gpui_window_set_active_tab(void* window,
                                        const uint8_t* tab_id,
                                        const char* profile_key);

/* Set the space ONE window is showing (16 UUID bytes); NULL clears it. */
void tangent_gpui_window_set_active_space(void* window,
                                          const uint8_t* space_id);
/* Commit a window created with sealed_ephemeral to its sole ephemeral space
 * (16 UUID bytes). One-way: nothing unseals a window, a window created open
 * refuses it, and a sealed window keeps its first space. */
void tangent_gpui_window_seal_to_space(void* window, const uint8_t* space_id);
/* Terminal receipt for one `space_selected` command. `space_id` correlates
 * the request; outcome mirrors the append-only SpaceSelectionRequestOutcome
 * enums on both sides:
 * 0 committed, 1 superseded, 2 invalid viewport, 3 missing space,
 * 4 identical target pending, 5 invalid request, 6 profile load failed,
 * 7 host preparation failed, 8 host identity mismatch,
 * 9 presentation failed. Strings are copied during the call. */
void tangent_gpui_window_set_space_selection_request_result(
    void* window,
    const char* space_id,
    uint8_t outcome);
/* Result for one matching create-space draft generation. NULL error =
 * committed; non-NULL error returns the exact submitted draft to Editing. */
void tangent_gpui_window_set_space_draft_result(void* window,
                                                uint64_t generation,
                                                const char* error);
/* Opens the name-only profile sheet for Change Profile -> New Profile…. */
void tangent_gpui_window_open_profile_creation(void* window,
                                               const char* space_id);
/* Result for one matching profile-sheet generation. On failure, key/name are
 * NULL and error is non-NULL. */
void tangent_gpui_window_set_profile_creation_result(
    void* window,
    uint64_t generation,
    const char* profile_key,
    const char* profile_name,
    const char* error);

/* The page the window's top bar names: its visible URL ("" = none) and the
 * security_state::SecurityLevel Chromium reports for that same entry (0 NONE,
 * 3 SECURE, 5 DANGEROUS, 6 WARNING; unknown values are shown as NONE). Both
 * in one call, so the chrome never pairs a URL with another page's level. Facts
 * only: the chrome derives the label, the marker and its wording. */
void tangent_gpui_window_set_page(void* window,
                                  const char* url,
                                  uint8_t security_level);

/* Reply to a Back hold. Only the window with this pending request may
 * display the rows (entry id, title and optional hex-encoded PNG). */
void tangent_gpui_window_set_back_history(void* window,
                                          int32_t request,
                                          const char* rows);

/* Update a window's nav-cluster state (active tab's back/forward stack). */
void tangent_gpui_window_set_nav_state(void* window,
                                       bool can_go_back,
                                       bool can_go_forward);

/* Loading state of the WebContents actually displayed by this viewport, plus
 * the authoritative primary-main-frame reload cause for a loading start. */
void tangent_gpui_window_set_displayed_loading(void* window,
                                               bool loading,
                                               bool is_reload);

/* Toggle HTML5 fullscreen: the chrome hides and the content hole fills
 * the window; clearing restores the normal frame. */
void tangent_gpui_window_set_fullscreen(void* window, bool fullscreen);

/* Toggle macOS native window fullscreen (`NSWindowStyleMaskFullScreen`):
 * traffic lights live in AppKit's auto-hiding menu bar rather than the
 * sidebar, so the sidebar header reclaims their leading room. */
void tangent_gpui_window_set_window_fullscreen(void* window,
                                               bool window_fullscreen);

/* Page theme color tinting the URL strip (0xRRGGBBAA; 0 alpha or 0 = none,
 * strip falls back to the neutral viewport-top tone). */
void tangent_gpui_window_set_url_bar_color(void* window, uint32_t rgba);

/* The number of attached pages, host split ratio, docked DevTools bits
 * in visual order and split orientation. */
void tangent_gpui_window_set_page_panes(void* window, uint32_t pane_count,
                                        float split_ratio, uint32_t devtools_mask,
                                        bool split_stacked);
/* The profile's saved split at window creation (the gateway's Restore
 * entry). side: 0 right, 1 bottom, 2 left, 3 undocked; extents in logical
 * px. */
void tangent_gpui_window_restore_devtools_dock(void* window, uint32_t side,
                                               float width, float height);
/* A side was chosen, from the divider's native menu or by a frontend the
 * window presents (the gateway's Side entry); a change comes back as a
 * devtools_dock_committed event. */
void tangent_gpui_window_choose_devtools_dock_side(void* window,
                                                   uint32_t side);

/* The window's DevTools dock side (0 right, 1 bottom, 2 left, 3 undocked),
 * or UINT32_MAX for no window. */
uint32_t tangent_gpui_window_devtools_dock_side(void* window);

/* The sidebar width a new window starts with (logical px, clamped 160..420):
 * the one last dragged, which the host remembers. */
void tangent_gpui_window_set_sidebar_width(void* window, double width);

/* Set the zoom percent of the page this viewport shows (100 = default; an
 * indicator shows only when != 100). `on_peek`: that page is the attached
 * Peek's, so the Peek bar shows the indicator and the window bar shows none;
 * otherwise it is the window's displayed page. */
void tangent_gpui_window_set_zoom(void* window, int32_t percent, bool on_peek);

/* Replace ONE window's site-menu facts. A push whose generation is not the
 * window's current site-menu opening is dropped. NULL: the window's
 * site-controls session ended (the page changed under the menu). */
void tangent_gpui_window_set_site_controls(void* window,
                                           const TangentSiteControlsInfo* info);

/* Set which engine draws the page ONE window shows: 0 Chromium, 1 WebKit
 * (for Apple FairPlay). Any other value reads as Chromium. */
void tangent_gpui_window_set_page_engine(void* window, uint8_t engine);

/* Set ONE window's local hour (0-23) for the empty-state greeting. 255 (or
 * any value > 23) leaves the greeting on its fallback. */
void tangent_gpui_window_set_local_hour(void* window, uint8_t hour);

/* Browser-wide Sparkle offer. Empty phase clears this window's copy. */
void tangent_gpui_window_set_update_notice(void* window,
                                           const char* phase,
                                           const char* build,
                                           const char* version,
                                           bool automatic_checks,
                                           bool automatic_downloads,
                                           bool sidebar_visible,
                                           int32_t percent,
                                           bool can_check);

/* Set or clear the latest controllable media session. Identity is the
 * profile_key + 16-byte Tangent UUID pair; NULL tab_id clears the chip.
 * Strings/image bytes are copied. */
void tangent_gpui_window_set_media(void* window,
                                   const uint8_t* tab_id,
                                   const char* profile_key,
                                   const char* title,
                                   bool playing,
                                   bool can_previous,
                                   bool can_next,
                                   const uint8_t* artwork_png,
                                   size_t artwork_png_len,
                                   bool can_mute,
                                   bool player_muted);

/* Update playback duration, position, and rate for the active media chip.
 * duration_ms == 0 means live/indeterminate (seek bar hidden). */
void tangent_gpui_window_set_media_position(void* window,
                                            uint64_t duration_ms,
                                            uint64_t position_ms,
                                            double playback_rate);

/* Set/clear this window's no-NTP empty (zero-tab) state. */
void tangent_gpui_window_set_empty(void* window, bool empty);

/* Latest captured web-content frame for glass overlays to blur (macOS: a
 * borrowed IOSurfaceRef, retained by the callee for as long as the frame is
 * displayed; the host may release its reference after return). NULL clears
 * the frame when capture stops. Streamed per captured frame while a glass
 * overlay is open. x/y/width/height: where the captured page belongs in
 * the window, in points, top-down: the page view's place now, at the size the
 * page had when this frame was captured. Docked DevTools or a split's other
 * pane make it smaller than the island. content_*: the part of the buffer
 * that holds the page, in buffer pixels; viz letterboxes a page whose size
 * differs from the pinned buffer. The chrome paints that part onto that rect. */
void tangent_gpui_window_set_content_frame(void* window,
                                           void* io_surface,
                                           double x,
                                           double y,
                                           double width,
                                           double height,
                                           int32_t content_x,
                                           int32_t content_y,
                                           int32_t content_width,
                                           int32_t content_height);

/* NSTextInputClient for the window's chrome. The
 * focused field is the authority: the host asks each time and keeps no copy.
 * Ranges are UTF-16 code units of the text as shown (a composition in place;
 * a secure field's bullets). `supported` is false for a dead window, and the
 * rest then do nothing. */
bool tangent_gpui_window_text_input_supported(void* window);
/* Where candidates belong, in window points. False while no chrome field
 * holds the keyboard. */
bool tangent_gpui_window_text_input_rect(void* window,
                                         double* x,
                                         double* y,
                                         double* width,
                                         double* height);
/* The focused field is a password: give it no input context. */
bool tangent_gpui_window_text_input_secure(void* window);
/* which: 0 the selection, 1 the composition, 2 the whole text. */
bool tangent_gpui_window_text_input_range(void* window,
                                          uint32_t which,
                                          uint32_t* location,
                                          uint32_t* length);
/* Writes at most `capacity` units; returns how many, or -1 when the range is
 * not in the text. */
int32_t tangent_gpui_window_text_input_substring(void* window,
                                                 uint32_t location,
                                                 uint32_t length,
                                                 uint16_t* out,
                                                 uint32_t capacity);
/* The text sent next replaces this range. */
bool tangent_gpui_window_text_input_select(void* window,
                                           uint32_t location,
                                           uint32_t length);
/* Final text (UTF-8). */
bool tangent_gpui_window_text_input_commit(void* window, const char* text);
/* Text in progress (UTF-8); the selection is in UTF-16 units of it, location
 * UINT32_MAX for none. Empty text cancels. */
bool tangent_gpui_window_text_input_compose(void* window,
                                            const char* text,
                                            uint32_t selection_location,
                                            uint32_t selection_length);
/* Accept the composition; returns its UTF-16 length, 0 if there was none. */
uint32_t tangent_gpui_window_text_input_confirm(void* window);

/* Project DisplayedPresentation::RemoteActive on the empty island. The
 * favicon bytes are copied during the call. */
void tangent_gpui_window_set_remote_active(void* window,
                                           const char* profile_key,
                                           const char* tab_uuid,
                                           const char* title,
                                           const uint8_t* favicon_png,
                                           size_t favicon_png_len);

/* Attach a captured page-contents PNG to the active RemoteActive overlay
 * when it still matches (profile_key, tab_uuid). Bytes are copied during
 * the call. */
void tangent_gpui_window_set_remote_active_snapshot(void* window,
                                                    const char* profile_key,
                                                    const char* tab_uuid,
                                                    const uint8_t* snapshot_png,
                                                    size_t snapshot_png_len);

/* Attach a live page-preview PNG for the tab `(profile_key, tab_id[16])` for
 * the Ctrl+Tab switcher's card. Bytes are copied during the call; a null or
 * empty PNG clears the preview. */
void tangent_gpui_window_set_tab_preview(void* window,
                                         const uint8_t* tab_id,
                                         const char* profile_key,
                                         const uint8_t* preview_png,
                                         size_t preview_png_len);

/* Hide the ghost viewport (a tab is active in this window again). */
void tangent_gpui_window_clear_ghost(void* window);

/* ===== Commands =====
 * Rust's command table (tangent-ui/src/commands.rs) is the one list of
 * Tangent commands: the palette, the menu bar and the key equivalents all
 * read it. The host installs its bindings into the main menu once, and hands
 * every command id it executes to tangent_gpui_window_run_command first.
 *
 * Chromium command ids the table names. The host static_asserts each against
 * chrome_command_ids.h; abi_drift holds each equal to commands.rs. */
#define TANGENT_COMMAND_IDC_RELOAD 33002
#define TANGENT_COMMAND_IDC_NEW_WINDOW 34000
#define TANGENT_COMMAND_IDC_NEW_TAB 34014
#define TANGENT_COMMAND_IDC_CLOSE_TAB 34015
#define TANGENT_COMMAND_IDC_SELECT_NEXT_TAB 34016
#define TANGENT_COMMAND_IDC_SELECT_PREVIOUS_TAB 34017
#define TANGENT_COMMAND_IDC_SELECT_TAB_0 34018
#define TANGENT_COMMAND_IDC_SELECT_LAST_TAB 34026
#define TANGENT_COMMAND_IDC_RESTORE_TAB 34028
#define TANGENT_COMMAND_IDC_NEW_SPLIT_TAB 34057
#define TANGENT_COMMAND_IDC_CYCLE_TO_NEXT_TAB 34062
#define TANGENT_COMMAND_IDC_CYCLE_TO_PREV_TAB 34063
#define TANGENT_COMMAND_IDC_COPY_URL 34071
#define TANGENT_COMMAND_IDC_BOOKMARK_THIS_TAB 35000
#define TANGENT_COMMAND_IDC_PRINT 35003
#define TANGENT_COMMAND_IDC_FIND 37000
#define TANGENT_COMMAND_IDC_ZOOM_PLUS 38001
#define TANGENT_COMMAND_IDC_ZOOM_NORMAL 38002
#define TANGENT_COMMAND_IDC_ZOOM_MINUS 38003
#define TANGENT_COMMAND_IDC_FOCUS_LOCATION 39001
#define TANGENT_COMMAND_IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY 39007
#define TANGENT_COMMAND_IDC_DEV_TOOLS 40004
#define TANGENT_COMMAND_IDC_SHOW_HISTORY 40010
#define TANGENT_COMMAND_IDC_SHOW_DOWNLOADS 40012
#define TANGENT_COMMAND_IDC_OPTIONS 40015
#define TANGENT_COMMAND_IDC_ABOUT 40018
/* Tangent's own command ids: one block between Chromium's bounded commands
 * and its menu placeholders (static_asserted host-side). */
#define TANGENT_COMMAND_TANGENT_FIRST 56000
#define TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR 56000
#define TANGENT_COMMAND_TANGENT_DOWNLOADS 56001
#define TANGENT_COMMAND_TANGENT_SELECT_SPACE_0 56002 /* Ctrl+1; +N is Ctrl+N+1 */
#define TANGENT_COMMAND_TANGENT_SELECT_LAST_SPACE 56010 /* Ctrl+9 */
#define TANGENT_COMMAND_TANGENT_ADD_SPLIT_VIEW 56011     /* Ctrl+Shift+= */
#define TANGENT_COMMAND_TANGENT_SEPARATE_SPLIT 56012     /* Ctrl+Shift+- */
#define TANGENT_COMMAND_TANGENT_SWAP_SPLIT_SIDES 56013   /* Ctrl+Shift+S */
#define TANGENT_COMMAND_TANGENT_FOCUS_OTHER_PANE 56014   /* Ctrl+Shift+O */
#define TANGENT_COMMAND_TANGENT_TOGGLE_URL_BAR 56015
#define TANGENT_COMMAND_TANGENT_ARCHIVED_HISTORY 56016
#define TANGENT_COMMAND_TANGENT_ARCHIVE_SETTING 56017
#define TANGENT_COMMAND_TANGENT_LAST 56017
/* TangentCommandBindingInfo.modifiers bits. */
#define TANGENT_COMMAND_MODIFIER_COMMAND 1
#define TANGENT_COMMAND_MODIFIER_SHIFT 2
#define TANGENT_COMMAND_MODIFIER_CONTROL 4
#define TANGENT_COMMAND_MODIFIER_OPTION 8
/* TangentCommandBindingInfo.menu: where the menu bar shows a NEW item. NONE
 * installs the key on a hidden item. An item the menu already has for the
 * command keeps its place. */
#define TANGENT_COMMAND_MENU_NONE 0
#define TANGENT_COMMAND_MENU_VIEW 1
#define TANGENT_COMMAND_MENU_WINDOW 2
#define TANGENT_COMMAND_MENU_EDIT 3

/* One binding of the command table (Rust: CommandBindingInfo).
 * Layout (64-bit): size 16, align 8. Fields are append-only. */
typedef struct {
    int32_t command;    /* the id the host dispatches */
    uint16_t key_code;  /* ui::KeyboardCode; 0 = no key: retitle the menu's
                         * own item for `command`, if it has one, and no more */
    uint8_t modifiers;  /* TANGENT_COMMAND_MODIFIER_* bits */
    uint8_t menu;       /* TANGENT_COMMAND_MENU_* */
    const char* title;  /* static NUL-terminated UTF-8; null keeps the menu
                         * item's own title */
} TangentCommandBindingInfo;

/* The table's bindings: one per id it claims. Static data; no window needed.
 * Install each: strip its key from every other main-menu item, then give it
 * to the menu's own item for `command` or, failing that, a new item. */
uint8_t tangent_gpui_account_service(void);
/* One library owns the function table and the engine. Transfer the port
 * on the serial account queue after a paused start. */
const void* tangent_gpui_sync_api(void);
// Status changes arrive on the Live thread. The callback posts to the UI.
void* tangent_gpui_sync_port(void (*changed)(void));
/* Serial account queue only. Both buffers are borrowed through the call.
 * No reply means an invalid request or unavailable service. */
void tangent_gpui_sync_request(const uint8_t* input, size_t length,
                               void* context,
                               void (*reply)(void*, const uint8_t*, size_t));
/* Authenticated start only. The owner buffer contains the account and choices. */
void tangent_gpui_start_account(
    const uint8_t* input, size_t length, const uint8_t* owner, size_t owner_len,
    void* context, void (*reply)(void*, const uint8_t*, size_t));
uint32_t tangent_gpui_command_binding_count(void);
bool tangent_gpui_command_binding_at(uint32_t index,
                                     TangentCommandBindingInfo* out);

/* Run `command` in this window if the table claims it. Returns false for an
 * id it does not claim (the host keeps Chromium's behaviour) and for an
 * unknown window. The work itself is deferred to the chrome's next turn. */
bool tangent_gpui_window_run_command(void* window, int32_t command);

/* What `command` would do in this window now: TANGENT_COMMAND_STATE_*.
 * UNCLAIMED leaves the answer to the host. Asking changes nothing. */
#define TANGENT_COMMAND_STATE_UNCLAIMED 0
#define TANGENT_COMMAND_STATE_IDLE 1
#define TANGENT_COMMAND_STATE_ACTS 2
int32_t tangent_gpui_window_command_state(void* window, int32_t command);

/* Admit the first-run overlay to a live window's frame queue. */
bool tangent_gpui_window_start_onboarding(void* window);
/* Metadata and receipts only. Source paths and imported data stay native. */
void tangent_gpui_window_onboarding_update(void* window, const char* json);

/* ===== Host-driven UI (palette, editors, pickers) ===== */

/* Command palette. mode: 0=navigate, 1=new tab. */
void tangent_gpui_window_open_palette(void* window, uint8_t mode);
void tangent_gpui_window_close_palette(void* window);

/* The extension action popup's page size in logical points while it shows;
 * 0x0 once it closed by itself, or when
 * the click opened none. The chrome draws the panel and answers
 * extension_popup_placed with where the page goes. */
void tangent_gpui_window_set_extension_popup(void* window,
                                             float width,
                                             float height);

/* Show (non-empty extension_id) or hide (NULL/empty) the native extension
 * side panel card on the right of the island, separated from the page by an
 * 8pt space-frame gap. */
void tangent_gpui_window_set_extension_side_panel(void* window,
                                                  const char* extension_id,
                                                  const char* title,
                                                  const uint8_t* icon_png,
                                                  size_t icon_png_len,
                                                  float width);

/* Start the inline space-rename editor for space_id (a UUID string; from
 * the space context menu's Rename command). The chrome seeds the buffer with the
 * space's current name; keys follow keyboard_claim_changed. It emits
 * space_renamed on commit. */
void tangent_gpui_window_begin_space_rename(void* window,
                                            const char* space_id);

/* Open the searchable emoji/Phosphor picker for a space (UUID
 * string). */
void tangent_gpui_window_begin_space_icon_picker(void* window,
                                                 const char* space_id);
/* Opens the same searchable emoji/Phosphor picker for a saved folder. */
void tangent_gpui_window_begin_saved_folder_icon_picker(
    void* window,
    const char* folder_id,
    const char* profile_key,
    const char* space_id);
/* The user chose "Delete folder and N items…" for a saved folder in the
 * host's native menu. The chrome asks in its own alert, a native sheet in its
 * own words, from its saved projection; only
 * Delete answers, as saved_folder_delete_confirmed. */
void tangent_gpui_window_confirm_saved_folder_delete(void* window,
                                                     const char* folder_id,
                                                     const char* profile_key,
                                                     const char* space_id);
/* tangent_gpui_window_confirm's questions. */
#define TANGENT_CONFIRM_REMOVE_EXTENSION 0u /* words: the extension, then the
                                             * extension that asked to remove
                                             * it ("" or absent: the user
                                             * did); flags: FLAG_REPORT */
#define TANGENT_CONFIRM_RELOAD_FOR_EXTENSIONS 1u /* words: the extensions the
                                                  * reload lets run */
#define TANGENT_CONFIRM_CLOSE_WITH_DOWNLOADS 2u /* count: the downloads
                                                 * closing cancels */
/* A page's alert(), confirm(), prompt(). words: Chromium's title for the
 * alerting frame, the message, then (a prompt) the field's starting text.
 * confirm_answered carries a prompt's field as text. */
#define TANGENT_CONFIRM_PAGE_ALERT 3u
#define TANGENT_CONFIRM_PAGE_CONFIRM 4u
#define TANGENT_CONFIRM_PAGE_PROMPT 5u
#define TANGENT_CONFIRM_DELETE_SPACE 6u /* words: the space that another
                                         * device of the account deleted;
                                         * count: its tabs open here */
#define TANGENT_CONFIRM_FLAG_REPORT (1u << 0) /* the Chrome Web Store can
                                               * take a report */
/* Chromium asks the user a question in this window: Tangent's one path for
 * system alerts. The chrome asks in its own alert, a native sheet on this
 * window, from the facts: question is a
 * TANGENT_CONFIRM_*, words its word_count words, count and flags as that
 * question says. A pressed button answers confirm_answered with id. False
 * when nothing was presented. */
bool tangent_gpui_window_confirm(void* window,
                                 uint32_t id,
                                 uint32_t question,
                                 const char* const* words,
                                 size_t word_count,
                                 uint32_t count,
                                 uint32_t flags);
/* Takes question id's sheet down unanswered: Chromium no longer asks, or the
 * window is closing. */
void tangent_gpui_withdraw_confirm(uint32_t id);

/* Open the space theme picker for a native Space-menu target (UUID string). */
void tangent_gpui_window_open_theme_picker(void* window,
                                           const char* space_id);

/* Start the inline tab-rename editor for tab_id (a UUID string; in response
 * to the tab menu's Rename). The chrome seeds the buffer with the tab's
 * current title; it emits tab_renamed on commit. */
void tangent_gpui_window_begin_tab_rename(void* window,
                                          const char* tab_id,
                                          const char* profile_key);

/* Start the inline saved-folder rename editor for folder_id (a UUID string;
 * host-driven right after a "New Folder" create). The chrome seeds the buffer with
 * the folder row's current title; it emits saved_folder_renamed on commit. */
void tangent_gpui_window_begin_saved_folder_rename(void* window,
                                                   const char* folder_id,
                                                   const char* profile_key,
                                                   const char* space_id);

/* Start the shared inline saved-row editor for an exact saved URL row. */
void tangent_gpui_window_begin_saved_tab_rename(void* window,
                                                const char* saved_id,
                                                const char* profile_key,
                                                const char* space_id);

/* ===== Agent endpoint =====
 * One process-global block, appended last. The endpoint runs on its own
 * threads in the dylib. Its callbacks arrive on those threads: the host
 * copies what it needs, posts to the UI thread and returns. Every pointer a
 * callback receives is borrowed for the call only. The receipts below may be
 * called from any thread and never block. */

/* Attach a DevTools client to the target. Answer with
 * tangent_gpui_agent_attached. */
typedef void (*tangent_gpui_agent_attach_fn)(uint64_t attach,
                                             const char* target_id);
/* Dispatch a protocol message (UTF-8 JSON, not NUL-terminated). */
typedef void (*tangent_gpui_agent_dispatch_fn)(uint64_t attach,
                                               const uint8_t* message,
                                               size_t len);
typedef void (*tangent_gpui_agent_detach_fn)(uint64_t attach);
/* Window-free open in a space of profile_key. A null space_id creates the
 * client's space, named space_name. Answer with tangent_gpui_agent_opened. */
typedef void (*tangent_gpui_agent_open_tab_fn)(uint64_t request,
                                               const char* profile_key,
                                               const char* space_id,
                                               const char* space_name,
                                               const char* url);
/* Close through the user-close path. Answer with tangent_gpui_agent_closed. */
typedef void (*tangent_gpui_agent_close_tab_fn)(uint64_t request,
                                                const char* profile_key,
                                                const char* tab_id);

/* Bind <user_data_dir>/Tangent/agent/endpoint.sock and start the endpoint.
 * The `tangent` shim beside the dylib is recognized as Tangent's own, so
 * the user pairs the app that started it. Returns 0 when
 * started, 1 when already running, 2 for a null argument, 3 when the socket
 * or the pairing store could not be opened. */
int32_t tangent_gpui_agent_start(const char* user_data_dir,
                                 const char* product,
                                 const char* revision,
                                 const char* user_agent,
                                 const char* js_version,
                                 tangent_gpui_agent_attach_fn attach,
                                 tangent_gpui_agent_dispatch_fn dispatch,
                                 tangent_gpui_agent_detach_fn detach,
                                 tangent_gpui_agent_open_tab_fn open_tab,
                                 tangent_gpui_agent_close_tab_fn close_tab);

/* Every space's ordinary tabs, a JSON array of {tab_id, space_id, profile,
 * target_id, url, title, kind, displayed_size}. Replaces the last push. */
void tangent_gpui_agent_set_tabs(const uint8_t* json, size_t len);

void tangent_gpui_agent_attached(uint64_t attach, bool ok);

/* A protocol message Chromium sent to an attached client. */
void tangent_gpui_agent_message(uint64_t attach,
                                const uint8_t* json,
                                size_t len);

/* Chromium closed an attached client (AgentHostClosed). */
void tangent_gpui_agent_detached(uint64_t attach);

/* A non-null error reports failure; otherwise the ids name the new tab. */
void tangent_gpui_agent_opened(uint64_t request,
                               const char* tab_id,
                               const char* target_id,
                               const char* space_id,
                               const char* error);

void tangent_gpui_agent_closed(uint64_t request, bool ok);

/* Grant profile_key to the prompt's app, or decline with null. */
void tangent_gpui_agent_answer_pairing(uint64_t prompt,
                                       const char* profile_key,
                                       bool sealed);

/* The oldest pairing prompt waiting for an answer, or 0. */
uint64_t tangent_gpui_agent_pending_prompt(void);

/* The selection bounds (caret or text selection) of the widget of
 * target_id's contents, in view DIPs; has_bounds false clears them. */
void tangent_gpui_agent_selection(const char* target_id,
                                  bool has_bounds,
                                  double x,
                                  double y,
                                  double width,
                                  double height);

/* What the agent overlay draws for the tab whose contents is target_id:
 * JSON {tab_id, target_id, cursor, element, selection}, written to out
 * NUL-terminated when it fits in capacity. Returns the JSON's length, or 0
 * while no agent drives that tab. */
size_t tangent_gpui_agent_indicators(const char* target_id,
                                     char* out,
                                     size_t capacity);

/* The host's keyboard focus moved onto (held) or off the window's chrome: its
 * pane cycling reached the chrome, or the page or another pane took the
 * keyboard. Entering resumes on the control that had focus, else the first. */
void tangent_gpui_window_set_chrome_keyboard(void* window, bool held);

/* The same for the page the chrome draws in the active tab (Settings and the
 * like). Entering resumes on the control of that page that had focus, else
 * before its first one. */
void tangent_gpui_window_set_page_keyboard(void* window, bool held);
const void* tangent_gpui_observed_api(void);

/* Read the current chrome tree at a window-local point, without sending input. */
bool tangent_gpui_window_points_at_control(void* window, double x, double y);

/* Every entry point above, by name without the tangent_gpui_ prefix. The
 * host builds its function table and its required-symbol list from this one
 * list, so a declaration the host does not load cannot exist
 * (tests/abi_drift.rs checks the list against the declarations). */
#define TANGENT_GPUI_FOR_EACH_ENTRY_POINT(X) \
  X(init) \
  X(create_window) \
  X(destroy_window) \
  X(window_on_frame) \
  X(window_handle_mouse) \
  X(window_handle_key) \
  X(set_spaces) \
  X(set_profiles) \
  X(profile_deletion_refused) \
  X(extension_refused) \
  X(window_catalog_unavailable) \
  X(window_set_tabs) \
  X(window_set_saved_tabs) \
  X(window_set_peek) \
  X(window_set_peek_bounds_callback) \
  X(window_set_peek_presentation_callback) \
  X(window_set_page_panes) \
  X(window_restore_devtools_dock) \
  X(window_choose_devtools_dock_side) \
  X(window_devtools_dock_side) \
  X(window_attach_underlay) \
  X(window_set_reading_list) \
  X(window_set_active_space) \
  X(window_seal_to_space) \
  X(window_set_space_selection_request_result) \
  X(window_set_space_draft_result) \
  X(window_open_profile_creation) \
  X(window_set_profile_creation_result) \
  X(window_set_sidebar_width) \
  X(window_set_nav_state) \
  X(window_set_displayed_loading) \
  X(window_set_zoom) \
  X(window_set_site_controls) \
  X(window_set_update_notice) \
  X(window_set_local_hour) \
  X(window_set_url_bar_color) \
  X(window_set_fullscreen) \
  X(window_set_window_fullscreen) \
  X(window_resized) \
  X(window_set_scale) \
  X(window_set_active) \
  X(window_set_appearance) \
  X(version) \
  X(abi_fingerprint) \
  X(window_set_active_tab) \
  X(window_set_page) \
  X(window_begin_space_rename) \
  X(window_begin_space_icon_picker) \
  X(window_begin_saved_folder_icon_picker) \
  X(window_confirm_saved_folder_delete) \
  X(window_confirm) \
  X(withdraw_confirm) \
  X(window_open_theme_picker) \
  X(window_begin_tab_rename) \
  X(window_begin_saved_folder_rename) \
  X(window_begin_saved_tab_rename) \
  X(window_open_palette) \
  X(window_close_palette) \
  X(sync_api) \
  X(sync_port) \
  X(start_account) \
  X(sync_request) \
  X(account_service) \
  X(command_binding_count) \
  X(command_binding_at) \
  X(window_onboarding_update) \
  X(window_start_onboarding) \
  X(window_run_command) \
  X(window_command_state) \
  X(window_set_extension_popup) \
  X(window_set_extension_side_panel) \
  X(window_set_remote_active) \
  X(window_set_remote_active_snapshot) \
  X(window_set_tab_preview) \
  X(window_clear_ghost) \
  X(window_set_empty) \
  X(window_set_content_frame) \
  X(window_text_input_supported) \
  X(window_text_input_rect) \
  X(window_text_input_secure) \
  X(window_text_input_range) \
  X(window_text_input_substring) \
  X(window_text_input_select) \
  X(window_text_input_commit) \
  X(window_text_input_compose) \
  X(window_text_input_confirm) \
  X(window_set_palette_suggestions) \
  X(window_set_extension_actions) \
  X(window_set_installed_extensions) \
  X(window_set_translation) \
  X(translate_page) \
  X(window_set_browser_settings_json) \
  X(window_set_media) \
  X(window_set_media_position) \
  X(window_set_history) \
  X(window_set_downloads) \
  X(window_set_media_pictures) \
  X(window_set_notice) \
  X(window_set_recent_downloads) \
  X(window_set_active_downloads) \
  X(window_set_surfaces) \
  X(agent_start) \
  X(agent_set_tabs) \
  X(agent_attached) \
  X(agent_message) \
  X(agent_detached) \
  X(agent_opened) \
  X(agent_closed) \
  X(agent_answer_pairing) \
  X(agent_pending_prompt) \
  X(agent_selection) \
  X(agent_indicators) \
  X(window_set_chrome_keyboard) \
  X(window_on_frame_ex) \
  X(window_carry_settings_section) \
  X(window_set_visible) \
  X(window_set_wake_callback) \
  X(window_set_page_engine) \
  X(window_set_back_history) \
  X(window_set_saved_data) \
  X(observed_api) \
  X(window_points_at_control) \
  X(window_set_page_keyboard)

#ifdef __cplusplus
}
#endif

#endif /* TANGENT_GPUI_H */
