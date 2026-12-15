// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_FIND_BAR_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_FIND_BAR_H_

#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "chrome/browser/ui/find_bar/find_bar.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/gfx/range/range.h"

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// Tangent's FindBar: what TangentBrowserView::CreateFindBar returns in place
// of the stock FindBarHost widget. FindBarController (one per Browser) keeps
// every decision, exactly as it does for the stock bar: when the session
// starts and ends, prepopulation from the selection and the global find
// pasteboard, which tab it follows. This class is only the bar's state as the
// controller sets it, published as a FindFacts surface of the tab being
// searched while the bar is shown, and the stock FindBarView's handlers for
// what the user does in the card.
class TangentFindBar : public FindBar,
                       public FindBarTesting,
                       public SurfaceClient {
 public:
  TangentFindBar();
  TangentFindBar(const TangentFindBar&) = delete;
  TangentFindBar& operator=(const TangentFindBar&) = delete;
  ~TangentFindBar() override;

  // FindBar:
  FindBarController* GetFindBarController() const override;
  void SetFindBarController(FindBarController* find_bar_controller) override;
  void Show(bool animate, bool focus) override;
  void Hide(bool animate) override;
  void SetFocusAndSelection() override;
  void ClearResults(
      const find_in_page::FindNotificationDetails& results) override;
  void StopAnimation() override;
  void MoveWindowIfNecessary() override;
  void SetFindTextAndSelectedRange(const std::u16string& find_text,
                                   const gfx::Range& selected_range) override;
  std::u16string_view GetFindText() const override;
  gfx::Range GetSelectedRange() const override;
  bool IsMatchCase() const override { return match_case_; }
  void SetMatchCase(bool match_case) override { match_case_ = match_case; }
  void UpdateUIForFindResult(const find_in_page::FindNotificationDetails& result,
                             const std::u16string& find_text) override;
  void AudibleAlert() override;
  bool IsFindBarVisible() const override;
  void RestoreSavedFocus() override;
  bool HasGlobalFindPasteboard() const override;
  void UpdateFindBarForChangedWebContents() override;
  bool CanPopulateFromSelectedText() override;
  const FindBarTesting* GetFindBarTesting() const override;
  bool HasFocus() const override;
  void CloseOverlappingBubbles() override;
  views::Widget* GetHostWidget() override;

  // FindBarTesting:
  bool GetFindBarWindowInfo(gfx::Point* position,
                            bool* fully_visible) const override;
  std::u16string_view GetFindSelectedText() const override;
  std::u16string_view GetMatchCountText() const override;
  int GetContentsWidth() const override;
  size_t GetAudibleAlertCount() const override;

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override;

 private:
  content::WebContents* SearchedContents() const;
  FindFacts Facts() const;
  // Brings the surface in line with the bar: registered on the searched tab
  // while shown, re-homed when the controller follows another tab, gone when
  // hidden. A surface registered now counts focus requests from
  // `focus_base`: the request count before the call that showed it.
  void Publish(uint64_t focus_base);
  void Publish() { Publish(focus_requests_); }

  raw_ptr<FindBarController> controller_ = nullptr;
  bool visible_ = false;
  bool match_case_ = false;
  // The find field, as the controller and the user last set it.
  std::u16string text_;
  gfx::Range selected_range_;
  uint64_t text_serial_ = 0;
  // Every focus request Chromium made, and the count when the current
  // surface registered: its FindFacts::focus_serial is the difference, so a
  // card re-homed to a tab without being asked for focus does not take it.
  uint64_t focus_requests_ = 0;
  uint64_t focus_base_ = 0;
  int match_count_ = -1;
  int active_ordinal_ = -1;
  bool final_update_ = false;
  size_t audible_alerts_ = 0;

  // The tab the surface is registered on, while it is.
  base::WeakPtr<content::WebContents> surface_contents_;
  ScopedSurface surface_;
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_FIND_BAR_H_
