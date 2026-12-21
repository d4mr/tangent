// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_SECRET_BYTES_H_
#define TANGENT_BROWSER_IMPORT_SECRET_BYTES_H_

#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

#include "base/containers/span.h"
#include "base/strings/string_view_util.h"

namespace tangent::onboarding {

// A decrypted value or a key. It exists once, moves without leaving a copy
// behind, and is overwritten before its memory is freed. It has no stream
// operator, so it can't end up in a log or a test failure by accident.
class SecretBytes {
 public:
  SecretBytes();
  explicit SecretBytes(size_t size);
  explicit SecretBytes(std::vector<uint8_t> bytes);
  explicit SecretBytes(base::span<const uint8_t> bytes);
  explicit SecretBytes(std::string_view text);
  SecretBytes(SecretBytes&& other);
  SecretBytes& operator=(SecretBytes&& other);
  SecretBytes(const SecretBytes&) = delete;
  SecretBytes& operator=(const SecretBytes&) = delete;
  ~SecretBytes();

  void Clear();
  // Shrinks in place. The tail is overwritten.
  void Truncate(size_t size);
  bool empty() const { return bytes_.empty(); }
  size_t size() const { return bytes_.size(); }
  base::span<const uint8_t> span() const { return bytes_; }
  base::span<uint8_t> writable() { return bytes_; }
  std::string_view view() const { return base::as_string_view(span()); }

 private:
  std::vector<uint8_t> bytes_;
};

// For the short time a plain string is unavoidable.
void WipeString(std::string& text);

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_SECRET_BYTES_H_
