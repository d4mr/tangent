// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_JAVASCRIPT_DIALOG_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_JAVASCRIPT_DIALOG_H_

#include <string>

#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "content/public/browser/javascript_dialog_manager.h"

namespace content {
class WebContents;
}

namespace javascript_dialogs {
class TabModalDialogView;
}

namespace tangent::surfaces {

// The stock JavaScriptTabModalDialogViewViews, built by
// JavaScriptTabModalDialogManagerDelegateDesktop::CreateNewDialog's own body.
using StockJavaScriptDialog =
    base::OnceCallback<base::WeakPtr<javascript_dialogs::TabModalDialogView>(
        content::JavaScriptDialogManager::DialogClosedCallback,
        base::OnceClosure)>;

// A JavaScript alert / confirm / prompt as Tangent's own alert: a question
// on the window showing its tab (WindowConfirmation, the one path for system
// alerts).
// apply-wiring makes the desktop delegate's CreateNewDialog, the one factory
// TabModalDialogManager builds every tab-modal JavaScript dialog through,
// call this. TabModalDialogManager keeps every decision: whether the dialog
// may show at all (foremost tab, no other modal UI), its title, the elided
// message, when it closes (navigation, tab switch, a newer dialog) and what
// the page is told. Tangent asks with Chromium's words and answers with the
// user's choice; GPUI presents it as a native sheet.
//
// Chrome App windows keep the stock dialog.
base::WeakPtr<javascript_dialogs::TabModalDialogView> CreateJavaScriptDialog(
    StockJavaScriptDialog stock,
    content::WebContents* parent_web_contents,
    const std::u16string& title,
    content::JavaScriptDialogType dialog_type,
    const std::u16string& message_text,
    const std::u16string& default_prompt_text,
    content::JavaScriptDialogManager::DialogClosedCallback dialog_callback,
    base::OnceClosure dialog_force_closed_callback);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_JAVASCRIPT_DIALOG_H_
