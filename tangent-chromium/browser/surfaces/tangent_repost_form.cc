// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_repost_form.h"

#include <memory>
#include <utility>

#include "base/location.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/repost_form_warning_controller.h"
#include "chrome/browser/ui/tab_modal_confirm_dialog_delegate.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace tangent::surfaces {

namespace {

class RepostFormCard : public content::WebContentsUserData<RepostFormCard>,
                       public content::WebContentsObserver,
                       public TabModalConfirmDialogCloseDelegate,
                       public SurfaceClient {
 public:
  RepostFormCard(const RepostFormCard&) = delete;
  RepostFormCard& operator=(const RepostFormCard&) = delete;
  ~RepostFormCard() override = default;

  void Show() {
    // Chromium notifies BeforeFormRepostWarningShow first, so an earlier
    // question has already been cancelled. Should one survive, closing it
    // cancels the pending reload: the new card's Continue then does nothing,
    // rather than resending a form on an answer to a different question.
    if (controller_) {
      controller_->Close();
    }
    controller_ =
        std::make_unique<RepostFormWarningController>(&GetWebContents());
    controller_->set_close_delegate(this);

    InfoBarFacts facts;
    facts.title = base::UTF16ToUTF8(controller_->GetTitle());
    facts.message = base::UTF16ToUTF8(controller_->GetDialogMessage());
    facts.ok_label = base::UTF16ToUTF8(controller_->GetAcceptButtonTitle());
    facts.cancel_label = base::UTF16ToUTF8(controller_->GetCancelButtonTitle());
    facts.closeable = true;
    surface_ = TangentTabSurfaces::Register(&GetWebContents(), this,
                                            std::move(facts));
  }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!controller_) {
      return false;
    }
    switch (answer.action) {
      case SurfaceAction::kAllow:
        controller_->Accept();
        return true;
      case SurfaceAction::kDeny:
        controller_->Cancel();
        return true;
      case SurfaceAction::kDismiss:
        controller_->Close();
        return true;
      case SurfaceAction::kAllowOnce:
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

  // TabModalConfirmDialogCloseDelegate: the controller calls this from inside
  // its own Accept / Cancel / Close, so it is released, not destroyed, here.
  // Its destructor's Cancel() is a no-op once it is closing.
  void CloseDialog() override {
    surface_ = ScopedSurface();
    if (controller_) {
      controller_->set_close_delegate(nullptr);
      base::SequencedTaskRunner::GetCurrentDefault()->DeleteSoon(
          FROM_HERE, std::move(controller_));
    }
  }

  // content::WebContentsObserver: the controller's answer reads the contents'
  // NavigationController, so it has to run before the observers are reset.
  void WebContentsDestroyed() override {
    if (controller_) {
      controller_->Close();
    }
  }

 private:
  friend class content::WebContentsUserData<RepostFormCard>;

  explicit RepostFormCard(content::WebContents* contents)
      : content::WebContentsUserData<RepostFormCard>(*contents),
        content::WebContentsObserver(contents) {}

  std::unique_ptr<TabModalConfirmDialogDelegate> controller_;
  ScopedSurface surface_;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(RepostFormCard);

void ShowOn(content::WebContents* contents) {
  RepostFormCard::CreateForWebContents(contents);
  RepostFormCard::FromWebContents(contents)->Show();
}

}  // namespace

bool ShowRepostFormWarning(content::WebContents* contents) {
  if (!tabs::TabInterface::MaybeGetFromContents(contents)) {
    return false;
  }
  ShowOn(contents);
  return true;
}

void ShowRepostFormWarningForTesting(content::WebContents* contents) {
  ShowOn(contents);
}

}  // namespace tangent::surfaces
