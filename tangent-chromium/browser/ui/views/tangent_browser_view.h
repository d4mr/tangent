// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_

#include <map>
#include <memory>
#include <optional>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "base/values.h"
#include "build/build_config.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "components/zoom/zoom_observer.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/menus/simple_menu_model.h"
#include "ui/views/view_tracker.h"

#if BUILDFLAG(IS_MAC)
#include <IOSurface/IOSurfaceRef.h>
#endif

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

class TangentAccountController;
class TangentBrowserViewLayout;
class TangentDownloadsController;
class TangentFaviconController;
class TangentHistoryController;
class TangentPaletteAutocompleteController;
class TransplantController;
class ReadingListBridge;
struct PresenterTransactionResult;
#if BUILDFLAG(IS_MAC)
class TangentContentFrameCapturer;
#endif

// Extends BrowserView with GPUI browser chrome.
class TangentBrowserView : public BrowserView,
                           public ui::SimpleMenuModel::Delegate,
                           public TangentSavedTabBridge::Observer,
                           public zoom::ZoomObserver,
                           public ToolbarActionsModel::Observer {
  METADATA_HEADER(TangentBrowserView, BrowserView)

 public:
  explicit TangentBrowserView(Browser* browser);
  TangentBrowserView(const TangentBrowserView&) = delete;
  TangentBrowserView& operator=(const TangentBrowserView&) = delete;
  ~TangentBrowserView() override;

  views::View* gpui_host() { return gpui_host_; }
  views::View* extension_popup_anchor() { return extension_popup_anchor_; }

  // The NativeViewHost hosting a transplanted foreign-profile tab's NSView
  // (Phase 1 view-transplant). Null until the controller is created; the
  // layout positions it at the GPUI island rect. See
  // tangent_content_transplant.
  views::View* transplant_content_host();

  // Called from the FFI callback when GPUI reports where web content goes.
  void SetGpuiContentBounds(const gfx::Rect& bounds, int corner_radius);
  const gfx::Rect& GetGpuiContentBounds() const { return gpui_content_bounds_; }

  // Called when GPUI sends an event (tab click, navigate, palette state).
  void OnGpuiEvent(const std::string& event_json);

  // Push the tab strip state to GPUI (global tabs + this window's active).
  void SyncTabsToGpui();

  // Push the space registry to GPUI (spaces rail + active space).
  void SyncSpacesToGpui();

  // Push this profile's saved tabs (each of its spaces' SavedTabGroups) to
  // GPUI. The sidebar filters to the active space.
  void SyncSavedTabsToGpui();

  // Push the active space's archive list (recoverable closed tabs) to GPUI.
  // Piggybacks on SyncSavedTabsToGpui so it refreshes on every saved-tab push.
  void SyncArchivedTabsToGpui();

  // Push the displayed space profile's reading list (Chromium's per-profile
  // synced ReadingListModel) to GPUI, newest-first. Driven by the per-window
  // ReadingListBridge on model load and on every entry change.
  void SyncReadingListToGpui();

  // Push the displayed space's Notes (per-space quick capture, persisted in
  // User Data/TangentNotes.json) to GPUI, newest-created first. Piggybacks on
  // SyncSpacesToGpui so it refreshes at init and on every space switch /
  // transplant; also called directly after a note mutation.
  void SyncNotesToGpui();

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
  // re-pushes the action strip. Called after every space switch — including
  // the async EnsureHiddenBrowser attach, where the foreign profile may only
  // just have loaded — so badge/install updates keep flowing from the
  // profile whose actions are shown. Same-profile spaces resolve to the
  // window's own profile: identical behavior to before.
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

  TangentBrowserViewLayout* GetTangentLayout() { return tangent_layout_; }

  // Ghost viewport: shown when another window took this window's last tab.
  // The window stays open (Browser::TabStripEmpty checks ghost_active())
  // rendering a bring-back UI in GPUI instead of web content.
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
  void EnterGhostMode(const std::string& tab_uuid, const std::string& title);
  void ClearGhostMode();

  // The WebContents whose URL bar / nav state this window reflects: the
  // transplanted foreign-profile tab when a cross-profile space is shown, else
  // GetActiveWebContents() (this window's own active tab).
  content::WebContents* EffectiveActiveWebContents();

  // Browser that owns EffectiveActiveWebContents(). Normally browser(); while
  // a foreign-profile tab is transplanted this is its tagged headless home.
  // BrowserCommandController uses it as the generic command-routing target.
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
  void OpenGpuiUrl(const std::string& target,
                   const GURL& url,
                   const base::Uuid& saved_guid = base::Uuid());

  // Headless home browser (docs/tab-model.md: internal hosts are
  // non-presentable). The hidden
  // per-profile home Browser created by
  // TransplantController::ResolveOrCreateHiddenBrowser must NEVER reach the
  // window server: tiling WMs (AeroSpace) manage every listed window, so any
  // placement trick gets the "hidden" window tiled straight back on-screen
  // and focused. Marking the view headless makes the window OBJECT refuse:
  // Show()/ShowInactive()/Activate() no-op and CanActivate() is false, so no
  // Chromium entry point — Navigate's ScopedBrowserShower, Browser::
  // ActivateContents on renderer window.focus(), AppController's
  // ActivateBrowser on app reactivation, tab restore — can order the NSWindow
  // in or make it key. Set once at creation, before the first tab insert;
  // never cleared (a hidden home browser never becomes a user window).
  // Also tears down the GPUI bridge AddedToWidget already created (frame
  // timer, wgpu renderer, the registered GPUI window whose active_tab_id
  // would mark the displayed foreign tab "viewed elsewhere" in every visible
  // window's sidebar): a headless home never runs a GPUI instance.
  void MarkHeadlessHomeBrowser();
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

  // Native split (Approach A): react to MultiContentsView split add/visuals/
  // contents/remove. Drives the stock views path, mirrors ratio/active into the
  // registry SpaceSplit, suppresses the native mini-toolbars, and re-pushes the
  // sidebar grouping.
  void OnSplitTabChanged(const SplitTabChange& change) override;

  // Focus-the-omnibox paths that don't go through the command layer (e.g.
  // focus restoration after tab open) must not focus a hidden omnibox.
  void SetFocusToLocationBar(bool is_user_initiated) override;

  // Headless home browsers refuse every show/activate entry point (see
  // MarkHeadlessHomeBrowser); pass-through for normal windows.
  void Show() override;
  void ShowInactive() override;
  void Activate() override;
  bool CanActivate() const override;

  // BrowserView's version casts the layout manager to BrowserViewLayout —
  // undefined behavior with our custom layout (a crash on opening any native
  // sheet). Position dialogs against the GPUI content bounds.
  web_modal::WebContentsModalDialogHost* GetWebContentsModalDialogHost()
      override;

  // Tangent zeroes the native toolbar/location bar, so BrowserView's default
  // (which anchors the find bar to the location bar) has nothing to anchor to.
  // Anchor the find pill to the GPUI content island's top-right corner instead.
  gfx::Rect GetFindBarBoundingBox() const override;

  // Keep sidebar titles live (BrowserView only syncs on strip mutations).
  void OnTabChangedAt(tabs::TabInterface* tab,
                      int index,
                      TabChangeType change_type) override;
  void OnTabPinnedStateChanged(tabs::TabInterface* tab, int index) override;

 private:
  void InitGpuiBridge();
  // Runs after Chromium has finished constructing the Browser window and its
  // synchronous session-restore pass. AddedToWidget is too early for Browser
  // creation, presenter resolution, or BrowserWindowFeatures rebinding: those
  // operations can re-enter a half-built BrowserActions/page-action tree.
  void FinishStartupInitialization();
  void InstallCustomLayoutManager();
  void RefreshDisplayContext();

  // Single recompute point for AppKit-level mouse interception by the GPUI
  // host NSView. Every reason to intercept ORs in here so one feature's
  // "off" path can never clobber another's intercept state.
  void UpdateGpuiMouseIntercept();

  // Routes keyboard input to GPUI while one of its text/panel surfaces is
  // open (palette, inline rename, boost editor, notes, history / downloads
  // library): key events only reach the views tree (and OnKeyEvent's GPUI
  // forwarding) while a views view is focused, and the island mouse intercept
  // keeps the surface's controls clickable. ReleaseKeyboardFromGpui is the
  // inverse: key routing + focus return to the active web contents.
  void GrabKeyboardForGpui();
  void ReleaseKeyboardFromGpui();

  // Drives one GPUI frame; called by frame_timer_ at display cadence.
  void OnFrameTick();

  // The space this window shows (derives + caches the default on first use)
  // and that space's profile (may differ from browser()->profile() while a
  // foreign space is displayed via transplant).
  std::string ActiveSpaceIdString();
  Profile* ActiveSpaceProfile();

  // Mounts one logical space into this viewport's profile presenter. The
  // compatibility NativeViewHost displays only the selected presenter's
  // native view; Browser ownership, command routing, extensions, and the
  // complete ordered tab collection all remain on the presenter.
  void MountDisplayedSpace(Profile* profile,
                           const std::string& space_id,
                           bool commit_selection = false);
  void OnPresenterMountCompleted(const std::string& expected_space_id,
                                 bool commit_selection,
                                 PresenterTransactionResult result);

  // GPUI event handlers.
  void HandleTabSelected(const std::string& tab_id);
  // Selects the tab at `visible_index` in GPUI's display order (pinned
  // favorites grid first, then the regular list, from the committed space
  // host); -1 selects the last. Backs Cmd+1..9.
  void SelectVisibleTabAtIndex(int visible_index);
  void HandleTabClosed(const std::string& tab_id);
  // Archive: snapshot {url,title,favicon} into the space registry's archive
  // list then close the tab; reopen re-opens the URL and drops the record.
  void HandleTabArchived(const std::string& tab_id);
  void HandleReopenArchived(size_t index);
  void HandleTabPinToggled(const std::string& tab_id);
  void HandleTabMuteToggled(const std::string& tab_id);
  void HandleTabReordered(const std::string& tab_id, int to_index);
  // Split View (Approach A: native MultiContentsView). GPUI emits
  // `split_create`
  // (`other` = the tab uuid to split the ACTIVE tab with) and `split_close`.
  // Same profile + same window only.
  void HandleSplitCreate(const std::string& other_tab_id);
  void HandleSplitClose();
  // Hide Chrome's per-pane mini-toolbars while a split is active so GPUI owns
  // the split chrome; re-applied on each OnSplitTabChanged (a one-shot won't
  // stick — UpdateContentsBorderAndOverlay re-shows them on theme/active
  // change).
  void SuppressNativeSplitChrome();
  void HandleSpaceSelected(const std::string& space_id);

  // Recompute the DISPLAYED SPACE's empty state from its resolved tab
  // partition (NOT the shared strip: the per-profile TabStripModel holds
  // every space's tabs, so "strip empty" misses a space going empty while
  // other spaces still have tabs — closing a space's last tab used to show
  // whatever cross-space tab the model auto-activated). Enters/exits the
  // Landing empty state accordingly. Called from HandleSpaceSelected and
  // (post-Reconcile, deferred) from OnTabStripModelChanged.
  void UpdateSpaceEmptyState();
  // Reconciles the physical viewport from the committed permanent space host.
  // This is the only normal tab-strip transition path allowed to attach or
  // detach the native WebContents view. Selection, Landing, URL/nav state,
  // Today, and Saved are all projected after the attachment matches the
  // host's current active tab.
  void ReconcileCommittedPresentationFromHost();
  // No-NTP invariant for INHERITED tabs: a restored session can carry a tab
  // whose REAL (committed) URL is chrome://newtab — restored entries bypass
  // BrowserURLHandler rewrites, and on a regular profile that URL has no
  // WebUI (NewTabUIConfig only serves incognito/guest), so the load can
  // never succeed and every retry re-logs "Requested load of
  // chrome://newtab/ for incorrect profile type". Lands any such tab on
  // about:blank, replacing the poisoned entry. Idempotent; called from the
  // deferred strip-change task so restored inserts are covered.
  void SanitizeInheritedNewTabs();
  // Headless homes only: closes the blank infrastructure placeholder tab
  // (created by ResolveOrCreateHiddenBrowser so the widget/NSView realizes)
  // once the home owns at least one real tab. Runs from the deferred
  // strip-change task; a no-op everywhere else.
  void CloseHomePlaceholderIfRedundant();
  void HandleCreateSpace();
  void HandleNavigate(const std::string& target, const std::string& input);
  // Creates a new WebContents in an explicit logical space and records that
  // attribution before remounting. New-tab ownership must never be inferred
  // from the physical viewport shell or a process-global active space.
  void MaterializeGpuiUrlInSpace(Browser* owner,
                                 const std::string& space_id,
                                 const GURL& url,
                                 const base::Uuid& saved_guid = base::Uuid());
  // `index` (optional) positions the new saved tab within the space's group.
  void HandleTabSaveRequested(const std::string& tab_id,
                              std::optional<int> index);
  void HandleSavedTabRemoved(const std::string& saved_id);
  void HandleSavedTabActivated(const std::string& saved_id,
                               const std::string& url);
  void HandleSavedTabUnloaded(const std::string& saved_id);
  void HandleSavedTabFavoriteChanged(const std::string& saved_id,
                                     bool favorite);
  void HandleReadingListAdd();
  void HandleReadingListOpen(const std::string& url);
  void HandleReadingListRemove(const std::string& url);
  void HandleReadingListMarkRead(const std::string& url, bool read);
  // Push the full BoostRegistry list (every origin + enabled + a one-line CSS
  // preview) to GPUI's Boosts library panel. Called when the library surface
  // opens (downloads_opened) and after any boost mutation (boost_saved /
  // boost_deleted) so the panel reconciles. MAC-guarded internally.
  void PushBoostsToGpui();
  void HandleNoteCreate();
  void HandleNoteSave(const std::string& id,
                      const std::string& title,
                      const std::string& body);
  void HandleNoteDelete(const std::string& id);
  // Backs saved_tab_activated: focus the live
  // materialization of `saved_guid` if present, else open `url` and claim it as
  // the materialization (SetSavedGuid) so it leaves Today.
  void MaterializeOrActivateSavedTab(const std::string& saved_guid,
                                     const std::string& url);
  // IDC_CLOSE_TAB (Cmd+W / menu Close Tab) interception: persistent tabs
  // UNLOAD instead of closing. A saved materialization snapshots back to its
  // unloaded saved row (HandleSavedTabUnloaded); a pinned favorite is first
  // recorded in the space's SavedTabGroup (so the favorite survives its
  // contents) and then unloaded through the same path. Plain tabs return
  // false so Chrome's default close runs.
  bool MaybeUnloadPersistentTabOnClose();
  // Opens Chrome's PageInfo bubble anchored at the top bar's site controls.
  void HandleSiteSettingsRequested();
  // Persists a space theme edit ({space_id, colors[], grain, appearance})
  // into the registry and fans the rail refresh out to every window.
  void HandleSpaceThemeChanged(const base::DictValue& event);
  // Reader mode: distill the EFFECTIVE active tab into the
  // chrome-distiller:// reading view, or exit back to the article.
  void HandleReaderToggle();
  // Boosts (per-origin CSS injection). Editor-open seeds the panel with the
  // active origin's boost; save/toggle/delete mutate BoostRegistry and
  // re-inject or reload the affected tab. Each takes the raw GPUI event.
  void HandleBoostEditorRequested(const base::DictValue& event);
  void HandleBoostSaved(const base::DictValue& event);
  void HandleBoostToggled(const base::DictValue& event);
  void HandleBoostDeleted(const base::DictValue& event);

  // OnGpuiEvent dispatch-table targets, one per GPUI event type (uniform
  // `const base::DictValue&` signature). Thin: extract fields, then
  // delegate to the Handle* methods above (one-liners stay inline).
  void OnEventPaletteOpened(const base::DictValue& event);
  void OnEventPaletteClosed(const base::DictValue& event);
  void OnEventPaletteQuery(const base::DictValue& event);
  void OnEventPaletteSuggestionChosen(const base::DictValue& event);
  void OnEventTabSelected(const base::DictValue& event);
  void OnEventSpaceSelected(const base::DictValue& event);
  void OnEventTabClosed(const base::DictValue& event);
  void OnEventTabArchived(const base::DictValue& event);
  void OnEventTabReopenArchived(const base::DictValue& event);
  void OnEventTabBringBack(const base::DictValue& event);
  void OnEventSpaceCreateRequested(const base::DictValue& event);
  void OnEventSpaceRenameRequested(const base::DictValue& event);
  void OnEventSpaceMenuRequested(const base::DictValue& event);
  void OnEventTabSaveRequested(const base::DictValue& event);
  void OnEventSavedTabActivated(const base::DictValue& event);
  void OnEventSavedTabUnloaded(const base::DictValue& event);
  void OnEventSavedTabRemoved(const base::DictValue& event);
  void OnEventSavedTabFavoriteChanged(const base::DictValue& event);
  void OnEventReadingListAdd(const base::DictValue& event);
  void OnEventReadingListOpen(const base::DictValue& event);
  void OnEventReadingListRemove(const base::DictValue& event);
  void OnEventReadingListMarkRead(const base::DictValue& event);
  void OnEventSpaceRenamed(const base::DictValue& event);
  void OnEventTabRenameRequested(const base::DictValue& event);
  void OnEventTabRenamed(const base::DictValue& event);
  void OnEventRenameEnded(const base::DictValue& event);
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
  void OnEventZoomReset(const base::DictValue& event);
  void OnEventReaderToggle(const base::DictValue& event);
  void OnEventHaptic(const base::DictValue& event);
  void OnEventTabReordered(const base::DictValue& event);
  void OnEventTabPinToggled(const base::DictValue& event);
  void OnEventTabContextRequested(const base::DictValue& event);
  void OnEventTabMuteToggled(const base::DictValue& event);
  void OnEventSplitCreate(const base::DictValue& event);
  void OnEventSplitClose(const base::DictValue& event);
  void OnEventGeneralCommand(const base::DictValue& event);
  void OnEventExtensionsManage(const base::DictValue& event);
  void OnEventSiteSettingsRequested(const base::DictValue& event);
  void OnEventExtensionContextRequested(const base::DictValue& event);
  void OnEventNoteCreate(const base::DictValue& event);
  void OnEventNoteOpen(const base::DictValue& event);
  void OnEventNoteFocusRequested(const base::DictValue& event);
  void OnEventNoteSave(const base::DictValue& event);
  void OnEventNoteDelete(const base::DictValue& event);
  void OnEventAccountSignin(const base::DictValue& event);
  void OnEventAccountSettings(const base::DictValue& event);
  void OnEventHistoryOpened(const base::DictValue& event);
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
  void ShowExtensionContextMenu(const std::string& extension_id);
  void ShowTabContextMenu(const std::string& tab_id, bool favorite);

  // ui::SimpleMenuModel::Delegate:
  bool IsCommandIdChecked(int command_id) const override;
  bool IsCommandIdEnabled(int command_id) const override;
  void ExecuteCommand(int command_id, int event_flags) override;

  // TangentSavedTabBridge::Observer. The profile bridge is the sole observer
  // of Chromium's SavedTabGroup service; views receive invalidations only.
  void OnTangentSavedTabsChanged() override;
  void OnTangentSavedTabsDestroyed() override;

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

  // Refresh the spaces rail of every window (the registry is global).
  static void SyncSpacesToAllWindows();
  // Tabs/saved tabs are pushed per-window (windows can host different
  // profiles); model changes fan out so every sidebar refreshes.
  static void SyncTabsToAllWindows();
  static void SyncSavedTabsToAllWindows();

  // Re-pushes geometry + state to a window fronted by a cross-profile space
  // switch (it may have been hidden with stale geometry, or be brand new
  // with the default sidebar width).
  void ResyncAfterSpaceSwitch(int sidebar_width);

  // Layout placeholder marking where the GPUI NSView (managed in the mac
  // bridge) lives; paints nothing itself.
  raw_ptr<views::View> gpui_host_ = nullptr;

  // Invisible Views anchor whose bounds mirror the clicked GPUI extension
  // tile. Supplying this before ExtensionPopup construction avoids showing a
  // whole-window-anchored bubble and moving it afterward.
  raw_ptr<views::View> extension_popup_anchor_ = nullptr;

  // The open extension action popup (ExtensionPopup is a View). ViewTracker
  // auto-nulls when the popup Widget/View is destroyed, so the raw handle can
  // never dangle. `extension_popup_action_id_` is the action whose popup is
  // showing, for click-to-toggle. Only set on Mac (the only GPUI path).
  views::ViewTracker extension_popup_tracker_;
  std::string extension_popup_action_id_;
  base::TimeTicks extension_popup_started_;
  gfx::Rect gpui_content_bounds_;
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

  // Structural keep-alive for the synchronous model detach/insert performed
  // by the shared-tab-pool handoff. See tab_handoff_in_progress().
  bool tab_handoff_in_progress_ = false;

  // True for hidden per-profile home browsers: this window must never be
  // ordered into the window server or become key. See
  // MarkHeadlessHomeBrowser.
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

  // Startup candidate used only until WorkspaceState commits this viewport's
  // first presentation. ActiveSpaceIdString reads the committed workspace map
  // first, so this never becomes a second runtime authority.
  std::string active_space_id_;

  // A selection being prepared by the presenter manager. The committed
  // WorkspaceState entry, catalog state, and GPUI projection do not move until
  // the corresponding ownership transaction succeeds.
  std::string pending_space_id_;

  // False while Chromium is constructing/restoring the physical viewport.
  // Tangent observers must not reconcile or persist that transient topology;
  // FinishStartupInitialization flips this only after restored shells have
  // been consolidated into the presenter/parking ownership model.
  bool startup_initialization_finished_ = false;

  // True from a press forwarded to GPUI until its release: while set, EVERY
  // mouse event is forwarded regardless of location, so GPUI sees the full
  // down→drag→up stream even when the pointer crosses the web-content
  // island. Without this, a drag that wandered over content lost its moves
  // and its release — drops never fired and pressed states stuck.
  bool gpui_mouse_captured_ = false;

  // GPUI redraws only when ticked; Chromium owns the cadence.
  base::RepeatingTimer frame_timer_;
  // Last CONFIDENT URL-strip color pushed (packed RGBA) and the tab it was
  // sampled from. Mid-load — between navigation start and the new document's
  // first paint — neither the renderer background nor a theme-color is
  // available; re-pushing this instead of 0 keeps the strip from flashing
  // neutral on every same-tab navigation/reload. Only ever read for the
  // matching session id (ids are never reused), so no pruning is needed.
  int32_t url_strip_color_session_id_ = -1;
  uint32_t url_strip_color_packed_ = 0;

  // Loading is sampled on that existing frame tick. Tab-strip invalidations
  // can lag/coalesce the exact IsLoading() edge, while WebContents observer
  // callbacks can fire during BrowserView startup before the GPUI state is
  // ready. Edge sampling is both lifecycle-safe and works for transplanted
  // foreign-profile contents.
  bool last_loading_ = false;

  // A viewport observes the displayed profile's single saved-state bridge.
  // The bridge, not each window, owns the service lifecycle and normalization.
  base::ScopedObservation<TangentSavedTabBridge,
                          TangentSavedTabBridge::Observer>
      saved_tab_bridge_observation_{this};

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

  // Observes this window's profile ReadingListModel and re-pushes the reading
  // list to GPUI on load / change. Owned here so its observation ends with the
  // window; created in InitGpuiBridge.
  std::unique_ptr<ReadingListBridge> reading_list_bridge_;
  std::string reading_list_profile_key_;

  // Per-feature controllers (the ReadingListBridge shape: owned unique_ptr,
  // raw_ptr back-reference into this view), created in InitGpuiBridge once
  // the bridge is live. Each owns its feature's observers/state and pushes
  // its own GPUI state; the OnEvent* dispatch methods forward to them.
  std::unique_ptr<TangentAccountController> account_controller_;
  std::unique_ptr<TangentDownloadsController> downloads_controller_;
  // Hi-res favicon supply for the tab/saved-tab pushes: per-host async
  // FaviconService lookup + page icon download, cached; created just before
  // the first syncs so they schedule lookups immediately.
  std::unique_ptr<TangentFaviconController> favicon_controller_;
  std::unique_ptr<TangentHistoryController> history_controller_;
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
  std::string menu_target_extension_id_;
  std::string menu_target_tab_id_;
  bool menu_target_tab_is_favorite_ = false;
  // Maps a profile-submenu command id -> profile_key (directory basename).
  std::map<int, std::string> menu_profile_targets_;

  base::WeakPtrFactory<TangentBrowserView> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
