// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_H_

#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>

#include "base/callback_list.h"
#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/timer/timer.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/native_ui_types.h"
#include "url/gurl.h"

namespace content {
class NavigationThrottleRegistry;
class WebContents;
}  // namespace content

namespace tangent {

// The authority for one fact: which engine shows this tab (Chromium, or WebKit
// for Apple FairPlay). A WebKit tab keeps its Chromium WebContents as a
// renderer-less CARRIER, so TabStripModel, TangentTabId, display claims and
// WorkspaceState see the same tab they always did. Its page lives in a
// TangentWebKitSurface that the pane's NativeViewHost hosts instead of the
// contents' own view.
//
// Authority ledger:
//   Fact:     the tab's engine (Chromium / preparing / WebKit).
//   Owner:    this object, on the tab's WebContents.
//   Gateway:  TangentWorkspaceService::SwitchContentEngine, a coordinator op
//             inside RunPresentationTransaction. Nothing else moves a tab
//             between engines.
//   Receipts: the pane's read-back (TransplantController::SyncPaneNativeView)
//             before the old page is destroyed; WebKit's own commit before the
//             swap is attempted.
//   Rollback: entry keeps Chromium on screen until the surface is verified in
//             the pane. Exit reattaches the surface if Chromium can't attach.
//   Two windows: a tab has one display claim, so one pane hosts its surface.
//   Interrupted: session data restores the tab as WebKit, or (malformed) as
//             a normal Chromium tab.
class TangentContentEngine final
    : public content::WebContentsUserData<TangentContentEngine>,
      public content::WebContentsObserver,
      public webkit::TangentWebKitSurface::Delegate {
 public:
  enum class State { kChromium, kWebKitPreparing, kWebKit };

  TangentContentEngine(const TangentContentEngine&) = delete;
  TangentContentEngine& operator=(const TangentContentEngine&) = delete;
  ~TangentContentEngine() override;

  // Reads. All are null-safe and answer for a plain Chromium tab too.
  static bool IsCarrier(const content::WebContents* contents);
  // The engine of a carrier, or null.
  static TangentContentEngine* ForCarrier(content::WebContents* contents);
  static webkit::PageEngine EngineOf(const content::WebContents* contents);
  // The one answer to "which NSView does a pane host for this tab".
  static gfx::NativeView PresentedNativeView(content::WebContents* contents);
  static bool IsLoading(content::WebContents* contents);
  static bool CanGoBack(content::WebContents* contents);
  static bool CanGoForward(content::WebContents* contents);
  static bool IsAudible(content::WebContents* contents);
  static bool IsFullscreen(content::WebContents* contents);
  // Nullopt for a Chromium tab: the caller reads Chromium's own value.
  static std::optional<uint8_t> CarrierSecurityLevel(
      content::WebContents* contents);
  static std::optional<SkColor> CarrierStripColor(
      content::WebContents* contents);

  // Whether the DRM card may offer WebKit for this tab. Peek stays
  // informational: a Peek's page is never a WebKit page.
  static bool CanOfferWebKit(content::WebContents* contents);
  // Whether the card may offer to remember the origin: never off the record.
  static bool CanRememberOrigin(content::WebContents* contents);
  static bool IsOriginRemembered(content::WebContents* contents);
  // False when the write was refused; a refused write changes nothing.
  static bool SetOriginRemembered(content::WebContents* contents,
                                  bool remember);

  // Begins moving a displayed Chromium tab to WebKit. Chromium stays on screen
  // until WebKit commits the page and the pane verifies the swap. False when
  // the tab cannot switch.
  static bool RequestWebKit(content::WebContents* contents);
  // Moves a carrier back to Chromium, at `target` or the page WebKit shows.
  static bool RequestChromium(content::WebContents* contents,
                              std::optional<GURL> target = std::nullopt);

  // Page verbs a carrier answers itself; false for a non-carrier or a command
  // that is not a page verb.
  static bool HandlePageCommand(content::WebContents* contents, int command_id);
  // Sends a URL load to WebKit, or back through Chromium when the URL is not
  // one a WebKit tab may hold. False for a non-carrier.
  static bool RouteLoad(content::WebContents* contents, const GURL& url);
  // Toggles the carrier's page mute. False for a non-carrier.
  static bool ToggleMuted(content::WebContents* contents);
  // Focuses whatever shows this tab: the WebKit view, or the contents.
  static void FocusPresentedSurface(content::WebContents* contents);

  // Pane presentation, forwarded to a carrier's surface.
  static void ApplyCorners(content::WebContents* contents,
                           float radius,
                           bool bottom_left,
                           bool bottom_right,
                           bool top_left = false,
                           bool top_right = false);
  static void ApplyScrim(content::WebContents* contents, SkColor color);

  // Session rows, through TangentTabId's one save/restore funnel.
  static void PopulateExtraData(content::WebContents* contents,
                                std::map<std::string, std::string>* extra_data);
  static void RestoreFromExtraData(
      content::WebContents* contents,
      const std::map<std::string, std::string>& extra_data);

  // Runs after any fact the site menu shows changed.
  base::CallbackListSubscription AddFactsChangedCallback(
      base::RepeatingClosure callback);
  // Runs whenever any live WebKit tab's surface receives a click or focus
  // (never hover or scroll), so split-view panes can switch active focus.
  static base::CallbackListSubscription AddSurfaceFocusedCallback(
      base::RepeatingCallback<void(content::WebContents*)> callback);
  // The site the menu names for this carrier.
  std::string SiteForDisplay() const;

  // The switch effect's steps. Only TangentWorkspaceService's gateway calls
  // these, inside the presentation transaction.
  State state() const { return state_; }
  void SetPresenting(bool presenting) { presenting_ = presenting; }
  // Commits WebKit in place on the existing WebContents (kWebContentsDiscard).
  void CommitInPlace();
  // Hands the surface and the entry receipt to the carrier built for this tab.
  void TransferToCarrier(content::WebContents* carrier);
  // Runs once the carrier holds the tab's history.
  void ProjectAfterTransfer();
  // Stops the page's media and returns where Chromium should load.
  GURL PrepareExit();
  void FinishExit(const GURL& url);

  // WebContentsObserver:
  void PrimaryPageChanged(content::Page& page) override;
  void DidFinishNavigation(
      content::NavigationHandle* navigation_handle) override;

  // TangentWebKitSurface::Delegate:
  void OnSurfaceCommitted() override;
  void OnSurfaceFailed(const std::string& reason) override;
  void OnSurfaceFactsChanged() override;
  void OnSurfaceOpenUrl(const GURL& url) override;
  void OnSurfaceCloseRequested() override;
  void OnSurfaceFocused() override;

  webkit::TangentWebKitSurface* surface() { return surface_.get(); }

 private:
  friend class content::WebContentsUserData<TangentContentEngine>;

  // The Chromium entry as it was when the tab entered WebKit: exit replays it,
  // so the projected WebKit URL and title never outlive the WebKit page.
  struct EntryReceipt {
    GURL virtual_url;
    std::u16string title;
  };

  explicit TangentContentEngine(content::WebContents* contents);

  void BeginEnter(const GURL& url);
  void StartSurfaceWithHandoff(
      const GURL& url,
      std::optional<webkit::TangentWebKitSurface::StorageHandoff> handoff);
  void CommitEnter();
  void AbortEnter(const std::string& reason);
  void BeginExit();
  void OnExitHandoffComplete(
      std::optional<webkit::TangentWebKitSurface::StorageHandoff> handoff);
  void OnExitFinished(bool switched);
  void EnsureRestoredSurface();
  void ProjectPageFacts();
  void ScheduleProjection();
  void RunProjection();
  void PersistSession();
  GURL CurrentUrl() const;

  State state_ = State::kChromium;
  // The pane hosts the surface rather than the contents' own view.
  bool presenting_ = false;
  std::unique_ptr<webkit::TangentWebKitSurface> surface_;
  std::optional<EntryReceipt> entry_receipt_;
  // A restored carrier's page, until its surface reports one.
  GURL pending_url_;
  std::optional<GURL> exit_target_;
  bool exit_pending_ = false;
  bool exit_handoff_in_flight_ = false;
  std::optional<webkit::TangentWebKitSurface::StorageHandoff>
      pending_chromium_storage_;
  bool projection_scheduled_ = false;
  GURL persisted_url_;
  base::OneShotTimer commit_timeout_;
  base::RepeatingClosureList facts_changed_;
  base::WeakPtrFactory<TangentContentEngine> weak_factory_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

// Cancels every navigation of a WebKit carrier, whose page lives in WebKit.
void MaybeAddCarrierNavigationThrottle(
    content::NavigationThrottleRegistry& registry);

}  // namespace tangent

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_H_
