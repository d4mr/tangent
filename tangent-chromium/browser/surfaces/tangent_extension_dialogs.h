// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_DIALOGS_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_DIALOGS_H_

#include <memory>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "chrome/browser/extensions/extension_uninstall_dialog.h"
#include "ui/gfx/native_ui_types.h"

class Profile;

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// What ExtensionUninstallDialog::Create returns in Tangent (the Chromium patch):
// every uninstall confirmation (the extension menu's Remove, the Extensions
// page, chrome.management.uninstall / uninstallSelf with a confirmation)
// asks in Tangent's own alert (WindowConfirmation) on the window that asked,
// else the window the user was last in. Chromium keeps every decision: the
// answer reaches ExtensionUninstallDialog::OnDialogClosed as the stock
// dialog's does. With no window to ask in, the uninstall is cancelled.
std::unique_ptr<extensions::ExtensionUninstallDialog>
CreateExtensionUninstallDialog(
    Profile* profile,
    gfx::NativeWindow parent,
    extensions::ExtensionUninstallDialog::Delegate* delegate);

// What ReloadPageDialogController shows in Tangent (the Chromium patch): extensions
// `names` were granted `contents`' site on a click, and their blocked
// scripts run only after a reload. Asks in Tangent's own alert on the window
// showing `contents`; Reload runs `reload`.
void ConfirmReloadForExtensions(content::WebContents* contents,
                                std::vector<std::string> names,
                                base::OnceClosure reload);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_DIALOGS_H_
