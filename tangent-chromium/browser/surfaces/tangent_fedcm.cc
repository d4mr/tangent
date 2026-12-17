// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_fedcm.h"

#include <algorithm>
#include <utility>

#include "base/functional/bind.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/ui/views/webid/fedcm_modal_dialog_view.h"
#include "chrome/browser/ui/views/webid/webid_utils.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/window_open_disposition.h"
#include "url/origin.h"

namespace tangent::surfaces {
namespace {
using Controller = content::IdentityRequestDialogController;
using Reason = Controller::DismissReason;
using Rp = content::RelyingPartyData;
using Mode = blink::mojom::RpMode;
using Context = blink::mojom::RpContext;
using Metadata = content::IdentityProviderMetadata;
using Field = content::IdentityRequestDialogDisclosureField;

std::string AccountLabel(const Account& account) {
  return account.display_name + " (" + account.display_identifier + ")";
}

std::string Disclosure(const Account& account) {
  std::vector<std::string> fields;
  for (Field field : account.fields) {
    switch (field) {
      case Field::kName:
        fields.push_back("name");
        break;
      case Field::kEmail:
        fields.push_back("email");
        break;
      case Field::kPicture:
        fields.push_back("picture");
        break;
      case Field::kPhoneNumber:
        fields.push_back("phone number");
        break;
      case Field::kUsername:
        fields.push_back("username");
        break;
    }
  }
  return base::JoinString(fields, ", ");
}

// The controller owns this view. Every sheet change revokes all old answers,
// even when the replacement happens to have the same number of rows.
class FedCmView final : public AccountSelectionView,
                        public SurfaceClient,
                        public content::WebContentsObserver,
                        public webid::FedCmModalDialogView::Observer {
 public:
  FedCmView(Delegate* delegate, tabs::TabInterface* tab)
      : AccountSelectionView(delegate),
        WebContentsObserver(tab->GetContents()) {
    detach_ = tab->RegisterWillDetach(
        base::BindRepeating(&FedCmView::Detached, weak_.GetWeakPtr()));
    discard_ = tab->RegisterWillDiscardContents(
        base::BindRepeating(&FedCmView::Discarded, weak_.GetWeakPtr()));
  }

  ~FedCmView() override { Close(); }

  bool Show(const Rp& rp,
            const std::vector<IdentityProviderDataPtr>& providers,
            const std::vector<IdentityRequestAccountPtr>& accounts,
            Mode mode,
            const std::vector<IdentityRequestAccountPtr>& added) override {
    const auto* only =
        providers.size() == 1 ? providers.front().get() : nullptr;
    Begin(rp, only ? only->rp_context : Context::kSignIn,
          only ? std::make_optional(base::UTF8ToUTF16(only->idp_for_display))
               : std::nullopt,
          "Choose an account", true);
    picker_ = true;
    auto ordered = accounts;
    std::stable_partition(ordered.begin(), ordered.end(),
                          [&](const auto& account) {
                            return std::ranges::contains(added, account);
                          });
    for (const auto& account : ordered) {
      if (account->is_filtered_out)
        continue;
      const auto& provider = *account->identity_provider;
      std::string label =
          provider.idp_for_display + " · " + AccountLabel(*account);
      if (account->browser_trusted_login_state == Account::LoginState::kSignIn)
        label += " · Returning";
      Add(label,
          base::BindRepeating(&FedCmView::Pick, weak_.GetWeakPtr(), account));
    }
    for (const auto& provider : providers) {
      const auto& meta = provider->idp_metadata;
      if (provider->has_login_status_mismatch || meta.supports_add_account ||
          meta.has_filtered_out_account || mode == Mode::kActive) {
        Login(provider->has_login_status_mismatch ? "Sign in to "
                                                  : "Use another account at ",
              provider->idp_for_display, meta);
      }
    }
    if (actions_.empty()) {
      Dismiss(Reason::kOther);
      return false;
    }
    return Publish();
  }

  bool ShowFailureDialog(const Rp& rp,
                         const std::string& idp,
                         Context context,
                         Mode,
                         const Metadata& meta) override {
    Begin(rp, context, base::UTF8ToUTF16(idp),
          "Sign in to " + idp + " first to continue.");
    Login("Sign in to ", idp, meta);
    return Publish();
  }

  bool ShowLoadingDialog(const Rp& rp,
                         const std::string& idp,
                         Context context,
                         Mode) override {
    Begin(rp, context, base::UTF8ToUTF16(idp), "Connecting to " + idp + "…");
    return Publish();
  }

  bool ShowErrorDialog(const Rp& rp,
                       const std::string& idp,
                       Context context,
                       Mode,
                       const Metadata&,
                       const std::optional<TokenError>& error) override {
    Begin(rp, context, base::UTF8ToUTF16(idp),
          "Couldn’t sign in with " + idp + ". Try again later.");
    if (error && error->url.SchemeIsHTTPOrHTTPS()) {
      Add("More details",
          base::BindRepeating(&FedCmView::Details, weak_.GetWeakPtr()));
    }
    Add("Got it", base::BindRepeating(&FedCmView::Dismiss, weak_.GetWeakPtr(),
                                      Reason::kGotItButton));
    return Publish();
  }

  bool ShowVerifyingDialog(const Rp& rp,
                           const IdentityProviderDataPtr& provider,
                           const IdentityRequestAccountPtr& account,
                           Account::SignInMode sign_in,
                           Mode) override {
    Begin(rp, provider->rp_context,
          base::UTF8ToUTF16(provider->idp_for_display),
          (sign_in == Account::SignInMode::kAuto
               ? "Signing in automatically with "
               : "Verifying with ") +
              provider->idp_for_display + " · " + AccountLabel(*account),
          true);
    return Publish();
  }

  void SetCanShowUi(bool allowed) override {
    if (allowed_ == allowed)
      return;
    allowed_ = allowed;
    Publish();
  }
  void OnPageActionClicked() override {}
  bool ShowNativeAppUi(const content::NativeAppRequestOptions&) override {
    return false;
  }
  std::string GetTitle() const override { return facts_.title; }
  std::optional<std::string> GetSubtitle() const override {
    return facts_.message;
  }
  content::WebContents* GetRpWebContents() override { return web_contents(); }

  void ShowUrl(LinkType, const GURL& url) override {
    if (!web_contents() || !url.SchemeIsHTTPOrHTTPS())
      return;
    content::OpenURLParams params(
        url, content::Referrer(),
        ui::mojom::WindowOpenDisposition::kNewForegroundTab,
        ui::PAGE_TRANSITION_LINK, false);
    params.initiator_origin = url::Origin();
    web_contents()->OpenURL(params, {});
  }

  content::WebContents* ShowModalDialog(
      const GURL& url,
      Mode,
      Controller::ShownModalAsyncCallback) override {
    if (!allowed_ || !Visible()) {
      Dismiss(Reason::kOther);
      return nullptr;
    }
    if (!popup_) {
      popup_ =
          std::make_unique<webid::FedCmModalDialogView>(web_contents(), this);
      Publish();
    }
    auto weak = weak_.GetWeakPtr();
    auto* result = popup_->ShowPopupWindow(url, !picker_);
    if (weak && !result && popup_) {
      popup_.reset();
      Dismiss(Reason::kOther);
    }
    return result;
  }

  void CloseModalDialog() override {
    if (!popup_)
      return;
    auto popup = std::move(popup_);
    popup->ResetObserver();
    Publish();
    popup->ClosePopupWindow();
  }
  void OnPopupWindowDestroyed() override {
    bool cancel = popup_->UserCloseCancelsFlow();
    popup_.reset();
    if (cancel)
      Dismiss(Reason::kOther);
    else
      Publish();
  }

  void OnProjected() override {
    if (!Visible() || !shown_.is_null())
      return;
    shown_ = base::TimeTicks::Now();
    if (std::exchange(notify_, false))
      delegate_->OnAccountsDisplayed();
  }

  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (answer.action == SurfaceAction::kDismiss) {
      Dismiss(Reason::kCloseButton);
      return true;
    }
    if (!Visible() || shown_.is_null() ||
        answer.action != SurfaceAction::kChoose || answer.choices.size() != 1 ||
        !answer.choices.front() || answer.choices.front() > actions_.size() ||
        base::TimeTicks::Now() - shown_ < base::Milliseconds(500))
      return false;
    // Running the callback can replace this sheet or destroy the controller.
    auto action = actions_[answer.choices.front() - 1];
    action.Run();
    return true;
  }

 private:
  bool Visible() const {
    return web_contents() &&
           web_contents()->GetVisibility() == content::Visibility::VISIBLE;
  }
  void Begin(const Rp& rp,
             Context context,
             const std::optional<std::u16string>& idp,
             std::string message,
             bool notify = false) {
    facts_.title = base::UTF16ToUTF8(webid::GetTitle(rp, idp, context));
    auto subtitle = webid::GetSubtitle(rp);
    if (!subtitle.empty()) {
      facts_.title += " · " + base::UTF16ToUTF8(subtitle);
    }
    Sheet(std::move(message));
    notify_ = notify;
  }
  void Sheet(std::string message) {
    facts_.message = std::move(message);
    facts_.actions.clear();
    actions_.clear();
    picker_ = false;
    notify_ = false;
  }
  void Add(std::string label, base::RepeatingClosure action) {
    facts_.actions.push_back(std::move(label));
    actions_.push_back(std::move(action));
  }
  void Login(std::string prefix, const std::string& idp, const Metadata& meta) {
    if (meta.idp_login_url.SchemeIsHTTPOrHTTPS()) {
      Add(prefix + idp,
          base::BindRepeating(&FedCmView::StartLogin, weak_.GetWeakPtr(),
                              meta.config_url, meta.idp_login_url));
    }
  }
  void StartLogin(const GURL& config, const GURL& url) {
    delegate_->OnLoginToIdP(config, url);
  }
  void Details() {
    auto weak = weak_.GetWeakPtr();
    delegate_->OnMoreDetails();
    if (weak)
      Dismiss(Reason::kMoreDetailsButton);
  }
  void Pick(IdentityRequestAccountPtr account) {
    if (account->fields.empty())
      return Select(account);
    const auto& provider = *account->identity_provider;
    Sheet("Continue as " + AccountLabel(*account) + "? " +
          provider.idp_for_display + " will share your " +
          Disclosure(*account) + " with this site.");
    const auto& client = provider.client_metadata;
    if (client.privacy_policy_url.SchemeIsHTTPOrHTTPS())
      Add("Privacy policy",
          base::BindRepeating(&FedCmView::ShowUrl, weak_.GetWeakPtr(),
                              LinkType::PRIVACY_POLICY,
                              client.privacy_policy_url));
    if (client.terms_of_service_url.SchemeIsHTTPOrHTTPS())
      Add("Terms of service",
          base::BindRepeating(&FedCmView::ShowUrl, weak_.GetWeakPtr(),
                              LinkType::TERMS_OF_SERVICE,
                              client.terms_of_service_url));
    Add("Continue",
        base::BindRepeating(&FedCmView::Select, weak_.GetWeakPtr(), account));
    Publish();
  }
  void Select(IdentityRequestAccountPtr account) {
    Sheet("Verifying " + AccountLabel(*account) + "…");
    Publish();
    delegate_->OnAccountSelected(
        account->identity_provider->idp_metadata.config_url, account->id,
        account->idp_claimed_login_state.value_or(
            account->browser_trusted_login_state));
  }
  bool Publish() {
    surface_ = {};
    shown_ = {};
    if (!web_contents())
      return false;
    if (allowed_ && !popup_ && !facts_.title.empty()) {
      surface_ = TangentTabSurfaces::Register(web_contents(), this, facts_);
    }
    return true;
  }
  void OnVisibilityChanged(content::Visibility visibility) override {
    if (visibility == content::Visibility::VISIBLE)
      Publish();
    else
      shown_ = {};
  }
  void PrimaryPageChanged(content::Page&) override { Dismiss(Reason::kOther); }
  void WebContentsDestroyed() override { Dismiss(Reason::kOther); }
  void Detached(tabs::TabInterface*, tabs::TabInterface::DetachReason) {
    Dismiss(Reason::kOther);
  }
  void Discarded(tabs::TabInterface*,
                 content::WebContents*,
                 content::WebContents*) {
    Dismiss(Reason::kOther);
  }
  void Close() {
    weak_.InvalidateWeakPtrs();
    detach_ = {};
    discard_ = {};
    Observe(nullptr);
    surface_ = {};
    CloseModalDialog();
  }
  void Dismiss(Reason reason) {
    if (!web_contents())
      return;
    auto popup = std::move(popup_);
    if (popup)
      popup->ResetObserver();
    Close();
    delegate_->OnDismiss(reason);
    if (popup)
      popup->ClosePopupWindow();
  }

  bool allowed_ = true;
  bool picker_ = false;
  bool notify_ = false;
  base::TimeTicks shown_;
  FedCmFacts facts_;
  std::vector<base::RepeatingClosure> actions_;
  ScopedSurface surface_;
  base::CallbackListSubscription detach_, discard_;
  std::unique_ptr<webid::FedCmModalDialogView> popup_;
  base::WeakPtrFactory<FedCmView> weak_{this};
};
}  // namespace

std::unique_ptr<AccountSelectionView> CreateFedCmAccountSelectionView(
    AccountSelectionView::Delegate* delegate,
    tabs::TabInterface* tab) {
  return std::make_unique<FedCmView>(delegate, tab);
}
}  // namespace tangent::surfaces
