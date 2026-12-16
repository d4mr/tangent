// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_COMMON_TANGENT_FINGERPRINT_RUNTIME_H_
#define TANGENT_COMMON_TANGENT_FINGERPRINT_RUNTIME_H_

#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

#include "base/component_export.h"

class GURL;

namespace tangent::privacy {

// Validates a user-configured HTTPS proxy/mirror URL:
// - Returns empty string if blank or invalid.
// - Requires plain https:// with no userinfo, query, or fragment.
// - Strips trailing slashes for uniform prefix concatenation.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
std::string SanitizeHttpsProxyUrl(std::string_view raw);

// Process-wide extension update proxy URL synced from Local State in the
// browser process. Empty / null means fall back to Chromium's default URL.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
void SetExtensionUpdateProxyUrl(std::string_view raw_url);
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
std::string GetExtensionUpdateProxyUrl();
// Lifetime-stable pointer for APIs returning `const GURL&` (null when unset).
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
const GURL* GetExtensionUpdateProxyGUrl();

// Renderer-side fingerprinting shield configuration pushed from the browser
// process via RendererConfiguration::SetConfiguration (and defaulted on with a
// random session seed before the first IPC arrives).
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
void SetFingerprintShieldConfig(bool enabled, uint64_t session_seed);

COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
bool IsFingerprintShieldEnabled();

COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
uint64_t GetFingerprintSessionSeed();

// Derives a stable, deterministic per-session + per-origin 64-bit seed.
// Empty/opaque origins fall back to the session seed.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
uint64_t DeriveOriginSeed(std::string_view origin_key);

// Applies imperceptible deterministic +/-1 LSB noise to up to 16 non-transparent
// RGBA/BGRA pixels seeded by (origin_seed, width, height). Does nothing if
// disabled, empty, or all pixels have alpha == 0.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
void ApplyCanvasPixelNoise(uint64_t origin_seed,
                           uint8_t* pixels,
                           int width,
                           int height,
                           size_t row_bytes);

// Deterministic scale factor in [1.0 - 1e-4, 1.0 + 1e-4] for measureText().
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
double MeasureTextScaleFactor(uint64_t origin_seed);

// Deterministic sub-pixel jitter in [-1e-4, +1e-4] for DOMRect coordinates.
// `axis`: 0=x, 1=y, 2=width, 3=height.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
double ClientRectJitter(uint64_t origin_seed, uint32_t axis);

// Applies imperceptible deterministic noise (~1e-7) to rendered OfflineAudio
// samples for fingerprinting resistance without audible distortion.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
void ApplyAudioChannelNoise(uint64_t origin_seed,
                            float* samples,
                            size_t sample_count,
                            uint32_t channel_index);

// Generic macOS ANGLE vendor/renderer strings returned when fingerprinting
// protection is active, hiding the exact Apple Silicon core/GPU SKU.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
std::string_view MaskedWebGLVendor();

COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
std::string_view MaskedWebGLRenderer();

// Buckets navigator.hardwareConcurrency to {4, 8} when fingerprinting
// protection is active so uncommon CPU core counts do not fingerprint devices.
COMPONENT_EXPORT(TANGENT_PRIVACY_RUNTIME)
unsigned BucketedHardwareConcurrency(unsigned real_cores);

}  // namespace tangent::privacy

#endif  // TANGENT_COMMON_TANGENT_FINGERPRINT_RUNTIME_H_
