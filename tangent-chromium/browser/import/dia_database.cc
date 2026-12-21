// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/dia_database.h"

#include <algorithm>
#include <array>
#include <map>
#include <set>
#include <string>
#include <utility>

#include "base/files/file_util.h"
#include "base/json/json_reader.h"
#include "base/numerics/byte_conversions.h"
#include "base/numerics/safe_conversions.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "crypto/hash.h"
#include "crypto/hmac.h"
#include "crypto/kdf.h"
#include "crypto/secure_util.h"
#include "sql/initialization.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "third_party/boringssl/src/include/openssl/cipher.h"
#include "third_party/boringssl/src/include/openssl/evp.h"
#include "third_party/sqlite/sqlite3.h"

namespace tangent::onboarding {
namespace {
using Bytes = base::span<const uint8_t>;
constexpr char kFile[] = "tabs.db";
constexpr int64_t kMaxBytes = 256 * 1024 * 1024;
constexpr size_t kPage = 4096;
constexpr size_t kSalt = 16;
constexpr size_t kIv = 16;
constexpr size_t kTag = crypto::hash::kSha512Size;
// SQLCipher keeps the IV and the tag of a page in its last 80 bytes.
constexpr size_t kReserved = kIv + kTag;
constexpr size_t kMaxNodes = 100000;
constexpr size_t kMaxTabs = 10000;
constexpr int kMaxDepth = 32;
constexpr std::array<uint8_t, 16> kMagic = {'S', 'Q', 'L', 'i', 't', 'e',
                                            ' ', 'f', 'o', 'r', 'm', 'a',
                                            't', ' ', '3', 0};
// The salt of the format's key derivation, the same on every Mac. Only the Safe
// Storage key is a secret.
constexpr std::array<uint8_t, 32> kDiaSaltKey = {
    0x88, 0xe7, 0xb5, 0x51, 0xef, 0xd7, 0xb6, 0x89, 0xdb, 0x89, 0xe1,
    0x3f, 0xe6, 0x6d, 0x67, 0x02, 0x07, 0xb0, 0xbd, 0x64, 0x25, 0x78,
    0xf1, 0xd1, 0x70, 0xa9, 0xe8, 0x53, 0x5d, 0x04, 0xc8, 0xe3};

uint32_t Big(Bytes bytes, size_t at) {
  return base::U32FromBigEndian(bytes.subspan(at).first<4>());
}

// SQLite's log format: a running checksum over every header and page, a salt
// that changes when the log restarts, and a size in the frame that ends a
// transaction. Only complete transactions count.
class LogReader {
 public:
  explicit LogReader(Bytes log) : log_(log) {}

  // False when the log belongs to another page size. An empty, torn or
  // restarted log is fine and just has fewer pages.
  bool Apply(std::map<uint32_t, Bytes>& pages, uint32_t& count) {
    if (log_.size() < kHeader)
      return true;
    const uint32_t magic = Big(log_, 0);
    if ((magic & ~1u) != 0x377f0682)
      return true;
    big_endian_ = magic & 1;
    Add(log_.first<24>());
    if (sum_[0] != Big(log_, 24) || sum_[1] != Big(log_, 28))
      return true;
    if (Big(log_, 8) != kPage)
      return false;
    const Bytes salt = log_.subspan<16, 8>();
    std::map<uint32_t, Bytes> pending;
    for (size_t at = kHeader; log_.size() - at >= kFrame + kPage;
         at += kFrame + kPage) {
      const Bytes frame = log_.subspan(at, kFrame);
      const Bytes page = log_.subspan(at + kFrame, kPage);
      if (!std::ranges::equal(frame.subspan<8, 8>(), salt))
        break;
      Add(frame.first<8>());
      Add(page);
      if (sum_[0] != Big(frame, 16) || sum_[1] != Big(frame, 20))
        break;
      const uint32_t number = Big(frame, 0);
      if (!number)
        break;
      pending.insert_or_assign(number, page);
      if (const uint32_t size = Big(frame, 4)) {
        for (const auto& [n, bytes] : pending)
          pages.insert_or_assign(n, bytes);
        pending.clear();
        count = size;
      }
    }
    return true;
  }

 private:
  static constexpr size_t kHeader = 32;
  static constexpr size_t kFrame = 24;

  void Add(Bytes data) {
    while (data.size() >= 8) {
      const auto a = data.take_first<4>();
      const auto b = data.take_first<4>();
      sum_[0] += Word(a) + sum_[1];
      sum_[1] += Word(b) + sum_[0];
    }
  }
  uint32_t Word(base::span<const uint8_t, 4> bytes) const {
    return big_endian_ ? base::U32FromBigEndian(bytes)
                       : base::U32FromLittleEndian(bytes);
  }

  const base::raw_span<const uint8_t> log_;
  bool big_endian_ = false;
  std::array<uint32_t, 2> sum_ = {0, 0};
};

// Checks the tag before anything is decrypted. The page number is part of
// it, so a page can't pass for another.
bool OpenPage(Bytes page,
              uint32_t number,
              base::span<const uint8_t, 32> key,
              Bytes mac_key,
              base::span<uint8_t> out) {
  if (page.size() != kPage || out.size() != kPage)
    return false;
  // SQLite can leave a hole that was never written.
  if (number > 1 && std::ranges::all_of(page, [](uint8_t b) { return !b; })) {
    std::ranges::fill(out, 0);
    return true;
  }
  const size_t start = number == 1 ? kSalt : 0;
  const size_t end = kPage - kReserved;
  crypto::hmac::HmacVerifier verifier(crypto::hash::HashKind::kSha512,
                                      mac_key);
  verifier.Update(page.subspan(start, end + kIv - start));
  verifier.Update(base::U32ToLittleEndian(number));
  if (!verifier.Finish(page.last<kTag>()))
    return false;
  bssl::ScopedEVP_CIPHER_CTX ctx;
  int length = 0;
  int rest = 0;
  auto text = out.subspan(start, end - start);
  // The last bytes of the page stay reserved, so SQLite ignores them.
  if (!EVP_DecryptInit_ex(ctx.get(), EVP_aes_256_cbc(), nullptr, key.data(),
                          page.subspan(end, kIv).data()) ||
      !EVP_CIPHER_CTX_set_padding(ctx.get(), 0) ||
      !EVP_DecryptUpdate(ctx.get(), text.data(), &length,
                         page.subspan(start).data(),
                         base::checked_cast<int>(text.size())) ||
      static_cast<size_t>(length) != text.size() ||
      !EVP_DecryptFinal_ex(ctx.get(), out.last<kReserved>().data(), &rest) ||
      rest)
    return false;
  if (number == 1)
    out.first<kSalt>().copy_from(kMagic);
  return true;
}

// Chromium's sql::Database can't open memory it is given, so this uses the
// same SQLite underneath it directly. Read only, and gone with the object.
class MemoryDatabase {
 public:
  explicit MemoryDatabase(SecretBytes& bytes) {
    sql::EnsureSqliteInitialized();
    // The pointer arrives in db_ at the end of this statement, not before.
    const int opened =
        sqlite3_open_v2(":memory:", &db_.AsEphemeralRawAddr(),
                        SQLITE_OPEN_READWRITE, nullptr);
    if (opened != SQLITE_OK ||
        sqlite3_db_config(db_, SQLITE_DBCONFIG_DEFENSIVE, 1, nullptr) !=
            SQLITE_OK ||
        sqlite3_db_config(db_, SQLITE_DBCONFIG_TRUSTED_SCHEMA, 0, nullptr) !=
            SQLITE_OK)
      return;
    const auto size = static_cast<sqlite3_int64>(bytes.size());
    ok_ = sqlite3_deserialize(db_, "main", bytes.writable().data(), size, size,
                              SQLITE_DESERIALIZE_READONLY) == SQLITE_OK;
  }
  MemoryDatabase(const MemoryDatabase&) = delete;
  MemoryDatabase& operator=(const MemoryDatabase&) = delete;
  ~MemoryDatabase() { sqlite3_close_v2(db_.ExtractAsDangling()); }

  bool ok() const { return ok_; }
  sqlite3* get() const { return db_; }

 private:
  raw_ptr<sqlite3> db_ = nullptr;
  bool ok_ = false;
};

class Rows {
 public:
  Rows(const MemoryDatabase& db, const char* query) {
    if (db.ok() && sqlite3_prepare_v2(db.get(), query, -1,
                                      &statement_.AsEphemeralRawAddr(),
                                      nullptr) != SQLITE_OK)
      statement_ = nullptr;
    if (statement_)
      code_ = SQLITE_OK;
  }
  Rows(const Rows&) = delete;
  Rows& operator=(const Rows&) = delete;
  ~Rows() { sqlite3_finalize(statement_.ExtractAsDangling()); }

  bool Step() {
    if (statement_)
      code_ = sqlite3_step(statement_);
    return code_ == SQLITE_ROW;
  }
  // After the last Step: whether the table was there and read to its end.
  bool complete() const { return code_ == SQLITE_DONE; }
  // The same for a table older versions don't have.
  bool complete_or_absent() const { return !statement_ || complete(); }

  // -1 when the result has no such column.
  int Column(std::string_view name) const {
    for (int i = 0; statement_ && i < sqlite3_column_count(statement_); ++i) {
      const char* column = sqlite3_column_name(statement_, i);
      if (column && name == column)
        return i;
    }
    return -1;
  }
  std::optional<int64_t> Int(int column) const {
    if (column < 0 ||
        sqlite3_column_type(statement_, column) == SQLITE_NULL)
      return std::nullopt;
    return sqlite3_column_int64(statement_, column);
  }
  // Identifiers can be numbers or text. Both become text.
  std::string Text(int column) const {
    if (column < 0)
      return {};
    const auto* text = reinterpret_cast<const char*>(
        sqlite3_column_text(statement_, column));
    return text && base::IsStringUTF8(text) ? std::string(text)
                                            : std::string();
  }

 private:
  raw_ptr<sqlite3_stmt> statement_ = nullptr;
  int code_ = SQLITE_ERROR;
};

struct Node {
  std::string kind;
  std::string space;
  std::vector<int64_t> children;
};
struct Link {
  GURL url;
  std::u16string title;
};
struct Space {
  std::string name;
  std::string theme;
};

class Sidebar {
 public:
  // False when the layout isn't the one we know. No guessing then.
  bool Read(const MemoryDatabase& db) {
    return ReadNodes(db) && ReadLinks(db) && ReadGroups(db) && ReadSpaces(db);
  }
  std::vector<Collection> Collections(const std::string& profile_name) {
    std::vector<Collection> out;
    Collection favorites{"Favorites", {}, std::nullopt};
    favorites.favorite_tiles = true;
    std::map<std::string, size_t> positions;
    int unnamed = 0;
    for (const auto& id : space_order_) {
      Collection space{{}, {}, Style(id)};
      for (const char* kind : {"pinned_container", "window"}) {
        for (int64_t root : roots_) {
          const Node& node = nodes_[root];
          if (node.kind != kind)
            continue;
          const bool open = node.kind == "window";
          for (int64_t child : node.children) {
            const Node& item = nodes_[child];
            // A window shows one space at a time, but holds tabs of several.
            if ((open && !item.space.empty() ? item.space : node.space) == id)
              Append(child, {}, open, 0, space);
          }
        }
      }
      for (int64_t root : roots_) {
        const Node& node = nodes_[root];
        if (node.kind == "favorites" && node.space == id)
          Append(root, {}, false, 0, favorites);
      }
      if (space.entries.empty() && !spaces_.contains(id))
        continue;
      space.name = Name(id, profile_name, unnamed);
      out.push_back(std::move(space));
    }
    for (auto& entry : favorites.entries)
      entry.path.clear();
    if (!favorites.entries.empty())
      out.push_back(std::move(favorites));
    return out;
  }

 private:
  bool ReadNodes(const MemoryDatabase& db) {
    Rows rows(db,
              "SELECT id,kind,entity_id,parent_id,space_id FROM nodes "
              "WHERE deleted_at IS NULL ORDER BY \"order\",id LIMIT 100001");
    std::vector<std::pair<int64_t, int64_t>> edges;
    while (rows.Step()) {
      const auto id = rows.Int(0);
      if (!id || nodes_.size() > kMaxNodes)
        return false;
      const std::string kind = rows.Text(1);
      nodes_[*id] = {kind, rows.Text(4), {}};
      if (const auto entity = rows.Text(2); !entity.empty())
        entities_[kind + ':' + entity] = *id;
      if (const auto parent = rows.Int(3))
        edges.emplace_back(*parent, *id);
      else
        roots_.push_back(*id);
    }
    for (const auto& [parent, child] : edges) {
      if (auto it = nodes_.find(parent); it != nodes_.end())
        it->second.children.push_back(child);
    }
    return rows.complete();
  }

  // The node an entity row belongs to, by number or by identifier.
  std::optional<int64_t> NodeOf(const Rows& rows,
                                std::string_view kind,
                                int node,
                                int id) const {
    if (const auto number = rows.Int(node))
      return number;
    const auto it = entities_.find(base::StrCat({kind, ":", rows.Text(id)}));
    return it == entities_.end() ? std::nullopt : std::optional(it->second);
  }

  bool ReadLinks(const MemoryDatabase& db) {
    Rows rows(db,
              "SELECT p.*,w.url AS page_url,w.title AS page_title "
              "FROM content_panes p JOIN web_contents w "
              "ON w.content_pane_id=p.id ORDER BY w.id LIMIT 100001");
    const int node = rows.Column("node_id"), id = rows.Column("id"),
              custom = rows.Column("custom_title"),
              url = rows.Column("page_url"), title = rows.Column("page_title");
    while (rows.Step()) {
      const auto owner = NodeOf(rows, "content_pane", node, id);
      if (!owner)
        continue;
      std::string name = rows.Text(custom);
      if (name.empty())
        name = rows.Text(title);
      links_[*owner] = {GURL(rows.Text(url)), base::UTF8ToUTF16(name)};
    }
    return rows.complete();
  }

  bool ReadGroups(const MemoryDatabase& db) {
    Rows rows(db, "SELECT * FROM tab_groups LIMIT 100001");
    const int node = rows.Column("node_id"), id = rows.Column("id"),
              title = rows.Column("title");
    while (rows.Step()) {
      if (const auto owner = NodeOf(rows, "group", node, id))
        groups_[*owner] = base::UTF8ToUTF16(rows.Text(title));
    }
    return rows.complete_or_absent();
  }

  bool ReadSpaces(const MemoryDatabase& db) {
    Rows rows(db, "SELECT * FROM spaces ORDER BY creation_date,id LIMIT 129");
    const int id = rows.Column("id"), title = rows.Column("title"),
              theme = rows.Column("theme");
    while (rows.Step()) {
      const std::string key = rows.Text(id);
      if (key.empty() || spaces_.size() >= 128)
        return false;
      space_order_.push_back(key);
      spaces_[key] = {rows.Text(title), base::ToLowerASCII(rows.Text(theme))};
    }
    // Profiles without named spaces still have nodes, with no space or with
    // one that has no row.
    for (const auto& [node_id, node] : nodes_) {
      if (node.kind != "content_pane" && !spaces_.contains(node.space) &&
          std::ranges::find(space_order_, node.space) == space_order_.end())
        space_order_.push_back(node.space);
    }
    return rows.complete_or_absent();
  }

  std::string Name(const std::string& id,
                   const std::string& profile_name,
                   int& unnamed) const {
    const auto it = spaces_.find(id);
    if (it != spaces_.end() && !it->second.name.empty())
      return it->second.name;
    return ++unnamed == 1 ? profile_name
                          : base::StrCat({"Space ",
                                          base::NumberToString(unnamed)});
  }

  std::optional<ArcSpaceStyle> Style(const std::string& id) const {
    static constexpr std::pair<std::string_view, const char*> kColors[] = {
        {"red", "#e5484d"},    {"orange", "#f0803c"}, {"yellow", "#e2b33c"},
        {"green", "#46a868"},  {"blue", "#4a86e8"},   {"purple", "#8f63e0"},
        {"pink", "#d95f9f"},
    };
    ArcSpaceStyle style;
    if (const auto it = spaces_.find(id); it != spaces_.end()) {
      for (const auto& [name, color] : kColors) {
        if (it->second.theme == name)
          style.colors = {color};
      }
    }
    return style;
  }

  void Append(int64_t id,
              std::vector<std::u16string> path,
              bool open,
              int depth,
              Collection& out) {
    if (depth > kMaxDepth || total_ >= kMaxTabs || !visited_.insert(id).second)
      return;
    const Node& node = nodes_[id];
    if (node.kind == "content_pane") {
      const auto link = links_.find(id);
      if (link == links_.end())
        return;
      const GURL& url = link->second.url;
      if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
          url.has_password() || url.spec().size() > 16384)
        return;
      ++total_;
      auto& entry = out.entries.emplace_back();
      entry.url = url;
      entry.title = link->second.title.empty() ? base::UTF8ToUTF16(url.spec())
                                               : link->second.title;
      if (open && path.empty())
        path.push_back(u"Open tabs");
      entry.path = std::move(path);
      return;
    }
    if (node.kind == "group") {
      const auto it = groups_.find(id);
      path.push_back(it == groups_.end() || it->second.empty()
                         ? u"Tab group"
                         : it->second);
    }
    for (int64_t child : node.children)
      Append(child, path, open, depth + 1, out);
  }

  std::map<int64_t, Node> nodes_;
  std::vector<int64_t> roots_;
  std::map<std::string, int64_t> entities_;
  std::map<int64_t, Link> links_;
  std::map<int64_t, std::u16string> groups_;
  std::map<std::string, Space> spaces_;
  std::vector<std::string> space_order_;
  std::set<int64_t> visited_;
  size_t total_ = 0;
};
}  // namespace

DiaResult::DiaResult() = default;
DiaResult::DiaResult(DiaResult&&) = default;
DiaResult& DiaResult::operator=(DiaResult&&) = default;
DiaResult::~DiaResult() = default;

SecretBytes DeriveDiaKey(const SafeStorageKey& key, std::string_view folder) {
  const std::string info = base::StrCat({"profile/", folder, "/tabs"});
  const auto salt =
      crypto::hmac::SignSha256(kDiaSaltKey, base::as_byte_span(info));
  SecretBytes out(32);
  crypto::kdf::Hkdf(crypto::hash::HashKind::kSha256, key.bytes(), salt,
                    base::as_byte_span(info), out.writable());
  return out;
}

std::optional<SecretBytes> DecryptSqlCipher(const DatabaseBytes& file,
                                            base::span<const uint8_t, 32> key,
                                            DiaStatus& status) {
  status = DiaStatus::kWrongKeyOrFormat;
  const Bytes main = base::as_byte_span(file.main);
  std::map<uint32_t, Bytes> pages;
  uint32_t count = base::checked_cast<uint32_t>(main.size() / kPage);
  if (main.size() < kSalt)
    return std::nullopt;
  for (uint32_t n = 1; n <= count; ++n)
    pages.emplace(n, main.subspan((n - 1) * kPage, kPage));
  if (!LogReader(base::as_byte_span(file.wal)).Apply(pages, count))
    return std::nullopt;
  if (!count || count > kMaxBytes / kPage || !pages.contains(1))
    return std::nullopt;

  // The salt is the start of the file. SQLCipher derives the tag key from it
  // and the page key.
  std::array<uint8_t, kSalt> salt;
  base::span(salt).copy_from(main.first<kSalt>());
  for (uint8_t& byte : salt)
    byte ^= 0x3a;
  SecretBytes mac_key(32);
  if (!PKCS5_PBKDF2_HMAC(reinterpret_cast<const char*>(key.data()), key.size(),
                         salt.data(), salt.size(), 2, EVP_sha512(),
                         mac_key.size(), mac_key.writable().data()))
    return std::nullopt;

  SecretBytes out(count * kPage);
  for (uint32_t n = 1; n <= count; ++n) {
    const auto page = pages.find(n);
    if (page == pages.end() ||
        !OpenPage(page->second, n, key, mac_key.span(),
                  out.writable().subspan((n - 1) * kPage, kPage)))
      return std::nullopt;
    if (n == 1) {
      status = DiaStatus::kDamaged;
      const auto head = out.span();
      if (head[16] != kPage >> 8 || head[17] != 0 || head[20] != kReserved)
        return std::nullopt;
    }
  }
  // The log is merged already, so the copy is a plain database without one.
  out.writable()[18] = 1;
  out.writable()[19] = 1;
  status = DiaStatus::kOk;
  return out;
}

bool HasDiaSidebar(const Source& source) {
  const auto path = source.path.Append(kFile);
  return source.browser == "Dia" && !base::IsLink(path) &&
         base::GetFileSize(path).value_or(0) > 0;
}

DiaResult ReadDiaSidebar(const Source& source, const SafeStorageKey& key) {
  DiaResult result;
  if (!HasDiaSidebar(source)) {
    result.status = DiaStatus::kMissing;
    return result;
  }
  const auto file = ReadDatabaseBytes(source.path.Append(kFile), kMaxBytes);
  if (!file) {
    result.status = DiaStatus::kDamaged;
    return result;
  }
  const auto page_key = DeriveDiaKey(key, source.path.BaseName().value());
  auto pages = DecryptSqlCipher(*file, page_key.span().first<32>(),
                                result.status);
  if (!pages)
    return result;
  // Declared after the pages it reads, so it closes before they are wiped.
  MemoryDatabase db(*pages);
  Sidebar sidebar;
  if (!sidebar.Read(db)) {
    result.status = DiaStatus::kDamaged;
    return result;
  }
  result.collections = sidebar.Collections(
      source.name.empty() || source.name == "Default" ? source.browser
                                                      : source.name);
  return result;
}
}  // namespace tangent::onboarding
