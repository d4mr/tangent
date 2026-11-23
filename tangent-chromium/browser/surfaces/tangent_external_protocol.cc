// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_external_protocol.h"

#include <optional>
#include <string>
#include <utility>

#include "base/strings/utf_string_conversions.h"
#include "base/types/optional_util.h"
#include "chrome/browser/external_protocol/external_protocol_handler.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/common/pref_names.h"
#include "chrome/grit/generated_resources.h"
#include "components/prefs/pref_service.h"
#include "components/tabs/public/tab_interface.h"
#include "components/url_formatter/elide_url.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"
#include "ui/gfx/text_elider.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::surfaces {

namespace {

// The stock dialog's limit on the application name in its title.
constexpr size_t kMaxProgramNameCharsInTitle = 32;

class ExternalProtocolPrompt
    : public content::WebContentsUserData<ExternalProtocolPrompt>,
      public content::WebContentsObserver,
      public SurfaceClient {
 public:
  ExternalProtocolPrompt(const ExternalProtocolPrompt&) = delete;
  ExternalProtocolPrompt& operator=(const ExternalProtocolPrompt&) = delete;
  ~ExternalProtocolPrompt() override = default;

  void Show(const GURL& url,
            const std::optional<url::Origin>& initiating_origin,
            content::WeakDocumentPtr initiator_document,
            const std::u16string& program_name) {
    // The old card goes first, so the new one is a new surface that re-arms.
    surface_ = ScopedSurface();
    Profile* profile =
        Profile::FromBrowserContext(GetWebContents().GetBrowserContext());
    const bool can_remember =
        profile->GetPrefs()->GetBoolean(
            prefs::kExternalProtocolDialogShowAlwaysOpenCheckbox) &&
        ExternalProtocolHandler::MayRememberAllowDecisionsForThisOrigin(
            base::OptionalToPtr(initiating_origin));
    pending_ = Pending{url, initiating_origin, std::move(initiator_document),
                       can_remember};
    surface_ = TangentTabSurfaces::Register(
        &GetWebContents(), this,
        Facts(initiating_origin, program_name, can_remember));
  }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!pending_) {
      return false;
    }
    switch (answer.action) {
      case SurfaceAction::kAllow:
        Launch(/*remember=*/false);
        return true;
      case SurfaceAction::kFollowLink:
        if (!pending_->can_remember) {
          return false;
        }
        Launch(/*remember=*/true);
        return true;
      case SurfaceAction::kDeny:
      case SurfaceAction::kDismiss:
        Decline();
        return true;
      case SurfaceAction::kAllowOnce:
      case SurfaceAction::kChoose:
      case SurfaceAction::kRescan:
      case SurfaceAction::kOpenSettings:
      case SurfaceAction::kSignIn:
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

  // content::WebContentsObserver: the stock dialog is web-modal, and
  // WebContentsModalDialogManager closes it on this same condition.
  void DidFinishNavigation(content::NavigationHandle* navigation) override {
    if (pending_ && navigation->IsInPrimaryMainFrame() &&
        navigation->HasCommitted() &&
        !net::registry_controlled_domains::SameDomainOrHost(
            navigation->GetPreviousPrimaryMainFrameURL(), navigation->GetURL(),
            net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES)) {
      Decline();
    }
  }

 private:
  friend class content::WebContentsUserData<ExternalProtocolPrompt>;

  struct Pending {
    GURL url;
    std::optional<url::Origin> initiating_origin;
    content::WeakDocumentPtr initiator_document;
    bool can_remember = false;
  };

  explicit ExternalProtocolPrompt(content::WebContents* contents)
      : content::WebContentsUserData<ExternalProtocolPrompt>(*contents),
        content::WebContentsObserver(contents) {}

  // Every word is the stock dialog's. The requesting origin leads the card, so
  // Chromium's sentence naming it is the card's title and its "Open <app>?" the
  // line under it.
  static InfoBarFacts Facts(const std::optional<url::Origin>& origin,
                            const std::u16string& program_name,
                            bool can_remember) {
    std::u16string elided_name;
    gfx::ElideString(program_name, kMaxProgramNameCharsInTitle, &elided_name);
    InfoBarFacts facts;
    facts.title = base::UTF16ToUTF8(
        origin && !origin->opaque()
            ? l10n_util::GetStringFUTF16(
                  IDS_EXTERNAL_PROTOCOL_MESSAGE_WITH_INITIATING_ORIGIN,
                  url_formatter::FormatOriginForSecurityDisplay(*origin))
            : l10n_util::GetStringUTF16(IDS_EXTERNAL_PROTOCOL_MESSAGE));
    facts.message = l10n_util::GetStringFUTF8(IDS_EXTERNAL_PROTOCOL_TITLE,
                                              elided_name);
    facts.ok_label = l10n_util::GetStringFUTF8(
        IDS_EXTERNAL_PROTOCOL_OK_BUTTON_TEXT, program_name);
    facts.cancel_label =
        l10n_util::GetStringUTF8(IDS_EXTERNAL_PROTOCOL_CANCEL_BUTTON_TEXT);
    if (can_remember) {
      facts.link_text = l10n_util::GetStringFUTF8(
          IDS_EXTERNAL_PROTOCOL_CHECKBOX_PER_ORIGIN_TEXT,
          url_formatter::FormatOriginForSecurityDisplay(
              *origin,
              url_formatter::SchemeDisplay::OMIT_CRYPTOGRAPHIC));
    }
    facts.closeable = true;
    return facts;
  }

  // The stock OnDialogAccepted. The card is gone before the launch runs, so
  // anything the launch re-enters finds no pending prompt.
  void Launch(bool remember) {
    Pending pending = std::move(*pending_);
    pending_.reset();
    surface_ = ScopedSurface();
    ExternalProtocolHandler::RecordHandleStateMetrics(
        remember, ExternalProtocolHandler::DONT_BLOCK);
    if (remember) {
      ExternalProtocolHandler::SetBlockState(
          pending.url.GetScheme(), *pending.initiating_origin,
          ExternalProtocolHandler::DONT_BLOCK,
          Profile::FromBrowserContext(GetWebContents().GetBrowserContext()));
    }
    ExternalProtocolHandler::LaunchUrlWithoutSecurityCheck(
        pending.url, &GetWebContents(), std::move(pending.initiator_document));
  }

  void Decline() {
    pending_.reset();
    surface_ = ScopedSurface();
    ExternalProtocolHandler::RecordHandleStateMetrics(
        /*checkbox_selected=*/false, ExternalProtocolHandler::BLOCK);
  }

  std::optional<Pending> pending_;
  ScopedSurface surface_;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(ExternalProtocolPrompt);

void ShowOn(const GURL& url,
            content::WebContents* contents,
            const std::optional<url::Origin>& initiating_origin,
            content::WeakDocumentPtr initiator_document,
            const std::u16string& program_name) {
  ExternalProtocolPrompt::CreateForWebContents(contents);
  ExternalProtocolPrompt::FromWebContents(contents)->Show(
      url, initiating_origin, std::move(initiator_document), program_name);
}

}  // namespace

bool ShowExternalProtocolPrompt(
    const GURL& url,
    content::WebContents* contents,
    const std::optional<url::Origin>& initiating_origin,
    content::WeakDocumentPtr initiator_document,
    const std::u16string& program_name) {
  if (!tabs::TabInterface::MaybeGetFromContents(contents)) {
    return false;
  }
  ShowOn(url, contents, initiating_origin, std::move(initiator_document),
         program_name);
  return true;
}

void ShowExternalProtocolPromptForTesting(
    const GURL& url,
    content::WebContents* contents,
    const std::optional<url::Origin>& initiating_origin,
    const std::u16string& program_name) {
  ShowOn(url, contents, initiating_origin, content::WeakDocumentPtr(),
         program_name);
}

}  // namespace tangent::surfaces
