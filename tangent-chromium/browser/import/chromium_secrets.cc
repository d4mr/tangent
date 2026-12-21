// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/chromium_secrets.h"

#include <algorithm>
#include <utility>

#include "third_party/boringssl/src/include/openssl/cipher.h"
#include "third_party/boringssl/src/include/openssl/evp.h"

namespace tangent::onboarding {
namespace {
// components/os_crypt, macOS: AES-128-CBC with a constant IV of spaces. A
// browser that couldn't reach its Keychain item wrote with the key derived
// from an empty password, so both are tried.
constexpr std::array<uint8_t, 16> kIv = {' ', ' ', ' ', ' ', ' ', ' ',
                                         ' ', ' ', ' ', ' ', ' ', ' ',
                                         ' ', ' ', ' ', ' '};
constexpr std::array<uint8_t, 16> kEmptyPasswordKey = {
    0xd0, 0xd0, 0xec, 0x9c, 0x7d, 0x77, 0xd4, 0x3a,
    0xc5, 0x41, 0x87, 0xfa, 0x48, 0x18, 0xd1, 0x7f};

std::optional<SecretBytes> Open(base::span<const uint8_t, 16> key,
                                base::span<const uint8_t> data) {
  SecretBytes out(data.size() + EVP_MAX_BLOCK_LENGTH);
  bssl::ScopedEVP_CIPHER_CTX ctx;
  int length = 0;
  int rest = 0;
  if (!EVP_DecryptInit_ex(ctx.get(), EVP_aes_128_cbc(), nullptr, key.data(),
                          kIv.data()) ||
      !EVP_DecryptUpdate(ctx.get(), out.writable().data(), &length,
                         data.data(), static_cast<int>(data.size())) ||
      !EVP_DecryptFinal_ex(
          ctx.get(),
          out.writable().subspan(static_cast<size_t>(length)).data(), &rest))
    return std::nullopt;
  out.Truncate(static_cast<size_t>(length + rest));
  return out;
}
}  // namespace

SafeStorageKey::SafeStorageKey(SecretBytes key) : key_(std::move(key)) {}
SafeStorageKey::~SafeStorageKey() = default;

std::optional<SafeStorageKey> SafeStorageKey::FromPassword(
    std::string_view password) {
  static constexpr uint8_t kSalt[] = {'s', 'a', 'l', 't', 'y',
                                      's', 'a', 'l', 't'};
  static constexpr unsigned kRounds = 1003;
  SecretBytes key(kSize);
  if (password.empty() ||
      PKCS5_PBKDF2_HMAC_SHA1(password.data(), password.size(), kSalt,
                             sizeof(kSalt), kRounds, key.size(),
                             key.writable().data()) != 1)
    return std::nullopt;
  return SafeStorageKey(std::move(key));
}

base::span<const uint8_t, SafeStorageKey::kSize> SafeStorageKey::bytes() const {
  return key_.span().first<kSize>();
}

SafeStorageKey SafeStorageKey::Clone() const {
  return SafeStorageKey(SecretBytes(key_.span()));
}

std::optional<SecretBytes> SafeStorageKey::Decrypt(
    base::span<const uint8_t> value) const {
  static constexpr uint8_t kPrefix[] = {'v', '1', '0'};
  if (value.size() < 3 || value.size() > 64 * 1024 * 1024 ||
      !std::ranges::equal(value.first<3>(), kPrefix))
    return std::nullopt;
  const auto data = value.subspan<3>();
  if (data.empty())
    return SecretBytes();
  if (data.size() % 16)
    return std::nullopt;
  auto text = Open(bytes(), data);
  return text ? std::move(text) : Open(kEmptyPasswordKey, data);
}

}  // namespace tangent::onboarding
