// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_IMPORT_KEYCHAIN_PROMPT_WATCH_H_
#define TANGENT_BROWSER_IMPORT_KEYCHAIN_PROMPT_WATCH_H_

#include <sys/types.h>

#include <optional>

#include "base/functional/callback.h"
#include "base/timer/timer.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent::onboarding {

// Finds the window in which macOS asks about a Keychain item, while a
// request of ours waits for the answer. The Keychain call says nothing about
// it. The list of windows on screen does: the owning process, the layer and
// the frame. macOS gives those to every app. Names and pictures of windows
// need the Screen Recording permission, so this never asks for them.
class KeychainPromptWatch {
 public:
  // Screen points from the top left of the main display. nullopt while there
  // is no prompt.
  using Callback =
      base::RepeatingCallback<void(std::optional<gfx::Rect> prompt)>;

  KeychainPromptWatch();
  KeychainPromptWatch(const KeychainPromptWatch&) = delete;
  KeychainPromptWatch& operator=(const KeychainPromptWatch&) = delete;
  ~KeychainPromptWatch();

  // Reports at every look, so the caller can also follow its own window.
  void Start(Callback callback);
  // Reports nullopt once more if a prompt was there.
  void Stop();
  bool running() const { return timer_.IsRunning(); }

  // A test never provokes a real prompt. It shows a window of another
  // process instead and names that process here. 0 ends it.
  static void SetPromptOwnerForTesting(pid_t pid);

 private:
  void Look();

  Callback callback_;
  bool found_ = false;
  base::RepeatingTimer timer_;
};

}  // namespace tangent::onboarding

#endif  // TANGENT_BROWSER_IMPORT_KEYCHAIN_PROMPT_WATCH_H_
