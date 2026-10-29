// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_extension_install_prompt.h"

#include <string>
#include <utility>

#include "base/memory/ref_counted_memory.h"
#include "base/strings/string_split.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/extensions/extension_install_prompt_show_params.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "extensions/browser/install_prompt_permissions.h"
#include "extensions/common/extension.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "ui/gfx/image/image.h"

namespace tangent::surfaces {

namespace {

using PromptType = extensions::InstallPromptData::PromptType;
using Result = ExtensionInstallPrompt::Result;

// The prompt types whose whole interaction is "read, then accept or cancel".
bool CardCanStandIn(PromptType type) {
  switch (type) {
    case PromptType::INSTALL_PROMPT:
    case PromptType::RE_ENABLE_PROMPT:
    case PromptType::PERMISSIONS_PROMPT:
    case PromptType::EXTERNAL_INSTALL_PROMPT:
    case PromptType::REMOTE_INSTALL_PROMPT:
    case PromptType::REPAIR_PROMPT:
      return true;
    case PromptType::EXTENSION_REQUEST_PROMPT:          // needs justification
    case PromptType::EXTENSION_PENDING_REQUEST_PROMPT:  // enterprise flow
    case PromptType::EXTENSION_PARENT_APPROVAL_PROMPT:  // parent credentials
    case PromptType::UNSET_PROMPT_TYPE:
    case PromptType::NUM_PROMPT_TYPES:
      return false;
  }
  return false;
}

ExtensionInstallFacts BuildFacts(const extensions::InstallPromptData& prompt) {
  ExtensionInstallFacts facts;
  if (const extensions::Extension* extension = prompt.extension()) {
    facts.extension_name = extension->name();
  }
  facts.title = base::UTF16ToUTF8(prompt.GetDialogTitle());
  const extensions::InstallPromptPermissions permissions =
      prompt.GetPermissions();
  for (size_t i = 0; i < permissions.permissions.size(); ++i) {
    ExtensionInstallFacts::Permission permission;
    permission.message = base::UTF16ToUTF8(permissions.permissions[i]);
    if (i < permissions.details.size() && !permissions.details[i].empty()) {
      // Chromium joins detail lines with newlines.
      for (const std::u16string& line :
           base::SplitString(permissions.details[i], u"\n",
                             base::TRIM_WHITESPACE,
                             base::SPLIT_WANT_NONEMPTY)) {
        permission.details.push_back(base::UTF16ToUTF8(line));
      }
    }
    facts.permissions.push_back(std::move(permission));
  }
  facts.accept_label = base::UTF16ToUTF8(prompt.GetAcceptButtonLabel());
  facts.abort_label = base::UTF16ToUTF8(prompt.GetAbortButtonLabel());
  if (!prompt.icon().IsEmpty()) {
    if (scoped_refptr<base::RefCountedMemory> png =
            prompt.icon().As1xPNGBytes();
        png && png->size()) {
      facts.icon_png.assign(png->begin(), png->end());
    }
  }
  return facts;
}

// Self-owned, like the stock dialog it replaces: it lives until the prompt is
// answered or its tab goes away, and runs the DoneCallback exactly once
// either way.
class TangentExtensionInstallPrompt : public SurfaceClient,
                                      public content::WebContentsObserver {
 public:
  TangentExtensionInstallPrompt(
      content::WebContents* contents,
      std::unique_ptr<ExtensionInstallPromptShowParams> show_params,
      ExtensionInstallPrompt::DoneCallback done_callback,
      std::unique_ptr<extensions::InstallPromptData> prompt)
      : content::WebContentsObserver(contents),
        show_params_(std::move(show_params)),
        done_callback_(std::move(done_callback)),
        prompt_(std::move(prompt)) {
    prompt_->OnDialogOpened();
    surface_ = TangentTabSurfaces::Register(contents, this,
                                            BuildFacts(*prompt_));
  }

  TangentExtensionInstallPrompt(const TangentExtensionInstallPrompt&) = delete;
  TangentExtensionInstallPrompt& operator=(
      const TangentExtensionInstallPrompt&) = delete;

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    switch (answer.action) {
      case SurfaceAction::kAllow:
        if (prompt_->GetAcceptButtonLabel().empty()) {
          return false;  // This prompt offers no accept.
        }
        prompt_->OnDialogAccepted();
        // The stock dialog withholds host permissions unless its "grant"
        // checkbox is ticked, and the checkbox starts unticked: the same
        // default here.
        Finish(prompt_->ShouldWithheldPermissionsOnDialogAccept()
                   ? Result::ACCEPTED_WITH_WITHHELD_PERMISSIONS
                   : Result::ACCEPTED);
        return true;
      case SurfaceAction::kDeny:
      case SurfaceAction::kDismiss:
        prompt_->OnDialogCanceled();
        Finish(Result::USER_CANCELED);
        return true;
      case SurfaceAction::kAllowOnce:
      case SurfaceAction::kChoose:
      case SurfaceAction::kRescan:
      case SurfaceAction::kOpenSettings:
      case SurfaceAction::kSignIn:
      case SurfaceAction::kFollowLink:
      case SurfaceAction::kFind:
      case SurfaceAction::kFindNext:
      case SurfaceAction::kFindPrevious:
      case SurfaceAction::kOpen:
      case SurfaceAction::kClose:
      case SurfaceAction::kDone:
        return false;
    }
    return false;
  }

  // content::WebContentsObserver:
  void WebContentsDestroyed() override {
    // Unregister before the contents (and its TangentTabSurfaces) go.
    surface_ = ScopedSurface();
    Finish(Result::ABORTED);
  }

 private:
  ~TangentExtensionInstallPrompt() override = default;

  void Finish(Result result) {
    ExtensionInstallPrompt::DoneCallback done = std::move(done_callback_);
    delete this;  // Unregisters the surface.
    std::move(done).Run(ExtensionInstallPrompt::DoneCallbackPayload(result));
  }

  ScopedSurface surface_;
  std::unique_ptr<ExtensionInstallPromptShowParams> show_params_;
  ExtensionInstallPrompt::DoneCallback done_callback_;
  std::unique_ptr<extensions::InstallPromptData> prompt_;
};

}  // namespace

void ShowExtensionInstallPrompt(
    ExtensionInstallPrompt::ShowDialogCallback stock,
    std::unique_ptr<ExtensionInstallPromptShowParams> show_params,
    ExtensionInstallPrompt::DoneCallback done_callback,
    std::unique_ptr<extensions::InstallPromptData> prompt) {
  content::WebContents* contents = show_params->GetParentWebContents();
  if (!contents || !CardCanStandIn(prompt->type())) {
    stock.Run(std::move(show_params), std::move(done_callback),
              std::move(prompt));
    return;
  }
  new TangentExtensionInstallPrompt(contents, std::move(show_params),
                                    std::move(done_callback),
                                    std::move(prompt));
}

}  // namespace tangent::surfaces
