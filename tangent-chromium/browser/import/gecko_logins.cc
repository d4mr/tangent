// Copyright 2026 The Tangent Authors
//
// Firefox and Zen keep the key for saved passwords in key4.db, wrapped with
// the primary password (which is empty unless the person set one). Formats:
// security/nss/lib/softoken/{sftkpwd,lowpbe,sdb}.c and pk11wrap/pk11sdr.c for
// the keys and logins.json, mozilla/application-services components/logins
// for the newer logins.db.
#include <algorithm>
#include <array>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/base64.h"
#include "base/base64url.h"
#include "base/files/file_util.h"
#include "base/json/json_reader.h"
#include "base/strings/cstring_view.h"
#include "base/strings/string_split.h"
#include "base/strings/string_util.h"
#include "sql/statement.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_logins.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "third_party/boringssl/src/include/openssl/aead.h"
#include "third_party/boringssl/src/include/openssl/bytestring.h"
#include "third_party/boringssl/src/include/openssl/cipher.h"
#include "third_party/boringssl/src/include/openssl/digest.h"
#include "third_party/boringssl/src/include/openssl/evp.h"
#include "third_party/boringssl/src/include/openssl/hmac.h"

namespace tangent::onboarding {
namespace {
using Bytes = base::span<const uint8_t>;
constexpr int64_t kMaxBytes = 256 * 1024 * 1024;
constexpr size_t kMaxLogins = 50000;
constexpr uint64_t kMaxRounds = 10'000'000;

// Object identifiers, DER content only.
constexpr uint8_t kPbes2[] = {0x2a, 0x86, 0x48, 0x86, 0xf7,
                              0x0d, 0x01, 0x05, 0x0d};
constexpr uint8_t kPbkdf2[] = {0x2a, 0x86, 0x48, 0x86, 0xf7,
                               0x0d, 0x01, 0x05, 0x0c};
constexpr uint8_t kHmacSha256[] = {0x2a, 0x86, 0x48, 0x86,
                                   0xf7, 0x0d, 0x02, 0x09};
constexpr uint8_t kAes256Cbc[] = {0x60, 0x86, 0x48, 0x01, 0x65,
                                  0x03, 0x04, 0x01, 0x2a};
constexpr uint8_t kDes3Cbc[] = {0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x03, 0x07};
constexpr uint8_t kOldPbe[] = {0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d,
                               0x01, 0x0c, 0x05, 0x01, 0x03};
// The identifier of the key that protects logins.json.
constexpr uint8_t kLoginKeyId[] = {0xf8, 0, 0, 0, 0, 0, 0, 0,
                                   0,    0, 0, 0, 0, 0, 0, 1};
constexpr std::string_view kRustKeyLabel = "as-logins-key";

Bytes Span(const CBS& cbs) {
  // SAFETY: a CBS always describes one valid range.
  return UNSAFE_BUFFERS(base::span(CBS_data(&cbs), CBS_len(&cbs)));
}
template <size_t N>
bool Is(const CBS& cbs, const uint8_t (&oid)[N]) {
  return std::ranges::equal(Span(cbs), oid);
}
CBS Reader(Bytes bytes) {
  CBS cbs;
  CBS_init(&cbs, bytes.data(), bytes.size());
  return cbs;
}
bool Take(CBS& from, CBS& out, CBS_ASN1_TAG tag) {
  return CBS_get_asn1(&from, &out, tag);
}

std::optional<SecretBytes> Cbc(const EVP_CIPHER* cipher,
                               Bytes key,
                               Bytes iv,
                               Bytes data) {
  if (key.size() != EVP_CIPHER_key_length(cipher) ||
      iv.size() != EVP_CIPHER_iv_length(cipher) || data.empty() ||
      data.size() > 1024 * 1024)
    return std::nullopt;
  SecretBytes out(data.size() + EVP_MAX_BLOCK_LENGTH);
  bssl::ScopedEVP_CIPHER_CTX ctx;
  int length = 0;
  int rest = 0;
  if (!EVP_DecryptInit_ex(ctx.get(), cipher, nullptr, key.data(), iv.data()) ||
      !EVP_DecryptUpdate(ctx.get(), out.writable().data(), &length,
                         data.data(), static_cast<int>(data.size())) ||
      !EVP_DecryptFinal_ex(
          ctx.get(),
          out.writable().subspan(static_cast<size_t>(length)).data(), &rest))
    return std::nullopt;
  out.Truncate(static_cast<size_t>(length + rest));
  return out;
}

SecretBytes Sha1(std::initializer_list<Bytes> parts) {
  SecretBytes out(EVP_MD_size(EVP_sha1()));
  bssl::ScopedEVP_MD_CTX ctx;
  EVP_DigestInit_ex(ctx.get(), EVP_sha1(), nullptr);
  for (Bytes part : parts)
    EVP_DigestUpdate(ctx.get(), part.data(), part.size());
  EVP_DigestFinal_ex(ctx.get(), out.writable().data(), nullptr);
  return out;
}
SecretBytes HmacSha1(Bytes key, std::initializer_list<Bytes> parts) {
  SecretBytes out(EVP_MD_size(EVP_sha1()));
  bssl::ScopedHMAC_CTX ctx;
  HMAC_Init_ex(ctx.get(), key.data(), key.size(), EVP_sha1(), nullptr);
  for (Bytes part : parts)
    HMAC_Update(ctx.get(), part.data(), part.size());
  HMAC_Final(ctx.get(), out.writable().data(), nullptr);
  return out;
}

// The database password is mixed with a salt for the whole database first.
SecretBytes PassKey(Bytes salt, std::string_view password) {
  const EVP_MD* md = salt.size() == 48 ? EVP_sha384() : EVP_sha1();
  SecretBytes out(EVP_MD_size(md));
  bssl::ScopedEVP_MD_CTX ctx;
  EVP_DigestInit_ex(ctx.get(), md, nullptr);
  EVP_DigestUpdate(ctx.get(), salt.data(), salt.size());
  EVP_DigestUpdate(ctx.get(), password.data(), password.size());
  EVP_DigestFinal_ex(ctx.get(), out.writable().data(), nullptr);
  return out;
}

// Current profiles: PBKDF2-HMAC-SHA256 and AES-256-CBC. NSS stores the IV as
// a DER string and uses its 16 encoded bytes, header included.
std::optional<SecretBytes> OpenPbes2(CBS params, Bytes data, Bytes pass) {
  CBS kdf, kdf_oid, kdf_params, salt, cipher, cipher_oid, prf, prf_oid;
  uint64_t rounds = 0;
  uint64_t length = 32;
  if (!Take(params, kdf, CBS_ASN1_SEQUENCE) ||
      !Take(params, cipher, CBS_ASN1_SEQUENCE) ||
      !Take(kdf, kdf_oid, CBS_ASN1_OBJECT) || !Is(kdf_oid, kPbkdf2) ||
      !Take(kdf, kdf_params, CBS_ASN1_SEQUENCE) ||
      !Take(kdf_params, salt, CBS_ASN1_OCTETSTRING) ||
      !CBS_get_asn1_uint64(&kdf_params, &rounds) || !rounds ||
      rounds > kMaxRounds)
    return std::nullopt;
  if (CBS_peek_asn1_tag(&kdf_params, CBS_ASN1_INTEGER) &&
      !CBS_get_asn1_uint64(&kdf_params, &length))
    return std::nullopt;
  if (length != 32 || !Take(kdf_params, prf, CBS_ASN1_SEQUENCE) ||
      !Take(prf, prf_oid, CBS_ASN1_OBJECT) || !Is(prf_oid, kHmacSha256) ||
      !Take(cipher, cipher_oid, CBS_ASN1_OBJECT) ||
      !Is(cipher_oid, kAes256Cbc))
    return std::nullopt;
  // What is left of the cipher's parameters is the IV, in either form.
  Bytes iv = Span(cipher);
  if (iv.size() == 18 && iv[0] == 0x04 && iv[1] == 0x10)
    iv = iv.subspan<2>();
  SecretBytes key(32);
  if (!PKCS5_PBKDF2_HMAC(reinterpret_cast<const char*>(pass.data()),
                         pass.size(), CBS_data(&salt), CBS_len(&salt),
                         static_cast<unsigned>(rounds), EVP_sha256(),
                         key.size(), key.writable().data()))
    return std::nullopt;
  return Cbc(EVP_aes_256_cbc(), key.span(), iv, data);
}

// Profiles not opened since early 2020: SHA-1 and triple DES.
std::optional<SecretBytes> OpenOldPbe(CBS params, Bytes data, Bytes pass) {
  CBS salt;
  if (!Take(params, salt, CBS_ASN1_OCTETSTRING) || CBS_len(&salt) > 20)
    return std::nullopt;
  const Bytes entry = Span(salt);
  std::array<uint8_t, 20> padded{};
  base::span(padded).copy_prefix_from(entry);
  const auto chained = Sha1({pass, entry});
  const auto first = HmacSha1(chained.span(), {padded, entry});
  const auto link = HmacSha1(chained.span(), {padded});
  const auto second = HmacSha1(chained.span(), {link.span(), entry});
  SecretBytes both(40);
  auto [head, tail] = both.writable().split_at<20>();
  head.copy_from(first.span());
  tail.copy_from(second.span());
  return Cbc(EVP_des_ede3_cbc(), both.span().first<24>(),
             both.span().last<8>(), data);
}

// SEQUENCE { AlgorithmIdentifier, OCTET STRING }, wrapped with the password.
std::optional<SecretBytes> Unwrap(Bytes der, Bytes pass) {
  CBS in = Reader(der);
  CBS outer, algorithm, oid, params, data;
  if (!Take(in, outer, CBS_ASN1_SEQUENCE) ||
      !Take(outer, algorithm, CBS_ASN1_SEQUENCE) ||
      !Take(outer, data, CBS_ASN1_OCTETSTRING) ||
      !Take(algorithm, oid, CBS_ASN1_OBJECT) ||
      !Take(algorithm, params, CBS_ASN1_SEQUENCE))
    return std::nullopt;
  if (Is(oid, kPbes2))
    return OpenPbes2(params, Span(data), pass);
  if (Is(oid, kOldPbe))
    return OpenOldPbe(params, Span(data), pass);
  return std::nullopt;
}

struct Keys {
  // logins.json: one key per algorithm, told apart by length.
  SecretBytes des3;
  SecretBytes aes;
  // logins.db.
  SecretBytes rust;
};

LoginStatus ReadKeys(const base::FilePath& path,
                     std::string_view primary_password,
                     Keys& keys) {
  DatabaseCopy copy(sql::Database::Tag{"FirefoxImporter"});
  if (!copy.Open(path, kMaxBytes))
    return LoginStatus::kUnreadable;
  auto& db = copy.db();
  if (!db.DoesColumnExist("metaData", "item2") ||
      !db.DoesColumnExist("nssPrivate", "a11") ||
      !db.DoesColumnExist("nssPrivate", "a102"))
    return LoginStatus::kUnreadable;
  sql::Statement check(db.GetUniqueStatement(
      "SELECT item1,item2 FROM metaData WHERE id='password'"));
  if (!check.is_valid() || !check.Step())
    return LoginStatus::kUnreadable;
  const auto pass = PassKey(check.ColumnBlob(0), primary_password);
  const auto word = Unwrap(check.ColumnBlob(1), pass.span());
  if (!word || word->view() != "password-check") {
    // An unknown format and a wrong password look the same from here. With
    // the known outer shape it is a password.
    CBS in = Reader(check.ColumnBlob(1));
    CBS outer;
    return Take(in, outer, CBS_ASN1_SEQUENCE) ? LoginStatus::kPrimaryPassword
                                              : LoginStatus::kUnreadable;
  }
  const bool labels = db.DoesColumnExist("nssPrivate", "a3");
  sql::Statement rows(db.GetUniqueStatement(
      labels ? base::cstring_view(
                   "SELECT a11,a102,a3 FROM nssPrivate LIMIT 1000")
             : "SELECT a11,a102,'' FROM nssPrivate LIMIT 1000"));
  while (rows.is_valid() && rows.Step()) {
    const bool rust =
        base::as_string_view(rows.ColumnBlob(2)) == kRustKeyLabel;
    if (!rust && !std::ranges::equal(rows.ColumnBlob(1), kLoginKeyId))
      continue;
    auto key = Unwrap(rows.ColumnBlob(0), pass.span());
    if (!key)
      continue;
    if (rust)
      keys.rust = std::move(*key);
    else if (key->size() == 24)
      keys.des3 = std::move(*key);
    else if (key->size() == 32)
      keys.aes = std::move(*key);
  }
  return keys.des3.empty() && keys.aes.empty() && keys.rust.empty()
             ? LoginStatus::kUnreadable
             : LoginStatus::kOk;
}

// One field of logins.json: base64 of SEQUENCE { key id, algorithm, data }.
std::optional<SecretBytes> OpenField(const std::string* text,
                                     const Keys& keys) {
  if (!text)
    return std::nullopt;
  const auto der = base::Base64Decode(*text);
  if (!der)
    return std::nullopt;
  CBS in = Reader(*der);
  CBS outer, id, algorithm, oid, iv, data;
  if (!Take(in, outer, CBS_ASN1_SEQUENCE) ||
      !Take(outer, id, CBS_ASN1_OCTETSTRING) || !Is(id, kLoginKeyId) ||
      !Take(outer, algorithm, CBS_ASN1_SEQUENCE) ||
      !Take(outer, data, CBS_ASN1_OCTETSTRING) ||
      !Take(algorithm, oid, CBS_ASN1_OBJECT) ||
      !Take(algorithm, iv, CBS_ASN1_OCTETSTRING))
    return std::nullopt;
  if (Is(oid, kAes256Cbc))
    return Cbc(EVP_aes_256_cbc(), keys.aes.span(), Span(iv), Span(data));
  if (Is(oid, kDes3Cbc))
    return Cbc(EVP_des_ede3_cbc(), keys.des3.span(), Span(iv), Span(data));
  return std::nullopt;
}

struct Entry {
  std::string guid;
  ImportedLogin login;
};

GURL Site(std::string_view origin) {
  GURL url(origin);
  // Firefox stores its own account under a chrome:// name.
  return url.SchemeIsHTTPOrHTTPS() ? url : GURL();
}

bool ReadJson(const base::FilePath& path,
              const Keys& keys,
              std::vector<Entry>& out,
              LoginResult& result,
              DecryptTally& tally) {
  const auto text = ReadSourceFile(path, kMaxBytes);
  if (!text)
    return false;
  const auto root = base::JSONReader::ReadDict(*text, base::JSON_PARSE_RFC);
  const auto* list = root ? root->FindList("logins") : nullptr;
  if (!list)
    return false;
  for (const auto& value : *list) {
    const auto* row = value.GetIfDict();
    const auto* origin = row ? row->FindString("hostname") : nullptr;
    if (!origin || !Site(*origin).is_valid())
      continue;
    if (out.size() >= kMaxLogins) {
      ++result.skipped;
      continue;
    }
    auto username = OpenField(row->FindString("encryptedUsername"), keys);
    auto password = OpenField(row->FindString("encryptedPassword"), keys);
    if (!username || !password || !base::IsStringUTF8(username->view()) ||
        !base::IsStringUTF8(password->view())) {
      ++tally.failed;
      continue;
    }
    ++tally.opened;
    if (password->empty())
      continue;
    Entry entry;
    if (const auto* guid = row->FindString("guid"))
      entry.guid = *guid;
    entry.login.url = Site(*origin);
    entry.login.username = std::string(username->view());
    entry.login.password = std::move(*password);
    entry.login.changed = base::Time::FromMillisecondsSinceUnixEpoch(
        row->FindDouble("timePasswordChanged").value_or(0));
    out.push_back(std::move(entry));
  }
  return true;
}

// Compact JWE, "dir" with A256GCM: header..iv.data.tag, base64url.
std::optional<SecretBytes> OpenJwe(std::string_view text, Bytes key) {
  const auto parts = base::SplitStringPiece(
      text, ".", base::KEEP_WHITESPACE, base::SPLIT_WANT_ALL);
  if (parts.size() != 5 || !parts[1].empty() || key.size() != 32)
    return std::nullopt;
  std::array<std::string, 5> raw;
  for (size_t i : {0u, 2u, 3u, 4u}) {
    if (!base::Base64UrlDecode(
            parts[i], base::Base64UrlDecodePolicy::IGNORE_PADDING, &raw[i]))
      return std::nullopt;
  }
  const auto header = base::JSONReader::ReadDict(raw[0], base::JSON_PARSE_RFC);
  const auto* alg = header ? header->FindString("alg") : nullptr;
  const auto* enc = header ? header->FindString("enc") : nullptr;
  if (!alg || *alg != "dir" || !enc || *enc != "A256GCM" ||
      raw[2].size() != 12 || raw[4].size() != 16)
    return std::nullopt;
  const std::string sealed = raw[3] + raw[4];
  const auto in = base::as_byte_span(sealed);
  const auto iv = base::as_byte_span(raw[2]);
  const auto extra = base::as_byte_span(parts[0]);
  SecretBytes out(in.size());
  size_t length = 0;
  bssl::ScopedEVP_AEAD_CTX ctx;
  if (!EVP_AEAD_CTX_init(ctx.get(), EVP_aead_aes_256_gcm(), key.data(),
                         key.size(), 16, nullptr) ||
      !EVP_AEAD_CTX_open(ctx.get(), out.writable().data(), &length, out.size(),
                         iv.data(), iv.size(), in.data(), in.size(),
                         extra.data(), extra.size()))
    return std::nullopt;
  out.Truncate(length);
  return out;
}

bool ReadRustStore(const base::FilePath& path,
                   const Keys& keys,
                   std::vector<Entry>& out,
                   std::set<std::string>& deleted,
                   LoginResult& result,
                   DecryptTally& tally) {
  DatabaseCopy copy(sql::Database::Tag{"FirefoxImporter"});
  if (!copy.Open(path, kMaxBytes))
    return false;
  auto& db = copy.db();
  if (!db.DoesColumnExist("loginsL", "secFields") ||
      !db.DoesColumnExist("loginsL", "is_deleted") ||
      !db.DoesColumnExist("loginsM", "secFields") ||
      !db.DoesColumnExist("loginsM", "is_overridden"))
    return false;
  sql::Statement gone(
      db.GetUniqueStatement("SELECT guid FROM loginsL WHERE is_deleted=1"));
  while (gone.is_valid() && gone.Step())
    deleted.insert(gone.ColumnString(0));
  // The local table overlays the synced one.
  sql::Statement rows(db.GetUniqueStatement(
      "SELECT guid,origin,secFields,timePasswordChanged FROM loginsL "
      "WHERE is_deleted=0 UNION ALL "
      "SELECT guid,origin,secFields,timePasswordChanged FROM loginsM "
      "WHERE is_overridden=0 LIMIT 50001"));
  if (!rows.is_valid())
    return false;
  std::set<std::string> seen;
  while (rows.Step()) {
    const GURL url = Site(rows.ColumnStringView(1));
    if (!url.is_valid() || deleted.contains(rows.ColumnString(0)) ||
        !seen.insert(rows.ColumnString(0)).second)
      continue;
    if (out.size() >= kMaxLogins) {
      ++result.skipped;
      continue;
    }
    const auto text = OpenJwe(rows.ColumnStringView(2), keys.rust.span());
    auto fields = text ? base::JSONReader::ReadDict(text->view(),
                                                    base::JSON_PARSE_RFC)
                       : std::nullopt;
    auto* username = fields ? fields->FindString("u") : nullptr;
    auto* password = fields ? fields->FindString("p") : nullptr;
    if (!username || !password) {
      ++tally.failed;
      continue;
    }
    ++tally.opened;
    Entry entry;
    entry.guid = rows.ColumnString(0);
    entry.login.url = url;
    entry.login.username = *username;
    entry.login.password = SecretBytes(std::string_view(*password));
    entry.login.changed =
        base::Time::FromMillisecondsSinceUnixEpoch(rows.ColumnInt64(3));
    WipeString(*password);
    if (!entry.login.password.empty())
      out.push_back(std::move(entry));
  }
  return rows.Succeeded();
}
}  // namespace

LoginResult ReadGeckoLogins(const Source& source,
                            std::string_view primary_password) {
  if (!HasLoginStore(source))
    return LoginResult(LoginStatus::kNone);
  Keys keys;
  if (const auto status = ReadKeys(source.path.Append("key4.db"),
                                   primary_password, keys);
      status != LoginStatus::kOk)
    return LoginResult(status);
  LoginResult result;
  DecryptTally tally;
  std::vector<Entry> entries;
  // Also what the newer store deleted, which the older file may still have.
  std::set<std::string> guids;
  bool failed = false;
  // Newer versions keep both files during a transition, so an entry can be in
  // both. The newer store is read first and wins for the same identifier.
  const auto rust = source.path.Append("logins.db");
  if (base::GetFileSize(rust).value_or(0) > 0 && !keys.rust.empty())
    failed |= !ReadRustStore(rust, keys, entries, guids, result, tally);
  const auto json = source.path.Append("logins.json");
  if (base::GetFileSize(json).value_or(0) > 0)
    failed |= !ReadJson(json, keys, entries, result, tally);
  if (tally.WrongKey())
    return LoginResult(LoginStatus::kWrongKey);
  result.skipped += tally.failed;
  for (auto& entry : entries) {
    if (entry.guid.empty() || guids.insert(entry.guid).second)
      result.logins.push_back(std::move(entry.login));
  }
  KeepNewestLogins(result.logins);
  if (failed)
    result.status = LoginStatus::kUnreadable;
  else if (result.logins.empty() && !result.skipped)
    result.status = LoginStatus::kNone;
  return result;
}
}  // namespace tangent::onboarding
