// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_DATA_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_DATA_MAC_H_

#include <string_view>

#include "base/memory/weak_ptr.h"

namespace tangent {
class TangentBrowserView;
void PresentSavedData(base::WeakPtr<TangentBrowserView> owner,
                      std::string_view category);
}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SAVED_DATA_MAC_H_
