// Copyright 2026 The Tangent Authors
namespace {
bool SyncableSearch(const TemplateURL* engine) {
  if (!engine || engine->type() != TemplateURL::NORMAL ||
      engine->CreatedByPolicy() || engine->CreatedByRegulatoryProgram() ||
      engine->safe_for_autoreplace() || engine->prepopulate_id() ||
      engine->data().starter_pack_id ||
      !engine->search_url_post_params().empty() ||
      !base::Uuid::ParseLowercase(engine->sync_guid()).is_valid())
    return false;
  GURL url(engine->url());
  return url.is_valid() && url.SchemeIs("https") && !url.has_username() &&
         !url.has_password() &&
         engine->url().find("{searchTerms}") != std::string::npos;
}

class SyncSearch final : public base::SupportsUserData::Data,
                         public TemplateURLServiceObserver {
 public:
  static SyncSearch* Get(Profile* profile) {
    static const char key = 0;
    auto* self = static_cast<SyncSearch*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncSearch>(profile);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }
  explicit SyncSearch(Profile* profile) {
    if (auto* service = TemplateURLServiceFactory::GetForProfile(profile)) {
      search_.Observe(service);
      service->Load();
    }
  }

  void Read(NSMutableDictionary* output, NSMutableDictionary* removed) {
    if (search_.IsObserving() && search_.GetSource()->loaded()) {
      NSMutableDictionary* engines = [NSMutableDictionary dictionary];
      for (const TemplateURL* engine : search_.GetSource()->GetTemplateURLs()) {
        if (SyncableSearch(engine)) {
          engines[SysUTF8ToNSString(engine->sync_guid())] = @{
            @"keyword" : base::SysUTF16ToNSString(engine->keyword()),
            @"title" : base::SysUTF16ToNSString(engine->short_name()),
            @"url" : SysUTF8ToNSString(engine->url())
          };
        }
      }
      output[@"search"] = engines;
      removed[@"search"] = Copy(search_resets_);
      engines_ = engines;
    }
  }

  void Apply(NSDictionary* before, NSDictionary* action) {
    NSString* part = action[@"part"];
    NSString* key = action[@"key"];
    id value = action[@"value"];
    if (!Text(key))
      return;
    if ([part isEqual:@"observedExtra"]) {
      NSArray* observed = before[@"removed"][key];
      if (!observed)
        return;
      if ([key isEqual:@"search"])
        [search_resets_ removeObjectsInArray:observed];
      return;
    }
    if (!before[part] || (value == NSNull.null && !before[part][key]))
      return;
    base::AutoReset<bool> applying(&applying_, true);
    if ([part isEqual:@"search"] && UUID(key) && search_.IsObserving() &&
        search_.GetSource()->loaded()) {
      auto* service = search_.GetSource();
      auto* current = service->GetTemplateURLForGUID(SysNSStringToUTF8(key));
      if (current && (!SyncableSearch(current) ||
                      current == service->GetDefaultSearchProvider()))
        return;
      if (value == NSNull.null) {
        if (current)
          service->Remove(current);
        return;
      }
      if (![value isKindOfClass:NSDictionary.class] ||
          !Text(value[@"keyword"]) || !Text(value[@"title"]) ||
          !Text(value[@"url"]))
        return;
      TemplateURLData data;
      data.SetKeyword(base::SysNSStringToUTF16(value[@"keyword"]));
      data.SetShortName(base::SysNSStringToUTF16(value[@"title"]));
      data.SetURL(SysNSStringToUTF8(value[@"url"]));
      data.sync_guid = SysNSStringToUTF8(key);
      data.safe_for_autoreplace = false;
      auto candidate = std::make_unique<TemplateURL>(data);
      auto* existing = service->GetTemplateURLForKeyword(data.keyword());
      if ((existing && existing != current) ||
          !SyncableSearch(candidate.get()) ||
          !candidate->url_ref().SupportsReplacement(
              service->search_terms_data()))
        return;
      if (current)
        service->ResetTemplateURL(current, data.short_name(), data.keyword(),
                                  data.url());
      else
        service->Add(std::move(candidate));
    }
  }

  void OnTemplateURLServiceShuttingDown() override { search_.Reset(); }
  void OnTemplateURLServiceChanged() override {
    if (applying_ || !search_.IsObserving() || !search_.GetSource()->loaded())
      return;
    for (NSString* key in engines_) {
      if (!search_.GetSource()->GetTemplateURLForGUID(SysNSStringToUTF8(key)))
        [search_resets_ addObject:key];
    }
  }

 private:
  bool applying_ = false;
  base::ScopedObservation<TemplateURLService, TemplateURLServiceObserver>
      search_{this};
  NSDictionary* __strong engines_ = nil;
  NSMutableOrderedSet* __strong search_resets_ =
      [NSMutableOrderedSet orderedSet];
};
}  // namespace
