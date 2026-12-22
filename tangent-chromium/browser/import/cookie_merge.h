// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_COOKIE_MERGE_H_
#define TANGENT_BROWSER_IMPORT_COOKIE_MERGE_H_

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/time/time.h"
#include "net/cookies/canonical_cookie.h"

namespace tangent::onboarding {

// The registrable domain a cookie belongs to.
std::string CookieSite(std::string_view domain);

// Which sign-ins of another browser can come over without touching one that is
// here. A site comes over whole or not at all, since half of each would be
// neither sign-in.
struct CookieMerge {
  CookieMerge();
  CookieMerge(CookieMerge&&);
  CookieMerge& operator=(CookieMerge&&);
  ~CookieMerge();

  std::vector<std::unique_ptr<net::CanonicalCookie>> write;
  // Sites that stay as they are: a cookie here would have been replaced.
  int kept = 0;
  // Sites left out because the store would delete older cookies for them.
  int no_room = 0;
};

// `here` is what the profile held before the import wrote anything.
CookieMerge MergeCookies(
    std::vector<std::unique_ptr<net::CanonicalCookie>> incoming,
    const std::vector<net::CanonicalCookie>& here,
    base::Time now);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_COOKIE_MERGE_H_
