// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_window_tag_controller.h"

#include "base/logging.h"
#include "base/uuid.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

RestoredWindowIdentity ParseRestoredWindowIdentity(
    const std::map<std::string, std::string>& extra_data) {
  using Kind = RestoredWindowIdentity::Kind;
  const auto role = extra_data.find(kSessionWindowRoleKey);
  const auto space = extra_data.find(kSessionWindowSpaceUuidKey);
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
  return ParseRestoredWindowIdentity(extra_data).kind !=
         RestoredWindowIdentity::Kind::kOrdinary;
}

void MaybeAdoptRestoredSpaceHost(
    const std::map<std::string, std::string>& extra_data,
    Browser* browser) {
  if (!browser) {
    return;
  }
  const RestoredWindowIdentity identity =
      ParseRestoredWindowIdentity(extra_data);
  if (identity.kind == RestoredWindowIdentity::Kind::kSpaceHost) {
    AdoptRestoredSpaceHost(identity.space_id, browser);
  } else if (identity.kind == RestoredWindowIdentity::Kind::kFavoritesHost) {
    // The favorites host: same hidden-restore path, per-profile identity
    // (catalog validation = the profile exists and is regular).
    AdoptRestoredFavoritesHost(browser);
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
