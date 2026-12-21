// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/secret_bytes.h"

#include <utility>

#include "third_party/boringssl/src/include/openssl/mem.h"

namespace tangent::onboarding {

SecretBytes::SecretBytes() = default;
SecretBytes::SecretBytes(size_t size) : bytes_(size) {}
SecretBytes::SecretBytes(std::vector<uint8_t> bytes)
    : bytes_(std::move(bytes)) {}
SecretBytes::SecretBytes(base::span<const uint8_t> bytes)
    : bytes_(bytes.begin(), bytes.end()) {}
SecretBytes::SecretBytes(std::string_view text)
    : SecretBytes(base::as_byte_span(text)) {}
SecretBytes::SecretBytes(SecretBytes&& other)
    : bytes_(std::exchange(other.bytes_, {})) {}
SecretBytes& SecretBytes::operator=(SecretBytes&& other) {
  if (this != &other) {
    Clear();
    bytes_ = std::exchange(other.bytes_, {});
  }
  return *this;
}
SecretBytes::~SecretBytes() {
  Clear();
}

void SecretBytes::Clear() {
  OPENSSL_cleanse(bytes_.data(), bytes_.size());
  bytes_.clear();
}

void SecretBytes::Truncate(size_t size) {
  if (size < bytes_.size()) {
    auto tail = base::span(bytes_).subspan(size);
    OPENSSL_cleanse(tail.data(), tail.size());
    bytes_.resize(size);
  }
}

void WipeString(std::string& text) {
  OPENSSL_cleanse(text.data(), text.size());
  text.clear();
}

}  // namespace tangent::onboarding
