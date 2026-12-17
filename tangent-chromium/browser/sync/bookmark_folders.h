// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_BOOKMARK_FOLDERS_H_
#define TANGENT_BROWSER_SYNC_BOOKMARK_FOLDERS_H_

#include "tangent/browser/sync/sync_connection.h"

namespace bookmarks {
class BookmarkNode;
}

namespace tangent {

// Read just the tagged containers directly under Other and the Tangent root.
// The caller uses the same storage view as the connected processor.
SyncChannel::Batch ReadBookmarkFolders(const bookmarks::BookmarkNode& other);

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_BOOKMARK_FOLDERS_H_
