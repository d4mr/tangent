// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_IMPORT_SNAPSHOT_H_
#define TANGENT_BROWSER_IMPORT_IMPORT_SNAPSHOT_H_

#include <cstdint>
#include <optional>
#include <string>

#include "base/files/file_path.h"
#include "base/files/scoped_temp_dir.h"
#include "sql/database.h"

namespace tangent::onboarding {

// Private copies live in one folder of our own user data, which only one
// browser process can use at a time. Whatever is there when a browser starts
// was left by a crash.
base::FilePath ImportCopiesDir();
// Blocking. Once per process, at its start.
void DeleteLeftoverImportCopies();

// Reads a regular file, never through a link. nullopt when it is missing, too
// large, or changed while it was read.
std::optional<std::string> ReadSourceFile(const base::FilePath& path,
                                          int64_t max_bytes);

struct DatabaseBytes {
  std::string main;
  std::string wal;
};
// The file and its write-ahead log as one consistent pair, although another
// process may write to both. Memory only.
std::optional<DatabaseBytes> ReadDatabaseBytes(const base::FilePath& path,
                                               int64_t max_bytes);

// Opens a private copy of another browser's database. SQLite never sees the
// source, so its locks don't matter and nothing next to it is written. The
// copy is deleted with this object.
class DatabaseCopy {
 public:
  explicit DatabaseCopy(sql::Database::Tag tag);
  DatabaseCopy(const DatabaseCopy&) = delete;
  DatabaseCopy& operator=(const DatabaseCopy&) = delete;
  ~DatabaseCopy();

  bool Open(const base::FilePath& source, int64_t max_bytes);
  sql::Database& db() { return db_; }

 private:
  // Declared first, so the database closes before its folder goes.
  base::ScopedTempDir dir_;
  sql::Database db_;
};

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_IMPORT_SNAPSHOT_H_
