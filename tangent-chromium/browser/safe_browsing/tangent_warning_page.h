// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAFE_BROWSING_TANGENT_WARNING_PAGE_H_
#define TANGENT_BROWSER_SAFE_BROWSING_TANGENT_WARNING_PAGE_H_

#include <optional>
#include <string>

#include "base/values.h"
#include "url/gurl.h"

namespace tangent::safe_browsing {

// What the warning page says (resources/warning.html). The page itself holds
// no words and no addresses.

enum class WarningKind { kDeceptive, kMalware, kUnwantedSoftware };

// Who says a site is unsafe. A list's owner may ask for a credit line; a
// warning from another list must not carry it, so the credit travels with the
// source and is never part of the page.
struct ListSource {
  std::u16string credit;
  GURL credit_url;
};

// Google Safe Browsing, whose rules ask for this line and link on every
// warning (developers.google.com/safe-browsing/reference/Appropriate.Usage).
ListSource GoogleSafeBrowsing();

struct WarningFacts {
  WarningKind kind = WarningKind::kDeceptive;
  // The listed site, as people read it.
  std::u16string listed_host;
  // The site of the page that shows the listed one in a frame. Unset when the
  // page itself is listed.
  std::optional<std::u16string> page_host;
  bool can_go_back = true;
  bool can_proceed = true;
  // Unset for a list that asks for no credit.
  std::optional<ListSource> source;
};

// The values for the page's $i18n{} places.
base::DictValue WarningStrings(const WarningFacts& facts);

// Where "Learn more" goes: Google's own description of that threat.
GURL LearnMoreUrl(WarningKind kind);

}  // namespace tangent::safe_browsing

#endif  // TANGENT_BROWSER_SAFE_BROWSING_TANGENT_WARNING_PAGE_H_
