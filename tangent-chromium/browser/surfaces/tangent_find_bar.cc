// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_find_bar.h"

#include <algorithm>
#include <utility>

#include "base/strings/utf_string_conversions.h"
#include "build/build_config.h"
#include "chrome/browser/enterprise/data_protection/data_protection_clipboard_utils.h"
#include "chrome/browser/ui/find_bar/find_bar_controller.h"
#include "components/find_in_page/find_notification_details.h"
#include "components/find_in_page/find_tab_helper.h"
#include "components/find_in_page/find_types.h"
#include "content/public/browser/web_contents.h"
#include "ui/gfx/geometry/point.h"

namespace tangent::surfaces {

TangentFindBar::TangentFindBar() = default;
TangentFindBar::~TangentFindBar() = default;

FindBarController* TangentFindBar::GetFindBarController() const {
  return controller_;
}

void TangentFindBar::SetFindBarController(
    FindBarController* find_bar_controller) {
  controller_ = find_bar_controller;
}

void TangentFindBar::Show(bool animate, bool focus) {
  const uint64_t focus_base = focus_requests_;
  visible_ = true;
  if (focus) {
    ++focus_requests_;
  }
  Publish(focus_base);
}

void TangentFindBar::Hide(bool animate) {
  visible_ = false;
  Publish();
}

void TangentFindBar::SetFocusAndSelection() {
  const uint64_t focus_base = focus_requests_;
  ++focus_requests_;
  Publish(focus_base);
}

void TangentFindBar::ClearResults(
    const find_in_page::FindNotificationDetails& results) {
  // FindBarHost::ClearResults.
  UpdateUIForFindResult(results, std::u16string());
}

void TangentFindBar::StopAnimation() {}

void TangentFindBar::MoveWindowIfNecessary() {}

void TangentFindBar::SetFindTextAndSelectedRange(
    const std::u16string& find_text,
    const gfx::Range& selected_range) {
  text_ = find_text;
  selected_range_ = selected_range;
  ++text_serial_;
  Publish();
}

std::u16string_view TangentFindBar::GetFindText() const {
  return text_;
}

gfx::Range TangentFindBar::GetSelectedRange() const {
  return selected_range_;
}

void TangentFindBar::UpdateUIForFindResult(
    const find_in_page::FindNotificationDetails& result,
    const std::u16string& find_text) {
  // FindBarView::UpdateForResult: take Chromium's text unless that would
  // empty the field of a bar with a global find pasteboard (which keeps its
  // text after a result is cleared).
  if (text_ != find_text &&
      (!HasGlobalFindPasteboard() || !find_text.empty())) {
    text_ = find_text;
    selected_range_ = gfx::Range(0, text_.size());
    ++text_serial_;
  }
  const bool have_valid_range = result.number_of_matches() != -1 &&
                                result.active_match_ordinal() != -1;
  if (find_text.empty() || !have_valid_range) {
    match_count_ = -1;
    active_ordinal_ = -1;
    final_update_ = false;
  } else {
    match_count_ = result.number_of_matches();
    active_ordinal_ = result.active_match_ordinal();
    final_update_ = result.final_update();
  }
  Publish();
}

void TangentFindBar::AudibleAlert() {
  // FindBarHost alerts audibly only on Windows; it counts for tests.
  ++audible_alerts_;
}

bool TangentFindBar::IsFindBarVisible() const {
  return visible_;
}

void TangentFindBar::RestoreSavedFocus() {
  // FindBarHost with no tracked external view: back to the page. The card
  // going away (Hide) already released the GPUI keyboard claim.
  if (content::WebContents* contents = SearchedContents()) {
    contents->Focus();
  }
}

bool TangentFindBar::HasGlobalFindPasteboard() const {
  // FindBarHost's answer: FindBarPlatformHelperMac shares the find text with
  // every app through the macOS find pasteboard.
#if BUILDFLAG(IS_MAC)
  return true;
#else
  return false;
#endif
}

void TangentFindBar::UpdateFindBarForChangedWebContents() {
  Publish();
}

bool TangentFindBar::CanPopulateFromSelectedText() {
  // FindBarHost's answer.
  content::WebContents* contents = SearchedContents();
  return !contents ||
         enterprise_data_protection::CanPopulateFindBarFromSelection(contents);
}

const FindBarTesting* TangentFindBar::GetFindBarTesting() const {
  return this;
}

bool TangentFindBar::HasFocus() const {
  // Focus lives in GPUI's field, which Chromium cannot see. False sends focus
  // back to the page on a tab switch (FindBarController::
  // HandleActiveTabChanged); Cmd+F focuses the field again.
  return false;
}

void TangentFindBar::CloseOverlappingBubbles() {
  // The card is drawn by GPUI in the page's corner; no stock bubble shares
  // that corner.
}

views::Widget* TangentFindBar::GetHostWidget() {
  return nullptr;
}

bool TangentFindBar::GetFindBarWindowInfo(gfx::Point* position,
                                          bool* fully_visible) const {
  if (position) {
    *position = gfx::Point();
  }
  if (fully_visible) {
    *fully_visible = visible_;
  }
  return visible_;
}

std::u16string_view TangentFindBar::GetFindSelectedText() const {
  // The selection is GPUI's; Chromium only knows the range it last set.
  return std::u16string_view(text_).substr(
      std::min(selected_range_.GetMin(), text_.size()),
      selected_range_.length());
}

std::u16string_view TangentFindBar::GetMatchCountText() const {
  // Rust writes the count; Chromium has no text for it.
  return std::u16string_view();
}

int TangentFindBar::GetContentsWidth() const {
  return 0;
}

size_t TangentFindBar::GetAudibleAlertCount() const {
  return audible_alerts_;
}

bool TangentFindBar::OnSurfaceAction(const SurfaceAnswer& answer) {
  content::WebContents* contents = SearchedContents();
  if (!controller_ || !visible_ || !contents) {
    return false;
  }
  find_in_page::FindTabHelper* find_tab_helper =
      find_in_page::FindTabHelper::FromWebContents(contents);
  switch (answer.action) {
    case SurfaceAction::kFind:
      if (!answer.query) {
        return false;
      }
      // FindBarView::Find: the user's text, searched at once (even though
      // older searches may still run). Not a text_serial change: the field
      // already shows it.
      text_ = answer.query->text;
      selected_range_ = gfx::Range(text_.size());
      controller_->OnUserChangedFindText(text_);
      // Published at once, so the facts never still hold the text the bar
      // had before (on a Mac, the find pasteboard's when the bar opened).
      Publish();
      find_tab_helper->StartFinding(text_, /*forward_direction=*/true,
                                    /*case_sensitive=*/false,
                                    /*find_match=*/true);
      return true;
    case SurfaceAction::kFindNext:
    case SurfaceAction::kFindPrevious:
      // FindBarView::FindNext and Return / Shift+Return in the field.
      if (text_.empty()) {
        return false;
      }
      find_tab_helper->StartFinding(
          text_,
          /*forward_direction=*/answer.action == SurfaceAction::kFindNext,
          /*case_sensitive=*/false, /*find_match=*/true);
      return true;
    case SurfaceAction::kDismiss:
      // FindBarView's close button and Escape (FindBarHost::
      // AcceleratorPressed). Hides the bar, which ends this surface.
      controller_->EndFindSession(find_in_page::SelectionAction::kKeep,
                                  find_in_page::ResultAction::kKeep);
      return true;
    case SurfaceAction::kAllow:
    case SurfaceAction::kAllowOnce:
    case SurfaceAction::kDeny:
    case SurfaceAction::kChoose:
    case SurfaceAction::kRescan:
    case SurfaceAction::kOpenSettings:
    case SurfaceAction::kSignIn:
    case SurfaceAction::kFollowLink:
    case SurfaceAction::kOpen:
    case SurfaceAction::kClose:
    case SurfaceAction::kDone:
      return false;
  }
  return false;
}

content::WebContents* TangentFindBar::SearchedContents() const {
  return controller_ ? controller_->web_contents() : nullptr;
}

FindFacts TangentFindBar::Facts() const {
  FindFacts facts;
  facts.text = base::UTF16ToUTF8(text_);
  facts.text_serial = text_serial_;
  facts.focus_serial = focus_requests_ - focus_base_;
  facts.match_count = match_count_;
  facts.active_ordinal = active_ordinal_;
  facts.final_update = final_update_;
  return facts;
}

void TangentFindBar::Publish(uint64_t focus_base) {
  content::WebContents* const target = visible_ ? SearchedContents() : nullptr;
  if (target != surface_contents_.get() || !surface_.is_registered()) {
    surface_ = ScopedSurface();
    surface_contents_.reset();
    if (target) {
      surface_contents_ = target->GetWeakPtr();
      focus_base_ = focus_base;
      surface_ = TangentTabSurfaces::Register(target, this, Facts());
    }
    return;
  }
  surface_.Update(Facts());
}

}  // namespace tangent::surfaces
