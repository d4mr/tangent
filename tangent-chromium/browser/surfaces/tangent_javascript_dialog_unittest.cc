// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_javascript_dialog.h"

#include <memory>
#include <string>
#include <utility>

#include "base/callback_list.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "components/javascript_dialogs/tab_modal_dialog_view.h"
#include "components/tabs/public/mock_tab_interface.h"
#include "components/tabs/public/tab_interface.h"
#include "base/run_loop.h"
#include "content/public/browser/web_contents.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

using ::testing::Return;

// What the page was told, kept outside the dialog: answering deletes it.
struct Outcome {
  int calls = 0;
  bool success = false;
  std::u16string input;
  int force_closed = 0;
};

// The tab's modal-UI token, which the dialog holds while it lives.
class ModalUI : public tabs::ScopedTabModalUI {
 public:
  explicit ModalUI(int* live) : live_(live) { ++*live_; }
  ~ModalUI() override { --*live_; }

 private:
  raw_ptr<int> live_;
};

class TangentJavaScriptDialogTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("https://a.test/"));
    // TabModalDialogManager asks for a dialog only for a tab that may show
    // modal UI; the harness contents is not in a tab strip, so a mock is the
    // tab.
    tabs::TabLookupFromWebContents::CreateForWebContents(web_contents(),
                                                         &tab_);
    ON_CALL(tab_, CanShowModalUI()).WillByDefault(Return(true));
    ON_CALL(tab_, ShowModalUI()).WillByDefault([this] {
      return std::make_unique<ModalUI>(&modal_ui_);
    });
    ON_CALL(tab_, RegisterWillDetach(testing::_))
        .WillByDefault([this](tabs::TabInterface::WillDetach callback) {
          will_detach_ = std::move(callback);
          return base::CallbackListSubscription();
        });
  }

  void TearDown() override {
    web_contents()->RemoveUserData(
        tabs::TabLookupFromWebContents::UserDataKey());
    ChromeRenderViewHostTestHarness::TearDown();
  }

  base::WeakPtr<javascript_dialogs::TabModalDialogView> Show(
      content::JavaScriptDialogType type,
      const std::u16string& default_prompt_text = std::u16string()) {
    return CreateJavaScriptDialog(
        base::BindOnce(
            [](content::JavaScriptDialogManager::DialogClosedCallback,
               base::OnceClosure)
                -> base::WeakPtr<javascript_dialogs::TabModalDialogView> {
              ADD_FAILURE() << "a Tangent tab must never get the stock dialog";
              return nullptr;
            }),
        web_contents(), u"a.test says", type, u"Sure?", default_prompt_text,
        base::BindOnce(
            [](Outcome* outcome, bool success, const std::u16string& input) {
              ++outcome->calls;
              outcome->success = success;
              outcome->input = input;
            },
            &outcome_),
        base::BindOnce([](Outcome* outcome) { ++outcome->force_closed; },
                       &outcome_));
  }

  tabs::MockTabInterface tab_;
  tabs::TabInterface::WillDetach will_detach_;
  int modal_ui_ = 0;
  Outcome outcome_;
};

// The words, the sheet and each button's answer need a window's GPUI
// chrome, so the browser test covers them
// (JavaScriptDialogsAreNativeSheetsThatAnswerThePage); these cover the
// dialog's life against TabModalDialogManager.

TEST_F(TangentJavaScriptDialogTest, ItHoldsTheTabUntilClosedWithoutAnAnswer) {
  auto dialog = Show(content::JAVASCRIPT_DIALOG_TYPE_PROMPT, u"Ada");
  ASSERT_TRUE(dialog);
  EXPECT_EQ(modal_ui_, 1);
  EXPECT_EQ(dialog->GetUserInput(), u"Ada");
  // TabModalDialogManager closes it without an answer: on navigation, a
  // newer dialog, or when its contents go. Its pending ask goes with it.
  dialog->CloseDialogWithoutCallback();
  EXPECT_FALSE(dialog);
  EXPECT_EQ(modal_ui_, 0);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(outcome_.calls, 0);
  EXPECT_EQ(outcome_.force_closed, 0);
}

// As the stock dialog's window closes with its tab: the manager hears it
// through the force-closed callback while the contents are still whole.
TEST_F(TangentJavaScriptDialogTest, ItsTabBeingDeletedClosesItThroughTheManager) {
  auto dialog = Show(content::JAVASCRIPT_DIALOG_TYPE_ALERT);
  ASSERT_TRUE(will_detach_) << "the dialog must hear its tab go";
  // A tab moving to another host keeps its dialog.
  will_detach_.Run(&tab_,
                   tabs::TabInterface::DetachReason::kInsertIntoOtherWindow);
  EXPECT_TRUE(dialog);
  EXPECT_EQ(outcome_.force_closed, 0);

  will_detach_.Run(&tab_, tabs::TabInterface::DetachReason::kDelete);
  EXPECT_FALSE(dialog);
  EXPECT_EQ(outcome_.force_closed, 1);
  EXPECT_EQ(outcome_.calls, 0) << "the manager answers the page, not the dialog";
  EXPECT_EQ(modal_ui_, 0);
}

// It asks from the next task, never inside the manager's CreateNewDialog.
// With no window to ask in, the page goes on as after Chromium's own tab
// switch: an alert as read, a confirm or prompt as cancelled.
TEST_F(TangentJavaScriptDialogTest, NoWindowToAskInReadsAnAlertAndCancelsTheRest) {
  for (auto [type, success] :
       {std::pair{content::JAVASCRIPT_DIALOG_TYPE_ALERT, true},
        std::pair{content::JAVASCRIPT_DIALOG_TYPE_CONFIRM, false},
        std::pair{content::JAVASCRIPT_DIALOG_TYPE_PROMPT, false}}) {
    outcome_ = Outcome();
    auto dialog = Show(type, u"Ada");
    EXPECT_TRUE(dialog);
    EXPECT_EQ(outcome_.calls, 0);
    base::RunLoop().RunUntilIdle();
    EXPECT_FALSE(dialog);
    EXPECT_EQ(outcome_.calls, 1);
    EXPECT_EQ(outcome_.success, success);
    EXPECT_TRUE(outcome_.input.empty());
    EXPECT_EQ(outcome_.force_closed, 0);
    EXPECT_EQ(modal_ui_, 0);
  }
}

}  // namespace
}  // namespace tangent::surfaces
