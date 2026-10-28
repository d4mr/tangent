// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

#include <algorithm>
#include <utility>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/check_is_test.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/bookmarks/browser/scoped_group_bookmark_actions.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {
namespace {

const char kBridgeUserDataKey[] = "tangent-saved-tab-bridge";

// Node meta_info keys (stock, synced API — no fork patch).
const char kRootKey[] = "tangent.root";
const char kFavoritesKey[] = "tangent.favorites";
const char kSpaceUuidKey[] = "tangent.space_uuid";
const char kTabUuidKey[] = "tangent.tab_uuid";
const char kIconKey[] = "tangent.icon";
const char kFlagValue[] = "1";

// UI-sequence-only count used by view-layer projection/reconcile gates. The
// workspace coordinator FIFO permits only one production favorite transaction
// at a time; a count keeps the seam fail-safe if bridge teardown overlaps.
int g_favorite_projection_suppression_count = 0;
// User folders have no product depth limit. Every traversal is iterative and
// shares this single hostile-input work ceiling, chosen far above Chromium
// sync's supported depth (200) and ordinary bookmark-profile sizes. Reads are
// all-or-nothing at the ceiling and transactions reject with their prior
// authority intact; no traversal returns a partial successful result.
constexpr size_t kMaxBookmarkTraversalNodes = 1024 * 1024;

struct TraversedBookmarkNode {
  raw_ptr<const bookmarks::BookmarkNode> node;
  int depth = 0;
};

bool CollectSubtreeDepthFirst(const bookmarks::BookmarkNode* root,
                              bool include_root,
                              int first_depth,
                              std::vector<TraversedBookmarkNode>* nodes,
                              size_t node_limit = kMaxBookmarkTraversalNodes) {
  if (!root || !nodes) {
    return false;
  }
  nodes->clear();
  std::vector<TraversedBookmarkNode> stack;
  if (include_root) {
    stack.push_back({root, first_depth});
  } else {
    if (root->children().size() > node_limit) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      return false;
    }
    for (auto it = root->children().rbegin(); it != root->children().rend();
         ++it) {
      stack.push_back({it->get(), first_depth});
    }
  }
  while (!stack.empty()) {
    if (nodes->size() >= node_limit) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      nodes->clear();
      return false;
    }
    TraversedBookmarkNode pending = stack.back();
    stack.pop_back();
    nodes->push_back(pending);
    if (!pending.node->is_folder()) {
      continue;
    }
    if (pending.node->children().size() >
        node_limit - nodes->size() - stack.size()) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      nodes->clear();
      return false;
    }
    for (auto it = pending.node->children().rbegin();
         it != pending.node->children().rend(); ++it) {
      stack.push_back({it->get(), pending.depth + 1});
    }
  }
  return true;
}

std::optional<base::Uuid> TabUuidOf(const bookmarks::BookmarkNode* node) {
  std::string value;
  if (!node->GetMetaInfo(kTabUuidKey, &value)) {
    return std::nullopt;
  }
  base::Uuid uuid = base::Uuid::ParseLowercase(value);
  return uuid.is_valid() ? std::optional<base::Uuid>(uuid) : std::nullopt;
}

struct BoundaryLocation {
  enum class Kind { kOutside, kSpace, kFavorites };
  Kind kind = Kind::kOutside;
  base::Uuid space_id;
};

BoundaryLocation LocationOf(const bookmarks::BookmarkNode* node) {
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    std::string value;
    if (current->is_folder() && current->GetMetaInfo(kFavoritesKey, &value) &&
        value == kFlagValue) {
      return {BoundaryLocation::Kind::kFavorites, base::Uuid()};
    }
    if (current->is_folder() && current->GetMetaInfo(kSpaceUuidKey, &value)) {
      base::Uuid space_id = base::Uuid::ParseLowercase(value);
      return space_id.is_valid()
                 ? BoundaryLocation{BoundaryLocation::Kind::kSpace, space_id}
                 : BoundaryLocation{};
    }
  }
  return {};
}

// A space folder or the Favorites folder: Tangent structure, valid only as a
// direct child of the Tangent root.
bool IsTaggedStructureFolder(const bookmarks::BookmarkNode* node) {
  std::string value;
  return node && node->is_folder() &&
         ((node->GetMetaInfo(kFavoritesKey, &value) && value == kFlagValue) ||
          node->GetMetaInfo(kSpaceUuidKey, &value));
}

std::optional<size_t> DescendantCount(const bookmarks::BookmarkNode* folder) {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return std::nullopt;
  }
  return nodes.size();
}

}  // namespace

// static
TangentSavedTabBridge* TangentSavedTabBridge::GetForProfile(Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return nullptr;
  }
  auto* existing = static_cast<TangentSavedTabBridge*>(
      profile->GetUserData(kBridgeUserDataKey));
  if (existing) {
    return existing;
  }
  auto bridge = std::unique_ptr<TangentSavedTabBridge>(
      new TangentSavedTabBridge(profile));
  auto* result = bridge.get();
  profile->SetUserData(kBridgeUserDataKey, std::move(bridge));
  return result;
}

TangentSavedTabBridge::TangentSavedTabBridge(Profile* profile)
    : model_(BookmarkModelFactory::GetForBrowserContext(profile)),
      profile_key_(profile->GetBaseName().AsUTF8Unsafe()) {
  if (!model_) {
    state_ = State::kDestroyed;
    return;
  }
  model_observation_.Observe(model_.get());
  if (model_->loaded()) {
    // The model finished loading before the bridge existed; the loaded
    // callback will not refire.
    state_ = State::kReady;
    NormalizeSubtree();
    root_was_valid_ = LookupRoot().state == LookupState::kFound;
  }
}

TangentSavedTabBridge::~TangentSavedTabBridge() = default;

void TangentSavedTabBridge::AddObserver(Observer* observer) {
  observers_.AddObserver(observer);
  if (ready()) {
    observer->OnTangentSavedTabsChanged(this);
  } else if (state_ == State::kDestroyed) {
    observer->OnTangentSavedTabsDestroyed(this);
  }
}

void TangentSavedTabBridge::RemoveObserver(Observer* observer) {
  observers_.RemoveObserver(observer);
}

std::optional<base::Uuid> TangentSavedTabBridge::SpaceFolderUuid(
    const base::Uuid& space_id) const {
  if (projection_invalid_) {
    return std::nullopt;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  return lookup.state == LookupState::kFound
             ? std::optional<base::Uuid>(lookup.node->uuid())
             : std::nullopt;
}

std::vector<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowsForSpace(
    const base::Uuid& space_id) const {
  std::vector<Row> rows;
  if (projection_invalid_) {
    return rows;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kFound) {
    if (!AppendRowsDepthFirst(lookup.node, /*is_favorite=*/false,
                              /*emit_folders=*/true, /*depth=*/0, &rows)) {
      rows.clear();
    }
  }
  return rows;
}

std::vector<TangentSavedTabBridge::Row> TangentSavedTabBridge::FavoriteRows()
    const {
  std::vector<Row> rows;
  if (projection_invalid_) {
    return rows;
  }
  FolderLookup lookup = LookupFavoritesFolder();
  if (lookup.state == LookupState::kFound) {
    // Favorites are tiles: no folder rows, degenerate (sync-created)
    // subfolders flatten as before.
    if (!AppendRowsDepthFirst(lookup.node, /*is_favorite=*/true,
                              /*emit_folders=*/false, /*depth=*/0, &rows)) {
      rows.clear();
    }
  }
  return rows;
}

std::optional<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowForSavedId(
    const base::Uuid& space_id,
    const base::Uuid& saved_id) const {
  if (projection_invalid_) {
    return std::nullopt;
  }
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  return node ? std::optional<Row>(MakeRow(node, is_favorite)) : std::nullopt;
}

std::optional<TangentSavedTabBridge::Row>
TangentSavedTabBridge::RowForSavedIdForMutation(
    const base::Uuid& space_id,
    const base::Uuid& saved_id) const {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  return node ? std::optional<Row>(MakeRow(node, is_favorite)) : std::nullopt;
}

const bookmarks::BookmarkNode*
TangentSavedTabBridge::ResolveNodeForCommand(const base::Uuid& space_id,
                                             const base::Uuid& saved_id) const {
  if (!ready() || !model_ || !space_id.is_valid() || !saved_id.is_valid()) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      saved_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        saved_id,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node) {
    return nullptr;
  }
  if (node->is_folder()) {
    return NodeInSpaceTree(space_id, saved_id) == node ? node : nullptr;
  }
  bool is_favorite = false;
  return node->is_url() &&
                 NodeForSavedId(space_id, saved_id, &is_favorite) == node
             ? node
             : nullptr;
}

std::optional<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowForTabId(
    const base::Uuid& space_id,
    const base::Uuid& tab_id) const {
  if (projection_invalid_ || !ready() || !tab_id.is_valid()) {
    return std::nullopt;
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  FolderLookup favorites = LookupFavoritesFolder();
  if (space.state == LookupState::kConflict ||
      favorites.state == LookupState::kConflict) {
    return std::nullopt;
  }
  std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
  bool complete = true;
  if (favorites.state == LookupState::kFound) {
    complete &= CollectTabIdMatches(favorites.node, tab_id,
                                    /*is_favorite=*/true, &matches);
  }
  if (space.state == LookupState::kFound) {
    complete &= CollectTabIdMatches(space.node, tab_id, /*is_favorite=*/false,
                                    &matches);
  }
  // A live tab may back at most one durable row. Two rows claiming one identity
  // would both show as active — fail closed, including when the identity scan
  // cannot prove it inspected the whole subtree.
  if (!complete || matches.size() != 1) {
    return std::nullopt;
  }
  return MakeRow(matches[0].first, matches[0].second);
}

std::optional<base::Uuid> TangentSavedTabBridge::AddRow(
    const base::Uuid& space_id,
    const std::string& space_name,
    const GURL& url,
    const std::u16string& title,
    std::optional<InsertBefore> before,
    const base::Uuid& tab_id) {
  if (!ready() || !space_id.is_valid() || !tab_id.is_valid() ||
      !url.is_valid() || !model_) {
    return std::nullopt;
  }
  // Identity is never rewritten: an existing binding of this tab in this
  // space (or the profile's Favorites — favorites materialize into the
  // current space) resolves idempotently; a binding under another space
  // fails.
  FolderLookup root = LookupRoot();
  if (root.state == LookupState::kConflict) {
    return std::nullopt;
  }
  if (root.state == LookupState::kFound) {
    std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
    if (!CollectTabIdMatches(root.node, tab_id, /*is_favorite=*/false,
                             &matches)) {
      return std::nullopt;
    }
    if (!matches.empty()) {
      if (matches.size() != 1) {
        return std::nullopt;
      }
      std::optional<Row> scoped = RowForTabId(space_id, tab_id);
      return scoped ? std::optional<base::Uuid>(scoped->saved_id)
                    : std::nullopt;
    }
  }
  // An anchored insert needs the folder its anchor lives in; a folder minted
  // now could never hold it, so refuse before minting one.
  if (before && LookupSpaceFolder(space_id).state != LookupState::kFound) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* folder =
      EnsureSpaceFolder(space_id, space_name);
  const std::optional<size_t> index =
      folder ? InsertionIndex(folder, before) : std::nullopt;
  if (!index) {
    return std::nullopt;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kTabUuidKey] = tab_id.AsLowercaseString();
  const bookmarks::BookmarkNode* node =
      model_->AddURL(folder, *index, title, url, &meta_info);
  return node ? std::optional<base::Uuid>(node->uuid()) : std::nullopt;
}

bool TangentSavedTabBridge::DemoteFavoriteInstance(const base::Uuid& tab_id) {
  if (!model_ || !ready() || projection_invalid_ || !tab_id.is_valid()) {
    return false;
  }
  const FolderLookup root = LookupRoot();
  const FolderLookup favorites = LookupFavoritesFolder();
  if (root.state != LookupState::kFound ||
      favorites.state != LookupState::kFound) {
    return false;
  }
  // Fail closed on an incomplete scan or a duplicate binding across the WHOLE
  // subtree, exactly as RowForTabId does: a stale space row claiming the same
  // identity would also show as active, and demotion rewrites a binding. The
  // sole match must also actually be a favourite.
  std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
  if (!CollectTabIdMatches(root.node, tab_id, /*is_favorite=*/false,
                           &matches) ||
      matches.size() != 1) {
    return false;
  }
  const bookmarks::BookmarkNode* node = matches.front().first;
  if (!node->HasAncestor(favorites.node)) {
    return false;
  }
  // Mint-then-demote is a transaction: the mint is only durable if the
  // workspace demotion commits. Same suppression + completion + rollback
  // contract as the external-identity ingress path below — the previous
  // fire-and-forget left the row permanently unbound on any non-committed
  // outcome.
  BeginExternalTransaction();
  const std::string old_tab_uuid = tab_id.AsLowercaseString();
  const std::string replacement =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  {
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    model_->SetNodeMetaInfo(node, kTabUuidKey, replacement);
  }
  std::string rebound;
  if (!node->GetMetaInfo(kTabUuidKey, &rebound) || rebound != replacement) {
    EndExternalTransaction();
    return false;
  }
  TangentWorkspaceService::GetInstance()->DemoteFavoriteInstances(
      profile_key_, {old_tab_uuid},
      base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> bridge, base::Uuid node_id,
             std::string old_tab_uuid, std::string replacement,
             workspace::FavoriteMutationOutcome outcome) {
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(
                    &TangentSavedTabBridge::
                        CompleteExternalFavoriteIdentityChange,
                    bridge, node_id, std::move(old_tab_uuid),
                    std::optional<std::string>(std::move(replacement)),
                    outcome == workspace::FavoriteMutationOutcome::kCommitted));
          },
          weak_factory_.GetWeakPtr(), node->uuid(), old_tab_uuid,
          replacement));
  return true;
}

bool TangentSavedTabBridge::SetFavorite(const base::Uuid& space_id,
                                        const std::string& space_name,
                                        const base::Uuid& saved_id,
                                        bool favorite) {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  if (!node || !model_) {
    return false;
  }
  if (is_favorite == favorite) {
    return true;
  }
  const bookmarks::BookmarkNode* target =
      favorite ? EnsureFavoritesFolder()
               : EnsureSpaceFolder(space_id, space_name);
  if (!target) {
    return false;
  }
  const bookmarks::BookmarkNode* source_parent = node->parent();
  const std::optional<size_t> source_index =
      source_parent ? source_parent->GetIndexOf(node) : std::nullopt;
  if (!source_index) {
    return false;
  }
  // One atomic, observed, synced move. Membership is the only favorite
  // authority; destination child order is the only favorite order.
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, target, target->children().size());
  // The receipt is the node's own placement, read from the model. It must
  // not go through the published projection (RowForSavedId), which is
  // withheld while any external bookmark transaction is pending.
  if (node->parent() == target) {
    return true;
  }
  // A synchronous BookmarkModel observer disturbed the placement: replay the
  // source receipt so the caller's rollback of live state stays exact.
  model_->Move(node, source_parent, *source_index);
  if (node->parent() != source_parent) {
    LOG(ERROR) << "tangent-diag: favorite membership move and its exact "
                  "durable rollback both failed";
  }
  return false;
}

bool TangentSavedTabBridge::RemoveRow(const base::Uuid& space_id,
                                      const base::Uuid& saved_id) {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  if (!node || !model_) {
    return false;
  }
  model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                 FROM_HERE);
  return !model_->GetNodeByUuid(
      saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
}

bool TangentSavedTabBridge::CanRemoveSpaceFolder(
    const base::Uuid& space_id) const {
  return ready() && model_ && space_id.is_valid() &&
         LookupSpaceFolder(space_id).state != LookupState::kConflict;
}

bool TangentSavedTabBridge::RemoveSpaceFolder(const base::Uuid& space_id) {
  if (!CanRemoveSpaceFolder(space_id)) {
    return false;
  }
  const FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kFound) {
    model_->Remove(lookup.node, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  return LookupSpaceFolder(space_id).state == LookupState::kAbsent;
}

bool TangentSavedTabBridge::CanCopySpaceFolderTo(
    const TangentSavedTabBridge& target,
    const base::Uuid& space_id) const {
  if (&target == this || !CanRemoveSpaceFolder(space_id) || !target.ready() ||
      !target.model_ || target.LookupRoot().state == LookupState::kConflict ||
      target.LookupSpaceFolder(space_id).state != LookupState::kAbsent) {
    return false;
  }
  const FolderLookup source = LookupSpaceFolder(space_id);
  if (source.state == LookupState::kAbsent) {
    return true;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(source.node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    return false;
  }
  return std::ranges::none_of(nodes, [&](const TraversedBookmarkNode& node) {
    return target.model_->GetNodeByUuid(
        node.node->uuid(),
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  });
}

std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts>
TangentSavedTabBridge::CopySpaceFolderTo(TangentSavedTabBridge& target,
                                         const base::Uuid& space_id) const {
  if (!CanCopySpaceFolderTo(target, space_id)) {
    return std::nullopt;
  }
  const FolderLookup source = LookupSpaceFolder(space_id);
  if (source.state == LookupState::kAbsent) {
    return SpaceFolderCopyCounts{};
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(source.node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    return std::nullopt;
  }
  base::AutoReset<bool> internal_copy(&target.bookmark_mutation_in_progress_,
                                      true);
  const bookmarks::BookmarkNode* target_root = target.EnsureRoot();
  if (!target_root) {
    return std::nullopt;
  }
  // Depth-first pre-order: a node's copied parent is the last copy made one
  // level up, and it appends after the siblings already copied.
  std::vector<const bookmarks::BookmarkNode*> copied_parents;
  for (const TraversedBookmarkNode& node : nodes) {
    copied_parents.resize(static_cast<size_t>(node.depth));
    const bookmarks::BookmarkNode* parent =
        node.depth == 0 ? target_root : copied_parents.back();
    const size_t index = parent->children().size();
    const bookmarks::BookmarkNode* copy =
        node.node->is_folder()
            ? target.model_->AddFolder(parent, index, node.node->GetTitle(),
                                       node.node->GetMetaInfoMap(),
                                       node.node->date_added(),
                                       node.node->uuid())
            : target.model_->AddURL(parent, index, node.node->GetTitle(),
                                    node.node->url(),
                                    node.node->GetMetaInfoMap(),
                                    node.node->date_added(),
                                    node.node->uuid());
    if (!copy) {
      break;
    }
    copied_parents.push_back(copy);
  }
  SpaceFolderCopyCounts counts{nodes.size(), 0};
  const FolderLookup copied = target.LookupSpaceFolder(space_id);
  std::vector<TraversedBookmarkNode> copied_nodes;
  if (copied.state == LookupState::kFound &&
      CollectSubtreeDepthFirst(copied.node, /*include_root=*/true,
                               /*first_depth=*/0, &copied_nodes)) {
    counts.copied_nodes = copied_nodes.size();
  }
  return counts;
}

bool TangentSavedTabBridge::ReorderFavorite(
    const base::Uuid& saved_id,
    std::optional<InsertBefore> before) {
  if (!ready() || !saved_id.is_valid() || !model_) {
    return false;
  }
  bool is_favorite = false;
  // Favorites resolve from any of the profile's spaces; an invalid space id
  // scopes the lookup to the Favorites folder alone.
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(base::Uuid(), saved_id, &is_favorite);
  if (!node || !is_favorite) {
    return false;
  }
  const bookmarks::BookmarkNode* favorites = node->parent();
  const std::optional<size_t> current = favorites->GetIndexOf(node);
  const std::optional<size_t> insertion = InsertionIndex(favorites, before);
  if (!current || !insertion) {
    return false;
  }
  // BookmarkModel::Move takes the pre-move insert-before index, so a forward
  // move within one parent lands one lower. An anchor naming the row itself
  // or its next sibling is therefore already satisfied.
  const size_t expected = *insertion > *current ? *insertion - 1 : *insertion;
  if (expected == *current) {
    return true;
  }
  model_->Move(node, favorites, *insertion);
  if (node->parent() != favorites ||
      favorites->GetIndexOf(node) != std::make_optional(expected)) {
    LOG(ERROR) << "tangent-diag: favorite reorder did not read back";
    return false;
  }
  return true;
}

std::optional<base::Uuid> TangentSavedTabBridge::CreateFolder(
    const base::Uuid& space_id,
    const std::string& space_name,
    const std::u16string& name) {
  if (!ready() || !space_id.is_valid() || name.empty() || !model_) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* folder =
      EnsureSpaceFolder(space_id, space_name);
  if (!folder) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node = model_->AddFolder(
      folder, folder->children().size(), name, /*meta_info=*/nullptr);
  return node ? std::optional<base::Uuid>(node->uuid()) : std::nullopt;
}

bool TangentSavedTabBridge::RenameNode(const base::Uuid& space_id,
                                       const base::Uuid& saved_id,
                                       const std::u16string& name,
                                       bool expect_folder) {
  if (name.empty()) {
    return false;
  }
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, saved_id);
  if (!node || !model_ || node->is_folder() != expect_folder ||
      (!expect_folder && !node->is_url())) {
    return false;
  }
  model_->SetTitle(node, name, bookmarks::metrics::BookmarkEditSource::kUser);
  return true;
}

std::optional<TangentSavedTabBridge::FolderInfo>
TangentSavedTabBridge::GetFolderInfo(const base::Uuid& space_id,
                                     const base::Uuid& folder_id) const {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder()) {
    return std::nullopt;
  }
  FolderInfo info;
  info.title = node->GetTitle();
  node->GetMetaInfo(kIconKey, &info.icon);
  const std::optional<size_t> descendant_count = DescendantCount(node);
  if (!descendant_count) {
    return std::nullopt;
  }
  info.descendant_count = *descendant_count;
  return info;
}

bool TangentSavedTabBridge::SetFolderIcon(const base::Uuid& space_id,
                                          const base::Uuid& folder_id,
                                          const std::string& icon) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder() || !model_) {
    return false;
  }
  if (icon.empty()) {
    model_->DeleteNodeMetaInfo(node, kIconKey);
  } else {
    model_->SetNodeMetaInfo(node, kIconKey, icon);
  }
  return true;
}

bool TangentSavedTabBridge::DeleteFolderPromotingChildren(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder() || !node->parent() || !model_) {
    return false;
  }
  const bookmarks::BookmarkNode* parent = node->parent();
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    while (!node->children().empty()) {
      const std::optional<size_t> folder_index = parent->GetIndexOf(node);
      CHECK(folder_index.has_value());
      // Moving the first child immediately before the folder on every
      // iteration preserves child order while the folder shifts right.
      model_->Move(node->children().front().get(), parent, *folder_index);
    }
    model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  EndProjectionSuppression();
  return true;
}

bool TangentSavedTabBridge::DeleteFolderWithContents(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder() || !model_) {
    return false;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  EndProjectionSuppression();
  return true;
}

// static
std::optional<size_t> TangentSavedTabBridge::InsertionIndex(
    const bookmarks::BookmarkNode* parent,
    const std::optional<InsertBefore>& before) {
  const auto& children = parent->children();
  if (!before) {
    return children.size();
  }
  for (size_t index = 0; index < children.size(); ++index) {
    if (children[index]->uuid() == before->value()) {
      return index;
    }
  }
  return std::nullopt;
}

bool TangentSavedTabBridge::MoveRow(const base::Uuid& space_id,
                                    const base::Uuid& saved_id,
                                    const std::optional<base::Uuid>& folder_id,
                                    std::optional<InsertBefore> before) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, saved_id);
  if (!node || !model_) {
    return false;
  }
  const bookmarks::BookmarkNode* target = nullptr;
  if (folder_id && folder_id->is_valid()) {
    const bookmarks::BookmarkNode* folder =
        NodeInSpaceTree(space_id, *folder_id);
    if (!folder || !folder->is_folder()) {
      return false;
    }
    target = folder;
  } else {
    FolderLookup space = LookupSpaceFolder(space_id);
    if (space.state != LookupState::kFound) {
      return false;
    }
    target = space.node;
  }
  // Cycle guard: a folder must never move into its own subtree (target ==
  // node covers the degenerate self-drop).
  for (const bookmarks::BookmarkNode* current = target; current;
       current = current->parent()) {
    if (current == node) {
      return false;
    }
  }
  const std::optional<size_t> index = InsertionIndex(target, before);
  if (!index) {
    return false;
  }
  model_->Move(node, target, *index);
  return true;
}

bool TangentSavedTabBridge::MoveFavoriteToFolder(
    const base::Uuid& space_id,
    const base::Uuid& saved_id,
    const std::optional<base::Uuid>& folder_id,
    std::optional<InsertBefore> before) {
  if (!ready() || !model_ || !space_id.is_valid() || !saved_id.is_valid()) {
    return false;
  }
  bool is_favorite = false;
  const bookmarks::BookmarkNode* source =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  const FolderLookup space = LookupSpaceFolder(space_id);
  if (!source || source->is_folder() || !is_favorite || !source->parent() ||
      space.state != LookupState::kFound) {
    return false;
  }
  const bookmarks::BookmarkNode* source_parent = source->parent();
  const std::optional<size_t> source_index = source_parent->GetIndexOf(source);
  if (!source_index) {
    return false;
  }
  const bookmarks::BookmarkNode* target = space.node;
  if (folder_id) {
    target = NodeInSpaceTree(space_id, *folder_id);
    if (!target || !target->is_folder()) {
      return false;
    }
  }
  // The source is a favorite, so `target` is never its parent and the
  // insert-before index is also the final one.
  const std::optional<size_t> insertion = InsertionIndex(target, before);
  if (!insertion) {
    return false;
  }
  const size_t target_index = *insertion;
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(source, target, target_index);
  if (source->parent() == target &&
      target->GetIndexOf(source) == std::make_optional(target_index)) {
    return true;
  }

  // BookmarkModel observers run synchronously and may disturb placement.
  // Replay the exact source parent/index receipt before reporting failure, so
  // the coordinator never rolls live state back around a changed durable row.
  model_->Move(source, source_parent, *source_index);
  if (source->parent() != source_parent ||
      source_parent->GetIndexOf(source) != source_index) {
    LOG(ERROR) << "tangent-diag: favorite folder placement and exact durable "
                  "rollback both failed";
  }
  return false;
}

std::optional<TangentSavedTabBridge::SpaceMoveReceipt>
TangentSavedTabBridge::MoveRowBetweenSpaces(
    const base::Uuid& source_space_id,
    const base::Uuid& target_space_id,
    const std::string& target_space_name,
    const base::Uuid& saved_id,
    std::optional<size_t> index) {
  if (!ready() || !model_ || source_space_id == target_space_id) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node =
      NodeInSpaceTree(source_space_id, saved_id);
  if (!node || !node->is_url() || !node->parent()) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* source_parent = node->parent();
  const std::optional<size_t> source_index = source_parent->GetIndexOf(node);
  if (!source_index) {
    return std::nullopt;
  }
  const bool target_folder_created =
      LookupSpaceFolder(target_space_id).state == LookupState::kAbsent;
  const bookmarks::BookmarkNode* target =
      EnsureSpaceFolder(target_space_id, target_space_name);
  if (!target) {
    return std::nullopt;
  }
  const size_t child_count = target->children().size();
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, target,
               std::min(index.value_or(child_count), child_count));
  const std::optional<size_t> target_index = target->GetIndexOf(node);
  if (node->parent() != target || !target_index) {
    return std::nullopt;
  }
  return SpaceMoveReceipt{saved_id,       source_parent->uuid(),
                          target->uuid(), *source_index,
                          *target_index,  target_folder_created};
}

bool TangentSavedTabBridge::UndoRowBetweenSpaces(
    const SpaceMoveReceipt& receipt) {
  if (!RestoreExternalBookmarkMove(receipt.saved_id, receipt.source_parent_id,
                                   receipt.source_index,
                                   receipt.target_parent_id)) {
    return false;
  }
  if (!receipt.target_folder_created) {
    return true;
  }
  const bookmarks::BookmarkNode* target = NodeByUuid(receipt.target_parent_id);
  if (!target || !target->is_folder() || !target->children().empty()) {
    return false;
  }
  base::AutoReset<bool> internal_remove(&bookmark_mutation_in_progress_, true);
  model_->Remove(target, bookmarks::metrics::BookmarkEditSource::kUser,
                 FROM_HERE);
  return !NodeByUuid(receipt.target_parent_id);
}

bool TangentSavedTabBridge::BeginUnload(const base::Uuid& space_id,
                                        const base::Uuid& saved_id,
                                        const base::Uuid& tab_id) {
  std::optional<Row> row = RowForSavedId(space_id, saved_id);
  if (!row || row->tab_id != tab_id) {
    return false;
  }
  pending_unloads_[tab_id] = PendingUnload{space_id, saved_id};
  return true;
}

void TangentSavedTabBridge::CommitUnload(const base::Uuid& tab_id) {
  // The actual TabStripModel removal is the commit point. Folder membership
  // already encodes favorite state, so there is nothing durable to write —
  // the row simply unbinds from its dead WebContents.
  pending_unloads_.erase(tab_id);
}

void TangentSavedTabBridge::CancelUnload(const base::Uuid& tab_id) {
  pending_unloads_.erase(tab_id);
}

bool TangentSavedTabBridge::BeginFavoriteTransactionProjectionSuppression() {
  if (!ready() || favorite_projection_suppressed_) {
    return false;
  }
  favorite_projection_suppressed_ = true;
  projection_pending_ = false;
  BeginProjectionSuppression();
  ++g_favorite_projection_suppression_count;
  return true;
}

void TangentSavedTabBridge::EndFavoriteTransactionProjectionSuppression() {
  CHECK(favorite_projection_suppressed_);
  CHECK_GT(g_favorite_projection_suppression_count, 0);
  favorite_projection_suppressed_ = false;
  --g_favorite_projection_suppression_count;
  EndProjectionSuppression();
}

// static
bool TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed() {
  return g_favorite_projection_suppression_count > 0;
}

void TangentSavedTabBridge::BookmarkModelChanged() {
  // Funnel for mutations without a scoped override (e.g. remove-all).
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  NotifyChanged();
}

void TangentSavedTabBridge::BookmarkModelLoaded(bool ids_reassigned) {
  state_ = State::kReady;
  NormalizeSubtree();
  root_was_valid_ = LookupRoot().state == LookupState::kFound;
  pending_external_transactions_ = 0;
  pending_meta_info_receipts_.clear();
  pending_external_removal_preflights_.clear();
  projection_invalid_ = false;
  NotifyChanged();
}

void TangentSavedTabBridge::BookmarkModelBeingDeleted() {
  // Every external move/removal completion is posted through this factory.
  // Retiring suppression depth while leaving those weak receipts live lets a
  // teardown-racing completion drain an already-retired barrier and CHECK.
  weak_factory_.InvalidateWeakPtrs();
  projection_pending_ = false;
  projection_suppression_depth_ = 0;
  pending_external_transactions_ = 0;
  pending_meta_info_receipts_.clear();
  if (favorite_projection_suppressed_) {
    favorite_projection_suppressed_ = false;
    CHECK_GT(g_favorite_projection_suppression_count, 0);
    --g_favorite_projection_suppression_count;
  }
  pending_unloads_.clear();
  model_observation_.Reset();
  model_ = nullptr;
  state_ = State::kDestroyed;
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsDestroyed(this);
  }
}

void TangentSavedTabBridge::BookmarkNodeAdded(
    const bookmarks::BookmarkNode* parent,
    size_t index,
    bool added_by_user) {
  if (RefreshRootValidityAndNotify() || !IsInTangentSubtree(parent)) {
    return;
  }
  // Sync-created rows arrive without local Tangent identity; mint it at the
  // observation edge so projections always see a bound row.
  NormalizeNode(parent->children()[index].get());
  NotifyChanged();
}

bool TangentSavedTabBridge::CanRemoveBookmarks(
    const bookmarks::BookmarkNode* parent,
    size_t old_index,
    const bookmarks::BookmarkNode* node,
    const base::Location& location) {
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  if (!externally_initiated || !parent || !node) {
    return true;
  }
  pending_external_removal_preflights_.erase(node->uuid());

  std::vector<std::string> favorite_tab_ids;
  size_t identity_nodes = 0;
  const bool parent_is_favorites =
      LocationOf(parent).kind == BoundaryLocation::Kind::kFavorites;
  if (!CollectRemovedFavoriteTabIds(node, parent_is_favorites, &identity_nodes,
                                    &favorite_tab_ids)) {
    LOG(ERROR) << "tangent-diag: declining external bookmark removal before "
                  "mutation because favorite identity preflight exceeded the "
                  "hostile-input ceiling";
    return false;
  }
  if (favorite_tab_ids.empty()) {
    return true;
  }

    RemovedFavoriteSubtreeReceipt receipt;
    receipt.parent_id = parent->uuid();
    receipt.parent_is_other_node = parent == model_->other_node();
    receipt.old_index = old_index;
    size_t receipt_nodes = 0;
    if (!CaptureRemovedSubtree(node, &receipt_nodes, &receipt.root)) {
    LOG(ERROR) << "tangent-diag: declining external favorite removal before "
                  "mutation because its exact rollback receipt exceeded the "
                  "hostile-input ceiling";
    return false;
    }
  pending_external_removal_preflights_.insert_or_assign(
      node->uuid(),
      PendingExternalRemovalPreflight{node->uuid(), std::move(favorite_tab_ids),
                                      std::move(receipt)});
  // BookmarkModel removal is synchronous. If a later observer vetoes it,
  // BookmarkNodeRemoved never consumes this candidate; retire that stale
  // preflight after the current call stack without disturbing nested removals.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentSavedTabBridge> bridge,
                        base::Uuid removed_node_id) {
                       if (bridge) {
                         bridge->pending_external_removal_preflights_.erase(
                             removed_node_id);
                       }
                     },
                     weak_factory_.GetWeakPtr(), node->uuid()));
  return true;
}

bool TangentSavedTabBridge::CanRemoveAllUserBookmarks(
    const base::Location& location) {
  if (favorite_projection_suppressed_ || bookmark_mutation_in_progress_) {
    return true;
  }
  // BookmarkModel's bulk operation exposes no per-subtree ownership receipt
  // and no postcondition callback that can atomically demote live favorites.
  // Prevention is the only all-or-nothing outcome while any Tangent authority
  // (or a conflicting tagged root) exists.
  return LookupRoot().state == LookupState::kAbsent;
}

void TangentSavedTabBridge::BookmarkNodeRemoved(
    const bookmarks::BookmarkNode* parent,
    size_t old_index,
    const bookmarks::BookmarkNode* node,
    const std::set<GURL>& removed_urls,
    const base::Location& location) {
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  std::optional<PendingExternalRemovalPreflight> preflight;
  auto pending = pending_external_removal_preflights_.find(node->uuid());
  if (externally_initiated &&
      pending != pending_external_removal_preflights_.end() &&
      pending->second.receipt.parent_id == parent->uuid() &&
      pending->second.receipt.old_index == old_index) {
    preflight = std::move(pending->second);
  }
  if (pending != pending_external_removal_preflights_.end()) {
    pending_external_removal_preflights_.erase(pending);
  }
  if (preflight && !preflight->favorite_tab_ids.empty()) {
    BeginExternalTransaction();
    // Root validity is itself a projection fact. Update it under the same
    // barrier, but do not let the usual early return skip descendant live
    // reconciliation.
    RefreshRootValidityAndNotify();
    TangentWorkspaceService::GetInstance()->DemoteFavoriteInstances(
        profile_key_, std::move(preflight->favorite_tab_ids),
        base::BindOnce(
            [](base::WeakPtr<TangentSavedTabBridge> bridge,
               RemovedFavoriteSubtreeReceipt receipt,
               workspace::FavoriteMutationOutcome outcome) {
              base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                  FROM_HERE,
                  base::BindOnce(
                      &TangentSavedTabBridge::CompleteExternalFavoriteRemoval,
                      bridge, std::move(receipt),
                      outcome ==
                          workspace::FavoriteMutationOutcome::kCommitted));
            },
            weak_factory_.GetWeakPtr(), std::move(preflight->receipt)));
    return;
  }
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (IsInTangentSubtree(parent)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::BookmarkNodeMoved(
    const bookmarks::BookmarkNode* old_parent,
    size_t old_index,
    const bookmarks::BookmarkNode* new_parent,
    size_t new_index) {
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (new_index >= new_parent->children().size()) {
    return;
  }
  const bookmarks::BookmarkNode* moved =
      new_parent->children()[new_index].get();
  const BoundaryLocation old_location = LocationOf(old_parent);
  const BoundaryLocation new_location = LocationOf(new_parent);
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  if (externally_initiated && IsTaggedStructureFolder(moved)) {
    // Space and Favorites folders are found only as direct children of the
    // Tangent root. An external writer moving one anywhere else would drop
    // every row under it from the projection while their live tabs keep
    // their identity, so the move is refused and its receipt replayed.
    const FolderLookup root = LookupRoot();
    if (root.state == LookupState::kFound && old_parent == root.node &&
        new_parent != root.node) {
      BeginExternalTransaction();
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), moved->uuid(),
                         old_parent->uuid(), old_index, new_parent->uuid(),
                         /*committed=*/false));
      return;
    }
  }
  const bool crosses_favorite_boundary =
      old_location.kind != new_location.kind &&
      (old_location.kind == BoundaryLocation::Kind::kFavorites ||
       new_location.kind == BoundaryLocation::Kind::kFavorites) &&
      (old_location.kind == BoundaryLocation::Kind::kSpace ||
       new_location.kind == BoundaryLocation::Kind::kSpace);
  const bool leaves_favorites_for_ordinary_bookmarks =
      old_location.kind == BoundaryLocation::Kind::kFavorites &&
      new_location.kind == BoundaryLocation::Kind::kOutside;
  const bool crosses_space_boundary =
      old_location.kind == BoundaryLocation::Kind::kSpace &&
      new_location.kind == BoundaryLocation::Kind::kSpace &&
      old_location.space_id != new_location.space_id;
  if ((crosses_favorite_boundary || crosses_space_boundary ||
       leaves_favorites_for_ordinary_bookmarks) &&
      externally_initiated) {
    // All overlapping external moves share one observer barrier. A per-move
    // bool lets the first completion expose later transactions' unverified
    // BookmarkModel parents.
    BeginExternalTransaction();
    const base::Uuid saved_id = moved->uuid();
    const base::Uuid old_parent_id = old_parent->uuid();
    const base::Uuid expected_parent_id = new_parent->uuid();
    if (moved->is_folder()) {
      // A folder move is one hostile write spanning an arbitrary subtree.
      // Partial descendant reconciliation would create mixed BookmarkModel /
      // live-host ownership, so reject the whole boundary crossing and replay
      // its exact parent/index receipt under the shared emission barrier.
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), saved_id, old_parent_id,
                         old_index, expected_parent_id, /*committed=*/false));
      return;
    }
    const std::optional<base::Uuid> tab_id = TabUuidOf(moved);
    if (!tab_id) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), saved_id, old_parent_id,
                         old_index, expected_parent_id, /*committed=*/false));
      return;
    }
    if (crosses_favorite_boundary) {
      const base::Uuid space_id =
          new_location.kind == BoundaryLocation::Kind::kSpace
              ? new_location.space_id
              : old_location.space_id;
      const bool favorite =
          new_location.kind == BoundaryLocation::Kind::kFavorites;
      TangentWorkspaceService::GetInstance()->SetFavorite(
          workspace::SavedTarget{
              workspace::ProfileKey(profile_key_),
              workspace::SpaceId(space_id.AsLowercaseString()),
              workspace::SavedId(saved_id.AsLowercaseString())},
          tab_id->AsLowercaseString(), favorite,
          base::BindOnce(
              [](base::WeakPtr<TangentSavedTabBridge> bridge,
                 base::Uuid saved_id, base::Uuid old_parent_id,
                 size_t old_index, base::Uuid expected_parent_id,
                 workspace::FavoriteMutationOutcome outcome) {
                base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                    FROM_HERE,
                    base::BindOnce(
                        &TangentSavedTabBridge::CompleteExternalBookmarkMove,
                        bridge, saved_id, old_parent_id, old_index,
                        expected_parent_id,
                        outcome ==
                            workspace::FavoriteMutationOutcome::kCommitted));
              },
              weak_factory_.GetWeakPtr(), saved_id, old_parent_id, old_index,
              expected_parent_id));
      return;
    }
    if (leaves_favorites_for_ordinary_bookmarks) {
      TangentWorkspaceService::GetInstance()->DemoteFavoriteInstances(
          profile_key_, {tab_id->AsLowercaseString()},
          base::BindOnce(
              [](base::WeakPtr<TangentSavedTabBridge> bridge,
                 base::Uuid saved_id, base::Uuid old_parent_id,
                 size_t old_index, base::Uuid expected_parent_id,
                 workspace::FavoriteMutationOutcome outcome) {
                base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                    FROM_HERE,
                    base::BindOnce(
                        &TangentSavedTabBridge::CompleteExternalBookmarkMove,
                        bridge, saved_id, old_parent_id, old_index,
                        expected_parent_id,
                        outcome ==
                            workspace::FavoriteMutationOutcome::kCommitted));
              },
              weak_factory_.GetWeakPtr(), saved_id, old_parent_id, old_index,
              expected_parent_id));
      return;
    }
    TangentWorkspaceService::GetInstance()->ReconcileExternalSavedRowMove(
        old_location.space_id.AsLowercaseString(),
        new_location.space_id.AsLowercaseString(), tab_id->AsLowercaseString(),
        base::BindOnce(
            [](base::WeakPtr<TangentSavedTabBridge> bridge, base::Uuid saved_id,
               base::Uuid old_parent_id, size_t old_index,
               base::Uuid expected_parent_id,
               workspace::ExternalSavedRowMoveOutcome outcome) {
              base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                  FROM_HERE,
                  base::BindOnce(
                      &TangentSavedTabBridge::CompleteExternalBookmarkMove,
                      bridge, saved_id, old_parent_id, old_index,
                      expected_parent_id,
                      outcome ==
                          workspace::ExternalSavedRowMoveOutcome::kCommitted));
            },
            weak_factory_.GetWeakPtr(), saved_id, old_parent_id, old_index,
            expected_parent_id));
    return;
  }
  if (new_location.kind != BoundaryLocation::Kind::kOutside) {
    NormalizeNode(moved);
  }
  if (IsInTangentSubtree(old_parent) || IsInTangentSubtree(new_parent)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::CompleteExternalBookmarkMove(
    const base::Uuid& saved_id,
    const base::Uuid& old_parent_id,
    size_t old_index,
    const base::Uuid& expected_parent_id,
    bool committed) {
  if (!committed &&
      !RestoreExternalBookmarkMove(saved_id, old_parent_id, old_index,
                                   expected_parent_id)) {
    // A later external writer invalidated this exact undo receipt. That later
    // BookmarkModel state is now the durable authority; fail forward to it
    // when the shared barrier drains instead of blanking unrelated rows until
    // restart.
    LOG(ERROR) << "tangent-diag: external saved-row move rollback failed "
                  "because its receipt is stale; converging to current "
                  "BookmarkModel state "
               << saved_id;
  }
  EndExternalTransaction();
}

void TangentSavedTabBridge::CompleteExternalFavoriteRemoval(
    RemovedFavoriteSubtreeReceipt receipt,
    bool committed) {
  if (!committed && !RestoreExternalFavoriteRemoval(receipt)) {
    LOG(ERROR) << "tangent-diag: external favorite removal rollback failed "
                  "because its receipt is stale "
               << receipt.root.node_id;
  }
  root_was_valid_ = LookupRoot().state == LookupState::kFound;
  EndExternalTransaction();
}

bool TangentSavedTabBridge::CaptureRemovedSubtree(
    const bookmarks::BookmarkNode* node,
    size_t* visited,
    RemovedSubtreeNodeReceipt* receipt) const {
  if (!node || !visited || !receipt) {
    return false;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes,
                                traversal_node_limit_)) {
    return false;
  }
  *visited += nodes.size();

  const auto initialize_receipt = [](const bookmarks::BookmarkNode* source,
         RemovedSubtreeNodeReceipt* destination) {
        destination->is_url = source->is_url();
        destination->node_id = source->uuid();
        destination->title = source->GetTitle();
        destination->url = source->is_url() ? source->url() : GURL();
        destination->date_added = source->date_added();
        destination->date_folder_modified = source->date_folder_modified();
        if (const bookmarks::BookmarkNode::MetaInfoMap* meta_info =
                source->GetMetaInfoMap()) {
          destination->meta_info = *meta_info;
        }
        destination->children.reserve(source->children().size());
      };
  *receipt = RemovedSubtreeNodeReceipt();
  initialize_receipt(node, receipt);
  struct Frame {
    raw_ptr<const bookmarks::BookmarkNode> node;
    raw_ptr<RemovedSubtreeNodeReceipt> receipt;
    size_t next_child = 0;
  };
  std::vector<Frame> stack{{node, receipt, 0}};
  while (!stack.empty()) {
    Frame& frame = stack.back();
    if (frame.next_child >= frame.node->children().size()) {
      stack.pop_back();
      continue;
    }
    const bookmarks::BookmarkNode* child =
        frame.node->children()[frame.next_child++].get();
    frame.receipt->children.emplace_back();
    RemovedSubtreeNodeReceipt* child_receipt = &frame.receipt->children.back();
    initialize_receipt(child, child_receipt);
    stack.push_back({child, child_receipt, 0});
  }
  return true;
}

bool TangentSavedTabBridge::CollectRemovedFavoriteTabIds(
    const bookmarks::BookmarkNode* node,
    bool inside_favorites,
    size_t* visited,
    std::vector<std::string>* tab_ids) const {
  if (!node || !visited || !tab_ids) {
    return false;
  }
  struct Pending {
    raw_ptr<const bookmarks::BookmarkNode> node;
    bool inside_favorites = false;
  };
  std::vector<Pending> stack{{node, inside_favorites}};
  while (!stack.empty()) {
    if (*visited >= traversal_node_limit_) {
      LOG(ERROR) << "tangent-diag: favorite identity collection exceeds the "
                 << traversal_node_limit_ << "-node hostile-input ceiling";
      tab_ids->clear();
      return false;
    }
    Pending pending = stack.back();
    stack.pop_back();
    ++*visited;
    std::string favorite_tag;
    const bool now_inside_favorites =
        pending.inside_favorites ||
        (pending.node->is_folder() &&
         pending.node->GetMetaInfo(kFavoritesKey, &favorite_tag) &&
         favorite_tag == kFlagValue);
    if (now_inside_favorites && pending.node->is_url()) {
      const std::optional<base::Uuid> tab_id = TabUuidOf(pending.node);
      if (tab_id) {
        tab_ids->push_back(tab_id->AsLowercaseString());
      }
    }
    for (auto it = pending.node->children().rbegin();
         it != pending.node->children().rend(); ++it) {
      stack.push_back({it->get(), now_inside_favorites});
    }
  }
  return true;
}

void TangentSavedTabBridge::SetTraversalNodeLimitForTesting(size_t limit) {
  CHECK_IS_TEST();
  traversal_node_limit_ = limit;
}

bool TangentSavedTabBridge::RestoreExternalFavoriteRemoval(
    const RemovedFavoriteSubtreeReceipt& receipt) {
  if (!model_) {
    return false;
  }
  const bookmarks::BookmarkNode* parent = receipt.parent_is_other_node
                                              ? model_->other_node()
                                   : NodeByUuid(receipt.parent_id);
  if (!parent || !parent->is_folder() || NodeByUuid(receipt.root.node_id) ||
      receipt.old_index > parent->children().size()) {
    return false;
  }
  // The structural deletion was already observed. If the one live-demotion
  // transaction cannot commit, replay the complete recursive authority
  // receipt: identity, parent/index, content, synced metadata, timestamps,
  // descendant order, and every descendant UUID.
  base::AutoReset<bool> internal_add(&bookmark_mutation_in_progress_, true);
  const bookmarks::BookmarkNode* restored =
      RestoreRemovedSubtreeNode(parent, receipt.old_index, receipt.root);
  return restored && restored->uuid() == receipt.root.node_id &&
         restored->parent() == parent &&
         parent->GetIndexOf(restored) ==
             std::optional<size_t>(receipt.old_index);
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::RestoreRemovedSubtreeNode(
    const bookmarks::BookmarkNode* parent,
    size_t index,
    const RemovedSubtreeNodeReceipt& receipt) {
  const auto restore_one = [&](const bookmarks::BookmarkNode* destination,
                               size_t child_index,
          const RemovedSubtreeNodeReceipt& source)
      -> const bookmarks::BookmarkNode* {
    if (!destination || !destination->is_folder() ||
        child_index > destination->children().size() ||
        NodeByUuid(source.node_id)) {
      return nullptr;
    }
    const bookmarks::BookmarkNode* restored =
        source.is_url
            ? model_->AddURL(destination, child_index, source.title, source.url,
                             &source.meta_info, source.date_added,
                             source.node_id, /*added_by_user=*/false)
            : model_->AddFolder(destination, child_index, source.title,
                                &source.meta_info, source.date_added,
                                source.node_id);
    return restored && restored->uuid() == source.node_id &&
                   restored->parent() == destination &&
                   destination->GetIndexOf(restored) ==
                       std::optional<size_t>(child_index)
               ? restored
               : nullptr;
  };
  const bookmarks::BookmarkNode* restored_root =
      restore_one(parent, index, receipt);
  if (!restored_root) {
    return nullptr;
  }
  struct RestoreFrame {
    raw_ptr<const bookmarks::BookmarkNode> node;
    raw_ptr<const RemovedSubtreeNodeReceipt> receipt;
    size_t next_child = 0;
  };
  std::vector<RestoreFrame> stack{{restored_root, &receipt, 0}};
  while (!stack.empty()) {
    RestoreFrame& frame = stack.back();
    if (frame.next_child >= frame.receipt->children.size()) {
      if (!frame.receipt->is_url) {
        model_->SetDateFolderModified(frame.node,
                                      frame.receipt->date_folder_modified);
      }
      stack.pop_back();
      continue;
    }
    const size_t child_index = frame.next_child++;
    const RemovedSubtreeNodeReceipt& child_receipt =
        frame.receipt->children[child_index];
    const bookmarks::BookmarkNode* child =
        restore_one(frame.node, child_index, child_receipt);
    if (!child) {
      model_->Remove(restored_root,
                     bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
      return nullptr;
    }
    stack.push_back({child, &child_receipt, 0});
  }
  return restored_root;
}

bool TangentSavedTabBridge::RestoreExternalBookmarkMove(
    const base::Uuid& saved_id,
    const base::Uuid& old_parent_id,
    size_t old_index,
    const base::Uuid& expected_parent_id) {
  const bookmarks::BookmarkNode* node = NodeByUuid(saved_id);
  const bookmarks::BookmarkNode* old_parent = NodeByUuid(old_parent_id);
  const bookmarks::BookmarkNode* expected_parent =
      NodeByUuid(expected_parent_id);
  if (!node || !old_parent || !old_parent->is_folder() || !expected_parent ||
      node->parent() != expected_parent ||
      old_index > old_parent->children().size()) {
    return false;
  }
  // Rollback replays the exact observed parent/index receipt and marks the
  // observer feedback internal so it cannot start a second transaction. The
  // external-move barrier already spans this effect and every overlapping
  // receipt.
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, old_parent, old_index);
  const bool restored =
      node->parent() == old_parent &&
      old_parent->GetIndexOf(node) == std::optional<size_t>(old_index);
  return restored;
}

void TangentSavedTabBridge::BookmarkNodeChanged(
    const bookmarks::BookmarkNode* node) {
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (IsInTangentSubtree(node)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::OnWillChangeBookmarkMetaInfo(
    const bookmarks::BookmarkNode* node) {
  if (bookmark_mutation_in_progress_ || !node || !node->is_url() ||
      !IsInTangentSubtree(node)) {
    return;
  }
  PendingMetaInfoReceipt receipt;
  std::string old_tab_uuid;
  if (node->GetMetaInfo(kTabUuidKey, &old_tab_uuid)) {
    receipt.old_tab_uuid = std::move(old_tab_uuid);
  }
  receipt.was_favorite =
      LocationOf(node).kind == BoundaryLocation::Kind::kFavorites;
  pending_meta_info_receipts_[node->uuid()] = std::move(receipt);
}

void TangentSavedTabBridge::BookmarkMetaInfoChanged(
    const bookmarks::BookmarkNode* node) {
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (!node || !IsInTangentSubtree(node)) {
    return;
  }
  if (bookmark_mutation_in_progress_ || !node->is_url()) {
    NotifyChanged();
    return;
  }
  // Meta-info writes are an identity ingress just like node addition and
  // subtree moves. Deconflict the externally supplied value before the
  // favorite reconciliation receipt or any projection observes it.
  NormalizeNode(node);
  auto pending = pending_meta_info_receipts_.find(node->uuid());
  if (pending == pending_meta_info_receipts_.end()) {
    NotifyChanged();
    return;
  }
  PendingMetaInfoReceipt receipt = std::move(pending->second);
  pending_meta_info_receipts_.erase(pending);

  std::string current_tab_uuid;
  std::optional<std::string> expected_tab_uuid;
  if (node->GetMetaInfo(kTabUuidKey, &current_tab_uuid)) {
    expected_tab_uuid = current_tab_uuid;
  }
  if (!receipt.was_favorite || !receipt.old_tab_uuid ||
      *receipt.old_tab_uuid == expected_tab_uuid.value_or(std::string()) ||
      !base::Uuid::ParseLowercase(*receipt.old_tab_uuid).is_valid()) {
    NotifyChanged();
    return;
  }

  BeginExternalTransaction();
  base::Uuid old_tab_id = base::Uuid::ParseLowercase(*receipt.old_tab_uuid);
  // A hostile removal/invalid replacement still has to leave a valid unloaded
  // row identity after the old live favorite is demoted. Mint under the same
  // emission barrier before the transaction enters the workspace gateway.
  if (!expected_tab_uuid ||
      !base::Uuid::ParseLowercase(*expected_tab_uuid).is_valid()) {
    expected_tab_uuid = base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    model_->SetNodeMetaInfo(node, kTabUuidKey, *expected_tab_uuid);
  }
  TangentWorkspaceService::GetInstance()->DemoteFavoriteInstances(
      profile_key_, {old_tab_id.AsLowercaseString()},
      base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> bridge, base::Uuid node_id,
             std::string old_tab_uuid,
             std::optional<std::string> expected_tab_uuid,
             workspace::FavoriteMutationOutcome outcome) {
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(
                    &TangentSavedTabBridge::
                        CompleteExternalFavoriteIdentityChange,
                    bridge, node_id, std::move(old_tab_uuid),
                    std::move(expected_tab_uuid),
                    outcome == workspace::FavoriteMutationOutcome::kCommitted));
          },
          weak_factory_.GetWeakPtr(), node->uuid(),
          std::move(*receipt.old_tab_uuid), std::move(expected_tab_uuid)));
}

void TangentSavedTabBridge::CompleteExternalFavoriteIdentityChange(
    base::Uuid node_id,
    std::string old_tab_uuid,
    std::optional<std::string> expected_tab_uuid,
    bool committed) {
  if (!committed && !RestoreExternalFavoriteIdentityChange(
          node_id, old_tab_uuid, expected_tab_uuid)) {
    LOG(ERROR) << "tangent-diag: external favorite identity rollback failed "
                  "because its exact metadata receipt is stale "
               << node_id;
  }
  EndExternalTransaction();
}

bool TangentSavedTabBridge::RestoreExternalFavoriteIdentityChange(
    const base::Uuid& node_id,
    const std::string& old_tab_uuid,
    const std::optional<std::string>& expected_tab_uuid) {
  const bookmarks::BookmarkNode* node = NodeByUuid(node_id);
  if (!node || !node->is_url()) {
    return false;
  }
  std::string current;
  const std::optional<std::string> current_tab_uuid =
      node->GetMetaInfo(kTabUuidKey, &current)
          ? std::optional<std::string>(current)
          : std::nullopt;
  if (current_tab_uuid != expected_tab_uuid) {
    return false;
  }
  base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
  model_->SetNodeMetaInfo(node, kTabUuidKey, old_tab_uuid);
  std::string restored;
  return node->GetMetaInfo(kTabUuidKey, &restored) && restored == old_tab_uuid;
}

void TangentSavedTabBridge::BookmarkNodeFaviconChanged(
    const bookmarks::BookmarkNode* node) {
  // Saved-row favicons ride the favicon controller, not bookmark icons.
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupTaggedChild(
    const bookmarks::BookmarkNode* parent,
    const std::string& key,
    const std::string& value) const {
  FolderLookup result;
  if (!parent) {
    return result;
  }
  for (const auto& child : parent->children()) {
    std::string tag;
    if (!child->is_folder() || !child->GetMetaInfo(key, &tag) || tag != value) {
      continue;
    }
    // Duplicate tagged folders are corrupt input. Fail closed instead of
    // choosing by child order.
    if (result.state == LookupState::kFound) {
      return FolderLookup{LookupState::kConflict, nullptr};
    }
    result.state = LookupState::kFound;
    result.node = child.get();
  }
  return result;
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupRoot() const {
  if (!ready() || !model_) {
    return {};
  }
  return LookupTaggedChild(model_->other_node(), kRootKey, kFlagValue);
}

bool TangentSavedTabBridge::RefreshRootValidityAndNotify() {
  if (!ready()) {
    return false;
  }
  const FolderLookup root = LookupRoot();
  const bool valid = root.state == LookupState::kFound;
  if (valid == root_was_valid_) {
    return false;
  }
  root_was_valid_ = valid;
  projection_invalid_ = !valid || pending_external_transactions_ > 0;
  if (!valid) {
    LOG(ERROR) << "tangent-diag: tagged Tangent bookmark root was removed, "
                  "moved, or corrupted; publishing empty saved projection";
  } else {
    VLOG(1) << "tangent-diag: tagged Tangent bookmark root restored; "
               "republishing saved projection";
  }
  NotifyChanged();
  return true;
}

TangentSavedTabBridge::FolderLookup
TangentSavedTabBridge::LookupFavoritesFolder() const {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return root;
  }
  return LookupTaggedChild(root.node, kFavoritesKey, kFlagValue);
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupSpaceFolder(
    const base::Uuid& space_id) const {
  if (!space_id.is_valid()) {
    return {};
  }
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return root;
  }
  return LookupTaggedChild(root.node, kSpaceUuidKey,
                           space_id.AsLowercaseString());
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureRoot() {
  FolderLookup lookup = LookupRoot();
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  if (!ready() || !model_) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kRootKey] = kFlagValue;
  return model_->AddFolder(model_->other_node(),
                           model_->other_node()->children().size(), u"Tangent",
                           &meta_info);
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureFavoritesFolder() {
  FolderLookup lookup = LookupFavoritesFolder();
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  const bookmarks::BookmarkNode* root = EnsureRoot();
  if (!root) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kFavoritesKey] = kFlagValue;
  // Keep Favorites first for the human-readable chrome://bookmarks view;
  // authority order lives inside the folder, not among siblings.
  return model_->AddFolder(root, 0, u"Favorites", &meta_info);
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureSpaceFolder(
    const base::Uuid& space_id,
    const std::string& space_name) {
  if (!space_id.is_valid()) {
    return nullptr;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  const bookmarks::BookmarkNode* root = EnsureRoot();
  if (!root) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kSpaceUuidKey] = space_id.AsLowercaseString();
  const std::u16string title = base::UTF8ToUTF16(
      space_name.empty() ? space_id.AsLowercaseString() : space_name);
  return model_->AddFolder(root, root->children().size(), title, &meta_info);
}

bool TangentSavedTabBridge::IsInTangentSubtree(
    const bookmarks::BookmarkNode* node) const {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return false;
  }
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    if (current == root.node) {
      return true;
    }
  }
  return false;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeForSavedId(
    const base::Uuid& space_id,
    const base::Uuid& saved_id,
    bool* is_favorite) const {
  if (!ready() || !saved_id.is_valid() || !model_) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      saved_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        saved_id,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node || !node->is_url()) {
    return nullptr;
  }
  // Scope: the given space's folder subtree, or the profile's Favorites
  // folder (a favorite resolves from any of the profile's spaces).
  FolderLookup favorites = LookupFavoritesFolder();
  if (favorites.state == LookupState::kFound) {
    for (const bookmarks::BookmarkNode* current = node; current;
         current = current->parent()) {
      if (current == favorites.node) {
        *is_favorite = true;
        return node;
      }
    }
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  if (space.state == LookupState::kFound) {
    for (const bookmarks::BookmarkNode* current = node; current;
         current = current->parent()) {
      if (current == space.node) {
        *is_favorite = false;
        return node;
      }
    }
  }
  return nullptr;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeInSpaceTree(
    const base::Uuid& space_id,
    const base::Uuid& uuid) const {
  if (!ready() || !uuid.is_valid() || !model_) {
    return nullptr;
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  if (space.state != LookupState::kFound) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        uuid,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node || node == space.node) {
    return nullptr;
  }
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    if (current == space.node) {
      return node;
    }
  }
  return nullptr;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeByUuid(
    const base::Uuid& uuid) const {
  if (!ready() || !uuid.is_valid() || !model_) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  return node ? node
              : model_->GetNodeByUuid(
                    uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                              kLocalOrSyncableNodes);
}

// static
TangentSavedTabBridge::Row TangentSavedTabBridge::MakeRow(
    const bookmarks::BookmarkNode* node,
    bool is_favorite) {
  Row row;
  row.saved_id = node->uuid();
  row.is_folder = node->is_folder();
  if (!row.is_folder) {
    row.tab_id = TabUuidOf(node).value_or(base::Uuid());
    row.url = node->url();
  }
  if (row.is_folder) {
    node->GetMetaInfo(kIconKey, &row.icon);
  }
  row.title = node->GetTitle();
  row.is_favorite = is_favorite;
  return row;
}

bool TangentSavedTabBridge::AppendRowsDepthFirst(
    const bookmarks::BookmarkNode* folder,
    bool is_favorite,
    bool emit_folders,
    int depth,
    std::vector<Row>* rows) const {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false, depth,
                                &nodes)) {
    return false;
  }
  for (const TraversedBookmarkNode& pending : nodes) {
    if (pending.node->is_url()) {
      Row row = MakeRow(pending.node, is_favorite);
      row.depth = emit_folders ? pending.depth : 0;
      rows->push_back(std::move(row));
    } else if (pending.node->is_folder()) {
      if (emit_folders) {
        Row row = MakeRow(pending.node, is_favorite);
        row.depth = pending.depth;
        rows->push_back(std::move(row));
      }
    }
  }
  return true;
}

bool TangentSavedTabBridge::CollectTabIdMatches(
    const bookmarks::BookmarkNode* folder,
    const base::Uuid& tab_id,
    bool is_favorite,
    std::vector<std::pair<const bookmarks::BookmarkNode*, bool>>* matches)
    const {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return false;
  }
  for (const TraversedBookmarkNode& pending : nodes) {
    if (pending.node->is_url()) {
      if (TabUuidOf(pending.node) == std::optional<base::Uuid>(tab_id)) {
        matches->emplace_back(pending.node, is_favorite);
      }
    }
  }
  return true;
}

void TangentSavedTabBridge::NormalizeSubtree() {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return;
  }
  NormalizeNode(root.node);
}

void TangentSavedTabBridge::NormalizeNode(const bookmarks::BookmarkNode* node) {
  if (!ready() || !model_ || !node) {
    return;
  }
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(root.node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    LOG(ERROR) << "tangent-diag: saved bookmark normalization rejected "
                  "before mutation because the profile tree exceeds its work "
                  "ceiling";
    return;
  }

  auto incoming_begin = std::find_if(
      nodes.begin(), nodes.end(), [node](const TraversedBookmarkNode& pending) {
        return pending.node == node;
      });
  if (incoming_begin == nodes.end()) {
    return;
  }
  auto incoming_end = std::next(incoming_begin);
  while (incoming_end != nodes.end() &&
         incoming_end->depth > incoming_begin->depth) {
    ++incoming_end;
  }

  std::set<std::string> claimed;
  auto collect_existing = [&claimed](auto begin, auto end) {
    for (auto it = begin; it != end; ++it) {
      if (!it->node->is_url()) {
        continue;
      }
      const std::optional<base::Uuid> tab_id = TabUuidOf(it->node);
      if (tab_id) {
        claimed.insert(tab_id->AsLowercaseString());
      }
    }
  };
  collect_existing(nodes.begin(), incoming_begin);
  collect_existing(incoming_end, nodes.end());

  std::vector<std::pair<const bookmarks::BookmarkNode*, std::string>>
      replacements;
  for (auto it = incoming_begin; it != incoming_end; ++it) {
    if (!it->node->is_url()) {
      continue;
    }
    const std::optional<base::Uuid> tab_id = TabUuidOf(it->node);
    if (tab_id && claimed.insert(tab_id->AsLowercaseString()).second) {
      continue;
    }
    std::string replacement;
    do {
      replacement = base::Uuid::GenerateRandomV4().AsLowercaseString();
    } while (!claimed.insert(replacement).second);
    replacements.emplace_back(it->node, std::move(replacement));
  }
  if (replacements.empty()) {
    return;
  }

  // BookmarkModel observers are synchronous. Hold one emission barrier while
  // replacing every hostile identity so no observer can see a partially
  // normalized subtree.
  BeginProjectionSuppression();
  {
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    for (const auto& [replacement_node, replacement] : replacements) {
      model_->SetNodeMetaInfo(replacement_node, kTabUuidKey, replacement);
      std::string actual;
      if (!replacement_node->GetMetaInfo(kTabUuidKey, &actual) ||
          actual != replacement) {
        projection_invalid_ = true;
        LOG(ERROR) << "tangent-diag: failed to verify saved-tab identity "
                      "normalization";
      }
    }
  }
  EndProjectionSuppression();
}

void TangentSavedTabBridge::BeginExternalTransaction() {
  if (pending_external_transactions_++ == 0) {
    BeginProjectionSuppression();
  }
  projection_invalid_ = true;
}

void TangentSavedTabBridge::EndExternalTransaction() {
  CHECK_GT(pending_external_transactions_, 0u);
  --pending_external_transactions_;
  projection_invalid_ = !root_was_valid_ || pending_external_transactions_ > 0;
  NotifyChanged();
  if (pending_external_transactions_ == 0) {
    EndProjectionSuppression();
  }
}

void TangentSavedTabBridge::BeginProjectionSuppression() {
  ++projection_suppression_depth_;
}

void TangentSavedTabBridge::EndProjectionSuppression() {
  CHECK_GT(projection_suppression_depth_, 0);
  --projection_suppression_depth_;
  if (projection_suppression_depth_ == 0 && projection_pending_) {
    projection_pending_ = false;
    NotifyChanged();
  }
}

void TangentSavedTabBridge::NotifyChanged() {
  if (!ready()) {
    return;
  }
  if (projection_suppression_depth_ > 0) {
    projection_pending_ = true;
    return;
  }
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsChanged(this);
  }
}

}  // namespace tangent
