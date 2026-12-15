// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_INSTALL_PROMPT_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_INSTALL_PROMPT_H_

#include <memory>

#include "chrome/browser/extensions/extension_install_prompt.h"
#include "extensions/browser/install_prompt_data.h"

class ExtensionInstallPromptShowParams;
class ExtensionPostInstallDialogModel;

namespace tangent::surfaces {

// Chromium calls this once its installed watcher confirms the extension.
void ShowExtensionInstalled(content::WebContents* contents,
                            const ExtensionPostInstallDialogModel& model,
                            base::OnceClosure shortcuts);

// The ExtensionInstallPrompt::ShowDialogCallback Tangent installs as the
// default (the Chromium patch, at GetDefaultShowDialogCallback): every install,
// re-enable, permissions-increase, external and repair prompt is published as
// an owned surface on its parent tab. Chromium keeps every decision; the
// adapter maps the user's answer onto the prompt's DoneCallback exactly as the
// stock dialog does.
//
// `stock` shows Chromium's own dialog. It is used only where the card cannot
// stand in for it, and the surface audit reports it there: a prompt with no
// parent tab (it has nowhere to render), and prompts that need input the card
// does not collect (an enterprise request's justification, a parent's
// approval).
void ShowExtensionInstallPrompt(
    ExtensionInstallPrompt::ShowDialogCallback stock,
    std::unique_ptr<ExtensionInstallPromptShowParams> show_params,
    ExtensionInstallPrompt::DoneCallback done_callback,
    std::unique_ptr<extensions::InstallPromptData> prompt);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_INSTALL_PROMPT_H_
