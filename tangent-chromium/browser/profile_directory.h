// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PROFILE_DIRECTORY_H_
#define TANGENT_BROWSER_PROFILE_DIRECTORY_H_

#include <string>
#include <string_view>

#include "base/files/file_path.h"
#include "base/functional/callback_forward.h"
#include "base/types/expected.h"
#include "base/uuid.h"

class PrefService;
class Profile;
class ProfileManager;

namespace tangent {

inline bool IsProfileId(const base::FilePath& name) {
  return base::Uuid::ParseLowercase(name.value()).is_valid();
}

// Basenames. Only the initial choice is fixed for the life of the process.
base::FilePath InitialProfileDirectory();
base::FilePath LastUsedProfileDirectory(const PrefService& local_state);
bool ProfileDeletionPending(const base::FilePath& path);

// Both the profile sheet and sync target a visible profile by permanent ID.
void RenameProfile(ProfileManager* manager, const std::string& profile_key,
                   const std::string& raw_name);

enum class ProfileError { kInvalidInput, kDeletionPending, kLoadFailed };
using ProfileResult = base::expected<Profile*, ProfileError>;

// UI thread. Loads or creates at exactly this ID. An existing profile keeps
// its name. Retry kDeletionPending only after Chromium finishes cleanup.
void CreateProfileWithId(std::u16string name,
                         std::string_view id,
                         base::OnceCallback<void(ProfileResult)> callback);

// Chromium's managed creator peeks immediately before requesting creation.
base::FilePath PeekNextProfileDirectory();
base::FilePath TakeNextProfileDirectory();

}  // namespace tangent

#endif  // TANGENT_BROWSER_PROFILE_DIRECTORY_H_
