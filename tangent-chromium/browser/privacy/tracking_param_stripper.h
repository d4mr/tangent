// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_STRIPPER_H_
#define TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_STRIPPER_H_

#include <optional>

#include "url/gurl.h"

namespace tangent::privacy {

// Strips well-known cross-site click/ad/email tracking query parameters from
// HTTP(S) URLs while preserving functional/OAuth/session parameters.
// Returns std::nullopt if the URL is unchanged or not HTTP(S).
std::optional<GURL> StripTrackingQueryParams(const GURL& url);

}  // namespace tangent::privacy

#endif  // TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_STRIPPER_H_
