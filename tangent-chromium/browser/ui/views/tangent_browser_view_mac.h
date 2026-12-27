// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_MAC_H_

#include <IOSurface/IOSurfaceRef.h>

#include <array>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/rounded_corners_f.h"
#include "ui/gfx/native_ui_types.h"

// The C ABI of record. Constants below are spelled from it, never copied.
#include "tangent_gpui.h"

class GURL;

namespace content {
class WebContents;
}  // namespace content

namespace gfx {
class RectF;
}  // namespace gfx

namespace ui {
class Event;
class KeyEvent;
class MouseEvent;
}  // namespace ui

namespace views {
class View;
class Widget;
}  // namespace views

namespace tangent {

// Opens the system share picker at the cursor in this viewport.
void ShowTabLinksSharePicker(views::Widget* widget, std::vector<GURL> urls);

enum class LinkShareService { kMail, kMessages, kAirDrop };
bool CanShareLink(LinkShareService service, const GURL& url);
void ShareLink(LinkShareService service, const GURL& url);

enum class SavedPageField { kUrl, kName, kSplitPartner };
void ShowSavedPageDialog(views::Widget* widget,
                         SavedPageField field,
                         const std::string& initial,
                         base::OnceCallback<void(std::string)> on_save);
void ShowCustomizePageDialog(views::Widget* widget,
                             const std::string& host,
                             int zoom_percent,
                             base::OnceCallback<void(int)> on_save);

namespace webkit {
enum class PageEngine : uint8_t;
}  // namespace webkit

class TangentBrowserView;
enum class ProfileDeletionRefusal : uint8_t;
enum class SpaceSelectionRequestOutcome : uint8_t;
struct ExtensionRefusalFact;
struct GpuiSavedTabInfo;

// Per-window tab projection row. A window receives the loaded profile domains
// it may render; which tab is active is independently per-window.
struct GpuiTabInfo {
  std::array<uint8_t, 16> id{};  // UUID bytes
  std::string title;
  std::string url;
  // Favicon PNG bytes (empty when the host has none yet). Passed as a bitmap
  // because the embedded GPUI app has a NullHttpClient and can't fetch URLs.
  std::vector<uint8_t> favicon_png;
  bool is_loading = false;
  bool is_audible = false;
  bool is_muted = false;
  // Non-zero id shared by the two tabs of a side-by-side split (0 = not split);
  // the GPUI sidebar draws same-group rows as an adjacent bracketed pair.
  uint32_t split_group = 0;
  // Owning space UUID bytes. The push carries the union of the displayed
  // profile's spaces' tabs (the space swipe renders neighbor columns); GPUI
  // filters renders to the active space. Appended LAST (append-only ABI).
  std::array<uint8_t, 16> space_id{};
  // Runtime profile identity from the tab's owning Chromium Profile. This is
  // part of the live tab's primitive (profile, UUID) identity; it must not be
  // reconstructed through WorkspaceState's separate space/profile binding.
  // Appended LAST (append-only ABI).
  std::string profile_key;
  // TANGENT_TAB_CAPTURE_* bits (surfaces::TabCaptureFlags).
  uint8_t capture_flags = 0;
  // The tab's own history, security level and page colour: a split pane's bar
  // shows its own tab's.
  bool can_go_back = false;
  bool can_go_forward = false;
  uint8_t security_level = 0;
  uint32_t url_bar_color = 0;
  // The host split this tab is in stacks its panes (SplitTabLayout::kStacked).
  bool split_stacked = false;
  // True when another Tangent viewport currently displays this live tab.
  bool in_other_window = false;
};

// Loads libtangent_ui.dylib (once per process) and creates the GPUI chrome for
// one browser window: the OVERLAY host NSView at the FRONT of the window's
// content view (all input claims) and the paint-only UNDERLAY host NSView
// sorted below Chromium's views compositor, both attached to one GPUI window.
// Callbacks route to `browser_view` via user_data. Returns an opaque window
// handle, or 0 on failure.
uintptr_t InitGpuiBridgeMac(TangentBrowserView* browser_view,
                            views::View* gpui_host);

void DestroyGpuiBridgeMac(uintptr_t handle);
bool CarrySettingsSectionGpuiMac(uintptr_t original, uintptr_t replacement);

// Occlude/hide the native traffic lights behind the sliding page island's left
// edge (`clip_right_x`, in window points). Each button stays uncovered to the
// left of `clip_right_x`, clips cleanly at the island's left edge as the
// sidebar collapses/expands, and hides once completely covered (`<= 8pt`).
void SetTrafficLightsClipGpuiMac(uintptr_t handle, double clip_right_x);

// Hide/show the native traffic lights when the sidebar is fully collapsed.
void SetTrafficLightsHiddenGpuiMac(uintptr_t handle, bool hidden);

// Drive one GPUI frame (call at display cadence).
/* `alive` is false once the GPUI window is dead (a draw panicked); the caller
 * should stop the frame clock for this window. */
TangentFrameTickResult FrameTickGpuiMac(uintptr_t handle);

// True when the live Rust frame accepted the first-run request.
bool StartOnboardingGpuiMac(uintptr_t handle);
// `import_only`: opened from Settings, not the first run.
void SetWelcomePanelGpuiMac(uintptr_t handle,
                            bool visible,
                            bool import_only = false);

// The window's on-screen fact, for GPUI's visibility and present retry.
void WindowSetVisibleGpuiMac(uintptr_t handle, bool visible);
// Installs (or, with null, clears) the callback GPUI uses to ask for a frame.
void SetFrameWakeGpuiMac(uintptr_t handle,
                         TangentFrameWakeCallback callback,
                         void* context);
// Reports the NSWindow going on or off screen (occlusion, miniaturize) until
// DestroyGpuiBridgeMac.
void ObserveWindowVisibilityGpuiMac(
    uintptr_t handle,
    base::RepeatingCallback<void(bool)> on_visibility_changed);

// Pause both Views and AppKit pointer forwarding for this window only.
// Running the returned closure resumes forwarding.
[[nodiscard]] base::OnceClosure PauseContextMenuPointerMac(uintptr_t handle);

// Whether the current Secant hit requests the pointing hand.
bool PointsAtControlGpuiMac(uintptr_t handle, const gfx::Point& point);

// Forward input events (view-local logical coordinates). Return true when
// GPUI consumed the event.
bool ForwardMouseEventGpuiMac(uintptr_t handle, const ui::MouseEvent& event);
bool ForwardKeyEventGpuiMac(uintptr_t handle, const ui::KeyEvent& event);

// The scroll subset of the FFI mouse-kind encoding
// (tangent_gpui_window_handle_mouse; see tangent-ui/include/tangent_gpui.h,
// TangentMouseEventKind). A fingers-down trackpad gesture forwards as
// BEGAN, UPDATE*, ENDED [, MOMENTUM*, ENDED] — the trailing ENDED closes the
// momentum stream when one ran. A mouse wheel has no gesture and forwards as
// standalone WHEEL_TICKS or WHEEL_POINTS.
inline constexpr uint32_t kGpuiScrollKindUpdate = TANGENT_MOUSE_SCROLL;
inline constexpr uint32_t kGpuiScrollKindBegan = TANGENT_MOUSE_SCROLL_BEGAN;
inline constexpr uint32_t kGpuiScrollKindEnded = TANGENT_MOUSE_SCROLL_ENDED;
inline constexpr uint32_t kGpuiScrollKindMomentum = TANGENT_MOUSE_SCROLL_MOMENTUM;
inline constexpr uint32_t kGpuiScrollKindWheelTicks = TANGENT_MOUSE_WHEEL_TICKS;
inline constexpr uint32_t kGpuiScrollKindWheelPoints =
    TANGENT_MOUSE_WHEEL_POINTS;

// One turn of a mouse wheel as the FFI takes it: its kind, and its deltas in
// that kind's unit.
struct GpuiWheel {
  uint32_t kind;
  float dx;
  float dy;
};

// The wheel turn `event` came from, or nothing for a trackpad gesture and for
// an event without an NSEvent. ui::ScrollEvent and ui::MouseWheelEvent keep
// neither the unit nor that a wheel has no phase, so this asks the NSEvent.
std::optional<GpuiWheel> GpuiWheelFromEvent(const ui::Event& event);

// Forward a scroll with its gesture phase encoded as one of the
// kGpuiScrollKind* values above (TangentBrowserView::OnScrollEvent derives
// the kind from ui::ScrollEvent phases; the AppKit intercept path derives it
// from the NSEvent directly). x/y are view-local logical points (top-left
// origin), dx/dy the scroll deltas (zero on begins/ends), `event_flags` raw
// ui::Event flags (converted to the FFI modifier bitmask inside). Returns
// true when GPUI consumed the event.
bool ForwardScrollEventGpuiMac(uintptr_t handle,
                               uint32_t kind,
                               float x,
                               float y,
                               float dx,
                               float dy,
                               int event_flags);

// Resize + refresh scale factor from the widget's NSWindow.
void ResizeGpuiBridgeMac(uintptr_t handle,
                         views::Widget* widget,
                         double width,
                         double height);

// Browser-test receipt for the AppKit backing-properties observer.
void SetBackingScaleCallbackForTesting(
    base::RepeatingCallback<void(double)> callback);
void SetTabsPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback);
void SetSavedTabsPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const std::vector<GpuiSavedTabInfo>&)>
        callback);
void SetSpacesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback);
void SetProfilesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback);
// Runs with the key and reason after each cancelled deletion reaches GPUI.
void SetProfileDeletionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const std::string&, ProfileDeletionRefusal)>
        callback);
// Takes each extension refusal INSTEAD of GPUI while set: a browser test
// observes the fact, and no native alert opens over its window.
void SetExtensionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const ExtensionRefusalFact&)> callback);
// Runs with the window handle after each seal reaches GPUI.
void SetSealPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t)> callback);
// Runs with the window handle, URL and security level after each page push.
void SetPagePushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const std::string&, uint8_t)>
        callback);
// Runs with the window handle, command id and Rust's answer (claimed or not)
// after each command the host offers to the command table.
void SetRunCommandCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback);

// While the palette overlay is open, the GPUI host NSView captures mouse
// events itself (the web-content NSView underneath would swallow clicks on
// the overlay); otherwise it is fully click-through.
void SetGpuiMouseInterceptMac(uintptr_t handle, bool intercept);

// Sidebar-resize handle zone (top-down view coords) that the GPUI host
// NSView claims in hitTest even while otherwise click-through, so resize
// drags start from BOTH sides of the island edge. Pass an empty rect to
// clear (sidebar collapsed / fullscreen).
void SetSidebarResizeZoneGpuiMac(uintptr_t handle,
                                 const gfx::Rect& zone_top_down);

// Peek input claim (top-down view coords): while a Peek page is attached, the
// GPUI host NSView claims every island press, so the scrim, the Peek bar, and
// the margin promote/dismiss controls receive their clicks instead of the web
// views underneath. The Peek PAGE itself needs no hole: its native layer sits
// above the GPUI host view and AppKit hit-tests it first. Pass an empty rect to
// clear (no Peek attached).
void SetPeekInputClaimGpuiMac(uintptr_t handle,
                              const gfx::Rect& outer_top_down);

// GPUI's input claims over web content (HostEvent::InputClaims): presses
// inside any rect go to GPUI instead of the page underneath. Rects are
// top-down view coordinates; an empty list clears every claim.
void SetInputClaimsGpuiMac(uintptr_t handle,
                           const std::vector<gfx::RectF>& claims_top_down);

// One pane's placement as GPUI computed it (TangentPaneLayout,
// tangent-ui/src/devtools_dock.rs): the page and its docked DevTools, widget
// top-down DIP. Empty rects for an absent pane or panel. GPUI draws and
// claims the divider in the gap. The host places views where told; the one
// thing it reads off the placement is that gap (DevToolsDivider below), for
// AppKit's cursor.
struct GpuiPaneLayout {
  static constexpr uint32_t kCornerBottomLeft = 1;
  static constexpr uint32_t kCornerBottomRight = 2;
  gfx::Rect page;
  gfx::Rect devtools;
  uint32_t page_corners = 0;
  uint32_t devtools_corners = 0;

  bool operator==(const GpuiPaneLayout&) const = default;
};

// One viewport geometry's page placement (TangentPageLayout): the island,
// its card corner radius, and each pane in it.
struct GpuiPageLayout {
  gfx::Rect island;
  int corner_radius = 0;
  std::array<GpuiPaneLayout, 4> panes;

  bool operator==(const GpuiPageLayout&) const = default;
};

// A docked DevTools divider: the gap GPUI's page layout leaves between a
// pane's page and its panel (devtools_dock.rs PaneLayout::divider), widget
// top-down DIP. `column` when the panel sits beside the page (left/right
// dock), a row when it sits beneath it (bottom dock). Empty without a panel.
struct GpuiDevToolsDivider {
  gfx::Rect rect;
  bool column = false;

  bool operator==(const GpuiDevToolsDivider&) const = default;
};
GpuiDevToolsDivider DevToolsDivider(const GpuiPaneLayout& pane);
// The gap between a split's two cards, empty for a single page.
GpuiDevToolsDivider SplitDivider(const GpuiPageLayout& layout);

// The docked DevTools dividers (top-down view coords). The GPUI host NSView
// installs a resize cursor rect over each (the press already reaches GPUI
// through its input claim) and holds that cursor through a divider drag;
// without them AppKit and the web views underneath stomp GPUI's resize
// cursor back to an arrow. An empty list clears them.
void SetDevToolsDividersGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiDevToolsDivider>& dividers);
// The divider drag live in this window (a press that landed inside a divider,
// until its release): nullopt when none, else whether that divider is a
// column.
std::optional<bool> DevToolsDividerDragGpuiMac(uintptr_t handle);

// The host's pane facts for GPUI's page layout: a split and pane 0's share,
// which panes have DevTools docked (verified attachments), and whether the
// split stacks its panes.
void SetPagePanesGpuiMac(uintptr_t handle,
                         uint32_t pane_count,
                         float split_ratio,
                         uint32_t devtools_mask,
                         bool split_stacked);

// The docked DevTools split gateway's host entries: the profile's saved split
// at window creation, and a side chosen from the divider's native menu or by a
// frontend. `side`: 0 right, 1 bottom, 2 left, 3 undocked.
void RestoreDevToolsDockGpuiMac(uintptr_t handle,
                                uint32_t side,
                                float width,
                                float height);
void ChooseDevToolsDockSideGpuiMac(uintptr_t handle, uint32_t side);
// The window's side, as above; UINT32_MAX without a window.
uint32_t DevToolsDockSideGpuiMac(uintptr_t handle);

// The island recede as ONE Core Animation transform on Chromium's views
// compositor superview (the NSView whose CALayer tree carries every page the
// views compositor draws — the window's panes, the dock, the native Peek scrim;
// peek.md): the island content rect `island_top_down` (widget top-down DIP) is
// inset by `inset` px on every edge — uniform with the overlay's strip and the
// underlay's plate, which inset by the same value — with no cc commit, no viz
// round-trip and no WebContents resize, so the page recedes in the SAME CA
// transaction as the GPUI overlay's frame (the overlay's CAMetalLayer presents
// with the transaction) and the Peek page layer's motion. Inset 0 = identity.
// Cheap per tick.
void SetIslandRecedeGpuiMac(uintptr_t handle,
                            const gfx::Rect& island_top_down,
                            float inset);
// Synchronously clip Chromium's views compositor layer (`masksToBounds = YES`
// on DisplayCALayerTree's flipped root sublayer — zero offscreen render pass,
// hardware scissor only) to the live island rect in the same Core Animation
// transaction as the Secant overlay and underlay. When `content_anchor_x` is
// set (during an active sidebar drag while Chromium layout is frozen, and
// until the single post-drag compositor frame presents), the frozen page's
// left edge at `*content_anchor_x` is pinned to `island_top_down.x()` so the
// page glides 1:1 with the top bar at 120fps, crops short on the right when
// narrowing, and exposes the URL-bar-colored `UnderlayPlate` on the right
// when widening.
void SetIslandClipGpuiMac(uintptr_t handle,
                          const gfx::Rect& island_top_down,
                          int corner_radius,
                          std::optional<int> content_anchor_x = std::nullopt);

// One page card while its picture may still be the one of an older placement
// (tangent_page_placements.h), widget top-down DIP.
struct GpuiPageCard {
  gfx::Rect card;
  // Where the page's own picture is sure to be. The rest of the card shows
  // `background`, or the frame's plate for a card without one.
  gfx::Rect own;
  gfx::RoundedCornersF corners;
  std::optional<SkColor> background;
};
// Shows the pages only within each card's `own` part, in the same Core
// Animation transaction as the divider and the bars. An empty list shows them
// everywhere: this costs an offscreen pass, so it lasts only until the pages
// have arrived.
void SetPageCardsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiPageCard>& cards);
// Synchronously hide or reveal Chromium's views compositor layer
// (`clip_layer.hidden`) in Core Animation without touching AppKit NSView or
// WebContents visibility. Used during cross-space transitions and cold-tab
// attaches so the outgoing page vanishes in 0ms while Blink continues painting
// the incoming page at full speed underneath.
void SetIslandHiddenGpuiMac(uintptr_t handle, bool hidden);
// Receipt for the edge (recede exactly 0 / 1): the superview layer's actual
// transform equals the one `inset` implies for `island_top_down`. Names the
// difference in `mismatch` when it does not.
bool VerifyIslandRecedeGpuiMac(uintptr_t handle,
                               const gfx::Rect& island_top_down,
                               float inset,
                               std::string* mismatch);
// Commit Core Animation's implicit transaction NOW. The per-tick Peek
// presentation (recede transform, Peek page layer geometry, plate) is written
// into the implicit transaction, which CA commits only when the run loop is
// about to wait; on a busy UI thread mid-open (navigation, layout) that can be
// many frames later. Called ONCE at the end of every host frame tick
// (TangentBrowserView::OnFrameTick), AFTER GPUI rendered and — its Metal layers
// present with the transaction — queued its drawable into the same transaction,
// so page, recede and overlay reach the render server as one commit. Never from
// inside the presentation report: that runs before GPUI paints and would commit
// the page a vsync ahead of the bar.
void FlushCoreAnimationGpuiMac();

// RemoteActive projection with its favicon bitmap. GPUI renders the card in
// the empty content island.
void WindowSetRemoteActiveGpuiMac(uintptr_t handle,
                                  const std::string& profile_key,
                                  const std::string& tab_uuid,
                                  const std::string& title,
                                  const std::vector<uint8_t>& favicon_png);
void WindowSetRemoteActiveSnapshotGpuiMac(
    uintptr_t handle,
    const std::string& profile_key,
    const std::string& tab_uuid,
    const std::vector<uint8_t>& snapshot_png);
// One tab's page preview for a Ctrl+Tab switcher card. `tab_uuid` is the
// lowercase tab id; an empty PNG clears the card's preview.
void WindowSetTabPreviewGpuiMac(uintptr_t handle,
                                const std::string& profile_key,
                                const std::string& tab_uuid,
                                const std::vector<uint8_t>& preview_png);
// Encodes an IOSurface (e.g. from WKWebView snapshot capture) into PNG bytes,
// downscaling so the longest edge is at most `max_edge` pixels.
std::vector<uint8_t> EncodeIOSurfaceToPngMac(IOSurfaceRef io_surface,
                                             int max_edge = 960);
void WindowClearGhostGpuiMac(uintptr_t handle);

// No-NTP empty viewport: this window has zero tabs under
// kTangentNewTabPageDisabled. Stored per-window in tangent-ui; NOT rendered yet
// (a future empty-state surface reads it).
void WindowSetEmptyGpuiMac(uintptr_t handle, bool empty);

// Whole-frame native glass. The colorless visual-effect blur stays visible
// for Landing regardless; outside Landing it is active while the theme glass
// is above zero or a GPUI glass overlay is up. The blur carries no tint (GPUI
// owns all color), but `is_light` picks the luminance band it is clamped into,
// so it must always be the displayed space's appearance.
void WindowSetThemeBackdropGpuiMac(uintptr_t handle,
                                   double translucency,
                                   bool is_light);

// Continuous backdrop update driven by Rust's live interpolated frame theme
// (`light_weight` in [0.0, 1.0]: 0.0 = dark band, 1.0 = light band) so space
// swipes and rail-click color travels blend the native backdrop smoothly.
void WindowSetThemeBackdropLiveGpuiMac(uintptr_t handle,
                                       double translucency,
                                       double light_weight);

// The frontmost floating GPUI overlay. `rect_top_down` uses window-local
// logical points with a top-left origin, exactly like the sidebar resize zone.
// AppKit positions one colorless within-window backdrop panel below GPUI and
// above the web-content view; GPUI remains the tint/color authority.
void WindowSetOverlayGlassGpuiMac(uintptr_t handle,
                                  bool visible,
                                  const gfx::RectF& rect_top_down,
                                  double corner_radius);

// NSWindow key-state changed: gpui gates caret blink, hover states, and focus
// visuals on window activity.
void WindowSetActiveGpuiMac(uintptr_t handle, bool active);

// Reconnect the displayed page to the keyboard on a key-window transition
// without taking it from another native responder.
void RestorePageFocusOnActivationMac(views::Widget* widget,
                                     content::WebContents* page);

// Give keyboard focus (AppKit first responder and Blink page focus) to the
// presented page after a user-initiated presentation switch or claim release,
// without stealing focus from an attached sheet or moving DOM focus.
void FocusPresentedPageMac(views::Widget* widget, content::WebContents* page);
// Whether the window or its content view is first responder: no page, field or
// other native view has the keyboard. False while a sheet is open.
bool WindowItselfHasNativeFocusMac(views::Widget* widget);

// System light/dark appearance changed (space themes still own the chrome
// palette; this keeps gpui's WindowAppearance truthful for anything that
// consults it).
void WindowSetAppearanceGpuiMac(uintptr_t handle, bool dark);

// Latest captured web-content frame for glass overlays to blur (borrowed for
// the duration of the call; Rust retains it while displayed), with where its
// page belongs in the window (DIPs, top-down) and the part of the buffer that
// holds the page (buffer pixels). Null clears the frame when capture stops.
void WindowSetContentFrameGpuiMac(uintptr_t handle,
                                  IOSurfaceRef io_surface,
                                  const gfx::RectF& page_in_window,
                                  const gfx::Rect& content_rect);

// One captured web surface for WindowSetIslandFrameGpuiMac: its newest frame
// (borrowed), where its view sits in the window (DIPs, top-down) and the part
// of the buffer that holds it (buffer pixels).
struct GpuiIslandFrameSource {
  IOSurfaceRef io_surface = nullptr;
  gfx::RectF rect_in_window;
  gfx::Rect content_rect;
};
// Composes several captured web surfaces (each pane's page and its docked
// DevTools) into ONE frame covering their union, back to front, and hands it
// to WindowSetContentFrameGpuiMac. GPUI takes a single content frame and
// paints it only on its rect, and AppKit's glass cannot sample Chromium's
// remote-CAContext web content, so without the composite every surface but
// one showed sharp through the glass. A CoreImage render into a small
// per-window pool of IOSurface-backed buffers, completed before GPUI is
// handed the frame.
void WindowSetIslandFrameGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiIslandFrameSource>& sources);

// Trackpad haptics for GPUI interactions (tab drag row-crossings, slider
// detents). `pattern` is "alignment" | "level_change" | "generic".
void PerformHapticGpuiMac(const std::string& pattern);

// Global space info for the GPUI spaces rail.
struct GpuiSpaceInfo {
  bool host_bound = false;
  std::array<uint8_t, 16> id{};
  std::string name;
  std::string icon;
  std::string profile_id;
  // Per-space theme: up to 3 seed colors packed 0xRRGGBBAA (0 = unset;
  // all-unset falls back to the default dark theme), grain/translucency 0..1,
  // and appearance (0 = dark, 1 = light).
  std::array<uint32_t, 3> seed_colors{};
  float grain = 0.f;
  uint8_t appearance = 0;
  float translucency = 0.f;
};

struct GpuiProfileInfo {
  std::string key;
  std::string name;
};

void SetProfilesGpuiMac(const std::vector<GpuiProfileInfo>& profiles,
                        const std::string& default_profile_key);

// A profile deletion was cancelled with the profile intact. GPUI owns the
// wording.
void ProfileDeletionRefusedGpuiMac(const std::string& profile_key,
                                   ProfileDeletionRefusal reason);

// Tangent refused an extension call. GPUI decides whether the user hears about
// it; on macOS that is a native alert.
void ExtensionRefusedGpuiMac(const ExtensionRefusalFact& fact);
// The saved Spaces catalog could not be established this run. GPUI presents
// its own alert on the window, once.
void CatalogUnavailableGpuiMac(uintptr_t handle, bool older_schema);

// A saved tab belonging to a space's SavedTabGroup.
struct GpuiSavedTabInfo {
  std::array<uint8_t, 16> id{};  // saved_tab_guid bytes
  std::string title;
  std::string url;
  std::vector<uint8_t> favicon_png;  // empty when none
  std::array<uint8_t, 16> space_id{};
  // The DURABLE tab identity this row binds (all-zero when the row binds
  // nothing). A FACT, not a conclusion: whether that identity is currently
  // live, and whether it is the tab this window displays, are both derived in
  // Rust from the pushed tab list and the pushed active id.
  //
  // This field replaced `is_loaded`/`is_active`, which were computed here by
  // joining TabStripModel against BookmarkModel. A join shipped over the wire
  // is a cache, and every C++ site that mutated EITHER input then had to
  // remember to re-push BOTH projections. One of them (the saved-tab observer)
  // did not, so removing a saved row left its live tab in no section at all
  // until a space switch forced a full re-sync.
  std::array<uint8_t, 16> tab_id{};
  bool is_favorite = false;
  uint32_t favorite_index = 0;
  // Folder projection (appended LAST — append-only ABI): the row is a user
  // FOLDER in the space folder (id = folder node uuid, url empty), at
  // `depth` levels below the space folder. The flat depth-first push order
  // plus depth encodes the whole tree.
  bool is_folder = false;
  uint8_t depth = 0;
  // BookmarkNode tangent.icon value for folder rows; emoji or phosphor:*.
  std::string icon;
  // Primitive owner identity of the profile-scoped BookmarkModel row. Saved
  // rows and spaces are published separately, so deriving this from space_id
  // would join revisions during profile rebind. Appended LAST in the wire POD.
  std::string profile_key;
  // Exact row-domain projection of the anchor-keyed Peek authority. The Peek
  // favicon is badge-only and must never enter the tile palette/border path.
  bool has_peek = false;
  bool peek_is_loading = false;
  std::vector<uint8_t> peek_favicon_png;
  // Folder rows only: 0 an ordinary folder, 1 a saved split side by side,
  // 2 a saved split stacked (TangentSavedTabBridge reads the meta-info and
  // requires exactly two URL rows; a malformed folder projects 0).
  uint8_t split_layout = 0;
  bool folder_open = false;
};

// The singular per-window attached Peek snapshot. This never enters
// GpuiTabInfo or saved membership.
struct GpuiPeekInfo {
  uint64_t generation = 0;
  std::array<uint8_t, 16> anchor_tab_id{};
  std::array<uint8_t, 16> peek_tab_id{};
  std::string profile_key;
  std::string title;
  std::string url;
  std::vector<uint8_t> favicon_png;
  bool is_loading = false;
  bool is_audible = false;
  bool is_muted = false;
  bool can_go_back = false;
  bool can_go_forward = false;
  // The click this Peek grew from, already converted to THIS window's
  // coordinates. Empty when no click was recorded.
  std::optional<gfx::Rect> origin;
  // Still OPENING: contents not attached yet, so GPUI paints an opaque
  // placeholder over the card's page area.
  bool is_opening = false;
  // The Peek PAGE's strip colour, 0xRRGGBBAA with alpha forced 0xFF, derived by
  // the same rule as the window bar's (TangentBrowserView:: ResolveStripColor):
  // renderer's opaque document background, else <meta theme-color>, else the
  // last confident colour for this Peek tab. 0 = unknown -> GPUI paints the
  // neutral viewport-top tone. The Peek bar is the page card's cap exactly like
  // the window bar.
  uint32_t strip_color_rgba = 0;
  // PNG of the clicked link element's pixels at mouse-down, the card's first
  // frame. Empty when the host had no snapshot (no link rect, or the capture
  // had not landed when this projection was built).
  std::vector<uint8_t> origin_snapshot_png;
  // security_state::SecurityLevel of the Peek's visible entry, read from its
  // SecurityStateTabHelper in the same projection as `url` above, so the two
  // always describe one page. GPUI owns the marker and its wording.
  uint8_t security_level = 0;
};

// One reading-list entry (Chromium's per-profile synced ReadingListModel) for
// the GPUI reading-list section. C++-owned strings; marshalled to the
// FFIReadingListEntry POD in SetReadingListGpuiMac.
struct GpuiReadingListEntryInfo {
  std::string url;
  std::string title;
  bool is_read = false;
  int64_t added_time_unix_sec = 0;  // seconds since the Unix epoch
};

// One extension toolbar action to surface in the GPUI URL strip (puzzle-piece
// row). `icon_png` is the action's rasterized icon (empty -> GPUI draws a
// fallback glyph). `badge` reflects the window's active-tab state.
struct GpuiExtensionActionInfo {
  std::string id;     // extension/action id (== extension id)
  std::string title;  // action title (tooltip) or extension name fallback
  std::vector<uint8_t> icon_png;  // empty when none
  std::string badge;              // display badge text ("" when none)
  bool pinned = false;  // ToolbarActionsModel pin state
};

struct GpuiInstalledExtensionInfo {
  std::string id;
  std::string name;
  std::string version;
  std::string description;
  std::vector<uint8_t> icon_png;
  bool enabled = false;
  bool pinned = false;
  bool can_pin = false;
  bool is_unpacked = false;
  bool can_disable = false;
  bool can_uninstall = false;
};

// The site menu's per-page facts (TangentSiteControls), all Chromium's:
// PageInfo's permission rows, cookie controls and security level. Strings
// are Chromium's localized text, shown verbatim.
enum class GpuiSiteCookies : uint8_t { kHidden = 0, kBlocked, kAllowed };

struct GpuiSitePermission {
  uint32_t kind = 0;   // surfaces::PermissionKind wire value (row glyph)
  std::string title;   // PageInfoUI::PermissionTypeToUIString
  std::string state;   // PermissionStateToUIString, or the auto-block reason
  bool on = false;     // PageInfoUI::IsToggleOn
  bool settable = false;  // the stock row would show a toggle
  bool in_use = false;    // the page is using it right now
};

struct GpuiSiteControls {
  uint64_t generation = 0;  // the opening's, chosen by GPUI
  std::string site;         // PageInfo::GetSubjectNameForDisplay
  uint8_t security_level = 0;  // security_state::SecurityLevel
  GpuiSiteCookies cookies = GpuiSiteCookies::kHidden;
  bool cookies_enforced = false;  // policy/extension/setting owns the toggle
  int32_t cookie_sites_allowed = -1;  // -1 until Chromium counts them
  std::vector<GpuiSitePermission> permissions;
  bool engine_remembered = false;  // the site is in tangent.webkit_origins
  bool engine_switchable = false;  // this page is a WebKit tab that can leave
};

// One command-palette autocomplete row: omnibox history / search-suggestion /
// URL-completion match. `kind`: 0 url, 1 search, 2 history. `url` is the exact
// destination to navigate to when chosen.
struct GpuiPaletteSuggestion {
  std::string title;
  std::string url;
  uint8_t kind = 0;
};

// One row in the History browse panel (searchable, time-grouped history —
// distinct from the palette autocomplete above). C++-owned strings; marshalled
// to the FFIHistoryEntry POD in SetHistoryGpuiMac. `host` is pre-split so GPUI
// never parses URLs in a hot list; `visit_time_unix_sec` is the most recent
// visit within its (url, day) bucket (base::Time::ToTimeT()). `archived_id` is
// the archive record of the visit's tab, if it has one.
struct GpuiHistoryEntryInfo {
  std::string url;
  std::string title;
  std::string host;
  int64_t visit_time_unix_sec = 0;  // seconds since the Unix epoch
  std::string archived_id;
  int64_t archived_unix_sec = 0;
};

// A download row's state (TANGENT_DOWNLOAD_STATE_*): the DownloadItem state,
// with a paused in-progress download as its own value.
enum class GpuiDownloadState : uint8_t {
  kInProgress = TANGENT_DOWNLOAD_STATE_IN_PROGRESS,
  kPaused = TANGENT_DOWNLOAD_STATE_PAUSED,
  kComplete = TANGENT_DOWNLOAD_STATE_COMPLETE,
  kCancelled = TANGENT_DOWNLOAD_STATE_CANCELLED,
  kInterrupted = TANGENT_DOWNLOAD_STATE_INTERRUPTED,
  kHeld = TANGENT_DOWNLOAD_STATE_HELD,
};

// GpuiDownloadRowInfo::actions bits (TANGENT_DOWNLOAD_ACTION_*): the
// downloads_command values the controller accepts for the row right now.
inline constexpr uint8_t kGpuiDownloadActionPause =
    TANGENT_DOWNLOAD_ACTION_PAUSE;
inline constexpr uint8_t kGpuiDownloadActionResume =
    TANGENT_DOWNLOAD_ACTION_RESUME;
inline constexpr uint8_t kGpuiDownloadActionCancel =
    TANGENT_DOWNLOAD_ACTION_CANCEL;
inline constexpr uint8_t kGpuiDownloadActionRetry =
    TANGENT_DOWNLOAD_ACTION_RETRY;

// One download, for both download pushes: a Downloads library row (searchable,
// date-grouped list) and an entry of the in-flight set the Library leads with.
// C++-owned strings, marshalled to TangentDownloadRowInfo in the .mm. `kind` is
// the human display label ("Zip Archive"); `host` is the origin host
// ("example.com"); `path` is the on-disk target the row's picture is made from;
// `id` is the DownloadItem::GetId() echoed back on downloads_open /
// downloads_remove / downloads_command.
struct GpuiDownloadRowInfo {
  std::string filename;
  std::string kind;
  std::string host;
  std::string path;
  int64_t time_unix_sec = 0;  // download start, seconds since the Unix epoch
  uint32_t id = 0;
  // The file's picture or icon as PNG bytes (TangentFilePictures, kRow);
  // empty until it is made, and the row shows its kind's badge.
  std::vector<uint8_t> icon_png;
  int64_t received_bytes = 0;
  int64_t total_bytes = 0;  // <= 0 when unknown
  GpuiDownloadState state = GpuiDownloadState::kInProgress;
  uint8_t actions = 0;  // kGpuiDownloadAction* bits
};

// An image file's picture for its tile in Library > Media (`id` as above).
struct GpuiMediaPicture {
  uint32_t id = 0;
  std::vector<uint8_t> png;
};

// One owned surface for the window projection (TangentSurfacesController),
// marshalled to TangentSurfaceInfo in SetSurfacesGpuiMac.
// One owned-surface row (TangentSurfaceInfo): one shape for every kind; the
// header documents how each kind reads the generic fields.
// The constants below are named views of tangent_gpui.h's defines.
enum class GpuiSurfaceKind : uint32_t {
  kPermission = TANGENT_SURFACE_KIND_PERMISSION,
  kExtensionInstall = TANGENT_SURFACE_KIND_EXTENSION_INSTALL,
  kFedCm = TANGENT_SURFACE_KIND_FEDCM,
  kDeviceChooser = TANGENT_SURFACE_KIND_DEVICE_CHOOSER,
  kHttpAuth = TANGENT_SURFACE_KIND_HTTP_AUTH,
  kDownloadWarning = TANGENT_SURFACE_KIND_DOWNLOAD_WARNING,
  kInfoBar = TANGENT_SURFACE_KIND_INFOBAR,
  kFind = TANGENT_SURFACE_KIND_FIND,
  kAddressSave = TANGENT_SURFACE_KIND_ADDRESS_SAVE,
  kPasswordSave = TANGENT_SURFACE_KIND_PASSWORD_SAVE,
  kSadTab = TANGENT_SURFACE_KIND_SAD_TAB,
  kContentChip = TANGENT_SURFACE_KIND_CONTENT_CHIP,
};
// GpuiSurfaceInfo::pane (TANGENT_SURFACE_PANE_*).
inline constexpr uint32_t kGpuiSurfacePaneLeading = TANGENT_SURFACE_PANE_LEADING;
inline constexpr uint32_t kGpuiSurfacePaneTrailing = TANGENT_SURFACE_PANE_TRAILING;
inline constexpr uint32_t kGpuiSurfacePanePeek = TANGENT_SURFACE_PANE_PEEK;
// GpuiSurfaceItem::kind (TANGENT_SURFACE_ITEM_*).
inline constexpr uint32_t kGpuiSurfaceItemExtensionPermission = TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION;
inline constexpr uint32_t kGpuiSurfaceItemExtensionPermissionDetail = TANGENT_SURFACE_ITEM_EXTENSION_PERMISSION_DETAIL;
inline constexpr uint32_t kGpuiSurfaceItemChooserOption = TANGENT_SURFACE_ITEM_CHOOSER_OPTION;
inline constexpr uint32_t kGpuiSurfaceItemChooserEmptyText = TANGENT_SURFACE_ITEM_CHOOSER_EMPTY_TEXT;
inline constexpr uint32_t kGpuiSurfaceItemChooserAdapterMessage = TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_MESSAGE;
inline constexpr uint32_t kGpuiSurfaceItemChooserAdapterLink = TANGENT_SURFACE_ITEM_CHOOSER_ADAPTER_LINK;
inline constexpr uint32_t kGpuiSurfaceItemAuthSavedCredential = TANGENT_SURFACE_ITEM_AUTH_SAVED_CREDENTIAL;
inline constexpr uint32_t kGpuiSurfaceItemDownloadSummary = TANGENT_SURFACE_ITEM_DOWNLOAD_SUMMARY;
inline constexpr uint32_t kGpuiSurfaceItemDownloadDetail = TANGENT_SURFACE_ITEM_DOWNLOAD_DETAIL;
inline constexpr uint32_t kGpuiSurfaceItemDownloadAction = TANGENT_SURFACE_ITEM_DOWNLOAD_ACTION;
inline constexpr uint32_t kGpuiSurfaceItemInfoBarMessage = TANGENT_SURFACE_ITEM_INFOBAR_MESSAGE;
inline constexpr uint32_t kGpuiSurfaceItemInfoBarLink = TANGENT_SURFACE_ITEM_INFOBAR_LINK;
inline constexpr uint32_t kGpuiSurfaceItemFindText = TANGENT_SURFACE_ITEM_FIND_TEXT;
inline constexpr uint32_t kGpuiSurfaceItemFindFocus = TANGENT_SURFACE_ITEM_FIND_FOCUS;
inline constexpr uint32_t kGpuiSurfaceItemFindMatches = TANGENT_SURFACE_ITEM_FIND_MATCHES;
inline constexpr uint32_t kGpuiSurfaceItemFindActive = TANGENT_SURFACE_ITEM_FIND_ACTIVE;
inline constexpr uint32_t kGpuiSurfaceItemPasswordUsername = TANGENT_SURFACE_ITEM_PASSWORD_USERNAME;
inline constexpr uint32_t kGpuiSurfaceItemPasswordAction = TANGENT_SURFACE_ITEM_PASSWORD_ACTION;
inline constexpr uint32_t kGpuiSurfaceItemSadTabMessage = TANGENT_SURFACE_ITEM_SAD_TAB_MESSAGE;
inline constexpr uint32_t kGpuiSurfaceItemSadTabSubMessage = TANGENT_SURFACE_ITEM_SAD_TAB_SUB_MESSAGE;
inline constexpr uint32_t kGpuiSurfaceItemSadTabErrorCode = TANGENT_SURFACE_ITEM_SAD_TAB_ERROR_CODE;
inline constexpr uint32_t kGpuiSurfaceItemSadTabLink = TANGENT_SURFACE_ITEM_SAD_TAB_LINK;
inline constexpr uint32_t kGpuiSurfaceItemChipTooltip = TANGENT_SURFACE_ITEM_CHIP_TOOLTIP;
inline constexpr uint32_t kGpuiSurfaceItemChipMessage = TANGENT_SURFACE_ITEM_CHIP_MESSAGE;
inline constexpr uint32_t kGpuiSurfaceItemChipEntry = TANGENT_SURFACE_ITEM_CHIP_ENTRY;
inline constexpr uint32_t kGpuiSurfaceItemChipManage = TANGENT_SURFACE_ITEM_CHIP_MANAGE;
inline constexpr uint32_t kGpuiSurfaceItemChipDone = TANGENT_SURFACE_ITEM_CHIP_DONE;
inline constexpr uint32_t kGpuiSurfaceItemSignInAccount = TANGENT_SURFACE_ITEM_SIGN_IN_ACCOUNT;
inline constexpr uint32_t kGpuiSurfaceItemSignInAddress = TANGENT_SURFACE_ITEM_SIGN_IN_ADDRESS;
inline constexpr uint32_t kGpuiSurfaceItemSignInAt = TANGENT_SURFACE_ITEM_SIGN_IN_AT;
inline constexpr uint32_t kGpuiSurfaceItemSignInShares = TANGENT_SURFACE_ITEM_SIGN_IN_SHARES;
inline constexpr uint32_t kGpuiSurfaceItemSignInPrivacy = TANGENT_SURFACE_ITEM_SIGN_IN_PRIVACY;
inline constexpr uint32_t kGpuiSurfaceItemSignInTerms = TANGENT_SURFACE_ITEM_SIGN_IN_TERMS;
inline constexpr uint32_t kGpuiSurfaceItemSignInContinue = TANGENT_SURFACE_ITEM_SIGN_IN_CONTINUE;
inline constexpr uint32_t kGpuiSurfaceItemSignInOther = TANGENT_SURFACE_ITEM_SIGN_IN_OTHER;
inline constexpr uint32_t kGpuiSurfaceItemSignInLogin = TANGENT_SURFACE_ITEM_SIGN_IN_LOGIN;
inline constexpr uint32_t kGpuiSurfaceItemSignInDetails = TANGENT_SURFACE_ITEM_SIGN_IN_DETAILS;
inline constexpr uint32_t kGpuiSurfaceItemSignInProvider = TANGENT_SURFACE_ITEM_SIGN_IN_PROVIDER;
inline constexpr uint32_t kGpuiSurfaceItemLastUsed = TANGENT_SURFACE_ITEM_FLAG_LAST_USED;
inline constexpr uint32_t kGpuiSurfaceSignInContextShift = TANGENT_SURFACE_SIGN_IN_CONTEXT_SHIFT;
// GpuiSurfaceItem::flags (TANGENT_SURFACE_ITEM_FLAG_* / _SIGNAL_SHIFT).
inline constexpr uint32_t kGpuiSurfaceItemConnected = TANGENT_SURFACE_ITEM_FLAG_CONNECTED;
inline constexpr uint32_t kGpuiSurfaceItemPaired = TANGENT_SURFACE_ITEM_FLAG_PAIRED;
inline constexpr uint32_t kGpuiSurfaceItemProminent = TANGENT_SURFACE_ITEM_FLAG_PROMINENT;
inline constexpr uint32_t kGpuiSurfaceItemSignalShift = TANGENT_SURFACE_ITEM_SIGNAL_SHIFT;
// GpuiSurfaceInfo::flags for kPermission (TANGENT_SURFACE_FLAG_PERMISSION_*).
inline constexpr uint32_t kGpuiSurfaceExtensionInstalling = TANGENT_SURFACE_FLAG_EXTENSION_INSTALLING;
inline constexpr uint32_t kGpuiSurfaceExtensionInstalled = TANGENT_SURFACE_FLAG_EXTENSION_INSTALLED;
inline constexpr uint32_t kGpuiSurfaceExtensionFailed = TANGENT_SURFACE_FLAG_EXTENSION_FAILED;
inline constexpr uint32_t kGpuiSurfacePermissionAllowOnce = TANGENT_SURFACE_FLAG_PERMISSION_ALLOW_ONCE;
inline constexpr uint32_t kGpuiSurfacePermissionQuiet = TANGENT_SURFACE_FLAG_PERMISSION_QUIET;
// GpuiSurfaceInfo::flags for kDeviceChooser (TANGENT_SURFACE_FLAG_CHOOSER_*).
inline constexpr uint32_t kGpuiSurfaceChooserMultiple = TANGENT_SURFACE_FLAG_CHOOSER_MULTIPLE;
inline constexpr uint32_t kGpuiSurfaceChooserChoosable = TANGENT_SURFACE_FLAG_CHOOSER_CHOOSABLE;
inline constexpr uint32_t kGpuiSurfaceChooserOkWithoutChoice = TANGENT_SURFACE_FLAG_CHOOSER_OK_WITHOUT_CHOICE;
inline constexpr uint32_t kGpuiSurfaceChooserRescan = TANGENT_SURFACE_FLAG_CHOOSER_RESCAN;
inline constexpr uint32_t kGpuiSurfaceChooserSearching = TANGENT_SURFACE_FLAG_CHOOSER_SEARCHING;
inline constexpr uint32_t kGpuiSurfaceChooserAdapterOff = TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_OFF;
inline constexpr uint32_t kGpuiSurfaceChooserAdapterUnauthorized = TANGENT_SURFACE_FLAG_CHOOSER_ADAPTER_UNAUTHORIZED;
// GpuiSurfaceInfo::flags for kHttpAuth (TANGENT_SURFACE_FLAG_AUTH_*).
inline constexpr uint32_t kGpuiSurfaceAuthProxy = TANGENT_SURFACE_FLAG_AUTH_PROXY;
inline constexpr uint32_t kGpuiSurfaceAuthNotPrivate = TANGENT_SURFACE_FLAG_AUTH_NOT_PRIVATE;
// GpuiSurfaceInfo::flags for kInfoBar (TANGENT_SURFACE_FLAG_INFOBAR_*).
inline constexpr uint32_t kGpuiSurfaceInfoBarCloseable = TANGENT_SURFACE_FLAG_INFOBAR_CLOSEABLE;
// GpuiSurfaceInfo::flags for kContentChip (TANGENT_SURFACE_FLAG_CHIP_*).
inline constexpr uint32_t kGpuiSurfaceChipModifiable = TANGENT_SURFACE_FLAG_CHIP_MODIFIABLE;
inline constexpr uint32_t kGpuiSurfaceChipOpen = TANGENT_SURFACE_FLAG_CHIP_OPEN;
inline constexpr uint32_t kGpuiSurfaceChipAllowSelected = TANGENT_SURFACE_FLAG_CHIP_ALLOW_SELECTED;
// GpuiSurfaceInfo::flags for kFind (TANGENT_SURFACE_FLAG_FIND_*).
inline constexpr uint32_t kGpuiSurfaceFindFinal = TANGENT_SURFACE_FLAG_FIND_FINAL;
struct GpuiSurfaceItem {
  uint32_t kind = 0;
  uint32_t flags = 0;
  uint64_t key = 0;  // 0 = not choosable
  std::string text;
  std::vector<uint8_t> png = {};
};
struct GpuiSurfaceInfo {
  GpuiSurfaceInfo();
  GpuiSurfaceInfo(GpuiSurfaceInfo&&);
  GpuiSurfaceInfo& operator=(GpuiSurfaceInfo&&);
  ~GpuiSurfaceInfo();

  uint64_t id = 0;
  uint32_t pane = 0;
  GpuiSurfaceKind kind = GpuiSurfaceKind::kPermission;
  uint32_t flags = 0;  // TANGENT_SURFACE_FLAG_* for `kind`
  std::string origin;
  std::string secondary_origin;
  std::string title;
  std::string primary_label;
  std::string secondary_label;
  std::vector<GpuiSurfaceItem> items;
  std::vector<uint8_t> icon_png;
};

// Global state push (fans out to every window): the space list only.
void SetSpacesGpuiMac(const std::vector<GpuiSpaceInfo>& spaces);

// Per-window state pushes. Tabs/saved/active-space are per-window because
// windows can host different profiles.
void SetTabsGpuiMac(uintptr_t handle, const std::vector<GpuiTabInfo>& tabs);
void SetSavedTabsGpuiMac(uintptr_t handle,
                         const std::vector<GpuiSavedTabInfo>& tabs);
void SetPeekGpuiMac(uintptr_t handle,
                    const std::optional<GpuiPeekInfo>& peek);
// Push this window's extension toolbar actions (keyed to the active tab's
// per-tab badge/popup state). Mirrors SetSavedTabsGpuiMac.
void SetExtensionActionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiExtensionActionInfo>& actions);
// Push this window's full installed extensions catalog & Developer Mode state
// for the displayed space's profile (powering tangent://extensions).
void SetInstalledExtensionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiInstalledExtensionInfo>& extensions,
    bool developer_mode);
// Push this window's active-profile Chromium settings snapshot as UTF-8 JSON
// (powering tangent://settings).
void SetBackHistoryGpuiMac(uintptr_t handle, int request, const std::string& rows);
void SetSavedDataGpuiMac(uintptr_t handle, const std::string& json,
                         const std::vector<uint8_t>& image);
void SetBrowserSettingsJsonGpuiMac(uintptr_t handle, const std::string& json);
// Present a native macOS folder picker sheet to select an unpacked extension
// directory, invoking `callback` on the UI thread with the selected path.
void PickUnpackedExtensionDirGpuiMac(
    uintptr_t handle,
    base::OnceCallback<void(base::FilePath)> callback);
// Push this window's profile reading list (Chromium ReadingListModel) to GPUI.
// Strings and rows are copied synchronously by Rust.
void SetReadingListGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiReadingListEntryInfo>& entries);
void SetActiveSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id);
// One-way: commits a window created sealed (an off-the-record viewport) to
// its ephemeral space. Nothing unseals a window.
void WindowSealToSpaceGpuiMac(uintptr_t handle, const uint8_t* space_id);
void WindowSetSpaceSelectionRequestResultGpuiMac(
    uintptr_t handle,
    const std::string& space_id,
    SpaceSelectionRequestOutcome outcome);
void SetNavStateGpuiMac(uintptr_t handle,
                        bool can_go_back,
                        bool can_go_forward);
// Loading state of the WebContents this viewport actually displays, plus the
// primary-main-frame navigation cause for a load start.
void WindowSetDisplayedLoadingGpuiMac(uintptr_t handle,
                                      bool loading,
                                      bool is_reload);
// Project the translation of the same page that receives page commands.
void SetTranslationGpuiMac(uintptr_t handle,
                           content::WebContents* page,
                           bool on_peek);
// Per-site zoom indicator: the zoom percent of the page this viewport shows
// (100 = no indicator), and whether that page is the attached Peek's (its
// indicator is the Peek bar's). GPUI shows a small pill when percent != 100.
void SetZoomGpuiMac(uintptr_t handle, int percent, bool on_peek);
// Which engine shows the page this window displays.
void WindowSetPageEngineGpuiMac(uintptr_t handle, webkit::PageEngine engine);
// Replace ONE window's site-menu facts (copied synchronously by Rust).
void SetSiteControlsGpuiMac(uintptr_t handle, const GpuiSiteControls& controls);
// The window's site-controls session ended (a NULL push).
void EndSiteControlsGpuiMac(uintptr_t handle);
// Runs with the window handle and the facts after each site-controls push.
void SetSiteControlsPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const GpuiSiteControls&)>
        callback);
// Runs with the window handle, percent and `on_peek` after each zoom push.
void SetZoomPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback);
// Local hour (0–23) for the empty-state greeting; 255 leaves the fallback.
namespace updater {
struct Notice;
}
void SetUpdateNoticeGpuiMac(uintptr_t handle, const updater::Notice& notice);
void SetLocalHourGpuiMac(uintptr_t handle, uint8_t hour);
// Page theme color (0xRRGGBBAA; 0 alpha = none) tinting the URL strip.
void WindowSetUrlBarColorGpuiMac(uintptr_t handle, uint32_t rgba);
// Logical points; the UI keeps it within what a drag allows.
void WindowSetSidebarWidthGpuiMac(uintptr_t handle, double width);
// HTML5 fullscreen: GPUI hides all chrome and the content fills the window.
void WindowSetFullscreenGpuiMac(uintptr_t handle, bool fullscreen);
void WindowSetMediaGpuiMac(uintptr_t handle,
                           const std::array<uint8_t, 16>* tab_id,
                           const std::string& profile_key,
                           const std::string& title,
                           bool playing,
                           bool can_previous,
                           bool can_next,
                           const std::vector<uint8_t>& artwork_png,
                           bool can_mute,
                           bool player_muted);
void WindowSetMediaPositionGpuiMac(uintptr_t handle,
                                   uint64_t duration_ms,
                                   uint64_t position_ms,
                                   double playback_rate);
void WindowSetActiveTabGpuiMac(uintptr_t handle,
                               const uint8_t* tab_id,
                               const std::string& profile_key);
// The page this window's top bar names: its visible URL and the
// security_state::SecurityLevel Chromium reports for that same entry. One call
// carries both so GPUI can never pair a URL with another page's level.
void WindowSetPageGpuiMac(uintptr_t handle,
                          const std::string& url,
                          uint8_t security_level);
// Start the GPUI inline rename editor for the given space (host-driven; GPUI
// replies with space_renamed on commit).
void BeginSpaceRenameGpuiMac(uintptr_t handle, const std::string& space_id);
void WindowSetSpaceDraftResultGpuiMac(uintptr_t handle,
                                      uint64_t generation,
                                      const std::string* error);
void WindowOpenProfileCreationGpuiMac(uintptr_t handle,
                                      const std::string& space_id);
void WindowSetProfileCreationResultGpuiMac(
    uintptr_t handle,
    uint64_t generation,
    const std::string* profile_key,
    const std::string* profile_name,
    const std::string* error);
// Start the GPUI inline rename editor for the given tab (host-driven; GPUI
// replies with tab_renamed on commit).
void BeginTabRenameGpuiMac(uintptr_t handle,
                           const std::string& tab_id,
                           const std::string& profile_key);
// Start the GPUI inline rename editor for the given saved FOLDER (host-driven,
// right after a "New Folder" create; GPUI replies with saved_folder_renamed
// on commit).
void BeginSavedFolderRenameGpuiMac(uintptr_t handle,
                                   const std::string& folder_id,
                                   const std::string& profile_key,
                                   const std::string& space_id);
// Start the same inline editor for an exact saved URL row.
void BeginSavedTabRenameGpuiMac(uintptr_t handle,
                                const std::string& saved_id,
                                const std::string& profile_key,
                                const std::string& space_id);
void WindowOpenPaletteGpuiMac(uintptr_t handle, int mode);
// Views focus moved onto (`held`) or off the window's TangentChromePane;
// GPUI enters or leaves its controls.
void WindowSetChromeKeyboardGpuiMac(uintptr_t handle, bool held);
// The same for a page GPUI draws, which TangentPagePane holds the keyboard for.
void WindowSetPageKeyboardGpuiMac(uintptr_t handle, bool held);
// The GPUI host NSView as Chromium's accessibility tree reaches it, with
// `parent` (the views node above TangentChromePane) as its accessibility
// parent. Null for a null handle.
gfx::NativeViewAccessible AttachGpuiAccessibilityMac(
    uintptr_t handle,
    gfx::NativeViewAccessible parent);
// Runs `command_id` in this window if Rust's command table claims it (Cmd+S,
// Cmd+Y, Ctrl+Tab, Cmd/Ctrl+1..9, ...). False keeps Chromium's behaviour for
// the id.
bool WindowRunCommandGpuiMac(uintptr_t handle, int command_id);
// What `command_id` would do in this window now: TANGENT_COMMAND_STATE_*.
int WindowCommandStateGpuiMac(uintptr_t handle, int command_id);
// Installs the command table's key equivalents and menu items into the main
// menu, once per process. Retried by each new window until the bridge is
// loaded and the main menu exists.
void InstallCommandBindingsMac();
// The open extension popup's page size; empty once it closed by itself, or
// when the click opened none.
void WindowSetExtensionPopupGpuiMac(uintptr_t handle, const gfx::Size& size);
void WindowSetExtensionSidePanelGpuiMac(uintptr_t handle,
                                        const std::string& extension_id,
                                        const std::string& title,
                                        const std::vector<uint8_t>& icon_png,
                                        float width);
void BeginSpaceIconPickerGpuiMac(uintptr_t handle, const std::string& space_id);
void BeginSavedFolderIconPickerGpuiMac(uintptr_t handle,
                                       const std::string& folder_id,
                                       const std::string& profile_key,
                                       const std::string& space_id);
// The user chose to delete a saved folder and its contents: GPUI asks in
// Tangent's own alert and answers saved_folder_delete_confirmed.
void ConfirmSavedFolderDeleteGpuiMac(uintptr_t handle,
                                     const std::string& folder_id,
                                     const std::string& profile_key,
                                     const std::string& space_id);
// ConfirmGpuiMac's questions (TANGENT_CONFIRM_*).
enum class GpuiConfirm : uint32_t {
  kRemoveExtension = TANGENT_CONFIRM_REMOVE_EXTENSION,     // words: the extension, then the one that asked
  kReloadForExtensions = TANGENT_CONFIRM_RELOAD_FOR_EXTENSIONS,  // words: the extensions the reload lets run
  kCloseWithDownloads = TANGENT_CONFIRM_CLOSE_WITH_DOWNLOADS,   // count: the downloads closing cancels
  // A page's dialogs. words: the frame's title, the message, then (a prompt)
  // the field's starting text.
  kPageAlert = TANGENT_CONFIRM_PAGE_ALERT,
  kPageConfirm = TANGENT_CONFIRM_PAGE_CONFIRM,
  kPagePrompt = TANGENT_CONFIRM_PAGE_PROMPT,
  kDeleteSpace = TANGENT_CONFIRM_DELETE_SPACE,  // words: the space another device deleted; count: its tabs open here
};
// TANGENT_CONFIRM_FLAG_REPORT: the Chrome Web Store can take a report.
inline constexpr uint32_t kGpuiConfirmFlagReport = TANGENT_CONFIRM_FLAG_REPORT;
// Chromium asks the user `question` in this window: GPUI asks in Tangent's
// own alert and answers confirm_answered with `id`. False when nothing was
// presented.
bool ConfirmGpuiMac(uintptr_t handle,
                    uint32_t id,
                    GpuiConfirm question,
                    const std::vector<std::string>& words,
                    uint32_t count,
                    uint32_t flags);
// Takes question `id`'s sheet down unanswered.
void WithdrawConfirmGpuiMac(uint32_t id);
void OpenThemePickerGpuiMac(uintptr_t handle, const std::string& space_id);
// Push the omnibox autocomplete rows for the open palette (empty clears them).
// `generation` echoes the palette_query the suggestions answer; GPUI drops a
// push for any other generation.
void SetPaletteSuggestionsGpuiMac(
    uintptr_t handle,
    const std::vector<GpuiPaletteSuggestion>& suggestions,
    uint64_t generation);
// Push the History browse panel's result set (newest-first, already deduped
// per (url, day) and capped) plus the local-time scalars GPUI needs for day
// bucketing: `local_midnight_unix_sec` (start of today, local). Mirrors
// SetReadingListGpuiMac but carries a trailing scalar.
// `generation` echoes the history_query answered (see
// SetPaletteSuggestionsGpuiMac). `has_more` is whether the pager holds an
// older page for this query, and `archive_unreadable` whether the list of
// archived tabs can't be read.
void SetHistoryGpuiMac(uintptr_t handle,
                       const std::vector<GpuiHistoryEntryInfo>& entries,
                       int64_t local_midnight_unix_sec,
                       uint64_t generation,
                       bool has_more,
                       bool archive_unreadable);
// Push the Downloads library panel's row set (newest-first, already filtered by
// the panel's search text, as many pages as the panel asked for). `total` is
// how many downloads match the query. The panel buckets relative to now from
// each row's time_unix_sec.
void SetDownloadsListGpuiMac(uintptr_t handle,
                             const std::vector<GpuiDownloadRowInfo>& rows,
                             size_t total);
// Add or replace the pictures of these Media tiles, which the window asked for
// (downloads_pictures). None at all: forget every one, and ask again.
void SetMediaPicturesGpuiMac(uintptr_t handle,
                             const std::vector<GpuiMediaPicture>& pictures);
// One line under the window's top bar, until it is pressed. Empty takes it
// back.
void SetNoticeGpuiMac(uintptr_t handle, const std::string& text);
// The tray is unfiltered and stays current while the Library is closed.
void SetRecentDownloadsGpuiMac(uintptr_t handle,
                               const std::vector<GpuiDownloadRowInfo>& rows,
                               uint32_t completed_id);
// Push every in-flight (in-progress or paused) download of the window's
// profile, newest first, unfiltered.
void SetActiveDownloadsGpuiMac(uintptr_t handle,
                               const std::vector<GpuiDownloadRowInfo>& rows);
// Browser-test receipts for the two download pushes above.
void SetDownloadsListPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiDownloadRowInfo>&,
                                 size_t total)> callback);
void SetActiveDownloadsPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiDownloadRowInfo>&)>
        callback);

// Push the window's live surfaces (TangentSurfacesController::Refresh).
void SetSurfacesGpuiMac(uintptr_t handle,
                        const std::vector<GpuiSurfaceInfo>& surfaces);
// Runs with the window handle and the rows after each surfaces push.
void SetSurfacesPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t,
                                 const std::vector<GpuiSurfaceInfo>&)>
        callback);

struct ClipboardImageData {
  std::vector<uint8_t> bytes;
  std::string content_type;
  gfx::Size original_size;
  gfx::Size downscaled_size;
};

// Places (or hides, when `clip_bounds` is empty) the extension side panel's
// native AppKit clip layer directly below the GPUI overlay view so it glides
// in/out at 120fps in the same Core Animation transaction as the header bar
// and `SetIslandClipGpuiMac`, while keeping `page_view` at `content_width`.
void PlaceExtensionSidePanelLayerGpuiMac(uintptr_t handle,
                                         views::Widget* widget,
                                         gfx::NativeView page_view,
                                         const gfx::Rect& clip_bounds,
                                         int content_width,
                                         float corner_radius);
void RemoveExtensionSidePanelLayerGpuiMac(uintptr_t handle);

// Reads an image from the macOS general pasteboard (a single copied image file
// URL or direct image data), downscales to at most 1000px on the longest edge,
// and encodes as JPEG (opaque) or PNG (transparent).
bool ReadClipboardImageMac(ClipboardImageData* out);
}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_MAC_H_
