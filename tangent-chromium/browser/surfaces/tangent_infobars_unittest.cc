// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_infobars.h"

#include <memory>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "components/infobars/core/confirm_infobar_delegate.h"
#include "components/infobars/core/infobar.h"
#include "components/infobars/core/infobar_delegate.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/base/window_open_disposition.h"

namespace tangent::surfaces {
namespace {

// What the delegate was told, kept outside it: removal destroys it.
struct Record {
  int accepted = 0;
  int cancelled = 0;
  int links = 0;
  int dismissed = 0;
  WindowOpenDisposition link_disposition = ui::mojom::WindowOpenDisposition::kUnknown;
};

class FakeConfirmDelegate : public ConfirmInfoBarDelegate {
 public:
  explicit FakeConfirmDelegate(Record* record) : record_(record) {}

  int buttons = BUTTON_OK | BUTTON_CANCEL;
  bool cancel_enabled = true;
  bool closeable = true;
  std::u16string link = u"Learn more";
  // What Accept / Cancel / LinkClicked return: whether the bar should go.
  bool remove_on_answer = true;

  // ConfirmInfoBarDelegate:
  infobars::InfoBarDelegate::InfoBarIdentifier GetIdentifier() const override {
    return TEST_INFOBAR;
  }
  std::u16string GetMessageText() const override { return u"Restore pages?"; }
  int GetButtons() const override { return buttons; }
  std::u16string GetButtonLabel(InfoBarButton button) const override {
    return button == BUTTON_OK ? u"Restore" : u"Not now";
  }
  bool GetButtonEnabled(InfoBarButton button) const override {
    return button == BUTTON_OK || cancel_enabled;
  }
  std::u16string GetLinkText() const override { return link; }
  bool IsCloseable() const override { return closeable; }
  bool Accept() override {
    ++record_->accepted;
    return remove_on_answer;
  }
  bool Cancel() override {
    ++record_->cancelled;
    return remove_on_answer;
  }
  bool LinkClicked(WindowOpenDisposition disposition) override {
    ++record_->links;
    record_->link_disposition = disposition;
    return remove_on_answer;
  }
  void InfoBarDismissed() override { ++record_->dismissed; }

 private:
  raw_ptr<Record> record_;
};

// An infobar kind with its own view (not a confirm infobar).
class FakeCustomDelegate : public infobars::InfoBarDelegate {
 public:
  infobars::InfoBarDelegate::InfoBarIdentifier GetIdentifier() const override {
    return TEST_INFOBAR;
  }
};

class TangentInfoBarsTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    infobars::ContentInfoBarManager::CreateForWebContents(web_contents());
    WatchInfoBars(web_contents());
  }

  infobars::ContentInfoBarManager* manager() {
    return infobars::ContentInfoBarManager::FromWebContents(web_contents());
  }

  FakeConfirmDelegate* Show() {
    auto delegate = std::make_unique<FakeConfirmDelegate>(&record_);
    FakeConfirmDelegate* raw = delegate.get();
    manager()->AddInfoBar(
        std::make_unique<infobars::InfoBar>(std::move(delegate)));
    return raw;
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  InfoBarFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = std::get_if<InfoBarFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : InfoBarFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    return TangentTabSurfaces::Dispatch(web_contents(), Live().at(0).id,
                                        answer);
  }

  Record record_;
};

TEST_F(TangentInfoBarsTest, AConfirmInfoBarPublishesChromiumsWords) {
  Show();
  const InfoBarFacts facts = Facts();
  EXPECT_EQ(facts.message, "Restore pages?");
  EXPECT_EQ(facts.link_text, "Learn more");
  EXPECT_EQ(facts.ok_label, "Restore");
  EXPECT_EQ(facts.cancel_label, "Not now");
  EXPECT_TRUE(facts.closeable);
}

TEST_F(TangentInfoBarsTest, OnlyOfferedEnabledButtonsArePublished) {
  auto delegate = std::make_unique<FakeConfirmDelegate>(&record_);
  delegate->cancel_enabled = false;  // Offered, but disabled.
  delegate->link.clear();
  delegate->closeable = false;
  manager()->AddInfoBar(
      std::make_unique<infobars::InfoBar>(std::move(delegate)));
  const InfoBarFacts facts = Facts();
  EXPECT_EQ(facts.ok_label, "Restore");
  EXPECT_TRUE(facts.cancel_label.empty());
  EXPECT_TRUE(facts.link_text.empty());
  EXPECT_FALSE(facts.closeable);

  // What is not offered is not taken.
  EXPECT_FALSE(Answer(SurfaceAction::kDeny));
  EXPECT_FALSE(Answer(SurfaceAction::kFollowLink));
  EXPECT_FALSE(Answer(SurfaceAction::kDismiss));
  EXPECT_EQ(record_.cancelled + record_.links + record_.dismissed, 0);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentInfoBarsTest, EachAnswerRunsTheStockHandlerAndRemovesTheBar) {
  Show();
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_EQ(record_.accepted, 1);
  EXPECT_TRUE(Live().empty());

  Show();
  EXPECT_TRUE(Answer(SurfaceAction::kDeny));
  EXPECT_EQ(record_.cancelled, 1);
  EXPECT_TRUE(Live().empty());

  Show();
  EXPECT_TRUE(Answer(SurfaceAction::kFollowLink));
  EXPECT_EQ(record_.links, 1);
  EXPECT_EQ(record_.link_disposition,
            ui::mojom::WindowOpenDisposition::kNewForegroundTab);
  EXPECT_TRUE(Live().empty());

  Show();
  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_EQ(record_.dismissed, 1);
  EXPECT_TRUE(Live().empty());
  EXPECT_EQ(manager()->infobars().size(), 0u);
}

TEST_F(TangentInfoBarsTest, ADelegateThatKeepsItsBarKeepsTheCard) {
  Show()->remove_on_answer = false;
  EXPECT_TRUE(Answer(SurfaceAction::kAllow));
  EXPECT_EQ(record_.accepted, 1);
  EXPECT_EQ(Live().size(), 1u);
  EXPECT_EQ(manager()->infobars().size(), 1u);
}

TEST_F(TangentInfoBarsTest, RejectsAnswersNoInfoBarTakes) {
  Show();
  for (SurfaceAction action :
       {SurfaceAction::kAllowOnce, SurfaceAction::kRescan,
        SurfaceAction::kOpenSettings}) {
    EXPECT_FALSE(Answer(action));
  }
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {1}}));
  EXPECT_FALSE(Answer(SurfaceAnswer(Credentials{u"a", u"b"})));
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentInfoBarsTest, TheManagerRemovingTheBarTakesTheCard) {
  Show();
  ASSERT_EQ(Live().size(), 1u);
  manager()->RemoveAllInfoBars(/*animate=*/false);
  EXPECT_TRUE(Live().empty());
  EXPECT_EQ(record_.accepted + record_.cancelled + record_.dismissed, 0);
}

TEST_F(TangentInfoBarsTest, AnInfoBarWithItsOwnViewIsNotACard) {
  // Reported to the audit as unowned (a CHECK only under
  // --tangent-strict-surfaces); never drawn as a card it is not.
  SurfaceAudit::EnsureStarted();
  const std::string name = base::StrCat(
      {"infobar:", base::NumberToString(static_cast<int>(
                       infobars::InfoBarDelegate::TEST_INFOBAR))});
  const auto& counts = SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(name) ? counts.at(name) : 0;
  manager()->AddInfoBar(std::make_unique<infobars::InfoBar>(
      std::make_unique<FakeCustomDelegate>()));
  EXPECT_TRUE(Live().empty());
  EXPECT_EQ(manager()->infobars().size(), 1u);
  EXPECT_EQ(SurfaceAudit::UnownedCountsForTesting().at(name), before + 1);
}

}  // namespace
}  // namespace tangent::surfaces
