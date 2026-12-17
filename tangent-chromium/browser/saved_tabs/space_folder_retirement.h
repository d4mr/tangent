// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_
#define TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_

#include "base/hash/hash.h"
#include "base/location.h"
#include "components/sync/protocol/deletion_origin.pb.h"

namespace tangent {

// Keep this file name stable. Chromium persists its hash with every removed
// descendant. Neither the build version nor this line identifies the action.
inline base::Location SpaceFolderRetirement() {
  return FROM_HERE;
}

inline bool IsSpaceFolderRetirement(const sync_pb::DeletionOrigin& origin) {
  return origin.file_name_hash() ==
         base::PersistentHash(SpaceFolderRetirement().file_name());
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_SAVED_TABS_SPACE_FOLDER_RETIREMENT_H_
