// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TANGENT_PROFILE_DOMAIN_H_
#define TANGENT_BROWSER_TANGENT_PROFILE_DOMAIN_H_

#include <cstdint>
#include <string>

#include "base/strings/string_number_conversions.h"
#include "chrome/browser/profiles/profile.h"

namespace tangent {

// Runtime identity for authorities that span regular and off-the-record
// profiles. Durable profiles retain their directory key. An OTR domain is
// deliberately process-local: it cannot be reopened or mistaken for its
// parent, and a new incognito lifetime receives a new identity even when
// Chromium reuses the Primary OTR kind.
inline std::string ProfileRuntimeKey(Profile* profile) {
  if (!profile) {
    return {};
  }
  const std::string durable_key = profile->GetBaseName().AsUTF8Unsafe();
  if (!profile->IsOffTheRecord()) {
    return durable_key;
  }
  return durable_key + "#otr@" +
         base::NumberToString(reinterpret_cast<uintptr_t>(profile));
}

inline bool ProfileOwnsRuntimeKey(Profile* profile,
                                  const std::string& runtime_key) {
  return profile && ProfileRuntimeKey(profile) == runtime_key;
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_PROFILE_DOMAIN_H_
