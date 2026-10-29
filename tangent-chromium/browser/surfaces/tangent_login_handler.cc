// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_login_handler.h"

#include <optional>
#include <string>
#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/raw_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/ui/login/login_handler.h"
#include "components/password_manager/core/browser/http_auth_manager.h"
#include "components/password_manager/core/browser/http_auth_observer.h"
#include "components/url_formatter/elide_url.h"
#include "content/public/browser/web_contents.h"
#include "extensions/buildflags/buildflags.h"
#include "net/base/auth.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/display/types/display_constants.h"

#if BUILDFLAG(ENABLE_EXTENSIONS)
#include "extensions/browser/app_window/app_window_registry.h"
#endif

namespace tangent::surfaces {

namespace {

// Owned by whoever owns every LoginHandler (LoginTabHelper or
// HttpAuthCoordinator): it lives until the request is answered, cancelled or
// abandoned, and its ScopedSurface makes the card live exactly as long.
class TangentLoginHandler : public LoginHandler,
                            public SurfaceClient,
                            public password_manager::HttpAuthObserver {
 public:
  TangentLoginHandler(
      const net::AuthChallengeInfo& auth_info,
      content::WebContents* web_contents,
      content::LoginDelegate::LoginAuthRequiredCallback auth_required_callback)
      : LoginHandler(auth_info,
                     web_contents,
                     std::move(auth_required_callback)) {}

  TangentLoginHandler(const TangentLoginHandler&) = delete;
  TangentLoginHandler& operator=(const TangentLoginHandler&) = delete;

  ~TangentLoginHandler() override {
    // LoginHandler cannot call CloseDialog: this part is gone by then.
    CloseDialog();
  }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    switch (answer.action) {
      case SurfaceAction::kSignIn: {
        if (!answer.credentials) {
          return false;
        }
        // SetAuth closes the card, then runs the request's callback, whose
        // owner may destroy `this`: nothing below the call may touch it.
        SetAuth(answer.credentials->username, answer.credentials->password);
        return true;
      }
      case SurfaceAction::kChoose: {
        if (!saved_ || answer.choices.size() != 1 ||
            answer.choices[0] != saved_->key) {
          return false;  // A credential this card no longer lists.
        }
        // Copies: SetAuth may destroy `this` (and so `saved_`) before it
        // returns.
        const std::u16string username = saved_->username;
        const std::u16string password = saved_->password;
        SetAuth(username, password);
        return true;
      }
      case SurfaceAction::kDeny:
      case SurfaceAction::kDismiss:
        // The stock dialog's Cancel: the request shows its error page, and
        // every other prompt for the same realm closes with it.
        CancelAuth(/*notify_others=*/true);
        return true;
      case SurfaceAction::kAllow:
      case SurfaceAction::kAllowOnce:
      case SurfaceAction::kRescan:
      case SurfaceAction::kFollowLink:
      case SurfaceAction::kFind:
      case SurfaceAction::kFindNext:
      case SurfaceAction::kFindPrevious:
      case SurfaceAction::kOpen:
      case SurfaceAction::kClose:
      case SurfaceAction::kDone:
      case SurfaceAction::kOpenSettings:
        return false;
    }
    return false;
  }

  // password_manager::HttpAuthObserver:
  void OnAutofillDataAvailable(std::u16string_view username,
                               std::u16string_view password) override {
    // A fresh key per delivery: a click aimed at an earlier credential can
    // never sign in with this one.
    saved_ = Saved{++last_saved_key_, std::u16string(username),
                   std::u16string(password)};
    if (surface_.is_registered()) {
      surface_.Update(BuildFacts());
    }
  }

  void OnLoginModelDestroying() override {
    http_auth_manager_ = nullptr;
  }

 protected:
  // LoginHandler:
  bool BuildViewImpl(const std::u16string& authority,
                     const std::u16string& explanation,
                     LoginModelData* login_model_data) override {
    CHECK(!surface_.is_registered());
    content::WebContents* contents = web_contents();
    if (!contents) {
      return false;
    }
    // As the device chooser: credentials are never asked for over a
    // fullscreen page, which could otherwise draw a card of its own.
    fullscreen_block_ =
        contents->ForSecurityDropFullscreen(display::kInvalidDisplayId);
    if (!fullscreen_block_) {
      return false;  // Dropping fullscreen destroyed the contents.
    }
    // Server auth: the stock dialog's own authority line, which is the
    // challenger's origin. Proxy auth: the proxy, formatted as the stock
    // dialog formats it inside its sentence.
    origin_ = base::UTF16ToUTF8(
        auth_info().is_proxy
            ? url_formatter::FormatUrlForSecurityDisplay(
                  auth_info().challenger.GetURL(),
                  url_formatter::SchemeDisplay::SHOW)
            : authority);
    // Chromium writes an explanation only when the challenger is not
    // potentially trustworthy.
    not_private_ = !explanation.empty();
    if (login_model_data) {
      http_auth_manager_ = login_model_data->model;
      // May deliver a saved credential synchronously; it is published with
      // the first facts below.
      http_auth_manager_->SetObserverAndDeliverCredentials(
          this, *login_model_data->form);
    }
    surface_ = TangentTabSurfaces::Register(contents, this, BuildFacts());
    return true;
  }

  void CloseDialog() override {
    surface_ = ScopedSurface();
    if (http_auth_manager_) {
      http_auth_manager_->DetachObserver(this);
      http_auth_manager_ = nullptr;
    }
    fullscreen_block_.reset();
  }

 private:
  struct Saved {
    uint64_t key = 0;
    std::u16string username;
    std::u16string password;
  };

  HttpAuthFacts BuildFacts() const {
    HttpAuthFacts facts;
    facts.origin = origin_;
    facts.proxy = auth_info().is_proxy;
    facts.not_private = not_private_;
    if (saved_) {
      facts.saved_key = saved_->key;
      facts.saved_username = base::UTF16ToUTF8(saved_->username);
    }
    return facts;
  }

  std::string origin_;
  bool not_private_ = false;
  raw_ptr<password_manager::HttpAuthManager> http_auth_manager_ = nullptr;
  std::optional<Saved> saved_;
  uint64_t last_saved_key_ = 0;
  std::optional<base::ScopedClosureRunner> fullscreen_block_;
  ScopedSurface surface_;
};

}  // namespace

std::unique_ptr<LoginHandler> CreateLoginHandler(
    StockLoginHandler stock,
    const net::AuthChallengeInfo& auth_info,
    content::WebContents* web_contents,
    content::LoginDelegate::LoginAuthRequiredCallback auth_required_callback) {
  CHECK(web_contents);
#if BUILDFLAG(ENABLE_EXTENSIONS)
  if (extensions::AppWindowRegistry::Get(web_contents->GetBrowserContext())
          ->GetAppWindowForWebContents(web_contents)) {
    return std::move(stock).Run(auth_info, web_contents,
                                std::move(auth_required_callback));
  }
#endif
  return std::make_unique<TangentLoginHandler>(
      auth_info, web_contents, std::move(auth_required_callback));
}

}  // namespace tangent::surfaces
