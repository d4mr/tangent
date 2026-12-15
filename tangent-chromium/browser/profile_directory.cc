// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/profile_directory.h"

#include <utility>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/nuke_profile_directory_utils.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "tangent/browser/workspace/profile_key.h"

namespace tangent {
namespace {

base::FilePath NewId() {
  return base::FilePath::FromASCII(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
}

base::FilePath& Reservation() {
  static base::NoDestructor<base::FilePath> next;
  return *next;
}

base::FilePath ChooseInitialDirectory(const base::FilePath& last_used) {
  const auto root = base::PathService::CheckedGet(chrome::DIR_USER_DATA);
  // One nonrecursive scan at startup. A directory alone is sufficient evidence
  // after a crash, even if neither Preferences nor Local State was flushed.
  base::FileEnumerator dirs(root, false, base::FileEnumerator::DIRECTORIES);
  base::FilePath first;
  for (auto path = dirs.Next(); !path.empty(); path = dirs.Next()) {
    const auto name = path.BaseName();
    if (!IsProfileId(name) || base::IsLink(path) ||
        ProfileDeletionPending(path)) {
      continue;
    }
    if (name == last_used) {
      return name;
    }
    if (first.empty() || name < first) {
      first = name;
    }
  }
  return first.empty() ? NewId() : first;
}

struct StartupSelection {
  const base::FilePath preference =
      g_browser_process->local_state()->GetFilePath(prefs::kProfileLastUsed);
  const base::FilePath directory = ChooseInitialDirectory(preference);
};

const StartupSelection& Startup() {
  static const base::NoDestructor<StartupSelection> selection;
  return *selection;
}

}  // namespace

bool ProfileDeletionPending(const base::FilePath& path) {
  // Across restarts the in-memory mark is gone before the asynchronous
  // cleanup has finished. Chromium removes the pref when cleanup completes.
  return IsProfileDirectoryMarkedForDeletion(path) ||
         g_browser_process->local_state()
             ->GetList(prefs::kProfilesDeleted)
             .contains(path.BaseName().value());
}

base::FilePath InitialProfileDirectory() {
  return Startup().directory;
}

base::FilePath LastUsedProfileDirectory(const PrefService& local_state) {
  const auto name = local_state.GetFilePath(prefs::kProfileLastUsed);
  if (!IsProfileId(name) || name == Startup().preference) {
    return InitialProfileDirectory();
  }
  // A window may have activated a different profile since startup.
  return name;
}

base::FilePath PeekNextProfileDirectory() {
  if (Reservation().empty()) {
    Reservation() = NewId();
  }
  return Reservation();
}

base::FilePath TakeNextProfileDirectory() {
  return Reservation().empty() ? NewId()
                               : std::exchange(Reservation(), base::FilePath());
}

void CreateProfileWithId(std::u16string name,
                         std::string_view id,
                         base::OnceCallback<void(ProfileResult)> callback) {
  auto key = workspace::DurableProfileKey::CreateExact(id);
  name = base::TrimWhitespace(name, base::TRIM_ALL);
  if (!key || name.empty() || name.size() > 256) {
    std::move(callback).Run(base::unexpected(ProfileError::kInvalidInput));
    return;
  }
  ProfileManager* manager = g_browser_process->profile_manager();
  const auto path = manager->user_data_dir().Append(key->basename().path());
  if (ProfileDeletionPending(path)) {
    std::move(callback).Run(base::unexpected(ProfileError::kDeletionPending));
    return;
  }

  // CreateProfileAsync joins an in-flight load at this path. Never use
  // CreateMultiProfileAsync here: it wipes its chosen directory first.
  manager->CreateProfileAsync(
      path,
      base::BindOnce(
          [](base::FilePath path, base::OnceCallback<void(ProfileResult)> done,
             Profile* profile) {
            if (ProfileDeletionPending(path)) {
              std::move(done).Run(
                  base::unexpected(ProfileError::kDeletionPending));
            } else if (!profile || !profile->IsRegularProfile() ||
                       profile->GetPath() != path) {
              std::move(done).Run(base::unexpected(ProfileError::kLoadFailed));
            } else {
              std::move(done).Run(profile);
            }
          },
          path, std::move(callback)),
      base::BindOnce(
          [](base::FilePath path, std::u16string name, Profile* created) {
            // Chromium reads this pref into ProfileAttributesStorage during
            // final initialization. Only the first caller joining a new load
            // may replace Chromium's auto-generated name.
            if (created && created->GetPath() == path &&
                created->IsNewProfile() && !ProfileDeletionPending(path) &&
                created->GetPrefs()->GetBoolean(prefs::kProfileUsingDefaultName) &&
                !g_browser_process->profile_manager()
                     ->GetProfileAttributesStorage()
                     .GetProfileAttributesWithPath(path)) {
              created->GetPrefs()->SetBoolean(prefs::kProfileUsingDefaultName,
                                              false);
              created->GetPrefs()->SetString(prefs::kProfileName,
                                             base::UTF16ToUTF8(name));
            }
          },
          path, std::move(name)));
}

}  // namespace tangent
