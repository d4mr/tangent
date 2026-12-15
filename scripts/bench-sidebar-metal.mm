// Drive the production Tangent chrome on Secant's isolated monitor. No
// Chromium process, navigation, real input, or application activation.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <algorithm>
#include <string>
#include <vector>

#include "offscreen.h"
#include "tangent_gpui.h"

@interface SidebarRun : NSObject <NSApplicationDelegate>
@property(nonatomic) int count;
@property(nonatomic) NSScreen* screen;
@property(nonatomic) void* handle;
@property(nonatomic) NSWindow* window;
@property(nonatomic) CGDirectDisplayID display;
@property(nonatomic) double start;
@property(nonatomic) double offset;
@end

@implementation SidebarRun
- (void)tick:(CADisplayLink*)link {
    if (self.window.isKeyWindow || NSApp.isActive ||
        [self.window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] != self.display) {
        fprintf(stderr, "Stopped. key=%d active=%d display=%u\n", self.window.isKeyWindow, NSApp.isActive, [self.window.screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue]);
        exit(69);
    }
    if (!self.start) self.start = link.timestamp;
    double seconds = link.timestamp - self.start - 1;
    if (seconds >= 0 && seconds < 4.2) {
        double position = std::max(0., 2. - fabs(2. - seconds)) * 1000.;
        tangent_gpui_window_handle_mouse(self.handle, 3, 120, 390, 0, 0, 0, 0, self.offset - position);
        self.offset = position;
    }
    auto tick = tangent_gpui_window_on_frame_ex(self.handle);
    if (!tick.alive) exit(1);
    [CATransaction flush];
    if (seconds >= 4.25) {
        [link invalidate];
        tangent_gpui_destroy_window(self.handle);
        [self.window orderOut:nil];
        printf("%d rows, display %u, max %ld Hz\n", self.count, self.display, (long)self.screen.maximumFramesPerSecond);
        exit(0);
    }
}
- (void)applicationDidFinishLaunching:(NSNotification*)note {
    NSScreen* screen = self.screen;
    int count = self.count;
    NSRect frame = NSMakeRect(NSMinX(screen.frame) + 48, NSMinY(screen.frame) + 48, 1028, 970);
    if (!NSContainsRect(screen.frame, frame)) exit(69);
    NSWindow* window = SecantMakeWindow(frame, NSWindowStyleMaskBorderless, screen);
    window.ignoresMouseEvents = YES;
    window.hasShadow = NO;
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorStationary;
    window.level = NSFloatingWindowLevel;
    window.contentView.wantsLayer = YES;
    if (window.screen != screen || !NSContainsRect(screen.frame, window.frame)) exit(69);
    [window orderFrontRegardless];

    tangent_gpui_init();
    SidebarRun* run = self;
    run.window = window;
    run.handle = tangent_gpui_create_window((__bridge void*)window.contentView,
        frame.size.width, frame.size.height, screen.backingScaleFactor, false, nullptr, nullptr, nullptr);
    if (!run.handle) exit(1);
    TangentSpaceInfo space{};
    space.id[15] = 1;
    space.name = "Studio";
    space.profile_id = "Default";
    space.icon = "phosphor:planet";
    tangent_gpui_set_spaces(&space, 1);
    tangent_gpui_window_set_active_space(run.handle, space.id);
    std::vector<TangentSavedTabInfo> rows(count);
    std::vector<std::string> titles(count), urls(count);
    for (int i = 0; i < count; ++i) {
        auto& row = rows[i];
        row.id[14] = (i + 1) >> 8;
        row.id[15] = (i + 1) & 255;
        memcpy(row.space_id, space.id, sizeof(space.id));
        row.profile_key = space.profile_id;
        titles[i] = "Example saved tab " + std::to_string(i);
        urls[i] = "https://example.test/" + std::to_string(i);
        row.title = titles[i].c_str();
        row.url = urls[i].c_str();
    }
    tangent_gpui_window_set_saved_tabs(run.handle, rows.data(), rows.size());
    tangent_gpui_window_set_visible(run.handle, true);
    tangent_gpui_window_set_active(run.handle, true); // Renderer state only.
    CADisplayLink* link = [screen displayLinkWithTarget:run selector:@selector(tick:)];
    link.preferredFrameRateRange = CAFrameRateRangeMake(60, 120, 120);
    [link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 12 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        fprintf(stderr, "No display ticks.\n");
        exit(1);
    });
}
@end

int main(int argc, char** argv) {
    @autoreleasepool {
        int count = argc > 1 ? atoi(argv[1]) : 182;
        if (count < 100 || count > 5000) return 2;
        [NSApplication sharedApplication];
        NSScreen* screen = SecantScriptScreen(argv[0], YES, NO);
        CGDirectDisplayID display = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        if (display == CGMainDisplayID() || CGDisplayVendorNumber(display) != 0x5ec0 ||
            CGDisplayModelNumber(display) != 1 || CGDisplayIsInMirrorSet(display)) {
            fprintf(stderr, "Refusing to run outside Secant Offscreen.\n");
            return 69;
        }
        SidebarRun* run = [SidebarRun new];
        run.screen = screen;
        run.count = count;
        run.display = display;
        if (![NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory]) return 69;
        NSApp.delegate = run;
        [NSApp run];
    }
    return 0;
}
