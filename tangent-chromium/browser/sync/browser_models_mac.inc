// Copyright 2026 The Tangent Authors
// UI sequence only. Never carry a Profile, entry or tab across a sync call.
namespace {
using base::SysNSStringToUTF8;
using base::SysUTF8ToNSString;
using tangent::TangentSettingsController;
using tangent::TangentWorkspaceService;
using tangent::browser_view_internal::VisibleProfiles;

// Active only while signed in. These are explicit completion events, not
// differences between snapshots which could be caused by a failed load.
NSMutableOrderedSet* removedSpaces;
NSMutableOrderedSet* removedProfiles;

bool Same(id a, id b) {
  return a == b || [a isEqual:b];
}

ProfileManager* Manager() {
  return g_browser_process && !g_browser_process->IsShuttingDown()
             ? g_browser_process->profile_manager()
             : nullptr;
}

// A remote key cannot extend this list. Skip managed and unknown preferences.
constexpr const char* kSettings[] = {"search.suggest_enabled",
                                     "download.prompt_for_download",
                                     "enable_do_not_track",
                                     "browser.enable_spellchecking",
                                     "translate.enabled",
                                     "credentials_enable_service",
                                     "autofill.profile_enabled",
                                     "autofill.credit_card_enabled",
                                     "https_only_mode_enabled",
                                     "session.restore_on_startup",
                                     "profile.cookie_controls_mode",
                                     "intl.selected_languages"};

NSDictionary* ReadSettings(Profile* profile) {
  NSMutableDictionary* values = [NSMutableDictionary dictionary];
  for (auto* name : kSettings) {
    const auto* pref = profile->GetPrefs()->FindPreference(name);
    if (!pref || !pref->IsUserModifiable())
      continue;
    const auto& value = *pref->GetValue();
    if (value.is_bool())
      values[SysUTF8ToNSString(name)] = @(value.GetBool());
    else if (value.is_int())
      values[SysUTF8ToNSString(name)] = @(value.GetInt());
    else if (value.is_string())
      values[SysUTF8ToNSString(name)] = SysUTF8ToNSString(value.GetString());
  }
  const auto provider =
      TangentSettingsController::SyncedSearchProvider(profile);
  if (!provider.empty())
    values[@"default-search"] = SysUTF8ToNSString(provider);
  if (auto* map = content::HostZoomMap::GetDefaultForBrowserContext(profile)) {
    const auto zoom = std::lround(
        100 * blink::ZoomLevelToZoomFactor(map->GetDefaultZoomLevel()));
    if (zoom >= 50 && zoom <= 200)
      values[@"zoom"] = @(zoom);
  }
  return values;
}

NSDictionary* Snapshot() {
  auto* manager = Manager();
  if (!manager ||
      TangentWorkspaceService::GetInstance()->catalog_authority_unestablished())
    return nil;
  NSMutableArray* profiles = [NSMutableArray array];
  NSMutableDictionary* extras = [NSMutableDictionary dictionary];
  NSMutableDictionary* forms = [NSMutableDictionary dictionary];
  NSMutableDictionary* addresses = [NSMutableDictionary dictionary];
  NSMutableDictionary* history = [NSMutableDictionary dictionary];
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
    prefs[key] = ReadSettings(profile);
    extras[key] = ReadExtras(profile);
    if (auto* model = SyncForms::Get(profile))
      forms[key] = model->Read();
    if (auto* book = SyncAddresses::Get(profile))
      addresses[key] = book->Read();
    if (auto* visits = SyncHistory::Get(profile))
      history[key] = visits->Read();
    if (auto* model = SyncBookmarks::Get(profile))
      marks[key] = model->Read();
  }
  if (!profiles.count)
    return nil;
  NSMutableArray* spaces = [NSMutableArray array];
  NSMutableDictionary* tabs = [NSMutableDictionary dictionary];
  for (const auto& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    if (space.lifetime != tangent::workspace::SpaceLifetime::kDurable)
      continue;
    NSString* home = SysUTF8ToNSString(space.profile_key.value());
    if (!prefs[home])
      return nil;
    auto* host = TangentWorkspaceService::GetInstance()->SpaceHostBrowser(
        space.id.value());
    if (host && host->GetProfile()->IsRegularProfile() &&
        !host->GetProfile()->IsOffTheRecord() &&
        host->GetProfile()->GetPath().BaseName().value() ==
            space.profile_key.value()) {
      auto* strip = host->tab_strip_model();
      NSMutableArray* pages = [NSMutableArray array];
      for (int index = 0; index < strip->count(); ++index) {
        auto* page = strip->GetWebContentsAt(index);
        if (!page || page->GetBrowserContext() != host->GetProfile())
          continue;
        const GURL& url = page->GetLastCommittedURL();
        if (!url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
            url.has_password() || url.spec().size() > 8192)
          continue;
        [pages addObject:@{
          @"url" : SysUTF8ToNSString(url.spec()),
          @"title" : base::SysUTF16ToNSString(page->GetTitle()),
          @"active" : @(index == strip->active_index())
        }];
      }
      tabs[SysUTF8ToNSString(space.id.value())] = pages;
    }
    NSMutableArray* colors = [NSMutableArray array];
    for (const auto& color : space.theme_colors)
      [colors addObject:SysUTF8ToNSString(color)];
    [spaces addObject:@[
      SysUTF8ToNSString(space.id.value()), @{
        @"profile" : home,
        @"title" : SysUTF8ToNSString(space.name),
        @"icon" : SysUTF8ToNSString(space.icon),
        @"theme" : @{
          @"colors" : colors,
          @"appearance" : space.theme_appearance ? @"light" : @"dark",
          @"grain" : @(std::lround(space.theme_grain * 100)),
          @"translucency" : @(std::lround(space.theme_translucency * 100))
        }
      }
    ]];
  }
  return @{
    @"op" : @"tick",
    @"profile" : profiles,
    @"removed" : @{
      @"profile" : Copy(removedProfiles),
      @"space" : Copy(removedSpaces)
    },
    @"space" : spaces,
    @"tabs" : tabs,
    @"bookmarks" : marks,
    @"history" : history,
    @"addresses" : addresses,
    @"forms" : forms,
    @"extras" : extras,
    @"prefs" : prefs
  };
}

// Another device deleted this space. Windows that show it go on to the first
// one, as after Delete Space in its own menu.
void CloseSpace(const std::string& id) {
  NSString* key = SysUTF8ToNSString(id);
  if ([ClosingSpaces() containsObject:key])
    return;
  [ClosingSpaces() addObject:key];
  auto* workspace = TangentWorkspaceService::GetInstance();
  std::vector<std::string> windows;
  for (const auto& viewport : workspace->CatalogSnapshot().viewports) {
    if (viewport.committed_space_id &&
        viewport.committed_space_id->value() == id)
      windows.push_back(viewport.id.value());
  }
  workspace->RemoveSpace(
      id, base::BindOnce(
              [](NSString* key, std::vector<std::string> windows,
                 tangent::workspace::Status status) {
                [ClosingSpaces() removeObject:key];
                if (status != tangent::workspace::Status::kOk)
                  return;
                auto* workspace = TangentWorkspaceService::GetInstance();
                const auto spaces = workspace->CatalogSnapshot().spaces;
                const auto next = std::ranges::find(
                    spaces, tangent::workspace::SpaceLifetime::kDurable,
                    &tangent::workspace::SpaceRecord::lifetime);
                if (next == spaces.end())
                  return;
                for (const auto& window : windows)
                  workspace->SelectSpace(window, next->id.value());
              },
              key, std::move(windows)));
}

// With open tabs, the person decides. After Not Now it stays until its tabs are
// closed or Tangent restarts. Everything else keeps syncing meanwhile.
void SpaceDeletedElsewhere(NSString* key, NSString* title) {
  static NSMutableSet* asked = [NSMutableSet set];
  const auto id = SysNSStringToUTF8(key);
  auto* host = TangentWorkspaceService::GetInstance()->SpaceHostBrowser(id);
  uint32_t tabs = 0;
  for (int i = 0; host && i < host->tab_strip_model()->count(); ++i) {
    const GURL& url =
        host->tab_strip_model()->GetWebContentsAt(i)->GetLastCommittedURL();
    tabs += !url.is_empty() && !url.IsAboutBlank();
  }
  if (!tabs) {
    CloseSpace(id);
    return;
  }
  using tangent::surfaces::WindowConfirmation;
  auto* window = WindowConfirmation::WindowToAskIn({});
  if (!window || [asked containsObject:key])
    return;
  [asked addObject:key];
  WindowConfirmation::AskOnce(
      window,
      {tangent::GpuiConfirm::kDeleteSpace, {SysNSStringToUTF8(title)}, tabs},
      base::BindOnce(
          [](const std::string& id, bool confirmed, bool, const std::string&) {
            if (confirmed)
              CloseSpace(id);
          },
          id));
}

// Everything checks for itself that the person hasn't changed it since the
// snapshot. If they have, their change is sent next. Spaces and profiles change
// one step at a time, and come after everything else. The passwords or cards of
// `unseen` profiles have changes that sync doesn't know of.
void Apply(NSDictionary* before, NSDictionary* result, NSSet* unseen) {
  auto* manager = Manager();
  if (!manager)
    return;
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
  if ([result[@"observedRemovals"] boolValue]) {
    [removedSpaces removeObjectsInArray:before[@"removed"][@"space"]];
    [removedProfiles removeObjectsInArray:before[@"removed"][@"profile"]];
  }
  for (NSString* key in result[@"observedBookmarks"]) {
    if (auto* profile = participant(key)) {
      if (auto* model = SyncBookmarks::Get(profile))
        model->Observed(before[@"bookmarks"][key][@"removed"]);
    }
  }
  for (NSString* key in result[@"observedForms"]) {
    if (auto* profile = participant(key)) {
      if (auto* model = SyncForms::Get(profile))
        model->Observed();
    }
  }
  NSMutableArray* local = [NSMutableArray array];
  for (NSArray* pair in before[@"space"])
    [local addObject:pair[0]];
  NSArray* order = result[@"order"] ?: local;
  if (![result[@"actions"] count] && [order isEqual:local])
    return;
  NSDictionary* now = Snapshot();
  if (!now)
    return;
  const bool same_catalog = Same(before[@"profile"], now[@"profile"]) &&
                            Same(before[@"space"], now[@"space"]);
  // Another device deleted this profile without knowing what was only here. The
  // engine keeps that for the person, so it has to see it first.
  auto seen = [&](NSString* key, Profile* profile) {
    if ([unseen containsObject:key] || SyncAddresses::Loading(profile) ||
        !before[@"bookmarks"][key])
      return false;
    for (NSString* part in
         @[ @"bookmarks", @"addresses", @"extras", @"prefs" ]) {
      if (!Same(before[part][key], now[part][key]))
        return false;
    }
    return true;
  };
  for (NSDictionary* action in result[@"actions"]) {
    NSString* part = action[@"part"];
    NSString* key = action[@"id"];
    if (!UUID(key))
      continue;
    const auto id_string = SysNSStringToUTF8(key);
    if ([part isEqual:@"item"] || [part isEqual:@"roots"]) {
      if (auto* profile = participant(key)) {
        if (auto* model = SyncBookmarks::Get(profile))
          model->Apply(profile, before[@"bookmarks"][key], action,
                       before[@"space"]);
      }
      continue;
    }
    if ([part isEqual:@"word"] || [part isEqual:@"observedExtra"] ||
        [part isEqual:@"site-setting/zoom"] || [part isEqual:@"permission"] ||
        [part isEqual:@"search"] || [part isEqual:@"extension"] ||
        [part isEqual:@"extension-data"]) {
      if (auto* profile = participant(key);
          profile && Same(before[@"extras"][key][part][action[@"key"]],
                          now[@"extras"][key][part][action[@"key"]]))
        ApplyExtra(profile, before[@"extras"][key], action);
      continue;
    }
    if ([part isEqual:@"address"] || [part isEqual:@"observedAddresses"]) {
      if (auto* profile = participant(key);
          profile && before[@"addresses"][key]) {
        if (auto* book = SyncAddresses::Get(profile))
          book->Apply(before[@"addresses"][key], action);
      }
      continue;
    }
    if ([part isEqual:@"form"]) {
      if (auto* profile = participant(key); profile && before[@"forms"][key]) {
        if (auto* model = SyncForms::Get(profile))
          model->Apply(action);
      }
      continue;
    }
    if ([part isEqual:@"history"]) {
      if (auto* profile = participant(key)) {
        if (auto* visits = SyncHistory::Get(profile))
          visits->Apply(action);
      }
      continue;
    }
    if ([part isEqual:@"setting"]) {
      NSString* name = action[@"key"];
      auto* profile = participant(key);
      if (!profile || !before[@"prefs"][key][name] ||
          !Same(before[@"prefs"][key][name], now[@"prefs"][key][name]))
        continue;
      if ([name isEqual:@"default-search"]) {
        if (Text(action[@"value"]))
          TangentSettingsController::SelectSyncedSearchProvider(
              profile, SysNSStringToUTF8(action[@"value"]));
        continue;
      }
      if ([name isEqual:@"zoom"]) {
        if ([action[@"value"] isKindOfClass:NSNumber.class]) {
          int percent = [action[@"value"] intValue];
          if (percent >= 50 && percent <= 200)
            TangentSettingsController::SetDefaultZoom(profile, percent);
        }
        continue;
      }
      auto* prefs = profile->GetPrefs();
      const auto path = SysNSStringToUTF8(name);
      const auto* pref = prefs->FindPreference(path);
      if (!pref || !pref->IsUserModifiable())
        continue;
      id next = action[@"value"];
      if (pref->GetValue()->is_bool() && [next isKindOfClass:NSNumber.class])
        prefs->SetBoolean(path, [next boolValue]);
      else if (pref->GetValue()->is_string() &&
               [next isKindOfClass:NSString.class])
        prefs->SetString(path, SysNSStringToUTF8(next));
      else if (pref->GetValue()->is_int() &&
               [next isKindOfClass:NSNumber.class])
        prefs->SetInteger(path, [next intValue]);
      continue;
    }
    if (!same_catalog)
      return;
    NSDictionary* value = action[@"value"];
    if ((id)value == NSNull.null) {
      if ([part isEqual:@"space"]) {
        for (NSArray* pair in before[@"space"]) {
          if ([pair[0] isEqual:key])
            SpaceDeletedElsewhere(key, pair[1][@"title"]);
        }
      } else if (auto* profile = participant(key);
                 profile && [part isEqual:@"profile"] && seen(key, profile) &&
                 VisibleProfiles(manager).size() > 1) {
        // Its spaces were moved first, and any other still goes to the first
        // profile (SpaceRegistry::DivertProfileDeletion).
        manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
            manager->user_data_dir().AppendASCII(id_string), base::DoNothing(),
            ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
        return;
      }
      continue;
    }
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
      else if (NSDictionary* theme = value[@"theme"];
               theme && ![theme isEqual:current[@"theme"]]) {
        std::vector<std::string> colors;
        for (NSString* color in theme[@"colors"])
          colors.push_back(SysNSStringToUTF8(color));
        const double grain = [theme[@"grain"] doubleValue] / 100;
        const double translucency = [theme[@"translucency"] doubleValue] / 100;
        const int appearance = [theme[@"appearance"] isEqual:@"light"] ? 1 : 0;
        if (tangent::workspace::WorkspaceState::IsValidSpaceTheme(
                colors, grain, appearance, translucency))
          workspace->SetSpaceTheme(id_string, std::move(colors), grain,
                                   appearance, translucency);
      }
      return;
    }
  }
  if (!same_catalog || order.count != local.count ||
      [NSSet setWithArray:order].count != order.count ||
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
