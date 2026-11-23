// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_hung_renderer.h"

#include <algorithm>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/functional/callback.h"
#include "base/logging.h"
#include "base/process/process.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/hang_monitor/hang_crash_dump.h"
#include "chrome/browser/platform_util.h"
#include "chrome/browser/ui/views/hung_renderer_view.h"
#include "chrome/common/logging_chrome.h"
#include "chrome/grit/generated_resources.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"
#include "content/public/common/result_codes.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/base/l10n/l10n_util.h"

namespace tangent::surfaces {

namespace {

// The stock dialog lists every hung page in a scrolling table. A card names a
// few and leaves the count to Chromium's sentence.
constexpr size_t kMaxNamedPages = 3;

bool g_bypass_foreground_check_for_testing = false;

class HungRendererCard : public content::WebContentsUserData<HungRendererCard>,
                         public HungPagesTableModel::Delegate,
                         public SurfaceClient {
 public:
  HungRendererCard(const HungRendererCard&) = delete;
  HungRendererCard& operator=(const HungRendererCard&) = delete;
  ~HungRendererCard() override = default;

  bool showing() const { return surface_.is_registered(); }

  void Show(content::RenderWidgetHost* render_widget_host,
            const base::RepeatingClosure& hang_monitor_restarter) {
    if (showing()) {
      return;
    }
    model_.InitForWebContents(&GetWebContents(), render_widget_host,
                              hang_monitor_restarter);
    surface_ =
        TangentTabSurfaces::Register(&GetWebContents(), this, Facts());
  }

  // HungRendererDialogView::EndDialog's condition.
  void Hide(content::RenderWidgetHost* render_widget_host) {
    if (showing() && (model_.RowCount() == 0 ||
                      model_.GetRenderWidgetHost() == render_widget_host)) {
      End();
    }
  }

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (!showing()) {
      return false;
    }
    switch (answer.action) {
      // kDismiss has no button: the card is not closeable, as the stock dialog
      // has no X. It is what the surface audit answers for a card no window
      // can show, and like the stock dialog's close it means keep waiting.
      case SurfaceAction::kAllow:
      case SurfaceAction::kDismiss:
        Wait();
        return true;
      case SurfaceAction::kDeny:
        ExitPages();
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

  // HungPagesTableModel::Delegate: a hung page navigated into another hung
  // renderer. The question restarts rather than naming a page that left.
  void TabUpdated() override { Wait(); }

  // A hung page went away, its renderer died, or it navigated to a responsive
  // one. There is nothing left to ask.
  void TabDestroyed() override { End(); }

 private:
  friend class content::WebContentsUserData<HungRendererCard>;

  explicit HungRendererCard(content::WebContents* contents)
      : content::WebContentsUserData<HungRendererCard>(*contents),
        model_(this) {}

  InfoBarFacts Facts() const {
    const size_t pages = model_.RowCount();
    InfoBarFacts facts;
    facts.title = base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
        IDS_BROWSER_HANGMONITOR_RENDERER_TITLE, pages));
    facts.message = base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
        IDS_BROWSER_HANGMONITOR_RENDERER, pages));
    // One page is the tab the card is on. Several share its renderer, and
    // Exit ends them all, so the card says which.
    if (pages > 1) {
      std::vector<std::u16string> names;
      for (size_t row = 0; row < std::min(pages, kMaxNamedPages); ++row) {
        names.push_back(model_.GetText(row, /*column_id=*/0));
      }
      facts.message += "\n" + base::UTF16ToUTF8(base::JoinString(names, u", "));
      if (pages > kMaxNamedPages) {
        facts.message += ", …";
      }
    }
    facts.ok_label =
        l10n_util::GetStringUTF8(IDS_BROWSER_HANGMONITOR_RENDERER_WAIT);
    facts.cancel_label = base::UTF16ToUTF8(l10n_util::GetPluralStringFUTF16(
        IDS_BROWSER_HANGMONITOR_RENDERER_END, pages));
    facts.closeable = false;
    return facts;
  }

  // The model's callbacks may be running on one of its own observers, which
  // Reset() destroys: it is the last thing they touch, as in the stock view.
  void End() {
    surface_ = ScopedSurface();
    model_.Reset();
  }

  void Wait() {
    model_.RestartHangMonitorTimeout();
    End();
  }

  // The stock dialog's ForceCrashHungRenderer. The card is gone first, so
  // anything the shutdown re-enters finds no question.
  void ExitPages() {
    content::RenderWidgetHost* const widget = model_.GetRenderWidgetHost();
    content::RenderProcessHost* const process =
        widget ? widget->GetProcess() : nullptr;
    End();
    if (process) {
      CrashDumpHungChildProcess(process->GetProcess().Handle());
      process->Shutdown(content::RESULT_CODE_HUNG);
    }
  }

  // Declared before surface_: the surface unregisters first on destruction.
  HungPagesTableModel model_;
  ScopedSurface surface_;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(HungRendererCard);

void ShowOn(content::WebContents* contents,
            content::RenderWidgetHost* render_widget_host,
            const base::RepeatingClosure& hang_monitor_restarter) {
  HungRendererCard::CreateForWebContents(contents);
  HungRendererCard::FromWebContents(contents)->Show(render_widget_host,
                                                    hang_monitor_restarter);
}

}  // namespace

bool ShowHungRenderer(content::WebContents* contents,
                      content::RenderWidgetHost* render_widget_host,
                      const base::RepeatingClosure& hang_monitor_restarter) {
  if (!tabs::TabInterface::MaybeGetFromContents(contents)) {
    return false;
  }
  if (IsShowingHungRenderer(contents)) {
    return true;
  }
  if (!g_bypass_foreground_check_for_testing) {
    if (logging::DialogsAreSuppressed()) {
      return true;
    }
    // HungRendererDialogView::Show's rule: asking from a window the user is not
    // in would interrupt, so wait and ask when they come back.
    if (!platform_util::IsWindowActive(
            platform_util::GetTopLevel(contents->GetNativeView()))) {
      hang_monitor_restarter.Run();
      return true;
    }
  }
  ShowOn(contents, render_widget_host, hang_monitor_restarter);
  return true;
}

void HideHungRenderer(content::WebContents* contents,
                      content::RenderWidgetHost* render_widget_host) {
  if (HungRendererCard* const card =
          HungRendererCard::FromWebContents(contents)) {
    card->Hide(render_widget_host);
  }
}

bool IsShowingHungRenderer(content::WebContents* contents) {
  const HungRendererCard* const card =
      HungRendererCard::FromWebContents(contents);
  return card && card->showing();
}

void ShowHungRendererForTesting(
    content::WebContents* contents,
    content::RenderWidgetHost* render_widget_host,
    const base::RepeatingClosure& hang_monitor_restarter) {
  ShowOn(contents, render_widget_host, hang_monitor_restarter);
}

void BypassHungRendererForegroundCheckForTesting() {
  g_bypass_foreground_check_for_testing = true;
}

}  // namespace tangent::surfaces
