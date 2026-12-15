// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_password_save.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/auto_reset.h"
#include "base/feature_list.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/ui/passwords/bubble_controllers/password_bubble_controller_base.h"
#include "chrome/browser/ui/passwords/bubble_controllers/save_update_bubble_controller.h"
#include "chrome/browser/ui/passwords/passwords_model_delegate.h"
#include "chrome/browser/ui/ui_features.h"
#include "chrome/grit/generated_resources.h"
#include "components/password_manager/core/browser/features/password_features.h"
#include "components/password_manager/core/browser/password_form.h"
#include "components/password_manager/core/browser/password_store/actionable_error.h"
#include "components/password_manager/core/common/password_manager_ui.h"
#include "components/strings/grit/components_strings.h"
#include "components/url_formatter/elide_url.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"
#include "url/origin.h"

namespace tangent::surfaces {

namespace {

using State = password_manager::ui::State;

// The stock bubble's answers, by the key each button publishes.
enum class Answer : uint64_t {
  kSave = 1,           // OnSaveClicked
  kNever = 2,          // OnNeverForThisSiteClicked
  kNotNow = 3,         // OnNotNowClicked
  kNoThanks = 4,       // OnNoThanksClicked (an update's cancel)
  kResolveError = 5,   // OnErrorResolutionClicked
};

bool OwnedState(State state) {
  return state == State::PENDING_PASSWORD_STATE ||
         state == State::PENDING_PASSWORD_UPDATE_STATE;
}

std::string Label(int message_id) {
  return base::UTF16ToUTF8(l10n_util::GetStringUTF16(message_id));
}

// One pending save or update's card. Owned by TangentPasswordSaves; the
// controller it holds is the stock bubble's, and lives exactly as long as a
// stock bubble would (see Close).
class PasswordSaveSurface : public SurfaceClient {
 public:
  // Asks the owner to close this card; a no-op once the owner has moved on
  // to another card.
  using Closer = base::OnceCallback<void(PasswordSaveSurface*)>;

  PasswordSaveSurface(content::WebContents* contents,
                      base::WeakPtr<PasswordsModelDelegate> delegate,
                      bool user_action,
                      Closer close)
      : origin_(delegate->GetOrigin()),
        controller_(std::make_unique<SaveUpdateBubbleController>(
            std::move(delegate),
            user_action
                ? PasswordBubbleControllerBase::DisplayReason::kUserAction
                : PasswordBubbleControllerBase::DisplayReason::kAutomatic)),
        facts_(BuildFacts()),
        close_(std::move(close)) {
    surface_ = TangentTabSurfaces::Register(contents, this, facts_);
  }

  PasswordSaveSurface(const PasswordSaveSurface&) = delete;
  PasswordSaveSurface& operator=(const PasswordSaveSurface&) = delete;

  // The stock bubble's close (PasswordBubbleViewBase::CloseCurrentBubble):
  // the controller reports the bubble closing now, so the UI controller sees
  // [shown, hidden] before any next bubble's [shown]; the controller itself
  // is destroyed later, never inside one of its own calls (an answer can
  // re-enter Show).
  void Close() {
    surface_ = ScopedSurface();
    controller_->OnBubbleClosing();
  }

  // Inside one of the controller's answers. Closing the card now would take
  // the controller's delegate away in the middle of that call
  // (OnBubbleClosing), so the owner waits for the answer to return.
  bool answering() const { return answering_; }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!surface_.is_registered()) {
      return false;
    }
    if (answer.action == SurfaceAction::kDismiss) {
      // The bubble closed without an answer.
      std::move(close_).Run(this);
      return true;
    }
    if (answer.action != SurfaceAction::kChoose ||
        answer.choices.size() != 1) {
      return false;
    }
    std::optional<Answer> chosen;
    for (const PasswordSaveFacts::Action& action : facts_.actions) {
      if (action.key == answer.choices[0]) {
        chosen = static_cast<Answer>(action.key);
      }
    }
    if (!chosen) {
      return false;
    }
    // The answer may re-enter Show / Hide for this tab. The owner holds both
    // until it returns (see answering()), then closes this card first.
    {
      base::AutoReset<bool> answering(&answering_, true);
      switch (*chosen) {
        case Answer::kSave:
          controller_->OnSaveClicked();
          break;
        case Answer::kNever:
          controller_->OnNeverForThisSiteClicked();
          break;
        case Answer::kNotNow:
          controller_->OnNotNowClicked();
          break;
        case Answer::kNoThanks:
          controller_->OnNoThanksClicked();
          break;
        case Answer::kResolveError:
          controller_->OnErrorResolutionClicked();
          break;
      }
    }
    // Every stock button closes the bubble after it runs.
    std::move(close_).Run(this);
    return true;
  }

 private:
  // PasswordSaveUpdateView's title and buttons, by the same rules
  // (UpdateBubbleUIElements and the callbacks its constructor binds). No
  // username or password editing is offered.
  PasswordSaveFacts BuildFacts() const {
    const password_manager::PasswordForm& form = controller_->pending_password();
    PasswordSaveFacts facts;
    facts.origin =
        base::UTF16ToUTF8(url_formatter::FormatOriginForSecurityDisplay(
            origin_, url_formatter::SchemeDisplay::OMIT_HTTP_AND_HTTPS));
    facts.username = base::UTF16ToUTF8(form.username_value);
    if (form.IsFederatedCredential()) {
      facts.federation =
          base::UTF16ToUTF8(url_formatter::FormatOriginForSecurityDisplay(
              url::Origin::Create(form.federation_origin.GetURL()),
              url_formatter::SchemeDisplay::OMIT_HTTP_AND_HTTPS));
    }

    const bool is_update =
        controller_->state() == State::PENDING_PASSWORD_UPDATE_STATE;
    const bool dropdown_experiment =
        !is_update && base::FeatureList::IsEnabled(
                          features::kPasswordSaveUpdateDropdownMenuExperiment);
    const bool short_labels =
        dropdown_experiment && !controller_->IsMaxDismissalCountReached();
    facts.title = base::UTF16ToUTF8(
        dropdown_experiment && controller_->GetDomainForSubhead()
            ? l10n_util::GetStringUTF16(controller_->IsCurrentStateUpdate()
                                            ? IDS_UPDATE_PASSWORD
                                            : IDS_SAVE_PASSWORD)
            : controller_->GetTitle());
    auto add = [&facts](Answer answer, std::string label, bool prominent) {
      facts.actions.push_back({static_cast<uint64_t>(answer),
                               std::move(label), prominent});
    };

    const auto error = controller_->GetRecoverableErrorBlockingSaving();
    if (error == password_manager::ActionableError::kTrustedVaultKeyNeeded &&
        base::FeatureList::IsEnabled(
            password_manager::features::kPasswordSaveInContextErrorResolution)) {
      add(Answer::kResolveError, Label(IDS_CONTINUE), true);
    } else if (controller_->IsCurrentStateUpdate()) {
      add(Answer::kSave,
          Label(short_labels ? IDS_PASSWORD_MANAGER_SHORT_UPDATE_BUTTON
                             : IDS_PASSWORD_MANAGER_UPDATE_BUTTON),
          true);
    } else {
      add(Answer::kSave, Label(IDS_PASSWORD_MANAGER_SAVE_BUTTON), true);
    }

    const std::string never = Label(IDS_PASSWORD_MANAGER_BUBBLE_BLOCKLIST_BUTTON);
    if (is_update) {
      add(Answer::kNoThanks, Label(IDS_PASSWORD_MANAGER_CANCEL_BUTTON), false);
    } else if (dropdown_experiment) {
      if (!controller_->IsMaxDismissalCountReached()) {
        add(Answer::kNotNow, Label(IDS_NOT_NOW), false);
      }
      add(Answer::kNever, never, false);
    } else if (base::FeatureList::IsEnabled(
                   features::kThreeButtonPasswordSaveDialog)) {
      add(Answer::kNotNow, Label(IDS_PASSWORD_MANAGER_CANCEL_BUTTON), false);
      add(Answer::kNever, never, false);
    } else {
      add(Answer::kNever, never, false);
    }
    return facts;
  }

  // The frame origin the delegate is saving for (the controller's own copy
  // is protected).
  const url::Origin origin_;
  std::unique_ptr<SaveUpdateBubbleController> controller_;
  const PasswordSaveFacts facts_;
  ScopedSurface surface_;
  Closer close_;
  bool answering_ = false;
};

// The one owner of a tab's password save / update card. It closes the card
// when the stock bubble (a LocationBarBubbleDelegateView) closes itself: the
// tab is hidden or enters fullscreen. ManagePasswordsUIController counts the
// bubble as shown until then, and holds the pending password across
// navigations while it is.
class TangentPasswordSaves
    : public content::WebContentsUserData<TangentPasswordSaves>,
      public content::WebContentsObserver {
 public:
  TangentPasswordSaves(const TangentPasswordSaves&) = delete;
  TangentPasswordSaves& operator=(const TangentPasswordSaves&) = delete;

  void Show(base::WeakPtr<PasswordsModelDelegate> delegate, bool user_action) {
    if (card_ && card_->answering()) {
      // Chromium asked for the next prompt from inside the current card's
      // answer: it opens once that answer has closed its own card.
      next_ = Next{std::move(delegate), user_action};
      return;
    }
    CloseCurrent();
    card_ = std::make_unique<PasswordSaveSurface>(
        &GetWebContents(), std::move(delegate), user_action,
        base::BindOnce(&TangentPasswordSaves::CloseCard,
                       weak_factory_.GetWeakPtr()));
  }

  // A card's own close, after its answer (or its dismissal). A prompt asked
  // for during that answer opens now, if Chromium still has it pending.
  void CloseCard(PasswordSaveSurface* card) {
    if (card_.get() != card) {
      return;
    }
    CloseCurrent();
    std::optional<Next> next = std::exchange(next_, std::nullopt);
    if (next && next->delegate && OwnedState(next->delegate->GetState())) {
      Show(std::move(next->delegate), next->user_action);
    }
  }

  // Every other close: the tab hidden or fullscreen, or no prompt pending.
  // It also drops a prompt asked for earlier in an answer. The answering
  // card itself closes when its answer returns.
  void Close() {
    next_.reset();
    if (card_ && card_->answering()) {
      return;
    }
    CloseCurrent();
  }

 private:
  friend class content::WebContentsUserData<TangentPasswordSaves>;

  // A prompt asked for while a card was answering.
  struct Next {
    base::WeakPtr<PasswordsModelDelegate> delegate;
    bool user_action = false;
  };

  explicit TangentPasswordSaves(content::WebContents* contents)
      : content::WebContentsUserData<TangentPasswordSaves>(*contents),
        content::WebContentsObserver(contents) {}

  void CloseCurrent() {
    // Detached first: closing reports the bubble hidden, which may show the
    // next one for this tab, and that card must survive this call.
    std::unique_ptr<PasswordSaveSurface> card = std::move(card_);
    if (!card) {
      return;
    }
    card->Close();
    // Destroyed after the current call stack, which may be inside the card.
    base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(
        FROM_HERE, std::move(card));
  }

  // content::WebContentsObserver:
  void OnVisibilityChanged(content::Visibility visibility) override {
    if (visibility == content::Visibility::HIDDEN) {
      Close();
    }
  }
  void DidToggleFullscreenModeForTab(bool, bool) override { Close(); }

  std::unique_ptr<PasswordSaveSurface> card_;
  std::optional<Next> next_;
  base::WeakPtrFactory<TangentPasswordSaves> weak_factory_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentPasswordSaves);

}  // namespace

bool ShowPasswordSave(content::WebContents* contents, bool user_action) {
  return ShowPasswordSaveForTesting(
      contents, PasswordsModelDelegateFromWebContents(contents), user_action);
}

bool ShowPasswordSaveForTesting(content::WebContents* contents,
                                base::WeakPtr<PasswordsModelDelegate> delegate,
                                bool user_action) {
  TangentPasswordSaves::CreateForWebContents(contents);
  TangentPasswordSaves* saves = TangentPasswordSaves::FromWebContents(contents);
  if (!delegate || !OwnedState(delegate->GetState())) {
    saves->Close();
    return false;
  }
  saves->Show(std::move(delegate), user_action);
  return true;
}

void HidePasswordSave(content::WebContents* contents) {
  if (TangentPasswordSaves* saves =
          TangentPasswordSaves::FromWebContents(contents)) {
    saves->Close();
  }
}

}  // namespace tangent::surfaces
