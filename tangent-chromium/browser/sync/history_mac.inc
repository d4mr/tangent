// Copyright 2026 The Tangent Authors
namespace {
// Query the regular profile's HistoryService asynchronously. A query that races
// an observer notification is discarded. Only explicit deletion notifications
// produce directives, never expiration or missing query results.
class SyncHistory final : public base::SupportsUserData::Data,
                          public history::HistoryServiceObserver {
 public:
  static SyncHistory* Get(Profile* profile) {
    static const char key = 0;
    auto* service = HistoryServiceFactory::GetForProfile(
        profile, ServiceAccessType::IMPLICIT_ACCESS);
    if (!service)
      return nullptr;
    auto* self = static_cast<SyncHistory*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncHistory>();
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    if (!self->watch_.IsObserving())
      self->watch_.Observe(service);
    return self;
  }

  NSDictionary* Read() {
    if (dirty_ && !loading_) {
      loading_ = true;
      dirty_ = false;
      history::QueryOptions options;
      options.begin_time = base::Time::Now() - base::Days(90);
      options.duplicate_policy = history::QueryOptions::KEEP_ALL_DUPLICATES;
      watch_.GetSource()->QueryHistory(
          u"", options,
          base::BindOnce(&SyncHistory::Loaded, weak_.GetWeakPtr()), &tracker_);
    }
    if (loading_)
      return nil;
    if (!rows_)
      return @{};
    return @{@"rows" : rows_, @"removed" : [removed_ copy]};
  }

  void Apply(NSDictionary* action) {
    if (loading_ || dirty_)
      return;
    if ([action[@"refresh"] boolValue]) {
      dirty_ = true;
      return;
    }
    if (!rows_)
      return;
    [removed_ removeAllObjects];
    rows_ = nil;
    auto* service = watch_.GetSource();
    for (NSString* operation in @[ @"remove", @"add" ]) {
      for (NSDictionary* row in action[operation]) {
        GURL url(SysNSStringToUTF8(row[@"url"]));
        if (!Eligible(url))
          continue;
        auto at = base::Time::FromMillisecondsSinceUnixEpoch(
            [row[@"at"] longLongValue]);
        if (at < base::Time::Now() - base::Days(90) || at > base::Time::Now())
          continue;
        if ([operation isEqual:@"remove"]) {
          // A remote directive can expire only a single visible URL and
          // millisecond that was in our own query. Never an open-ended range.
          service->ExpireHistoryBetween({url}, std::nullopt, at,
                                        at + base::Milliseconds(1), false,
                                        base::DoNothing(), &tracker_);
        } else {
          service->AddPage(url, at, history::SOURCE_SYNCED);
        }
        dirty_ = true;
      }
    }
  }

  void OnURLVisited(history::HistoryService*,
                    const history::VisitedURLInfo&) override {
    dirty_ = true;
  }
  void OnHistoryDeletions(history::HistoryService*,
                          const history::DeletionInfo& info) override {
    dirty_ = true;
    if (info.is_from_expiration() ||
        info.deletion_reason() ==
            history::DeletionInfo::Reason::kDeleteAllForeignVisits)
      return;
    const auto now = base::Time::Now();
    auto record = [&](NSDictionary* value) {
      [removed_ addObject:@{
        @"id" : SysUTF8ToNSString(
            base::Uuid::GenerateRandomV4().AsLowercaseString()),
        @"time" : @(Millis(now)),
        @"value" : value
      }];
    };
    const auto& range = info.time_range();
    if (range.IsValid()) {
      if (info.restrict_urls() && !info.restrict_urls()->empty())
        return;
      const auto from = std::max(now - base::Days(90), range.begin());
      const auto end = range.end().is_null() ? now : std::min(range.end(), now);
      if (from < end)
        record(@{
          @"from" : @(Millis(from)),
          @"to" : @(Millis(end - base::Microseconds(1)))
        });
    } else {
      for (const auto& deleted : info.deleted_rows()) {
        if (Eligible(deleted.url()))
          record(@{@"url" : SysUTF8ToNSString(deleted.url().spec())});
      }
    }
  }
  void HistoryServiceBeingDeleted(history::HistoryService*) override {
    weak_.InvalidateWeakPtrs();
    tracker_.TryCancelAll();
    watch_.Reset();
    rows_ = nil;
    loading_ = false;
    dirty_ = true;
  }

 private:
  static int64_t Millis(base::Time at) {
    return (at - base::Time::UnixEpoch()).InMilliseconds();
  }
  static bool Eligible(const GURL& url) {
    return url.SchemeIsHTTPOrHTTPS() && !url.has_username() &&
           !url.has_password() && url.spec().size() <= 8192;
  }
  void Loaded(history::QueryResults results) {
    loading_ = false;
    if (dirty_)
      return;
    NSMutableArray* rows = [NSMutableArray array];
    for (const auto& result : results) {
      if (Eligible(result.url())) {
        [rows addObject:@{
          @"url" : SysUTF8ToNSString(result.url().spec()),
          @"title" : base::SysUTF16ToNSString(result.title()),
          @"at" : @(Millis(result.visit_time()))
        }];
      }
    }
    rows_ = rows;
  }
  base::ScopedObservation<history::HistoryService,
                          history::HistoryServiceObserver>
      watch_{this};
  base::CancelableTaskTracker tracker_;
  bool dirty_ = true;
  bool loading_ = false;
  NSArray* __strong rows_ = nil;
  NSMutableArray* __strong removed_ = [NSMutableArray array];
  base::WeakPtrFactory<SyncHistory> weak_{this};
};
}  // namespace
