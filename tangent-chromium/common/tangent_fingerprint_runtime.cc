// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/common/tangent_fingerprint_runtime.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <deque>
#include <string>
#include <string_view>

#include "base/no_destructor.h"
#include "base/rand_util.h"
#include "base/strings/string_util.h"
#include "base/synchronization/lock.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent::privacy {

namespace {

// SplitMix64 mixing step (public-domain permutation).
uint64_t SplitMix64(uint64_t x) {
  x += 0x9e3779b97f4a7c15ULL;
  x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
  x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
  return x ^ (x >> 31);
}

// FNV-1a 64-bit hash for short origin keys.
uint64_t Fnv1a64(std::string_view data) {
  uint64_t hash = 14695981039346656037ULL;
  for (unsigned char c : data) {
    hash ^= static_cast<uint64_t>(c);
    hash *= 1099511628211ULL;
  }
  return hash;
}

uint64_t NonZeroSeed(uint64_t candidate) {
  if (candidate != 0) {
    return candidate;
  }
  uint64_t generated = base::RandUint64();
  return generated != 0 ? generated : 0x54616e67656e7453ULL;
}

struct RuntimeState {
  RuntimeState() : session_seed(NonZeroSeed(0)) {}

  std::atomic<bool> enabled{true};
  std::atomic<uint64_t> session_seed{0};

  base::Lock proxy_lock;
  std::string extension_update_proxy_url;
  std::deque<GURL> interned_extension_proxy_urls;
  std::atomic<const GURL*> extension_update_proxy_gurl{nullptr};
};

RuntimeState& GetState() {
  static base::NoDestructor<RuntimeState> state;
  return *state;
}

// Convert a 64-bit pseudo-random value into [-1.0, 1.0].
double SignedUnitDouble(uint64_t bits) {
  // Use top 53 bits for uniform double in [0, 1).
  const double unit = static_cast<double>(bits >> 11) * (1.0 / 9007199254740992.0);
  return (unit * 2.0) - 1.0;
}

}  // namespace

std::string SanitizeHttpsProxyUrl(std::string_view raw) {
  std::string trimmed(base::TrimWhitespaceASCII(raw, base::TRIM_ALL));
  if (trimmed.empty()) {
    return std::string();
  }
  const GURL url(trimmed);
  if (!url.is_valid() || !url.SchemeIs(url::kHttpsScheme) || url.has_query() ||
      url.has_ref() || url.has_username() || url.has_password()) {
    return std::string();
  }
  return std::string(base::TrimString(url.spec(), "/", base::TRIM_TRAILING));
}

void SetExtensionUpdateProxyUrl(std::string_view raw_url) {
  std::string clean = SanitizeHttpsProxyUrl(raw_url);
  RuntimeState& state = GetState();
  base::AutoLock lock(state.proxy_lock);
  state.extension_update_proxy_url = clean;
  if (clean.empty()) {
    state.extension_update_proxy_gurl.store(nullptr, std::memory_order_release);
    return;
  }
  state.interned_extension_proxy_urls.emplace_back(clean);
  state.extension_update_proxy_gurl.store(
      &state.interned_extension_proxy_urls.back(), std::memory_order_release);
}

std::string GetExtensionUpdateProxyUrl() {
  RuntimeState& state = GetState();
  base::AutoLock lock(state.proxy_lock);
  return state.extension_update_proxy_url;
}

const GURL* GetExtensionUpdateProxyGUrl() {
  return GetState().extension_update_proxy_gurl.load(std::memory_order_acquire);
}

void SetFingerprintShieldConfig(bool enabled, uint64_t session_seed) {
  RuntimeState& state = GetState();
  if (session_seed != 0) {
    state.session_seed.store(session_seed, std::memory_order_relaxed);
  }
  state.enabled.store(enabled, std::memory_order_release);
}

bool IsFingerprintShieldEnabled() {
  return GetState().enabled.load(std::memory_order_acquire);
}

uint64_t GetFingerprintSessionSeed() {
  return GetState().session_seed.load(std::memory_order_relaxed);
}

uint64_t DeriveOriginSeed(std::string_view origin_key) {
  const uint64_t base_seed = GetFingerprintSessionSeed();
  if (origin_key.empty()) {
    return SplitMix64(base_seed ^ 0x4f7061717565ULL);
  }
  return SplitMix64(base_seed ^ Fnv1a64(origin_key));
}

void ApplyCanvasPixelNoise(uint64_t origin_seed,
                           uint8_t* pixels,
                           int width,
                           int height,
                           size_t row_bytes) {
  if (!pixels || width <= 0 || height <= 0 ||
      row_bytes < static_cast<size_t>(width) * 4) {
    return;
  }

  const uint64_t dim_seed =
      SplitMix64(origin_seed ^ (static_cast<uint64_t>(width) << 32) ^
                 static_cast<uint64_t>(height));
  const size_t total_pixels =
      static_cast<size_t>(width) * static_cast<size_t>(height);
  const size_t max_modifications = std::min<size_t>(16, total_pixels);
  const size_t max_attempts = max_modifications * 4;

  uint64_t state = dim_seed;
  size_t modified = 0;
  for (size_t attempt = 0;
       attempt < max_attempts && modified < max_modifications; ++attempt) {
    state = SplitMix64(state + attempt + 1);
    const size_t idx = static_cast<size_t>(state % total_pixels);
    const size_t y = idx / static_cast<size_t>(width);
    const size_t x = idx % static_cast<size_t>(width);
    uint8_t* px = pixels + (y * row_bytes) + (x * 4);

    // Leave fully transparent pixels untouched so blank canvases stay clean.
    if (px[3] == 0) {
      continue;
    }

    // Deterministically pick one of the 3 color channels (0, 1, 2) and nudge
    // by +/-1 LSB while staying inside [0, alpha] (valid for premultiplied
    // and unpremultiplied pixels alike).
    const size_t channel = static_cast<size_t>((state >> 48) % 3);
    const bool increment = ((state >> 56) & 1) != 0;
    const uint8_t upper = px[3];
    if (increment) {
      if (px[channel] < upper) {
        px[channel] += 1;
      } else if (px[channel] > 0) {
        px[channel] -= 1;
      }
    } else {
      if (px[channel] > 0) {
        px[channel] -= 1;
      } else if (px[channel] < upper) {
        px[channel] += 1;
      }
    }
    ++modified;
  }
}

double MeasureTextScaleFactor(uint64_t origin_seed) {
  const uint64_t h = SplitMix64(origin_seed ^ 0x546578744d6574ULL);
  return 1.0 + SignedUnitDouble(h) * 1e-4;
}

double ClientRectJitter(uint64_t origin_seed, uint32_t axis) {
  const uint64_t h =
      SplitMix64(origin_seed ^ (0x526563744a6974ULL + static_cast<uint64_t>(axis) * 0x10101ULL));
  return SignedUnitDouble(h) * 1e-4;
}

void ApplyAudioChannelNoise(uint64_t origin_seed,
                            float* samples,
                            size_t sample_count,
                            uint32_t channel_index) {
  if (!samples || sample_count == 0) {
    return;
  }
  const uint64_t chan_seed =
      SplitMix64(origin_seed ^ 0x417564696f4e73ULL ^
                 (static_cast<uint64_t>(channel_index) << 17));
  // Deterministically apply tiny ~1e-7 multiplicative/additive perturbation on
  // a stride across the buffer so hashing rendered audio differs per origin
  // while remaining far below human hearing (~-140 dB).
  const size_t stride = std::max<size_t>(1, sample_count / 64);
  uint64_t state = chan_seed;
  for (size_t i = 0; i < sample_count; i += stride) {
    const float v = samples[i];
    if (!std::isfinite(v) || v == 0.0f) {
      continue;
    }
    state = SplitMix64(state + i + 1);
    const float delta = static_cast<float>(SignedUnitDouble(state) * 1e-7);
    samples[i] = v + delta;
  }
}

std::string_view MaskedWebGLVendor() {
  return "Google Inc. (Apple)";
}

std::string_view MaskedWebGLRenderer() {
  return "ANGLE (Apple, ANGLE Metal Renderer: Apple GPU, Unspecified Version)";
}

unsigned BucketedHardwareConcurrency(unsigned real_cores) {
  if (!IsFingerprintShieldEnabled()) {
    return real_cores;
  }
  return real_cores <= 4 ? 4u : 8u;
}

}  // namespace tangent::privacy
