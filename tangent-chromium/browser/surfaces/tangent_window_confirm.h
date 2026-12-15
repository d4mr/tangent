// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_WINDOW_CONFIRM_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_WINDOW_CONFIRM_H_

#include <cstdint>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/scoped_observation.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "ui/gfx/native_ui_types.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_observer.h"

namespace content {
class WebContents;
}

namespace tangent {
class TangentBrowserView;
}  // namespace tangent

namespace tangent::surfaces {

// A question Chromium asks the user in a window (remove an extension, reload
// for one, close with downloads running, a page's alert, confirm or prompt),
// as the facts GPUI words it from (tangent_gpui_window_confirm).
struct Question {
  GpuiConfirm kind;
  std::vector<std::string> words;
  uint32_t count = 0;
  uint32_t flags = 0;
};

// Asks one question at a time in Tangent's own alert, a native sheet GPUI
// presents on the window; Chromium's Views dialog for it is never built.
// `answer` runs once, with whether the user went ahead, whether the alert's
// checkbox was checked and what its field held (a prompt's): declined when no
// window could ask, or the window closed first. It never runs once the question
// is withdrawn or this is destroyed.
class WindowConfirmation : public views::WidgetObserver {
 public:
  using Answer = base::OnceCallback<
      void(bool confirmed, bool checked, const std::string& text)>;

  WindowConfirmation();
  WindowConfirmation(const WindowConfirmation&) = delete;
  WindowConfirmation& operator=(const WindowConfirmation&) = delete;
  ~WindowConfirmation() override;

  // Asks in `view` (null: nobody can, so declined). May run `answer`, and
  // so destroy this, before returning.
  void Ask(TangentBrowserView* view, Question question, Answer answer);

  // Asks with nobody to withdraw it but the window closing.
  static void AskOnce(TangentBrowserView* view,
                      Question question,
                      Answer answer);

  // Takes the sheet down unanswered.
  void Withdraw();

  bool asking() const { return id_ != 0; }

  // GPUI's confirm_answered for question `id`.
  static void Answered(uint32_t id,
                       bool confirmed,
                       bool checked,
                       const std::string& text);

  // Page questions may only be answered by their verified presenter.
  static TangentBrowserView* WindowForPage(content::WebContents* page);

  // Window-only questions may use the last window if the parent is gone.
  static TangentBrowserView* WindowToAskIn(gfx::NativeWindow parent);

 private:
  // Runs the answer; may destroy this.
  void Finish(bool confirmed, bool checked, const std::string& text);

  void Forget();

  // views::WidgetObserver: the window is closing; its sheet goes first.
  void OnWidgetDestroying(views::Widget* widget) override;

  // Non-zero while the sheet is up.
  uint32_t id_ = 0;
  Answer answer_;
  base::ScopedObservation<views::Widget, views::WidgetObserver> window_{this};
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_WINDOW_CONFIRM_H_
