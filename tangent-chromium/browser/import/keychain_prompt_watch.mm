// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/keychain_prompt_watch.h"

#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#include <libproc.h>

#include <algorithm>
#include <array>
#include <string_view>
#include <utility>

#include "base/apple/bridging.h"
#include "base/apple/foundation_util.h"
#include "base/apple/scoped_cftyperef.h"
#include "ui/gfx/geometry/rect_conversions.h"
#include "ui/gfx/geometry/rect_f.h"

namespace tangent::onboarding {
namespace {
constexpr base::TimeDelta kInterval = base::Milliseconds(100);
// Between a tooltip and a full-screen cover. The prompt is about 430 by 200.
constexpr CGFloat kMinWidth = 220, kMinHeight = 100;
constexpr CGFloat kMaxWidth = 900, kMaxHeight = 700;

pid_t g_owner_for_testing = 0;

// The process that shows Keychain prompts, by its place on the sealed system
// volume. Any app can call itself SecurityAgent.
bool ShowsKeychainPrompts(pid_t pid) {
  if (g_owner_for_testing)
    return pid == g_owner_for_testing;
  std::array<char, PROC_PIDPATHINFO_MAXSIZE> path;
  const int size = proc_pidpath(pid, path.data(), path.size());
  return size > 0 &&
         std::string_view(path.data(), static_cast<size_t>(size)) ==
             "/System/Library/Frameworks/Security.framework/Versions/A/"
             "MachServices/SecurityAgent.bundle/Contents/MacOS/SecurityAgent";
}

std::optional<gfx::Rect> FindPrompt() {
  // Front to back.
  base::apple::ScopedCFTypeRef<CFArrayRef> list(CGWindowListCopyWindowInfo(
      kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
      kCGNullWindowID));
  for (NSDictionary* window in base::apple::CFToNSPtrCast(list.get())) {
    NSNumber* pid = base::apple::ObjCCast<NSNumber>(
        window[base::apple::CFToNSPtrCast(kCGWindowOwnerPID)]);
    NSNumber* layer = base::apple::ObjCCast<NSNumber>(
        window[base::apple::CFToNSPtrCast(kCGWindowLayer)]);
    NSDictionary* bounds = base::apple::ObjCCast<NSDictionary>(
        window[base::apple::CFToNSPtrCast(kCGWindowBounds)]);
    CGRect frame;
    if (!pid || !layer || layer.intValue < 0 || !bounds ||
        !CGRectMakeWithDictionaryRepresentation(
            base::apple::NSToCFPtrCast(bounds), &frame) ||
        frame.size.width < kMinWidth || frame.size.width > kMaxWidth ||
        frame.size.height < kMinHeight || frame.size.height > kMaxHeight ||
        !ShowsKeychainPrompts(pid.intValue))
      continue;
    return gfx::ToEnclosingRect(gfx::RectF(frame));
  }
  return std::nullopt;
}
}  // namespace

KeychainPromptWatch::KeychainPromptWatch() = default;
KeychainPromptWatch::~KeychainPromptWatch() = default;

void KeychainPromptWatch::Start(Callback callback) {
  callback_ = std::move(callback);
  timer_.Start(FROM_HERE, kInterval, this, &KeychainPromptWatch::Look);
}

void KeychainPromptWatch::Stop() {
  timer_.Stop();
  auto callback = std::exchange(callback_, {});
  if (std::exchange(found_, false) && callback)
    callback.Run(std::nullopt);
}

void KeychainPromptWatch::Look() {
  const auto prompt = FindPrompt();
  if (!prompt && !found_)
    return;
  found_ = prompt.has_value();
  callback_.Run(prompt);
}

// static
void KeychainPromptWatch::SetPromptOwnerForTesting(pid_t pid) {
  g_owner_for_testing = pid;
}
}  // namespace tangent::onboarding
