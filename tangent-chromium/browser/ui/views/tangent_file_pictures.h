// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_FILE_PICTURES_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_FILE_PICTURES_H_

#include <cstddef>
#include <cstdint>
#include <deque>
#include <map>
#include <optional>
#include <utility>
#include <vector>

#include "base/containers/lru_cache.h"
#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/sequence_checker.h"
#include "base/time/time.h"

namespace tangent {

// Where a file's picture is shown.
enum class FilePictureUse {
  // A list row: an image file's middle, square with rounded corners, or any
  // other file's icon.
  kRow,
  // A tile in Library > Media: an image file in its own shape, or nothing.
  // What no tile can show is cut off; a picture too small to fill a tile is
  // whole and never enlarged.
  kTile,
};

// The PNG for one file. Reads the file, so only where blocking is allowed.
// Empty when the file has no such picture.
std::vector<uint8_t> RenderFilePicture(const base::FilePath& path,
                                       FilePictureUse use);

// The icon macOS shows for a file or app (its type's icon when there is no
// such file), as a PNG of `side` by `side` pixels.
std::vector<uint8_t> RenderFileIcon(const base::FilePath& path, int side);

// The files' pictures, made in the background and kept up to a number of
// bytes. The file is the authority: a picture carries the time and size of
// the file it was made from, and Refresh() makes it again once they differ.
// Lives on one sequence.
class TangentFilePictures {
 public:
  using Changed = base::RepeatingCallback<void(const base::FilePath&)>;

  TangentFilePictures(size_t max_row_bytes, size_t max_tile_bytes);
  TangentFilePictures(const TangentFilePictures&) = delete;
  TangentFilePictures& operator=(const TangentFilePictures&) = delete;
  ~TangentFilePictures();

  // The one all windows share, on the UI thread.
  static TangentFilePictures& Get();

  // The picture as last made; empty when there is none (yet). Never blocks.
  std::vector<uint8_t> Cached(const base::FilePath& path, FilePictureUse use);

  // Looks at the files in the background and makes the pictures that are
  // missing or out of date, the latest request first. Runs `changed` for each
  // file whose picture was made, never before this returns. A cancelled
  // `changed` (a gone weak pointer) takes its request back.
  void Refresh(const std::vector<base::FilePath>& paths,
               FilePictureUse use,
               Changed changed);

  size_t BytesForTesting(FilePictureUse use) const;

 private:
  // Of which file a picture is; none when there is no file.
  struct Stamp {
    base::Time modified;
    int64_t size = 0;
    bool operator==(const Stamp&) const = default;
  };
  struct Picture {
    std::optional<Stamp> stamp;
    std::vector<uint8_t> png;
  };
  struct Shelf {
    explicit Shelf(size_t max_bytes);
    ~Shelf();
    base::LRUCache<base::FilePath, Picture> pictures;
    size_t bytes = 0;
    const size_t max_bytes;
  };
  using Key = std::pair<FilePictureUse, base::FilePath>;
  struct Look {
    Key key;
    // What the picture we hold was made from, if we hold one.
    std::optional<std::optional<Stamp>> held;
    std::optional<Stamp> found;
  };

  static std::vector<Look> LookAt(std::vector<Look> looks);
  void Looked(std::vector<Look> looks);
  void Pump();
  void Rendered(Key key, std::optional<Stamp> stamp, std::vector<uint8_t> png);
  // Whether anyone still wants `key`.
  bool Wanted(const Key& key);

  Shelf& shelf(FilePictureUse use) {
    return use == FilePictureUse::kRow ? rows_ : tiles_;
  }

  Shelf rows_;
  Shelf tiles_;
  // Every key being looked at, queued or rendered, with who waits for it.
  std::map<Key, std::vector<Changed>> waiting_;
  std::deque<Look> queue_;
  int rendering_ = 0;

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<TangentFilePictures> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FILE_PICTURES_H_
