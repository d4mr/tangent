// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_site_controls.h"

#include <utility>
#include <variant>

#include "base/functional/bind.h"
#include "base/location.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/reading_list/reading_list_model_factory.h"
#include "chrome/browser/ui/chrome_pages.h"
#include "chrome/browser/ssl/chrome_security_state_util.h"
#include "chrome/browser/ui/page_info/chrome_page_info_delegate.h"
#include "chrome/browser/ui/page_info/chrome_page_info_ui_delegate.h"
#include "chrome/common/webui_url_constants.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/page_info/page_info.h"
#include "components/permissions/request_type.h"
#include "components/reading_list/core/reading_list_entry.h"
#include "content/public/browser/web_contents.h"
#include "net/base/url_util.h"
#include "net/cert/x509_certificate.h"
#include "tangent/browser/surfaces/tangent_permission_prompt.h"
#include "url/origin.h"

namespace tangent {

namespace {

// The icon a row draws, as the prompt's wire kind. Settings no prompt asks
// for get kinds of their own; everything else maps through the request type
// Chromium pairs with it, and the rest is kOther with Chromium's title.
surfaces::PermissionKind KindOf(ContentSettingsType type) {
  switch (type) {
    case ContentSettingsType::SOUND:
      return surfaces::PermissionKind::kSound;
    case ContentSettingsType::POPUPS:
      return surfaces::PermissionKind::kPopups;
    case ContentSettingsType::JAVASCRIPT:
      return surfaces::PermissionKind::kJavaScript;
    case ContentSettingsType::AUTO_PICTURE_IN_PICTURE:
      return surfaces::PermissionKind::kAutoPictureInPicture;
    default:
      break;
  }
  const std::optional<permissions::RequestType> request =
      permissions::ContentSettingsTypeToRequestTypeIfExists(type);
  return request ? surfaces::PermissionKindOf(*request)
                 : surfaces::PermissionKind::kOther;
}

ReadingListModel* ReadingListOf(content::WebContents* contents) {
  return ReadingListModelFactory::GetForBrowserContext(
      Profile::FromBrowserContext(contents->GetBrowserContext()));
}

}  // namespace

TangentSiteControls::TangentSiteControls(content::WebContents* contents,
                                         uint64_t generation,
                                         Push push,
                                         base::OnceClosure on_stale)
    : content::WebContentsObserver(contents),
      generation_(generation),
      push_(std::move(push)),
      on_stale_(std::move(on_stale)) {
  const GURL url = contents->GetLastCommittedURL();
  ui_delegate_ = std::make_unique<ChromePageInfoUiDelegate>(contents, url);
  page_info_ = std::make_unique<PageInfo>(
      std::make_unique<ChromePageInfoDelegate>(contents), contents, url);
  facts_.generation = generation_;
  facts_.site = base::UTF16ToUTF8(page_info_->GetSubjectNameForDisplay());
  if (ReadingListModel* model = ReadingListOf(contents)) {
    reading_list_observation_.Observe(model);
  }
  // Identity and permissions present synchronously; site data arrives
  // later. The first push waits for all of it.
  page_info_->InitializeUiState(
      this, base::BindOnce(
                [](TangentSiteControls* self) {
                  self->initialized_ = true;
                  self->Publish();
                },
                // PageInfo is owned here and dies first, so its callback
                // never outlives `this`.
                base::Unretained(this)));
}

TangentSiteControls::~TangentSiteControls() {
  reading_list_observation_.Reset();
  if (page_info_ && web_contents() && !web_contents()->IsBeingDestroyed()) {
    page_info_->OnUIClosing(/*reload_prompt=*/nullptr);
  }
}

void TangentSiteControls::TogglePermission(size_t row) {
  if (row >= permissions_.size() || row >= facts_.permissions.size() ||
      !facts_.permissions[row].settable) {
    LOG(ERROR) << "site_control: permission row " << row << " is not settable";
    return;
  }
  // The stock toggle row's transition (PermissionToggleRowView::
  // OnToggleButtonPressed): Chromium decides what "the other state" is,
  // guard settings and one-time grants included. PageInfo re-presents the
  // list, which re-publishes.
  PageInfo::PermissionInfo permission = permissions_[row];
  PageInfoUI::ToggleBetweenAllowAndBlock(permission);
  page_info_->OnSitePermissionChanged(permission.type, permission.setting,
                                      permission.requesting_origin,
                                      permission.is_one_time);
}

void TangentSiteControls::SetThirdPartyCookiesBlocked(bool blocked) {
  if (facts_.cookies == GpuiSiteCookies::kHidden || facts_.cookies_enforced) {
    LOG(ERROR) << "site_control: third-party cookies are not settable";
    return;
  }
  page_info_->OnThirdPartyToggleClicked(blocked);
}

void TangentSiteControls::ToggleReadingList() {
  ReadingListModel* model = ReadingListOf(web_contents());
  const GURL url = web_contents()->GetLastCommittedURL();
  if (!model || !model->loaded() || !model->IsUrlSupported(url)) {
    return;
  }
  // The model's observer re-publishes; an add may land asynchronously.
  if (model->GetEntryByURL(url)) {
    model->RemoveEntryByURL(url, FROM_HERE);
  } else {
    model->AddOrReplaceEntry(url, base::UTF16ToUTF8(web_contents()->GetTitle()),
                             reading_list::ADDED_VIA_CURRENT_APP,
                             /*estimated_read_time=*/std::nullopt,
                             /*creation_time=*/std::nullopt);
  }
}

void TangentSiteControls::OpenCertificate() {
  if (certificate_) {
    page_info_->OpenCertificateDialog(certificate_.get());
  }
}

GURL TangentSiteControls::SiteSettingsUrl() const {
  // ShowSiteSettingsImpl's rule: a web origin gets its own details page,
  // anything else the content-settings page.
  const GURL url = web_contents()->GetLastCommittedURL();
  if (!url.SchemeIsHTTPOrHTTPS()) {
    return chrome::GetSettingsUrl(chrome::kContentSettingsSubPage);
  }
  return net::AppendQueryParameter(
      chrome::GetSettingsUrl(chrome::kSiteDetailsSubpage), "site",
      url::Origin::Create(url).Serialize());
}

void TangentSiteControls::SetCookieInfo(const CookiesInfo& cookie_info) {
  switch (cookie_info.controls_state) {
    case CookieControlsState::kHidden:
      facts_.cookies = GpuiSiteCookies::kHidden;
      break;
    case CookieControlsState::kBlocked3pc:
      facts_.cookies = GpuiSiteCookies::kBlocked;
      break;
    case CookieControlsState::kAllowed3pc:
      facts_.cookies = GpuiSiteCookies::kAllowed;
      break;
  }
  facts_.cookies_enforced =
      cookie_info.enforcement != CookieControlsEnforcement::kNoEnforcement;
  facts_.cookie_sites_allowed = cookie_info.allowed_sites_count;
  Publish();
}

void TangentSiteControls::SetPermissionInfo(
    const PermissionInfoList& permission_info_list,
    ChosenObjectInfoList chosen_object_info_list) {
  permissions_ = permission_info_list;
  facts_.permissions.clear();
  for (const PageInfo::PermissionInfo& permission : permissions_) {
    GpuiSitePermission row;
    row.kind = static_cast<uint32_t>(KindOf(permission.type));
    row.title =
        base::UTF16ToUTF8(PageInfoUI::PermissionTypeToUIString(permission.type));
    // The stock row's rules (PermissionToggleRowView): only a user-set
    // permission has a toggle; an automatically blocked one shows the reason
    // instead; a non-ContentSetting default (geolocation's precise/approx)
    // has no allow/block toggle Chromium defines.
    const std::u16string blocked_reason =
        ui_delegate_->GetAutomaticallyBlockedReason(permission.type);
    row.state = base::UTF16ToUTF8(
        blocked_reason.empty()
            ? PageInfoUI::PermissionStateToUIString(ui_delegate_.get(),
                                                    permission)
            : blocked_reason);
    row.settable =
        permission.source == content_settings::SettingSource::kUser &&
        blocked_reason.empty() &&
        std::holds_alternative<ContentSetting>(permission.default_setting) &&
        permission.type != ContentSettingsType::CAPTURED_SURFACE_CONTROL;
    row.on = PageInfoUI::IsToggleOn(permission);
    row.in_use = permission.is_in_use;
    facts_.permissions.push_back(std::move(row));
  }
  Publish();
}

void TangentSiteControls::SetIdentityInfo(const IdentityInfo& identity_info) {
  facts_.security_level = static_cast<uint8_t>(
      chrome_security_state::GetSecurityLevel(web_contents()));
  certificate_ = identity_info.certificate;
  facts_.has_certificate = static_cast<bool>(certificate_);
  if (std::unique_ptr<SecurityDescription> description =
          GetSecurityDescription(identity_info)) {
    facts_.security_summary = base::UTF16ToUTF8(description->summary);
    facts_.security_details = base::UTF16ToUTF8(description->details);
  } else {
    facts_.security_summary.clear();
    facts_.security_details.clear();
  }
  Publish();
}

void TangentSiteControls::PrimaryPageChanged(content::Page& page) {
  // This PageInfo describes the page that was committed when the menu
  // opened; a different page under an open menu is a different subject.
  MarkStale();
}

void TangentSiteControls::WebContentsDestroyed() {
  MarkStale();
}

void TangentSiteControls::ReadingListModelLoaded(
    const ReadingListModel* model) {
  Publish();
}

void TangentSiteControls::ReadingListDidApplyChanges(ReadingListModel* model) {
  Publish();
}

void TangentSiteControls::Publish() {
  if (!initialized_ || !web_contents()) {
    return;
  }
  ReadingListModel* model = ReadingListOf(web_contents());
  facts_.in_reading_list =
      model && model->loaded() &&
      model->GetEntryByURL(web_contents()->GetLastCommittedURL());
  push_.Run(facts_);
}

void TangentSiteControls::MarkStale() {
  if (on_stale_) {
    // Posted: the owner destroys `this`, and an observer callback is no
    // place to do it.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, std::move(on_stale_));
  }
}

}  // namespace tangent
