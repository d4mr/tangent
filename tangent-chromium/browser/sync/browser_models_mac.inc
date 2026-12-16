// Copyright 2026 The Tangent Authors
// UI sequence only. Never carry a Profile, entry or tab across a sync call.
namespace {
using base::SysNSStringToUTF8;
using base::SysUTF8ToNSString;
using tangent::TangentWorkspaceService;
using tangent::browser_view_internal::VisibleProfiles;

ProfileManager* Manager() {
  return g_browser_process && !g_browser_process->IsShuttingDown()
             ? g_browser_process->profile_manager()
             : nullptr;
}

// A remote key cannot extend this list. Skip managed and unknown preferences.
constexpr const char* kSettings[] = {
    "search.suggest_enabled",   "download.prompt_for_download",
    "enable_do_not_track",      "browser.enable_spellchecking",
    "translate.enabled",        "credentials_enable_service",
    "autofill.profile_enabled", "autofill.credit_card_enabled",
    "https_only_mode_enabled"};

NSDictionary* Snapshot() {
  auto* manager = Manager();
  if (!manager ||
      TangentWorkspaceService::GetInstance()->catalog_authority_unestablished())
    return nil;
  NSMutableArray* profiles = [NSMutableArray array];
  NSMutableDictionary* marks = [NSMutableDictionary dictionary];
  NSMutableDictionary* prefs = [NSMutableDictionary dictionary];
  for (auto* entry : VisibleProfiles(manager)) {
    Profile* profile = manager->GetProfileByPath(entry->GetPath());
    if (!profile || !profile->IsRegularProfile() || profile->IsOffTheRecord() ||
        syncer::SyncPrefs(profile->GetPrefs()).IsSyncClientDisabledByPolicy())
      return nil;
    NSString* key = SysUTF8ToNSString(entry->GetPath().BaseName().value());
    [profiles addObject:@[
      key, @{@"title" : base::SysUTF16ToNSString(entry->GetName())}
    ]];
    NSMutableDictionary* values = [NSMutableDictionary dictionary];
    for (auto* name : kSettings) {
      const auto* pref = profile->GetPrefs()->FindPreference(name);
      if (pref && pref->IsUserModifiable() && pref->GetValue()->is_bool())
        values[SysUTF8ToNSString(name)] = @(pref->GetValue()->GetBool());
    }
    prefs[key] = values;
    if (auto* model = SyncBookmarks::Get(profile))
      marks[key] = model->Read();
  }
  if (!profiles.count)
    return nil;
  NSMutableArray* spaces = [NSMutableArray array];
  for (const auto& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    if (space.lifetime != tangent::workspace::SpaceLifetime::kDurable)
      continue;
    NSString* home = SysUTF8ToNSString(space.profile_key.value());
    if (!prefs[home])
      return nil;
    [spaces addObject:@[
      SysUTF8ToNSString(space.id.value()), @{
        @"profile" : home,
        @"title" : SysUTF8ToNSString(space.name),
        @"icon" : SysUTF8ToNSString(space.icon)
      }
    ]];
  }
  return @{
    @"op" : @"tick",
    @"profile" : profiles,
    @"space" : spaces,
    @"bookmarks" : marks,
    @"prefs" : prefs
  };
}

// A concurrent local edit invalidates this batch. Each transition is checked
// against a fresh snapshot on the next pass, including asynchronous creation.
void Apply(NSDictionary* before, NSDictionary* result) {
  if (![before isEqual:Snapshot()])
    return;
  auto* manager = Manager();
  auto* workspace = TangentWorkspaceService::GetInstance();
  auto participant = [&](NSString* key) -> Profile* {
    if (!UUID(key) || !before[@"prefs"][key])
      return nullptr;
    auto* profile = manager->GetProfileByPath(
        manager->user_data_dir().AppendASCII(SysNSStringToUTF8(key)));
    return profile && profile->IsRegularProfile() && !profile->IsOffTheRecord()
               ? profile
               : nullptr;
  };
  for (NSString* key in result[@"observedBookmarks"]) {
    if (auto* profile = participant(key)) {
      if (auto* model = SyncBookmarks::Get(profile))
        model->Observed(before[@"bookmarks"][key][@"removed"]);
    }
  }
  for (NSDictionary* action in result[@"actions"]) {
    NSString* part = action[@"part"];
    NSString* key = action[@"id"];
    if (!UUID(key))
      continue;
    const auto id_string = SysNSStringToUTF8(key);
    if ([part isEqual:@"item"] || [part isEqual:@"roots"]) {
      if (auto* profile = participant(key)) {
        if (auto* model = SyncBookmarks::Get(profile))
          model->Apply(profile, action, before[@"space"]);
      }
      continue;
    }
    if ([part isEqual:@"setting"]) {
      NSString* name = action[@"key"];
      if (!before[@"prefs"][key][name])
        continue;
      auto* profile = manager->GetProfileByPath(
          manager->user_data_dir().AppendASCII(id_string));
      if (profile && profile->IsRegularProfile() && !profile->IsOffTheRecord())
        profile->GetPrefs()->SetBoolean(SysNSStringToUTF8(name),
                                        [action[@"value"] boolValue]);
      continue;
    }
    NSDictionary* value = action[@"value"];
    if (!Text(value[@"title"]))
      continue;
    const auto title = SysNSStringToUTF8(value[@"title"]);
    if ([part isEqual:@"profile"]) {
      const auto path = manager->user_data_dir().AppendASCII(id_string);
      auto* entry =
          manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
              path);
      if (!entry && profiles::IsProfileCreationAllowed()) {
        tangent::CreateProfileWithId(base::UTF8ToUTF16(title), id_string,
                                     base::DoNothing());
        return;
      }
      if (entry && before[@"prefs"][key])
        tangent::RenameProfile(manager, id_string, title);
    } else if ([part isEqual:@"space"] && UUID(value[@"profile"]) &&
               before[@"prefs"][value[@"profile"]] &&
               [value[@"icon"] isKindOfClass:NSString.class] &&
               [value[@"icon"] length] <= 128) {
      NSString* home = value[@"profile"];
      NSDictionary* current = nil;
      for (NSArray* pair in before[@"space"]) {
        if ([pair[0] isEqual:key])
          current = pair[1];
      }
      const auto icon = SysNSStringToUTF8(value[@"icon"]);
      if (!current)
        workspace->CreateDetachedSpace(id_string, SysNSStringToUTF8(home),
                                       title, icon);
      else if (![current[@"profile"] isEqual:home])
        workspace->RebindSpaceProfile(id_string, SysNSStringToUTF8(home));
      else if (![current[@"title"] isEqual:value[@"title"]])
        workspace->RenameSpace(id_string, title);
      else if (![current[@"icon"] isEqual:value[@"icon"]])
        workspace->SetSpaceIcon(id_string, icon);
      return;
    }
  }
  NSArray* order = result[@"order"];
  NSArray* spaces = before[@"space"];
  if (order.count != spaces.count)
    return;
  NSMutableArray* local = [NSMutableArray array];
  for (NSArray* pair in spaces)
    [local addObject:pair[0]];
  if ([NSSet setWithArray:order].count != order.count ||
      ![[NSSet setWithArray:local] isEqualToSet:[NSSet setWithArray:order]])
    return;
  // Submit the whole permutation on this turn. A partial permutation
  // observed on the next tick would look like a local drag.
  for (NSUInteger i = 0; i < order.count; ++i) {
    if (UUID(order[i]) && ![local[i] isEqual:order[i]]) {
      workspace->ReorderSpace(SysNSStringToUTF8(order[i]), i);
      [local removeObject:order[i]];
      [local insertObject:order[i] atIndex:i];
    }
  }
}
}  // namespace
