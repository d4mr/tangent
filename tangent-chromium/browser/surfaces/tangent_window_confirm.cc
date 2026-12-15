// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_window_confirm.h"

#include <map>
#include <memory>
#include <utility>

#include "base/functional/bind.h"
#include "base/no_destructor.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "ui/views/view_utils.h"

namespace tangent::surfaces {

namespace {

// The questions whose sheet is up, by the id their answer carries.
std::map<uint32_t, WindowConfirmation*>& Asking() {
  static base::NoDestructor<std::map<uint32_t, WindowConfirmation*>> asking;
  return *asking;
}

bool Shows(TangentBrowserView* view) {
  return view && view->gpui_handle() && !IsInternalBrowser(view->browser());
}

}  // namespace

WindowConfirmation::WindowConfirmation() = default;

WindowConfirmation::~WindowConfirmation() {
  Withdraw();
}

void WindowConfirmation::Ask(TangentBrowserView* view,
                             Question question,
                             Answer answer) {
  static uint32_t last_id = 0;
  Withdraw();
  answer_ = std::move(answer);
  if (Shows(view)) {
    id_ = ++last_id;
    Asking()[id_] = this;
    window_.Observe(view->GetWidget());
    if (ConfirmGpuiMac(view->gpui_handle(), id_, question.kind, question.words,
                       question.count, question.flags)) {
      return;
    }
  }
  Finish(false, false, {});  // May delete this.
}

// static
void WindowConfirmation::AskOnce(TangentBrowserView* view,
                                 Question question,
                                 Answer answer) {
  auto owned = std::make_unique<WindowConfirmation>();
  WindowConfirmation* confirmation = owned.get();
  // The answer owns it: answering frees it.
  confirmation->Ask(
      view, std::move(question),
      base::BindOnce(
          [](std::unique_ptr<WindowConfirmation>, Answer answer,
             bool confirmed,
             bool checked, const std::string& text) {
            std::move(answer).Run(confirmed, checked, text);
          },
          std::move(owned), std::move(answer)));
}

void WindowConfirmation::Withdraw() {
  if (const uint32_t id = id_) {
    Forget();
    answer_.Reset();
    WithdrawConfirmGpuiMac(id);
  }
}

// static
void WindowConfirmation::Answered(uint32_t id,
                                  bool confirmed,
                                  bool checked,
                                  const std::string& text) {
  auto it = Asking().find(id);
  if (it != Asking().end()) {
    it->second->Finish(confirmed, checked, text);
  }
}

// static
TangentBrowserView* WindowConfirmation::WindowForPage(
    content::WebContents* page) {
  if (!page || page->IsBeingDestroyed()) {
    return nullptr;
  }
  const auto context = DisplayContextRegistry::GetInstance()->ForContents(page);
  if (context.contents == page && context.viewport_browser) {
    auto* view = TangentBrowserView::ForBrowser(context.viewport_browser);
    return Shows(view) ? view : nullptr;
  }
  // A Peek or standalone popup has no ordinary display claim. Its native
  // window is a candidate only if it independently names this exact page.
  auto parent = page->GetTopLevelNativeWindow();
  auto* view = parent ? views::AsViewClass<TangentBrowserView>(
                            BrowserView::GetBrowserViewForNativeWindow(parent))
                      : nullptr;
  return Shows(view) && view->EffectivePageWebContents() == page ? view
                                                                 : nullptr;
}

// static
TangentBrowserView* WindowConfirmation::WindowToAskIn(
    gfx::NativeWindow parent) {
  if (parent) {
    auto* view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForNativeWindow(parent));
    if (Shows(view)) {
      return view;
    }
  }
  TangentBrowserView* last = nullptr;
  ForEachCurrentBrowserWindowInterfaceOrderedByActivation(
      [&](BrowserWindowInterface* browser) {
        TangentBrowserView* view = TangentBrowserView::ForBrowser(browser);
        last = Shows(view) ? view : nullptr;
        return !last;
      });
  return last;
}

void WindowConfirmation::Finish(bool confirmed,
                                bool checked,
                                const std::string& text) {
  Forget();
  // The answer may own this: run it from the stack.
  Answer answer = std::move(answer_);
  if (answer) {
    std::move(answer).Run(confirmed, checked, text);
  }
}

void WindowConfirmation::Forget() {
  Asking().erase(id_);
  id_ = 0;
  window_.Reset();
}

void WindowConfirmation::OnWidgetDestroying(views::Widget* widget) {
  const uint32_t id = id_;
  Forget();
  WithdrawConfirmGpuiMac(id);
  Finish(false, false, {});  // May delete this.
}

}  // namespace tangent::surfaces
