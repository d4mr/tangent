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
class Profile;
class SessionService;

namespace tangent {

// Chromium's regular SessionService persists every permanent internal host
// (space hosts and per-profile favorites hosts); the only Tangent extension is
// product identity stamped into the session window's extra data
// (docs/tab-model.md, "Persistence and restore"). These keys are the whole
// write/read contract:
//
//   tangent.role       == "space"      -> the window is a hidden kSpace host;
//   tangent.role       == "favorites"  -> the window is the profile's hidden
//                                         kFavoritesHost (no uuid key — the
//                                         owning profile IS the identity, and
//                                         each profile's session is already
//                                         per-profile);
//   tangent.space_uuid == <uuid>       -> a kSpace host's immutable SpaceId.
//
// Writers: TangentWindowTagController (live write when the browser becomes
// tracked) and the rebuild re-emit in SessionServiceBase::
// BuildCommandsForBrowser (window extra data is an incremental command; a
// command-log compaction would silently drop it otherwise, and an untagged
// restored host comes back as a visible window — the worst failure mode).
// Reader: SessionRestoreImpl (via ParseRestoredWindowIdentity below), which
// skips malformed records, restores tagged windows hidden and hands them to
// MaybeAdoptRestoredSpaceHost.
inline constexpr char kSessionWindowRoleKey[] = "tangent.role";
inline constexpr char kSessionWindowRoleSpaceValue[] = "space";
inline constexpr char kSessionWindowRoleFavoritesValue[] = "favorites";
inline constexpr char kSessionWindowSpaceUuidKey[] = "tangent.space_uuid";

// The session file is external data: it can be truncated or written by an
// older build, so one parser decides what a restored window is. A record is
// ordinary, a complete internal identity, or malformed -- never half of one.
// A malformed record (a role with no or an invalid SpaceId, an unknown role,
// a favorites role carrying a SpaceId) is not restored at all: it can neither
// be adopted nor shown, and admitting it would reach the identity CHECKs in
// RegisterInternalBrowser on every launch.
struct RestoredWindowIdentity {
  enum class Kind { kOrdinary, kSpaceHost, kFavoritesHost, kMalformed };
  Kind kind = Kind::kOrdinary;
  // A valid lowercase UUID iff `kind == kSpaceHost`; empty otherwise.
  std::string space_id;
};
RestoredWindowIdentity ParseRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data);

// Any session-tagged window, including a malformed one. The
// session_restore.cc hidden-window gates key off this: tagged records never
// count as (or get promoted to) visible startup windows.
bool IsTangentInternalSessionWindow(
    const std::map<std::string, std::string>& extra_data);

// The restore hand-over seam: called by SessionRestoreImpl for each restored
// window after its tabs exist. Untagged windows are ignored. Space hosts are
// validated against the workspace-service catalog; favorites hosts against
// their profile (existence + role). Valid hosts are adopted into
// TangentPresenterManager by the workspace service; a deleted/rebound/
// duplicate host is closed (deterministic discard, VLOG'd). While the catalog
// authority is unestablished nothing can judge a space host, so it is kept
// hidden and unadopted, and its session record survives for a later launch.
void MaybeAdoptRestoredSpaceHost(
    const std::map<std::string, std::string>& extra_data,
    Browser* browser);

// Completion half of the hand-over. Called after all restored windows were
// offered above; final whatever `success` says (a read error is logged).
void CompleteTangentSessionRestore(Profile* profile, bool success);
// Called from every SessionRestoreImpl exit. After the completion above it is
// a no-op; a restorer deleted before it abandons the in-flight attempt.
void AbandonTangentSessionRestore(Profile* profile);

// Write side of the tagging contract, owned per-Browser by
// BrowserWindowFeatures for session-persisted internal hosts only (kSpace
// and kFavoritesHost; the vertical-tab-strip state-controller pattern).
// AddWindowExtraData is dropped until the window is tracked by the
// SessionService, so the write is deferred until the browser appears in the
// GlobalBrowserCollection when construction runs before tracking. No-op for
// OTR (null SessionService) and untagged-role browsers.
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
  // The tangent.role value to stamp ("space" / "favorites").
  std::string role_value_;
  // Set only for kSpace hosts.
  std::string space_id_;

  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      browser_collection_observation_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_
