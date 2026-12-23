// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_file_pictures.h"

#include <algorithm>

#include "base/files/file.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/no_destructor.h"
#include "base/task/thread_pool.h"

namespace tangent {
namespace {

// A page of 200 rows is about 2 MB. A screenful of tiles is about 3 MB.
constexpr size_t kMaxRowBytes = 24 * 1024 * 1024;
constexpr size_t kMaxTileBytes = 12 * 1024 * 1024;
// What an entry costs beside its picture, so files without one count too.
constexpr size_t kEntryBytes = 256;
constexpr int kRenderingAtOnce = 2;

constexpr base::TaskTraits kTraits = {
    base::MayBlock(), base::TaskPriority::USER_VISIBLE,
    base::TaskShutdownBehavior::CONTINUE_ON_SHUTDOWN};

}  // namespace

TangentFilePictures::Shelf::Shelf(size_t max_bytes)
    : pictures(base::LRUCache<base::FilePath, Picture>::NO_AUTO_EVICT),
      max_bytes(max_bytes) {}
TangentFilePictures::Shelf::~Shelf() = default;

TangentFilePictures::TangentFilePictures(size_t max_row_bytes,
                                         size_t max_tile_bytes)
    : rows_(max_row_bytes), tiles_(max_tile_bytes) {}

TangentFilePictures::~TangentFilePictures() = default;

// static
TangentFilePictures& TangentFilePictures::Get() {
  static base::NoDestructor<TangentFilePictures> pictures(kMaxRowBytes,
                                                          kMaxTileBytes);
  return *pictures;
}

std::vector<uint8_t> TangentFilePictures::Cached(const base::FilePath& path,
                                                 FilePictureUse use) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  Shelf& from = shelf(use);
  auto held = from.pictures.Get(path);
  return held == from.pictures.end() ? std::vector<uint8_t>()
                                     : held->second.png;
}

void TangentFilePictures::Refresh(const std::vector<base::FilePath>& paths,
                                  FilePictureUse use,
                                  Changed changed) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<Look> looks;
  for (const base::FilePath& path : paths) {
    if (path.empty()) {
      continue;
    }
    const Key key(use, path);
    std::vector<Changed>& waiting = waiting_[key];
    // One look per file at a time, whoever asks. An asker that asks again
    // before its answer (every step of a transfer does) waits once.
    if (waiting.empty()) {
      Look& look = looks.emplace_back();
      look.key = key;
      Shelf& from = shelf(use);
      if (auto held = from.pictures.Peek(path); held != from.pictures.end()) {
        look.held = held->second.stamp;
      }
    }
    if (std::ranges::find(waiting, changed) == waiting.end()) {
      waiting.push_back(changed);
    }
  }
  if (looks.empty()) {
    return;
  }
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, kTraits, base::BindOnce(&LookAt, std::move(looks)),
      base::BindOnce(&TangentFilePictures::Looked, weak_factory_.GetWeakPtr()));
}

size_t TangentFilePictures::BytesForTesting(FilePictureUse use) const {
  return use == FilePictureUse::kRow ? rows_.bytes : tiles_.bytes;
}

// static
std::vector<TangentFilePictures::Look> TangentFilePictures::LookAt(
    std::vector<Look> looks) {
  for (Look& look : looks) {
    base::File::Info info;
    if (base::GetFileInfo(look.key.second, &info)) {
      look.found = Stamp{info.last_modified, info.size};
    }
  }
  return looks;
}

void TangentFilePictures::Looked(std::vector<Look> looks) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  // Ahead of what was asked for before, in the order asked.
  auto at = queue_.begin();
  for (Look& look : looks) {
    if (look.held && *look.held == look.found) {
      waiting_.erase(look.key);
    } else {
      at = std::next(queue_.insert(at, std::move(look)));
    }
  }
  Pump();
}

bool TangentFilePictures::Wanted(const Key& key) {
  std::vector<Changed>& waiting = waiting_[key];
  std::erase_if(waiting,
                [](const Changed& changed) { return changed.IsCancelled(); });
  return !waiting.empty();
}

void TangentFilePictures::Pump() {
  while (rendering_ < kRenderingAtOnce && !queue_.empty()) {
    Look look = std::move(queue_.front());
    queue_.pop_front();
    if (!Wanted(look.key)) {
      waiting_.erase(look.key);
      continue;
    }
    ++rendering_;
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, kTraits,
        base::BindOnce(&RenderFilePicture, look.key.second, look.key.first),
        base::BindOnce(&TangentFilePictures::Rendered,
                       weak_factory_.GetWeakPtr(), look.key, look.found));
  }
}

void TangentFilePictures::Rendered(Key key,
                                   std::optional<Stamp> stamp,
                                   std::vector<uint8_t> png) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  --rendering_;
  Shelf& to = shelf(key.first);
  if (auto old = to.pictures.Peek(key.second); old != to.pictures.end()) {
    to.bytes -= old->second.png.size() + kEntryBytes;
  }
  to.bytes += png.size() + kEntryBytes;
  // Also a file without a picture: it isn't opened again until it changes.
  to.pictures.Put(key.second, Picture{std::move(stamp), std::move(png)});
  while (to.bytes > to.max_bytes && to.pictures.size() > 1) {
    to.bytes -= to.pictures.rbegin()->second.png.size() + kEntryBytes;
    to.pictures.Erase(to.pictures.rbegin());
  }
  std::vector<Changed> waiting;
  if (auto entry = waiting_.extract(key)) {
    waiting = std::move(entry.mapped());
  }
  Pump();
  for (const Changed& changed : waiting) {
    changed.Run(key.second);
  }
}

}  // namespace tangent
