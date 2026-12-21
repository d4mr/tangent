// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_TEST_IMPORT_PROMPT_TEST_H_
#define TANGENT_BROWSER_TEST_IMPORT_PROMPT_TEST_H_

#import <Security/Security.h>

#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/containers/to_vector.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/process/launch.h"
#include "base/strings/string_number_conversions.h"
#include "base/synchronization/lock.h"
#include "base/synchronization/waitable_event.h"
#include "base/threading/thread_restrictions.h"
#include "base/types/expected.h"
#include "crypto/apple/fake_keychain_v2.h"
#include "tangent/browser/import/test_profile.h"
#include "ui/gfx/geometry/rect.h"

// The macOS side of an import, without the real Keychain or its prompt.
namespace tangent::import_test {

// Counts what a person would have to answer.
class SourceKeychain : public crypto::apple::FakeKeychainV2 {
 public:
  SourceKeychain() : FakeKeychainV2("test-access-group") {
    SetInstanceOverride(this);
  }
  ~SourceKeychain() override { ClearInstanceOverride(); }

  base::expected<std::vector<uint8_t>, OSStatus> FindGenericPassword(
      std::string_view service,
      std::string_view account) override {
    {
      base::AutoLock lock(lock_);
      asked_.push_back(std::string(service));
    }
    answered_.Wait();
    base::AutoLock lock(lock_);
    if (status_ != noErr)
      return base::unexpected(status_);
    return base::ToVector(base::as_byte_span(password_));
  }
  std::vector<std::string> asked() {
    base::AutoLock lock(lock_);
    return asked_;
  }
  void Answer(OSStatus status,
              std::string password = kSafeStoragePassword) {
    base::AutoLock lock(lock_);
    status_ = status;
    password_ = std::move(password);
  }
  // The prompt stays open until Release.
  void Hold() { answered_.Reset(); }
  void Release() { answered_.Signal(); }

 private:
  base::Lock lock_;
  std::vector<std::string> asked_;
  OSStatus status_ = noErr;
  std::string password_ = kSafeStoragePassword;
  base::WaitableEvent answered_{
      base::WaitableEvent::ResetPolicy::MANUAL,
      base::WaitableEvent::InitialState::SIGNALED};
};

// An ordinary window of another process with the size of the macOS prompt. It
// proves where our text goes, not what the real prompt looks like.
class PromptWindow {
 public:
  PromptWindow() {
    CHECK(dir_.CreateUniqueTempDir());
    where_ = dir_.GetPath().Append("where");
    CHECK(base::WriteFile(where_, "hide"));
    process_ = base::LaunchProcess({"/usr/bin/osascript", "-l", "JavaScript",
                                    "-e", kScript, where_.value()},
                                   base::LaunchOptions());
    CHECK(process_.IsValid());
  }
  ~PromptWindow() { process_.Terminate(0, /*wait=*/true); }
  // From the top left of the main display.
  void Place(gfx::Rect frame) {
    Say(base::NumberToString(frame.x()) + " " +
        base::NumberToString(frame.y()) + " " +
        base::NumberToString(frame.width()) + " " +
        base::NumberToString(frame.height()));
  }
  void Hide() { Say("hide"); }
  pid_t pid() const { return process_.Pid(); }

 private:
  void Say(const std::string& line) {
    CHECK(base::WriteFile(where_, line));
  }
  static constexpr char kScript[] = R"(
    ObjC.import('AppKit');
    function run(argv) {
      const app = $.NSApplication.sharedApplication;
      app.setActivationPolicy(1);
      const window =
          $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(
              $.NSMakeRect(0, 0, 434, 204), 0, 2, false);
      window.level = 8;
      const top = $.NSScreen.screens.objectAtIndex(0).frame.size.height;
      let last = 'hide';
      while (true) {
        $.NSRunLoop.currentRunLoop.runUntilDate(
            $.NSDate.dateWithTimeIntervalSinceNow(0.02));
        const text = $.NSString.stringWithContentsOfFileEncodingError(
            argv[0], 4, null);
        if (text.isNil() || !text.js || text.js == last) continue;
        last = text.js;
        if (last == 'hide') { window.orderOut(null); continue; }
        const [x, y, w, h] = last.split(' ').map(Number);
        window.setFrameDisplay($.NSMakeRect(x, top - y - h, w, h), true);
        window.orderFrontRegardless;
      }
    }
  )";
  base::ScopedTempDir dir_;
  base::FilePath where_;
  base::Process process_;
};

}  // namespace tangent::import_test

#endif  // TANGENT_BROWSER_TEST_IMPORT_PROMPT_TEST_H_
