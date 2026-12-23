// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_fedcm.h"

#include <algorithm>
#include <utility>

#include "base/functional/bind.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/ui/views/webid/fedcm_modal_dialog_view.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "skia/ext/image_operations.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/window_open_disposition.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image.h"
#include "url/origin.h"

namespace tangent::surfaces {
namespace {
using Controller = content::IdentityRequestDialogController;
using Reason = Controller::DismissReason;
using Rp = content::RelyingPartyData;
using Mode = blink::mojom::RpMode;
using Context = blink::mojom::RpContext;
using Metadata = content::IdentityProviderMetadata;
using Provider = content::IdentityProviderData;
using State = FedCmFacts::State;

// The largest side a picture crosses with: a 32 point circle at 3x.
constexpr int kPictureSide = 96;

// `image` as a square PNG of its middle, or nothing.
std::vector<uint8_t> Png(const gfx::Image& image) {
  if (image.IsEmpty()) {
    return {};
  }
  SkBitmap bitmap = image.AsBitmap();
  const int side = std::min(bitmap.width(), bitmap.height());
  if (side <= 0) {
    return {};
  }
  SkBitmap square;
  if (!bitmap.extractSubset(
          &square,
          SkIRect::MakeXYWH((bitmap.width() - side) / 2,
                            (bitmap.height() - side) / 2, side, side))) {
    return {};
  }
  if (side > kPictureSide) {
    square = skia::ImageOperations::Resize(
        square, skia::ImageOperations::RESIZE_BEST, kPictureSide, kPictureSide);
  }
  return gfx::PNGCodec::EncodeBGRASkBitmap(square,
                                           /*discard_transparency=*/false)
      .value_or(std::vector<uint8_t>());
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
    providers_ = providers;
    active_ = mode == Mode::kActive;
    accounts_.clear();
    for (const auto& account : accounts) {
      if (!account->is_filtered_out) {
        accounts_.push_back(account);
      }
    }
    // New ones first, then the one last signed in with.
    std::ranges::stable_sort(
        accounts_, std::ranges::greater(), [&](const auto& account) {
          return std::pair(std::ranges::contains(added, account),
                           account->last_used_timestamp.value_or(base::Time()));
        });
    Begin(rp,
          providers.empty() ? Context::kSignIn : providers.front()->rp_context);
    return ShowAccounts(true);
  }

  bool ShowFailureDialog(const Rp& rp,
                         const std::string& idp,
                         Context context,
                         Mode,
                         const Metadata& meta) override {
    Begin(rp, context);
    Sheet(State::kSignedOut);
    From(idp, meta.brand_decoded_icon);
    Login(facts_.logins, idp, meta);
    return Publish();
  }

  bool ShowLoadingDialog(const Rp& rp,
                         const std::string& idp,
                         Context context,
                         Mode) override {
    Begin(rp, context);
    Sheet(State::kConnecting);
    From(idp, gfx::Image());
    return Publish();
  }

  bool ShowErrorDialog(const Rp& rp,
                       const std::string& idp,
                       Context context,
                       Mode,
                       const Metadata& meta,
                       const std::optional<TokenError>& error) override {
    Begin(rp, context);
    Sheet(State::kFailed);
    From(idp, meta.brand_decoded_icon);
    // Got it.
    facts_.continue_key = Add(base::BindRepeating(
        &FedCmView::Dismiss, weak_.GetWeakPtr(), Reason::kGotItButton));
    if (error && error->url.SchemeIsHTTPOrHTTPS()) {
      facts_.details_key =
          Add(base::BindRepeating(&FedCmView::Details, weak_.GetWeakPtr()));
    }
    return Publish();
  }

  bool ShowVerifyingDialog(const Rp& rp,
                           const IdentityProviderDataPtr& provider,
                           const IdentityRequestAccountPtr& account,
                           Account::SignInMode,
                           Mode) override {
    Begin(rp, provider->rp_context);
    Verifying(*provider, *account);
    notify_ = true;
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
  std::string GetTitle() const override { return facts_.site; }
  std::optional<std::string> GetSubtitle() const override {
    return facts_.provider;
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
  void Begin(const Rp& rp, Context context) {
    const bool framed = !rp.iframe_for_display.empty();
    site_ =
        base::UTF16ToUTF8(framed ? rp.iframe_for_display : rp.rp_for_display);
    embedder_ = framed ? base::UTF16ToUTF8(rp.rp_for_display) : std::string();
    site_icon_ = Png(rp.rp_icon);
    context_ = context;
  }
  // Every sheet starts empty: no answer of the last one is left.
  void Sheet(State state) {
    facts_ = {};
    facts_.state = state;
    facts_.context = static_cast<uint32_t>(context_);
    facts_.site = site_;
    facts_.embedder = embedder_;
    facts_.site_icon_png = site_icon_;
    actions_.clear();
    picker_ = false;
    notify_ = false;
  }
  void From(const std::string& provider, const gfx::Image& icon) {
    facts_.provider = provider;
    facts_.provider_icon_png = Png(icon);
  }
  void From(const Provider& provider) {
    From(provider.idp_for_display, provider.idp_metadata.brand_decoded_icon);
    if (facts_.site_icon_png.empty()) {
      facts_.site_icon_png = Png(provider.client_metadata.brand_decoded_icon);
    }
  }
  uint64_t Add(base::RepeatingClosure action) {
    actions_.push_back(std::move(action));
    return actions_.size();
  }
  void AddAccount(const Account& account, uint64_t key) {
    FedCmFacts::Account row;
    row.key = key;
    row.name = account.display_name;
    row.address = account.display_identifier;
    row.picture_png = Png(account.decoded_picture);
    facts_.accounts.push_back(std::move(row));
  }
  void Login(std::vector<FedCmFacts::Other>& list,
             const std::string& idp,
             const Metadata& meta) {
    if (meta.idp_login_url.SchemeIsHTTPOrHTTPS()) {
      list.push_back({.key = Add(base::BindRepeating(
                          &FedCmView::StartLogin, weak_.GetWeakPtr(),
                          meta.config_url, meta.idp_login_url)),
                      .provider = idp});
    }
  }
  // The ways to an account the sheet doesn't list.
  void OtherLogins() {
    for (const auto& provider : providers_) {
      const auto& meta = provider->idp_metadata;
      if (provider->has_login_status_mismatch) {
        Login(facts_.logins, provider->idp_for_display, meta);
      } else if (meta.supports_add_account || meta.has_filtered_out_account ||
                 active_) {
        Login(facts_.others, provider->idp_for_display, meta);
      }
    }
  }
  bool ShowAccounts(bool notify) {
    if (accounts_.size() == 1) {
      Confirm(accounts_.front());
      OtherLogins();
    } else {
      Sheet(accounts_.empty() ? State::kSignedOut : State::kChoose);
      if (providers_.size() == 1) {
        From(*providers_.front());
      }
      for (const auto& account : accounts_) {
        AddAccount(*account,
                   Add(base::BindRepeating(&FedCmView::Pick, weak_.GetWeakPtr(),
                                           account)));
        if (providers_.size() > 1) {
          facts_.accounts.back().provider =
              account->identity_provider->idp_for_display;
        }
      }
      if (!accounts_.empty()) {
        const auto last =
            std::ranges::max_element(accounts_, {}, [](const auto& account) {
              return account->last_used_timestamp.value_or(base::Time());
            });
        facts_.accounts[last - accounts_.begin()].last_used =
            (*last)->last_used_timestamp.has_value();
      }
      OtherLogins();
    }
    if (actions_.empty()) {
      Dismiss(Reason::kOther);
      return false;
    }
    picker_ = true;
    notify_ = notify;
    return Publish();
  }
  // One account to agree to, with what the site gets when it's new there.
  void Confirm(IdentityRequestAccountPtr account) {
    const auto& provider = *account->identity_provider;
    Sheet(State::kConfirm);
    From(provider);
    AddAccount(*account, 0);
    facts_.first_name = account->given_name;
    if (!account->fields.empty()) {
      for (auto field : account->fields) {
        facts_.shares.push_back(static_cast<uint32_t>(field));
      }
      const auto& client = provider.client_metadata;
      if (client.privacy_policy_url.SchemeIsHTTPOrHTTPS()) {
        facts_.privacy_key = Add(base::BindRepeating(
            &FedCmView::ShowUrl, weak_.GetWeakPtr(), LinkType::PRIVACY_POLICY,
            client.privacy_policy_url));
      }
      if (client.terms_of_service_url.SchemeIsHTTPOrHTTPS()) {
        facts_.terms_key = Add(base::BindRepeating(
            &FedCmView::ShowUrl, weak_.GetWeakPtr(), LinkType::TERMS_OF_SERVICE,
            client.terms_of_service_url));
      }
    }
    facts_.continue_key = Add(
        base::BindRepeating(&FedCmView::Select, weak_.GetWeakPtr(), account));
  }
  void Verifying(const Provider& provider, const Account& account) {
    Sheet(State::kVerifying);
    From(provider);
    AddAccount(account, 0);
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
    if (account->fields.empty()) {
      return Select(account);
    }
    Confirm(account);
    // Back to the list.
    facts_.others.push_back({.key = Add(base::BindRepeating(
                                 &FedCmView::Back, weak_.GetWeakPtr()))});
    Publish();
  }
  void Back() { ShowAccounts(false); }
  void Select(IdentityRequestAccountPtr account) {
    Verifying(*account->identity_provider, *account);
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
    if (allowed_ && !popup_ && !facts_.site.empty()) {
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
  std::string site_;
  std::string embedder_;
  std::vector<uint8_t> site_icon_;
  Context context_ = Context::kSignIn;
  // What the site offered last, for the way back from one account.
  std::vector<IdentityProviderDataPtr> providers_;
  std::vector<IdentityRequestAccountPtr> accounts_;
  bool active_ = false;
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
