// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tab_in_use.h"

#include <utility>
#include <vector>

#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/tab_contents/form_interaction_tab_helper.h"
#include "components/download/public/common/download_item.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/download_item_utils.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_tab_capture.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent {

bool IsTabInUse(content::WebContents* contents) {
  TangentWorkspaceService& workspace = *TangentWorkspaceService::GetInstance();
  if (contents->IsBeingDestroyed() ||
      workspace.IsTabDisplayedInAnyViewport(contents) ||
      TangentContentEngine::IsAudible(contents) ||
      contents->IsCurrentlyAudible() || surfaces::TabCaptureFlags(contents) ||
      contents->HasPictureInPictureVideo() ||
      contents->HasPictureInPictureDocument() ||
      contents->NeedToFireBeforeUnload() ||
      content::DevToolsAgentHost::IsDebuggerAttached(contents)) {
    return true;
  }
  tabs::TabInterface* const tab =
      tabs::TabInterface::MaybeGetFromContents(contents);
  const FormInteractionTabHelper* const forms =
      tab ? FormInteractionTabHelper::From(tab) : nullptr;
  if (forms && forms->had_form_interaction()) {
    return true;
  }
  const base::Uuid* const id = TangentTabId::Get(contents);
  return id &&
         workspace.state().FindPeek(workspace::ProfileScopedAnchor{
             workspace::ProfileKey(ProfileRuntimeKey(
                 Profile::FromBrowserContext(contents->GetBrowserContext()))),
             workspace::TabId(id->AsLowercaseString())});
}

base::flat_set<content::WebContents*> DownloadingPages(Profile* profile) {
  content::DownloadManager::DownloadVector downloads;
  profile->GetDownloadManager()->GetAllDownloads(&downloads);
  std::vector<content::WebContents*> pages;
  for (const download::DownloadItem* item : downloads) {
    if (item->GetState() == download::DownloadItem::IN_PROGRESS) {
      pages.push_back(content::DownloadItemUtils::GetOriginalWebContents(item));
    }
  }
  return base::flat_set<content::WebContents*>(std::move(pages));
}

}  // namespace tangent
