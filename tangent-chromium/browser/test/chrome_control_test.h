// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_CHROME_CONTROL_TEST_H_
#define TANGENT_BROWSER_TEST_CHROME_CONTROL_TEST_H_

#import <AppKit/AppKit.h>

#include "base/functional/function_ref.h"
#include "base/memory/raw_ptr.h"
#include "ui/events/keycodes/keyboard_codes.h"

namespace content {
class WebContents;
}  // namespace content

namespace tangent {
class TangentBrowserView;

namespace control_test {
id Find(id node, NSString* label, int depth = 0);
void Frames(int ms = 200);
// Whether it comes true within a few seconds of real time, in which the app's
// own timers hardly move on.
bool ComesTrue(base::FunctionRef<bool()> condition, double seconds = 5);
// Whether the control is there or gone, at once or within a few seconds: a busy
// Mac draws late.
bool Appears(id node, NSString* label);
bool Goes(id node, NSString* label);
// Find, for as long as Appears looks.
id Await(id node, NSString* label);
// Until the page has drawn its first picture: Chromium drops the pointer and
// keys before that, and a busy Mac takes seconds to get there.
void Drawn(content::WebContents* page);
// Command-W the way AppKit hands out a shortcut: first the key window, then
// the menu, then the window as a plain key. The app isn't active on a virtual
// display, so NSApp itself wouldn't ask the window.
void CommandW(NSWindow* window);
// `screen` cut out of a picture ChromeControl::Save took of `window`.
NSBitmapImageRep* Cut(NSBitmapImageRep* picture, NSWindow* window, NSRect screen);
// The largest difference of one color channel, of 255 (255 if the sizes
// differ). The same drawing can differ by a rounding step.
int Difference(NSBitmapImageRep* a, NSBitmapImageRep* b);
// macOS can show a frame seconds after Tangent drew it. These take pictures
// for a while: until two in a row are the same, until one is like `from`, or
// until one is unlike it. The last two return the last Difference.
using TakePicture = NSBitmapImageRep* (^)();
NSBitmapImageRep* AtRest(TakePicture take);
int DifferenceOnceLike(NSBitmapImageRep* from, TakePicture take, int most = 4);
int DifferenceOnceUnlike(NSBitmapImageRep* from, TakePicture take);

// Screen coordinates, like accessibilityFrame. The expected paint can be
// smaller than the accessible hit target (e.g. a text link). The guard
// includes adjacent inert pixels which must not change with the control.
enum class Feedback { kFill, kCircle, kUnderline, kInk, kOutline, kDisabled };
struct Target {
  NSString* label;
  NSString* shot;
  Feedback feedback = Feedback::kFill;
  NSRect paint = NSZeroRect;
  NSRect guard = NSZeroRect;
  NSCursor* cursor = NSCursor.arrowCursor;
  int hover_ms = 200;
  // Set for a control that opens by itself once the pointer has rested on it
  // this long. Its hover has to be pictured before then, which a busy machine
  // can miss, so a late picture is taken again.
  int opens_ms = 0;
  // An independently animating sibling may abut the target. Exclude
  // only its measured frame, and only outside the expected paint.
  NSRect moving_sibling = NSZeroRect;
  // Some prompt answers remove the whole card on primary down.
  bool ends_on_down = false;
  // The renderer can commit while held or after release. The caller
  // verifies the navigation and card retirement at load stop.
  bool navigates = false;
  // Primary down puts another control in the same place, so what changes is
  // the words and not the fill.
  bool swaps_on_down = false;
};

class ChromeControl {
 public:
  ChromeControl(TangentBrowserView* view,
                NSString* prefix,
                NSString* scope = nil);
  ChromeControl(NSWindow* sheet, NSString* prefix);
  // Secant controls live in a separate AppKit panel during setup.
  static ChromeControl Welcome(TangentBrowserView* view, NSWindow* panel,
                               NSString* prefix = nil);
  void Click(Target target);
  void Move(NSPoint screen, int settle_ms = 200);
  // Presses at `from` and drags to `to`. `step` runs after each movement,
  // while the button is still down.
  void Drag(NSPoint from, NSPoint to, int steps,
            base::FunctionRef<void(int)> step);
  void Key(ui::KeyboardCode code);
  bool TabTo(NSString* label, NSString* shot);
  NSBitmapImageRep* Save(NSString* state);

 private:
  void ClickSheetButton(Target target);
  void Write(NSBitmapImageRep* rep, NSString* state);

  id Locate(NSString* label);
  bool welcome_ = false;
  NSWindow* window_;
  NSString* scope_ = nil;
  NSString* prefix_;
  raw_ptr<TangentBrowserView> view_;
};
}  // namespace control_test
}  // namespace tangent
#endif  // TANGENT_BROWSER_TEST_CHROME_CONTROL_TEST_H_
