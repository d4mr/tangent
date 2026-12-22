// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/archive/tab_archive_notice.h"

#include <string>
#include <utility>

#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "chrome/browser/ui/browser.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent_gpui.h"

namespace tangent {

namespace {

std::string Words(base::TimeDelta limit) {
  const int hours = limit.InHours();
  return hours <= 24
             ? base::StrCat({base::NumberToString(hours), " hours"})
             : base::StrCat({base::NumberToString(hours / 24), " days"});
}

surfaces::InfoBarFacts FactsFor(int tabs, base::TimeDelta limit) {
  surfaces::InfoBarFacts facts;
  facts.title = tabs == 1 ? "1 unused tab is in History"
                          : base::StrCat({base::NumberToString(tabs),
                                          " unused tabs are in History"});
  facts.message =
      base::StrCat({"Tabs you haven’t used for ", Words(limit), " go there."});
  facts.ok_label = "Show in History";
  facts.cancel_label = "Change Setting";
  return facts;
}

}  // namespace

// static
void TabArchiveNotice::Show(content::WebContents* contents,
                            int tabs,
                            base::TimeDelta limit,
                            base::OnceClosure answered) {
  surfaces::InfoBarFacts facts = FactsFor(tabs, limit);
  if (TabArchiveNotice* shown = FromWebContents(contents)) {
    shown->surface_.Update(std::move(facts));
    return;
  }
  CreateForWebContents(contents, std::move(facts), std::move(answered));
}

TabArchiveNotice::TabArchiveNotice(content::WebContents* contents,
                                   surfaces::InfoBarFacts facts,
                                   base::OnceClosure answered)
    : content::WebContentsUserData<TabArchiveNotice>(*contents),
      answered_(std::move(answered)),
      surface_(surfaces::TangentTabSurfaces::Register(contents,
                                                      this,
                                                      std::move(facts))) {}

TabArchiveNotice::~TabArchiveNotice() {
  if (answered_) {
    std::move(answered_).Run();
  }
}

bool TabArchiveNotice::OnSurfaceAction(const surfaces::SurfaceAnswer& answer) {
  int command = 0;
  switch (answer.action) {
    case surfaces::SurfaceAction::kAllow:
      command = TANGENT_COMMAND_TANGENT_ARCHIVED_HISTORY;
      break;
    case surfaces::SurfaceAction::kDeny:
      command = TANGENT_COMMAND_TANGENT_ARCHIVE_SETTING;
      break;
    case surfaces::SurfaceAction::kDismiss:
      break;
    default:
      return false;
  }
  // The window showing this page is the one that was clicked.
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForContents(&GetWebContents());
  TangentBrowserView* const view =
      context.viewport_browser
          ? TangentBrowserView::ForBrowser(context.viewport_browser)
          : nullptr;
  const uintptr_t window = view ? view->gpui_handle() : 0;
  // Destroys this, and tells the archiver.
  GetWebContents().RemoveUserData(UserDataKey());
  if (command && window) {
    WindowRunCommandGpuiMac(window, command);
  }
  return true;
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(TabArchiveNotice);

}  // namespace tangent
