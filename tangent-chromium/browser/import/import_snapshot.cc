// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/import_snapshot.h"

#include <utility>

#include "base/apple/backup_util.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/functional/callback_helpers.h"
#include "base/path_service.h"
#include "base/process/process.h"
#include "chrome/common/chrome_paths.h"

namespace tangent::onboarding {
namespace {
using Path = base::FilePath;
constexpr int kAttempts = 3;

// A checkpoint or a rollback-journal commit writes the main file. An
// unchanged main file therefore means that the sidecar read after it belongs
// to it. Frames appended to the log meanwhile are complete or ignored.
struct Stamp {
  int64_t size = 0;
  base::Time modified;
  bool operator==(const Stamp&) const = default;
};

std::optional<Stamp> StampOf(const Path& path) {
  base::File::Info info;
  if (base::IsLink(path) || !base::GetFileInfo(path, &info) ||
      info.is_directory)
    return std::nullopt;
  return Stamp{info.size, info.last_modified};
}

bool CopySidecar(const Path& from, const Path& to, int64_t max_bytes) {
  // A leftover of the previous attempt must not join a newer main file.
  if (!base::DeleteFile(to))
    return false;
  if (base::IsLink(from))
    return false;
  if (!base::PathExists(from))
    return true;
  const auto size = base::GetFileSize(from);
  return size && *size <= max_bytes && base::CopyFile(from, to);
}
}  // namespace

base::FilePath ImportCopiesDir() {
  Path dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &dir))
    return {};
  return dir.Append("Import Copies");
}

void DeleteLeftoverImportCopies() {
  const Path dir = ImportCopiesDir();
  if (dir.empty() || !base::PathExists(dir))
    return;
  // Whatever is younger than this process belongs to an import of its own.
  const base::Time started = base::Process::Current().CreationTime();
  base::FileEnumerator left(
      dir, /*recursive=*/false,
      base::FileEnumerator::FILES | base::FileEnumerator::DIRECTORIES);
  for (Path path = left.Next(); !path.empty(); path = left.Next()) {
    if (left.GetInfo().GetLastModifiedTime() < started)
      base::DeletePathRecursively(path);
  }
}

std::optional<std::string> ReadSourceFile(const Path& path,
                                          int64_t max_bytes) {
  for (int i = 0; i < kAttempts; ++i) {
    const auto before = StampOf(path);
    std::string bytes;
    if (!before || before->size > max_bytes ||
        !base::ReadFileToStringWithMaxSize(path, &bytes, max_bytes))
      return std::nullopt;
    if (StampOf(path) == before)
      return bytes;
  }
  return std::nullopt;
}

std::optional<DatabaseBytes> ReadDatabaseBytes(const Path& path,
                                               int64_t max_bytes) {
  const Path log(path.value() + "-wal");
  for (int i = 0; i < kAttempts; ++i) {
    const auto before = StampOf(path);
    DatabaseBytes bytes;
    if (!before || before->size > max_bytes || base::IsLink(log) ||
        !base::ReadFileToStringWithMaxSize(path, &bytes.main, max_bytes))
      return std::nullopt;
    if (base::PathExists(log) &&
        !base::ReadFileToStringWithMaxSize(log, &bytes.wal, max_bytes))
      return std::nullopt;
    if (StampOf(path) == before)
      return bytes;
  }
  return std::nullopt;
}

DatabaseCopy::DatabaseCopy(sql::Database::Tag tag)
    : db_(sql::DatabaseOptions()
              .set_exclusive_locking(false)
              .set_mmap_enabled(false),
          tag) {
  // The content is another program's. An error is an ordinary result here,
  // reported through the return values.
  db_.set_error_callback(base::DoNothing());
}

DatabaseCopy::~DatabaseCopy() = default;

bool DatabaseCopy::Open(const Path& source, int64_t max_bytes) {
  const Path root = ImportCopiesDir();
  if (root.empty() || !base::CreateDirectory(root) ||
      !base::SetPosixFilePermissions(root, 0700))
    return false;
  // The copies must not reach a backup in the seconds they exist.
  base::apple::SetBackupExclusion(root);
  if (!dir_.CreateUniqueTempDirUnderPath(root))
    return false;
  const Path dest = dir_.GetPath().Append(source.BaseName());
  for (int i = 0; i < kAttempts; ++i) {
    const auto before = StampOf(source);
    if (!before || before->size == 0 || before->size > max_bytes ||
        !base::CopyFile(source, dest))
      return false;
    for (const char* suffix : {"-wal", "-journal"}) {
      if (!CopySidecar(Path(source.value() + suffix),
                       Path(dest.value() + suffix), max_bytes))
        return false;
    }
    if (StampOf(source) == before)
      return db_.Open(dest);
  }
  return false;
}
}  // namespace tangent::onboarding
