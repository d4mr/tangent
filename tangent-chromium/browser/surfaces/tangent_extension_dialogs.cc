// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_extension_dialogs.h"

#include <utility>

#include "base/functional/bind.h"
#include "content/public/browser/web_contents.h"
#include "extensions/common/extension.h"
#include "tangent/browser/surfaces/tangent_window_confirm.h"

namespace tangent::surfaces {

namespace {

class TangentExtensionUninstallDialog
    : public extensions::ExtensionUninstallDialog {
 public:
  TangentExtensionUninstallDialog(Profile* profile,
                                  gfx::NativeWindow parent,
                                  Delegate* delegate)
      : ExtensionUninstallDialog(profile, parent, delegate) {}

 private:
  // extensions::ExtensionUninstallDialog:
  void Show() override {
    const extensions::Extension* by = triggering_extension();
    confirmation_.Ask(
        WindowConfirmation::WindowToAskIn(parent()),
        {GpuiConfirm::kRemoveExtension,
         {extension()->name(), by ? by->name() : std::string()},
         0,
         ShouldShowCheckbox() ? kGpuiConfirmFlagReport : 0},
        base::BindOnce(&TangentExtensionUninstallDialog::Answer,
                       base::Unretained(this)));
  }

  // The extension went while its sheet was up.
  void Close() override {
    if (confirmation_.asking()) {
      confirmation_.Withdraw();
      OnDialogClosed(CLOSE_ACTION_CANCELED);  // May delete this.
    }
  }

  void Answer(bool remove, bool report_abuse, const std::string&) {
    // May delete this.
    OnDialogClosed(!remove ? CLOSE_ACTION_CANCELED
                   : report_abuse && ShouldShowCheckbox()
                       ? CLOSE_ACTION_UNINSTALL_AND_CHECKBOX_CHECKED
                       : CLOSE_ACTION_UNINSTALL);
  }

  // Its answer never outlives the dialog: destroying it withdraws the sheet.
  WindowConfirmation confirmation_;
};

}  // namespace

std::unique_ptr<extensions::ExtensionUninstallDialog>
CreateExtensionUninstallDialog(
    Profile* profile,
    gfx::NativeWindow parent,
    extensions::ExtensionUninstallDialog::Delegate* delegate) {
  return std::make_unique<TangentExtensionUninstallDialog>(profile, parent,
                                                           delegate);
}

void ConfirmReloadForExtensions(content::WebContents* contents,
                                std::vector<std::string> names,
                                base::OnceClosure reload) {
  WindowConfirmation::AskOnce(
      WindowConfirmation::WindowToAskIn(contents->GetTopLevelNativeWindow()),
      {GpuiConfirm::kReloadForExtensions, std::move(names)},
      base::BindOnce(
          [](base::OnceClosure reload, bool confirmed, bool,
             const std::string&) {
            if (confirmed) {
              std::move(reload).Run();
            }
          },
          std::move(reload)));
}

}  // namespace tangent::surfaces
