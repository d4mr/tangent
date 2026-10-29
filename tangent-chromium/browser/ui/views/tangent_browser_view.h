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
#include <variant>
#include <vector>

#include "base/functional/callback_forward.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "base/values.h"
#include "build/build_config.h"
#if BUILDFLAG(IS_MAC)
#include "ui/display/mac/display_link_mac.h"
#endif
#include "ui/display/display.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "components/zoom/zoom_observer.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/ui/views/space_selection_request_receipt.h"
#include "tangent/browser/ui/views/tangent_gpui_event_router.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/gfx/geometry/rect.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/menus/simple_menu_model.h"
#include "ui/views/view_tracker.h"

#if BUILDFLAG(IS_MAC)
#include <IOSurface/IOSurfaceRef.h>
#endif

class Browser;
class BrowserWindowInterface;
class GURL;
class Profile;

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
}  // namespace workspace

enum class ProfileDeletionRefusal : uint8_t;
struct ExtensionRefusalFact;
class TangentBrowserViewLayout;
class TangentChromePane;
class TangentPagePane;
class TangentDownloadsController;
class TangentSurfacesController;
class TangentDevToolsDockPresenter;
class TangentFaviconController;
class TangentHistoryController;
class TangentMediaController;
class TangentPaletteAutocompleteController;
class TangentPeekScrimView;
class TransplantController;
class ReadingListBridge;
#if BUILDFLAG(IS_MAC)
class TangentContentFrameCapturer;
#endif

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
                           public ui::SimpleMenuModel::Delegate,
                           public GpuiEventSink,
                           public zoom::ZoomObserver,
                           public ToolbarActionsModel::Observer {
  METADATA_HEADER(TangentBrowserView, BrowserView)

 public:
  explicit TangentBrowserView(BrowserWindowInterface* browser);
  TangentBrowserView(const TangentBrowserView&) = delete;
  TangentBrowserView& operator=(const TangentBrowserView&) = delete;
  ~TangentBrowserView() override;

  views::View* gpui_host() { return gpui_host_; }
  views::View* chrome_pane();
  views::View* extension_popup_anchor() { return extension_popup_anchor_; }

  // The per-viewport native-attachment controller. The workspace service's
  // presentation backend drives it for every checked attach/detach; the view
  // itself never re-parents contents outside that seam. The layout positions
  // its pane NativeViewHosts (one for Single, two for a Split) at the GPUI
  // island rect. See tangent_content_transplant.
  TransplantController* transplant_controller() {
    return transplant_controller_.get();
  }
  TangentDevToolsDockPresenter* devtools_dock_presenter() {
    return devtools_dock_presenter_.get();
  }
  const TangentDevToolsDockPresenter* devtools_dock_presenter() const {
    return devtools_dock_presenter_.get();
  }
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
  // Single recompute point, same rationale as UpdatePeekInputClaim: called
  // from the layout and by PeekOverlayPresenter on attach/detach.
  void EnsureIslandLayerOrder();

  // Stable process-lifetime identity of this physical viewport (empty for
  // internal space-host Browsers).
  const std::string& viewport_id() const { return viewport_id_; }

  // Browser tests normally take AddedToWidget's caller-owned-Browser
  // early-out. The production-path integration harness calls this once to
  // execute the exact shared viewport registration/layout/transplant init.
  void InitializeWorkspaceViewportForTesting();

  // Production-path harness entries for the split lifecycle: the same
  // private handlers the GPUI `split_create`/`split_close` events dispatch
  // to, exposed like InitializeWorkspaceViewportForTesting above (the test
  // classes live in anonymous namespaces, so friendship cannot name them).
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

  void HandleSavedTabActivatedForTesting(workspace::SavedTarget target) {
    HandleSavedTabActivated(std::move(target));
  }
  // Production tab-context command entries for the favorite-context browser
  // test. These set the same durable menu target and dispatch the same private
  // paths as SimpleMenuModel; opening a real native context menu would block
  // the non-interactive test launcher.
  void CopyTabContextLinkForTesting(workspace::TabTarget target);
  void CloseTabContextTargetForTesting(workspace::TabTarget target);
  std::u16string CustomTabTitleForTesting(workspace::TabTarget target);
  void BeginSavedFolderRenameForTesting(workspace::SavedTarget target);
  void BeginSavedTabRenameForTesting(workspace::SavedTarget target);
  void BeginSavedFolderIconPickerForTesting(workspace::SavedTarget target);
  // The saved-folder menu's "Delete folder and N items…".
  void DeleteSavedFolderWithContentsForTesting(workspace::SavedTarget target);

  // Called from the FFI callback when GPUI reports where web content goes.
  void SetGpuiContentBounds(const gfx::Rect& bounds, int corner_radius);
  const gfx::Rect& GetGpuiContentBounds() const { return gpui_content_bounds_; }
  struct PeekGeometryReceipt {
    gfx::Rect bounds;
    int corner_radius = 0;
  };
  void SetGpuiPeekBounds(const gfx::Rect& bounds, int corner_radius);
  const std::optional<PeekGeometryReceipt>& GetGpuiPeekBounds() const {
    return gpui_peek_geometry_;
  }
  // The Peek's LIVE presentation facts as last reported by GPUI
  //: where the island recede is this frame (0..1), the
  // scrim colour laid between the anchor page and the Peek page (alpha
  // already recede-scaled; 0 = none), and the Peek page's PRESENTED rect in
  // window-logical px (the settled page scaled-to-fill into it, anchored
  // top-left; empty = identity) and the link snapshot's opacity. GPUI owns
  // the clocks; this side applies them as native layer effects.
  struct PeekPresentationReceipt {
    float recede = 0.0f;
    SkColor scrim = SK_ColorTRANSPARENT;
    gfx::Rect presented;
    float snapshot_alpha = 0.0f;
    SkColor plate = SK_ColorBLACK;
  };
  void SetGpuiPeekPresentation(float recede,
                               SkColor scrim,
                               const gfx::Rect& presented,
                               float snapshot_alpha,
                               SkColor plate);
  const std::optional<PeekPresentationReceipt>& GetGpuiPeekPresentation()
      const {
    return gpui_peek_presentation_;
  }
  // Recompute the AppKit-level Peek input claim (the island, while a Peek
  // page is attached; the page itself sits above the overlay and takes its
  // own events) from the current presenter attachment and geometry. Single
  // recompute point, same rationale as UpdateGpuiMouseIntercept; called on
  // every geometry report and by PeekOverlayPresenter on attach/park.
  void UpdatePeekInputClaim();
  // PeekOverlayPresenter attached, re-laid or parked/detached the Peek
  // page: the input claim and every projection that follows the attached
  // Peek (its surfaces, its zoom) re-derive.
  void OnPeekAttachmentChanged();

  // Called when GPUI sends an event (tab click, navigate, palette state).
  void OnGpuiEvent(const std::string& event_json);

  // Push this viewport's profile-scoped tab projection and active tab to GPUI.
  void SyncTabsToGpui();
  // Push only Live Peeks whose authoritative favourite claim resolves to this
  // viewport. Opening and Parked records deliberately produce null.
  void SyncPeeksToGpui();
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
  struct PeekProjectionReceipt {
    uint64_t generation = 0;
    std::array<uint8_t, 16> anchor_tab_id{};
    std::array<uint8_t, 16> peek_tab_id{};
    std::string profile_key;

    friend bool operator==(const PeekProjectionReceipt&,
                           const PeekProjectionReceipt&) = default;
  };
  const std::optional<PeekProjectionReceipt>& peek_projection_for_testing()
      const {
    return gpui_peek_projection_;
  }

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

  // Push this profile's saved rows (each space's BookmarkModel folder plus
  // the profile-wide Favorites folder) to GPUI. The sidebar filters to the
  // active space.
  void SyncSavedTabsToGpui();

  enum class CommittedSurface {
    kLanding,
    kContent,
    kRemoteActive,
    kAttachmentUnverified,
  };

  // Purely project THIS viewport's committed DisplayedPresentation plus its
  // checked native receipt; host occupancy is never an input.
  void UpdateSpaceEmptyState();
  CommittedSurface ProjectCommittedSurfaceForTesting() const;

  // Project DisplayedPresentation::RemoteActive into the pure-GPUI overlay
  // (or clear it for every other presentation). Runs before empty-state
  // reconciliation so the detached island remains GPUI-owned.
  void SyncRemoteActiveOverlay();

  // Push the displayed space profile's reading list (Chromium's per-profile
  // synced ReadingListModel) to GPUI, newest-first. Driven by the per-window
  // ReadingListBridge on model load and on every entry change.
  void SyncReadingListToGpui();

  // Push the DISPLAYED SPACE profile's extension toolbar actions
  // (id/title/icon/badge/has_popup) to GPUI, keyed to the effective active
  // tab (the transplanted foreign tab when a cross-profile space is shown).
  // Called at InitGpuiBridge, on active-tab change (OnTabStripModelChanged),
  // on ToolbarActionsModel observer changes, and on space switch (via
  // RebindExtensionActionsToDisplayedProfile). Extension-model Stage 0: the
  // action layer follows what the user SEES, not the window's home profile.
  void SyncExtensionActionsToGpui();

  // Re-points toolbar_actions_model_observation_ at the displayed space
  // profile's ToolbarActionsModel (no-op when already observing it) and
  // re-pushes the action strip. Runs in the workspace projection sink's
  // committed fan-out — including a cross-profile commit, where the foreign
  // profile may only just have loaded — so badge/install updates keep
  // flowing from the profile whose actions are shown. Same-profile spaces
  // resolve to the window's own profile: identical behavior to before.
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

  // RemoteActive overlay: GPUI owns the empty island after another viewport
  // takes this presentation's claim.
  bool ghost_active() const { return ghost_active_; }
  // True only across the synchronous detach/insert that transfers a tab to
  // another Tangent viewport. Browser::TabStripEmpty consults this so the
  // donor cannot enter Chromium's irreversible pending-delete lifecycle in
  // the middle of a handoff, even if its GPUI/ghost state changes during the
  // tab-strip observer fan-out.
  bool tab_handoff_in_progress() const { return tab_handoff_in_progress_; }
  // True once the GPUI bridge for this window is live (a handle exists).
  // Gates the no-NTP empty-state keep-open so a bridgeless window still closes.
  bool has_gpui_bridge() const { return gpui_handle_ != 0; }
  // Opaque GPUI window handle for the *GpuiMac push wrappers; 0 until the
  // bridge is live. Exposed for the per-feature controllers this view owns
  // (downloads / history / palette / account), which push their own state.
  uintptr_t gpui_handle() const { return gpui_handle_; }
  void EnterGhostMode(const std::string& profile_key,
                      const std::string& tab_uuid,
                      const std::string& title,
                      const std::vector<uint8_t>& favicon_png);
  void ClearGhostMode();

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

  // Opens `url` at `target` ("new_tab" opens a tab, anything else loads in
  // the current tab), routing through the transplanted foreign-profile
  // browser when a cross-profile space is shown. Shared by the navigate flow
  // and the palette controller's suggestion-chosen path.
  void OpenGpuiUrl(const std::string& target, const GURL& url);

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
  bool CanActivate() const override;
  void GetAccessiblePanes(std::vector<views::View*>* panes) override;
  bool AcceleratorPressed(const ui::Accelerator& accelerator) override;

  // BrowserView's version casts the layout manager to BrowserViewLayout —
  // undefined behavior with our custom layout (a crash on opening any native
  // sheet). Position dialogs against the GPUI content bounds.
  web_modal::WebContentsModalDialogHost* GetWebContentsModalDialogHost()
      override;

  // Find in page is an owned surface (docs/surfaces.md): the Browser's
  // FindBarController drives Tangent's FindBar, which publishes the find as a
  // card on the searched tab. No stock FindBarHost widget is ever created.
  std::unique_ptr<FindBar> CreateFindBar() override;

  // Keep sidebar titles live (BrowserView only syncs on strip mutations).
  void OnTabChangedAt(tabs::TabInterface* tab,
                      TabChangeType change_type) override;
  void OnTabPinnedStateChanged(tabs::TabInterface* tab, int index) override;

 private:
  friend class TangentMediaController;
  // The view that runs Tangent's commands for this one: itself when it has a
  // GPUI chrome, the visible viewport for an internal owner, else nullptr.
  TangentBrowserView* TangentCommandTarget();
  void InitializeWorkspaceViewport(bool allow_missing_gpui_for_testing = false);
  bool InitGpuiBridge();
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
  void InstallCustomLayoutManager();

  // Single recompute point for AppKit-level mouse interception by the GPUI
  // host NSView. Every reason to intercept ORs in here so one feature's
  // "off" path can never clobber another's intercept state.
  void UpdateGpuiMouseIntercept();

  // True while a Peek overlay is attached and `point` (view-local) lies over
  // GPUI-owned Peek chrome: inside the island but outside the Peek's page
  // rect. Those presses route to GPUI (scrim dismiss, Peek bar, margin
  // controls); page-rect presses stay with the Peek's native web view.
  bool PeekChromeClaimsPoint(const gfx::Point& point) const;

  // Routes keyboard input to GPUI while one of its text/panel surfaces is
  // open (palette, inline rename, history / downloads
  // library): key events only reach the views tree (and OnKeyEvent's GPUI
  // forwarding) while a views view is focused, and the island mouse intercept
  // keeps the surface's controls clickable. ReleaseKeyboardFromGpui is the
  // inverse: key routing + focus return to the active web contents.
  void GrabKeyboardForGpui();
  void ReleaseKeyboardFromGpui();

  // TangentChromePane's keyboard edges, pushed to GPUI.
  void OnChromeKeyboard(bool held);
  // TangentPagePane's focus: the displayed page takes the keyboard.
  void FocusDisplayedPage();

  // Drives one GPUI frame; called at display cadence (the display link, or
  // frame_timer_ as the fallback).
  void OnFrameTick();

  // Rebinds loading observation to the workspace service's DISPLAYED
  // WebContents (space or favorites host), mirroring SyncZoomToGpui's
  // effective-tab observer seam, and pushes load edges to GPUI.
  void SyncDisplayedLoadingToGpui();
  void OnDisplayedLoadingChanged(bool loading, bool is_reload);

  // The COMMITTED space this viewport presents — a pure read of the
  // workspace service's presentation map (empty until the first selection
  // commits; callers fail closed) — and that space's profile (may differ
  // from browser()->profile(); the viewport Browser is only a shell).
  std::string ActiveSpaceIdString();
  Profile* ActiveSpaceProfile();
  // The identity GPUI should paint: the pending selection target while a
  // selection is in flight (identity-only "loading" rendering), else the
  // committed space. Never used for command routing.
  std::string DisplayedSpaceIdString();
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
  void OnPresentationRefreshed(workspace::RefreshOutcome outcome);

  // GPUI event handlers.
  void HandleTabSelected(workspace::TabTarget target);
  void HandleTabClosed(workspace::TabTarget target);
  void HandleTabFavoriteSet(workspace::TabTarget target, bool favorite);
  void HandleTabMuteToggled(workspace::TabTarget target);
  // Moves the tab in front of `before` (a tab of the same host), or to the
  // end of the host's model when `before` is nullopt.
  void HandleTabReordered(workspace::TabTarget target,
                          std::optional<workspace::TabId> before);
  // Split View (Approach A: native MultiContentsView). GPUI emits
  // `split_create`
  // (`other` = the tab uuid to split the ACTIVE tab with) and `split_close`.
  // Same profile + same window only.
  void HandleSplitCreate(workspace::TabTarget target);
  void HandleSplitClose(workspace::TabTarget target);
  void ScheduleTabStripProjectionSync();
  void RunTabStripProjectionSync();
  // Hide Chrome's per-pane mini-toolbars while a split is active so GPUI owns
  // the split chrome; re-applied on each OnSplitTabChanged (a one-shot won't
  // stick — UpdateContentsBorderAndOverlay re-shows them on theme/active
  // change).
  void SuppressNativeSplitChrome();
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
  // For a HIDDEN HOST view only: posts one deferred task that calls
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
  void HandleNavigate(const std::string& target, const std::string& input);
  // Creates a new WebContents in an explicit logical space and records that
  // attribution before remounting. New-tab ownership must never be inferred
  // from the physical viewport shell or a process-global active space.
  void MaterializeGpuiUrlInSpace(Browser* owner,
                                 const std::string& space_id,
                                 const GURL& url,
                                 const base::Uuid& saved_guid = base::Uuid());
  // `before` (optional) names the space-folder row the new saved row lands
  // in front of; nullopt appends.
  void HandleTabSaveRequested(
      workspace::TabTarget target,
      std::optional<TangentSavedTabBridge::InsertBefore> before);
  void HandleSavedTabRemoved(workspace::SavedTarget target);
  void HandleSavedTabActivated(workspace::SavedTarget target);
  void HandleSavedTabUnloaded(workspace::SavedTarget target);
  void HandleSavedTabFavoriteChanged(workspace::SavedTarget target,
                                     bool favorite);
  // Favorites drag-reorder: one BookmarkModel::Move within the profile's
  // Favorites folder (child order is THE favorites order), in front of the
  // favorite `before` names or last.
  void HandleFavoriteReordered(
      workspace::SavedTarget target,
      std::optional<TangentSavedTabBridge::InsertBefore> before);
  // Saved-tab folders. Create mints a "New Folder" at the end of the space's
  // folder and immediately opens the GPUI inline rename for it (when the
  // space is this window's active space). Renamed commits the inline rename.
  // MovedToFolder moves a row into `folder_id` ("" = the space folder root)
  // in front of the optional `before` sibling — folder drops and
  // folder-aware sibling reorders both land here.
  void HandleSavedFolderCreate(workspace::ProfileKey profile_key,
                               const std::string& space_id);
  void HandleSavedRenamed(workspace::SavedTarget target,
                          const std::string& name,
                          bool expect_folder);
  void HandleSavedTabMovedToFolder(
      workspace::SavedTarget target,
      const std::string& folder_id,
      std::optional<TangentSavedTabBridge::InsertBefore> before);
  void HandleReadingListAdd();
  void HandleReadingListOpen(const std::string& url);
  void HandleReadingListRemove(const std::string& url);
  void HandleReadingListMarkRead(const std::string& url, bool read);
  // Backs saved_tab_activated: focus the live materialization of `saved_guid`
  // if present, else open the saved row's own URL (the row is the sole URL
  // authority; the wire event carries only the durable id) and claim the new
  // contents as the materialization so it leaves Today. FAVORITE rows branch
  // into MaterializeOrActivateFavorite.
  void MaterializeOrActivateSavedTab(workspace::SavedTarget target);
  // Favorite activation resolves/materializes only in the profile's
  // FAVORITES host, then presents via the workspace SelectTab op.
  void MaterializeOrActivateFavorite(const TangentSavedTabBridge::Row& row,
                                     Profile* profile);
  // IDC_CLOSE_TAB (Cmd+W / menu Close Tab) interception: persistent tabs
  // UNLOAD instead of closing. A saved or favorite materialization unbinds
  // back to its durable row (HandleSavedTabUnloaded); the row persists in
  // its BookmarkModel folder. Plain tabs return false so Chrome's default
  // close runs.
  bool MaybeUnloadPersistentTabOnClose();
  // Opens Chrome's PageInfo bubble for the page the request names, anchored
  // at the sender's rect (the bar's security marker) or the site controls.
  void HandleSiteSettingsRequested(const base::DictValue& event);
  // Persists a space theme edit ({space_id, colors[], grain, appearance})
  // into the registry and fans the rail refresh out to every window.
  void HandleSpaceThemeChanged(const base::DictValue& event);
  // Reader mode: distill the EFFECTIVE active tab into the
  // chrome-distiller:// reading view, or exit back to the article.
  void HandleReaderToggle();
  // OnGpuiEvent dispatch-table targets, one per GPUI event type (uniform
  // `const base::DictValue&` signature). Thin: extract fields, then
  // delegate to the Handle* methods above (one-liners stay inline).
  void DispatchGpuiEvent(std::string_view type,
                         const base::DictValue& event) override;
  void OnEventKeyboardClaimChanged(const base::DictValue& event);
  void OnEventPaletteClosed(const base::DictValue& event);
  void OnEventChromeFocusReleased(const base::DictValue& event);
  void OnEventPaletteQuery(const base::DictValue& event);
  void OnEventPaletteSuggestionChosen(const base::DictValue& event);
  void OnEventTabSelected(const base::DictValue& event);
  void OnEventSpaceSelected(const base::DictValue& event);
  void OnEventTabClosed(const base::DictValue& event);
  void OnEventSpaceCreateSubmitted(const base::DictValue& event);
  void OnEventSpaceCreateCancelled(const base::DictValue& event);
  void OnEventSpaceDraftOpened(const base::DictValue& event);
  void OnEventSpaceDraftClosed(const base::DictValue& event);
  void OnEventProfileCreateRequested(const base::DictValue& event);
  void OnEventProfileCreationSheetOpened(const base::DictValue& event);
  void OnEventProfileCreationSheetClosed(const base::DictValue& event);
  void OnEventSpaceRenameRequested(const base::DictValue& event);
  void OnEventSpaceMenuRequested(const base::DictValue& event);
  void OnEventTabSaveRequested(const base::DictValue& event);
  void OnEventSavedTabActivated(const base::DictValue& event);
  void OnEventSavedTabUnloaded(const base::DictValue& event);
  void OnEventSavedTabRemoved(const base::DictValue& event);
  void OnEventSavedTabFavoriteChanged(const base::DictValue& event);
  void OnEventFavoriteReordered(const base::DictValue& event);
  void OnEventSavedFolderCreate(const base::DictValue& event);
  void OnEventSavedFolderContextRequested(const base::DictValue& event);
  void OnEventSavedTabContextRequested(const base::DictValue& event);
  void OnEventSavedFolderIconChanged(const base::DictValue& event);
  void OnEventSavedFolderDeleteConfirmed(const base::DictValue& event);
  void OnEventSavedFolderRenamed(const base::DictValue& event);
  void OnEventSavedTabRenamed(const base::DictValue& event);
  void OnEventSavedTabMovedToFolder(const base::DictValue& event);
  void OnEventReadingListAdd(const base::DictValue& event);
  void OnEventReadingListOpen(const base::DictValue& event);
  void OnEventReadingListRemove(const base::DictValue& event);
  void OnEventReadingListMarkRead(const base::DictValue& event);
  void OnEventSpaceRenamed(const base::DictValue& event);
  void OnEventTabRenameRequested(const base::DictValue& event);
  void OnEventTabRenamed(const base::DictValue& event);
  void OnEventSpaceIconChanged(const base::DictValue& event);
  void OnEventSidebarResizeStarted(const base::DictValue& event);
  void OnEventSidebarResizeEnded(const base::DictValue& event);
  void OnEventTransientUiOpened(const base::DictValue& event);
  void OnEventTransientUiClosed(const base::DictValue& event);
  void OnEventSiteMenuGlass(const base::DictValue& event);
  void OnEventNavigate(const base::DictValue& event);
  void OnEventNavBack(const base::DictValue& event);
  void OnEventNavForward(const base::DictValue& event);
  void OnEventNavReload(const base::DictValue& event);
  void OnEventPeekDismissed(const base::DictValue& event);
  void OnEventFavoriteDemoted(const base::DictValue& event);
  void OnEventPeekPromoted(const base::DictValue& event);
  void OnEventPeekNavBack(const base::DictValue& event);
  void OnEventPeekNavForward(const base::DictValue& event);
  void OnEventPeekNavReload(const base::DictValue& event);
  // The attached Peek's controller, or null when `event` names a Peek
  // this viewport is not currently presenting. Staleness is the point:
  // a command from a viewport that has since parked or lost the claim
  // must be rejected, never applied to whatever is displayed now.
  content::NavigationController* AttachedPeekController(
      const base::DictValue& event);
  void OnEventZoomReset(const base::DictValue& event);
  void OnEventReaderToggle(const base::DictValue& event);
  void OnEventHaptic(const base::DictValue& event);
  void OnEventMediaControl(const base::DictValue& event);
  void OnEventMediaTabSelected(const base::DictValue& event);
  void OnEventTabReordered(const base::DictValue& event);
  void OnEventTabFavoriteSet(const base::DictValue& event);
  void OnEventTabContextRequested(const base::DictValue& event);
  void OnEventTabMuteToggled(const base::DictValue& event);
  void OnEventSplitCreate(const base::DictValue& event);
  void OnEventSplitClose(const base::DictValue& event);
  void OnEventBrowserCommand(const base::DictValue& event);
  void OnEventExtensionsManage(const base::DictValue& event);
  void OnEventSiteSettingsRequested(const base::DictValue& event);
  void OnEventExtensionContextRequested(const base::DictValue& event);
  void OnEventExtensionPinToggled(const base::DictValue& event);
  void OnEventHistoryClosed(const base::DictValue& event);
  void OnEventHistoryQuery(const base::DictValue& event);
  void OnEventHistoryOpen(const base::DictValue& event);
  void OnEventHistoryDelete(const base::DictValue& event);
  void OnEventDownloadsOpened(const base::DictValue& event);
  void OnEventDownloadsClosed(const base::DictValue& event);
  void OnEventDownloadsQuery(const base::DictValue& event);
  void OnEventDownloadsOpen(const base::DictValue& event);
  void OnEventDownloadsRemove(const base::DictValue& event);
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

  // Runs an extension action clicked in the GPUI strip: ExtensionActionRunner::
  // RunAction on the active tab, then (if it returns kShowPopup or the action
  // HasPopup) shows the extension popup as a native Views bubble. `event` is
  // the extension_action_clicked payload; its x/y/w/h carry the clicked GPUI
  // action button's window-local logical-px rect, used to anchor the popup
  // directly under the button.
  void HandleExtensionActionClicked(const base::DictValue& event);
  void OnExtensionPopupShown(extensions::ExtensionHost* popup_host);
  // Closes the currently-open extension action popup, if any (toggle / Escape).
  void CloseExtensionPopup();

  // Toggle native video Picture-in-Picture for the active tab.
  void HandlePipToggle();

  // Space context menu (Task 3).
  void ShowSpaceContextMenu(const std::string& space_id);
  void ShowSavedFolderContextMenu(workspace::SavedTarget target);
  void ShowSavedTabContextMenu(workspace::SavedTarget target);
  void ShowExtensionContextMenu(const std::string& extension_id);
  void ShowTabContextMenu(workspace::TabTarget target);

  // ui::SimpleMenuModel::Delegate:
  bool IsCommandIdChecked(int command_id) const override;
  bool IsCommandIdEnabled(int command_id) const override;
  void ExecuteCommand(int command_id, int event_flags) override;

  // ToolbarActionsModel::Observer: extension toolbar actions changed (added,
  // removed, badge/icon updated, or the pinned set changed) — re-push the GPUI
  // action strip. OnToolbarActionsModelShutdown drops the observed pointer.
  void OnToolbarActionAdded(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionRemoved(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionUpdated(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarModelInitialized() override;
  void OnToolbarPinnedActionsChanged() override;
  void OnToolbarActionsModelShutdown() override;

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
  // The pass itself. Tests that must observe the result without draining the
  // task queue can call this directly.
  static void SyncTabsToAllWindowsNow();
  static void SyncSavedTabsToAllWindows();

  // Re-pushes geometry + state to a window fronted by a cross-profile space
  // switch (it may have been hidden with stale geometry, or be brand new
  // with the default sidebar width).
  void ResyncAfterSpaceSwitch(int sidebar_width);

  // Layout placeholder marking where the GPUI NSView (managed in the mac
  // bridge) lives; paints nothing itself.
  raw_ptr<views::View> gpui_host_ = nullptr;

  // The chrome's and the page's views focus stops for pane cycling, and the
  // chrome's node in Chromium's accessibility tree (tangent_keyboard_panes.h).
  raw_ptr<TangentChromePane> chrome_pane_ = nullptr;
  raw_ptr<TangentPagePane> page_pane_ = nullptr;

  // Invisible Views anchor whose bounds mirror the clicked GPUI extension
  // tile. Supplying this before ExtensionPopup construction avoids showing a
  // whole-window-anchored bubble and moving it afterward.
  raw_ptr<views::View> extension_popup_anchor_ = nullptr;

  // The native Peek scrim layer (owned by the view tree; see peek_scrim()).
  // Created in AddedToWidget after the transplant and dock endpoints.
  raw_ptr<TangentPeekScrimView> peek_scrim_ = nullptr;

  // The open extension action popup (ExtensionPopup is a View). ViewTracker
  // auto-nulls when the popup Widget/View is destroyed, so the raw handle can
  // never dangle. `extension_popup_action_id_` is the action whose popup is
  // showing, for click-to-toggle. Only set on Mac (the only GPUI path).
  views::ViewTracker extension_popup_tracker_;
  std::string extension_popup_action_id_;
  base::TimeTicks extension_popup_started_;
  gfx::Rect gpui_content_bounds_;
  std::optional<PeekGeometryReceipt> gpui_peek_geometry_;
  std::optional<PeekPresentationReceipt> gpui_peek_presentation_;
  std::optional<PeekProjectionReceipt> gpui_peek_projection_;

  // GPUI-computed window-drag dead zones in BrowserView coordinates
  // (top-down DIP). Consulted by NonClientHitTest; pushed (deduped) by
  // OnEventWindowDragZones, empty whenever overlays/gestures/animations are
  // live or in fullscreen.
  std::vector<gfx::RectF> window_drag_zones_;
  raw_ptr<TangentBrowserViewLayout> tangent_layout_ = nullptr;

  // Opaque handle to the GPUI window (TangentWindowHandle in tangent-ui).
  uintptr_t gpui_handle_ = 0;

  // While the palette is open, key events are forwarded to GPUI.
  bool gpui_wants_keys_ = false;

  // While a GPUI-owned transient menu is open, AppKit forwards pointer input
  // over the web-content island too so the first outside click can dismiss it.
  bool gpui_transient_ui_open_ = false;

#if BUILDFLAG(IS_MAC)
  // Streams the active tab's composited frames (IOSurfaces) into GPUI while
  // the site menu's glass surface is visible, so its backdrop blur samples
  // live page pixels. Created lazily on first open; Stop()ed on close.
  std::unique_ptr<TangentContentFrameCapturer> content_frame_capturer_;

  void StartContentFrameCapture();
  void StopContentFrameCapture();
  void OnContentFrameCaptured(IOSurfaceRef io_surface);
#endif

  bool ghost_active_ = false;
  // BrowserView registers every TangentBrowserView with its own Browser's
  // TabStripModel in the base constructor. Internal kSpace/kFavoritesHost
  // Browsers have headless TangentBrowserViews (AddedToWidget calls the base
  // implementation before its headless early return), so their inherited
  // observation is the one owner that drives the coalesced all-window tab
  // projection. Visible viewports never subscribe to other hosts' models.
  bool tab_strip_projection_sync_pending_ = false;

  // Structural keep-alive for the synchronous model detach/insert performed
  // by the shared-tab-pool handoff. See tab_handoff_in_progress().
  bool tab_handoff_in_progress_ = false;

  // True for internal (space-host) Browsers: this window must never be
  // ordered into the window server or become key. Creation-time role
  // identity; see is_headless_home_browser().
  bool headless_home_browser_ = false;

  // Stable process-lifetime identity of this physical user viewport. Empty
  // for internal presenter/parking Browsers, which are never viewports.
  std::string viewport_id_;

  // While the sidebar resize handle is being dragged (GPUI emits
  // sidebar_resize_started/_ended), mouse events are forwarded to GPUI even
  // inside the content bounds so the drag keeps tracking over web content.
  bool sidebar_resizing_ = false;

  // True while this window shows the zero-tab empty state (frost + pinned
  // palette); the palette is retired on the transition back to non-empty.
  bool empty_state_ = false;

  // Last-pushed HTML5 fullscreen state of the effective active tab (polled on
  // the frame tick; drives GPUI's chrome-hide).
  bool last_fullscreen_ = false;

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

  // GPUI redraws only when ticked; Chromium owns the cadence. The cadence is
  // the DISPLAY's: a CVDisplayLink callback on this thread at vsync phase
  // — a free-running 120Hz timer beat
  // against the panel's refresh and delivered two ticks to one refresh and
  // none to the next. The timer remains only as the fallback when no display
  // link can be had for the window's display.
  base::RepeatingTimer frame_timer_;
#if BUILDFLAG(IS_MAC)
  scoped_refptr<ui::DisplayLinkMac> display_link_;
  std::unique_ptr<ui::VSyncCallbackMac> vsync_callback_;
  int64_t display_link_display_id_ = display::kInvalidDisplayId;
  // Ticks since the display link's display was last re-checked against the
  // window's (a window dragged to another monitor must follow ITS vsync).
  uint32_t ticks_since_display_check_ = 0;
  base::TimeTicks last_vsync_frame_;
  void OnVSync(ui::VSyncParamsMac params);
  // (Re)arm the frame clock for the window's current display: the display
  // link when available, else the 120Hz timer.
  void StartFrameClock();
#endif
  // Last CONFIDENT URL-strip color pushed (packed RGBA) and the tab it was
  // sampled from. Mid-load — between navigation start and the new document's
  // first paint — neither the document background nor a theme-color is
  // available; re-pushing this instead of 0 keeps the strip from flashing
  // neutral on every same-tab navigation/reload. Keyed by the TANGENT TAB
  // ID. Only ever
  // read for the matching tab, so no pruning is needed.
  struct StripColorHold {
    base::Uuid tab_id;
    uint32_t packed = 0;
  };
  // ONE derivation for every strip the frame paints as a page card's cap:
  // the window bar (SyncTabsToGpui) and the Peek bar (SyncPeeksToGpui).
  // Returns 0xRRGGBBAA (alpha forced 0xFF) or 0 = unknown; `hold` is the
  // per-surface "last confident colour" memory described above.
  static uint32_t ResolveStripColor(content::WebContents* contents,
                                    StripColorHold* hold);
  StripColorHold url_strip_color_hold_;
  StripColorHold peek_strip_color_hold_;

  // Loading observation is re-pointed to DisplayedContents on every coherent
  // presentation/tab sync. The frame tick remains a cheap fallback sampler,
  // while DidStartNavigation authoritatively classifies primary-main-frame
  // reloads before DidStartLoading pushes the matching load edge.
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
  // The per-profile extension toolbar model this window observes for action
  // add/remove/badge/pin changes; OnToolbarActionsModelShutdown covers the
  // reverse (model-first) order.
  base::ScopedObservation<ToolbarActionsModel, ToolbarActionsModel::Observer>
      toolbar_actions_model_observation_{this};

  // The active tab's ZoomController, observed so OnZoomChanged re-pushes the
  // per-site zoom percent to GPUI on Cmd+= / Cmd+- / Cmd+0 (no tab change fires
  // for a pure zoom change). Re-pointed on active-tab change in SyncZoomToGpui;
  // OnZoomControllerDestroyed covers the reverse (controller-first) order.
  base::ScopedObservation<zoom::ZoomController, zoom::ZoomObserver>
      zoom_controller_observation_{this};

#if !defined(OFFICIAL_BUILD)
  // Dev-only synthetic input (--tangent-test-input): polls a command file and
  // replays mouse events through OnMouseEvent — the exact path real input
  // takes past AppKit — so the chrome can be exercised autonomously. It is
  // absent from official builds because the command file is intentionally
  // writable by local test tooling.
  void PollTestInput();
  base::RepeatingTimer test_input_timer_;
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
  // Hi-res favicon supply for the tab/saved-tab pushes: per-host async
  // FaviconService lookup + page icon download, cached; created just before
  // the first syncs so they schedule lookups immediately.
  std::unique_ptr<TangentFaviconController> favicon_controller_;
  std::unique_ptr<TangentHistoryController> history_controller_;
  std::unique_ptr<TangentMediaController> media_controller_;
  std::unique_ptr<TangentPaletteAutocompleteController> palette_controller_;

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

  // Space context menu state (must outlive the async menu run).
  std::unique_ptr<ui::SimpleMenuModel> space_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> space_profile_menu_model_;
  std::unique_ptr<views::MenuRunner> space_menu_runner_;
  std::string menu_target_space_id_;
  workspace::ProfileKey menu_target_space_profile_key_;
  std::optional<workspace::SavedTarget> menu_target_saved_;
  std::string menu_target_extension_id_;
  base::WeakPtr<Profile> menu_target_extension_profile_;
  // Captured before the native menu's nested run loop. Commands re-resolve the
  // live pointer and reject it unless this complete runtime identity still
  // matches; storing the halves separately would permit an impossible pair.
  std::optional<workspace::TabTarget> menu_target_tab_;
  // Maps a profile-submenu command id -> profile_key (directory basename).
  std::map<int, std::string> menu_profile_targets_;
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
