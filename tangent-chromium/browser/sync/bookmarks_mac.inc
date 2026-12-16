// Copyright 2026 The Tangent Authors
namespace {
using MarkNode = bookmarks::BookmarkNode;
using MarkModel = bookmarks::BookmarkModel;
using base::SysNSStringToUTF8;
using base::SysUTF8ToNSString;
using tangent::TangentSavedTabBridge;

constexpr const char* kRoots[] = {"tangent.root", "tangent.favorites",
                                  "tangent.space_uuid"};
constexpr const char* kMarkFields[] = {"tangent.icon", "tangent.split.layout",
                                       "tangent.split.ratio"};
bool IsContainer(const MarkNode* node) {
  std::string unused;
  for (auto* field : kRoots)
    if (node->GetMetaInfo(field, &unused))
      return true;
  return false;
}
NSString* MarkId(const MarkNode* node) {
  return SysUTF8ToNSString(node->uuid().AsLowercaseString());
}

// The profile owns this observer. A model change invalidates the cached
// snapshot. Only actual removals, never a failed load, produce tombstones.
class SyncBookmarks final : public base::SupportsUserData::Data,
                            public bookmarks::BaseBookmarkModelObserver {
 public:
  static SyncBookmarks* Get(Profile* profile) {
    static const char key = 0;
    auto* model = BookmarkModelFactory::GetForBrowserContext(profile);
    if (!model || !model->loaded() ||
        TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed())
      return nullptr;
    auto* self = static_cast<SyncBookmarks*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncBookmarks>();
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    if (!self->watch_.IsObserving())
      self->watch_.Observe(model);
    return self;
  }

  void BookmarkModelChanged() override { rows_ = nil; }
  void BookmarkMetaInfoChanged(const MarkNode*) override { rows_ = nil; }
  void BookmarkModelBeingDeleted() override {
    watch_.Reset();
    rows_ = nil;
  }
  void BookmarkNodeRemoved(const MarkNode*,
                           size_t,
                           const MarkNode* node,
                           const std::set<GURL>&,
                           const base::Location&) override {
    rows_ = nil;
    std::vector<const MarkNode*> stack{node};
    while (!stack.empty()) {
      auto* item = stack.back();
      stack.pop_back();
      if (!IsContainer(item))
        [removed_ addObject:MarkId(item)];
      for (const auto& child : item->children())
        stack.push_back(child.get());
    }
  }
  void BookmarkAllUserNodesRemoved(const std::set<GURL>&,
                                   const base::Location&) override {
    for (NSArray* pair in rows_)
      [removed_ addObject:pair[0]];
    rows_ = nil;
  }
  void Observed(NSArray* ids) {
    receipt_ = nil;
    if (ids)
      [removed_ removeObjectsInArray:ids];
  }

  NSDictionary* Read() {
    if (!rows_) {
      auto* model = watch_.GetSource();
      NSMutableArray* rows = [NSMutableArray array];
      std::vector<const MarkNode*> stack{model->bookmark_bar_node(),
                                         model->other_node(),
                                         model->mobile_node()};
      while (!stack.empty()) {
        auto* parent = stack.back();
        stack.pop_back();
        if (!parent)
          continue;
        for (const auto& child : parent->children()) {
          auto* node = child.get();
          NSMutableDictionary* meta = [NSMutableDictionary dictionary];
          auto copy = [&](const char* field) {
            std::string text;
            if (node->GetMetaInfo(field, &text))
              meta[SysUTF8ToNSString(field)] = SysUTF8ToNSString(text);
          };
          for (auto* key : kRoots)
            copy(key);
          for (auto* key : kMarkFields)
            copy(key);
          NSMutableDictionary* value = [@{
            @"parent" : MarkId(parent),
            @"title" : base::SysUTF16ToNSString(node->GetTitle()),
            @"meta" : meta
          } mutableCopy];
          if (node->is_url())
            value[@"url"] = SysUTF8ToNSString(node->url().spec());
          else
            stack.push_back(node);
          [rows addObject:@[ MarkId(node), value ]];
        }
      }
      rows_ = rows;
    }
    if (receipt_ && receipt_ != rows_)
      return @{
        @"rows" : rows_,
        @"receipt" : receipt_,
        @"removed" : removed_.array
      };
    return @{@"rows" : rows_, @"removed" : removed_.array};
  }

  void Apply(Profile* profile, NSDictionary* action, NSArray* spaces) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    if (!bridge || !bridge->ready())
      return;
    if ([action[@"part"] isEqual:@"roots"]) {
      if ([action[@"favorites"] boolValue])
        bridge->EnsureSyncFolder(std::nullopt, "");
      for (NSArray* pair in spaces) {
        if ([action[@"spaces"] containsObject:pair[0]] &&
            [pair[1][@"profile"] isEqual:action[@"id"]])
          bridge->EnsureSyncFolder(
              base::Uuid::ParseLowercase(SysNSStringToUTF8(pair[0])),
              SysNSStringToUTF8(pair[1][@"title"]));
      }
      return;
    }
    auto* model = watch_.GetSource();
    auto find = [&](NSString* name) -> const MarkNode* {
      if (!UUID(name))
        return nullptr;
      return model->GetNodeByUuid(
          base::Uuid::ParseLowercase(SysNSStringToUTF8(name)),
          MarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
    };
    // Resolve parent-before-child even when the wire order is arbitrary.
    NSDictionary* rows = action[@"rows"];
    NSMutableSet* pending = [NSMutableSet setWithArray:rows.allKeys];
    while (pending.count) {
      NSUInteger count = pending.count;
      for (NSString* name in pending.allObjects) {
        NSDictionary* row = rows[name];
        if (row == (id)NSNull.null || !UUID(name))
          continue;
        auto* parent = find(row[@"parent"]);
        auto* node = find(name);
        if (!parent || !parent->is_folder() || parent->is_root() ||
            (node && (node->is_permanent_node() || IsContainer(node) ||
                      node == parent || parent->HasAncestor(node))))
          continue;
        std::string unused;
        if (parent->GetMetaInfo("tangent.root", &unused))
          continue;
        auto uuid = base::Uuid::ParseLowercase(SysNSStringToUTF8(name));
        auto title = base::SysNSStringToUTF16(row[@"title"]);
        bool link = row[@"url"] != nil;
        GURL url(link ? SysNSStringToUTF8(row[@"url"]) : "");
        if ((link && !url.SchemeIsHTTPOrHTTPS()) ||
            (node && node->is_url() != link))
          continue;
        if (!node) {
          MarkNode::MetaInfoMap meta;
          for (auto* ancestor = parent; link && ancestor;
               ancestor = ancestor->parent()) {
            if (IsContainer(ancestor)) {
              meta["tangent.tab_uuid"] =
                  base::Uuid::GenerateRandomV4().AsLowercaseString();
              break;
            }
          }
          auto end = parent->children().size();
          if (link)
            model->AddURL(parent, end, title, url, &meta, std::nullopt, uuid);
          else
            model->AddFolder(parent, end, title, &meta, std::nullopt, uuid);
        } else if (node->parent() != parent) {
          model->Move(node, parent, parent->children().size());
        }
        constexpr auto source = bookmarks::metrics::BookmarkEditSource::kOther;
        if ((node = find(name)) && node->GetTitle() != title)
          model->SetTitle(node, title, source);
        if (link && (node = find(name)) && node->url() != url)
          model->SetURL(node, url, source);
        for (auto* key : kMarkFields) {
          if (!(node = find(name)))
            break;
          NSString* text = row[@"meta"][SysUTF8ToNSString(key)];
          std::string old;
          bool had = node->GetMetaInfo(key, &old);
          if (text && (!had || old != SysNSStringToUTF8(text)))
            model->SetNodeMetaInfo(node, key, SysNSStringToUTF8(text));
          else if (!text && had)
            model->DeleteNodeMetaInfo(node, key);
        }
        [pending removeObject:name];
      }
      if (pending.count == count)
        break;
    }
    // Only explicitly deleted, empty rows are safe to remove. Never cascade
    // through a folder containing a new child or delete a container.
    while (pending.count) {
      NSUInteger count = pending.count;
      for (NSString* name in pending.allObjects) {
        auto* node = find(name);
        if (rows[name] == NSNull.null && node && !node->is_permanent_node() &&
            !IsContainer(node) && node->children().empty()) {
          model->Remove(node, bookmarks::metrics::BookmarkEditSource::kOther,
                        FROM_HERE);
          [pending removeObject:name];
        }
      }
      if (pending.count == count)
        break;
    }
    for (NSString* key in action[@"order"]) {
      NSArray* ids = action[@"order"][key];
      for (NSUInteger i = 0; i < ids.count; ++i) {
        auto* parent = find(key);
        auto* node = find(ids[i]);
        if (!parent || !node || node->parent() != parent ||
            parent->children().size() != ids.count)
          break;
        auto index = parent->GetIndexOf(node);
        if (index && *index > i)
          model->Move(node, parent, i);
      }
    }
    // Read back on the same turn. A rename between this write and the next
    // tick is a new local edit, not a failure to store the remote title.
    receipt_ = Read()[@"rows"];
  }

 private:
  base::ScopedObservation<MarkModel, bookmarks::BookmarkModelObserver> watch_{
      this};
  NSArray* __strong rows_ = nil;
  NSArray* __strong receipt_ = nil;
  NSMutableOrderedSet* __strong removed_ = [NSMutableOrderedSet orderedSet];
};
}  // namespace
