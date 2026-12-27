// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_permission_prompt.h"

#include <algorithm>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/memory/ptr_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/permissions/system/system_permission_settings.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/url_identity.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/permissions/embedded_permission_prompt_flow_model.h"
#include "components/permissions/permission_request.h"
#include "components/permissions/permission_util.h"
#include "components/permissions/request_type.h"
#include "content/public/browser/web_contents.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {

namespace {

using EmbeddedVariant = permissions::EmbeddedPermissionPromptFlowModel::Variant;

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

std::string DescribeRequestedPermissions(
    permissions::PermissionPrompt::Delegate& delegate) {
  bool camera = false;
  bool mic = false;
  bool location = false;
  for (const auto& request : delegate.Requests()) {
    switch (request->request_type()) {
      case permissions::RequestType::kCameraStream:
      case permissions::RequestType::kCameraPanTiltZoom:
        camera = true;
        break;
      case permissions::RequestType::kMicStream:
        mic = true;
        break;
      case permissions::RequestType::kGeolocation:
        location = true;
        break;
      default:
        break;
    }
  }
  if (camera && mic) {
    return "Camera & Microphone";
  }
  if (camera) {
    return "Camera";
  }
  if (mic) {
    return "Microphone";
  }
  if (location) {
    return "Location";
  }
  return "this permission";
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
  auto* flow_model = delegate_->GetEmbeddedPromptFlowModel();
  if (!flow_model) {
    surface_ = TangentTabSurfaces::Register(web_contents_, this, BuildFacts());
    return;
  }

  const EmbeddedVariant variant = flow_model->prompt_variant();
  flow_model->RecordElementAnchoredBubbleVariantUMA(variant);
  switch (variant) {
    case EmbeddedVariant::kAsk:
    case EmbeddedVariant::kPreviouslyDenied:
      surface_ =
          TangentTabSurfaces::Register(web_contents_, this, BuildFacts());
      break;
    case EmbeddedVariant::kOsPrompt:
      // The site decision is already recorded (often already finalized on the
      // requests); never show a second Allow/Deny card. Request macOS system
      // permission asynchronously so `view_` is installed on the manager first.
      flow_model->StartFirstDisplayTime();
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentPermissionPrompt::PromptForOsPermission,
                         weak_factory_.GetWeakPtr()));
      break;
    case EmbeddedVariant::kOsSystemSettings:
      flow_model->StartFirstDisplayTime();
      surface_ = TangentTabSurfaces::Register(web_contents_, this,
                                              BuildEmbeddedNoticeFacts());
      break;
    case EmbeddedVariant::kPreviouslyGranted:
    case EmbeddedVariant::kAdministratorGranted:
    case EmbeddedVariant::kAdministratorDenied:
      surface_ = TangentTabSurfaces::Register(web_contents_, this,
                                              BuildEmbeddedNoticeFacts());
      break;
    case EmbeddedVariant::kUninitialized:
      break;
  }
}

TangentPermissionPrompt::~TangentPermissionPrompt() = default;

bool TangentPermissionPrompt::AnyRequestDecisionFinalized() const {
  return std::ranges::any_of(
      delegate_->Requests(),
      &permissions::PermissionRequest::IsDecisionFinalized);
}

void TangentPermissionPrompt::PromptForOsPermission() {
  const auto& requests = delegate_->Requests();
  if (requests.empty()) {
    return;
  }

  std::vector<ContentSettingsType> types;
  types.reserve(requests.size());
  for (const auto& request : requests) {
    const ContentSettingsType type = request->GetContentSettingsType();
    if (std::ranges::find(types, type) == types.end()) {
      types.push_back(type);
    }
  }

  // If the OS no longer needs a prompt for any of the types (for instance,
  // granted in parallel), advance the embedded flow directly.
  if (std::ranges::none_of(types, &system_permission_settings::CanPrompt)) {
    delegate_->AdvanceOrFinalizeEmbeddedPromptFlow();
    return;
  }

  for (ContentSettingsType type : types) {
    system_permission_settings::Request(
        type,
        base::BindOnce(
            &TangentPermissionPrompt::OnRequestSystemPermissionResponse,
            weak_factory_.GetWeakPtr()));
  }
}

void TangentPermissionPrompt::OnRequestSystemPermissionResponse() {
  for (const auto& request : delegate_->Requests()) {
    if (system_permission_settings::CanPrompt(
            request->GetContentSettingsType())) {
      return;
    }
  }
  delegate_->AdvanceOrFinalizeEmbeddedPromptFlow();
}

void TangentPermissionPrompt::OpenSystemSettingsOrAdvance() {
  for (const auto& request : delegate_->Requests()) {
    const ContentSettingsType type = request->GetContentSettingsType();
    if (system_permission_settings::IsDenied(type)) {
      system_permission_settings::OpenSystemSettings(web_contents_, type);
      return;
    }
  }
  if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
    flow_model->PrecalculateVariantsForMetrics();
  }
  delegate_->AdvanceOrFinalizeEmbeddedPromptFlow();
}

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
        PermissionKindOf(request->request_type()),
        base::UTF16ToUTF8(request->GetMessageTextFragment())});
  }
  facts.allow_once_available = EveryRequestSupportsTemporaryGrant(*delegate_);
  facts.quiet = delegate_->ShouldCurrentRequestUseQuietUI();
  return facts;
}

InfoBarFacts TangentPermissionPrompt::BuildEmbeddedNoticeFacts() const {
  InfoBarFacts facts;
  const std::string origin =
      FormatOrigin(web_contents_, delegate_->GetRequestingOrigin());
  const std::string what = DescribeRequestedPermissions(*delegate_);
  auto* flow_model = delegate_->GetEmbeddedPromptFlowModel();
  const EmbeddedVariant variant =
      flow_model ? flow_model->prompt_variant() : EmbeddedVariant::kUninitialized;

  switch (variant) {
    case EmbeddedVariant::kOsSystemSettings:
      facts.title = "Turn on " + what + " in System Settings";
      facts.message = origin +
                      " needs macOS access in Privacy & Security settings.";
      facts.ok_label = "Open System Settings";
      facts.cancel_label = "Not now";
      break;
    case EmbeddedVariant::kPreviouslyGranted:
      facts.title = origin + " already has access";
      facts.message = what + " is allowed for this site.";
      facts.ok_label = "Continue allowing";
      facts.cancel_label = "Stop allowing";
      break;
    case EmbeddedVariant::kAdministratorGranted:
      facts.title = what + " is allowed by your administrator";
      facts.message = origin + " has access managed by policy.";
      facts.ok_label = "OK";
      break;
    case EmbeddedVariant::kAdministratorDenied:
      facts.title = what + " is blocked by your administrator";
      facts.message = origin + " cannot use " + what + " under current policy.";
      facts.ok_label = "OK";
      break;
    case EmbeddedVariant::kAsk:
    case EmbeddedVariant::kPreviouslyDenied:
    case EmbeddedVariant::kOsPrompt:
    case EmbeddedVariant::kUninitialized:
      break;
  }
  facts.closeable = true;
  return facts;
}

bool TangentPermissionPrompt::OnSurfaceAction(const SurfaceAnswer& answer) {
  // Approximate geolocation has no desktop UI upstream either
  // (crbug.com/465377568); the options are always monostate.
  const PromptOptions options = std::monostate();

  if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
    switch (flow_model->prompt_variant()) {
      case EmbeddedVariant::kOsSystemSettings:
        if (answer.action == SurfaceAction::kAllow ||
            answer.action == SurfaceAction::kOpenSettings) {
          OpenSystemSettingsOrAdvance();
          return true;
        }
        if (answer.action == SurfaceAction::kDeny ||
            answer.action == SurfaceAction::kDismiss) {
          delegate_->Dismiss(options);
          return true;
        }
        return false;
      case EmbeddedVariant::kPreviouslyGranted:
        if (answer.action == SurfaceAction::kDeny) {
          if (AnyRequestDecisionFinalized()) {
            delegate_->Dismiss(options);
          } else {
            flow_model->PrecalculateVariantsForMetrics();
            delegate_->Deny(options);
          }
          return true;
        }
        if (answer.action == SurfaceAction::kAllow ||
            answer.action == SurfaceAction::kDismiss) {
          delegate_->Dismiss(options);
          return true;
        }
        return false;
      case EmbeddedVariant::kAdministratorGranted:
      case EmbeddedVariant::kAdministratorDenied:
      case EmbeddedVariant::kOsPrompt:
        if (answer.action == SurfaceAction::kAllow ||
            answer.action == SurfaceAction::kDeny ||
            answer.action == SurfaceAction::kDismiss) {
          delegate_->Dismiss(options);
          return true;
        }
        return false;
      case EmbeddedVariant::kAsk:
      case EmbeddedVariant::kPreviouslyDenied:
        break;
      case EmbeddedVariant::kUninitialized:
        return false;
    }
  }

  switch (answer.action) {
    case SurfaceAction::kAllow:
      if (AnyRequestDecisionFinalized()) {
        delegate_->Dismiss(options);
        return true;
      }
      if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
        flow_model->PrecalculateVariantsForMetrics();
      }
      delegate_->Accept(options);
      return true;
    case SurfaceAction::kAllowOnce:
      if (!EveryRequestSupportsTemporaryGrant(*delegate_)) {
        return false;
      }
      if (AnyRequestDecisionFinalized()) {
        delegate_->Dismiss(options);
        return true;
      }
      if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
        flow_model->PrecalculateVariantsForMetrics();
      }
      delegate_->AcceptThisTime(options);
      return true;
    case SurfaceAction::kDeny:
      if (AnyRequestDecisionFinalized()) {
        delegate_->Dismiss(options);
        return true;
      }
      if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
        flow_model->PrecalculateVariantsForMetrics();
      }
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
  if (delegate_->GetEmbeddedPromptFlowModel()) {
    return TabSwitchingBehavior::kDestroyPromptAndIgnoreRequest;
  }
  // The surface is a fact of the tab and renders only while some window
  // displays the tab, so the prompt can simply stay alive across switches
  // (and across Tangent's host/viewport transplants).
  return TabSwitchingBehavior::kKeepPromptAlive;
}

permissions::PermissionPromptDisposition
TangentPermissionPrompt::GetPromptDisposition() const {
  if (delegate_->GetEmbeddedPromptFlowModel()) {
    return permissions::PermissionPromptDisposition::ELEMENT_ANCHORED_BUBBLE;
  }
  return delegate_->ShouldCurrentRequestUseQuietUI()
             ? permissions::PermissionPromptDisposition::
                   LOCATION_BAR_LEFT_QUIET_CHIP
             : permissions::PermissionPromptDisposition::ANCHORED_BUBBLE;
}

bool TangentPermissionPrompt::IsAskPrompt() const {
  if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
    return flow_model->prompt_variant() == EmbeddedVariant::kAsk;
  }
  return true;
}

std::optional<gfx::Rect> TangentPermissionPrompt::GetViewBoundsInScreen()
    const {
  return std::nullopt;
}

std::vector<permissions::ElementAnchoredBubbleVariant>
TangentPermissionPrompt::GetPromptVariants() const {
  if (auto* flow_model = delegate_->GetEmbeddedPromptFlowModel()) {
    return flow_model->GetPromptVariants();
  }
  return {};
}

std::optional<permissions::feature_params::PermissionElementPromptPosition>
TangentPermissionPrompt::GetPromptPosition() const {
  return std::nullopt;
}

PermissionKind PermissionKindOf(permissions::RequestType type) {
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

}  // namespace tangent::surfaces
