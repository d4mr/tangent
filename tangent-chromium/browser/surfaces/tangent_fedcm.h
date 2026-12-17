// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_FEDCM_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_FEDCM_H_

#include "chrome/browser/ui/webid/account_selection_view.h"

namespace tabs {
class TabInterface;
}

namespace tangent::surfaces {
std::unique_ptr<AccountSelectionView> CreateFedCmAccountSelectionView(
    AccountSelectionView::Delegate* delegate,
    tabs::TabInterface* tab);
}

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_FEDCM_H_
