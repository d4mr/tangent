// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_device_chooser.h"

#include <memory>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/permissions/chooser_controller.h"
#include "components/strings/grit/components_strings.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::surfaces {
namespace {

// What the controller was told, kept outside it: the chooser destroys its
// controller when it ends.
struct Record {
  std::vector<std::vector<size_t>> selected;
  int cancelled = 0;
  int closed = 0;
  int refreshed = 0;
  int adapter_help = 0;
  bool destroyed = false;

  int ends() const {
    return static_cast<int>(selected.size()) + cancelled + closed;
  }
};

class FakeChooserController : public permissions::ChooserController {
 public:
  FakeChooserController(Record* record, std::vector<std::u16string> options)
      : ChooserController(u"a.test wants to connect"),
        record_(record),
        options_(std::move(options)) {}
  ~FakeChooserController() override { record_->destroyed = true; }

  void Add(std::u16string option) {
    options_.push_back(std::move(option));
    view()->OnOptionAdded(options_.size() - 1);
  }
  void Remove(size_t index) {
    options_.erase(options_.begin() + index);
    view()->OnOptionRemoved(index);
  }

  bool multiple = false;

  // permissions::ChooserController:
  std::u16string GetNoOptionsText() const override { return u"No devices"; }
  std::u16string GetOkButtonLabel() const override { return u"Connect"; }
  std::u16string GetCancelButtonLabel() const override { return u"Cancel"; }
  std::pair<std::u16string, std::u16string> GetThrobberLabelAndTooltip()
      const override {
    return {u"Scanning", u"Scanning"};
  }
  bool AllowMultipleSelection() const override { return multiple; }
  bool ShouldShowReScanButton() const override { return true; }
  size_t NumOptions() const override { return options_.size(); }
  std::u16string GetOption(size_t index) const override {
    return options_[index];
  }
  void RefreshOptions() override { ++record_->refreshed; }
  void Select(const std::vector<size_t>& indices) override {
    record_->selected.push_back(indices);
  }
  void Cancel() override { ++record_->cancelled; }
  void Close() override { ++record_->closed; }
  void OpenHelpCenterUrl() const override {}
  void OpenAdapterOffHelpUrl() const override { ++record_->adapter_help; }
  bool ShouldShowAdapterOffView() const override { return true; }
  int GetAdapterOffMessageId() const override {
    return IDS_BLUETOOTH_DEVICE_CHOOSER_ADAPTER_OFF;
  }
  int GetTurnAdapterOnLinkTextMessageId() const override {
    return IDS_BLUETOOTH_DEVICE_CHOOSER_TURN_ON_BLUETOOTH_LINK_TEXT;
  }

 private:
  raw_ptr<Record> record_;
  std::vector<std::u16string> options_;
};

StockDeviceChooser StockMustNotRun() {
  return base::BindOnce([](content::RenderFrameHost*,
                           std::unique_ptr<permissions::ChooserController>) {
    ADD_FAILURE() << "a tab's chooser must never fall back to stock";
    return base::OnceClosure();
  });
}

class TangentDeviceChooserTest : public ChromeRenderViewHostTestHarness {
 protected:
  // Shows a chooser over the harness tab; returns its controller (owned by
  // the chooser) and the requester's close closure.
  FakeChooserController* Show(std::vector<std::u16string> options) {
    auto controller =
        std::make_unique<FakeChooserController>(&record_, std::move(options));
    FakeChooserController* raw = controller.get();
    close_ = ShowDeviceChooser(StockMustNotRun(), main_rfh(),
                               std::move(controller));
    return raw;
  }

  std::vector<Surface> Live() {
    return TangentTabSurfaces::SurfacesOf(web_contents());
  }

  DeviceChooserFacts Facts() {
    const std::vector<Surface> live = Live();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = std::get_if<DeviceChooserFacts>(&live.at(0).facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : DeviceChooserFacts();
  }

  bool Answer(SurfaceAnswer answer) {
    return TangentTabSurfaces::Dispatch(web_contents(), Live().at(0).id,
                                        answer);
  }

  Record record_;
  base::OnceClosure close_;
};

TEST_F(TangentDeviceChooserTest, AChoiceNamesItsOptionByKeyNotPosition) {
  FakeChooserController* controller = Show({u"Alpha", u"Bravo", u"Charlie"});
  DeviceChooserFacts facts = Facts();
  ASSERT_EQ(facts.options.size(), 3u);
  EXPECT_EQ(facts.title, "a.test wants to connect");
  EXPECT_EQ(facts.ok_label, "Connect");
  EXPECT_EQ(facts.options[2].label, "Charlie");
  const uint64_t charlie = facts.options[2].key;
  EXPECT_NE(charlie, 0u);

  // The list shifts under the user before they answer: Charlie is now at 1.
  controller->Remove(0);
  facts = Facts();
  ASSERT_EQ(facts.options.size(), 2u);
  EXPECT_EQ(facts.options[1].key, charlie);

  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {charlie}}));
  ASSERT_EQ(record_.selected.size(), 1u);
  EXPECT_EQ(record_.selected[0], std::vector<size_t>{1});
  EXPECT_EQ(record_.ends(), 1);
  EXPECT_TRUE(record_.destroyed);
  EXPECT_TRUE(Live().empty());

  // The requester closing after the answer is a no-op, not a second end.
  std::move(close_).Run();
  EXPECT_EQ(record_.ends(), 1);
}

TEST_F(TangentDeviceChooserTest, StaleForgedAndMalformedChoicesChangeNothing) {
  FakeChooserController* controller = Show({u"Alpha", u"Bravo"});
  const DeviceChooserFacts facts = Facts();
  const uint64_t alpha = facts.options[0].key;
  const uint64_t bravo = facts.options[1].key;
  controller->Remove(0);

  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {alpha}}));  // vanished
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {}}));       // nothing
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {bravo, bravo}}));
  controller->Add(u"Delta");
  const uint64_t delta = Facts().options[1].key;
  EXPECT_NE(delta, alpha) << "keys are never reused";
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {bravo, delta}}))
      << "a single-choice chooser rejects two";
  EXPECT_FALSE(Answer(SurfaceAction::kAllow))
      << "OK without a choice is only for choosers that allow it";
  EXPECT_FALSE(Answer(SurfaceAction::kAllowOnce));
  EXPECT_FALSE(Answer(SurfaceAction::kOpenSettings))
      << "nothing to fix while the adapter is ready";

  EXPECT_EQ(record_.ends(), 0);
  EXPECT_EQ(Live().size(), 1u);
}

TEST_F(TangentDeviceChooserTest, MultipleChoiceSelectsEveryNamedOption) {
  FakeChooserController* controller = Show({u"Alpha", u"Bravo", u"Charlie"});
  controller->multiple = true;
  const DeviceChooserFacts facts = Facts();
  EXPECT_TRUE(Answer(
      {SurfaceAction::kChoose, {facts.options[2].key, facts.options[0].key}}));
  ASSERT_EQ(record_.selected.size(), 1u);
  EXPECT_EQ(record_.selected[0], (std::vector<size_t>{2, 0}));
}

TEST_F(TangentDeviceChooserTest, EveryOtherEndRunsExactlyOneControllerAnswer) {
  Show({u"Alpha"});
  EXPECT_TRUE(Answer(SurfaceAction::kDeny));
  EXPECT_EQ(record_.cancelled, 1);
  EXPECT_EQ(record_.ends(), 1);

  record_ = Record();
  Show({u"Alpha"});
  EXPECT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_EQ(record_.closed, 1);
  EXPECT_EQ(record_.ends(), 1);

  record_ = Record();
  Show({u"Alpha"});
  std::move(close_).Run();  // The requester aborts (e.g. the frame left).
  EXPECT_EQ(record_.closed, 1);
  EXPECT_EQ(record_.ends(), 1);
  EXPECT_TRUE(Live().empty());
}

TEST_F(TangentDeviceChooserTest, ClosingTheTabClosesTheChooser) {
  Show({u"Alpha"});
  DeleteContents();
  EXPECT_EQ(record_.closed, 1);
  EXPECT_EQ(record_.ends(), 1);
  EXPECT_TRUE(record_.destroyed);
  // The requester's closure outlives the chooser and stays safe.
  std::move(close_).Run();
  EXPECT_EQ(record_.ends(), 1);
}

TEST_F(TangentDeviceChooserTest, ScanStateIsDisplayOnlyAndRescanIsGated) {
  FakeChooserController* controller = Show({u"Alpha"});
  EXPECT_TRUE(Facts().searching);
  controller->view()->OnRefreshStateChanged(true);
  EXPECT_TRUE(Facts().searching);
  EXPECT_FALSE(Answer(SurfaceAction::kRescan)) << "already scanning";
  controller->view()->OnRefreshStateChanged(false);
  EXPECT_FALSE(Facts().searching);
  EXPECT_TRUE(Answer(SurfaceAction::kRescan));
  EXPECT_EQ(record_.refreshed, 1);

  // Choosing stays open while a scan runs, as in the stock chooser.
  controller->view()->OnRefreshStateChanged(true);
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {Facts().options[0].key}}));
  EXPECT_EQ(record_.selected.size(), 1u);
}

TEST_F(TangentDeviceChooserTest, AnAdapterThatIsOffBlocksChoosingAndOffersAFix) {
  FakeChooserController* controller = Show({u"Alpha"});
  const uint64_t alpha = Facts().options[0].key;
  controller->view()->OnAdapterEnabledChanged(false);
  const DeviceChooserFacts off = Facts();
  EXPECT_EQ(off.adapter, DeviceChooserFacts::Adapter::kOff);
  EXPECT_FALSE(off.adapter_message.empty());
  EXPECT_FALSE(off.adapter_link_label.empty());
  EXPECT_FALSE(Answer({SurfaceAction::kChoose, {alpha}}));
  EXPECT_FALSE(Answer(SurfaceAction::kRescan));
  EXPECT_TRUE(Answer(SurfaceAction::kOpenSettings));
  EXPECT_EQ(record_.adapter_help, 1);
  EXPECT_EQ(record_.ends(), 0);

  controller->view()->OnAdapterEnabledChanged(true);
  EXPECT_EQ(Facts().adapter, DeviceChooserFacts::Adapter::kReady);
  EXPECT_TRUE(Answer({SurfaceAction::kChoose, {alpha}}));
}

}  // namespace
}  // namespace tangent::surfaces
