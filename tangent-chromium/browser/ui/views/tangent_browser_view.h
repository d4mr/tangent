// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_

#include <array>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <variant>
#include <vector>

#include "base/callback_list.h"
#include "base/functional/callback_forward.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "base/values.h"
#include "ui/display/display.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "components/zoom/zoom_observer.h"
#include "tangent/browser/ui/views/tangent_frame_clock_policy.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/surfaces/tangent_extension_popup.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/ui/views/space_selection_request_receipt.h"
#include "tangent/browser/ui/views/tangent_gpui_event_router.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/gfx/geometry/rect.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect_f.h"

#include <IOSurface/IOSurfaceRef.h>

#include "base/apple/scoped_cftyperef.h"

class Browser;
class BrowserWindowInterface;
class GURL;
class Profile;
class ReadingListModel;

namespace content {
class WebContents;
}

namespace extensions {
class ExtensionHost;
}

namespace views {
class MenuRunner;
class View;
}  // namespace views

namespace tangent {

namespace workspace {
struct PeekCommandTarget;
enum class RefreshOutcome;
enum class SelectionOutcome;
enum class TabSelectionOutcome;
enum class SplitSide : uint8_t;
enum class SplitLayout : uint8_t;
}  // namespace workspace

enum class ProfileDeletionRefusal : uint8_t;
struct ExtensionRefusalFact;
struct GpuiPageLayout;
struct GpuiSiteControls;
class TangentBrowserViewLayout;
class TangentChromePane;
class TangentPagePane;
class TangentSecantTextInput;
class TangentDownloadsController;
class TangentSurfacesController;
class TangentSiteControls;
class TangentDevToolsDockPresenter;
class TangentContextMenus;
class TangentTabsProjection;
class TangentPeekPresentation;
class TangentExtensionsController;
class TangentSavedTabsController;
class TangentFrameClock;
class TangentFrameMonitor;
class TangentFaviconController;
class TangentHistoryController;
class TangentMediaController;
class TangentTestInput;
class TangentPaletteAutocompleteController;
class TangentSavedDataController;
class TangentSettingsController;
class PeekOverlayPresenter;
class TangentPeekScrimView;
class TransplantController;
class ReadingListBridge;
class TangentContentFrameCapturer;

// Extends BrowserView with GPUI browser chrome.
//
// - Inherits all BrowserView functionality (plumbing, observers, features),
//   which keeps the full BrowserWindow interface implemented: extensions,
//   DevTools, downloads and permissions keep working.
// - GPUI renders the frame (sidebar, URL bar, edges) into an NSView placed at
//   the BACK of the window's view hierarchy; Chrome's compositor content
//   shows above it through transparency flipped in AddedToWidget.
// - Chromium drives GPUI over FFI: frame ticks, forwarded mouse events for
//   the non-content regions, key events while the palette is open, resizes
//   and scale changes.
// - Each viewport receives the tabs permitted by its profile scope and tells
//   GPUI which one it is viewing. Durable viewports span loaded durable
//   profiles; sealed viewports receive only their ephemeral host.
class TangentBrowserView : public BrowserView,
                           public GpuiEventSink,
                           public zoom::ZoomObserver {
  METADATA_HEADER(TangentBrowserView, BrowserView)

 public:
  explicit TangentBrowserView(BrowserWindowInterface* browser);
  TangentBrowserView(const TangentBrowserView&) = delete;
  TangentBrowserView& operator=(const TangentBrowserView&) = delete;
  ~TangentBrowserView() override;

  views::View* gpui_host() { return gpui_host_; }
  views::View* chrome_pane();

  // The per-viewport native-attachment controller. The workspace service's
  // presentation backend drives it for every checked attach/detach; the view
  // itself never re-parents contents outside that seam. The layout positions
  // its pane NativeViewHosts (one for Single, two for a Split) at the GPUI
  // island rect. See tangent_content_transplant.
  TransplantController* transplant_controller() {
    return transplant_controller_.get();
  }
  // A WebKit page's facts changed (TangentContentEngine's projection).
  void OnContentEngineFactsChanged(content::WebContents* contents);
  // A WebKit tab's row changed, displayed or not: every window's strip follows.
  static void SyncTabsAfterContentEngineChange();
  // A WebKit page asked for a new window, which opens as a normal tab.
  void OpenContentEngineUrl(const GURL& url);
  TangentDevToolsDockPresenter* devtools_dock_presenter() {
    return devtools_dock_presenter_.get();
  }
  const TangentDevToolsDockPresenter* devtools_dock_presenter() const {
    return devtools_dock_presenter_.get();
  }
  // This window's DevTools dock side ("right", "bottom", "left" or
  // "undocked"), read from GPUI's fact; nullopt without a GPUI window. Every
  // DevTools frontend the window presents shows this side.
  std::optional<std::string_view> devtools_dock_side() const;
  // A side chosen by a frontend this window presents: the split gateway's
  // Side entry, as the divider's menu enters it. An unknown name is refused.
  void ChooseDevToolsDockSide(std::string_view side);
  // The native Peek scrim (sandwich compositing): a solid-colour layer the
  // layout lays at the island content rect, ordered between the island
  // content views and the Peek page host. Null until AddedToWidget.
  TangentPeekScrimView* peek_scrim() { return peek_scrim_; }
  const TangentPeekScrimView* peek_scrim() const { return peek_scrim_; }
  // The opaque BLACK plate directly under the Peek page host (same bounds,
  // corners, transform and clip — PeekOverlayPresenter::ApplyPresentation):
  // whatever the renderer has not painted yet reads black, never the dimmed
  // anchor through a transparent surface (docs/peek.md, "Presentation"). Visible
  // only while a Peek page is attached.
  // Re-assert the island's child z-order: [island content views] < Peek
  // scrim < Peek page host, preserving the relative order of everything
  // else (the dock presenter's inspected/devtools stacking in particular).
  // Single recompute point, same rationale as
  // TangentPeekPresentation::UpdateInputClaim: called from the layout and by
  // PeekOverlayPresenter on attach/detach.
  void EnsureIslandLayerOrder();

  // Stable process-lifetime identity of this physical viewport (empty for
  // internal space-host Browsers).
  const std::string& viewport_id() const { return registration_.id(); }

  // Browser tests normally take AddedToWidget's caller-owned-Browser
  // early-out. The production-path integration harness calls this once to
  // execute the exact shared viewport registration/layout/transplant init.
  void InitializeWorkspaceViewportForTesting();
  TangentSavedDataController* SavedDataForTesting() {
    return saved_data_controller_.get();
  }

  // Production-path harness entries for the split lifecycle: the private
  // split handlers, exposed like InitializeWorkspaceViewportForTesting above
  // (the test classes live in anonymous namespaces, so friendship cannot name
  // them).
  void HandleSplitCreateForTesting(workspace::TabTarget target) {
    HandleSplitCreate(std::move(target));
  }
  void HandleSplitCloseForTesting(workspace::TabTarget target) {
    HandleSplitClose(std::move(target));
  }
  // The unhandled-key funnel (F12 / Cmd+Alt+I -> IDC_DEV_TOOLS*): synthetic
  // OS key events are interactive_ui_tests-only, so the dock harness drives
  // the production routing directly.
  bool HandleKeyboardEventForTesting(
      const input::NativeWebKeyboardEvent& event) {
    return HandleKeyboardEvent(event);
  }
  // Production saved-row activation (focus-or-materialize) for the restore
  // harness: lazily materializes the favorites host when Chromium's session
  // restore did not rematerialize it.
  // How many reload-classified load starts this view has reported to GPUI.
  // The reload glyph's turn is driven by that count and nothing else, so a
  // classification that stops arriving is invisible in every other signal --
  // loading still goes true, the pill still breathes, only the twirl quietly
  // never happens. Pinned by
  // `ReloadingTheDisplayedTabReportsAReloadClassifiedLoadStart`.
  uint64_t displayed_reload_starts_for_testing() const {
    return displayed_reload_starts_;
  }
  bool displayed_loading_for_testing() const { return last_loading_; }

  void HandleSavedTabActivatedForTesting(workspace::SavedTarget target);
  // Production tab-context command entries for the favorite-context browser
  // test. These set the same durable menu target and dispatch the same private
  // paths as SimpleMenuModel; opening a real native context menu would block
  // the non-interactive test launcher.
  void CopyTabContextLinkForTesting(workspace::TabTarget target);
  void CloseTabContextTargetForTesting(workspace::TabTarget target);
  std::u16string CustomTabTitleForTesting(workspace::TabTarget target);
  void BeginSavedRenameForTesting(workspace::SavedTarget target);
  void BeginSavedFolderIconPickerForTesting(workspace::SavedTarget target);
  // The saved-folder menu's "Delete folder and N items…".
  void DeleteSavedFolderWithContentsForTesting(workspace::SavedTarget target);

  // Called from the FFI callback with GPUI's page placement: the island
  // and each pane's page and docked DevTools (tangent-ui devtools_dock.rs).
  void SetGpuiPageLayout(const GpuiPageLayout& layout);
  const gfx::Rect& GetGpuiContentBounds() const { return gpui_content_bounds_; }
  // The Peek facts GPUI reports and the native effects they land on.
  TangentPeekPresentation& peek_presentation() { return *peek_presentation_; }
  const TangentPeekPresentation& peek_presentation() const {
    return *peek_presentation_;
  }

  // Called when GPUI sends an event (tab click, navigate, palette state).
  void OnGpuiEvent(const std::string& event_json);

  // The per-window tab, saved-row and Peek projections to GPUI.
  TangentTabsProjection& tabs_projection() { return *tabs_projection_; }
  TangentFaviconController* favicon_controller() {
    return favicon_controller_.get();
  }
  const TangentTabsProjection& tabs_projection() const {
    return *tabs_projection_;
  }
  // A Peek WebContents changed a page fact (loading, title, favicon, audio).
  // That fact reaches GPUI by two independent routes -- the attached viewport's
  // Peek snapshot and every copy of the anchor's favourite row badge -- so both
  // are dirtied here, through the SAME coalescing gate as every other
  // projection. A synchronous pass per callback would scale as events x windows
  // x saved rows.
  static void SyncPeekProjectionsToAllWindows();
  // The same pass, run immediately. Used by the commit-time publication,
  // where the revision barrier requires both Peek surfaces to describe the
  // committed revision before the reducer returns.
  static void SyncPeekProjectionsToAllWindowsNow();

  // BROWSER.spaces and BROWSER.profiles are process-global projections. Each
  // has one process gateway; window methods project only per-window state.
  static void SyncGlobalSpacesToGpui();
  static void SyncProfilesToGpui();
  // A profile deletion was cancelled with the profile and its spaces intact;
  // every window shows the notice.
  static void ReportProfileDeletionRefused(const std::string& profile_key,
                                           ProfileDeletionRefusal reason);
  // The workspace service could not establish the saved Spaces catalog:
  // every regular viewport that has finished starting shows Tangent's alert
  // (the rest show it as they finish).
  static void SurfaceCatalogAuthorityFailureInEveryWindow();
  // Tangent refused an extension call (ReportExtensionRefusal). GPUI decides
  // whether the user hears about it.
  static void ReportExtensionRefusal(ExtensionRefusalFact fact);
  void SyncSpaceWindowStateToGpui();
  std::vector<std::string> VisibleProfileKeysForTesting() const;
  // The profile this window's per-profile services are bound to (the reading
  // list stands in for the set rebound together in
  // RebindExtensionActionsToDisplayedProfile).
  const std::string& BoundProfileKeyForTesting() const {
    return reading_list_profile_key_;
  }
  static uint64_t profile_projection_revision_for_testing();
  void InvokeDraftProfileCreationCallbackForTesting(uint64_t sheet_generation,
                                                    uint64_t draft_generation,
                                                    Profile* profile,
                                                    bool close_before_callback);
  void OpenRebindProfileCreationForTesting(const std::string& space_id);
  bool ProfileCreationCallbackActiveForTesting() const {
    return active_profile_creation_generation_.has_value();
  }

  enum class CommittedSurface {
    kLanding,
    kContent,
    kRemoteActive,
    kAttachmentUnverified,
  };

  // Purely project THIS viewport's committed DisplayedPresentation plus its
  // checked native receipt; host occupancy is never an input.
  void UpdateSpaceEmptyState();
  // Records that ProjectionSink::Publish already ran the displayed-presentation
  // projections (empty state, tabs, extension actions) for this viewport so
  // OnPresentationRefreshed skips the duplicate pass when state changed.
  void NoteDisplayedPresentationProjected() {
    ++displayed_projection_generation_;
  }
  // Keep Chromium's views compositor layer hidden during a Space draft,
  // pending cross-space switch, or cold-tab/compositor transition so the
  // outgoing page never lingers over the incoming space's chrome.
  void SyncIslandCompositorVisibility();
  // Keep `ContentsWebView`'s opaque safety background off whenever the island
  // has an internal divider gap (split view or docked DevTools) so the frosted
  // space frame shows cleanly through the 8pt separator instead of Chromium's
  // flat dark grey default background.
  void SyncIslandGapBackground(bool has_gap);
  CommittedSurface ProjectCommittedSurfaceForTesting() const;

  // Project DisplayedPresentation::RemoteActive into the pure-GPUI overlay
  // (or clear it for every other presentation). Runs before empty-state
  // reconciliation so the detached island remains GPUI-owned.
  void SyncRemoteActiveOverlay();
  void RequestRemoteActiveSnapshot(const std::string& profile_key,
                                   const std::string& tab_id,
                                   bool is_favorite,
                                   uint64_t serial,
                                   int attempt);
  // Capture each open tab's page as a PNG for the Ctrl+Tab switcher's cards.
  // The switcher stays up while the captures land; late results from an
  // earlier open are dropped once the switcher reopened.
  void CaptureSwitcherTabPreviews();
  void CaptureSwitcherTabPreview(const std::string& profile_key,
                                 const std::string& tab_id,
                                 uint64_t serial,
                                 int attempt);

  // Push the displayed space profile's reading list (Chromium's per-profile
  // synced ReadingListModel) to GPUI, newest-first. Driven by the per-window
  // ReadingListBridge on model load and on every entry change.
  void SyncReadingListToGpui();

  // Rebinds every per-profile observation to the displayed space profile:
  // downloads, history, palette, extension keybindings, the reading list, and
  // the extension action strip's ToolbarActionsModel (no-op when already
  // observing it), then re-pushes the action strip. Runs in the workspace
  // projection sink's committed fan-out — including a cross-profile commit,
  // where the foreign profile may only just have loaded — so badge/install
  // updates keep flowing from the profile whose actions are shown. Same-profile
  // spaces resolve to the window's own profile: identical behavior to before.
  void RebindExtensionActionsToDisplayedProfile();

  // Push the EFFECTIVE active tab's current zoom percent to GPUI so the URL
  // strip can show a per-site zoom indicator when zoom != 100%. Also (re)binds
  // the zoom observer to that tab's ZoomController. Called at InitGpuiBridge
  // and on active-tab change (both via SyncTabsToGpui) and on OnZoomChanged.
  void SyncZoomToGpui();

  // Command-layer interception (called from BrowserCommandController via
  // tangent::MaybeHandleBrowserCommand — the single funnel for menu items,
  // shortcuts, and programmatic dispatch). Returns true when handled.
  bool HandleBrowserCommand(int command_id);

  // Whether Tangent's own commands (Rust's command table) can run from this
  // view: it, or the visible viewport it redirects an internal owner's
  // commands to, has a GPUI chrome. Chromium's controller supports and
  // enables Tangent's ids only where this holds.
  bool RunsTangentCommands();

  // Whether `command_id` would do something in this window now. Rust's
  // command table answers for its own; the rest need the page they act on
  // (tangent::CommandActs).
  bool CommandActs(int command_id);

  // Test-only: observes the type of every GPUI event a TangentBrowserView
  // dispatches to its handler, so a test can see a GPUI surface open.
  static void SetGpuiEventObserverForTesting(
      base::RepeatingCallback<void(std::string_view type)> observer);

  // Window-drag dead zones: HTCAPTION for points inside the GPUI-computed
  // zones, which BridgedContentView translates into a native AppKit window
  // drag (kDraggableBackground -> hitTest nil) — the PWA app-region: drag
  // mechanism. The NSView-side claim cannot work here: the views layer wins
  // the contentView hit test for the entire chrome region.
  int NonClientHitTest(const gfx::Point& point) override;

  TangentBrowserViewLayout* GetTangentLayout() { return tangent_layout_; }
  TangentExtensionsController* extensions_controller() const {
    return extensions_.get();
  }

  // RemoteActive overlay: GPUI owns the empty island after another viewport
  // takes this presentation's claim.
  bool ghost_active() const { return ghost_active_; }
  // True once the GPUI bridge for this window is live (a handle exists).
  // Gates the no-NTP empty-state keep-open so a bridgeless window still closes.
  bool has_gpui_bridge() const { return gpui_handle_ != 0; }
  TangentDownloadsController* downloads_controller_for_testing() {
    return downloads_controller_.get();
  }
  TangentFrameClock* frame_clock_for_testing() { return frame_clock_.get(); }
  bool has_site_controls_for_testing() const { return site_controls_ != nullptr; }
  uint64_t core_animation_flushes_for_testing() const {
    return core_animation_flushes_;
  }
  // Puts the window on or off screen as far as GPUI and the clock know. Real
  // occlusion notifications stop counting from the first call: browser tests
  // force those to "visible".
  void SetWindowVisibleForTesting(bool visible);
  // Opaque GPUI window handle for the *GpuiMac push wrappers; 0 until the
  // bridge is live. Exposed for the per-feature controllers this view owns
  // (downloads / history / palette / account), which push their own state.
  uintptr_t gpui_handle() const { return gpui_handle_; }
  // A native layer changed: the next frame commits it even if GPUI drew
  // nothing.
  void NoteCoreAnimationMutated() { core_animation_mutated_ = true; }
  bool is_sidebar_resizing() const { return sidebar_resizing_; }
  // The screen shows the pages where the layout last put them.
  void OnPlacedPagesShown();
  void ClearGhostMode();
  // Post-commit presentation focus gateway (called by PresentationBackend):
  // gives focus to the presented page unless chrome owns the keyboard or the
  // page is Secant-rendered.
  void FocusPresentedPage();

  // The WebContents whose URL bar / nav state this window reflects: the
  // transplanted foreign-profile tab when a cross-profile space is shown, else
  // GetActiveWebContents() (this window's own active tab).
  content::WebContents* EffectiveActiveWebContents();

  // The Peek attached in this viewport: WorkspaceState's Live Peek placed here,
  // resolved to its exact host incarnation and tab, and checked against the
  // native presenter showing exactly that page. Page commands act on its page;
  // Cmd-W dismisses and Cmd-O promotes it.
  struct AttachedPeek {
    workspace::PeekTarget target;
    raw_ptr<Browser> host = nullptr;
    raw_ptr<content::WebContents> contents = nullptr;
  };
  std::optional<AttachedPeek> AttachedPeekPage() const;
  // The TangentBrowserView of `browser`'s window, or null.
  static TangentBrowserView* ForBrowser(const BrowserWindowInterface* browser);
  // Link-to-split (split_link_routing.h): hands `url`, opened from `source`,
  // to the window that shows `source`, on a later task (a navigation or
  // menu callback never runs a workspace transaction inline). False when no
  // window shows it, so the caller's own path runs.
  static bool OpenLinkInSplitFrom(content::WebContents* source,
                                  const GURL& url);
  // The viewport that shows the Peek `peek_host` holds, attached, or null.
  // The placement comes from WorkspaceState (the Peek's binding, its record
  // and the display map), and the viewport must agree that this Browser
  // hosts the Peek it shows; a parked or stale Peek host has no viewport.
  static TangentBrowserView* ShowingPeekHost(Browser* peek_host);

  // Page chrome follows an attached Peek in the active pane, while tab
  // membership commands continue to use EffectiveActiveWebContents(). This
  // separation is what keeps Cmd-D/Cmd-W from admitting Peek into ordinary
  // saved/tab gateways.
  content::WebContents* EffectivePageWebContents();

  // Browser whose TabStripModel physically holds
  // EffectiveActiveWebContents() (the displayed context's contents_host):
  // the committed space host normally, the profile's favorites host while a
  // favorite is displayed; the space host for a displayed Landing/empty
  // space. Fails closed (nullptr) for a registered viewport with no
  // committed/agreeing presentation. BrowserCommandController uses it as
  // the generic command-routing target.
  Browser* EffectiveCommandBrowser();

  // Profile backing the space this viewport currently displays. Feature
  // controllers must use this instead of browser()->profile(); the viewport
  // Browser is only a physical window shell.
  Profile* DisplayedProfile();

  // Called by TransplantController when the transplanted foreign contents was
  // destroyed OUT FROM UNDER the window (home hidden browser closed, renderer
  // window.close(), profile teardown) — i.e. not via one of this view's own
  // Detach-first close paths. Posts a deferred re-orchestration: re-transplant
  // a surviving tab of the space's profile when one exists, else settle into
  // the space's empty state. Never creates a Browser or a window.
  void OnTransplantLost();

  // A split's inactive pane took focus (a click or a key in its page, never a
  // scroll): it becomes the active pane through the coordinator's one
  // tab-select path, so the ring, the bar, Cmd+L and Cmd+W follow. Deferred one
  // task; re-checked then.
  void OnInactivePaneFocused(content::WebContents* contents);

  // Opens `url` at `target` ("new_tab" opens a tab, anything else loads in
  // the current tab), routing through the transplanted foreign-profile
  // browser when a cross-profile space is shown. Shared by the navigate flow
  // and the palette controller's suggestion-chosen path.
  // While the window has no space the request waits for its next one.
  void OpenGpuiUrl(const std::string& target, const GURL& url);
  // ProjectionSink: this viewport has committed a space.
  void OpenUrlsWaitingForSpace();

  // Internal (space-host) Browsers are non-presentable: they must NEVER reach
  // the window server — tiling WMs (AeroSpace) manage every listed window, so
  // any placement trick gets the "hidden" window tiled straight back on-screen
  // and focused. The flag is derived from creation-time role identity in the
  // constructor; the window OBJECT refuses every entry point:
  // Show()/ShowInactive()/Activate() no-op and CanActivate() is false, so no
  // Chromium path — Navigate's ScopedBrowserShower, Browser::ActivateContents
  // on renderer window.focus(), AppController's ActivateBrowser, tab restore —
  // can order the NSWindow in or make it key. Never cleared.
  bool is_headless_home_browser() const { return headless_home_browser_; }

  // True when `contents` is a Secant-rendered native Tangent page whose
  // underlying WebContents host is hidden.
  static bool IsSecantOwnedPage(content::WebContents* contents);

 protected:
  // BrowserView overrides:
  void AddedToWidget() override;
  void Layout(PassKey) override;
  void OnMouseEvent(ui::MouseEvent* event) override;
  // RootView delivers kMouseMoved by CALLING OnMouseMoved directly on the
  // deepest view at the cursor — moves never bubble to parents the way
  // presses/wheels do (ui/views/widget/root_view.cc,
  // HandleMouseEnteredOrMoved), so OnMouseEvent alone never sees them. With
  // gpui_host_ excluded from hit-testing, this view is that target over the
  // frame regions.
  void OnMouseMoved(const ui::MouseEvent& event) override;
  void OnMouseCaptureLost() override;
  // Trackpad scrolls reach the views tree as ui::ScrollEvent (kScroll)
  // carrying the NSEvent gesture/momentum phase. Forward them to GPUI with
  // the phase encoded in the FFI mouse-kind (5 began / 3 update / 6 ended /
  // 7 momentum) — Widget's unhandled-kScroll fallback would strip the phase
  // by converting to a MouseWheelEvent, leaving GPUI unable to tell
  // fingers-down updates from momentum ticks.
  void OnScrollEvent(ui::ScrollEvent* event) override;
  // RootView re-asserts the views-side cursor after every mouse move,
  // stomping any cursor GPUI sets natively; answer for the sidebar-resize
  // handle here.
  ui::Cursor GetCursor(const ui::MouseEvent& event) override;
  void OnKeyEvent(ui::KeyEvent* event) override;
  bool HandleKeyboardEvent(const input::NativeWebKeyboardEvent& event) override;
  void OnBoundsChanged(const gfx::Rect& previous_bounds) override;
  // Mirror NSWindow key-state into the embedded gpui window (caret blink,
  // hover states); without it gpui believes the window is always active.
  void OnWidgetActivationChanged(views::Widget* widget, bool active) override;
  // Mirror system light/dark into gpui's WindowAppearance (space themes still
  // own the chrome palette).
  void OnThemeChanged() override;
  void OnTabStripModelChanged(
      TabStripModel* tab_strip_model,
      const TabStripModelChange& change,
      const TabStripSelectionChange& selection) override;

  // Steal-prevention seam (docs/tab-model.md): internal hidden hosts never bind
  // contents into their contents views; the suppressed hook runs the
  // claims-aware hider instead.
  bool ShouldBindActiveContentsToBrowserView() override;
  // Chromium's zoom icon and ZoomBubbleView are not Tangent's: the GPUI zoom
  // indicator follows the page's ZoomController itself (SyncZoomToGpui), so
  // nothing here raises Chromium's.
  void ZoomChangedForActiveTab(bool can_show_bubble) override;
  void OnActiveContentsBindSuppressed(
      content::WebContents* new_contents) override;

  // The deliberate hider: a contents in an internal host that no viewport
  // claims is HIDDEN — asserted at activation and insert, never discovered by
  // repair. Claimed contents are untouched: the viewport transplant is the sole
  // writer that asserts VISIBLE. Without this, an activated-but-undisplayed
  // contents stays VISIBLE (rendering, rAF, discard-protected) indefinitely.
  void HideIfUndisplayedInternalContents(content::WebContents* contents);

  // Native split (Approach A): react to MultiContentsView split add/visuals/
  // contents/remove. Drives the stock views path, mirrors ratio/active into the
  // registry SpaceSplit, suppresses the native mini-toolbars, and re-pushes the
  // sidebar grouping.
  void OnSplitTabChanged(const SplitTabChange& change) override;

  // Focus-the-omnibox paths that don't go through the command layer (e.g.
  // focus restoration after tab open) must not focus a hidden omnibox.
  void SetFocusToLocationBar(bool is_user_initiated) override;

  // Internal space-host browsers refuse every show/activate entry point (see
  // is_headless_home_browser()); pass-through for normal windows.
  void Show() override;
  void ShowInactive() override;
  void Activate() override;
  void Close() override;
  bool CanActivate() const override;
  void GetAccessiblePanes(std::vector<views::View*>* panes) override;
  bool AcceleratorPressed(const ui::Accelerator& accelerator) override;

  // BrowserView's version casts the layout manager to BrowserViewLayout —
  // undefined behavior with our custom layout (a crash on opening any native
  // sheet). Position dialogs against the GPUI content bounds.
  web_modal::WebContentsModalDialogHost* GetWebContentsModalDialogHost()
      override;
  // TabDialogManager asks the presenting window. WebContentsModalDialogManager
  // can ask the hidden owner. Both use the pane showing this exact tab. Without
  // a pane, keep the window's own host.
  web_modal::WebContentsModalDialogHost* GetWebContentsModalDialogHostFor(
      content::WebContents* web_contents) override;

  // Chromium hangs Incognito bubbles for these on its avatar button, which
  // Tangent hides. Tangent opens what it opens everywhere else: the regular
  // profile's dialog, and its own History.
  void ShowIncognitoClearBrowsingDataDialog() override;
  void ShowIncognitoHistoryDisclaimerDialog() override;

  // Find in page is an owned surface (docs/surfaces.md): the Browser's
  // FindBarController drives Tangent's FindBar, which publishes the find as a
  // card on the searched tab. No stock FindBarHost widget is ever created.
  std::unique_ptr<FindBar> CreateFindBar() override;

  // Closing the last Incognito window while downloads run asks in Tangent's
  // own alert (surfaces::WindowConfirmation), never Chromium's Views dialog.
  void ConfirmBrowserCloseWithPendingDownloads(
      int download_count,
      DownloadCloseType dialog_type,
      base::OnceCallback<void(bool)> callback) override;

  // Keep sidebar titles live (BrowserView only syncs on strip mutations).
  void OnTabChangedAt(tabs::TabInterface* tab,
                      TabChangeType change_type) override;
  void OnTabPinnedStateChanged(tabs::TabHandle tab) override;

 private:
  friend class ProfileDeletionWindows;
  friend class TangentContextMenus;
  friend class TangentExtensionsController;
  friend class TangentMediaController;
  friend class TangentPeekPresentation;
  friend class TangentSavedTabsController;
  friend class TangentSettingsController;
  friend class TangentSurfacesController;
  friend class TangentOnboardingImport;
  friend class TangentTabsProjection;
  friend class TangentTestInput;
  // The view that runs Tangent's commands for this one: itself when it has a
  // GPUI chrome, the visible viewport for an internal owner, else nullptr.
  TangentBrowserView* TangentCommandTarget();
  void InitializeWorkspaceViewport(bool allow_missing_gpui_for_testing = false);
  bool InitGpuiBridge();
  // Hands GPUI the profile's saved docked-DevTools split, once per window: the
  // split gateway's Restore entry.
  void RestoreDevToolsDockToGpui();
  CommittedSurface ProjectCommittedSurface() const;
  // Runs after Chromium has finished constructing the Browser window and its
  // synchronous session-restore pass. AddedToWidget is too early for Browser
  // creation, host resolution, or BrowserWindowFeatures rebinding: those
  // operations can re-enter a half-built BrowserActions/page-action tree.
  void FinishStartupInitialization();
  // A durable catalog load failure leaves the workspace uninitialized. Every
  // surviving regular viewport shows the same actionable, non-repair alert
  // once (GPUI's own, a native sheet; GPUI keeps the once); there is
  // deliberately no continue-with-empty path.
  void SurfaceCatalogAuthorityFailureIfNeeded();

  // Single recompute point for AppKit-level mouse interception by the GPUI
  // host NSView. Every reason to intercept ORs in here so one feature's
  // "off" path can never clobber another's intercept state.
  void UpdateGpuiMouseIntercept();

  // The transplant's Peek presenter while it holds an attached page, or null.
  PeekOverlayPresenter* AttachedPeekPresenter() const;

  // TangentChromePane's keyboard edges, pushed to GPUI.
  void OnChromeKeyboard(bool held);
  // A chrome stop took or lost views focus: the window's text-input client
  // is the Secant chrome's while one holds it.
  void SetSecantTextInputFocused(bool focused);
  // TangentPagePane's focus: the displayed page takes the keyboard.
  void FocusDisplayedPage();
  // The same when Tangent draws that page itself: TangentPagePane keeps views
  // focus and GPUI gets its keys.
  void FocusDrawnPage();
  bool DisplaysDrawnPage();
  // The one gateway for whether a drawn page has the window's keyboard.
  void SetDrawnPageKeyboard(bool held);
  void OnPagePaneBlurred();
  // Gives the displayed page the keyboard back when nothing else in the window
  // has it.
  void RestoreDisplayedPageFocus();
  void FollowDisplayedPageKind();
  // Transfer capture to AppKit with Secant's pointer paused. Resume before
  // cancelling the original press and restoring focus on dismissal.
  void PrepareForNativeContextMenu();
  void OnNativeContextMenuClosed(bool command_executed);

  // Drives one GPUI frame; called by frame_clock_ when a frame is needed.
  FrameClockPolicy::TickReport OnFrameTick();
  // The one gateway for the window going on or off screen.
  void OnWindowVisibilityChanged(bool visible);
  void ApplyWindowVisibility(bool visible);
  // Re-reads the effective page's HTML5 fullscreen state into GPUI. Runs on
  // the page's toggle and on every displayed-contents change.
  void SyncDisplayedFullscreenToGpui();

  // Rebinds loading observation to the workspace service's DISPLAYED
  // WebContents (space or favorites host), mirroring SyncZoomToGpui's
  // effective-tab observer seam, and pushes load edges to GPUI.
  void SyncDisplayedLoadingToGpui();
  void OnDisplayedLoadingChanged(bool loading, bool is_reload);

  // The COMMITTED space this viewport presents — a pure read of the
  // workspace service's presentation map (empty until the first selection
  // commits; callers fail closed).
  std::string ActiveSpaceIdString();
  // The startup selection candidate, read ONCE by FinishStartupInitialization:
  // the window's restored session SpaceId when it still names a durable space,
  // else the persisted catalog startup default. Not a runtime authority.
  std::string StartupDefaultSpaceId();

  // Selection completion from the workspace service; logs the outcome and
  // emits the GPUI command receipt on every terminal coordinator outcome.
  void OnSpaceSelectionFinished(const std::string& space_id,
                                workspace::SelectionOutcome outcome);
  void EmitSpaceSelectionRequestReceipt(const std::string& space_id,
                                        SpaceSelectionRequestOutcome outcome);
  // Tab-selection completion (SelectTab); claimed selections are consumed by
  // the coordinator's transfer transaction.
  void OnTabSelectionFinished(const std::string& tab_id,
                              workspace::TabSelectionOutcome outcome);
  void OnPresentationRefreshed(uint64_t projection_generation_before,
                               workspace::RefreshOutcome outcome);

  // GPUI event handlers.
  void HandleTabSelected(workspace::TabTarget target);
  void HandleTabClosed(workspace::TabTarget target);
  void HandleTabFavoriteSet(
      workspace::TabTarget target, bool favorite,
      std::optional<workspace::SavedId> before = std::nullopt);
  // Moves the tab in front of `before` (a tab of the same host), or to the
  // end of the host's model when `before` is nullopt.
  void HandleTabReordered(workspace::TabTarget target,
                          std::optional<workspace::TabId> before);
  // Split View (Approach A: native MultiContentsView): `target` splits with
  // the ACTIVE tab; GPUI emits `split_close`. Same profile + same window only.
  // `side`, when set, is the side of the shown tab `target` takes.
  void HandleSplitCreate(
      workspace::TabTarget target,
      std::optional<workspace::SplitSide> side = std::nullopt,
      bool place_at_target = false);
  void HandleSplitClose(workspace::TabTarget target);
  // Split View: the divider's one commit per gesture, a swap, and a typed URL
  // or search opened as a pane.
  void HandleSplitRatioCommitted(workspace::TabTarget target, double ratio);
  void HandleSplitSwap(workspace::TabTarget target);
  void HandleSplitOpenUrl(workspace::TabTarget anchor,
                          const std::string& input,
                          workspace::SplitSide side);
  // Split View: the layout, a tab in a pane's place (the replaced tab stays
  // open), and a link opened beside the page it came from (a new trailing pane
  // for a single page, the other pane's place in a split).
  void HandleSplitSetLayout(workspace::TabTarget target,
                            workspace::SplitLayout layout);
  void HandleSplitReplacePane(workspace::TabTarget target,
                              workspace::TabTarget replacement,
                              std::optional<workspace::SplitSide> side);
  void HandleOpenLinkInSplit(workspace::TabTarget source,
                             tabs::TabHandle origin,
                             tabs::TabHandle peer,
                             const GURL& url);
  // A committed ratio, layout or swap of the split `pane` is a pane of
  // (`outcome`): a saved split writes its shape back, and the standing pane
  // facts are pushed again either way.
  void OnSplitShapeAnswered(workspace::TabTarget pane,
                            workspace::TabSelectionOutcome outcome);
  // The page a nav verb acts on: the pane of this window's displayed split
  // (or single tab) the event's optional `target` names, else the shown
  // page. Null for a target this window does not show (a stale bar press).
  content::WebContents* NavTargetContents(const base::DictValue& event);
  // What typed `input` opens, classified as the address bar does: a URL
  // navigates, anything else searches with the default engine. Invalid when
  // it resolves to nothing.
  GURL ResolveTypedInput(const std::string& input);
  void ScheduleTabStripProjectionSync();
  void RunTabStripProjectionSync();
  // `startup_default` routes through the workspace service's YIELDING
  // startup entry: fills an untouched viewport, never stomps a committed or
  // in-flight selection.
  void HandleSpaceSelected(const std::string& space_id,
                           bool startup_default = false);

  // Re-derives the committed presentation from the committed space host via
  // the workspace service's RefreshPresentation (the coordinator queue
  // serializes it against selections), then re-runs the per-viewport
  // projections. This is the only normal tab-strip transition path that may
  // change the native attachment — through the presentation backend.
  void ReconcileCommittedPresentationFromHost();
  // Whether this view's own tab strip is where a space keeps its tabs: a
  // hidden host, or an Incognito window, which hosts its one space itself.
  bool HostsSpaceTabs() const;
  // For a view that HostsSpaceTabs() only: posts one deferred task that calls
  // ReconcileCommittedPresentationFromHost on every viewport whose committed
  // presentation is this exact host (or, when this host is a per-profile
  // FAVORITES host, whose displayed favorite instance lives in it). Shared
  // by the settled-selection strip transitions (OnTabStripModelChanged) and
  // the split-fact transitions (OnSplitTabChanged — a split created or
  // dissolved changes what the Phase-3.5 presenter must show without any
  // active-tab movement).
  void ScheduleHostViewportPresentationReconcile();
  struct DraftProfileCreationContext {
    base::WeakPtr<TangentBrowserView> window;
    uint64_t sheet_generation = 0;
    uint64_t draft_generation = 0;
  };
  struct RebindProfileCreationContext {
    base::WeakPtr<TangentBrowserView> window;
    uint64_t sheet_generation = 0;
    std::string space_id;
    std::string viewport_id;
  };
  using ProfileCreationContext =
      std::variant<DraftProfileCreationContext, RebindProfileCreationContext>;
  void BeginProfileCreation(std::u16string name,
                            ProfileCreationContext context);
  static void OnProfileCreated(ProfileCreationContext context,
                               Profile* profile);
  // Ends the in-flight creation and shows `error` on sheet `generation`.
  void FailProfileCreation(uint64_t generation, const std::string& error);
  void HandleNavigate(const std::string& target, const std::string& input);
  void HandleSearchClipboardImage(const std::string& target);
  // Creates a new WebContents in an explicit logical space and records that
  // attribution before remounting. New-tab ownership must never be inferred
  // from the physical viewport shell or a process-global active space.
  void MaterializeGpuiUrlInSpace(Browser* owner,
                                 const std::string& space_id,
                                 const GURL& url,
                                 const base::Uuid& saved_guid = base::Uuid());
  // The displayed profile's loaded ReadingListModel (regular profiles only),
  // else null. Reading-list mutations go through it; the ReadingListBridge
  // observer re-pushes on the resulting change (writes may be async, so no
  // manual re-push).
  ReadingListModel* DisplayedReadingListModel();
  // Opens Chrome's PageInfo bubble for the page the request names, anchored
  // at the sender's rect (the bar's security marker) or the site controls.
  void HandleSiteSettingsRequested(const base::DictValue& event);
  // Persists a space theme edit ({space_id, colors[], grain, appearance})
  // into the registry and fans the rail refresh out to every window.
  void HandleSpaceThemeChanged(const base::DictValue& event);
  // OnGpuiEvent dispatch-table targets, one per GPUI event type (uniform
  // `const base::DictValue&` signature). Thin: extract fields, then
  // delegate to the Handle* methods above (one-liners stay inline).
  void DispatchGpuiEvent(std::string_view type,
                         const base::DictValue& event) override;
  bool OwnsFirstRun() const;
  void OnEventOnboardingImport(const base::DictValue& event);
  base::RepeatingCallback<void(const base::DictValue&)> onboarding_import_;
  void OnEventOnboardingPresented(const base::DictValue& event);
  void OnEventOnboardingFinished(const base::DictValue& event);
  void OnEventKeyboardClaimChanged(const base::DictValue& event);
  void OnEventPaletteClosed(const base::DictValue& event);
  void OnEventChromeFocusReleased(const base::DictValue& event);
  void OnEventPaletteQuery(const base::DictValue& event);
  void OnEventPaletteSuggestionChosen(const base::DictValue& event);
  void OnEventTabSelected(const base::DictValue& event);
  void OnEventSpacesOverviewOpened(const base::DictValue& event);
  void OnEventSpaceSelected(const base::DictValue& event);
  void OnEventTabClosed(const base::DictValue& event);
  void OnEventTabMovedToSpace(const base::DictValue& event);
  void OnEventSpaceCreateSubmitted(const base::DictValue& event);
  void OnEventSpaceCreateCancelled(const base::DictValue& event);
  void OnEventSpaceDraftOpened(const base::DictValue& event);
  void OnEventSpaceDraftClosed(const base::DictValue& event);
  void OnEventProfileCreateRequested(const base::DictValue& event);
  void OnEventProfileCreationSheetOpened(const base::DictValue& event);
  void OnEventProfileCreationSheetClosed(const base::DictValue& event);
  void OnEventProfileCreate(const base::DictValue& event);
  void OnEventProfileRename(const base::DictValue& event);
  void OnEventProfileDelete(const base::DictValue& event);
  void OnEventSpaceProfileSet(const base::DictValue& event);
  void OnEventSpaceMenuRequested(const base::DictValue& event);
  void OnEventTabSaveRequested(const base::DictValue& event);
  void OnEventSavedTabActivated(const base::DictValue& event);
  void OnEventSavedTabUnloaded(const base::DictValue& event);
  void OnEventSavedTabRemoved(const base::DictValue& event);
  void OnEventSavedTabFavoriteChanged(const base::DictValue& event);
  void OnEventFavoriteReordered(const base::DictValue& event);
  void OnEventSavedFolderContextRequested(const base::DictValue& event);
  void OnEventSavedTabContextRequested(const base::DictValue& event);
  void OnEventSavedFolderIconChanged(const base::DictValue& event);
  void OnEventSavedFolderDeleteConfirmed(const base::DictValue& event);
  void OnEventConfirmAnswered(const base::DictValue& event);
  void OnEventSavedFolderToggled(const base::DictValue& event);
  void OnEventSavedFolderRenamed(const base::DictValue& event);
  void OnEventSavedTabRenamed(const base::DictValue& event);
  void OnEventSavedTabMovedToFolder(const base::DictValue& event);
  void OnEventReadingListAdd(const base::DictValue& event);
  void OnEventReadingListOpen(const base::DictValue& event);
  void OnEventReadingListRemove(const base::DictValue& event);
  void OnEventReadingListMarkRead(const base::DictValue& event);
  void OnEventSpaceRenamed(const base::DictValue& event);
  void OnEventSpaceReordered(const base::DictValue& event);
  void OnEventTabRenamed(const base::DictValue& event);
  void OnEventSpaceIconChanged(const base::DictValue& event);
  void OnEventSidebarResizeStarted(const base::DictValue& event);
  void OnEventSidebarResizeEnded(const base::DictValue& event);
  void OnEventDevtoolsDockCommitted(const base::DictValue& event);
  void OnEventDevtoolsDockMenu(const base::DictValue& event);
  void OnEventTransientUiOpened(const base::DictValue& event);
  void OnEventTransientUiClosed(const base::DictValue& event);
  void OnEventSiteMenuGlass(const base::DictValue& event);
  void OnEventThemeBackdrop(const base::DictValue& event);
  void OnEventNavigate(const base::DictValue& event);
  void OnEventSearchClipboardImage(const base::DictValue& event);
  void OnEventNavBack(const base::DictValue& event);
  void OnEventNavHistory(const base::DictValue& event);
  void OnEventNavForward(const base::DictValue& event);
  void OnEventNavReload(const base::DictValue& event);
  void OnEventNavStop(const base::DictValue& event);
  void OnEventPeekDismissed(const base::DictValue& event);
  void OnEventFavoriteDemoted(const base::DictValue& event);
  void OnEventPeekPromoted(const base::DictValue& event);
  void OnEventPeekOpenedInSplit(const base::DictValue& event);
  void OnEventPeekNavBack(const base::DictValue& event);
  void OnEventPeekNavForward(const base::DictValue& event);
  void OnEventPeekNavReload(const base::DictValue& event);
  void OnEventPeekNavStop(const base::DictValue& event);
  // The attached Peek's controller, or null when `event` names a Peek
  // this viewport is not currently presenting. Staleness is the point:
  // a command from a viewport that has since parked or lost the claim
  // must be rejected, never applied to whatever is displayed now.
  content::NavigationController* AttachedPeekController(
      const base::DictValue& event);
  void OnEventZoomReset(const base::DictValue& event);
  void OnEventHaptic(const base::DictValue& event);
  void OnEventTabSwitcher(const base::DictValue& event);
  void OnEventMediaControl(const base::DictValue& event);
  void OnEventMediaSeek(const base::DictValue& event);
  void OnEventMediaTabSelected(const base::DictValue& event);
  void OnEventTabReordered(const base::DictValue& event);
  void OnEventTabFavoriteSet(const base::DictValue& event);
  void OnEventTabContextRequested(const base::DictValue& event);
  void OnEventSidebarSplitRequested(const base::DictValue& event);
  void OnEventMultiTabContextRequested(const base::DictValue& event);
  void OnEventTabMuteToggled(const base::DictValue& event);
  void OnEventSplitCreate(const base::DictValue& event);
  void OnEventSplitClose(const base::DictValue& event);
  void OnEventSplitRatioCommitted(const base::DictValue& event);
  void OnEventSplitPaneDropped(const base::DictValue& event);
  void OnEventSavedSplitPaneDropped(const base::DictValue& event);
  void OnEventSplitSwap(const base::DictValue& event);
  void OnEventSplitOpenUrl(const base::DictValue& event);
  void OnEventSplitSetLayout(const base::DictValue& event);
  void OnEventSplitReplacePane(const base::DictValue& event);
  void OnEventSplitSave(const base::DictValue& event);
  void OnEventSavedSplitUnsaved(const base::DictValue& event);
  void OnEventSavedSplitCreated(const base::DictValue& event);
  void OnEventBrowserCommand(const base::DictValue& event);
  void OnEventBrowserSettingAction(const base::DictValue& event);
  void OnEventExtensionsManage(const base::DictValue& event);
  void OnEventSiteControlsOpened(const base::DictValue& event);
  void OnEventSiteControl(const base::DictValue& event);
  void OnEventPageEngineRequested(const base::DictValue& event);
  void OnEventWebkitOriginRemembered(const base::DictValue& event);
  // Session `generation` no longer describes the page the menu routes to:
  // end it (if it is still the current one) and tell GPUI it ended.
  void OnSiteControlsStale(uint64_t generation);
  // End any active site menu session (for host-executed context-menu actions
  // that navigate away or present a modal confirmation sheet).
  void EndSiteControlsSession();
  void PushSiteControls(const GpuiSiteControls& controls);
  void OnEventExtensionContextRequested(const base::DictValue& event);
  void OnEventExtensionPinToggled(const base::DictValue& event);
  void OnEventExtensionSetEnabled(const base::DictValue& event);
  void OnEventExtensionReload(const base::DictValue& event);
  void OnEventExtensionRemove(const base::DictValue& event);
  void OnEventExtensionsSetDeveloperMode(const base::DictValue& event);
  void OnEventExtensionsLoadUnpacked(const base::DictValue& event);
  void OnEventExtensionsUpdateAll(const base::DictValue& event);
  void OnEventHistoryClosed(const base::DictValue& event);
  void OnEventHistoryQuery(const base::DictValue& event);
  void OnEventHistoryOpen(const base::DictValue& event);
  void OnEventHistoryDelete(const base::DictValue& event);
  void OnEventUpdateNotice(const base::DictValue& event);
  void OnEventDownloadsOpened(const base::DictValue& event);
  void OnEventDownloadsClosed(const base::DictValue& event);
  void OnEventDownloadsQuery(const base::DictValue& event);
  void OnEventDownloadsContextRequested(const base::DictValue& event);
  void OnEventDownloadsOpen(const base::DictValue& event);
  void OnEventDownloadsPictures(const base::DictValue& event);
  void OnEventDownloadsRemove(const base::DictValue& event);
  void OnEventDownloadsShowMore(const base::DictValue& event);
  void OnEventDownloadsCommand(const base::DictValue& event);
  void OnEventSplitPreview(const base::DictValue& event);
  void OnEventTranslatePage(const base::DictValue& event);
  void OnEventToggleFrameRateMonitor(const base::DictValue& event);
  void OnEventPipToggle(const base::DictValue& event);
  // GPUI recomputed the window-drag dead zones (rects of chrome with no
  // interactive element, pushed deduped on change); stores them on the GPUI
  // host NSView, which claims them in hitTest and starts a native window
  // drag on mouse-down (performWindowDragWithEvent:). Mirrors the sidebar
  // resize zone's publish/claim shape.
  void OnEventWindowDragZones(const base::DictValue& event);

  // Owned surfaces (docs/surfaces.md): the user answered a surface, and the
  // rects over web content GPUI needs presses for.
  void OnEventSurfaceAction(const base::DictValue& event);
  void OnEventInputClaims(const base::DictValue& event);

  // Extension action strip events; TangentExtensionsController acts on them.
  void OnEventExtensionActionClicked(const base::DictValue& event);
  void OnEventExtensionPopupPlaced(const base::DictValue& event);
  void OnEventExtensionPopupDismissed(const base::DictValue& event);
  void OnEventExtensionSidePanelClosed(const base::DictValue& event);
  void OnEventExtensionSidePanelResized(const base::DictValue& event);

  // zoom::ZoomObserver: the active tab's zoom changed (Cmd+= / Cmd+- / Cmd+0,
  // or a per-host change from another tab of the same site) — re-push the
  // percent to GPUI. OnZoomControllerDestroyed drops the observed pointer.
  void OnZoomChanged(
      const zoom::ZoomController::ZoomChangedEventData& data) override;
  void OnZoomControllerDestroyed(
      zoom::ZoomController* zoom_controller) override;

  // Tabs/saved tabs are pushed per-window (windows can host different
  // profiles); model changes fan out so every sidebar refreshes.
  // Request a re-projection of every window. Coalesced: many requests inside
  // one task run as a single pass (see the definition).
  static void SyncTabsToAllWindows();
  static void SyncSavedTabsToAllWindows();

  // Layout placeholder marking where the GPUI NSView (managed in the mac
  // bridge) lives; paints nothing itself.
  raw_ptr<views::View> gpui_host_ = nullptr;

  // The chrome's and the page's views focus stops for pane cycling, and the
  // chrome's node in Chromium's accessibility tree (tangent_keyboard_panes.h).
  raw_ptr<TangentChromePane> chrome_pane_ = nullptr;
  raw_ptr<TangentPagePane> page_pane_ = nullptr;

  // The window's NSTextInputClient while the chrome is the Secant overlay;
  // null otherwise. Detached and destroyed before the bridge goes.
  std::unique_ptr<TangentSecantTextInput> secant_text_input_;

  // The native Peek scrim layer (owned by the view tree; see peek_scrim()).
  // Created in AddedToWidget after the transplant and dock endpoints.
  raw_ptr<TangentPeekScrimView> peek_scrim_ = nullptr;

  gfx::Rect gpui_content_bounds_;
  std::unique_ptr<TangentPeekPresentation> peek_presentation_;
  std::unique_ptr<TangentTabsProjection> tabs_projection_;

  // GPUI-computed window-drag dead zones in BrowserView coordinates
  // (top-down DIP). Consulted by NonClientHitTest; pushed (deduped) by
  // OnEventWindowDragZones, empty whenever overlays/gestures/animations are
  // live or in fullscreen.
  std::vector<gfx::RectF> window_drag_zones_;
  raw_ptr<TangentBrowserViewLayout> tangent_layout_ = nullptr;

  // Opaque handle to the GPUI window (TangentWindowHandle in tangent-ui).
  base::CallbackListSubscription notice_subscription_;
  uintptr_t gpui_handle_ = 0;

  // Docked search accepts typing while the page keeps its own pointer input.
  bool gpui_wants_keys_ = false;
  bool gpui_captures_page_pointer_ = false;

  // While a GPUI-owned transient menu is open, AppKit forwards pointer input
  // over the web-content island too so the first outside click can dismiss it.
  bool gpui_transient_ui_open_ = false;

  // One web surface the island shows under a glass overlay (a pane's page,
  // its docked DevTools, the DevTools toolbox around a device-mode page) and
  // the stream of its composited frames into GPUI's backdrop blur.
  struct CapturedSurface {
    CapturedSurface();
    CapturedSurface(CapturedSurface&&);
    CapturedSurface& operator=(CapturedSurface&&);
    ~CapturedSurface();

    // The captured WebContents' address as an identity only, never
    // dereferenced: the capturer's own weak target is the live reference.
    uintptr_t source = 0;
    bool is_webkit = false;
    std::unique_ptr<TangentContentFrameCapturer> capturer;
    // The newest frame (retained; its capturer keeps it out of viz's pool
    // while it is the newest), where its view sits in this view's top-down
    // DIPs, and the part of the buffer that holds it.
    base::apple::ScopedCFTypeRef<IOSurfaceRef> frame;
    gfx::RectF rect_in_window;
    gfx::Rect content_rect;
  };
  // Back to front, while a glass overlay is visible; empty otherwise.
  std::vector<CapturedSurface> captured_surfaces_;
  // A composite of several surfaces' newest frames is queued for this task
  // turn (frames from every capturer coalesce into one composite).
  bool island_frame_compose_posted_ = false;
  // GPUI's last site_menu_glass visibility and bounds: read by capture
  // projection and cursor gating (so resize cursors never bleed over popovers).
  bool overlay_glass_visible_ = false;
  gfx::RectF overlay_glass_rect_;
  std::vector<gfx::RectF> input_claims_;
  // Once Rust publishes live interpolated theme backdrop updates (covering
  // continuous space swipes, rail slides, and theme edits), let Rust stay the
  // authority so SyncSpacesToGpui() never snaps the backdrop on commit.
  bool theme_backdrop_driven_by_rust_ = false;

  // Points the captures at what the island shows (see the .cc).
  void SyncContentFrameCapture();
  // The surfaces SyncContentFrameCapture captures, back to front.
  std::vector<content::WebContents*> GlassCaptureTargets();
  void OnContentFrameCaptured(uintptr_t source,
                              IOSurfaceRef io_surface,
                              const gfx::RectF& page_in_screen,
                              const gfx::Rect& content_rect);
  // Hands GPUI the glass backdrop: one surface's frame as is (zero-copy), or
  // a queued composite of several (ComposeIslandFrame).
  void PushGlassFrame();
  void ComposeIslandFrame();

  bool ghost_active_ = false;
  std::string remote_snapshot_key_;
  uint64_t remote_snapshot_serial_ = 0;
  uint64_t switcher_preview_serial_ = 0;
  // BrowserView registers every TangentBrowserView with its own Browser's
  // TabStripModel in the base constructor. Internal kSpace/kFavoritesHost
  // Browsers have headless TangentBrowserViews (AddedToWidget calls the base
  // implementation before its headless early return), so their inherited
  // observation is the one owner that drives the coalesced all-window tab
  // projection. Visible viewports never subscribe to other hosts' models.
  bool tab_strip_projection_sync_pending_ = false;

  // True for internal (space-host) Browsers: this window must never be
  // ordered into the window server or become key. Creation-time role
  // identity; see is_headless_home_browser().
  bool headless_home_browser_ = false;

  // Registry-managed binding to a logical viewport. Empty on internal hosts.
  ViewportRegistration registration_;

  // While the sidebar resize handle is being dragged (GPUI emits
  // sidebar_resize_started/_ended), mouse events are forwarded to GPUI even
  // inside the content bounds so the drag keeps tracking over web content.
  // The island's clip follows every tick. The page is laid out for the newest
  // width when the screen shows its last one (the layout's placed_pages_shown(),
  // the only word on that), at most every 16 ms, so a heavy page falls behind
  // without holding up the clock. The drag's end runs one full layout.
  void MaybeScheduleLiveSidebarResize();
  void RunLiveSidebarResizeStep();
  bool sidebar_resizing_ = false;
  // Where the drag last placed the page's left edge.
  std::optional<int> sidebar_resize_placed_x_;
  int gpui_corner_radius_ = 10;
  base::TimeTicks sidebar_resize_last_commit_time_;
  base::OneShotTimer sidebar_resize_live_timer_;

  // True while this window shows the zero-tab empty state (frost + pinned
  // palette); the palette is retired on the transition back to non-empty.
  bool empty_state_ = false;

  // Last-pushed HTML5 fullscreen state of the effective active tab (drives
  // GPUI's chrome-hide).
  bool last_fullscreen_ = false;

  // Whether the window is on screen, as last told to GPUI and the clock.
  bool window_visible_ = true;
  bool window_visibility_forced_for_testing_ = false;
  // A native layer write since the last frame's commit; that frame must
  // flush it even when GPUI itself drew nothing.
  bool core_animation_mutated_ = false;
  uint64_t core_animation_flushes_ = 0;

  // False while Chromium is constructing/restoring the physical viewport.
  // Tangent observers must not project or persist that transient topology;
  // FinishStartupInitialization flips this once the surviving viewport shell
  // is known and the startup selection has been dispatched.
  bool startup_initialization_finished_ = false;

  // True from a press forwarded to GPUI until its release: while set, EVERY
  // mouse event is forwarded regardless of location, so GPUI sees the full
  // down→drag→up stream even when the pointer crosses the web-content
  // island. Without this, a drag that wandered over content lost its moves
  // and its release — drops never fired and pressed states stuck.
  bool gpui_mouse_captured_ = false;

  // GPUI's frame clock, at the window's display cadence; see
  // TangentFrameClock. Created by the first StartFrameClock.
  std::unique_ptr<TangentFrameClock> frame_clock_;
  std::unique_ptr<TangentFrameMonitor> frame_monitor_;
  // (Re)arm the frame clock for the window's current display: the display
  // link when available, else the 120Hz timer.
  void StartFrameClock();
  // Present the initial Secant chrome frame synchronously when Show() /
  // ShowInactive() first orders the window on screen instead of waiting for
  // AppKit's asynchronous occlusion notification and first CVDisplayLink tick.
  void PresentInitialFrameOnShow();

  // Loading observation is re-pointed to DisplayedContents on every coherent
  // presentation/tab sync. DidStartNavigation authoritatively classifies
  // primary-main-frame reloads before DidStartLoading pushes the matching
  // load edge.
  bool last_loading_ = false;
  class DisplayedLoadingObserver;
  std::unique_ptr<DisplayedLoadingObserver> displayed_loading_observer_;
  // Re-run the page projections when the security level of the page the
  // window bar names, or the projected Peek's, changes without a navigation.
  class PageSecurityObserver;
  std::unique_ptr<PageSecurityObserver> window_page_security_observer_;
  std::unique_ptr<PageSecurityObserver> peek_page_security_observer_;
  // Counts reload-classified load starts; see the testing accessor above.
  uint64_t displayed_reload_starts_ = 0;
  // The tab of the space shown in this window that has `url`, one of the pages
  // Tangent draws itself.
  content::WebContents* DrawnPageInSpace(const GURL& url);
  // What OpenGpuiUrl was asked for while the window had no space: target, URL.
  std::vector<std::pair<std::string, GURL>> urls_waiting_for_space_;
  // Incremented each time ProjectionSink::Publish projects a displayed or
  // committed presentation change for this viewport.
  uint64_t displayed_projection_generation_ = 0;
  // The extension action strip and its popup. Its ToolbarActionsModel
  // observation is released here; the popup closes in the destructor.
  std::unique_ptr<TangentExtensionsController> extensions_;

  // The active tab's ZoomController, observed so OnZoomChanged re-pushes the
  // per-site zoom percent to GPUI on Cmd+= / Cmd+- / Cmd+0 (no tab change fires
  // for a pure zoom change). Re-pointed on active-tab change in SyncZoomToGpui;
  // OnZoomControllerDestroyed covers the reverse (controller-first) order.
  base::ScopedObservation<zoom::ZoomController, zoom::ZoomObserver>
      zoom_controller_observation_{this};

#if !defined(OFFICIAL_BUILD)
  // Dev-only synthetic input (--tangent-test-input); see TangentTestInput.
  std::unique_ptr<TangentTestInput> test_input_;
#endif

  class ModalDialogHost;
  std::unique_ptr<ModalDialogHost> modal_dialog_host_;

  // View-transplant: reparents a hidden foreign-profile Browser's active-tab
  // NSView into this window on a cross-profile space switch.
  std::unique_ptr<TransplantController> transplant_controller_;
  // Two disposable DevTools dock-effect endpoints. They never decide which
  // inspected contents/frontend belongs here; the process coordinator derives
  // that from DisplayContext and owns every mutation.
  std::unique_ptr<TangentDevToolsDockPresenter> devtools_dock_presenter_;

  // Observes this window's profile ReadingListModel and re-pushes the reading
  // list to GPUI on load / change. Owned here so its observation ends with the
  // window; created in InitGpuiBridge.
  std::unique_ptr<ReadingListBridge> reading_list_bridge_;
  std::string reading_list_profile_key_;

  // Per-feature controllers (the ReadingListBridge shape: owned unique_ptr,
  // raw_ptr back-reference into this view), created in InitGpuiBridge once
  // the bridge is live. Each owns its feature's observers/state and pushes
  // its own GPUI state; the OnEvent* dispatch methods forward to them.
  std::unique_ptr<TangentDownloadsController> downloads_controller_;
  // Projects the displayed tabs' owned surfaces (permission prompts, …) to
  // GPUI and routes the answers back to their tabs.
  std::unique_ptr<TangentSurfacesController> surfaces_controller_;
  // The open site menu's PageInfo session; null while the menu is closed.
  std::unique_ptr<TangentSiteControls> site_controls_;
  // Hi-res favicon supply for the tab/saved-tab pushes: per-host async
  // FaviconService lookup + page icon download, cached; created just before
  // the first syncs so they schedule lookups immediately.
  std::unique_ptr<TangentFaviconController> favicon_controller_;
  std::unique_ptr<TangentHistoryController> history_controller_;
  std::unique_ptr<TangentMediaController> media_controller_;
  std::unique_ptr<TangentPaletteAutocompleteController> palette_controller_;
  std::unique_ptr<TangentSettingsController> settings_controller_;
  std::unique_ptr<TangentSavedDataController> saved_data_controller_;

  // Last mouse event was over the GPUI frame regions (not the content
  // island): the frame->island transition synthesizes kMouseExited so GPUI
  // hover never starves under the synthetic harness.
  bool gpui_pointer_in_frame_ = false;

  // Timestamp of the last ui::ScrollEvent forwarded to GPUI but NOT consumed
  // (OnScrollEvent). Unconsumed kScroll events fall through to Widget's
  // fallback, which replays the SAME physical scroll as a MouseWheelEvent
  // (identical timestamp) through OnMouseEvent — without this marker that
  // path would forward it to GPUI a second time as a phaseless kind-3,
  // doubling every scroll delta the frame's listeners see.
  base::TimeTicks gpui_forwarded_scroll_time_;

  // The native context menus GPUI asks for; see TangentContextMenus.
  std::unique_ptr<TangentContextMenus> context_menus_;
  std::unique_ptr<TangentSavedTabsController> saved_tabs_;
  // BrowserFrame owns the draft itself. The host stores only its opaque
  // generation so asynchronous profile creation cannot target a replacement
  // draft in the same window.
  std::optional<uint64_t> space_draft_generation_;
  bool profile_creation_sheet_open_ = false;
  std::optional<uint64_t> active_profile_creation_generation_;
  std::optional<std::string> profile_sheet_rebind_space_id_;

  base::WeakPtrFactory<TangentBrowserView> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
