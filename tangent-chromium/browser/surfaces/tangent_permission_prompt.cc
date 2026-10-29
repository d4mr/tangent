// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_permission_prompt.h"

#include <utility>

#include "base/check.h"
#include "base/memory/ptr_util.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/url_identity.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/permissions/permission_request.h"
#include "components/permissions/permission_uma_util.h"
#include "components/permissions/permission_util.h"
#include "components/permissions/request_type.h"
#include "content/public/browser/web_contents.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {

namespace {

// The same identity rules the stock prompt uses
// (chrome/browser/ui/views/permissions/permission_prompt_base_view.cc), so the
// origin a user is asked about is formatted identically to Chromium's.
constexpr UrlIdentity::TypeSet kAllowedIdentityTypes = {
    UrlIdentity::Type::kDefault, UrlIdentity::Type::kChromeExtension,
    UrlIdentity::Type::kIsolatedWebApp, UrlIdentity::Type::kFile};

constexpr UrlIdentity::FormatOptions kIdentityOptions = {
    .default_options = {
        UrlIdentity::DefaultFormatOptions::kOmitCryptographicScheme}};

std::string FormatOrigin(content::WebContents* contents, const GURL& url) {
  Profile* profile =
      Profile::FromBrowserContext(contents->GetBrowserContext());
  return base::UTF16ToUTF8(
      UrlIdentity::CreateFromUrl(profile, url, kAllowedIdentityTypes,
                                 kIdentityOptions)
          .name);
}

PermissionKind KindOf(permissions::RequestType type) {
  using permissions::RequestType;
  switch (type) {
    case RequestType::kCameraStream:
      return PermissionKind::kCamera;
    case RequestType::kMicStream:
      return PermissionKind::kMicrophone;
    case RequestType::kCameraPanTiltZoom:
      return PermissionKind::kCameraPanTiltZoom;
    case RequestType::kGeolocation:
      return PermissionKind::kGeolocation;
    case RequestType::kNotifications:
      return PermissionKind::kNotifications;
    case RequestType::kClipboard:
      return PermissionKind::kClipboard;
    case RequestType::kMidiSysex:
      return PermissionKind::kMidiSysex;
    case RequestType::kStorageAccess:
    case RequestType::kTopLevelStorageAccess:
      return PermissionKind::kStorageAccess;
    case RequestType::kWindowManagement:
      return PermissionKind::kWindowManagement;
    case RequestType::kLocalFonts:
      return PermissionKind::kLocalFonts;
    case RequestType::kIdleDetection:
      return PermissionKind::kIdleDetection;
    case RequestType::kMultipleDownloads:
      return PermissionKind::kMultipleDownloads;
    case RequestType::kRegisterProtocolHandler:
      return PermissionKind::kProtocolHandler;
    case RequestType::kLocalNetwork:
    case RequestType::kLoopbackNetwork:
      return PermissionKind::kLocalNetwork;
    case RequestType::kKeyboardLock:
      return PermissionKind::kKeyboardLock;
    case RequestType::kPointerLock:
      return PermissionKind::kPointerLock;
    case RequestType::kVrSession:
      return PermissionKind::kVr;
    case RequestType::kArSession:
      return PermissionKind::kAr;
    case RequestType::kHandTracking:
      return PermissionKind::kHandTracking;
    case RequestType::kFileSystemAccess:
      return PermissionKind::kFileSystemAccess;
    case RequestType::kSensors:
      return PermissionKind::kSensors;
    case RequestType::kWebAppInstallation:
      return PermissionKind::kWebAppInstallation;
    case RequestType::kCapturedSurfaceControl:
      return PermissionKind::kCapturedSurfaceControl;
    case RequestType::kIdentityProvider:
      return PermissionKind::kIdentityProvider;
    // FedCM's ambient sign-in: no kind of its own; the card shows
    // Chromium's name for it.
    case RequestType::kAmbientLogin:
    case RequestType::kDiskQuota:
      return PermissionKind::kOther;
  }
  return PermissionKind::kOther;
}

// Mirrors PermissionPromptBubbleBaseView::IsOneTimePermission: "Allow this
// time" is offered only when every request supports a temporary grant.
bool EveryRequestSupportsTemporaryGrant(
    permissions::PermissionPrompt::Delegate& delegate) {
  for (const auto& request : delegate.Requests()) {
    const std::optional<ContentSettingsType> type =
        permissions::RequestTypeToContentSettingsType(request->request_type());
    if (!type ||
        !permissions::PermissionUtil::DoesSupportTemporaryGrants(*type)) {
      return false;
    }
  }
  return true;
}

}  // namespace

// static
std::unique_ptr<permissions::PermissionPrompt> TangentPermissionPrompt::Create(
    content::WebContents* web_contents,
    Delegate* delegate) {
  CHECK(web_contents);
  CHECK(delegate);
  if (delegate->Requests().empty()) {
    return nullptr;
  }
  return base::WrapUnique(new TangentPermissionPrompt(web_contents, delegate));
}

TangentPermissionPrompt::TangentPermissionPrompt(
    content::WebContents* web_contents,
    Delegate* delegate)
    : web_contents_(web_contents), delegate_(delegate) {
  surface_ = TangentTabSurfaces::Register(web_contents_, this, BuildFacts());
}

TangentPermissionPrompt::~TangentPermissionPrompt() = default;

PermissionPromptFacts TangentPermissionPrompt::BuildFacts() const {
  PermissionPromptFacts facts;
  const GURL requesting = delegate_->GetRequestingOrigin();
  const GURL embedding = delegate_->GetEmbeddingOrigin();
  facts.origin = FormatOrigin(web_contents_, requesting);
  if (embedding.is_valid() &&
      url::Origin::Create(embedding) != url::Origin::Create(requesting)) {
    facts.embedding_origin = FormatOrigin(web_contents_, embedding);
  }
  for (const auto& request : delegate_->Requests()) {
    facts.requests.push_back(PermissionRequestFacts{
        KindOf(request->request_type()),
        base::UTF16ToUTF8(request->GetMessageTextFragment())});
  }
  facts.allow_once_available = EveryRequestSupportsTemporaryGrant(*delegate_);
  facts.quiet = delegate_->ShouldCurrentRequestUseQuietUI();
  return facts;
}

bool TangentPermissionPrompt::OnSurfaceAction(const SurfaceAnswer& answer) {
  // Approximate geolocation has no desktop UI upstream either
  // (crbug.com/465377568); the options are always monostate.
  const PromptOptions options = std::monostate();
  switch (answer.action) {
    case SurfaceAction::kAllow:
      delegate_->Accept(options);
      return true;
    case SurfaceAction::kAllowOnce:
      if (!EveryRequestSupportsTemporaryGrant(*delegate_)) {
        return false;
      }
      delegate_->AcceptThisTime(options);
      return true;
    case SurfaceAction::kDeny:
      delegate_->Deny(options);
      return true;
    case SurfaceAction::kDismiss:
      delegate_->Dismiss(options);
      return true;
    case SurfaceAction::kChoose:
    case SurfaceAction::kRescan:
    case SurfaceAction::kOpenSettings:
    case SurfaceAction::kSignIn:
    case SurfaceAction::kFollowLink:
    case SurfaceAction::kFind:
    case SurfaceAction::kFindNext:
    case SurfaceAction::kFindPrevious:
    case SurfaceAction::kOpen:
    case SurfaceAction::kClose:
    case SurfaceAction::kDone:
      return false;
  }
  return false;
}

bool TangentPermissionPrompt::UpdateAnchor() {
  // Nothing is anchored to a Chromium view; where the surface renders is
  // derived from which window displays the contents.
  return true;
}

permissions::PermissionPrompt::TabSwitchingBehavior
TangentPermissionPrompt::GetTabSwitchingBehavior() {
  // The surface is a fact of the tab and renders only while some window
  // displays the tab, so the prompt can simply stay alive across switches
  // (and across Tangent's host/viewport transplants).
  return TabSwitchingBehavior::kKeepPromptAlive;
}

permissions::PermissionPromptDisposition
TangentPermissionPrompt::GetPromptDisposition() const {
  return delegate_->ShouldCurrentRequestUseQuietUI()
             ? permissions::PermissionPromptDisposition::
                   LOCATION_BAR_LEFT_QUIET_CHIP
             : permissions::PermissionPromptDisposition::ANCHORED_BUBBLE;
}

bool TangentPermissionPrompt::IsAskPrompt() const {
  return true;
}

std::optional<gfx::Rect> TangentPermissionPrompt::GetViewBoundsInScreen()
    const {
  return std::nullopt;
}

std::vector<permissions::ElementAnchoredBubbleVariant>
TangentPermissionPrompt::GetPromptVariants() const {
  return {};
}

std::optional<permissions::feature_params::PermissionElementPromptPosition>
TangentPermissionPrompt::GetPromptPosition() const {
  return std::nullopt;
}

}  // namespace tangent::surfaces
