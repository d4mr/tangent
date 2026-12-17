// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/bookmark_folders.h"

#include "components/bookmarks/browser/bookmark_model.h"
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

std::optional<std::string> BookmarkSpace(const bookmarks::BookmarkModel* model,
                                         const std::string& guid) {
  const auto uuid = base::Uuid::ParseLowercase(guid);
  if (!uuid.is_valid())
    return std::nullopt;
  using Lookup = bookmarks::BookmarkModel::NodeTypeForUuidLookup;
  for (auto* node = model->GetNodeByUuid(uuid, Lookup::kLocalOrSyncableNodes);
       node && node->parent(); node = node->parent()) {
    const auto* root = node->parent();
    std::string id, tag;
    if (root->parent() == model->other_node() && node->is_folder() &&
        root->GetMetaInfo("tangent.root", &tag) && tag == "1" &&
        !node->GetMetaInfo("tangent.favorites", &tag) &&
        node->GetMetaInfo("tangent.space_uuid", &id) &&
        base::Uuid::ParseLowercase(id).is_valid())
      return id;
  }
  return std::nullopt;
}

}  // namespace tangent
