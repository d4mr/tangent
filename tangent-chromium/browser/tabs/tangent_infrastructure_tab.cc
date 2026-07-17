// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_infrastructure_tab.h"

#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"

namespace tangent {

namespace {

// Owned and automatically destroyed by the WebContents, so the flag can never
// outlive the tab.
class TangentInfrastructureContents
    : public content::WebContentsUserData<TangentInfrastructureContents> {
 public:
  ~TangentInfrastructureContents() override = default;

 private:
  explicit TangentInfrastructureContents(content::WebContents* contents)
      : WebContentsUserData(*contents) {}

  friend WebContentsUserData;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentInfrastructureContents);

}  // namespace

void MarkInfrastructureTab(content::WebContents* contents) {
  if (contents) {
    TangentInfrastructureContents::CreateForWebContents(contents);
  }
}

bool IsInfrastructureTab(content::WebContents* contents) {
  return contents &&
         TangentInfrastructureContents::FromWebContents(contents) != nullptr;
}

}  // namespace tangent
