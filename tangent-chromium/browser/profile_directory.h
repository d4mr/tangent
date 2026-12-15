// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PROFILE_DIRECTORY_H_
#define TANGENT_BROWSER_PROFILE_DIRECTORY_H_

#include "base/files/file_path.h"
#include "base/uuid.h"

class PrefService;

namespace tangent {

inline bool IsProfileId(const base::FilePath& name) {
  return base::Uuid::ParseLowercase(name.value()).is_valid();
}

// Basenames. Only the initial choice is fixed for the life of the process.
base::FilePath InitialProfileDirectory();
base::FilePath LastUsedProfileDirectory(const PrefService& local_state);
bool ProfileDeletionPending(const base::FilePath& path);

// Chromium's managed creator peeks immediately before requesting creation.
base::FilePath PeekNextProfileDirectory();
base::FilePath TakeNextProfileDirectory();

}  // namespace tangent

#endif  // TANGENT_BROWSER_PROFILE_DIRECTORY_H_
