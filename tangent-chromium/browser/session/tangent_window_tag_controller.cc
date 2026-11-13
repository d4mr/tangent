// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_window_tag_controller.h"

#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/sessions/session_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "components/sessions/core/command_storage_manager.h"
#include "components/sessions/core/session_service_commands.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

RestoredWindowIdentity ParseRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data) {
  using Kind = RestoredWindowIdentity::Kind;
  const auto role = extra_data.find(kSessionWindowRoleKey);
  const auto space = extra_data.find(kSessionWindowSpaceUuidKey);
  const auto viewport = extra_data.find(kSessionWindowViewportSpaceKey);
  if (viewport != extra_data.end()) {
    // A viewport shell carries no role and no host SpaceId.
    if (role != extra_data.end() || space != extra_data.end()) {
      return {Kind::kMalformed};
    }
    if (viewport->second.empty()) {
      return {Kind::kViewport};
    }
    if (base::Uuid::ParseLowercase(viewport->second).is_valid()) {
      return {Kind::kViewport, viewport->second};
    }
    return {Kind::kMalformed};
  }
  if (role == extra_data.end()) {
    return {space == extra_data.end() ? Kind::kOrdinary : Kind::kMalformed};
  }
  if (role->second == kSessionWindowRoleFavoritesValue) {
    return {space == extra_data.end() ? Kind::kFavoritesHost
                                      : Kind::kMalformed};
  }
  if (role->second == kSessionWindowRoleSpaceValue &&
      space != extra_data.end() &&
      base::Uuid::ParseLowercase(space->second).is_valid()) {
    return {Kind::kSpaceHost, space->second};
  }
  return {Kind::kMalformed};
}

bool IsTangentInternalSessionWindow(
    const std::map<std::string, std::string>& extra_data) {
  const RestoredWindowIdentity::Kind kind =
      ParseRestoredWindowIdentity(extra_data).kind;
  return kind != RestoredWindowIdentity::Kind::kOrdinary &&
         kind != RestoredWindowIdentity::Kind::kViewport;
}

bool SkipMalformedSessionWindow(
    const std::map<std::string, std::string>& extra_data) {
  if (ParseRestoredWindowIdentity(extra_data).kind !=
      RestoredWindowIdentity::Kind::kMalformed) {
    return false;
  }
  LOG(WARNING) << "Tangent: skipping a malformed internal session "
                  "window record";
  return true;
}

void ApplyRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowCreateParams& params) {
  const RestoredWindowIdentity identity =
      ParseRestoredWindowIdentity(extra_data);
  if (identity.kind == RestoredWindowIdentity::Kind::kSpaceHost) {
    params.tangent_internal_browser_role =
        static_cast<int32_t>(InternalBrowserRole::kSpace);
    params.tangent_space_id = identity.space_id;
  } else if (identity.kind == RestoredWindowIdentity::Kind::kFavoritesHost) {
    params.tangent_internal_browser_role =
        static_cast<int32_t>(InternalBrowserRole::kFavoritesHost);
  }
}

void AppendWindowIdentityRebuildCommands(
    BrowserWindowInterface* browser,
    sessions::CommandStorageManager& command_storage_manager) {
  const SessionID window_id = browser->GetSessionID();
  const InternalBrowserInfo* info = GetInternalBrowserInfo(window_id.id());
  if (info && info->role == InternalBrowserRole::kSpace &&
      !info->space_id.empty()) {
    command_storage_manager.AppendRebuildCommand(
        sessions::CreateAddWindowExtraDataCommand(
            window_id, kSessionWindowRoleKey, kSessionWindowRoleSpaceValue));
    command_storage_manager.AppendRebuildCommand(
        sessions::CreateAddWindowExtraDataCommand(
            window_id, kSessionWindowSpaceUuidKey, info->space_id));
  }
  if (info && info->role == InternalBrowserRole::kFavoritesHost) {
    command_storage_manager.AppendRebuildCommand(
        sessions::CreateAddWindowExtraDataCommand(
            window_id, kSessionWindowRoleKey,
            kSessionWindowRoleFavoritesValue));
  }
  if (const std::optional<std::string> viewport_space =
          ViewportSessionSpace(browser)) {
    command_storage_manager.AppendRebuildCommand(
        sessions::CreateAddWindowExtraDataCommand(
            window_id, kSessionWindowViewportSpaceKey, *viewport_space));
  }
}

namespace {

// The last SpaceId each viewport shell wrote to its session, keyed by the
// shell's SessionID. Only the rebuild re-emit reads it.
std::map<SessionID::id_type, std::string>& ViewportSessionSpaces() {
  static base::NoDestructor<std::map<SessionID::id_type, std::string>> spaces;
  return *spaces;
}

}  // namespace

void RecordViewportSessionSpace(Browser* shell, const std::string& space_id) {
  if (!shell || IsInternalBrowser(shell) ||
      shell->GetProfile()->IsOffTheRecord()) {
    return;
  }
  const SessionID shell_id = shell->GetSessionID();
  auto& spaces = ViewportSessionSpaces();
  const auto written = spaces.find(shell_id.id());
  if (written != spaces.end() && written->second == space_id) {
    return;
  }
  SessionService* service =
      SessionServiceFactory::GetForProfileIfExisting(shell->GetProfile());
  if (!service) {
    return;
  }
  service->AddWindowExtraData(shell_id, kSessionWindowViewportSpaceKey,
                              space_id);
  spaces.insert_or_assign(shell_id.id(), space_id);
}

std::optional<std::string> ViewportSessionSpace(
    const BrowserWindowInterface* shell) {
  if (!shell) {
    return std::nullopt;
  }
  const auto& spaces = ViewportSessionSpaces();
  const auto written = spaces.find(shell->GetSessionID().id());
  return written == spaces.end() ? std::nullopt
                                 : std::make_optional(written->second);
}

void ForgetViewportSessionSpace(SessionID shell_id) {
  ViewportSessionSpaces().erase(shell_id.id());
}

void RestoreViewportShell(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowInterface* browser) {
  if (!browser) {
    return;
  }
  const RestoredWindowIdentity identity =
      ParseRestoredWindowIdentity(extra_data);
  if (identity.kind != RestoredWindowIdentity::Kind::kViewport) {
    return;
  }
  TangentWorkspaceService::GetInstance()->RecordRestoredViewportSpace(
      browser->GetSessionID(), identity.space_id);
  RecordViewportSessionSpace(BrowserForInterface(browser), identity.space_id);
}

void MaybeAdoptRestoredSpaceHost(
    const std::map<std::string, std::string>& extra_data,
    BrowserWindowInterface* browser) {
  if (!browser) {
    return;
  }
  const RestoredWindowIdentity identity =
      ParseRestoredWindowIdentity(extra_data);
  if (identity.kind == RestoredWindowIdentity::Kind::kSpaceHost) {
    AdoptRestoredSpaceHost(identity.space_id, BrowserForInterface(browser));
  } else if (identity.kind == RestoredWindowIdentity::Kind::kFavoritesHost) {
    // The favorites host: same hidden-restore path, per-profile identity
    // (catalog validation = the profile exists and is regular).
    AdoptRestoredFavoritesHost(BrowserForInterface(browser));
  }
}

TangentWindowTagController::TangentWindowTagController(
    BrowserWindowInterface* browser,
    SessionService* session_service)
    : session_service_(session_service),
      session_id_(browser->GetSessionID()) {
  const InternalBrowserInfo* info = GetInternalBrowserInfo(session_id_.id());
  if (info && session_service_) {
    if (info->role == InternalBrowserRole::kSpace && !info->space_id.empty()) {
      role_value_ = kSessionWindowRoleSpaceValue;
      space_id_ = info->space_id;
    } else if (info->role == InternalBrowserRole::kFavoritesHost) {
      role_value_ = kSessionWindowRoleFavoritesValue;
    }
  }
  if (role_value_.empty()) {
    session_service_ = nullptr;
    return;
  }
  session_service_->AddObserver(this);

  // AddWindowExtraData is silently dropped until the SessionService tracks
  // the window (SetWindowType inserts it on WindowOpened, driven by the
  // browser joining the collection). Mirror the vertical-tab-strip pattern:
  // write immediately when the browser is already known, defer to
  // OnBrowserCreated otherwise.
  bool is_browser_ready = false;
  GlobalBrowserCollection::GetInstance()->ForEach(
      [&is_browser_ready, this](BrowserWindowInterface* candidate) {
        if (candidate->GetSessionID() == session_id_) {
          is_browser_ready = true;
        }
        return !is_browser_ready;
      });
  if (is_browser_ready) {
    WriteTags();
  } else {
    browser_collection_observation_.Observe(
        GlobalBrowserCollection::GetInstance());
  }
}

TangentWindowTagController::~TangentWindowTagController() {
  if (session_service_) {
    session_service_->RemoveObserver(this);
  }
}

void TangentWindowTagController::OnDestroying(SessionServiceBase* service) {
  if (service == session_service_) {
    session_service_->RemoveObserver(this);
    session_service_ = nullptr;
  }
}

void TangentWindowTagController::OnBrowserCreated(
    BrowserWindowInterface* browser) {
  if (browser->GetSessionID() == session_id_) {
    browser_collection_observation_.Reset();
    WriteTags();
  }
}

void TangentWindowTagController::WriteTags() {
  if (!session_service_) {
    return;
  }
  session_service_->AddWindowExtraData(session_id_, kSessionWindowRoleKey,
                                       role_value_);
  if (!space_id_.empty()) {
    session_service_->AddWindowExtraData(session_id_,
                                         kSessionWindowSpaceUuidKey, space_id_);
  }
}

}  // namespace tangent
