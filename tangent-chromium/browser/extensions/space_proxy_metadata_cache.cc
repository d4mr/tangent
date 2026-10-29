// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/space_proxy_metadata_cache.h"

#include <utility>

namespace tangent {

SpaceProxyMetadataCache::SpaceProxyMetadataCache() = default;
SpaceProxyMetadataCache::~SpaceProxyMetadataCache() = default;

void SpaceProxyMetadataCache::Record(
    const std::string& space_key,
    ProxyMetadata metadata,
    const std::set<std::string>& live_space_keys) {
  std::erase_if(entries_, [&](const auto& entry) {
    return entry.first != space_key && !live_space_keys.contains(entry.first);
  });
  entries_[space_key] = std::move(metadata);
}

const ProxyMetadata* SpaceProxyMetadataCache::Find(
    const std::string& space_key) const {
  const auto it = entries_.find(space_key);
  return it == entries_.end() ? nullptr : &it->second;
}

}  // namespace tangent
