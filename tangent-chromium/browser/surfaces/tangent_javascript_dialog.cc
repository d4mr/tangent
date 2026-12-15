// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_javascript_dialog.h"

#include <memory>
#include <string>
#include <utility>

#include "base/callback_list.h"
#include "base/functional/bind.h"
#include "base/memory/raw_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/ui/unload_controller.h"
#include "components/javascript_dialogs/app_modal_dialog_manager.h"
#include "components/javascript_dialogs/tab_modal_dialog_view.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/weak_document_ptr.h"
#include "content/public/browser/web_contents.h"
#include "extensions/buildflags/buildflags.h"
#include "tangent/browser/surfaces/tangent_window_confirm.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

#if BUILDFLAG(ENABLE_EXTENSIONS)
#include "extensions/browser/app_window/app_window_registry.h"
#endif

namespace tangent::surfaces {

namespace {

GpuiConfirm KindOf(content::JavaScriptDialogType type) {
  switch (type) {
    case content::JAVASCRIPT_DIALOG_TYPE_ALERT:
      return GpuiConfirm::kPageAlert;
    case content::JAVASCRIPT_DIALOG_TYPE_CONFIRM:
      return GpuiConfirm::kPageConfirm;
    case content::JAVASCRIPT_DIALOG_TYPE_PROMPT:
      return GpuiConfirm::kPagePrompt;
  }
  NOTREACHED();
}

// Owns itself, as the stock view's widget owns it: it is deleted when it
// answers, when TabModalDialogManager closes it without an answer, or when
// its tab is deleted. The last is the stock widget's window closing with its
// tab: the force-closed callback tells the manager while the contents are
// still whole. Left to ~TabModalDialogManager, the manager would log the
// dismissal against contents already destroyed.
class TangentJavaScriptDialog : public javascript_dialogs::TabModalDialogView {
 public:
  TangentJavaScriptDialog(
      content::WebContents* parent_web_contents,
      const std::u16string& title,
      content::JavaScriptDialogType dialog_type,
      const std::u16string& message_text,
      const std::u16string& default_prompt_text,
      content::JavaScriptDialogManager::DialogClosedCallback dialog_callback,
      base::OnceClosure dialog_force_closed_callback)
      : contents_(parent_web_contents),
        type_(dialog_type),
        default_prompt_text_(default_prompt_text),
        dialog_callback_(std::move(dialog_callback)),
        dialog_force_closed_callback_(
            std::move(dialog_force_closed_callback)) {
    // As the stock view: TabModalDialogManager checked CanShowModalUI before
    // asking for a dialog, and while this one lives no other modal UI shows
    // on the tab.
    tabs::TabInterface* tab =
        tabs::TabInterface::GetFromContents(parent_web_contents);
    CHECK(tab && tab->CanShowModalUI());
    scoped_tab_modal_ui_ = tab->ShowModalUI();
    tab_will_detach_ = tab->RegisterWillDetach(base::BindRepeating(
        &TangentJavaScriptDialog::OnTabWillDetach, base::Unretained(this)));

    Question question{KindOf(type_),
                      {base::UTF16ToUTF8(title),
                       base::UTF16ToUTF8(message_text)}};
    if (type_ == content::JAVASCRIPT_DIALOG_TYPE_PROMPT) {
      question.words.push_back(base::UTF16ToUTF8(default_prompt_text));
    }
    // Asked from the next task: the manager is still taking this dialog, and
    // a question no window can ask answers at once.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentJavaScriptDialog::Ask,
                                  weak_factory_.GetWeakPtr(),
                                  std::move(question)));
  }

  TangentJavaScriptDialog(const TangentJavaScriptDialog&) = delete;
  TangentJavaScriptDialog& operator=(const TangentJavaScriptDialog&) = delete;

  ~TangentJavaScriptDialog() override = default;

  base::WeakPtr<TangentJavaScriptDialog> GetWeakPtr() {
    return weak_factory_.GetWeakPtr();
  }

  // javascript_dialogs::TabModalDialogView:
  void CloseDialogWithoutCallback() override {
    dialog_callback_.Reset();
    dialog_force_closed_callback_.Reset();
    delete this;
  }

  std::u16string GetUserInput() override {
    // The field is in a native alert that reports its text only with its
    // answer. A caller that needs it before (DevTools'
    // Page.handleJavaScriptDialog without promptText) gets what the field
    // started with.
    return default_prompt_text_;
  }

 private:
  // In Tangent's own alert on the window showing the tab (the one the user
  // was last in, which TabModalDialogManager required to be foremost).
  void Ask(Question question) {
    confirmation_.Ask(
        WindowConfirmation::WindowForPage(contents_),
        std::move(question),
        base::BindOnce(&TangentJavaScriptDialog::Answer,
                       base::Unretained(this)));
  }

  // A tab moving to another host keeps its dialog, as it keeps its page.
  void OnTabWillDetach(tabs::TabInterface* tab,
                       tabs::TabInterface::DetachReason reason) {
    if (reason != tabs::TabInterface::DetachReason::kDelete) {
      return;
    }
    // TabModalDialogManager::CloseDialog(kDialogClosed): it tells the page
    // and forgets this dialog without closing it back.
    dialog_callback_.Reset();
    base::OnceClosure force_closed = std::move(dialog_force_closed_callback_);
    if (force_closed) {
      std::move(force_closed).Run();
    }
    delete this;
  }

  // As the stock view's accept / cancel callbacks, never the force-close
  // callback. OK goes ahead (with a prompt's field); Cancel, or no window to
  // ask in, goes on as Chromium's own tab switch does: an alert as read, a
  // confirm or prompt as cancelled.
  void Answer(bool confirmed, bool, const std::string& text) {
    dialog_force_closed_callback_.Reset();
    // TabModalDialogManager::CloseDialog: tells the page and forgets this
    // dialog (it does not call CloseDialogWithoutCallback for a button).
    if (dialog_callback_) {
      std::move(dialog_callback_)
          .Run(confirmed || type_ == content::JAVASCRIPT_DIALOG_TYPE_ALERT,
               confirmed && type_ == content::JAVASCRIPT_DIALOG_TYPE_PROMPT
                   ? base::UTF8ToUTF16(text)
                   : std::u16string());
    }
    delete this;
  }

  const raw_ptr<content::WebContents> contents_;
  const content::JavaScriptDialogType type_;
  const std::u16string default_prompt_text_;
  content::JavaScriptDialogManager::DialogClosedCallback dialog_callback_;
  base::OnceClosure dialog_force_closed_callback_;
  std::unique_ptr<tabs::ScopedTabModalUI> scoped_tab_modal_ui_;
  base::CallbackListSubscription tab_will_detach_;
  // Destroying it withdraws the sheet: no answer outlives this.
  WindowConfirmation confirmation_;
  base::WeakPtrFactory<TangentJavaScriptDialog> weak_factory_{this};
};

BrowserWindowInterface* QuittingHost(content::WebContents* contents) {
  auto* tab = contents ? tabs::TabInterface::MaybeGetFromContents(contents)
                       : nullptr;
  auto* host = tab ? tab->GetBrowserWindowInterface() : nullptr;
  auto* unload = IsInternalBrowser(host) ? UnloadController::From(host) : nullptr;
  return unload && unload->is_running_shutdown_before_unload() ? host : nullptr;
}

void ShowQuitConfirmation(
    content::WeakDocumentPtr document,
    bool is_reload,
    content::JavaScriptDialogManager::DialogClosedCallback callback,
    bool presented) {
  auto* frame = document.AsRenderFrameHostIfValid();
  auto* contents =
      frame ? content::WebContents::FromRenderFrameHost(frame) : nullptr;
  if (!presented || !frame || !frame->IsActive() || !QuittingHost(contents) ||
      !TangentWorkspaceService::GetInstance()->IsTabDisplayedInAnyViewport(
          contents)) {
    // Never silently grant permission to discard changes on a failed move.
    std::move(callback).Run(false, std::u16string());
    return;
  }
  javascript_dialogs::AppModalDialogManager::GetInstance()->RunBeforeUnloadDialog(
      contents, frame, is_reload, std::move(callback));
}

}  // namespace

bool HandleQuitConfirmation(
    content::RenderFrameHost* frame,
    bool is_reload,
    content::JavaScriptDialogManager::DialogClosedCallback& callback) {
  auto* contents = content::WebContents::FromRenderFrameHost(frame);
  auto* host = QuittingHost(contents);
  if (!host) {
    return false;
  }
  TangentWorkspaceService::GetInstance()->PresentHiddenTabForBeforeUnload(
      host, contents,
      base::BindOnce(&ShowQuitConfirmation, frame->GetWeakDocumentPtr(),
                     is_reload, std::move(callback)));
  return true;
}

base::WeakPtr<javascript_dialogs::TabModalDialogView> CreateJavaScriptDialog(
    StockJavaScriptDialog stock,
    content::WebContents* parent_web_contents,
    const std::u16string& title,
    content::JavaScriptDialogType dialog_type,
    const std::u16string& message_text,
    const std::u16string& default_prompt_text,
    content::JavaScriptDialogManager::DialogClosedCallback dialog_callback,
    base::OnceClosure dialog_force_closed_callback) {
  CHECK(parent_web_contents);
#if BUILDFLAG(ENABLE_EXTENSIONS)
  if (extensions::AppWindowRegistry::Get(
          parent_web_contents->GetBrowserContext())
          ->GetAppWindowForWebContents(parent_web_contents)) {
    return std::move(stock).Run(std::move(dialog_callback),
                                std::move(dialog_force_closed_callback));
  }
#endif
  return (new TangentJavaScriptDialog(
              parent_web_contents, title, dialog_type, message_text,
              default_prompt_text, std::move(dialog_callback),
              std::move(dialog_force_closed_callback)))
      ->GetWeakPtr();
}

}  // namespace tangent::surfaces
