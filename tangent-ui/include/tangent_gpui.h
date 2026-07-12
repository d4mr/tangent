/*
 * Tangent's browser chrome - C FFI
 *
 * Tabs and spaces are PROCESS-GLOBAL; each host window is a viewport with its
 * own active tab, URL bar, and palette. All functions must be called on the
 * host's main (UI) thread.
 *
 * Lifecycle:
 * 1. tangent_gpui_init() once at startup
 * 2. tangent_gpui_create_window() per browser window (user_data routes
 *    callbacks back to the host's window object)
 * 3. Push global state with set_tabs()/set_spaces(); per-window state with
 *    window_set_active_tab()/window_set_url_text()
 * 4. Drive with window_on_frame() at display cadence; forward input with
 *    window_handle_mouse()/window_handle_key()
 * 5. tangent_gpui_destroy_window() when the host window closes
 *
 * Event JSON contract (TangentEventCallback):
 *   {"type":"tab_selected","tab_id":"<uuid>"}      user clicked a tab
 *   {"type":"space_selected","space_id":"<uuid>"}  user clicked a space
 *   {"type":"space_menu_requested","space_id":"<uuid>"}
 *                                                  right-click: rename/icon/
 *                                                  switch-profile menu
 *   {"type":"navigate","target":"active"|"new_tab","input":"<text>"}
 *                                                  palette submitted
 *   {"type":"palette_opened"}                      start forwarding key events
 *   {"type":"palette_closed"}                      stop forwarding key events
 *   {"type":"tab_save_requested","tab_id":"<uuid>"} save a tab to the space
 *   {"type":"saved_tab_open","url":"<url>"}        open/focus a saved tab
 *   {"type":"space_theme_changed","space_id":"<uuid>",
 *          "colors":["#rrggbb",...],"grain":<f>,"appearance":0|1}
 *                                                  interim alt-click theme cycle
 */

#ifndef TANGENT_GPUI_H
#define TANGENT_GPUI_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Global tab info. Active-ness is per-window, not part of the tab. */
typedef struct {
    uint8_t id[16];            /* UUID bytes */
    const char* title;         /* null-terminated UTF-8 */
    const char* url;           /* null-terminated UTF-8 */
    const char* favicon_url;   /* null-terminated UTF-8, may be NULL */
    bool is_pinned;
} TangentTabInfo;

/* Global space (workspace) info. Every space is pinned to one Chrome
 * profile; profiles give full isolation and independent per-profile sync. */
typedef struct {
    uint8_t id[16];            /* UUID bytes */
    const char* name;          /* null-terminated UTF-8 */
    const char* icon;          /* null-terminated UTF-8 (emoji) */
    const char* profile_id;    /* profile dir key, e.g. "Profile 1" */
    const char* profile_name;  /* human-readable profile name */
    /* Per-space theme. Up to 4 seed colors packed 0xRRGGBBAA (0 = unset;
     * all-unset falls back to the default dark theme), grain 0..1, and
     * appearance (0 = dark, 1 = light). Field order MUST match Rust's
     * SpaceInfo (natural alignment, not packed). */
    uint32_t seed_colors[4];
    float grain;
    uint8_t appearance;
} TangentSpaceInfo;

/* A saved tab belonging to a space's SavedTabGroup. */
typedef struct {
    uint8_t id[16];            /* saved-tab UUID bytes */
    const char* title;         /* null-terminated UTF-8 */
    const char* url;           /* null-terminated UTF-8 */
    const uint8_t* favicon_png;/* PNG bytes, may be NULL; copied during call */
    size_t favicon_png_len;    /* 0 when NULL */
    uint8_t space_id[16];      /* owning space UUID bytes */
} TangentSavedTabInfo;


typedef struct {
    const char* title;         /* display title, null-terminated UTF-8 */
    const char* url;           /* exact destination URL, null-terminated UTF-8 */
    uint8_t kind;              /* 0 = url, 1 = search, 2 = history */
} TangentPaletteSuggestion;

/* Callbacks carry the user_data given to tangent_gpui_create_window. */
typedef void (*TangentEventCallback)(void* user_data, const char* event_json);
typedef void (*TangentContentBoundsCallback)(void* user_data,
                                             int32_t x, int32_t y,
                                             int32_t width, int32_t height,
                                             int32_t corner_radius);

/* ===== Global ===== */

int32_t tangent_gpui_init(void);

void tangent_gpui_set_tabs(const TangentTabInfo* tabs, size_t count);
void tangent_gpui_set_spaces(const TangentSpaceInfo* spaces, size_t count);
void tangent_gpui_set_saved_tabs(const TangentSavedTabInfo* tabs, size_t count);
void tangent_gpui_set_active_space(const uint8_t* space_id);

const char* tangent_gpui_version(void);

/* ===== Window lifecycle ===== */

/*
 * Create browser chrome rendering into parent_view (NSView*).
 * width/height in logical points; scale_factor = backingScaleFactor.
 * Returns an opaque window handle, or NULL on failure.
 */
void* tangent_gpui_create_window(
    void* parent_view,
    double width,
    double height,
    double scale_factor,
    void* user_data,
    TangentEventCallback event_callback,
    TangentContentBoundsCallback content_bounds_callback
);

void tangent_gpui_destroy_window(void* window);

/* ===== Window events from the host ===== */

/* Drive one GPUI frame; call at display cadence (e.g. 120Hz timer). */
void tangent_gpui_window_on_frame(void* window);

void tangent_gpui_window_resized(void* window, double width, double height);
void tangent_gpui_window_set_scale(void* window, double scale_factor);
void tangent_gpui_window_set_active(void* window, bool active);
void tangent_gpui_window_set_appearance(void* window, bool dark);

/* Mouse kinds. */
typedef enum {
    TANGENT_MOUSE_DOWN = 0,
    TANGENT_MOUSE_UP = 1,
    TANGENT_MOUSE_MOVE = 2,
    TANGENT_MOUSE_SCROLL = 3,
    TANGENT_MOUSE_EXITED = 4,
} TangentMouseEventKind;

/* Modifier bitmask: 1=control, 2=alt/option, 4=shift, 8=command, 16=fn. */

/*
 * Forward a mouse event in view-local logical points (origin top-left).
 * button: 0=left, 1=right, 2=middle, UINT32_MAX=none (moves).
 * click_count: for down/up; nonzero on moves means a drag.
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

/* ===== Window state from the host ===== */

/* Which global tab this window is viewing (also updates the URL bar). */
void tangent_gpui_window_set_active_tab(void* window, const uint8_t* tab_id);

/* URL bar text (e.g. while a navigation is in flight). */
void tangent_gpui_window_set_url_text(void* window, const char* url);

/* Command palette. mode: 0=navigate, 1=new tab. */
void tangent_gpui_window_open_palette(void* window, uint8_t mode);
void tangent_gpui_window_close_palette(void* window);
/* Omnibox autocomplete rows for the open palette (empty/count 0 clears them).
 * Pushed by the host on each `palette_query` event. */
void tangent_gpui_window_set_palette_suggestions(
    void* window,
    const TangentPaletteSuggestion* items,
    size_t count);

#ifdef __cplusplus
}
#endif

#endif /* TANGENT_GPUI_H */
