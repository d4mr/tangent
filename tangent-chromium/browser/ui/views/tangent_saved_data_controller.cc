// Copyright 2026 The Tangent Authors
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"

#include <algorithm>
#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/uuid.h"
#include "build/build_config.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN) || BUILDFLAG(IS_CHROMEOS)
#include "chrome/browser/device_reauth/chrome_device_authenticator_factory.h"
#endif
#include "chrome/browser/extensions/api/passwords_private/passwords_private_delegate_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/browser/data_model/addresses/autofill_profile.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/device_reauth/device_authenticator.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/gfx/canvas.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/font_list.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

namespace tangent {
namespace {
std::u16string Line(const autofill::AutofillProfile& entry,
                    std::initializer_list<autofill::FieldType> fields) {
  std::vector<std::u16string> parts;
  for (auto field : fields) {
    auto value = entry.GetRawInfo(field);
    if (!value.empty())
      parts.push_back(std::move(value));
  }
  return base::JoinString(parts, u", ");
}

bool Category(std::string_view value) {
  return value == "passwords" || value == "addresses" || value == "payments";
}

base::DictValue Presentation(const std::string& category,
                             const std::string& token,
                             const std::string& status,
                             const base::ListValue& rows) {
  return base::DictValue()
      .Set("category", category)
      .Set("token", token)
      .Set("status", status)
      .Set("rows", rows.Clone());
}
}  // namespace

TangentSavedDataController::TangentSavedDataController(TangentBrowserView* view,
                                                       Push push)
    : view_(view), push_(std::move(push)) {}

TangentSavedDataController::~TangentSavedDataController() {
  Reset();
}

void TangentSavedDataController::Reset() {
  weak_.InvalidateWeakPtrs();
  lock_.Stop();
  hide_.Stop();
  if (auth_)
    auth_->Cancel();
  auth_.reset();
  logins_.reset();
  rows_.clear();
  ids_.clear();
  token_.clear();
  status_.clear();
  category_.clear();
  profile_.reset();
}

void TangentSavedDataController::Publish(std::string_view status) {
  status_ = status;
  push_.Run(base::WriteJson(Presentation(category_, token_, status_, rows_))
                .value_or(""),
            {});
}

bool TangentSavedDataController::Current() const {
  return profile_ && profile_.get() == view_->DisplayedProfile() &&
         view_->GetWidget() && view_->GetWidget()->IsActive();
}

void TangentSavedDataController::Open(std::string_view category) {
  if (!Category(category))
    return;
  Profile* profile = view_->DisplayedProfile();
  if (!profile || !profile->IsRegularProfile() || profile->IsOffTheRecord()) {
    Deactivate();
    return;
  }
  std::string next(category);
  Reset();
  profile_ = profile->GetWeakPtr();
  category_ = std::move(next);
  token_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
  if (category_ == "passwords")
    Publish("locked");
  else
    LoadAutofill();
}

void TangentSavedDataController::ProfileChanged(Profile* profile) {
  if (!token_.empty() && (!profile_ || profile_.get() != profile))
    Deactivate();
}

void TangentSavedDataController::Deactivate() {
  if (token_.empty())
    return;
  Reset();
  push_.Run("", {});
}

void TangentSavedDataController::Action(std::string_view request) {
  if (token_.empty() || !request.starts_with(token_ + "/"))
    return;
  request.remove_prefix(token_.size() + 1);
  if (request == "close" || !Current()) {
    Deactivate();
  } else if (Category(request)) {
    Open(request);
  } else if (request == "retry" && status_ == "unavailable") {
    Open(category_);
  } else if (request == "lock" && category_ == "passwords") {
    Lock();
  } else if (request == "unlock" && category_ == "passwords" &&
             (status_ == "locked" || status_ == "denied")) {
    Authenticate();
  } else if (status_ == "ready") {
    if (request == "manage") {
      const GURL page(
          category_ == "passwords"   ? "chrome://password-manager/passwords"
          : category_ == "addresses" ? "chrome://settings/contactInfo"
                                     : "chrome://settings/payments");
      auto profile = profile_;
      Deactivate();
      if (profile && profile.get() == view_->DisplayedProfile())
        view_->OpenGpuiUrl("new_tab", page);
    } else if (category_ == "passwords" && request == "hide") {
      Hide();
    } else if (category_ == "passwords" && request.starts_with("show/")) {
      size_t index;
      if (base::StringToSizeT(request.substr(5), &index) && index < ids_.size())
        Show(index);
    }
  }
}

void TangentSavedDataController::Authenticate() {
  // Chromium's platform factory has no desktop Linux implementation. Do not
  // accept a password manager's unsupported-platform success fallback.
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN) || BUILDFLAG(IS_CHROMEOS)
  auth_ = ChromeDeviceAuthenticatorFactory::GetForProfile(
      profile_.get(), device_reauth::DeviceAuthParams(
                          base::TimeDelta(),
                          device_reauth::DeviceAuthSource::kPasswordManager));
  if (auth_ && auth_->CanAuthenticateWithBiometricOrScreenLock()) {
    Publish("checking");
    auth_->AuthenticateWithMessage(
        u"Unlock saved passwords in Tangent",
        base::BindOnce(&TangentSavedDataController::Unlocked,
                       weak_.GetWeakPtr()));
    return;
  }
#endif
  Publish("unsupported");
}

void TangentSavedDataController::Unlocked(bool ok) {
  if (!Current())
    return Deactivate();
  if (!ok)
    return Publish("denied");
  logins_ = extensions::PasswordsPrivateDelegateFactory::GetForBrowserContext(
      profile_.get(), true);
  if (!logins_)
    return Publish("unavailable");
  lock_.Start(FROM_HERE, base::Minutes(1), this,
              &TangentSavedDataController::Lock);
  Publish("loading");
  logins_->GetSavedPasswordsList(
      base::BindOnce(&TangentSavedDataController::Logins, weak_.GetWeakPtr()));
}

void TangentSavedDataController::Logins(
    const extensions::PasswordsPrivateDelegate::UiEntries& entries) {
  if (!Current())
    return Deactivate();
  for (const auto& entry : entries) {
    if (entry.is_passkey || entry.federation_text ||
        entry.affiliated_domains.empty())
      continue;
    rows_.Append(base::DictValue()
                     .Set("title", entry.affiliated_domains.front().name)
                     .Set("detail", entry.username.empty() ? "No username"
                                                           : entry.username));
    ids_.push_back(entry.id);
  }
  Publish("ready");
}

void TangentSavedDataController::Show(size_t index) {
  if (!logins_ || !lock_.IsRunning())
    return Lock();
  hide_.Stop();
  Publish("checking");
  auto manager = logins_;
  manager->RequestPlaintextPassword(
      ids_[index], extensions::api::passwords_private::PlaintextReason::kView,
      base::BindOnce(&TangentSavedDataController::Revealed, weak_.GetWeakPtr(),
                     index));
}

void TangentSavedDataController::Revealed(size_t index,
                                          std::optional<std::u16string> value) {
  if (!Current())
    return Deactivate();
  if (!value || !lock_.IsRunning() || index >= ids_.size())
    return Lock();
  // Render here so the value never becomes UI text, a search term, an
  // accessibility name, a JSON field, a diagnostic or a clipboard action.
  gfx::FontList font;
  const int width = gfx::Canvas::GetStringWidth(*value, font) + 4;
  if (width <= 4 || width > 4096)
    return Lock();
  const gfx::Size size(width, std::max(24, font.GetHeight()));
  gfx::Canvas canvas(size, 2.f, false);
  canvas.DrawStringRectWithFlags(
      *value, font, SK_ColorWHITE, gfx::Rect(size),
      gfx::Canvas::TEXT_ALIGN_LEFT | gfx::Canvas::NO_SUBPIXEL_RENDERING);
  auto png = gfx::PNGCodec::EncodeBGRASkBitmap(canvas.GetBitmap(), false);
  if (!png)
    return Lock();
  status_ = "ready";
  auto presentation = Presentation(category_, token_, status_, rows_);
  presentation.Set("selected", static_cast<int>(index));
  hide_.Start(FROM_HERE, base::Seconds(15), this,
              &TangentSavedDataController::Hide);
  push_.Run(base::WriteJson(presentation).value_or(""), *png);
}

void TangentSavedDataController::Hide() {
  hide_.Stop();
  Publish("ready");
}

void TangentSavedDataController::Lock() {
  Open("passwords");
}

void TangentSavedDataController::LoadAutofill() {
  auto* data = autofill::PersonalDataManagerFactory::GetForBrowserContext(
      profile_.get());
  if (!data || !data->IsDataLoaded())
    return Publish("unavailable");
  if (category_ == "addresses") {
    auto& book = data->address_data_manager();
    if (book.IsAwaitingPendingAddressChanges())
      return Publish("unavailable");
    for (const auto* entry : book.GetProfilesByRecordType(
             autofill::AutofillProfile::RecordType::kLocalOrSyncable)) {
      auto name = Line(*entry, {autofill::NAME_FULL, autofill::COMPANY_NAME});
      rows_.Append(
          base::DictValue()
              .Set("title", name.empty() ? u"Saved contact" : name)
              .Set("detail",
                   Line(*entry, {autofill::ADDRESS_HOME_STREET_ADDRESS,
                                 autofill::ADDRESS_HOME_CITY,
                                 autofill::ADDRESS_HOME_STATE,
                                 autofill::ADDRESS_HOME_ZIP,
                                 autofill::ADDRESS_HOME_COUNTRY}))
              .Set("extra", Line(*entry, {autofill::EMAIL_ADDRESS,
                                          autofill::PHONE_HOME_WHOLE_NUMBER})));
    }
  } else {
    auto& payments = data->payments_data_manager();
    for (const auto* card : payments.GetLocalCreditCards()) {
      rows_.Append(
          base::DictValue()
              .Set("title", card->NetworkAndLastFourDigits())
              .Set("detail", card->AbbreviatedExpirationDateForDisplay(true)));
    }
    for (const auto* account : payments.GetLocalIbans()) {
      rows_.Append(
          base::DictValue()
              .Set("title",
                   account->GetIdentifierStringForAutofillDisplay(true))
              .Set("detail", "Bank account · IBAN")
              .Set("bank", true));
    }
  }
  Publish("ready");
}

}  // namespace tangent
