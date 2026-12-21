// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_address_save.h"

#include <optional>
#include <utility>

#include "base/memory/ref_counted.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/global_features.h"
#include "chrome/browser/ui/autofill/autofill_bubble_base.h"
#include "chrome/browser/ui/autofill/save_address_bubble_controller.h"
#include "chrome/browser/ui/autofill/update_address_bubble_controller.h"
#include "components/application_locale_storage/application_locale_storage.h"
#include "components/autofill/core/browser/data_model/addresses/autofill_profile_comparator.h"
#include "components/autofill/core/browser/geo/phone_number_i18n.h"
#include "components/autofill/core/browser/ui/addresses/autofill_address_util.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace tangent::surfaces {
namespace {

using Decision = autofill::AutofillClient::AddressPromptUserDecision;
using Save = autofill::SaveAddressBubbleController;
using Update = autofill::UpdateAddressBubbleController;

const autofill::AutofillProfile& Proposed(const Save& save) {
  return save.GetAutofillProfile();
}
const autofill::AutofillProfile& Proposed(const Update& update) {
  return update.GetProfileToSave();
}

Decision Decline(const Save& save) {
  return save.GetCancelCallbackValue();
}
Decision Decline(const Update&) {
  return Decision::kDeclined;
}

AddressSaveFacts Facts(const Save& save) {
  return {.address = base::UTF16ToUTF8(save.GetAddressSummary()),
          .phone = base::UTF16ToUTF8(save.GetProfilePhone()),
          .email = base::UTF16ToUTF8(save.GetProfileEmail()),
          .account = Proposed(save).IsAccountProfile(),
          .migration = Decline(save) == Decision::kNever};
}

AddressSaveFacts Facts(const Update& update) {
  const auto& locale =
      g_browser_process->GetFeatures()->application_locale_storage()->GetTag();
  const auto& profile = Proposed(update);
  AddressSaveFacts facts;
  facts.address = base::UTF16ToUTF8(autofill::GetEnvelopeStyleAddress(
      profile, locale, /*include_recipient=*/true, /*include_country=*/true));
  facts.phone = base::UTF16ToUTF8(
      autofill::i18n::GetFormattedPhoneNumberForDisplay(profile, locale));
  facts.email =
      base::UTF16ToUTF8(profile.GetInfo(autofill::EMAIL_ADDRESS, locale));
  facts.update = true;
  facts.account = profile.IsAccountProfile();
  // Same argument order as UpdateAddressProfileView. Only show previous
  // values which would be replaced, never repeat unchanged fields.
  for (const auto& change : autofill::GetProfileDifferenceForUi(
           profile, update.GetOriginalProfile(), locale)) {
    if (!change.second_value.empty()) {
      facts.previous.push_back(base::UTF16ToUTF8(change.second_value));
    }
  }
  return facts;
}

// AutofillBubbleBase owns its lifetime. Chromium keeps a non-owning pointer
// until OnBubbleClosed and calls Hide even on WebContents destruction.
template <class Controller>
class AddressCard final : public autofill::AutofillBubbleBase,
                          public content::WebContentsObserver,
                          public SurfaceClient,
                          public base::RefCounted<AddressCard<Controller>> {
 public:
  AddressCard(content::WebContents* contents,
              std::unique_ptr<Controller> controller)
      : content::WebContentsObserver(contents),
        controller_(std::move(controller)),
        surface_(
            TangentTabSurfaces::Register(contents, this, Facts(*controller_))) {
  }

  static AddressCard* Show(content::WebContents* contents,
                           std::unique_ptr<Controller> controller) {
    auto card =
        base::MakeRefCounted<AddressCard>(contents, std::move(controller));
    card->visible_ = card;
    return card.get();
  }

  void Hide() override {
    if (!visible_) {
      return;
    }
    auto keep_alive = std::move(visible_);
    Observe(nullptr);
    surface_ = ScopedSurface();
    controller_->OnBubbleClosed();
  }

  bool IsMouseHovered() const override { return false; }

  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!visible_ || !surface_.is_registered() ||
        (answer.action != SurfaceAction::kAllow &&
         answer.action != SurfaceAction::kDeny &&
         answer.action != SurfaceAction::kDismiss)) {
      return false;
    }
    // A decision can synchronously hide this bubble and start another one.
    // Retire the ID first and keep this controller alive through its reply.
    auto keep_alive = visible_;
    surface_ = ScopedSurface();
    if (answer.action == SurfaceAction::kAllow) {
      controller_->OnUserDecision(Decision::kAccepted, Proposed(*controller_));
    } else if (answer.action == SurfaceAction::kDeny) {
      controller_->OnUserDecision(Decline(*controller_), std::nullopt);
    }
    Hide();
    return true;
  }

 private:
  friend class base::RefCounted<AddressCard>;
  ~AddressCard() override = default;

  void OnVisibilityChanged(content::Visibility visibility) override {
    if (visibility == content::Visibility::HIDDEN) {
      Hide();
    }
  }
  void DidToggleFullscreenModeForTab(bool, bool) override { Hide(); }

  const std::unique_ptr<Controller> controller_;
  ScopedSurface surface_;
  scoped_refptr<AddressCard> visible_;
};

}  // namespace

autofill::AutofillBubbleBase* ShowAddressCard(
    content::WebContents* contents,
    std::unique_ptr<Save> controller) {
  return AddressCard<Save>::Show(contents, std::move(controller));
}

autofill::AutofillBubbleBase* ShowAddressCard(
    content::WebContents* contents,
    std::unique_ptr<Update> controller) {
  return AddressCard<Update>::Show(contents, std::move(controller));
}

}  // namespace tangent::surfaces
