// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/bookmark_folders.h"

#include "components/bookmarks/browser/bookmark_node.h"
#include "components/sync/protocol/bookmark_specifics.pb.h"

namespace tangent {

SyncChannel::Batch ReadBookmarkFolders(const bookmarks::BookmarkNode& other) {
  SyncChannel::Batch folders;
  auto add = [&](const bookmarks::BookmarkNode& node, const char* key) {
    std::string value;
    if (!node.is_folder() || !node.GetMetaInfo(key, &value)) {
      return false;
    }
    sync_pb::BookmarkSpecifics folder;
    folder.set_guid(node.uuid().AsLowercaseString());
    auto* tag = folder.add_meta_info();
    tag->set_key(key);
    tag->set_value(value);
    folders.push_back(folder.SerializeAsString());
    return true;
  };
  for (const auto& root : other.children()) {
    if (add(*root, "tangent.root")) {
      for (const auto& child : root->children()) {
        if (!add(*child, "tangent.favorites")) {
          add(*child, "tangent.space_uuid");
        }
      }
    }
  }
  return folders;
}

}  // namespace tangent
