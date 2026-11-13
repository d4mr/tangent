// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_
#define TANGENT_BROWSER_SESSION_TANGENT_WINDOW_TAG_CONTROLLER_H_

#include <map>
#include <optional>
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
struct BrowserWindowCreateParams;

namespace sessions {
class CommandStorageManager;
}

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
//   tangent.viewport_space == <uuid>|"" -> a visible viewport shell (no role)
//                                         and the durable SpaceId it last
//                                         committed, "" for none. It changes;
//                                         the last write wins.
//
// Writers: TangentWindowTagController (live write when the browser becomes
// tracked) and the rebuild re-emit AppendWindowIdentityRebuildCommands, from
// SessionServiceBase::BuildCommandsForBrowser (window extra data is an
// incremental command; a command-log compaction would silently drop it
// otherwise, and an untagged restored host comes back as a visible window —
// the worst failure mode).
// Reader: SessionRestoreImpl (via ParseRestoredWindowIdentity below), which
// skips malformed records, restores tagged windows hidden and hands them to
// MaybeAdoptRestoredSpaceHost.
inline constexpr char kSessionWindowRoleKey[] = "tangent.role";
inline constexpr char kSessionWindowRoleSpaceValue[] = "space";
inline constexpr char kSessionWindowRoleFavoritesValue[] = "favorites";
inline constexpr char kSessionWindowSpaceUuidKey[] = "tangent.space_uuid";
// Spelled out again in components/sessions (load pruning), which cannot
// depend on Tangent; keep the two in step.
inline constexpr char kSessionWindowViewportSpaceKey[] =
    "tangent.viewport_space";

// The session file is external data: it can be truncated or written by an
// older build, so one parser decides what a restored window is. A record is
// ordinary, a complete internal identity, or malformed -- never half of one.
// A malformed record (a role with no or an invalid SpaceId, an unknown role,
// a favorites role carrying a SpaceId) is not restored at all: it can neither
// be adopted nor shown, and admitting it would reach the identity CHECKs in
// RegisterInternalBrowser on every launch.
struct RestoredWindowIdentity {
  enum class Kind {
    kOrdinary,
    kSpaceHost,
    kFavoritesHost,
    // A visible viewport shell. It holds no tabs and is restored for its window
    // and the space it showed.
    kViewport,
    kMalformed,
  };
  Kind kind = Kind::kOrdinary;
  // A valid lowercase UUID iff `kind == kSpaceHost`; for kViewport, a valid
  // lowercase UUID or empty (it showed no space); empty otherwise.
  std::string space_id;
};
RestoredWindowIdentity ParseRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data);

// Any session-tagged hidden window, including a malformed record. The
// session_restore.cc hidden-window gates key off this: tagged records never
// count as (or get promoted to) visible startup windows. A viewport shell is
// visible and is not one.
bool IsTangentInternalSessionWindow(
    const std::map<std::string, std::string>& extra_data);

// Whether SessionRestoreImpl skips the record before creating any Browser:
// true (and logged) exactly for a malformed record.
bool SkipMalformedSessionWindow(
    const std::map<std::string, std::string>& extra_data);

// Stamps a restored window's host identity into its creation params, so the
// identity exists before Browser features and observers initialize: a space
// host gets kSpace and its SpaceId, the favorites host kFavoritesHost; every
// other record is left as Chromium built it. Called by SessionRestoreImpl::
// CreateRestoredBrowser just before CreateBrowserWindow.
void ApplyRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowCreateParams& params);

// The rebuild re-emit of the tags above, called by SessionServiceBase::
// BuildCommandsForBrowser for the regular session (never the app session):
// window extra data is an incremental command, so a command-log compaction
// would drop the tags without it. Appends, in order: a space host's role and
// SpaceId, the favorites host's role, and a viewport shell's last SpaceId.
void AppendWindowIdentityRebuildCommands(
    BrowserWindowInterface* browser,
    sessions::CommandStorageManager& command_storage_manager);

// The one writer of a viewport shell's session SpaceId, called from the
// workspace projection sink when the viewport's committed space changes.
// `space_id` is the durable committed SpaceId, or empty for none. Writes only
// on change; a no-op for an Incognito shell (it has no SessionService) and for
// internal hosts.
void RecordViewportSessionSpace(Browser* shell, const std::string& space_id);
// The last value written for `shell`, for the command-log rebuild re-emit.
std::optional<std::string> ViewportSessionSpace(
    const BrowserWindowInterface* shell);
// Drops the writer's memo when the shell's Browser goes away.
void ForgetViewportSessionSpace(SessionID shell_id);

// Restore seam for a viewport shell: called by SessionRestoreImpl for every
// restored record, once its Browser exists; a no-op unless the record is a
// viewport. Hands the SpaceId to the workspace service for the shell's
// startup selection and records it into the new session, so the window keeps
// it until its first commit.
void RestoreViewportShell(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowInterface* browser);

// The restore hand-over seam: called by SessionRestoreImpl for each restored
// window after its tabs exist. Untagged windows are ignored. Space hosts are
// validated against the workspace-service catalog; favorites hosts against
// their profile (existence + role). Valid hosts are adopted into
// TangentPresenterManager by the workspace service; a deleted/rebound/
// duplicate host is closed (deterministic discard, VLOG'd). While the catalog
// authority is unestablished nothing can judge a space host, so it is kept
// hidden and unadopted, and its session record survives for a later launch.
// The per-profile gate is answered by SessionRestoreAttempt
// (tangent_session_restore_attempt.h) once every window was offered here.
void MaybeAdoptRestoredSpaceHost(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowInterface* browser);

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
