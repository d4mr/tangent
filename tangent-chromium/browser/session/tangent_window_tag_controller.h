// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_
#define TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_

#include <map>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/scoped_observation.h"
#include "chrome/browser/sessions/session_service_base_observer.h"
#include "chrome/browser/ui/browser_window/public/browser_collection_observer.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "components/sessions/core/session_id.h"

class Browser;
class BrowserWindowInterface;
class SessionService;

namespace tangent {

// Chromium's regular SessionService persists every permanent space host; the
// only Tangent extension is product identity stamped into the session
// window's extra data. These
// keys are the whole write/read contract:
//
//   tangent.role       == "space"  -> the window is a hidden kSpace host;
//   tangent.space_uuid == <uuid>   -> the host's immutable SpaceId.
//
// Writers: TangentWindowTagController (live write when the browser becomes
// tracked) and the rebuild re-emit in SessionServiceBase::
// BuildCommandsForBrowser (window extra data is an incremental command; a
// command-log compaction would silently drop it otherwise, and an untagged
// restored host comes back as a visible window — the worst failure mode).
// Reader: SessionRestoreImpl (via the parse helpers below), which restores
// tagged windows hidden and hands them to MaybeAdoptRestoredSpaceHost.
inline constexpr char kSessionWindowRoleKey[] = "tangent.role";
inline constexpr char kSessionWindowRoleSpaceValue[] = "space";
inline constexpr char kSessionWindowSpaceUuidKey[] = "tangent.space_uuid";

// Parse helpers over SessionWindow::extra_data.
bool IsSpaceSessionWindow(const std::map<std::string, std::string>& extra_data);
std::string SpaceUuidForSessionWindow(
    const std::map<std::string, std::string>& extra_data);

// The restore hand-over seam: called by SessionRestoreImpl for each restored
// window after its tabs exist. Non-space windows are ignored. Space hosts are
// validated against the SpaceRegistry catalog and adopted into
// TangentPresenterManager by the workspace service; a deleted/rebound/
// duplicate/malformed host is closed (deterministic discard, VLOG'd).
void MaybeAdoptRestoredSpaceHost(
    const std::map<std::string, std::string>& extra_data,
    Browser* browser);

// Write side of the tagging contract, owned per-Browser by
// BrowserWindowFeatures for kSpace hosts only (the vertical-tab-strip
// state-controller pattern). AddWindowExtraData is dropped until the window
// is tracked by the SessionService, so the write is deferred until the
// browser appears in the GlobalBrowserCollection when construction runs
// before tracking. No-op for OTR (null SessionService) and non-kSpace
// browsers.
class TangentWindowTagController : public SessionServiceBaseObserver,
                                   public BrowserCollectionObserver {
 public:
  TangentWindowTagController(BrowserWindowInterface* browser,
                             SessionService* session_service);
  TangentWindowTagController(const TangentWindowTagController&) = delete;
  TangentWindowTagController& operator=(const TangentWindowTagController&) =
      delete;
  ~TangentWindowTagController() override;

  // SessionServiceBaseObserver:
  void OnDestroying(SessionServiceBase* service) override;

  // BrowserCollectionObserver:
  void OnBrowserCreated(BrowserWindowInterface* browser) override;

 private:
  void WriteTags();

  raw_ptr<SessionService> session_service_ = nullptr;
  const SessionID session_id_;
  std::string space_id_;

  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      browser_collection_observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_
