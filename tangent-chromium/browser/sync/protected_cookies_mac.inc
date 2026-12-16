// Copyright 2026 The Tangent Authors
// Only the default jar of a participating regular profile. Group by eTLD+1,
// including private registries. Reject an entire sign-in if it cannot be
// represented safely, and validate all writes before removing anything.
namespace {
using Cookie = net::CanonicalCookie;
using SameSite = net::CookieSameSite;

NSString* AccountSite(std::string_view host) {
  const auto site = net::registry_controlled_domains::GetDomainAndRegistry(
      host, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  return site.empty() ? nil : SysUTF8ToNSString(site);
}

NSArray* ParseExceptions(NSString* sites) {
  NSMutableOrderedSet* result = [NSMutableOrderedSet orderedSet];
  for (NSString* raw in [sites componentsSeparatedByString:@","]) {
    NSString* item = [raw
        stringByTrimmingCharactersInSet:NSCharacterSet
                                            .whitespaceAndNewlineCharacterSet];
    if (!item.length)
      continue;
    GURL url("https://" + SysNSStringToUTF8(item));
    if (!url.is_valid() || url.has_username() || url.has_password() ||
        url.has_port() || url.has_query() || url.has_ref() || url.path() != "/")
      return nil;
    auto* site = AccountSite(url.host());
    if (!site)
      return nil;
    [result addObject:site];
  }
  return result.array;
}

bool SiteAllowed(Profile* profile, const GURL& url) {
  auto* map = HostContentSettingsMapFactory::GetForProfile(profile);
  return map && url.is_valid() && url.SchemeIs("https") &&
         map->GetContentSetting(url, url, ContentSettingsType::COOKIES) ==
             CONTENT_SETTING_ALLOW;
}

NSDictionary* AccountCookie(const Cookie& c) {
  if (c.IsPartitioned() || !base::IsStringUTF8(c.Value()) ||
      !base::IsStringUTF8(c.Name()) || !base::IsStringUTF8(c.Path()))
    return nil;
  NSString* mode = @"unspecified";
  if (c.SameSite() == SameSite::STRICT_MODE)
    mode = @"strict";
  if (c.SameSite() == SameSite::LAX_MODE)
    mode = @"lax";
  if (c.SameSite() == SameSite::NO_RESTRICTION)
    mode = @"none";
  NSMutableDictionary* row = [@{
    @"domain" : SysUTF8ToNSString(c.Domain()),
    @"path" : SysUTF8ToNSString(c.Path()),
    @"name" : SysUTF8ToNSString(c.Name()),
    @"value" : SysUTF8ToNSString(c.Value()),
    @"host_only" : @(c.IsHostCookie()),
    @"secure" : @(c.SecureAttribute()),
    @"http_only" : @(c.IsHttpOnly()),
    @"same_site" : mode
  } mutableCopy];
  if (c.IsPersistent())
    row[@"expires"] =
        @((c.ExpiryDate() - base::Time::UnixEpoch()).InMilliseconds());
  return row;
}

std::unique_ptr<Cookie> CheckedCookie(Profile* profile,
                                      NSString* site,
                                      NSDictionary* row,
                                      GURL& url) {
  auto domain = SysNSStringToUTF8(row[@"domain"]);
  auto host = domain.starts_with(".") ? domain.substr(1) : domain;
  url = GURL("https://" + host + "/");
  if (url.host() != host || ![AccountSite(host) isEqual:site] ||
      !SiteAllowed(profile, url))
    return nullptr;
  auto now = base::Time::Now();
  auto expires = row[@"expires"]
                     ? base::Time::UnixEpoch() +
                           base::Milliseconds([row[@"expires"] longLongValue])
                     : base::Time();
  auto mode = SameSite::UNSPECIFIED;
  if ([row[@"same_site"] isEqual:@"none"])
    mode = SameSite::NO_RESTRICTION;
  if ([row[@"same_site"] isEqual:@"lax"])
    mode = SameSite::LAX_MODE;
  if ([row[@"same_site"] isEqual:@"strict"])
    mode = SameSite::STRICT_MODE;
  net::CookieInclusionStatus status;
  auto cookie = Cookie::CreateSanitizedCookie(
      url, SysNSStringToUTF8(row[@"name"]), SysNSStringToUTF8(row[@"value"]),
      [row[@"host_only"] boolValue] ? "" : domain,
      SysNSStringToUTF8(row[@"path"]), now, expires, now,
      [row[@"secure"] boolValue], [row[@"http_only"] boolValue], mode,
      net::COOKIE_PRIORITY_DEFAULT, std::nullopt, &status);
  if (!cookie || !status.IsInclude() || ![AccountCookie(*cookie) isEqual:row])
    return nullptr;
  return cookie;
}

class AccountCookies final : public network::mojom::CookieChangeListener {
 public:
  explicit AccountCookies(NSArray* exclusions);
  ~AccountCookies() override;

  // The person used a password or a sign-in page of this site.
  void SignedIn(const GURL& url) {
    NSString* site = AccountSite(url.host());
    if (site && ![excluded_ containsObject:site])
      used_[site] = NSDate.date;
  }

  void Read(Profile* profile, NSMutableDictionary* model) {
    if (!context_.is_bound()) {
      auto* context =
          profile->GetDefaultStoragePartition()->GetNetworkContext();
      if (!context)
        return;
      context->Clone(context_.BindNewPipeAndPassReceiver());
      context_.set_disconnect_handler(
          base::BindOnce(&AccountCookies::Disconnected, weak_.GetWeakPtr()));
      context_->GetCookieManager(jar_.BindNewPipeAndPassReceiver());
      jar_.set_disconnect_handler(
          base::BindOnce(&AccountCookies::Disconnected, weak_.GetWeakPtr()));
      jar_->AddGlobalChangeListener(receiver_.BindNewPipeAndPassRemote());
      receiver_.set_disconnect_handler(
          base::BindOnce(&AccountCookies::Disconnected, weak_.GetWeakPtr()));
    }
    if (!ready_) {
      if (reading_ && base::TimeTicks::Now() >= deadline_) {
        Disconnected();
        return;
      }
      if (!reading_ && (dirty_ || base::TimeTicks::Now() >= next_)) {
        deadline_ = base::TimeTicks::Now() + base::Seconds(15);
        reading_ = true;
        dirty_ = false;
        jar_->GetAllCookies(base::BindOnce(&AccountCookies::Loaded,
                                           weak_.GetWeakPtr(),
                                           profile->GetWeakPtr(), version_));
      }
      return;
    }
    NSMutableSet* blocked = [bound_ mutableCopy];
    NSMutableDictionary* sites = [NSMutableDictionary dictionary];
    for (const auto& cookie : cookies_) {
      if (cookie.IsPartitioned())
        continue;
      NSString* site = AccountSite(cookie.DomainWithoutDot());
      if (!site || [excluded_ containsObject:site] ||
          [blocked containsObject:site])
        continue;
      NSDictionary* row = AccountCookie(cookie);
      if (!row ||
          !SiteAllowed(profile,
                       GURL("https://" + cookie.DomainWithoutDot() + "/"))) {
        [blocked addObject:site];
        [sites removeObjectForKey:site];
        continue;
      }
      if (!sites[site])
        sites[site] = [NSMutableArray array];
      [sites[site] addObject:row];
    }
    NSMutableDictionary* gone = [NSMutableDictionary dictionary];
    for (NSString* site in removed_) {
      if (![blocked containsObject:site] && ![excluded_ containsObject:site])
        gone[site] = [removed_[site] copy];
    }
    // Nothing here is a guess from cookies alone. A sign-in also brings new
    // ones that page scripts can't read. Signing out is the site itself
    // removing everything it had (docs/sync-protocol.md, 8.2).
    NSMutableArray* signed_in = [NSMutableArray array];
    for (NSString* site in used_) {
      if (sites[site] && fresh_[site] &&
          std::abs([used_[site] timeIntervalSinceDate:fresh_[site]]) < 60)
        [signed_in addObject:site];
    }
    NSMutableArray* signed_out = [NSMutableArray array];
    for (NSString* site in left_) {
      if (!sites[site])
        [signed_out addObject:site];
    }
    model[@"signedInSites"] = signed_in;
    model[@"signedOutSites"] = signed_out;
    if (!first_read_)
      model[@"changedSites"] = changed_.allObjects;
    model[@"sites"] = sites;
    model[@"blocked"] = blocked.allObjects;
    model[@"removedCookies"] = gone;
    model[@"doneCookies"] = [done_ copy];
    model[@"cookieVersion"] = @(version_);
  }

  void Apply(Profile* profile, NSDictionary* before, NSDictionary* reply) {
    if (!ready_ || !before[@"sites"] ||
        [before[@"cookieVersion"] unsignedLongLongValue] != version_)
      return;
    ready_ = false;
    next_ = base::TimeTicks::Now() + base::Seconds(5);
    if (!reply[@"observed"][@"cookies"]) {
      dirty_ = true;
      cookies_.clear();
      return;
    }
    first_read_ = false;
    [changed_ removeAllObjects];
    [removed_ removeAllObjects];
    [left_ removeAllObjects];
    [done_ removeAllObjects];
    [used_ removeObjectsForKeys:before[@"signedInSites"]];
    auto* jar = jar_.get();
    for (NSString* site in reply[@"cookies"]) {
      if (!jar || [excluded_ containsObject:site] ||
          [before[@"blocked"] containsObject:site] ||
          ![AccountSite(SysNSStringToUTF8(site)) isEqual:site])
        continue;
      NSDictionary* change = reply[@"cookies"][site];
      std::vector<std::pair<GURL, std::unique_ptr<Cookie>>> writes;
      bool valid = true;
      for (NSDictionary* row in change[@"set"]) {
        GURL url;
        auto cookie = CheckedCookie(profile, site, row, url);
        if (!cookie) {
          valid = false;
          break;
        }
        writes.emplace_back(url, std::move(cookie));
      }
      if (!valid)
        continue;
      dirty_ = true;
      std::set<Identity> written;
      for (const auto& [url, cookie] : writes)
        written.insert(CookieIdentity(*cookie));
      std::vector<Cookie> removes;
      for (const auto& c : cookies_) {
        if (c.IsPartitioned() ||
            ![AccountSite(c.DomainWithoutDot()) isEqual:site] ||
            !SiteAllowed(profile,
                         GURL("https://" + c.DomainWithoutDot() + "/")))
          continue;
        // One that is about to be replaced is never missing in between.
        bool remove = [change[@"clear"] boolValue] &&
                      !written.contains(CookieIdentity(c));
        for (NSDictionary* row in change[@"remove"]) {
          if (c.Domain() == SysNSStringToUTF8(row[@"domain"]) &&
              c.Path() == SysNSStringToUTF8(row[@"path"]) &&
              c.Name() == SysNSStringToUTF8(row[@"name"]))
            remove = true;
        }
        if (remove)
          removes.push_back(c);
      }
      // What the jar confirms is done, whatever is there by the next read. A
      // site may renew a session as soon as it's used.
      auto step = base::BarrierCallback<bool>(
          removes.size() + writes.size(),
          base::BindOnce(&AccountCookies::Done, weak_.GetWeakPtr(), change));
      for (const auto& c : removes) {
        auto key = CookieIdentity(c);
        removing_.insert(key);
        jar->DeleteCanonicalCookie(
            c, base::BindOnce(&AccountCookies::Deleted, weak_.GetWeakPtr(),
                              std::move(key), step));
      }
      for (auto& [url, cookie] : writes) {
        jar->SetCanonicalCookie(
            *cookie, url, net::CookieOptions::MakeAllInclusive(),
            base::BindOnce([](net::CookieAccessResult result) {
              return result.status.IsInclude();
            }).Then(step));
      }
    }
    cookies_.clear();
  }

 private:
  using Identity = std::tuple<std::string, std::string, std::string>;
  static Identity CookieIdentity(const Cookie& cookie) {
    return {cookie.Domain(), cookie.Path(), cookie.Name()};
  }
  void Deleted(Identity key,
               const base::RepeatingCallback<void(bool)>& step,
               bool success) {
    if (!success)
      removing_.erase(key);
    dirty_ = true;
    step.Run(success);
  }
  void Done(NSDictionary* change, std::vector<bool> steps) {
    if (std::ranges::all_of(steps, std::identity()))
      [done_ addObject:change];
    dirty_ = true;
  }
  void Disconnected() {
    first_read_ = true;
    [done_ removeAllObjects];  // It may not have been stored.
    removing_.clear();
    sessions_.reset();
    jar_.reset();
    context_.reset();
    receiver_.reset();
    weak_.InvalidateWeakPtrs();
    reading_ = ready_ = false;
    dirty_ = true;
    ++version_;
    cookies_.clear();
  }
  void Loaded(base::WeakPtr<Profile> profile,
              uint64_t version,
              const net::CookieList& list) {
    if (!profile || version != version_) {
      reading_ = false;
      dirty_ = true;
      return;
    }
    cookies_ = list;
    // Chromium may hand out a Mojo endpoint even when the corresponding
    // service is disabled. In that case it can never answer GetAllSessions.
    if (!base::FeatureList::IsEnabled(net::features::kDeviceBoundSessions)) {
      Checked(version, {});
      return;
    }
    // A NetworkContext with no hardware key service never creates a
    // DeviceBoundSessionManager. It drops the new receiver without binding
    // it. Distinguish this from losing the network process: only accept
    // absence if the exact context that supplied this jar still replies.
    context_->GetDeviceBoundSessionManager(
        sessions_.BindNewPipeAndPassReceiver());
    sessions_.set_disconnect_handler(base::BindOnce(
        &AccountCookies::NoManager, weak_.GetWeakPtr(), version));
    sessions_.QueryVersion(base::BindOnce(&AccountCookies::ManagerReady,
                                          weak_.GetWeakPtr(), version));
  }
  void NoManager(uint64_t version) {
    sessions_.reset();
    context_.QueryVersion(base::BindOnce(&AccountCookies::ContextAlive,
                                         weak_.GetWeakPtr(), version));
  }
  void ContextAlive(uint64_t version, uint32_t) { Checked(version, {}); }
  void ManagerReady(uint64_t version, uint32_t) {
    // Once bound, a failure or a timeout must invalidate the whole read.
    sessions_.set_disconnect_handler(
        base::BindOnce(&AccountCookies::Disconnected, weak_.GetWeakPtr()));
    sessions_->GetAllSessions(
        base::BindOnce(&AccountCookies::Checked, weak_.GetWeakPtr(), version));
  }
  void Checked(
      uint64_t version,
      const std::vector<net::device_bound_sessions::SessionKey>& sessions) {
    sessions_.reset();
    reading_ = false;
    if (version_ != version) {
      dirty_ = true;
      cookies_.clear();
      return;
    }
    bound_ = [NSMutableSet set];
    for (const auto& session : sessions) {
      if (auto* site = AccountSite(session.site.GetURL().host()))
        [bound_ addObject:site];
    }
    ready_ = true;
  }
  void OnCookieChange(const net::CookieChangeInfo& info) override;
  bool first_read_ = true;
  NSMutableSet* changed_ = [NSMutableSet set];
  // When the person last used a site's sign-in page, and when the site last
  // set a cookie that page scripts can't read.
  NSMutableDictionary<NSString*, NSDate*>* used_ =
      [NSMutableDictionary dictionary];
  NSMutableDictionary<NSString*, NSDate*>* fresh_ =
      [NSMutableDictionary dictionary];
  // Sites whose last cookie was removed by the site itself.
  NSMutableSet* left_ = [NSMutableSet set];
  std::set<Identity> removing_;
  // Changes from other devices that were made here since the last exchange.
  NSMutableArray* done_ = [NSMutableArray array];
  NSSet* excluded_;
  NSMutableSet* bound_;
  NSMutableDictionary* removed_ = [NSMutableDictionary dictionary];
  mojo::Remote<network::mojom::NetworkContext> context_;
  mojo::Remote<network::mojom::CookieManager> jar_;
  mojo::Remote<network::mojom::DeviceBoundSessionManager> sessions_;
  mojo::Receiver<network::mojom::CookieChangeListener> receiver_{this};
  net::CookieList cookies_;
  uint64_t version_ = 0;
  bool reading_ = false, ready_ = false, dirty_ = true;
  base::TimeTicks next_, deadline_;
  base::WeakPtrFactory<AccountCookies> weak_{this};
};

AccountCookies::AccountCookies(NSArray* exclusions)
    : excluded_([NSSet setWithArray:exclusions]) {}

AccountCookies::~AccountCookies() = default;

void AccountCookies::OnCookieChange(const net::CookieChangeInfo& info) {
  if (info.cookie.IsPartitioned())
    return;
  NSString* site = AccountSite(info.cookie.DomainWithoutDot());
  if (!site || [excluded_ containsObject:site])
    return;
  ++version_;
  ready_ = false;
  dirty_ = true;
  cookies_.clear();
  [changed_ addObject:site];
  if (info.cause == net::CookieChangeCause::INSERTED) {
    [left_ removeObject:site];
    if (info.cookie.IsHttpOnly())
      fresh_[site] = NSDate.date;
  }
  if (info.cause == net::CookieChangeCause::EXPLICIT &&
      removing_.erase(CookieIdentity(info.cookie)))
    return;
  if (info.cause != net::CookieChangeCause::EXPLICIT &&
      info.cause != net::CookieChangeCause::EXPIRED_OVERWRITE)
    return;
  if (info.cause == net::CookieChangeCause::EXPIRED_OVERWRITE)
    [left_ addObject:site];
  else
    [left_ removeObject:site];
  NSMutableDictionary* row = [AccountCookie(info.cookie) mutableCopy];
  if (!row)
    return;
  row[@"value"] = @"";
  if (!removed_[site])
    removed_[site] = [NSMutableArray array];
  [removed_[site] addObject:row];
}
}  // namespace
