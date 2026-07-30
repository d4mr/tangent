// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PROFILE_SCOPED_KEY_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PROFILE_SCOPED_KEY_H_

#include <string>
#include <string_view>

namespace tangent {

inline std::string ProfileScopedProjectionKey(std::string_view profile_key,
                                              std::string_view local_id) {
  std::string key(profile_key);
  key.push_back('\0');
  key.append(local_id);
  return key;
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PROFILE_SCOPED_KEY_H_
