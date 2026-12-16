// Copyright 2026 The Tangent Authors
namespace {
using ZoomMap = content::HostZoomMap;
using SessionModel = content_settings::mojom::SessionModel;

// Only durable, user-selected rules scoped to one secure origin. Never
// transport device grants, temporary permissions, enterprise rules or
// wildcards.
struct SitePermission {
  const char* name;
  ContentSettingsType type;
};
constexpr SitePermission kSitePermissions[] = {
    {"notifications", ContentSettingsType::NOTIFICATIONS},
    {"camera", ContentSettingsType::MEDIASTREAM_CAMERA},
    {"microphone", ContentSettingsType::MEDIASTREAM_MIC},
};

bool SecureOrigin(const GURL& url) {
  return url.is_valid() && url.SchemeIs("https") && !url.has_username() &&
         !url.has_password() && url == url::Origin::Create(url).GetURL();
}

bool UserRule(HostContentSettingsMap* settings,
              const GURL& origin,
              ContentSettingsType type) {
  content_settings::SettingInfo info;
  settings->GetContentSetting(origin, origin, type, &info);
  return info.source == content_settings::SettingSource::kUser &&
         info.metadata.session_model() == SessionModel::DURABLE &&
         info.metadata.expiration().is_null() &&
         (info.primary_pattern == ContentSettingsPattern::Wildcard() ||
          info.primary_pattern ==
              ContentSettingsPattern::FromURLNoWildcard(origin)) &&
         info.secondary_pattern == ContentSettingsPattern::Wildcard();
}

NSString* ZoomKey(const std::string& host) {
  if (host.empty() || host.size() > 253 ||
      host.find_first_not_of("abcdefghijklmnopqrstuvwxyz0123456789.-") !=
          std::string::npos ||
      GURL("https://" + host + "/").host() != host)
    return nil;
  return SysUTF8ToNSString("zoom\n" + host);
}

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

// Track explicit model notifications between snapshots. Permissions and
// engines hidden by policy must never be interpreted as local resets.
class SyncSites final : public base::SupportsUserData::Data,
                        public content_settings::Observer,
                        public TemplateURLServiceObserver {
 public:
  static SyncSites* Get(Profile* profile) {
    static const char key = 0;
    auto* self = static_cast<SyncSites*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncSites>(profile);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }
  explicit SyncSites(Profile* profile) {
    if (auto* map = ZoomMap::GetDefaultForBrowserContext(profile)) {
      zoom_subscription_ = map->AddZoomLevelChangedCallback(
          base::BindRepeating(&SyncSites::ZoomChanged, base::Unretained(this),
                              base::Unretained(map)));
    }
    if (auto* settings =
            HostContentSettingsMapFactory::GetForProfile(profile)) {
      settings_ = settings->GetWeakPtr();
      settings_->AddObserver(this);
    }
    if (auto* service = TemplateURLServiceFactory::GetForProfile(profile)) {
      search_.Observe(service);
      service->Load();
    }
  }
  ~SyncSites() override {
    if (settings_)
      settings_->RemoveObserver(this);
  }

  void Read(Profile* profile,
            NSMutableDictionary* output,
            NSMutableDictionary* removed) {
    if (auto* map = ZoomMap::GetDefaultForBrowserContext(profile)) {
      NSMutableDictionary* values = [NSMutableDictionary dictionary];
      for (const auto& level : map->GetAllZoomLevels()) {
        if (level.mode != ZoomMap::ZOOM_CHANGED_FOR_HOST)
          continue;
        if (NSString* key = ZoomKey(level.host))
          values[key] = @(std::lround(
              100 * blink::ZoomLevelToZoomFactor(level.zoom_level)));
      }
      output[@"site-setting/zoom"] = values;
      removed[@"site-setting/zoom"] = Copy(zoom_resets_);
    }
    if (settings_) {
      NSMutableDictionary* rules = [NSMutableDictionary dictionary];
      for (const auto& permission : kSitePermissions) {
        for (const auto& rule : settings_->GetSettingsForOneType(
                 permission.type, SessionModel::DURABLE)) {
          if (rule.incognito ||
              rule.source != content_settings::ProviderType::kPrefProvider ||
              !rule.metadata.expiration().is_null() ||
              rule.secondary_pattern != ContentSettingsPattern::Wildcard())
            continue;
          GURL origin(rule.primary_pattern.ToString());
          if (!SecureOrigin(origin) ||
              rule.primary_pattern !=
                  ContentSettingsPattern::FromURLNoWildcard(origin) ||
              !UserRule(settings_.get(), origin, permission.type))
            continue;
          // Chromium spells default ports explicitly in content patterns.
          // On the wire all participants use a canonical origin.
          const auto site = url::Origin::Create(origin).Serialize();
          auto state = rule.GetContentSetting();
          if (state != CONTENT_SETTING_ALLOW && state != CONTENT_SETTING_BLOCK)
            continue;
          auto* key = SysUTF8ToNSString(std::string(permission.name) + "\n" +
                                        site + "\n*");
          rules[key] = @{
            @"state" : state == CONTENT_SETTING_ALLOW ? @"allow" : @"block"
          };
        }
      }
      output[@"permission"] = rules;
      removed[@"permission"] = Copy(permission_resets_);
      rules_ = rules;
    }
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

  void Apply(Profile* profile, NSDictionary* before, NSDictionary* action) {
    NSString* part = action[@"part"];
    NSString* key = action[@"key"];
    id value = action[@"value"];
    if (!Text(key))
      return;
    if ([part isEqual:@"observedExtra"]) {
      NSArray* observed = before[@"removed"][key];
      if (!observed)
        return;
      if ([key isEqual:@"site-setting/zoom"])
        [zoom_resets_ removeObjectsInArray:observed];
      if ([key isEqual:@"permission"])
        [permission_resets_ removeObjectsInArray:observed];
      if ([key isEqual:@"search"])
        [search_resets_ removeObjectsInArray:observed];
      return;
    }
    if (!before[part] || (value == NSNull.null && !before[part][key]))
      return;
    base::AutoReset<bool> applying(&applying_, true);
    if ([part isEqual:@"site-setting/zoom"] && [key hasPrefix:@"zoom\n"]) {
      auto* map = ZoomMap::GetDefaultForBrowserContext(profile);
      auto host = SysNSStringToUTF8([key substringFromIndex:5]);
      if (!map || ![ZoomKey(host) isEqual:key])
        return;
      if (value == NSNull.null)
        map->SetZoomLevelForHost(host, map->GetDefaultZoomLevel());
      else if ([value isKindOfClass:NSNumber.class] && [value intValue] >= 25 &&
               [value intValue] <= 500)
        map->SetZoomLevelForHost(
            host, blink::ZoomFactorToZoomLevel([value doubleValue] / 100.0));
    } else if ([part isEqual:@"permission"] && settings_) {
      NSArray<NSString*>* fields = [key componentsSeparatedByString:@"\n"];
      if (fields.count != 3 || ![fields[2] isEqual:@"*"])
        return;
      GURL origin(SysNSStringToUTF8(fields[1]));
      if (!SecureOrigin(origin))
        return;
      auto pattern = ContentSettingsPattern::FromURLNoWildcard(origin);
      if (url::Origin::Create(origin).Serialize() !=
          SysNSStringToUTF8(fields[1]))
        return;
      for (const auto& permission : kSitePermissions) {
        if (![fields[0] isEqual:SysUTF8ToNSString(permission.name)] ||
            !UserRule(settings_.get(), origin, permission.type))
          continue;
        ContentSetting state = CONTENT_SETTING_DEFAULT;
        if (value != NSNull.null) {
          if (![value isKindOfClass:NSDictionary.class])
            return;
          if ([value[@"state"] isEqual:@"allow"])
            state = CONTENT_SETTING_ALLOW;
          else if ([value[@"state"] isEqual:@"block"])
            state = CONTENT_SETTING_BLOCK;
          else
            return;
        }
        settings_->SetContentSettingCustomScope(
            pattern, ContentSettingsPattern::Wildcard(), permission.type,
            state);
      }
    } else if ([part isEqual:@"search"] && UUID(key) && search_.IsObserving() &&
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
  void OnContentSettingChanged(const ContentSettingsPattern& primary,
                               const ContentSettingsPattern& secondary,
                               ContentSettingsTypeSet types) override {
    if (!settings_ || applying_ ||
        secondary != ContentSettingsPattern::Wildcard())
      return;
    GURL origin(primary.ToString());
    if (!SecureOrigin(origin) ||
        primary != ContentSettingsPattern::FromURLNoWildcard(origin))
      return;
    const auto site = url::Origin::Create(origin).Serialize();
    for (const auto& permission : kSitePermissions) {
      if (!types.Contains(permission.type))
        continue;
      NSString* key =
          SysUTF8ToNSString(std::string(permission.name) + "\n" + site + "\n*");
      if (!rules_[key])
        continue;
      content_settings::SettingInfo info;
      settings_->GetContentSetting(origin, origin, permission.type, &info);
      if (info.source == content_settings::SettingSource::kUser &&
          info.primary_pattern == ContentSettingsPattern::Wildcard())
        [permission_resets_ addObject:key];
    }
  }

 private:
  void ZoomChanged(ZoomMap* map, const ZoomMap::ZoomLevelChange& change) {
    if (applying_ || change.mode != ZoomMap::ZOOM_CHANGED_FOR_HOST)
      return;
    if (auto* key = ZoomKey(change.host)) {
      if (!map->HasZoomLevel("", change.host))
        [zoom_resets_ addObject:key];
      else
        [zoom_resets_ removeObject:key];
    }
  }
  bool applying_ = false;
  base::CallbackListSubscription zoom_subscription_;
  base::WeakPtr<HostContentSettingsMap> settings_;
  base::ScopedObservation<TemplateURLService, TemplateURLServiceObserver>
      search_{this};
  NSDictionary* __strong rules_ = nil;
  NSDictionary* __strong engines_ = nil;
  NSMutableOrderedSet* __strong zoom_resets_ = [NSMutableOrderedSet orderedSet];
  NSMutableOrderedSet* __strong permission_resets_ =
      [NSMutableOrderedSet orderedSet];
  NSMutableOrderedSet* __strong search_resets_ =
      [NSMutableOrderedSet orderedSet];
};
}  // namespace
