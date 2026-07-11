/*
 * Tangent GPUI Bridge - C FFI Header
 *
 * This header provides the C interface for embedding GPUI-rendered UI
 * (sidebar, tabs, toolbar) inside Chromium's window via NSView embedding.
 *
 * Usage:
 * 1. Call tangent_gpui_init() once at startup
 * 2. Call tangent_gpui_create_sidebar() with an NSView container
 * 3. Update state using set_tabs(), set_spaces(), etc.
 * 4. Receive events via the callback function
 * 5. Call tangent_gpui_destroy_sidebar() when done
 */

#ifndef TANGENT_GPUI_H
#define TANGENT_GPUI_H

#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Tab information passed to the sidebar */
typedef struct {
    /* Tab ID (UUID as 16 bytes) */
    uint8_t id[16];
    /* Tab title (null-terminated UTF-8) */
    const char* title;
    /* Tab URL (null-terminated UTF-8) */
    const char* url;
    /* Favicon URL (null-terminated UTF-8, may be NULL) */
    const char* favicon_url;
    /* Whether the tab is pinned */
    bool is_pinned;
    /* Whether the tab is active */
    bool is_active;
} TangentTabInfo;

/* Space information passed to the sidebar */
typedef struct {
    /* Space ID (UUID as 16 bytes) */
    uint8_t id[16];
    /* Space name (null-terminated UTF-8) */
    const char* name;
    /* Space icon/emoji (null-terminated UTF-8) */
    const char* icon;
    /* Whether this space is active */
    bool is_active;
} TangentSpaceInfo;

/*
 * Event callback type
 * Called when the sidebar generates an event (tab click, new tab, etc.)
 * Events are JSON-encoded strings for flexibility:
 *
 * Tab selected:    {"type":"tab_selected","tab_id":"..."}
 * Tab close:       {"type":"tab_close","tab_id":"..."}
 * New tab:         {"type":"new_tab"}
 * Space selected:  {"type":"space_selected","space_id":"..."}
 * New space:       {"type":"new_space"}
 */
typedef void (*TangentEventCallback)(const char* event_json);

/*
 * Initialize the GPUI bridge
 * Must be called once before any other functions
 * Returns 0 on success, non-zero on failure
 */
int32_t tangent_gpui_init(void);

/*
 * Create a GPUI sidebar view and attach it to the provided NSView container
 *
 * @param parent_view NSView* from Chromium to embed the sidebar into
 * @param width Initial width in points
 * @param height Initial height in points
 * @param callback Function to call when sidebar generates events
 * @return Opaque handle to the sidebar, or NULL on failure
 */
void* tangent_gpui_create_sidebar(
    void* parent_view,
    double width,
    double height,
    TangentEventCallback callback
);

/*
 * Destroy a sidebar view
 * @param handle Handle returned by tangent_gpui_create_sidebar
 */
void tangent_gpui_destroy_sidebar(void* handle);

/*
 * Update the sidebar size (called when Chromium resizes)
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param width New width in points
 * @param height New height in points
 */
void tangent_gpui_resize_sidebar(void* handle, double width, double height);

/*
 * Update the list of tabs displayed in the sidebar
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param tabs Array of TangentTabInfo structures
 * @param count Number of tabs in the array
 */
void tangent_gpui_set_tabs(
    void* handle,
    const TangentTabInfo* tabs,
    size_t count
);

/*
 * Update the list of spaces displayed in the sidebar
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param spaces Array of TangentSpaceInfo structures
 * @param count Number of spaces in the array
 */
void tangent_gpui_set_spaces(
    void* handle,
    const TangentSpaceInfo* spaces,
    size_t count
);

/*
 * Set the active tab
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param tab_id 16-byte UUID of the active tab
 */
void tangent_gpui_set_active_tab(void* handle, const uint8_t* tab_id);

/*
 * Set the active space
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param space_id 16-byte UUID of the active space
 */
void tangent_gpui_set_active_space(void* handle, const uint8_t* space_id);

/*
 * Set sidebar collapsed state
 * @param handle Handle returned by tangent_gpui_create_sidebar
 * @param collapsed true to collapse, false to expand
 */
void tangent_gpui_set_collapsed(void* handle, bool collapsed);

/*
 * Drive one GPUI frame. Call from the host's vsync/frame timer (e.g. a
 * CVDisplayLink or Chromium's compositor tick). GPUI lays out and redraws
 * into the embedded view only when needed.
 */
void tangent_gpui_on_frame(void* handle);

/*
 * Mouse event kinds for tangent_gpui_handle_mouse_event.
 */
typedef enum {
    TANGENT_MOUSE_DOWN = 0,
    TANGENT_MOUSE_UP = 1,
    TANGENT_MOUSE_MOVE = 2,
    TANGENT_MOUSE_SCROLL = 3,
    TANGENT_MOUSE_EXITED = 4,
} TangentMouseEventKind;

/*
 * Modifier bitmask: 1=control, 2=alt/option, 4=shift, 8=command, 16=function.
 */

/*
 * Forward a mouse event to GPUI in view-local logical coordinates
 * (points, origin at the view's top-left).
 *
 * @param kind        TangentMouseEventKind
 * @param button      0=left, 1=right, 2=middle (u32 max = none, for moves)
 * @param click_count Click count for down/up; for moves, nonzero means a drag
 * @param delta_x/y   Scroll deltas in points (scroll events only)
 * @return true when GPUI consumed the event
 */
bool tangent_gpui_handle_mouse_event(
    void* handle,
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
 * Update the backing scale factor (window moved between displays).
 */
void tangent_gpui_set_scale_factor(void* handle, double scale);

/*
 * Notify GPUI of host window activation changes.
 */
void tangent_gpui_set_window_active(void* handle, bool active);

/*
 * Notify GPUI of light/dark appearance changes.
 */
void tangent_gpui_set_appearance(void* handle, bool dark);

/*
 * Get the version of the GPUI bridge
 * @return Version string (e.g., "0.1.0")
 */
const char* tangent_gpui_version(void);

/*
 * Free a string allocated by the bridge
 * @param ptr String pointer to free
 */
void tangent_gpui_free_string(char* ptr);

#ifdef __cplusplus
}
#endif

#endif /* TANGENT_GPUI_H */
