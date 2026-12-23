// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_file_pictures.h"

#import <AppKit/AppKit.h>
#import <ImageIO/ImageIO.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#include <algorithm>
#include <cmath>

#include "base/apple/bridging.h"
#include "base/apple/foundation_util.h"
#include "base/apple/scoped_cftyperef.h"
#include "base/compiler_specific.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/test/bind.h"
#include "base/test/task_environment.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using base::apple::ScopedCFTypeRef;

ScopedCFTypeRef<CGContextRef> Canvas(int width, int height) {
  ScopedCFTypeRef<CGColorSpaceRef> srgb(
      CGColorSpaceCreateWithName(kCGColorSpaceSRGB));
  return ScopedCFTypeRef<CGContextRef>(CGBitmapContextCreate(
      nullptr, width, height, 8, 0, srgb.get(),
      static_cast<uint32_t>(kCGBitmapByteOrder32Big) |
          static_cast<uint32_t>(kCGImageAlphaPremultipliedLast)));
}

// Blue (or nothing) with a red disc of `across` pixels in the middle.
ScopedCFTypeRef<CGImageRef> Disc(int width,
                                 int height,
                                 int across,
                                 bool clear = false) {
  auto canvas = Canvas(width, height);
  if (!clear) {
    CGContextSetRGBFillColor(canvas.get(), 0, 0, 1, 1);
    CGContextFillRect(canvas.get(), CGRectMake(0, 0, width, height));
  }
  CGContextSetRGBFillColor(canvas.get(), 1, 0, 0, 1);
  CGContextFillEllipseInRect(
      canvas.get(), CGRectMake((width - across) / 2.0, (height - across) / 2.0,
                               across, across));
  return ScopedCFTypeRef<CGImageRef>(CGBitmapContextCreateImage(canvas.get()));
}

void Write(const base::FilePath& path,
           UTType* type,
           const std::vector<CGImageRef>& frames,
           int orientation = 1) {
  ScopedCFTypeRef<CGImageDestinationRef> file(CGImageDestinationCreateWithURL(
      base::apple::NSToCFPtrCast(base::apple::FilePathToNSURL(path)),
      base::apple::NSToCFPtrCast(type.identifier), frames.size(), nullptr));
  ASSERT_TRUE(file);
  for (CGImageRef frame : frames) {
    CGImageDestinationAddImage(
        file.get(), frame, base::apple::NSToCFPtrCast(@{
          base::apple::CFToNSPtrCast(kCGImagePropertyOrientation) :
              @(orientation)
        }));
  }
  ASSERT_TRUE(CGImageDestinationFinalize(file.get()));
}

// A drawn picture: its size and what is red in it.
struct Seen {
  int width = 0;
  int height = 0;
  int left = 0, top = 0, right = -1, bottom = -1;
  std::vector<uint8_t> rgba;

  int red_width() const { return right - left + 1; }
  int red_height() const { return bottom - top + 1; }
  const uint8_t* at(int x, int y) const {
    return rgba.data() + (y * width + x) * 4;
  }
};

Seen See(const std::vector<uint8_t>& png) {
  Seen seen;
  NSData* data = [NSData dataWithBytes:png.data() length:png.size()];
  ScopedCFTypeRef<CGImageSourceRef> source(
      CGImageSourceCreateWithData(base::apple::NSToCFPtrCast(data), nullptr));
  ScopedCFTypeRef<CGImageRef> image(
      source ? CGImageSourceCreateImageAtIndex(source.get(), 0, nullptr)
             : nullptr);
  if (!image) {
    return seen;
  }
  seen.width = CGImageGetWidth(image.get());
  seen.height = CGImageGetHeight(image.get());
  auto canvas = Canvas(seen.width, seen.height);
  CGContextDrawImage(canvas.get(), CGRectMake(0, 0, seen.width, seen.height),
                     image.get());
  const auto* pixels =
      static_cast<const uint8_t*>(CGBitmapContextGetData(canvas.get()));
  const size_t stride = CGBitmapContextGetBytesPerRow(canvas.get());
  seen.left = seen.width;
  seen.top = seen.height;
  for (int y = 0; y < seen.height; ++y) {
    const uint8_t* line = UNSAFE_TODO(pixels + y * stride);
    seen.rgba.insert(seen.rgba.end(), line, UNSAFE_TODO(line + seen.width * 4));
    for (int x = 0; x < seen.width; ++x) {
      const uint8_t* p = UNSAFE_TODO(line + x * 4);
      if (UNSAFE_TODO(p[0] > 128 && p[2] < 128 && p[3] > 128)) {
        seen.left = std::min(seen.left, x);
        seen.right = std::max(seen.right, x);
        seen.top = std::min(seen.top, y);
        seen.bottom = std::max(seen.bottom, y);
      }
    }
  }
  return seen;
}

void ExpectRound(const Seen& seen, int across) {
  EXPECT_NEAR(seen.red_width(), across, 2);
  EXPECT_NEAR(seen.red_height(), across, 2);
  // In the middle, so both sides lost the same.
  EXPECT_NEAR(seen.left, seen.width - 1 - seen.right, 2);
  EXPECT_NEAR(seen.top, seen.height - 1 - seen.bottom, 2);
}

class TangentFilePicturesTest : public testing::Test {
 protected:
  void SetUp() override { ASSERT_TRUE(dir_.CreateUniqueTempDir()); }

  base::FilePath Path(std::string_view name) {
    return dir_.GetPath().AppendASCII(name);
  }
  base::FilePath Png(std::string_view name,
                     int width,
                     int height,
                     int across,
                     bool clear = false) {
    const base::FilePath path = Path(name);
    Write(path, UTTypePNG, {Disc(width, height, across, clear).get()});
    return path;
  }
  Seen Tile(const base::FilePath& path) {
    return See(RenderFilePicture(path, FilePictureUse::kTile));
  }
  Seen Row(const base::FilePath& path) {
    return See(RenderFilePicture(path, FilePictureUse::kRow));
  }
  // Asks and waits until everything asked for is there. How many were made.
  int Refresh(TangentFilePictures& pictures,
              const std::vector<base::FilePath>& paths,
              FilePictureUse use = FilePictureUse::kRow) {
    int made = 0;
    pictures.Refresh(
        paths, use,
        base::BindLambdaForTesting([&](const base::FilePath&) { ++made; }));
    tasks_.RunUntilIdle();
    return made;
  }

  base::test::TaskEnvironment tasks_;
  base::ScopedTempDir dir_;
};

// 256 pixels cover the tallest tile on a 2x screen, 360 the widest.
TEST_F(TangentFilePicturesTest, AWidePictureKeepsItsShape) {
  const auto path = Png("wide.png", 2000, 800, 600);
  const Seen tile = Tile(path);
  EXPECT_EQ(tile.width, 384);
  EXPECT_EQ(tile.height, 256);
  ExpectRound(tile, 192);
  const Seen row = Row(path);
  EXPECT_EQ(row.width, 80);
  EXPECT_EQ(row.height, 80);
  ExpectRound(row, 60);
}

TEST_F(TangentFilePicturesTest, ATallPictureKeepsItsShape) {
  const auto path = Png("tall.png", 800, 2000, 600);
  const Seen tile = Tile(path);
  EXPECT_EQ(tile.width, 360);
  EXPECT_EQ(tile.height, 300);
  ExpectRound(tile, 270);
  ExpectRound(Row(path), 60);
}

// A phone writes a portrait as a landscape and says how to turn it.
TEST_F(TangentFilePicturesTest, APhonePhotoStandsUpright) {
  auto canvas = Canvas(1600, 1000);
  CGContextSetRGBFillColor(canvas.get(), 0, 0, 1, 1);
  CGContextFillRect(canvas.get(), CGRectMake(0, 0, 1600, 1000));
  // Left in the file is up in the picture. The band reaches down to 600 of
  // 1600, and the tile shows the middle 833 of them.
  CGContextSetRGBFillColor(canvas.get(), 1, 0, 0, 1);
  CGContextFillRect(canvas.get(), CGRectMake(0, 0, 600, 1000));
  ScopedCFTypeRef<CGImageRef> image(CGBitmapContextCreateImage(canvas.get()));
  const auto path = Path("phone.jpg");
  Write(path, UTTypeJPEG, {image.get()}, /*orientation=*/6);

  const Seen tile = Tile(path);
  EXPECT_EQ(tile.width, 360);
  EXPECT_EQ(tile.height, 300);
  EXPECT_EQ(tile.top, 0);
  EXPECT_EQ(tile.left, 0);
  EXPECT_EQ(tile.right, 359);
  EXPECT_NEAR(tile.bottom, (600 - (1600 - 1000 / 1.2) / 2) * 0.36, 3);
}

TEST_F(TangentFilePicturesTest, ATransparentPictureStaysTransparent) {
  const Seen tile = Tile(Png("clear.png", 1000, 700, 400, /*clear=*/true));
  ExpectRound(tile, 146);
  EXPECT_EQ(tile.at(2, 2)[3], 0);
  EXPECT_EQ(UNSAFE_TODO(tile.at(tile.width / 2, tile.height / 2)[3]), 255);
}

TEST_F(TangentFilePicturesTest, APanoramaIsCutAndASmallPictureStaysSmall) {
  const Seen panorama = Tile(Png("panorama.png", 12000, 400, 300));
  EXPECT_EQ(panorama.width, 384);
  EXPECT_EQ(panorama.height, 256);
  ExpectRound(panorama, 192);

  const Seen small = Tile(Png("small.png", 48, 32, 20));
  EXPECT_EQ(small.width, 48);
  EXPECT_EQ(small.height, 32);
  ExpectRound(small, 20);
  // In a row one pixel is one point: 40 of the 80 pixels.
  ExpectRound(Row(Png("tiny.png", 30, 30, 20)), 40);
}

TEST_F(TangentFilePicturesTest, AnAnimationShowsItsFirstFrame) {
  const auto first = Disc(400, 300, 200);
  const auto second = Disc(400, 300, 20);
  const auto path = Path("moving.gif");
  Write(path, UTTypeGIF, {first.get(), second.get()});
  ExpectRound(Tile(path), 180);
}

TEST_F(TangentFilePicturesTest, WhatIsNoPictureHasAnIconInARowOnly) {
  const auto fake = Path("fake.png");
  ASSERT_TRUE(base::WriteFile(fake, "not a picture"));
  for (const auto& path : {fake, Path("gone.png"), Path("gone.pdf")}) {
    EXPECT_TRUE(RenderFilePicture(path, FilePictureUse::kTile).empty());
    EXPECT_EQ(Row(path).width, 80) << path;
  }
}

TEST_F(TangentFilePicturesTest, AChangedFileGetsANewPicture) {
  TangentFilePictures pictures(1 << 20, 1 << 20);
  const auto path = Png("file.png", 800, 800, 600);
  EXPECT_TRUE(pictures.Cached(path, FilePictureUse::kRow).empty());
  EXPECT_EQ(Refresh(pictures, {path}), 1);
  ExpectRound(See(pictures.Cached(path, FilePictureUse::kRow)), 60);

  // The same file is looked at, not made again.
  EXPECT_EQ(Refresh(pictures, {path}), 0);

  // Another one in its place, also with the same time.
  base::File::Info info;
  ASSERT_TRUE(base::GetFileInfo(path, &info));
  Png("file.png", 800, 800, 300);
  ASSERT_TRUE(base::TouchFile(path, info.last_accessed, info.last_modified));
  EXPECT_EQ(Refresh(pictures, {path}), 1);
  ExpectRound(See(pictures.Cached(path, FilePictureUse::kRow)), 30);

  // And the same bytes with another time.
  ASSERT_TRUE(base::TouchFile(path, info.last_accessed,
                              info.last_modified + base::Seconds(5)));
  EXPECT_EQ(Refresh(pictures, {path}), 1);

  // A finished download appears where there was no file.
  ASSERT_TRUE(base::DeleteFile(path));
  EXPECT_EQ(Refresh(pictures, {path}), 1);
  EXPECT_EQ(Refresh(pictures, {path}), 0);
}

TEST_F(TangentFilePicturesTest, ThePicturesHaveALimit) {
  constexpr size_t kLimit = 20'000;
  TangentFilePictures pictures(kLimit, kLimit);
  std::vector<base::FilePath> paths;
  for (int i = 0; i < 40; ++i) {
    paths.push_back(
        Png(base::NumberToString(i) + ".png", 400, 400, 100 + i * 5));
  }
  EXPECT_EQ(Refresh(pictures, paths), 40);
  EXPECT_LE(pictures.BytesForTesting(FilePictureUse::kRow), kLimit);
  EXPECT_GT(pictures.BytesForTesting(FilePictureUse::kRow), kLimit / 2);
  EXPECT_EQ(pictures.BytesForTesting(FilePictureUse::kTile), 0u);
  EXPECT_TRUE(pictures.Cached(paths.front(), FilePictureUse::kRow).empty());
  EXPECT_FALSE(pictures.Cached(paths.back(), FilePictureUse::kRow).empty());
}

TEST_F(TangentFilePicturesTest, EveryAskerHearsOnceAndAGoneOneNever) {
  struct Asker {
    void Hear(const base::FilePath&) { ++heard; }
    int heard = 0;
    base::WeakPtrFactory<Asker> weak{this};
  };
  TangentFilePictures pictures(1 << 20, 1 << 20);
  const auto path = Png("file.png", 400, 400, 100);
  Asker one, two;
  const auto first = base::BindRepeating(&Asker::Hear, one.weak.GetWeakPtr());
  const auto second = base::BindRepeating(&Asker::Hear, two.weak.GetWeakPtr());
  for (int i = 0; i < 3; ++i) {
    pictures.Refresh({path, path}, FilePictureUse::kRow, first);
  }
  pictures.Refresh({path}, FilePictureUse::kRow, second);
  two.weak.InvalidateWeakPtrs();
  tasks_.RunUntilIdle();
  EXPECT_EQ(one.heard, 1);
  EXPECT_EQ(two.heard, 0);

  // Nobody left: nothing is made.
  const auto other = Png("other.png", 400, 400, 100);
  pictures.Refresh({other}, FilePictureUse::kRow, first);
  one.weak.InvalidateWeakPtrs();
  tasks_.RunUntilIdle();
  EXPECT_TRUE(pictures.Cached(other, FilePictureUse::kRow).empty());
}

}  // namespace
}  // namespace tangent
