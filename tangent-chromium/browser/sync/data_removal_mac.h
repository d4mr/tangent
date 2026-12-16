// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SYNC_DATA_REMOVAL_MAC_H_
#define TANGENT_BROWSER_SYNC_DATA_REMOVAL_MAC_H_

#include <string>
#include <vector>

#include "base/files/file_path.h"

// Removes everything Tangent keeps on this Mac, when someone signs out of sync
// and chooses that. Being signed out from elsewhere never gets here.
//
// Only a new process can do it, before anything has read the data folder. Until
// then one small file in that folder is the only record that the person asked.
namespace tangent::data_removal {

enum class Request {
  kNone,
  // The person confirmed. This Mac may still be signed in, so the next start
  // signs out first and removes nothing before that.
  kConfirmed,
  // Signed out. The next start removes everything.
  kSignedOut,
};

Request Read(const base::FilePath& folder);

// True once it's on disk. kNone takes the request back. False for a folder that
// holds more than Tangent's data, such as the home folder.
bool Write(const base::FilePath& folder, Request request);

// What belongs to a data folder but isn't in it.
struct Elsewhere {
  std::vector<base::FilePath> paths;
  std::string preferences;  // a domain of NSUserDefaults, or empty
};
Elsewhere ElsewhereFor(const base::FilePath& folder);

// Removes everything if the request is kSignedOut, and then the request. False:
// something is still there, and so is the request. Only WebKit can remove its
// own stores, so Local State keeps the list of them, and the first window of
// each start removes what's on it.
bool Finish(const base::FilePath& folder, const Elsewhere& elsewhere);

// Call it once this process owns the folder and before anything reads it.
// Doesn't return while something that should be gone is still there.
void FinishBeforeStart(const base::FilePath& folder);

}  // namespace tangent::data_removal

#endif  // TANGENT_BROWSER_SYNC_DATA_REMOVAL_MAC_H_
