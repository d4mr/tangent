// Copyright 2026 The Tangent Authors
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"

#include <algorithm>
#include <utility>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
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
#include "content/public/browser/web_contents.h"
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

struct ContactField {
  const char* key;
  autofill::FieldType type;
};
constexpr ContactField kContactFields[] = {
    {"country", autofill::ADDRESS_HOME_COUNTRY},
    {"name", autofill::NAME_FULL},
    {"company", autofill::COMPANY_NAME},
    {"street", autofill::ADDRESS_HOME_LINE1},
    {"line2", autofill::ADDRESS_HOME_LINE2},
    {"city", autofill::ADDRESS_HOME_CITY},
    {"state", autofill::ADDRESS_HOME_STATE},
    {"postal", autofill::ADDRESS_HOME_ZIP},
    {"email", autofill::EMAIL_ADDRESS},
    {"phone", autofill::PHONE_HOME_WHOLE_NUMBER},
};

base::DictValue ContactFields(const autofill::AutofillProfile& entry) {
  base::DictValue fields;
  for (auto [key, type] : kContactFields)
    fields.Set(key, entry.GetRawInfo(type));
  return fields;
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

const SavedDataPage* SavedDataPage::Find(std::string_view url) {
  for (const auto& page : kSavedDataPages) {
    if (page.url == url)
      return &page;
  }
  return nullptr;
}

TangentSavedDataController::TangentSavedDataController(TangentBrowserView* view,
                                                       Push push)
    : view_(view), push_(std::move(push)) {}

TangentSavedDataController::~TangentSavedDataController() {
  Reset();
}

void TangentSavedDataController::Reset() {
  weak_.InvalidateWeakPtrs();
  on_return_.Reset();
  return_timeout_.Stop();
  page_.reset();
  lock_.Stop();
  hide_.Stop();
  if (auth_)
    auth_->Cancel();
  auth_.reset();
  logins_.reset();
  rows_.clear();
  ids_.clear();
  address_ids_.clear();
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

void TangentSavedDataController::Navigate(std::string_view category) {
  Profile* profile = view_->DisplayedProfile();
  // From Incognito these pages open in a regular window of the same profile.
  if (!profile || !profile->GetOriginalProfile()->IsRegularProfile())
    return;
  for (const auto& route : kSavedDataPages) {
    if (route.category == category)
      return view_->OpenGpuiUrl("new_tab", GURL(route.url));
  }
}

bool TangentSavedDataController::SamePage() const {
  if (!page_ || page_->IsBeingDestroyed() || !profile_ ||
      page_.get() != view_->EffectivePageWebContents() ||
      profile_.get() != view_->DisplayedProfile() ||
      page_->GetBrowserContext() != profile_.get() ||
      page_->GetVisibleURL() != page_->GetLastCommittedURL())
    return false;
  const auto* route = SavedDataPage::Find(page_->GetLastCommittedURL().spec());
  return route && route->category == category_;
}

bool TangentSavedDataController::Current() const {
  return SamePage() && view_->GetWidget() && view_->GetWidget()->IsActive();
}

// Only a verified, committed tab can start a session. A second tab in the
// same profile at the same URL has a different WebContents and starts fresh.
void TangentSavedDataController::Sync(content::WebContents* active) {
  const auto* route =
      active ? SavedDataPage::Find(active->GetVisibleURL().spec()) : nullptr;
  if (!route || active->GetVisibleURL() != active->GetLastCommittedURL() ||
      active != view_->EffectivePageWebContents())
    return Deactivate();
  if (active == page_.get() && SamePage())
    return;
  Open(active, *route);
}

void TangentSavedDataController::Open(content::WebContents* page,
                                      const SavedDataPage& route) {
  Profile* profile = view_->DisplayedProfile();
  if (!profile || !profile->IsRegularProfile() || profile->IsOffTheRecord() ||
      page->GetBrowserContext() != profile)
    return Deactivate();
  Reset();
  page_ = page->GetWeakPtr();
  profile_ = profile->GetWeakPtr();
  category_ = route.category;
  token_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
  if (category_ == "passwords")
    Publish("locked");
  else
    LoadAutofill();
}

void TangentSavedDataController::Reload() {
  if (!SamePage())
    return Deactivate();
  Open(page_.get(), *SavedDataPage::Find(page_->GetLastCommittedURL().spec()));
}

void TangentSavedDataController::ActivationChanged(bool active) {
  if (token_.empty())
    return;
  if (!SamePage())
    return Deactivate();
  if (active && on_return_ && Current()) {
    return_timeout_.Stop();
    std::move(on_return_).Run();
    return;
  }
  // The system prompt takes focus from the window that requested it.
  // Checking displays no entries. Keep the request, never an exposed list.
  if (!active && category_ == "passwords" &&
      (status_ == "ready" || status_ == "loading"))
    Lock();
}

// macOS can deliver the result before the requesting widget becomes key.
// Never publish credentials in the background or keep a late result around.
void TangentSavedDataController::DeferUntilActive(
    base::OnceClosure completion) {
  if (!SamePage())
    return Deactivate();
  on_return_ = std::move(completion);
  return_timeout_.Start(FROM_HERE, base::Seconds(2), this,
                        &TangentSavedDataController::Lock);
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
  if (!Current())
    return;
  for (const auto& route : kSavedDataPages) {
    if (request == route.category)
      return view_->OpenGpuiUrl("current_tab", GURL(route.url));
  }
  if (request == "retry" &&
      (status_ == "unavailable" || status_ == "conflict")) {
    Reload();
  } else if (request == "lock" && category_ == "passwords") {
    Lock();
  } else if (request == "unlock" && category_ == "passwords" &&
             (status_ == "locked" || status_ == "denied")) {
    Authenticate();
  } else if (status_ == "ready") {
    if (request.starts_with("save-address/") && category_ == "addresses") {
      SaveAddress(request.substr(std::string_view("save-address/").size()));
    } else if (request == "manage") {
      const GURL page(
          category_ == "passwords"   ? "chrome://password-manager/passwords"
          : category_ == "addresses" ? "chrome://settings/contactInfo"
                                     : "chrome://settings/payments");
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
  if (!Current()) {
    return DeferUntilActive(base::BindOnce(
        &TangentSavedDataController::Unlocked, weak_.GetWeakPtr(), ok));
  }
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
    return Lock();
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
  if (!Current()) {
    return DeferUntilActive(
        base::BindOnce(&TangentSavedDataController::Revealed,
                       weak_.GetWeakPtr(), index, std::move(value)));
  }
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
  Reload();
}

void TangentSavedDataController::SaveAddress(std::string_view payload) {
  auto* data = autofill::PersonalDataManagerFactory::GetForBrowserContext(
      profile_.get());
  if (!data || !data->IsDataLoaded())
    return Publish("unavailable");
  auto& book = data->address_data_manager();
  if (!book.IsAutofillProfileEnabled() ||
      book.IsAwaitingPendingAddressChanges())
    return Publish("conflict");

  auto edit = base::JSONReader::ReadDict(payload, base::JSON_PARSE_RFC);
  if (!edit)
    return;
  const auto* contact = edit->FindDict("contact");
  const int index = edit->FindInt("index").value_or(-1);
  if (!contact || index < 0 || static_cast<size_t>(index) > address_ids_.size())
    return;
  const bool adding = static_cast<size_t>(index) == address_ids_.size();
  using Entry = autofill::AutofillProfile;
  const Entry* current =
      adding ? nullptr : book.GetProfileByGUID(address_ids_[index]);
  if (!adding &&
      (!current ||
       current->record_type() != Entry::RecordType::kLocalOrSyncable ||
       !rows_[index].GetDict().FindDict("contact") ||
       *rows_[index].GetDict().FindDict("contact") != ContactFields(*current)))
    return Publish("conflict");

  const std::string* country = contact->FindString("country");
  if (!country || country->size() != 2 || !base::IsAsciiUpper((*country)[0]) ||
      !base::IsAsciiUpper((*country)[1]))
    return;
  Entry next =
      current ? *current : Entry(autofill::AddressCountryCode(*country));
  bool populated = false;
  std::vector<std::u16string> street;
  for (auto [key, type] : kContactFields) {
    const auto* text = contact->FindString(key);
    if (!text || text->size() > 1024 ||
        text->find_first_of("\r\n\0", 0, 3) != std::string::npos)
      return;
    auto value = base::UTF8ToUTF16(*text);
    if (type != autofill::ADDRESS_HOME_COUNTRY && !value.empty())
      populated = true;
    if (type == autofill::ADDRESS_HOME_LINE1 ||
        type == autofill::ADDRESS_HOME_LINE2) {
      if (!value.empty())
        street.push_back(value);
      continue;
    }
    if (next.GetRawInfo(type) != value)
      next.SetRawInfoWithVerificationStatus(
          type, value, autofill::VerificationStatus::kUserVerified);
  }
  if (!populated)
    return Publish("conflict");
  const auto third = next.GetRawInfo(autofill::ADDRESS_HOME_LINE3);
  if (!third.empty())
    street.push_back(third);
  const auto lines = base::JoinString(street, u"\n");
  if (lines != next.GetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS))
    next.SetRawInfoWithVerificationStatus(
        autofill::ADDRESS_HOME_STREET_ADDRESS, lines,
        autofill::VerificationStatus::kUserVerified);
  // Follow Chromium's address editor. Incomplete structured subfields are
  // allowed. Only the owner's readback confirms an edit.
  next.FinalizeAfterImport();
  if (current && *current == next)
    return Reload();
  Publish("saving");
  if (adding)
    book.AddProfile(next);
  else
    book.UpdateProfile(next);
  CheckAddressSaved(next.guid(), ContactFields(next),
                    base::TimeTicks::Now() + base::Seconds(5));
}

void TangentSavedDataController::CheckAddressSaved(std::string guid,
                                                   base::DictValue expected,
                                                   base::TimeTicks deadline) {
  if (!SamePage())
    return Deactivate();
  auto* data = autofill::PersonalDataManagerFactory::GetForBrowserContext(
      profile_.get());
  if (!data || !data->IsDataLoaded())
    return Publish("unavailable");
  auto& book = data->address_data_manager();
  if (!book.IsAwaitingPendingAddressChanges()) {
    const auto* saved = book.GetProfileByGUID(guid);
    if (saved && ContactFields(*saved) == expected)
      return Reload();
    return Publish("conflict");
  }
  if (base::TimeTicks::Now() >= deadline)
    return Publish("unavailable");
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentSavedDataController::CheckAddressSaved,
                     weak_.GetWeakPtr(), std::move(guid), std::move(expected),
                     deadline),
      base::Milliseconds(100));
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
      address_ids_.push_back(entry->guid());
      auto name = Line(*entry, {autofill::NAME_FULL, autofill::COMPANY_NAME});
      rows_.Append(
          base::DictValue()
              .Set("contact", ContactFields(*entry))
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
