// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/cookie_merge.h"

#include <algorithm>
#include <iterator>
#include <map>
#include <set>
#include <utility>

#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/cookie_monster.h"
#include "net/cookies/cookie_partition_key.h"
#include "net/cookies/unique_cookie_key.h"

namespace tangent::onboarding {
namespace {
using Cookie = net::CanonicalCookie;

struct Site {
  std::vector<std::unique_ptr<Cookie>> cookies;
  base::Time used;
  size_t plain = 0;
};
using Part = std::pair<net::CookiePartitionKey, std::string>;
size_t Bytes(const Cookie& cookie) {
  return cookie.Name().size() + cookie.Value().size();
}
}  // namespace

CookieMerge::CookieMerge() = default;
CookieMerge::CookieMerge(CookieMerge&&) = default;
CookieMerge& CookieMerge::operator=(CookieMerge&&) = default;
CookieMerge::~CookieMerge() = default;

std::string CookieSite(std::string_view domain) {
  std::string_view host = domain;
  while (!host.empty() && host.front() == '.')
    host.remove_prefix(1);
  if (host.empty())
    return {};
  std::string registrable =
      net::registry_controlled_domains::GetDomainAndRegistry(
          host, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  return registrable.empty() ? std::string(host) : registrable;
}

CookieMerge MergeCookies(std::vector<std::unique_ptr<Cookie>> incoming,
                         const std::vector<Cookie>& here,
                         base::Time now) {
  std::map<std::string, Site> sites;
  for (auto& cookie : incoming) {
    // Writing an expired cookie would delete the one that is here.
    if (!cookie || cookie->IsExpired(now))
      continue;
    auto& site = sites[CookieSite(cookie->Domain())];
    site.used = std::max(site.used, cookie->LastAccessDate());
    site.plain += !cookie->IsPartitioned();
    site.cookies.push_back(std::move(cookie));
  }

  CookieMerge merge;
  // Name, domain, path and partition.
  std::set<net::UniqueCookieKey> taken;
  std::map<std::string, size_t> held;
  std::map<Part, size_t> held_bytes;
  size_t total = 0;
  for (const auto& cookie : here) {
    taken.insert(cookie.LegacyUniqueKey());
    const auto site = CookieSite(cookie.Domain());
    ++held[site];
    total += !cookie.IsPartitioned();
    if (cookie.IsPartitioned())
      held_bytes[Part(*cookie.PartitionKey(), site)] += Bytes(cookie);
  }
  const bool fresh = here.empty();
  merge.kept = static_cast<int>(std::erase_if(sites, [&](const auto& entry) {
    return std::ranges::any_of(entry.second.cookies, [&](const auto& cookie) {
      return taken.contains(cookie->LegacyUniqueKey());
    });
  }));

  // The store keeps a limited number of cookies per site and in all, and makes
  // room by deleting the least used. Nothing of the person's goes for that.
  if (!fresh) {
    merge.no_room += static_cast<int>(std::erase_if(sites, [&](const auto& it) {
      const auto found = held.find(it.first);
      if (found == held.end())
        return false;
      if (found->second + it.second.cookies.size() >
          net::CookieMonster::kDomainMaxCookies) {
        return true;
      }
      auto bytes = held_bytes;
      return std::ranges::any_of(it.second.cookies, [&](const auto& cookie) {
        if (!cookie->IsPartitioned())
          return false;
        const auto part = bytes.find(Part(*cookie->PartitionKey(), it.first));
        return part != bytes.end() &&
               (part->second += Bytes(*cookie)) >
                   net::CookieMonster::kPerPartitionDomainMaxCookieBytes;
      });
    }));
    std::vector<std::map<std::string, Site>::iterator> newest;
    for (auto it = sites.begin(); it != sites.end(); ++it)
      newest.push_back(it);
    std::ranges::stable_sort(newest, [](const auto& a, const auto& b) {
      return a->second.used > b->second.used;
    });
    for (auto it : newest) {
      if (it->second.plain &&
          total + it->second.plain > net::CookieMonster::kMaxCookies) {
        sites.erase(it);
        ++merge.no_room;
        continue;
      }
      total += it->second.plain;
    }
  }
  for (auto& [name, site] : sites)
    std::ranges::move(site.cookies, std::back_inserter(merge.write));
  return merge;
}

}  // namespace tangent::onboarding
