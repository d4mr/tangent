// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_sad_tab.h"

#include <memory>
#include <string>
#include <vector>

#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/ui/sad_tab.h"
#include "content/public/common/result_codes.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"

namespace tangent::surfaces {

namespace {

class TangentSadTab : public SadTab, public SurfaceClient {
 public:
  TangentSadTab(content::WebContents* contents, SadTabKind kind)
      : SadTab(contents, kind) {
    // The stock view records the display on its first paint. GPUI returns no
    // paint receipt, so the card counts as displayed when it is published.
    RecordFirstPaint();
    surface_ = TangentTabSurfaces::Register(contents, this, Facts());
  }

  TangentSadTab(const TangentSadTab&) = delete;
  TangentSadTab& operator=(const TangentSadTab&) = delete;
  ~TangentSadTab() override = default;

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!surface_.is_registered()) {
      return false;
    }
    switch (answer.action) {
      case SurfaceAction::kAllow:
        // SadTabHelper destroys this card as soon as a frame for the tab is
        // created again, which may happen inside PerformAction: nothing
        // here touches it afterwards.
        PerformAction(Action::kButton);
        return true;
      case SurfaceAction::kFollowLink:
        PerformAction(Action::kHelpLink);
        return true;
      default:
        return false;
    }
  }

 private:
  // What the stock SadTabView shows, in its words (SadTabController's
  // constructor arguments).
  SadTabFacts Facts() {
    SadTabFacts facts;
    facts.title = l10n_util::GetStringUTF8(GetTitle());
    facts.message = l10n_util::GetStringUTF8(GetInfoMessage());
    for (int id : GetSubMessages()) {
      facts.sub_messages.push_back(l10n_util::GetStringUTF8(id));
    }
    facts.error_code = l10n_util::GetStringFUTF8(
        GetErrorCodeFormatString(),
        base::UTF8ToUTF16(content::CrashExitCodeToString(GetCrashedErrorCode())));
    facts.button_label = l10n_util::GetStringUTF8(GetButtonTitle());
    facts.link_text = l10n_util::GetStringUTF8(GetHelpLinkTitle());
    return facts;
  }

  ScopedSurface surface_;
};

}  // namespace

std::unique_ptr<SadTab> CreateSadTab(content::WebContents* contents,
                                     SadTabKind kind) {
  return std::make_unique<TangentSadTab>(contents, kind);
}

}  // namespace tangent::surfaces
