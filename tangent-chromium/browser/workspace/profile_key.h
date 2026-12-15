// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_PROFILE_KEY_H_
#define TANGENT_BROWSER_WORKSPACE_PROFILE_KEY_H_

#include <optional>
#include <string>
#include <string_view>
#include <utility>

#include "base/files/file_path.h"
#include "base/files/safe_base_name.h"
#include "base/types/strong_alias.h"
#include "base/uuid.h"

namespace tangent::workspace {

// Process-local identity. Regular profiles use their directory basename;
// incognito profiles may use a non-durable runtime key.
using RuntimeProfileKey =
    base::StrongAlias<class RuntimeProfileKeyTag, std::string>;

// A canonical lowercase UUID that is exactly one filesystem basename. The
// exact-string comparison is intentional: SafeBaseName normalizes some input
// shapes to their basename, while durable catalog ingress must reject every
// non-canonical spelling (including embedded-NUL aliases).
class DurableProfileKey {
 public:
  static std::optional<DurableProfileKey> CreateExact(std::string_view value) {
    if (!base::Uuid::ParseLowercase(value).is_valid()) {
      return std::nullopt;
    }
    const std::string original(value);
    std::optional<base::SafeBaseName> basename =
        base::SafeBaseName::Create(base::FilePath::FromUTF8Unsafe(original));
    if (!basename || basename->empty() ||
        basename->path() == base::FilePath(base::FilePath::kCurrentDirectory) ||
        basename->AsUTF8Unsafe() != original) {
      return std::nullopt;
    }
    return DurableProfileKey(std::move(*basename), original);
  }

  const std::string& value() const { return value_; }
  const base::SafeBaseName& basename() const { return basename_; }
  RuntimeProfileKey runtime_key() const { return RuntimeProfileKey(value_); }

  friend bool operator==(const DurableProfileKey&,
                         const DurableProfileKey&) = default;

 private:
  DurableProfileKey(base::SafeBaseName basename, std::string value)
      : basename_(std::move(basename)), value_(std::move(value)) {}

  base::SafeBaseName basename_;
  std::string value_;
};

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_PROFILE_KEY_H_
