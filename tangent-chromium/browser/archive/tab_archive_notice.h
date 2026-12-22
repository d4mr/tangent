// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_NOTICE_H_
#define TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_NOTICE_H_

#include "base/functional/callback.h"
#include "base/time/time.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace tangent {

// The one card that says tabs were archived, on the tab a person looks at. It
// is a page notice like any other (InfoBarFacts); this only holds its words
// and its two buttons, "Open Archive" and "Change Setting".
class TabArchiveNotice : public content::WebContentsUserData<TabArchiveNotice>,
                         public surfaces::SurfaceClient {
 public:
  TabArchiveNotice(const TabArchiveNotice&) = delete;
  TabArchiveNotice& operator=(const TabArchiveNotice&) = delete;
  ~TabArchiveNotice() override;

  // Shows it on `contents`, or updates it there. `answered` runs once, when a
  // button was pressed or the card or its tab was closed.
  static void Show(content::WebContents* contents,
                   int tabs,
                   base::TimeDelta limit,
                   base::OnceClosure answered);

  // surfaces::SurfaceClient:
  bool OnSurfaceAction(const surfaces::SurfaceAnswer& answer) override;

 private:
  friend class content::WebContentsUserData<TabArchiveNotice>;

  TabArchiveNotice(content::WebContents* contents,
                   surfaces::InfoBarFacts facts,
                   base::OnceClosure answered);

  base::OnceClosure answered_;
  surfaces::ScopedSurface surface_;

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_NOTICE_H_
