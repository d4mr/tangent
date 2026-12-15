// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/profile_directory.h"

#include <utility>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/nuke_profile_directory_utils.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"

namespace tangent {
namespace {

base::FilePath NewId() {
  return base::FilePath::FromASCII(base::Uuid::GenerateRandomV4().AsLowercaseString());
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
    if (!IsProfileId(name) || base::IsLink(path) || ProfileDeletionPending(path)) {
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
         g_browser_process->local_state()->GetList(prefs::kProfilesDeleted)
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
  return Reservation().empty() ? NewId() : std::exchange(Reservation(), base::FilePath());
}

}  // namespace tangent
