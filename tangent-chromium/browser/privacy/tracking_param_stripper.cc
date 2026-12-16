// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tracking_param_stripper.h"

#include <array>
#include <string>
#include <string_view>

#include "base/containers/fixed_flat_set.h"
#include "base/strings/string_util.h"
#include "url/url_constants.h"

namespace tangent::privacy {

namespace {

// Well-known cross-site click, ad, email, and analytics tracking parameters.
// Sorted alphabetically for FixedFlatSet. Intentionally excludes functional,
// OAuth, and session parameters (e.g. code, state, token, redirect_uri, ref).
constexpr auto kTrackingParams = base::MakeFixedFlatSet<std::string_view>({
    "__s",
    "_ga",
    "_gac",
    "_gl",
    "_hsenc",
    "_hsmi",
    "_ke",
    "_openstat",
    "cmpid",
    "dclid",
    "ef_id",
    "epik",
    "fb_action_ids",
    "fb_action_types",
    "fb_ref",
    "fb_source",
    "fbclid",
    "gad_source",
    "gbraid",
    "gclid",
    "gclsrc",
    "hsctatracking",
    "icid",
    "igsh",
    "igshid",
    "irclickid",
    "li_fat_id",
    "mc_cid",
    "mc_eid",
    "mkt_tok",
    "msclkid",
    "mtm_campaign",
    "mtm_cid",
    "mtm_content",
    "mtm_keyword",
    "mtm_medium",
    "mtm_source",
    "ncid",
    "oly_anon_id",
    "oly_enc_id",
    "pk_campaign",
    "pk_content",
    "pk_kwd",
    "pk_medium",
    "pk_source",
    "rb_clickid",
    "s_cid",
    "s_kwcid",
    "scid",
    "srsltid",
    "ttclid",
    "twclid",
    "utm_campaign",
    "utm_cid",
    "utm_content",
    "utm_id",
    "utm_medium",
    "utm_name",
    "utm_pubreferrer",
    "utm_reader",
    "utm_source",
    "utm_swu",
    "utm_term",
    "vero_id",
    "wbraid",
    "wickedid",
    "yclid",
});

bool IsTrackingParamKey(std::string_view key) {
  if (key.empty() || key.size() > 32) {
    return false;
  }
  const std::string lower = base::ToLowerASCII(key);
  return kTrackingParams.contains(lower);
}

}  // namespace

std::optional<GURL> StripTrackingQueryParams(const GURL& url) {
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || !url.has_query()) {
    return std::nullopt;
  }

  const std::string_view query = url.query_piece();
  if (query.empty()) {
    return std::nullopt;
  }

  std::string rebuilt;
  rebuilt.reserve(query.size());
  bool removed_any = false;

  size_t pos = 0;
  while (pos <= query.size()) {
    const size_t amp = query.find('&', pos);
    const std::string_view part =
        amp == std::string_view::npos ? query.substr(pos)
                                      : query.substr(pos, amp - pos);

    const size_t eq = part.find('=');
    const std::string_view key =
        eq == std::string_view::npos ? part : part.substr(0, eq);

    if (IsTrackingParamKey(key)) {
      removed_any = true;
    } else if (!part.empty() || amp != std::string_view::npos) {
      if (!rebuilt.empty()) {
        rebuilt.push_back('&');
      }
      rebuilt.append(part.data(), part.size());
    }

    if (amp == std::string_view::npos) {
      break;
    }
    pos = amp + 1;
  }

  if (!removed_any) {
    return std::nullopt;
  }

  GURL::Replacements replacements;
  if (rebuilt.empty()) {
    replacements.ClearQuery();
  } else {
    replacements.SetQueryStr(rebuilt);
  }
  GURL cleaned = url.ReplaceComponents(replacements);
  if (!cleaned.is_valid() || cleaned == url) {
    return std::nullopt;
  }
  return cleaned;
}

}  // namespace tangent::privacy
