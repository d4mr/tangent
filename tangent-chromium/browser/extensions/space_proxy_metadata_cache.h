// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_SPACE_PROXY_METADATA_CACHE_H_
#define TANGENT_BROWSER_EXTENSIONS_SPACE_PROXY_METADATA_CACHE_H_

#include <map>
#include <set>
#include <string>

#include "ui/gfx/geometry/rect.h"

namespace tangent {

// The window metadata a space's last physical proxy reported.
struct ProxyMetadata {
  bool always_on_top = false;
  gfx::Rect bounds;
  std::string state;

  bool operator==(const ProxyMetadata&) const = default;
};

// Last-proxy window metadata per space, so a committed-viewport-less
// (background) space keeps reporting its last proxy's bounds/state
// (docs/tab-model.md "Extensions"). Presentation METADATA only -- never
// membership, order, or selection, which stay derived.
//
// Bounded by the catalog: every Record() names the spaces that still exist
// and drops the rest, so a deleted space's entry cannot outlive the next
// write.
class SpaceProxyMetadataCache {
 public:
  SpaceProxyMetadataCache();
  SpaceProxyMetadataCache(const SpaceProxyMetadataCache&) = delete;
  SpaceProxyMetadataCache& operator=(const SpaceProxyMetadataCache&) = delete;
  ~SpaceProxyMetadataCache();

  // Records `space_key`'s metadata and drops every entry not in
  // `live_space_keys`. `space_key` is kept even when it is not listed: the
  // proxy that just reported it is live.
  void Record(const std::string& space_key,
              ProxyMetadata metadata,
              const std::set<std::string>& live_space_keys);
  const ProxyMetadata* Find(const std::string& space_key) const;
  size_t size() const { return entries_.size(); }

 private:
  std::map<std::string, ProxyMetadata> entries_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_SPACE_PROXY_METADATA_CACHE_H_
