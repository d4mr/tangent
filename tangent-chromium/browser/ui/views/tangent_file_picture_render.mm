// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <AppKit/AppKit.h>
#import <ImageIO/ImageIO.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#include <algorithm>
#include <cmath>

#include "base/apple/bridging.h"
#include "base/apple/foundation_util.h"
#include "base/apple/scoped_cftyperef.h"
#include "tangent/browser/ui/views/tangent_file_pictures.h"

namespace tangent {
namespace {

using base::apple::ScopedCFTypeRef;

// Pixels, for a 2x screen. A row's picture is at most 40 points wide (the
// sidebar's recent downloads). A tile's is at most 180 by 128 points (the
// widest sidebar), and between 1.28 and 1.41 times as wide as tall.
constexpr double kRowSide = 80;
constexpr double kTileWidth = 360;
constexpr double kTileHeight = 256;
constexpr double kTileMinShape = 1.2;
constexpr double kTileMaxShape = 1.5;
// A picture too small to fill its place is shown whole, but never as a line.
constexpr double kMaxShape = 3;
// ImageIO scales the whole picture before it is cut, so a panorama has a
// limit, and what it would have to unpack in full has one too.
constexpr double kMaxLongSide = 16384;
constexpr double kMaxPixels = 210e6;

struct Shape {
  double width;
  double height;
};

// The largest middle part of `whole` between `min` and `max` times as wide as
// tall.
Shape Cut(Shape whole, double min, double max) {
  return {std::min(whole.width, whole.height * max),
          std::min(whole.height, whole.width / min)};
}

ScopedCFTypeRef<CGContextRef> Canvas(int width, int height, bool opaque) {
  ScopedCFTypeRef<CGColorSpaceRef> srgb(
      CGColorSpaceCreateWithName(kCGColorSpaceSRGB));
  const uint32_t alpha =
      opaque ? kCGImageAlphaNoneSkipLast : kCGImageAlphaPremultipliedLast;
  ScopedCFTypeRef<CGContextRef> canvas(CGBitmapContextCreate(
      nullptr, width, height, 8, 0, srgb.get(),
      static_cast<uint32_t>(kCGBitmapByteOrder32Big) | alpha));
  if (canvas) {
    CGContextSetInterpolationQuality(canvas.get(), kCGInterpolationHigh);
  }
  return canvas;
}

std::vector<uint8_t> Png(CGContextRef canvas) {
  ScopedCFTypeRef<CGImageRef> image(CGBitmapContextCreateImage(canvas));
  NSMutableData* data = [NSMutableData data];
  ScopedCFTypeRef<CGImageDestinationRef> file(CGImageDestinationCreateWithData(
      base::apple::NSToCFPtrCast(data),
      base::apple::NSToCFPtrCast(UTTypePNG.identifier), 1, nullptr));
  if (!image || !file) {
    return {};
  }
  CGImageDestinationAddImage(file.get(), image.get(), nullptr);
  if (!CGImageDestinationFinalize(file.get())) {
    return {};
  }
  std::vector<uint8_t> png(data.length);
  [data getBytes:png.data() length:png.size()];
  return png;
}

bool IsOpaque(CGImageRef image) {
  const CGImageAlphaInfo alpha = CGImageGetAlphaInfo(image);
  return alpha == kCGImageAlphaNone || alpha == kCGImageAlphaNoneSkipFirst ||
         alpha == kCGImageAlphaNoneSkipLast;
}

// A picture that can be read, and its size the right way up.
struct Source {
  ScopedCFTypeRef<CGImageSourceRef> file;
  size_t index = 0;
  Shape size = {0, 0};
};

std::optional<Source> Open(const base::FilePath& path) {
  // By name first: a movie or an archive is never opened to find out.
  NSString* extension =
      base::apple::FilePathToNSString(path).pathExtension.lowercaseString;
  UTType* type =
      extension.length ? [UTType typeWithFilenameExtension:extension] : nil;
  if (![type conformsToType:UTTypeImage]) {
    return std::nullopt;
  }
  Source source;
  source.file.reset(CGImageSourceCreateWithURL(
      base::apple::NSToCFPtrCast(base::apple::FilePathToNSURL(path)),
      base::apple::NSToCFPtrCast(
          @{base::apple::CFToNSPtrCast(kCGImageSourceShouldCache) : @NO})));
  if (!source.file || !CGImageSourceGetCount(source.file.get())) {
    return std::nullopt;
  }
  // The first frame of an animation, the main picture of a HEIC.
  source.index = CGImageSourceGetPrimaryImageIndex(source.file.get());
  ScopedCFTypeRef<CFDictionaryRef> facts(CGImageSourceCopyPropertiesAtIndex(
      source.file.get(), source.index, nullptr));
  NSDictionary* read = base::apple::CFToNSPtrCast(facts.get());
  auto number = [&](CFStringRef key) {
    return base::apple::ObjCCast<NSNumber>(
               read[base::apple::CFToNSPtrCast(key)])
        .doubleValue;
  };
  source.size = {number(kCGImagePropertyPixelWidth),
                 number(kCGImagePropertyPixelHeight)};
  if (source.size.width < 1 || source.size.height < 1 ||
      source.size.width * source.size.height > kMaxPixels) {
    return std::nullopt;
  }
  // 5 to 8 lie on their side.
  if (number(kCGImagePropertyOrientation) >= 5) {
    std::swap(source.size.width, source.size.height);
  }
  return source;
}

// The whole picture, the right way up, at `scale` of its size.
ScopedCFTypeRef<CGImageRef> Scaled(const Source& source, double scale) {
  const double side = std::clamp(
      std::ceil(std::max(source.size.width, source.size.height) * scale), 1.0,
      kMaxLongSide);
  NSDictionary* options = @{
    base::apple::CFToNSPtrCast(kCGImageSourceCreateThumbnailFromImageAlways) :
        @YES,
    base::apple::CFToNSPtrCast(kCGImageSourceCreateThumbnailWithTransform) :
        @YES,
    base::apple::CFToNSPtrCast(kCGImageSourceShouldCacheImmediately) : @YES,
    base::apple::CFToNSPtrCast(kCGImageSourceThumbnailMaxPixelSize) : @(side),
  };
  return ScopedCFTypeRef<CGImageRef>(CGImageSourceCreateThumbnailAtIndex(
      source.file.get(), source.index, base::apple::NSToCFPtrCast(options)));
}

// Draws the middle of `whole` at `scale`, centred on the canvas.
void DrawMiddle(CGContextRef canvas,
                CGImageRef image,
                Shape whole,
                double scale) {
  const double width = whole.width * scale;
  const double height = whole.height * scale;
  CGContextDrawImage(canvas,
                     CGRectMake((CGBitmapContextGetWidth(canvas) - width) / 2,
                                (CGBitmapContextGetHeight(canvas) - height) / 2,
                                width, height),
                     image);
}

std::vector<uint8_t> RenderTile(const Source& source) {
  const bool fills = source.size.width >= kTileWidth / 2 &&
                     source.size.height >= kTileHeight / 2;
  const Shape part = fills ? Cut(source.size, kTileMinShape, kTileMaxShape)
                           : Cut(source.size, 1 / kMaxShape, kMaxShape);
  const double across = kTileWidth / part.width;
  const double down = kTileHeight / part.height;
  const double scale =
      std::min(1.0, fills ? std::max(across, down) : std::min(across, down));
  const ScopedCFTypeRef<CGImageRef> image = Scaled(source, scale);
  if (!image) {
    return {};
  }
  const ScopedCFTypeRef<CGContextRef> canvas = Canvas(
      std::max(1.0, std::round(part.width * scale)),
      std::max(1.0, std::round(part.height * scale)), IsOpaque(image.get()));
  if (!canvas) {
    return {};
  }
  DrawMiddle(canvas.get(), image.get(), source.size, scale);
  return Png(canvas.get());
}

std::vector<uint8_t> RenderRow(const Source& source) {
  const bool fills =
      std::min(source.size.width, source.size.height) >= kRowSide / 2;
  const Shape part = fills ? Cut(source.size, 1, 1)
                           : Cut(source.size, 1 / kMaxShape, kMaxShape);
  // A small picture stands at its own size, one pixel to a point.
  const double fit = std::min(kRowSide / part.width, kRowSide / part.height);
  const double scale = fills ? fit : std::min(2.0, fit);
  const ScopedCFTypeRef<CGImageRef> image =
      Scaled(source, std::min(1.0, scale));
  const ScopedCFTypeRef<CGContextRef> canvas =
      Canvas(kRowSide, kRowSide, /*opaque=*/false);
  if (!image || !canvas) {
    return {};
  }
  const double width = std::min(kRowSide, part.width * scale);
  const double height = std::min(kRowSide, part.height * scale);
  const double corner = std::min(width, height) * 0.16;
  ScopedCFTypeRef<CGPathRef> edge(CGPathCreateWithRoundedRect(
      CGRectMake((kRowSide - width) / 2, (kRowSide - height) / 2, width,
                 height),
      corner, corner, nullptr));
  CGContextAddPath(canvas.get(), edge.get());
  CGContextClip(canvas.get());
  DrawMiddle(canvas.get(), image.get(), source.size, scale);
  return Png(canvas.get());
}

}  // namespace

std::vector<uint8_t> RenderFilePicture(const base::FilePath& path,
                                       FilePictureUse use) {
  @autoreleasepool {
    std::vector<uint8_t> png;
    if (const std::optional<Source> source = Open(path)) {
      png = use == FilePictureUse::kRow ? RenderRow(*source)
                                        : RenderTile(*source);
    }
    if (png.empty() && use == FilePictureUse::kRow) {
      return RenderFileIcon(path, kRowSide);
    }
    return png;
  }
}

std::vector<uint8_t> RenderFileIcon(const base::FilePath& path, int side) {
  @autoreleasepool {
    // NSWorkspace works on any thread (chrome/browser/icon_loader_mac.mm).
    NSString* name = base::apple::FilePathToNSString(path);
    if (!name.length) {
      return {};
    }
    NSImage* icon = nil;
    if ([NSFileManager.defaultManager fileExistsAtPath:name]) {
      icon = [NSWorkspace.sharedWorkspace iconForFile:name];
    } else if (UTType* type =
                   [UTType typeWithFilenameExtension:name.pathExtension]) {
      icon = [NSWorkspace.sharedWorkspace iconForContentType:type];
    }
    const ScopedCFTypeRef<CGContextRef> canvas =
        Canvas(side, side, /*opaque=*/false);
    if (!icon || !canvas) {
      return {};
    }
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext =
        [NSGraphicsContext graphicsContextWithCGContext:canvas.get()
                                                flipped:NO];
    // Icons are square, so this keeps their shape.
    [icon drawInRect:NSMakeRect(0, 0, side, side)
            fromRect:NSZeroRect
           operation:NSCompositingOperationSourceOver
            fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];
    return Png(canvas.get());
  }
}

}  // namespace tangent
