// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_infobars.h"

#include <map>
#include <memory>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "components/infobars/core/confirm_infobar_delegate.h"
#include "components/infobars/core/infobar.h"
#include "components/infobars/core/infobar_delegate.h"
#include "components/infobars/core/infobar_manager.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/window_open_disposition.h"

namespace tangent::surfaces {

namespace {

using Button = ConfirmInfoBarDelegate::InfoBarButton;

// The label of `button` when `delegate` offers it enabled; empty otherwise.
std::string OfferedLabel(const ConfirmInfoBarDelegate& delegate,
                         Button button) {
  if (!(delegate.GetButtons() & button) ||
      !delegate.GetButtonEnabled(button)) {
    return std::string();
  }
  return base::UTF16ToUTF8(delegate.GetButtonLabel(button));
}

InfoBarFacts FactsOf(infobars::InfoBar& infobar) {
  const ConfirmInfoBarDelegate& delegate =
      *infobar.delegate()->AsConfirmInfoBarDelegate();
  InfoBarFacts facts;
  facts.title = base::UTF16ToUTF8(delegate.GetTitleText());
  facts.message = base::UTF16ToUTF8(delegate.GetMessageText());
  facts.link_text = base::UTF16ToUTF8(delegate.GetLinkText());
  facts.ok_label = OfferedLabel(delegate, Button::BUTTON_OK);
  facts.cancel_label = OfferedLabel(delegate, Button::BUTTON_CANCEL);
  facts.closeable = delegate.IsCloseable();
  return facts;
}

// One confirm infobar's card. Owned by TangentInfoBars, keyed by its infobar,
// and destroyed when the manager removes the infobar.
class InfoBarSurface : public SurfaceClient {
 public:
  InfoBarSurface(content::WebContents* contents, infobars::InfoBar* infobar)
      : infobar_(infobar),
        surface_(
            TangentTabSurfaces::Register(contents, this, FactsOf(*infobar))) {}

  InfoBarSurface(const InfoBarSurface&) = delete;
  InfoBarSurface& operator=(const InfoBarSurface&) = delete;

  // SurfaceClient: the stock ConfirmInfoBar / InfoBarView handlers, keyed to
  // what the published facts offered.
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!infobar_->owner()) {
      return false;  // Closing: the manager is already removing it.
    }
    const InfoBarFacts facts = FactsOf(*infobar_);
    ConfirmInfoBarDelegate& delegate =
        *infobar_->delegate()->AsConfirmInfoBarDelegate();
    // The delegate may remove the infobar itself, which destroys `this`.
    const base::WeakPtr<InfoBarSurface> self = weak_factory_.GetWeakPtr();
    switch (answer.action) {
      case SurfaceAction::kAllow:
        if (facts.ok_label.empty()) {
          return false;
        }
        Finish(self, delegate.Accept());
        return true;
      case SurfaceAction::kDeny:
        if (facts.cancel_label.empty()) {
          return false;
        }
        Finish(self, delegate.Cancel());
        return true;
      case SurfaceAction::kFollowLink:
        if (facts.link_text.empty()) {
          return false;
        }
        // A click with no modifiers: the stock link's disposition.
        Finish(self,
               delegate.LinkClicked(ui::mojom::WindowOpenDisposition::kNewForegroundTab));
        return true;
      case SurfaceAction::kDismiss:
        if (!facts.closeable) {
          return false;
        }
        delegate.InfoBarDismissed();
        Finish(self, true);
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

 private:
  // After the delegate ran: removes the infobar when the delegate asked for
  // it, unless the delegate already removed it (and so destroyed `self`).
  static void Finish(const base::WeakPtr<InfoBarSurface>& self, bool remove) {
    if (remove && self) {
      self->infobar_->RemoveSelf();
    }
  }

  const raw_ptr<infobars::InfoBar> infobar_;
  ScopedSurface surface_;
  base::WeakPtrFactory<InfoBarSurface> weak_factory_{this};
};

// The one owner of a tab's infobar cards.
class TangentInfoBars : public content::WebContentsUserData<TangentInfoBars>,
                        public infobars::InfoBarManager::Observer {
 public:
  TangentInfoBars(const TangentInfoBars&) = delete;
  TangentInfoBars& operator=(const TangentInfoBars&) = delete;

  // infobars::InfoBarManager::Observer:
  void OnInfoBarAdded(infobars::InfoBar* infobar) override {
    if (!IsOwnedInfoBar(*infobar->delegate())) {
      // Shown as stock UI by the pane presenting the tab
      // (PaneStockSurfaces), and reported so it gets owned.
      SurfaceAudit::ReportUnowned(base::StrCat(
          {"infobar:",
           base::NumberToString(static_cast<int>(
               infobar->delegate()->GetIdentifier()))}));
      return;
    }
    surfaces_[infobar] =
        std::make_unique<InfoBarSurface>(&GetWebContents(), infobar);
  }
  void OnInfoBarRemoved(infobars::InfoBar* infobar, bool) override {
    surfaces_.erase(infobar);
  }
  void OnInfoBarReplaced(infobars::InfoBar* old_infobar,
                         infobars::InfoBar* new_infobar) override {
    OnInfoBarRemoved(old_infobar, false);
    OnInfoBarAdded(new_infobar);
  }
  void OnManagerWillBeDestroyed(infobars::InfoBarManager*) override {
    surfaces_.clear();
    observation_.Reset();
  }

 private:
  friend class content::WebContentsUserData<TangentInfoBars>;

  explicit TangentInfoBars(content::WebContents* contents)
      : content::WebContentsUserData<TangentInfoBars>(*contents) {
    observation_.Observe(
        infobars::ContentInfoBarManager::FromWebContents(contents));
  }

  std::map<const infobars::InfoBar*, std::unique_ptr<InfoBarSurface>>
      surfaces_;
  base::ScopedObservation<infobars::InfoBarManager,
                          infobars::InfoBarManager::Observer>
      observation_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentInfoBars);

}  // namespace

void WatchInfoBars(content::WebContents* contents) {
  TangentInfoBars::CreateForWebContents(contents);
}

bool IsOwnedInfoBar(const infobars::InfoBarDelegate& delegate) {
  return delegate.AsConfirmInfoBarDelegate() != nullptr;
}

}  // namespace tangent::surfaces
