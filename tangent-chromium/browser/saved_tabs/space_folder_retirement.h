// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_
#define TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_

#include "base/location.h"

namespace tangent {

// Keep this file name stable. Chromium persists its hash with every removed
// descendant. Neither the build version nor this line identifies the action.
inline base::Location SpaceFolderRetirement() {
  return FROM_HERE;
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_
