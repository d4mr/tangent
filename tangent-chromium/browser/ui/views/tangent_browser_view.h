// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_

#include <memory>
#include <optional>
#include <string>

#include <map>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/timer/timer.h"
#include "base/scoped_observation.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/signin/public/identity_manager/identity_manager.h"
#include "components/sync/service/sync_service.h"
#include "components/sync/service/sync_service_observer.h"
#include "components/download/public/common/download_item.h"
#include "components/omnibox/browser/autocomplete_controller.h"
#include "components/saved_tab_groups/public/tab_group_sync_service.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "components/zoom/zoom_observer.h"
#include "content/public/browser/download_manager.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/view_tracker.h"
#include "ui/menus/simple_menu_model.h"

class Profile;

namespace content {
class WebContents;
}

namespace history {
class QueryResults;
}

namespace views {
class MenuRunner;
class View;
}

namespace tangent {

class TangentBrowserViewLayout;
class TransplantController;
class ReadingListBridge;

// Extends BrowserView with GPUI browser chrome.
class TangentBrowserView : public BrowserView,
                           public ui::SimpleMenuModel::Delegate,
                           public tab_groups::TabGroupSyncService::Observer,
                           public content::DownloadManager::Observer,
                           public download::DownloadItem::Observer,
                           public AutocompleteController::Observer,
                           public zoom::ZoomObserver,
                           public signin::IdentityManager::Observer,
                           public syncer::SyncServiceObserver,
                           public ToolbarActionsModel::Observer {
  METADATA_HEADER(TangentBrowserView, BrowserView)

 public:
  explicit TangentBrowserView(Browser* browser);
  TangentBrowserView(const TangentBrowserView&) = delete;
  TangentBrowserView& operator=(const TangentBrowserView&) = delete;
  ~TangentBrowserView() override;

  views::View* gpui_host() { return gpui_host_; }

  // The NativeViewHost hosting a transplanted foreign-profile tab's NSView
  // (Phase 1 view-transplant). Null until the controller is created; the
  // layout positions it at the GPUI island rect. See tangent_content_transplant.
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

  // Push this window's profile reading list (Chromium's per-profile synced
  // ReadingListModel) to GPUI, newest-first. Driven by the per-window
  // ReadingListBridge on model load and on every entry change.
  void SyncReadingListToGpui();

  // Push the displayed space's Notes (per-space quick capture, persisted in
  // User Data/TangentNotes.json) to GPUI, newest-created first. Piggybacks on
  // SyncSpacesToGpui so it refreshes at init and on every space switch /
  // transplant; also called directly after a note mutation.
  void SyncNotesToGpui();

  // Push this window's profile Google-account state (signed-in identity,
  // avatar, coarse sync state) to GPUI. Called at InitGpuiBridge and from the
  // IdentityManager / SyncService observers below on any change.
  void SyncAccountToGpui();

  // Push this window's extension toolbar actions (id/title/icon/badge/has_popup)
  // to GPUI, keyed to the window's active tab. Called at InitGpuiBridge, on
  // active-tab change (OnTabStripModelChanged), and on ToolbarActionsModel
  // observer changes.
  void SyncExtensionActionsToGpui();

  // Push the EFFECTIVE active tab's current zoom percent to GPUI so the URL
  // strip can show a per-site zoom indicator when zoom != 100%. Also (re)binds
  // the zoom observer to that tab's ZoomController. Called at InitGpuiBridge and
  // on active-tab change (both via SyncTabsToGpui) and on OnZoomChanged.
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
  // True once the GPUI bridge for this window is live (a handle exists).
  // Gates the no-NTP empty-state keep-open so a bridgeless window still closes.
  bool has_gpui_bridge() const { return gpui_handle_ != 0; }
  void EnterGhostMode(const std::string& tab_uuid, const std::string& title);
  void ClearGhostMode();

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
  // RootView re-asserts the views-side cursor after every mouse move,
  // stomping any cursor GPUI sets natively; answer for the sidebar-resize
  // handle here.
  ui::Cursor GetCursor(const ui::MouseEvent& event) override;
  void OnKeyEvent(ui::KeyEvent* event) override;
  void OnBoundsChanged(const gfx::Rect& previous_bounds) override;
  void OnTabStripModelChanged(TabStripModel* tab_strip_model,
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
  void InstallCustomLayoutManager();

  // The WebContents whose URL bar / nav state this window reflects: the
  // transplanted foreign-profile tab when a cross-profile space is shown, else
  // GetActiveWebContents() (this window's own active tab).
  content::WebContents* EffectiveActiveWebContents();

  // Single recompute point for AppKit-level mouse interception by the GPUI
  // host NSView. Every reason to intercept ORs in here so one feature's
  // "off" path can never clobber another's intercept state.
  void UpdateGpuiMouseIntercept();

  // Drives one GPUI frame; called by frame_timer_ at display cadence.
  void OnFrameTick();

  // The space this window shows (derives + caches the default on first use)
  // and that space's profile (may differ from browser()->profile() while a
  // foreign space is displayed via transplant).
  std::string ActiveSpaceIdString();
  Profile* ActiveSpaceProfile();

  // Makes this (hidden, foreign-profile home) browser's registry-assignment
  // space follow the space a visible window is currently displaying via
  // transplant, so window.open/popups on transplanted tabs land in that space's
  // partition rather than the profile's first (or a stale cached) space.
  void AdoptDisplayedSpace(const std::string& space_id);

  // GPUI event handlers.
  void HandleTabSelected(const std::string& tab_id);
  void SelectVisibleTabAtIndex(int visible_index);
  void HandleTabClosed(const std::string& tab_id);
  // Archive: snapshot {url,title,favicon} into the space registry's archive list
  // then close the tab; reopen re-opens the URL and drops the record.
  void HandleTabArchived(const std::string& tab_id);
  void HandleReopenArchived(size_t index);
  void HandleTabPinToggled(const std::string& tab_id);
  void HandleTabMuteToggled(const std::string& tab_id);
  void HandleTabReordered(const std::string& tab_id, int to_index);
  // Split View (Approach A: native MultiContentsView). GPUI emits `split_create`
  // (`other` = the tab uuid to split the ACTIVE tab with), `split_resize`
  // (`ratio` 0..1), and `split_close`. Same profile + same window only.
  void HandleSplitCreate(const std::string& other_tab_id);
  void HandleSplitResize(double ratio);
  void HandleSplitClose();
  // Hide Chrome's per-pane mini-toolbars while a split is active so GPUI owns
  // the split chrome; re-applied on each OnSplitTabChanged (a one-shot won't
  // stick — UpdateContentsBorderAndOverlay re-shows them on theme/active change).
  void SuppressNativeSplitChrome();
  void HandleSpaceSelected(const std::string& space_id);
  void HandleCreateSpace();
  void HandleNavigate(const std::string& target, const std::string& input);
  void HandlePaletteQuery(const std::string& input);
  void HandlePaletteSuggestionChosen(const std::string& target,
                                     const std::string& url);
  // Marshal the controller's current top matches (<=6) to GPUI.
  void PushPaletteSuggestions();
  // Stop the controller and clear the pushed suggestions (palette closed).
  void StopPaletteAutocomplete();
  // `index` (optional) positions the new saved tab within the space's group.
  void HandleTabSaveRequested(const std::string& tab_id,
                              std::optional<int> index);
  void HandleSavedTabOpen(const std::string& url);
  void HandleSavedTabRemoved(const std::string& saved_id);
  void HandleSavedTabActivated(const std::string& saved_id,
                               const std::string& url);
  void HandleSavedTabUnloaded(const std::string& saved_id);
  void HandleReadingListAdd();
  void HandleReadingListOpen(const std::string& url);
  void HandleReadingListRemove(const std::string& url);
  void HandleReadingListMarkRead(const std::string& url, bool read);
  void HandleHistoryQuery(const std::string& text);
  void OnHistoryQueryComplete(history::QueryResults results);
  void HandleHistoryOpen(const std::string& url);
  void HandleHistoryDelete(const std::string& url);
  void HandleDownloadsQuery(const std::string& query);
  void HandleDownloadsOpen(uint32_t id);
  void HandleDownloadsRemove(uint32_t id);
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
  // Shared by saved_tab_activated / saved_tab_open: focus the live
  // materialization of `saved_guid` if present, else open `url` and claim it as
  // the materialization (SetSavedGuid) so it leaves Today.
  void MaterializeOrActivateSavedTab(const std::string& saved_guid,
                                     const std::string& url);
  // Opens Chrome's PageInfo bubble anchored at the top bar's site controls.
  void HandleSiteSettingsRequested();

  // Runs an extension action clicked in the GPUI strip: ExtensionActionRunner::
  // RunAction on the active tab, then (if it returns kShowPopup or the action
  // HasPopup) shows the extension popup as a native Views bubble.
  // `button_rect` is the clicked GPUI action button's window-local logical-px
  // rect (from the extension_action_clicked event); used to anchor the popup
  // directly under the button.
  void HandleExtensionActionClicked(const std::string& action_id,
                                    const gfx::Rect& button_rect);
  // Closes the currently-open extension action popup, if any (toggle / Escape).
  void CloseExtensionPopup();

  void AdoptDownload(download::DownloadItem* item);
  void PushDownloadToGpui(download::DownloadItem* item);
  void PushDownloadNone();
  void ScheduleDownloadAutoHide(uint32_t download_id);
  // Debounced re-push of the downloads list to GPUI (hover preview +
  // Library) after the download set changes — including the startup
  // history-DB replay burst.
  void ScheduleDownloadsListRefresh();
  void RefreshDownloadsList();
  // Toggle native video Picture-in-Picture for the active tab.
  void HandlePipToggle();
  void ClearDownloadIfCurrent(uint32_t download_id);
  void HandleDownloadClicked();

  // Space context menu (Task 3).
  void ShowSpaceContextMenu(const std::string& space_id);
  // Top-right general menu (Copy URL / Find / Print / Page Info).
  void ShowGeneralMenu();

  // ui::SimpleMenuModel::Delegate:
  bool IsCommandIdChecked(int command_id) const override;
  bool IsCommandIdEnabled(int command_id) const override;
  void ExecuteCommand(int command_id, int event_flags) override;

  // tab_groups::TabGroupSyncService::Observer: saved groups load async from
  // the sync DataTypeStore — the InitGpuiBridge push races it and renders an
  // empty saved section on launch. AddObserver replays OnInitialized when
  // the service already loaded, so both orders are covered.
  void OnInitialized() override;
  void OnWillBeDestroyed() override;

  // content::DownloadManager::Observer: adopt the newest in-progress download
  // as the single tracked item (v1: one per window's profile).
  void OnDownloadCreated(content::DownloadManager* manager,
                         download::DownloadItem* item) override;
  void ManagerGoingDown(content::DownloadManager* manager) override;

  // download::DownloadItem::Observer: push progress/state for the tracked item.
  void OnDownloadUpdated(download::DownloadItem* item) override;
  void OnDownloadRemoved(download::DownloadItem* item) override;
  void OnDownloadDestroyed(download::DownloadItem* item) override;

  // AutocompleteController::Observer: the omnibox autocomplete stack backing
  // the command palette. Fires synchronously during Start() (history/URL/
  // what-you-typed matches) and again as async search suggestions arrive; each
  // fire re-pushes the current top matches to GPUI.
  void OnResultChanged(AutocompleteController* controller,
                       bool default_match_changed) override;

  // signin::IdentityManager::Observer: the signed-in account or its extended
  // info (name/avatar, fetched async) changed — re-push the account chip.
  // OnIdentityManagerShutdown drops the observation (reverse teardown order).
  void OnPrimaryAccountChanged(
      const signin::PrimaryAccountChangeEvent& event_details) override;
  void OnExtendedAccountInfoUpdated(const AccountInfo& info) override;
  void OnRefreshTokensLoaded() override;
  void OnIdentityManagerShutdown(
      signin::IdentityManager* identity_manager) override;

  // syncer::SyncServiceObserver: transport state / actionable error changed —
  // re-push (the chip's sync tell). OnSyncShutdown drops the observation.
  void OnStateChanged(syncer::SyncService* sync) override;
  void OnSyncShutdown(syncer::SyncService* sync) override;

  // ToolbarActionsModel::Observer: extension toolbar actions changed (added,
  // removed, badge/icon updated, or the pinned set changed) — re-push the GPUI
  // action strip. OnToolbarActionsModelShutdown drops the observed pointer.
  void OnToolbarActionAdded(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionRemoved(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarActionUpdated(const ToolbarActionsModel::ActionId& id) override;
  void OnToolbarModelInitialized() override;
  void OnToolbarPinnedActionsChanged() override;
  void OnToolbarActionsModelShutdown() override;

  // zoom::ZoomObserver: the active tab's zoom changed (Cmd+= / Cmd+- / Cmd+0, or
  // a per-host change from another tab of the same site) — re-push the percent
  // to GPUI. OnZoomControllerDestroyed drops the observed pointer.
  void OnZoomChanged(
      const zoom::ZoomController::ZoomChangedEventData& data) override;
  void OnZoomControllerDestroyed(
      zoom::ZoomController* zoom_controller) override;

  // Saved tabs (Task 2): ensures the active space's profile has a backing
  // SavedTabGroup, creating one if needed and recording its guid.
  void EnsureSavedGroupForSpace(Profile* profile, const std::string& space_id);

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

  // The open extension action popup (ExtensionPopup is a View). ViewTracker
  // auto-nulls when the popup Widget/View is destroyed, so the raw handle can
  // never dangle. `extension_popup_action_id_` is the action whose popup is
  // showing, for click-to-toggle. Only set on Mac (the only GPUI path).
  views::ViewTracker extension_popup_tracker_;
  std::string extension_popup_action_id_;
  gfx::Rect gpui_content_bounds_;
  raw_ptr<TangentBrowserViewLayout> tangent_layout_ = nullptr;

  // Opaque handle to the GPUI window (TangentWindowHandle in tangent-ui).
  uintptr_t gpui_handle_ = 0;

  // While the palette is open, key events are forwarded to GPUI.
  bool gpui_wants_keys_ = false;

  bool ghost_active_ = false;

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

  // The space this window is showing (uuid string; lazily derived on first
  // use). Space != profile: many spaces can share one profile, partitioning
  // its tabs; this decides which partition this window renders.
  std::string active_space_id_;

  // True from a press forwarded to GPUI until its release: while set, EVERY
  // mouse event is forwarded regardless of location, so GPUI sees the full
  // down→drag→up stream even when the pointer crosses the web-content
  // island. Without this, a drag that wandered over content lost its moves
  // and its release — drops never fired and pressed states stuck.
  bool gpui_mouse_captured_ = false;

  // GPUI redraws only when ticked; Chromium owns the cadence.
  base::RepeatingTimer frame_timer_;

  // Held for observer removal in the destructor / OnWillBeDestroyed.
  raw_ptr<tab_groups::TabGroupSyncService> observed_saved_tab_service_ =
      nullptr;

  // The per-profile extension toolbar model this window observes for action
  // add/remove/badge/pin changes; RemoveObserver'd in the dtor and on shutdown.
  raw_ptr<ToolbarActionsModel> observed_toolbar_actions_model_ = nullptr;

  // The active tab's ZoomController, observed so OnZoomChanged re-pushes the
  // per-site zoom percent to GPUI on Cmd+= / Cmd+- / Cmd+0 (no tab change fires
  // for a pure zoom change). Re-pointed on active-tab change in SyncZoomToGpui,
  // nulled in OnZoomControllerDestroyed, RemoveObserver'd in the dtor.
  raw_ptr<zoom::ZoomController> observed_zoom_controller_ = nullptr;

  // Download indicator observers. `observed_download_` is the single tracked
  // item; nulled in OnDownloadRemoved/Destroyed so the raw_ptr never dangles.
  raw_ptr<content::DownloadManager> observed_download_manager_ = nullptr;
  raw_ptr<download::DownloadItem> observed_download_ = nullptr;

  // Dev-only synthetic input (TANGENT_TEST_INPUT=1): polls a command file and
  // replays mouse events through OnMouseEvent — the exact path real input
  // takes past AppKit — so the chrome can be exercised autonomously.
  void PollTestInput();
  base::RepeatingTimer test_input_timer_;

  class ModalDialogHost;
  std::unique_ptr<ModalDialogHost> modal_dialog_host_;

  // View-transplant: reparents a hidden foreign-profile Browser's active-tab
  // NSView into this window on a cross-profile space switch.
  std::unique_ptr<TransplantController> transplant_controller_;

  // Observes this window's profile ReadingListModel and re-pushes the reading
  // list to GPUI on load / change. Owned here so its observation ends with the
  // window; created in InitGpuiBridge.
  std::unique_ptr<ReadingListBridge> reading_list_bridge_;

  // account_signin / account_settings GPUI event handlers (account chip).
  void HandleAccountSignin();
  void HandleAccountSettings();

  // Per-profile account observers (KeyedServices outlive the window; the
  // ScopedObservations RemoveObserver on window teardown, and
  // OnIdentityManagerShutdown / OnSyncShutdown cover the reverse order).
  base::ScopedObservation<signin::IdentityManager,
                          signin::IdentityManager::Observer>
      identity_manager_observation_{this};
  base::ScopedObservation<syncer::SyncService, syncer::SyncServiceObserver>
      sync_service_observation_{this};

  // Omnibox autocomplete stack backing the command palette (lazily created on
  // the first `palette_query`; owned + observed via AddObserver(this)).
  // Stop()ed when the palette closes; destroyed with the view.
  std::unique_ptr<AutocompleteController> palette_autocomplete_controller_;

  // History browse panel: cancels the prior in-flight HistoryService query on
  // each new query and on panel close (the StopPaletteAutocomplete precedent).
  // `history_query_text_` is the panel's current search text, retained so a
  // delete can re-run the same query to reconcile the pushed result set.
  base::CancelableTaskTracker history_task_tracker_;
  std::u16string history_query_text_;

  // Downloads library panel's current search text, retained so a
  // downloads_remove can re-run the same query to reconcile the pushed list.
  // No task tracker: GetAllDownloads is synchronous (unlike HistoryService).
  std::string downloads_query_text_;
  // True while a debounced downloads-list refresh is queued (collapses the
  // per-item OnDownloadCreated burst from history replay into one push).
  bool downloads_refresh_pending_ = false;
  // Last mouse event was over the GPUI frame regions (not the content
  // island): the frame->island transition synthesizes kMouseExited so GPUI
  // hover never starves under the synthetic harness.
  bool gpui_pointer_in_frame_ = false;

  // Space context menu state (must outlive the async menu run).
  std::unique_ptr<ui::SimpleMenuModel> space_menu_model_;
  std::unique_ptr<ui::SimpleMenuModel> space_profile_menu_model_;
  std::unique_ptr<views::MenuRunner> space_menu_runner_;
  std::string menu_target_space_id_;
  // Maps a profile-submenu command id -> profile_key (directory basename).
  std::map<int, std::string> menu_profile_targets_;

  base::WeakPtrFactory<TangentBrowserView> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_BROWSER_VIEW_H_
