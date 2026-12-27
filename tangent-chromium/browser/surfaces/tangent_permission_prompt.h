// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_PERMISSION_PROMPT_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_PERMISSION_PROMPT_H_

#include <memory>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/permissions/permission_prompt.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// The wire kind Tangent draws for a Chromium request type: the prompt's
// icon and copy, and the site menu's row glyph.
PermissionKind PermissionKindOf(permissions::RequestType type);

// Tangent's permission prompt: Chromium's PermissionRequestManager keeps
// every decision (batching, embargo, quiet-UI selection, one-time grants);
// this adapter only publishes the batch as a surface fact and maps the user's
// answer back onto the delegate. Reached through the single seam
// ChromePermissionsClient::CreatePrompt (the Chromium patch), which every desktop
// prompt variant (bubble, chip, quiet chip, exclusive access) funnels through.
//
// Owned by PermissionRequestManager; owns its ScopedSurface, so the surface
// disappears exactly when Chromium destroys the prompt.
class TangentPermissionPrompt : public permissions::PermissionPrompt,
                                public SurfaceClient {
 public:
  static std::unique_ptr<permissions::PermissionPrompt> Create(
      content::WebContents* web_contents,
      Delegate* delegate);

  TangentPermissionPrompt(const TangentPermissionPrompt&) = delete;
  TangentPermissionPrompt& operator=(const TangentPermissionPrompt&) = delete;
  ~TangentPermissionPrompt() override;

  // permissions::PermissionPrompt:
  bool UpdateAnchor() override;
  TabSwitchingBehavior GetTabSwitchingBehavior() override;
  permissions::PermissionPromptDisposition GetPromptDisposition()
      const override;
  bool IsAskPrompt() const override;
  std::optional<gfx::Rect> GetViewBoundsInScreen() const override;
  std::vector<permissions::ElementAnchoredBubbleVariant> GetPromptVariants()
      const override;
  std::optional<permissions::feature_params::PermissionElementPromptPosition>
  GetPromptPosition() const override;

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override;

 private:
  TangentPermissionPrompt(content::WebContents* web_contents,
                          Delegate* delegate);

  // Derives the surface facts from the delegate's current batch.
  PermissionPromptFacts BuildFacts() const;
  InfoBarFacts BuildEmbeddedNoticeFacts() const;

  bool AnyRequestDecisionFinalized() const;
  void PromptForOsPermission();
  void OnRequestSystemPermissionResponse();
  void OpenSystemSettingsOrAdvance();

  raw_ptr<content::WebContents> web_contents_;
  raw_ptr<Delegate> delegate_;
  ScopedSurface surface_;
  base::WeakPtrFactory<TangentPermissionPrompt> weak_factory_{this};
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_PERMISSION_PROMPT_H_
