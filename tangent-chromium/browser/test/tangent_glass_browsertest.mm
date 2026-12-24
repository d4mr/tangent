// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The glass of the cards over a page, as the window server shows it
// (docs/materials.md): it carries the page's colours and none of its shapes,
// from the first frame on, over every kind of page.

#import <AppKit/AppKit.h>

#include <dlfcn.h>
#include <libproc.h>
#include <mach/mach_time.h>
#include <stdlib.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "base/apple/scoped_objc_class_swizzler.h"
#include "base/files/file_util.h"
#include "base/functional/function_ref.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/test/bind.h"
#include "base/test/scoped_feature_list.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/external_protocol/external_protocol_handler.h"
#include "chrome/browser/ui/webid/identity_dialog_controller.h"
#include "components/find_in_page/find_tab_helper.h"
#include "components/permissions/permission_request_manager.h"
#include "components/permissions/request_type.h"
#include "components/permissions/test/mock_permission_request.h"
#include "components/variations/variations_switches.h"
#include "content/public/browser/browser_child_process_host_iterator.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/weak_document_ptr.h"
#include "content/public/browser/webid/identity_request_dialog_controller.h"
#include "content/public/common/process_type.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/webkit/tangent_webkit_surface.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"
#include "ui/base/ime/input_method.h"
#include "ui/base/ime/text_input_client.h"

// Answers for the Mac's own "Reduce transparency", which a test never changes.
@interface TangentPlainWorkspace : NSObject
@end
@implementation TangentPlainWorkspace
- (BOOL)accessibilityDisplayShouldReduceTransparency {
  return YES;
}
@end

// What lies behind the window: columns of colour, or a picture.
@interface TangentGlassDesktop : NSView
@property(nonatomic, copy) NSArray<NSColor*>* columns;
@property(nonatomic, strong) NSImage* picture;
@end
@implementation TangentGlassDesktop
- (void)drawRect:(NSRect)dirty {
  const NSRect all = self.bounds;
  if (self.picture) {
    [self.picture drawInRect:all];
    return;
  }
  const CGFloat wide = NSWidth(all) / self.columns.count;
  for (NSUInteger i = 0; i < self.columns.count; ++i) {
    [self.columns[i] setFill];
    NSRectFill(NSMakeRect(i * wide, 0, wide, NSHeight(all)));
  }
}
@end

// A window that stays where it is put.
@interface TangentGlassDesktopWindow : NSPanel
@end
@implementation TangentGlassDesktopWindow
- (NSRect)constrainFrameRect:(NSRect)frame toScreen:(NSScreen*)screen {
  return frame;
}
@end

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;
using permissions::MockPermissionRequest;
using permissions::RequestType;

constexpr char kRiver[] =
    "<p>The path follows the river for a while, then climbs past the old mill "
    "and the orchard wall. From the top the whole valley is in sight.</p>";

// A part of a window as it is on screen: rows of RGBA from the top.
struct Picture {
  std::vector<uint8_t> rgba;
  int width = 0, height = 0;
  double scale = 0;
  double at = 0;

  int Channel(int x, int y, int c) const {
    return rgba[size_t(y) * width * 4 + x * 4 + c];
  }
};

// The calmest place inside a card: how much a pattern of the page's stripes is
// left in it, and its colour.
struct Calm {
  double stripes = 1e9;
  double red = 0, green = 0, blue = 0;
};

CGImageRef Shoot(CGRect rect, CGWindowID window) {
  using Capture = CGImageRef (*)(CGRect, CGWindowListOption, CGWindowID,
                                 CGWindowImageOption);
  static auto capture =
      reinterpret_cast<Capture>(dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"));
  return capture ? capture(rect, kCGWindowListOptionIncludingWindow, window,
                           kCGWindowImageBoundsIgnoreFraming)
                 : nullptr;
}

// Everything on screen in `rect`: the window and what shows through it.
CGImageRef ShootScreen(CGRect rect) {
  using Capture = CGImageRef (*)(CGRect, CGWindowListOption, CGWindowID,
                                 CGWindowImageOption);
  static auto capture =
      reinterpret_cast<Capture>(dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"));
  return capture ? capture(rect, kCGWindowListOptionOnScreenOnly,
                           kCGNullWindowID, kCGWindowImageBestResolution)
                 : nullptr;
}

Picture Read(CGImageRef image, CGRect rect) {
  Picture out;
  if (!image) {
    return out;
  }
  out.width = CGImageGetWidth(image);
  out.height = CGImageGetHeight(image);
  out.scale = out.width / CGRectGetWidth(rect);
  out.at = CACurrentMediaTime();
  out.rgba.resize(size_t(out.width) * out.height * 4);
  CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
  CGContextRef context = CGBitmapContextCreate(
      out.rgba.data(), out.width, out.height, 8, size_t(out.width) * 4, space,
      uint32_t(kCGImageAlphaPremultipliedLast) | kCGBitmapByteOrder32Big);
  CGContextDrawImage(context, CGRectMake(0, 0, out.width, out.height), image);
  CGContextRelease(context);
  CGColorSpaceRelease(space);
  return out;
}

void Write(const Picture& picture, NSString* path) {
  uint8_t* planes[] = {const_cast<uint8_t*>(picture.rgba.data())};
  NSBitmapImageRep* rep = [[NSBitmapImageRep alloc]
      initWithBitmapDataPlanes:planes
                    pixelsWide:picture.width
                    pixelsHigh:picture.height
                 bitsPerSample:8
               samplesPerPixel:4
                      hasAlpha:YES
                      isPlanar:NO
                colorSpaceName:NSDeviceRGBColorSpace
                   bytesPerRow:picture.width * 4
                  bitsPerPixel:32];
  EXPECT_TRUE([[rep representationUsingType:NSBitmapImageFileTypePNG
                                 properties:@{}] writeToFile:path
                                                  atomically:YES]);
}

// `card` is in points from the picture's top left. The page's stripes are 8
// points wide each and stand upright, so a column's mean over 24 points has no
// grain left and still has the whole stripe. Words and buttons are somewhere
// in a card, never everywhere: the calmest place shows the glass alone.
Calm CalmestPlace(const Picture& picture, CGRect card) {
  Calm best;
  const double s = picture.scale;
  const int wide = 20 * s, tall = 20 * s, step = 4 * s, bar = 8 * s;
  // Inside the rim, whose edge has a line of its own.
  const CGRect in = CGRectInset(card, 8, 8);
  for (int top = CGRectGetMinY(in) * s; top + tall <= CGRectGetMaxY(in) * s;
       top += step) {
    for (int left = CGRectGetMinX(in) * s; left + wide <= CGRectGetMaxX(in) * s;
         left += step) {
      if (left < 0 || top < 0 || left + wide > picture.width ||
          top + tall > picture.height) {
        continue;
      }
      std::vector<double> columns(wide);
      std::array<double, 3> sum{};
      for (int x = 0; x < wide; ++x) {
        for (int y = 0; y < tall; ++y) {
          for (int c = 0; c < 3; ++c) {
            const int v = picture.Channel(left + x, top + y, c);
            sum[c] += v;
            columns[x] += v;
          }
        }
        columns[x] /= 3.0 * tall;
      }
      double most = 0;
      for (int x = 0; x + bar < wide; ++x) {
        most = std::max(most, std::abs(columns[x] - columns[x + bar]));
      }
      if (most < best.stripes) {
        const double n = double(wide) * tall;
        best = {most, sum[0] / n, sum[1] / n, sum[2] / n};
      }
    }
  }
  return best;
}

double Lightness(const Calm& calm) {
  return (calm.red + calm.green + calm.blue) / 3;
}

// Stands in for the start of another app: nothing here may open one.
class NoOtherApp : public ExternalProtocolHandler::Delegate {
 public:
  NoOtherApp() { ExternalProtocolHandler::SetDelegateForTesting(this); }
  ~NoOtherApp() override {
    ExternalProtocolHandler::SetDelegateForTesting(nullptr);
  }
  scoped_refptr<shell_integration::DefaultSchemeClientWorker> CreateShellWorker(
      const GURL&) override {
    return nullptr;
  }
  ExternalProtocolHandler::BlockState GetBlockState(const std::string&,
                                                    Profile*) override {
    return ExternalProtocolHandler::UNKNOWN;
  }
  void BlockRequest() override {}
  void RunExternalProtocolDialog(const GURL&,
                                 content::WebContents*,
                                 ui::PageTransition,
                                 bool,
                                 const std::optional<url::Origin>&,
                                 const std::u16string&) override {}
  void LaunchUrlWithoutSecurityCheck(const GURL&,
                                     content::WebContents*) override {
    ++launched;
  }
  void FinishedProcessingCheck() override {}

  int launched = 0;
};

// The colours of the Spaces the glass is looked at in, light and dark.
struct Tint {
  const char* name;
  const char* light;
  const char* dark;
};
constexpr Tint kViolet = {"violet", "#d8c7f0", "#3b2a5c"};
constexpr Tint kTints[] = {kViolet,
                           {"green", "#c2ebcd", "#1d4a2f"},
                           {"orange", "#f7d3b5", "#5e3517"},
                           {"yellow", "#f4e8a4", "#544913"}};

class TangentGlassTest : public TangentWorkspacePresentationTest {
 protected:
  // A window's picture leaves out what another process draws into it. This way
  // the page's surface is a layer of the window's own. What the glass costs is
  // measured as the app is.
  TangentGlassTest() {
    if (std::string_view(testing::UnitTest::GetInstance()
                             ->current_test_info()
                             ->name()) != "MANUAL_Cost") {
      features_.InitFromCommandLine("", "RemoteCoreAnimationAPI");
    }
  }

  void SetUpCommandLine(base::CommandLine* line) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(line);
    // As the app is, not as Chromium's tests are.
    line->AppendSwitch(variations::switches::kDisableFieldTrialTestingConfig);
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentGlassTest::Serve));
    ASSERT_TRUE(embedded_test_server()->Start());
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
  }

  void TearDownOnMainThread() override {
    sign_in_.reset();
    page_ = nullptr;
    controls_.reset();
    [desktop_ close];
    desktop_ = nil;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  static std::unique_ptr<net::test_server::HttpResponse> Serve(
      const net::test_server::HttpRequest& request) {
    const std::string& url = request.relative_url;
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    if (url == "/picture") {
      std::string bytes;
      const char* path = getenv("TANGENT_GLASS_PICTURE");
      base::ScopedAllowBlockingForTesting allow;
      if (!path || !base::ReadFileToString(base::FilePath(path), &bytes)) {
        response->set_code(net::HTTP_NOT_FOUND);
        return response;
      }
      response->set_content_type("image/png");
      response->set_content(bytes);
      return response;
    }
    std::string style, body;
    if (url == "/stripes") {
      style =
          "body{margin:0;height:300vh;background:repeating-linear-gradient("
          "90deg,var(--a) 0 8px,var(--b) 8px 16px)}"
          ":root{--a:#ff2020;--b:#400000}.blue{--a:#2040ff;--b:#000840}";
    } else if (url == "/colour" || url == "/black" || url == "/white") {
      style = "body{margin:0;font:20px/1.5 system-ui;";
      style += url == "/black"   ? "color:#fff;background:#000}"
               : url == "/white" ? "color:#111;background:#fff}"
                                 : "color:#fff;background:#c33}"
                     "img{position:fixed;inset:0;width:100%;height:100%;"
                     "object-fit:cover;z-index:-1}";
      style +=
          "main{max-width:900px;margin:40px auto;padding:0 40px}"
          "h1{font-size:56px;line-height:1.1}";
      body = url == "/colour" ? "<img src=/picture>" : "";
      body += "<main><h1>Notes from the valley</h1>";
      for (int i = 0; i < 24; ++i) {
        body += kRiver;
      }
      body += "</main>";
    } else if (url == "/moving") {
      style =
          "body{margin:0;background:#123;color:#fff;font:20px/1.5 system-ui}"
          "main{will-change:transform;padding:40px}";
      body = "<main id=m><h1>Notes from the valley</h1>";
      for (int i = 0; i < 80; ++i) {
        body += kRiver;
      }
      body +=
          "</main><script>let n=0,still=false;(function f(){++n;if(!still)"
          "m.style.transform=`translateY(${-(n*4%2400)}px)`;"
          "requestAnimationFrame(f)})()"
          "</script>";
    } else {
      return nullptr;
    }
    response->set_content_type("text/html");
    response->set_content("<!doctype html><meta charset=utf-8><title>Valley"
                          "</title><style>" +
                          style + "</style>" + body);
    return response;
  }

  // Whether the page has painted: a large picture is decoded after the load.
  void AwaitPaint() {
    EXPECT_TRUE(content::ExecJs(page_, R"(
      Promise.all([...document.querySelectorAll('img')].map(i => i.decode()))
          .then(() => new Promise(done => requestAnimationFrame(
              () => requestAnimationFrame(done)))))"));
  }

  // A space of its own, dark or light, showing `path`, with a folder of links.
  // `glass` is the theme picker's Glass control, 0 being solid.
  void Show(const std::string& path,
            bool light,
            const Tint& tint = kViolet,
            double glass = 0.0) {
    sign_in_.reset();
    const std::string space =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(space, profile_key_, "Valley", "",
                                 {light ? tint.light : tint.dark}, 0.1,
                                 light ? 1 : 0, glass, added.GetCallback());
    ASSERT_EQ(added.Get(), Status::kOk);
    auto host = TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
        space, browser()->GetProfile());
    ASSERT_TRUE(host);
    base::test::TestFuture<Status> bound;
    service_->BindHost(space, profile_key_, host->handle, bound.GetCallback());
    ASSERT_EQ(bound.Get(), Status::kOk);
    const GURL url = path.starts_with("/")
                         ? embedded_test_server()->GetURL("127.0.0.1", path)
                         : GURL(path);
    const std::string tab = AddTab(host->browser.get(), true, url);
    SelectSpace(space);
    SelectTab(tab);
    page_ = service_->DisplayedContents(view_->viewport_id());
    ASSERT_TRUE(page_);
    ASSERT_TRUE(content::WaitForLoadStop(page_));

    auto* bridge =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    ASSERT_TRUE(bridge);
    std::vector<TangentSavedTabBridge::FolderTab> links;
    for (const char16_t* title :
         {u"Old mill", u"Orchard wall", u"River path", u"Valley view"}) {
      links.push_back(TangentSavedTabBridge::NewFolderTab{
          GURL("https://example.test/" + base::UTF16ToUTF8(title)), title,
          base::Uuid::GenerateRandomV4()});
    }
    const auto uuid = base::Uuid::ParseLowercase(space);
    auto folder = bridge->GroupTabsInNewFolder(uuid, "Valley", links);
    ASSERT_TRUE(folder);
    ASSERT_TRUE(bridge->RenameNode(uuid, *folder, u"Walks", true));

    [window_ orderFront:nil];
    [window_ makeKeyWindow];
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Find(window_, @"Walks") != nil; }));
    Rest();
    if (getenv("TANGENT_GLASS_PICTURE")) {
      AwaitPaint();
    }
    Frames(700);
  }

  // ---- The cards ----

  // Where the pointer opens nothing. On its way it crosses the empty end of
  // the sidebar: a move over the page goes to the page, and the chrome hears
  // that the pointer left it only from the real one.
  void Rest() {
    const NSRect frame = window_.frame;
    controls_ = std::make_unique<control_test::ChromeControl>(view_, nil);
    controls_->Move(NSMakePoint(NSMinX(frame) + 90, NSMinY(frame) + 180), 500);
    controls_->Move(NSMakePoint(NSMaxX(frame) - 40, NSMinY(frame) + 40), 32);
  }
  void PointAtFolder() {
    id row = Find(window_, @"Walks");
    ASSERT_TRUE(row);
    const NSRect at = [row accessibilityFrame];
    controls_->Move(NSMakePoint(NSMidX(at), NSMidY(at)), 0);
  }
  void Allow(RequestType type) {
    permissions::PermissionRequestManager::FromWebContents(page_)->AddRequest(
        page_->GetPrimaryMainFrame(),
        std::make_unique<MockPermissionRequest>(
            page_->GetLastCommittedURL(), type));
  }
  void AskForApp() {
    ExternalProtocolHandler::RunExternalProtocolDialog(
        GURL("tangent-test-app://open"), page_, ui::PAGE_TRANSITION_LINK,
        /*has_user_gesture=*/true, /*is_in_fenced_frame_tree=*/false,
        url::Origin::Create(page_->GetLastCommittedURL()),
        content::WeakDocumentPtr(), u"Maps");
  }
  void Notice(const std::string& words) {
    SetNoticeGpuiMac(view_->gpui_handle(), words);
  }

  void Type(const std::u16string& text) {
    ui::InputMethod* input = view_->GetWidget()->GetInputMethod();
    ASSERT_TRUE(base::test::RunUntil([&] {
      auto* client = input->GetTextInputClient();
      return client && client->GetTextInputType() != ui::TEXT_INPUT_TYPE_NONE;
    }));
    for (char16_t letter : text) {
      input->GetTextInputClient()->InsertText(
          std::u16string(1, letter),
          ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
      Frames(40);
    }
    Frames(400);
  }
  // The command bar with what it finds for `text`.
  void Search(const std::u16string& text) {
    ASSERT_TRUE(view_->HandleBrowserCommand(IDC_NEW_TAB));
    ASSERT_TRUE(Shown(@"Search or enter address"));
    Frames(400);
    Type(text);
  }
  void CloseSearch() {
    controls_->Key(ui::VKEY_ESCAPE);
    ASSERT_TRUE(Gone(@"Command bar"));
    Frames(300);
  }
  // A site asks which account to sign in with.
  void AskToSignIn() {
    sign_in_accounts_.clear();
    sign_in_logins_ = sign_in_closed_ = 0;
    sign_in_ = std::make_unique<IdentityDialogController>(page_);
    content::IdentityProviderMetadata idp;
    idp.config_url = GURL("https://idp.test/config");
    idp.idp_login_url = GURL("https://idp.test/login");
    auto provider = base::MakeRefCounted<content::IdentityProviderData>(
        "idp.test", idp,
        content::ClientMetadata(embedded_test_server()->GetURL("/white"),
                                embedded_test_server()->GetURL("/white"),
                                GURL(), gfx::Image()),
        blink::mojom::RpContext::kSignIn, std::nullopt,
        std::vector<content::IdentityRequestDialogDisclosureField>(), false);
    std::vector<scoped_refptr<content::IdentityRequestAccount>> accounts;
    for (const auto& [name, address] :
         {std::pair("Ada Lovelace", "ada.lovelace@example.test"),
          std::pair("Ada at Work", "ada@analytical.test")}) {
      accounts.push_back(base::MakeRefCounted<content::IdentityRequestAccount>(
          address, address, name, address, name, "Ada", GURL(), "", "",
          std::vector<std::string>(), std::vector<std::string>(),
          std::vector<std::string>(), std::vector<std::string>(), std::nullopt,
          content::IdentityRequestAccount::LoginState::kSignUp,
          base::Time::Now()));
      accounts.back()->identity_provider = provider;
    }
    ASSERT_TRUE(sign_in_->ShowAccountsDialog(
        content::RelyingPartyData(u"shop.test", u""), {provider}, accounts, {},
        blink::mojom::RpMode::kActive,
        base::BindLambdaForTesting(
            [&](const GURL&, const std::string& id, bool) {
              sign_in_accounts_.push_back(id);
            }),
        base::BindLambdaForTesting(
            [&](const GURL&, GURL) { ++sign_in_logins_; }),
        base::BindLambdaForTesting(
            [&](content::IdentityRequestDialogController::DismissReason) {
              ++sign_in_closed_;
            }),
        base::DoNothing()));
    ASSERT_TRUE(Shown(@"Sign in to shop.test"));
    // Past the moment in which it takes no answer, and its opening.
    Frames(900);
  }

  bool Shown(NSString* label) {
    return base::test::RunUntil([&] { return Find(window_, label) != nil; });
  }
  bool Gone(NSString* label) {
    return base::test::RunUntil([&] { return Find(window_, label) == nil; });
  }
  void Press(NSString* label) {
    SCOPED_TRACE(base::SysNSStringToUTF8(label));
    id control = Find(window_, label);
    ASSERT_TRUE(control);
    const NSRect at = [control accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(at));
    const NSPoint middle = NSMakePoint(NSMidX(at), NSMidY(at));
    controls_->Drag(middle, middle, 1, [](int) {});
  }

  // Where the front card of the page is, on screen.
  NSRect PromptRect() {
    id group = Find(window_, @"Page prompts");
    for (id card in group ? [group accessibilityChildren] : @[]) {
      const NSRect rect = [card accessibilityFrame];
      if (!NSIsEmptyRect(rect)) {
        return rect;
      }
    }
    return NSZeroRect;
  }
  NSRect FolderRect() {
    id card = Find(window_, @"Folder search");
    return card ? [card accessibilityFrame] : NSZeroRect;
  }
  NSRect Await(base::FunctionRef<NSRect()> card) {
    EXPECT_TRUE(
        base::test::RunUntil([&] { return !NSIsEmptyRect(card()); }));
    Frames(900);
    return card();
  }

  // ---- What is on screen ----

  // AppKit's screen points as the window server counts them, from the top of
  // the first display.
  static CGRect FromTop(NSRect rect) {
    return CGRectMake(NSMinX(rect),
                      NSMaxY(NSScreen.screens.firstObject.frame) -
                          NSMaxY(rect),
                      NSWidth(rect), NSHeight(rect));
  }
  Picture Take(NSRect part) {
    const CGRect rect = FromTop(part);
    CGImageRef image = Shoot(rect, window_.windowNumber);
    Picture picture = Read(image, rect);
    CGImageRelease(image);
    EXPECT_GT(picture.width, 0);
    return picture;
  }
  Picture TakeScreen(NSRect part) {
    const CGRect rect = FromTop(part);
    CGImageRef image = ShootScreen(rect);
    Picture picture = Read(image, rect);
    CGImageRelease(image);
    EXPECT_GT(picture.width, 0);
    return picture;
  }

  // Fills the display behind the browser's window.
  void PutBehind(NSArray<NSColor*>* columns, NSImage* picture = nil) {
    const NSRect frame = window_.screen.frame;
    if (!desktop_) {
      desktop_ = [[TangentGlassDesktopWindow alloc]
          initWithContentRect:frame
                    styleMask:NSWindowStyleMaskBorderless |
                              NSWindowStyleMaskNonactivatingPanel
                      backing:NSBackingStoreBuffered
                        defer:NO];
      desktop_.level = window_.level;
      desktop_.hidesOnDeactivate = NO;
      desktop_.releasedWhenClosed = NO;
      desktop_.ignoresMouseEvents = YES;
      desktop_.contentView = [[TangentGlassDesktop alloc] init];
    }
    [desktop_ setFrame:frame display:NO];
    auto* view = static_cast<TangentGlassDesktop*>(desktop_.contentView);
    view.columns = columns;
    view.picture = picture;
    view.needsDisplay = YES;
    [desktop_ orderWindow:NSWindowBelow relativeTo:window_.windowNumber];
    Frames(500);
    EXPECT_TRUE(NSEqualRects(desktop_.frame, frame));
  }

  // Bare sidebar, below its rows and above the Spaces' icons.
  NSRect BareSidebar() {
    return NSMakeRect(NSMinX(window_.frame) + 12, NSMinY(window_.frame) + 90,
                      150, 120);
  }
  // Its colour, red, green and blue.
  std::array<double, 3> SidebarColour() {
    const Picture picture = TakeScreen(BareSidebar());
    std::array<double, 3> sum{};
    for (int y = 0; y < picture.height; ++y) {
      for (int x = 0; x < picture.width; ++x) {
        for (int c = 0; c < 3; ++c) {
          sum[c] += picture.Channel(x, y, c);
        }
      }
    }
    for (double& v : sum) {
      v /= double(picture.width) * picture.height;
    }
    return sum;
  }

  Calm Look(NSRect card) {
    return CalmestPlace(Take(card),
                        CGRectMake(0, 0, NSWidth(card), NSHeight(card)));
  }

  // Every picture the window server gives of `part` while `act` runs and for
  // `ms` after it, one as soon as the one before it is done.
  std::vector<Picture> Record(NSRect part, int ms, base::FunctionRef<void()> act) {
    const CGRect rect = FromTop(part);
    const CGWindowID number = window_.windowNumber;
    auto stop = std::make_shared<std::atomic<bool>>(false);
    auto taken = std::make_shared<std::vector<Picture>>();
    dispatch_group_t group = dispatch_group_create();
    dispatch_group_async(
        group, dispatch_get_global_queue(QOS_CLASS_USER_INTERACTIVE, 0), ^{
          while (!*stop) {
            CGImageRef image = Shoot(rect, number);
            Picture picture = Read(image, rect);
            CGImageRelease(image);
            if (picture.width &&
                (taken->empty() || taken->back().rgba != picture.rgba)) {
              taken->push_back(std::move(picture));
            }
          }
        });
    Frames(100);
    act();
    Frames(ms);
    *stop = true;
    dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
    return std::move(*taken);
  }

  NSString* PathFor(NSString* name) {
    NSString* prefix =
        NSProcessInfo.processInfo.environment[@"TANGENT_GLASS_CAPTURE"];
    return prefix ? [NSString stringWithFormat:@"%@-%@.png", prefix, name] : nil;
  }
  void Save(NSString* name) {
    if (NSString* path = PathFor(name)) {
      Write(Take(window_.frame), path);
    }
  }

  base::test::ScopedFeatureList features_;
  NSWindow* __strong window_ = nil;
  NSPanel* __strong desktop_ = nil;
  raw_ptr<content::WebContents> page_ = nullptr;
  std::unique_ptr<control_test::ChromeControl> controls_;
  std::unique_ptr<IdentityDialogController> sign_in_;
  std::vector<std::string> sign_in_accounts_;
  int sign_in_logins_ = 0, sign_in_closed_ = 0;
};

// The page changes its colour under an open card and the card follows, while
// the page's stripes, sharp beside the card, are nowhere in it.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ACardCarriesThePagesColourAndNoShape) {
  for (bool light : {false, true}) {
    SCOPED_TRACE(light ? "light" : "dark");
    ASSERT_NO_FATAL_FAILURE(Show("/stripes", light));
    const auto check = [&](NSString* name, NSRect card) {
      SCOPED_TRACE(base::SysNSStringToUTF8(name));
      ASSERT_FALSE(NSIsEmptyRect(card));
      // An alert's buttons, along its foot, have a colour of their own.
      card.origin.y += 56;
      card.size.height -= 56;
      ASSERT_TRUE(page_->IsBeingVisiblyCaptured());
      const NSRect beside =
          NSMakeRect(NSMidX(window_.frame), NSMinY(window_.frame) + 60, 120, 60);
      EXPECT_GT(Look(beside).stripes, 40) << "the page itself is sharp";
      const Calm red = Look(card);
      ASSERT_TRUE(content::ExecJs(
          page_, "document.documentElement.className = 'blue'"));
      Frames(500);
      const Calm blue = Look(card);
      Save([name stringByAppendingString:light ? @"-light" : @"-dark"]);
      ASSERT_TRUE(
          content::ExecJs(page_, "document.documentElement.className = ''"));
      Frames(200);
      LOG(INFO) << base::StringPrintf(
          "Glass %s %s stripes %.1f %.1f red %.0f,%.0f,%.0f blue %.0f,%.0f,%.0f",
          base::SysNSStringToUTF8(name).c_str(), light ? "light" : "dark",
          red.stripes, blue.stripes, red.red, red.green, red.blue, blue.red,
          blue.green, blue.blue);
      EXPECT_LT(red.stripes, 4);
      EXPECT_LT(blue.stripes, 4);
      EXPECT_GT((red.red - red.blue) - (blue.red - blue.blue), 20)
          << "the glass doesn't carry the page's colour";
    };
    PointAtFolder();
    check(@"stripes-folder", Await([&] { return FolderRect(); }));
    Rest();
    ASSERT_TRUE(
        base::test::RunUntil([&] { return NSIsEmptyRect(FolderRect()); }));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !page_->IsBeingVisiblyCaptured(); }))
        << "a page is captured with no card over it";
    AskForApp();
    check(@"stripes-alert", Await([&] { return PromptRect(); }));
  }
}

// Every control of a card on the glass shows that the pointer is on it, that
// it is pressed or that it can't be, over the pages where that is hardest to
// see, in the narrowest window.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ItsControlsShowTheirStates) {
  [window_ setFrame:NSMakeRect(NSMinX(window_.frame), NSMinY(window_.frame),
                               600, 400)
            display:YES];
  for (bool light : {false, true}) {
    for (const char* path : {"/colour", "/black"}) {
      NSString* name = [NSString stringWithFormat:@"%@-%s",
                                                  light ? @"light" : @"dark",
                                                  path + 1];
      SCOPED_TRACE(base::SysNSStringToUTF8(name));
      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      controls_ = std::make_unique<control_test::ChromeControl>(
          view_, PathFor([@"states-" stringByAppendingString:name]));
      for (NSString* answer in
           @[ @"Don't allow", @"Allow", @"Allow this time", @"Dismiss" ]) {
        Allow(RequestType::kGeolocation);
        const NSRect card = Await([&] { return PromptRect(); });
        EXPECT_TRUE(NSContainsRect(window_.frame, card));
        if ([answer isEqual:@"Dismiss"]) {
          EXPECT_TRUE(controls_->TabTo(@"Allow", @"focus"));
        }
        ASSERT_NO_FATAL_FAILURE(controls_->Click(
            {.label = answer, .shot = answer, .ends_on_down = true}));
        ASSERT_TRUE(base::test::RunUntil(
            [&] { return NSIsEmptyRect(PromptRect()); }));
      }
    }
  }
}

// Two windows with a card each: each glass has the colour of its own page.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, EachWindowsGlassHasItsOwnPage) {
  const auto card = [&] {
    NSRect rect = Await([&] { return PromptRect(); });
    rect.origin.y += 72;
    rect.size.height -= 72;
    return rect;
  };
  ASSERT_NO_FATAL_FAILURE(Show("/stripes", false));
  Allow(RequestType::kGeolocation);
  const Calm red = Look(card());

  TangentBrowserView* first = view_;
  view_ = AddViewport();
  window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window_.level = NSFloatingWindowLevel;
  ASSERT_NO_FATAL_FAILURE(Show("/stripes", false));
  ASSERT_TRUE(content::ExecJs(
      page_, "document.documentElement.className = 'blue'"));
  Allow(RequestType::kGeolocation);
  Frames(300);
  const Calm blue = Look(card());
  Save(@"two-second");

  view_ = first;
  window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const Calm again = Look(card());
  Save(@"two-first");
  LOG(INFO) << base::StringPrintf(
      "Glass two windows red %.0f,%.0f,%.0f blue %.0f,%.0f,%.0f red %.0f,%.0f,"
      "%.0f",
      red.red, red.green, red.blue, blue.red, blue.green, blue.blue, again.red,
      again.green, again.blue);
  EXPECT_GT(red.red, red.blue + 15);
  EXPECT_GT(blue.blue, blue.red + 15);
  EXPECT_GT(again.red, again.blue + 15);
  controls_.reset();
}

// A page of the other engine colours the glass the same way. (WebKit draws it
// in a process of its own, so only the card is looked at.)
IN_PROC_BROWSER_TEST_F(TangentGlassTest, AWebKitPageColoursItsCard) {
  using webkit::TangentWebKitSurface;
  TangentWebKitSurface::SetAlertsSuppressedForTesting(true);
  TangentWebKitSurface::SetTrustLoopbackCertsForTesting(true);
  net::EmbeddedTestServer https(net::EmbeddedTestServer::TYPE_HTTPS);
  https.RegisterRequestHandler(base::BindRepeating(&TangentGlassTest::Serve));
  ASSERT_TRUE(https.Start());
  for (const char* path : {"/stripes", "/colour"}) {
    ASSERT_NO_FATAL_FAILURE(
        Show(https.GetURL("127.0.0.1", path).spec(), false));
    const base::Uuid id = *TangentTabId::Get(page_);
    ASSERT_TRUE(TangentContentEngine::RequestWebKit(page_));
    page_ = nullptr;
    ASSERT_TRUE(base::test::RunUntil([&] {
      content::WebContents* live = TangentTabId::FindLive(profile_key_, id);
      return live && TangentContentEngine::IsCarrier(live);
    }));
    Frames(2000);
    PointAtFolder();
    const NSRect card = Await([&] { return FolderRect(); });
    const Calm calm = Look(card);
    LOG(INFO) << base::StringPrintf("Glass webkit %s stripes %.1f %.0f,%.0f,%.0f",
                                    path, calm.stripes, calm.red, calm.green,
                                    calm.blue);
    Save(path[1] == 's' ? @"webkit-stripes" : @"webkit-colour");
    EXPECT_LT(calm.stripes, 4);
    // With no page under it the violet Space's glass is 27 more blue than red.
    EXPECT_GT(calm.red, calm.blue - 12)
        << "the glass doesn't carry the page's colour";
    Rest();
  }
  TangentWebKitSurface::SetTrustLoopbackCertsForTesting(false);
  TangentWebKitSurface::SetAlertsSuppressedForTesting(false);
}

// A card opens over a page with its glass closed, and the page's colour comes
// into it. Its shapes never do, also where no picture of the page ever comes.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ACardIsClosedFromItsFirstFrame) {
  for (bool light : {false, true}) {
    SCOPED_TRACE(light ? "light" : "dark");
    ASSERT_NO_FATAL_FAILURE(Show("/stripes", light));
    // Once to see where it opens, and then the opening that is recorded.
    PointAtFolder();
    const NSRect card = Await([&] { return FolderRect(); });
    Rest();
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !page_->IsBeingVisiblyCaptured(); }));
    Frames(300);
    const NSRect part = NSInsetRect(card, -24, -24);
    const auto shots = Record(part, 900, [&] { PointAtFolder(); });
    const CGRect inside = CGRectMake(24, 24, NSWidth(card), NSHeight(card));
    // The page, the row under the pointer, and the card, at once.
    ASSERT_GE(shots.size(), 3u);
    const double open_page = CalmestPlace(shots[0], inside).stripes;
    bool closed = false;
    for (size_t i = 0; i < shots.size(); ++i) {
      const Calm calm = CalmestPlace(shots[i], inside);
      LOG(INFO) << base::StringPrintf(
          "GlassFrame %s %zu ms=%.0f stripes=%.1f rgb=%.0f,%.0f,%.0f",
          light ? "light" : "dark", i, (shots[i].at - shots[0].at) * 1000,
          calm.stripes, calm.red, calm.green, calm.blue);
      closed |= calm.stripes < open_page - 4;
      if (closed) {
        EXPECT_LT(calm.stripes, 4) << "the page is sharp in frame " << i;
      }
      NSString* path = PathFor([NSString
          stringWithFormat:@"frame-%@-%02zu", light ? @"light" : @"dark", i]);
      if (path && i < 24) {
        Write(shots[i], path);
      }
    }
    EXPECT_TRUE(closed);
  }
}

// In a light Space a card is light glass over a light page and dark glass over a
// dark one, and from the first frame on: it never opens in one and changes.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ACardNeverChangesItsToneAsItOpens) {
  double lightness[2];
  for (bool black : {false, true}) {
    NSString* name = black ? @"dark-page" : @"light-page";
    SCOPED_TRACE(base::SysNSStringToUTF8(name));
    ASSERT_NO_FATAL_FAILURE(Show(black ? "/black" : "/white", true));
    PointAtFolder();
    const NSRect card = Await([&] { return FolderRect(); });
    const double final = lightness[black] = Lightness(Look(card));
    Rest();
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !page_->IsBeingVisiblyCaptured(); }));
    Frames(300);
    const auto shots = Record(NSInsetRect(card, -24, -24), 900,
                              [&] { PointAtFolder(); });
    const CGRect inside = CGRectMake(24, 24, NSWidth(card), NSHeight(card));
    // The page, the row under the pointer, and the card, at once.
    ASSERT_GE(shots.size(), 3u);
    for (size_t i = 0; i < shots.size(); ++i) {
      const double now = Lightness(CalmestPlace(shots[i], inside));
      LOG(INFO) << base::StringPrintf(
          "GlassTone %s %zu ms=%.0f lightness=%.0f of %.0f",
          base::SysNSStringToUTF8(name).c_str(), i,
          (shots[i].at - shots[0].at) * 1000, now, final);
      if (black) {
        EXPECT_LT(now, final + 12) << "a light card in frame " << i;
      } else {
        EXPECT_GT(now, final - 12) << "a dark card in frame " << i;
      }
      NSString* path =
          PathFor([NSString stringWithFormat:@"tone-%@-%02zu", name, i]);
      if (path && i < 24) {
        Write(shots[i], path);
      }
    }
    Save([@"tone-" stringByAppendingString:name]);
  }
  EXPECT_GT(lightness[0], 190);
  EXPECT_LT(lightness[1], 110);
}

// Dark glass in a light Space is a card like any other: every control on every
// kind of card does what it says.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ItsControlsAnswerOnGlassOfTheOtherTone) {
  ASSERT_NO_FATAL_FAILURE(Show("/black", true));

  // Find in page.
  ASSERT_TRUE(chrome::ExecuteCommand(browser(), IDC_FIND));
  ASSERT_TRUE(Shown(@"Find in page"));
  Frames(400);
  Type(u"river");
  const auto at = [&](int match) {
    return base::test::RunUntil([&] {
      const auto& result =
          find_in_page::FindTabHelper::FromWebContents(page_)->find_result();
      return result.number_of_matches() == 24 &&
             result.active_match_ordinal() == match;
    });
  };
  EXPECT_TRUE(at(1));
  ASSERT_NO_FATAL_FAILURE(Press(@"Next match"));
  EXPECT_TRUE(at(2));
  ASSERT_NO_FATAL_FAILURE(Press(@"Previous match"));
  EXPECT_TRUE(at(1));
  ASSERT_NO_FATAL_FAILURE(Press(@"Close find"));
  EXPECT_TRUE(Gone(@"Find in page"));

  // The alert, both ways.
  {
    NoOtherApp apps;
    AskForApp();
    Await([&] { return PromptRect(); });
    ASSERT_NO_FATAL_FAILURE(Press(@"Cancel"));
    EXPECT_TRUE(
        base::test::RunUntil([&] { return NSIsEmptyRect(PromptRect()); }));
    EXPECT_EQ(apps.launched, 0);
    AskForApp();
    Await([&] { return PromptRect(); });
    ASSERT_NO_FATAL_FAILURE(Press(@"Open Maps"));
    EXPECT_TRUE(
        base::test::RunUntil([&] { return NSIsEmptyRect(PromptRect()); }));
    EXPECT_EQ(apps.launched, 1);
  }

  // The sign-in card.
  ASSERT_NO_FATAL_FAILURE(AskToSignIn());
  ASSERT_NO_FATAL_FAILURE(Press(@"Use another account"));
  EXPECT_EQ(sign_in_logins_, 1);
  ASSERT_NO_FATAL_FAILURE(AskToSignIn());
  ASSERT_NO_FATAL_FAILURE(Press(@"Ada Lovelace, ada.lovelace@example.test"));
  EXPECT_EQ(sign_in_accounts_,
            std::vector<std::string>{"ada.lovelace@example.test"});
  ASSERT_NO_FATAL_FAILURE(AskToSignIn());
  ASSERT_NO_FATAL_FAILURE(Press(@"Dismiss"));
  EXPECT_TRUE(Gone(@"Sign in to shop.test"));
  EXPECT_EQ(sign_in_closed_, 1);
  sign_in_.reset();

  // The command bar.
  ASSERT_NO_FATAL_FAILURE(Search(u"about"));
  ASSERT_TRUE(Shown(@"About Tangent"));
  ASSERT_NO_FATAL_FAILURE(Press(@"About Tangent"));
  ASSERT_TRUE(Shown(@"Close About Tangent"));
  Frames(500);
  ASSERT_NO_FATAL_FAILURE(Press(@"Close About Tangent"));
  EXPECT_TRUE(Gone(@"Close About Tangent"));

  // The folder's card opens the link that is pressed.
  Rest();
  PointAtFolder();
  Await([&] { return FolderRect(); });
  ASSERT_NO_FATAL_FAILURE(Press(@"Orchard wall"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    content::WebContents* shown =
        service_->DisplayedContents(view_->viewport_id());
    return shown && shown->GetVisibleURL().spec().find("Orchard") !=
                        std::string::npos;
  }));
  page_ = nullptr;
}

// With "Reduce transparency" a card is a plain surface: it looks the same over
// every page, and the page isn't captured for it.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, ReducedTransparencyMakesCardsSolid) {
  base::apple::ScopedObjCClassSwizzler plain(
      [NSWorkspace class], [TangentPlainWorkspace class],
      @selector(accessibilityDisplayShouldReduceTransparency));
  // It is read again when a window comes to the front.
  WindowSetActiveGpuiMac(view_->gpui_handle(), true);
  for (bool light : {false, true}) {
    NSString* tone = light ? @"light" : @"dark";
    SCOPED_TRACE(base::SysNSStringToUTF8(tone));
    Calm over[2];
    for (bool black : {false, true}) {
      ASSERT_NO_FATAL_FAILURE(Show(black ? "/black" : "/white", light));
      PointAtFolder();
      over[black] = Look(Await([&] { return FolderRect(); }));
      EXPECT_FALSE(page_->IsBeingVisiblyCaptured());
      Save([NSString stringWithFormat:@"solid-folder-%@-%@", tone,
                                      black ? @"black" : @"white"]);
      Rest();
    }
    LOG(INFO) << base::StringPrintf("Glass solid %.1f and %.1f",
                                    Lightness(over[0]), Lightness(over[1]));
    EXPECT_NEAR(Lightness(over[0]), Lightness(over[1]), 1.5);
    EXPECT_EQ(Lightness(over[0]) > 128, light);
    ASSERT_NO_FATAL_FAILURE(Show("/stripes", light));
    AskForApp();
    Await([&] { return PromptRect(); });
    Save([@"solid-alert-" stringByAppendingString:tone]);
  }
}

// The sidebar is the glass of a card, over the desktop: what is behind the
// window shows through it as strongly, and is blurred as much. With "Reduce
// transparency" nothing does.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, TheSidebarIsGlassOverTheDesktop) {
  NSColor* black = [NSColor colorWithSRGBRed:0 green:0 blue:0 alpha:1];
  NSColor* white = [NSColor colorWithSRGBRed:1 green:1 blue:1 alpha:1];
  NSColor* orange = [NSColor colorWithSRGBRed:0.95 green:0.5 blue:0.2 alpha:1];
  const auto mean = [](const std::array<double, 3>& c) {
    return (c[0] + c[1] + c[2]) / 3;
  };
  for (bool light : {false, true}) {
    SCOPED_TRACE(light ? "light" : "dark");
    ASSERT_NO_FATAL_FAILURE(Show("/white", light, kViolet, 0.46));
    PutBehind(@[ black ]);
    const auto over_black = SidebarColour();
    PutBehind(@[ white ]);
    const auto over_white = SidebarColour();
    PutBehind(@[ orange ]);
    const auto over_orange = SidebarColour();
    LOG(INFO) << base::StringPrintf(
        "Glass sidebar over black %.0f %.0f %.0f, white %.0f %.0f %.0f, "
        "orange %.0f %.0f %.0f",
        over_black[0], over_black[1], over_black[2], over_white[0],
        over_white[1], over_white[2], over_orange[0], over_orange[1],
        over_orange[2]);
    EXPECT_GT(mean(over_white) - mean(over_black), 50);
    EXPECT_GT(over_orange[0], over_orange[2] + 20);
    if (!light) {
      // #3b2a5c stays violet: its blue is 1.56 times its red.
      EXPECT_GT(over_black[2], 1.35 * over_black[0]);
    }

    // An edge behind the middle of the bare part, from black to white.
    const NSRect bare = BareSidebar();
    const NSRect behind = window_.screen.frame;
    const int parts = 1000;
    NSMutableArray* columns = [NSMutableArray array];
    for (int i = 0; i < parts; ++i) {
      const double x = NSMinX(behind) + NSWidth(behind) * (i + 0.5) / parts;
      [columns addObject:x < NSMidX(bare) ? black : white];
    }
    PutBehind(columns);
    const Picture edge = TakeScreen(bare);
    std::vector<double> across(edge.width);
    for (int x = 0; x < edge.width; ++x) {
      for (int y = 0; y < edge.height; ++y) {
        across[x] += edge.Channel(x, y, 1) / double(edge.height);
      }
    }
    const double from = across.front(), to = across.back();
    int first = 0, last = 0;
    for (int x = 0; x < edge.width; ++x) {
      const double part = (across[x] - from) / (to - from);
      first = part < 0.1 ? x : first;
      last = part < 0.9 ? x : last;
    }
    const double wide = (last - first) / edge.scale;
    LOG(INFO) << "Glass sidebar edge " << wide << " points wide";
    // A gaussian of 11 to 13 points spreads it over 28 to 33.
    EXPECT_GT(wide, 18);
    EXPECT_LT(wide, 45);
  }

  base::apple::ScopedObjCClassSwizzler plain(
      [NSWorkspace class], [TangentPlainWorkspace class],
      @selector(accessibilityDisplayShouldReduceTransparency));
  WindowSetActiveGpuiMac(view_->gpui_handle(), true);
  ASSERT_NO_FATAL_FAILURE(Show("/white", false, kViolet, 0.46));
  PutBehind(@[ black ]);
  const double solid = mean(SidebarColour());
  PutBehind(@[ white ]);
  EXPECT_NEAR(mean(SidebarColour()), solid, 1.5);
}

// The whole window over a desktop of many colours, a white and a black one,
// for a person to look at. TANGENT_GLASS_PICTURE is the first.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, MANUAL_Sidebar) {
  NSColor* black = [NSColor colorWithSRGBRed:0 green:0 blue:0 alpha:1];
  NSColor* white = [NSColor colorWithSRGBRed:1 green:1 blue:1 alpha:1];
  NSString* file =
      NSProcessInfo.processInfo.environment[@"TANGENT_GLASS_PICTURE"];
  NSImage* picture = file ? [[NSImage alloc] initWithContentsOfFile:file] : nil;
  for (bool light : {false, true}) {
    for (const Tint& tint : kTints) {
      ASSERT_NO_FATAL_FAILURE(Show("/white", light, tint, 0.46));
      for (NSString* ground in @[ @"colour", @"white", @"black" ]) {
        const bool colour = [ground isEqual:@"colour"];
        PutBehind(@[ [ground isEqual:@"white"] ? white : black ],
                  colour ? picture : nil);
        const auto save = [&](NSString* what) {
          if (NSString* path = PathFor([NSString
                  stringWithFormat:@"%@-%s-%@-%@", what, tint.name,
                                   light ? @"light" : @"dark", ground])) {
            Write(TakeScreen(NSIntersectionRect(
                      NSInsetRect(window_.frame, -30, -30),
                      window_.screen.visibleFrame)),
                  path);
          }
        };
        save(@"sidebar");
        if (colour) {
          PointAtFolder();
          Await([&] { return FolderRect(); });
          save(@"sidebar-folder");
          Rest();
          Frames(400);
        }
      }
    }
  }
}

// What an idle or crashed tab, or a page of Tangent's own, leaves under the
// glass. Run it for its pictures.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, MANUAL_NoPictureOfThePage) {
  for (bool light : {false, true}) {
    for (NSString* what in @[ @"blank", @"crashed", @"settings" ]) {
      NSString* name = [NSString
          stringWithFormat:@"%@-%@", what, light ? @"light" : @"dark"];
      SCOPED_TRACE(base::SysNSStringToUTF8(name));
      const bool crash = [what isEqual:@"crashed"];
      ASSERT_NO_FATAL_FAILURE(Show(crash ? "/colour" : "about:blank", light));
      if (crash) {
        content::CrashTab(page_);
      } else if ([what isEqual:@"settings"]) {
        ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
      }
      Frames(900);
      const NSRect all = window_.frame;
      const auto shots = Record(all, 500, [&] { Notice("Link copied"); });
      for (size_t i = 0; i < std::min<size_t>(shots.size(), 10); ++i) {
        if (NSString* path = PathFor(
                [NSString stringWithFormat:@"%@-notice-%02zu", name, i])) {
          Write(shots[i], path);
        }
      }
      Notice("");
      if (Find(window_, @"Walks")) {
        PointAtFolder();
        Frames(1500);
        Save([name stringByAppendingString:@"-folder"]);
      }
      if ([what isEqual:@"settings"]) {
        controls_->Key(ui::VKEY_ESCAPE);
        Frames(400);
      }
    }
  }
}

// The cards over a page of many colours, a white one and a black one, for a
// person to look at. TANGENT_GLASS_PICTURE is a PNG for the first,
// TANGENT_GLASS_CAPTURE the start of the files' names.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, MANUAL_Pictures) {
  for (bool light : {false, true}) {
    for (NSString* ground in @[ @"colour", @"white", @"black" ]) {
      const auto save = [&](NSString* what) {
        Save([NSString stringWithFormat:@"%@-%@-%@", what,
                                        light ? @"light" : @"dark", ground]);
      };
      const std::string path = "/" + base::SysNSStringToUTF8(ground);
      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      PointAtFolder();
      Await([&] { return FolderRect(); });
      save(@"folder");
      Rest();
      Allow(RequestType::kGeolocation);
      Await([&] { return PromptRect(); });
      save(@"permission");

      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      AskForApp();
      Await([&] { return PromptRect(); });
      save(@"alert");
      Allow(RequestType::kNotifications);
      Frames(900);
      save(@"alert-and-permission");

      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      Notice("Link copied");
      Frames(500);
      save(@"notice");
      Notice("");
      chrome::ExecuteCommand(browser(), IDC_FIND);
      Frames(400);
      Type(u"river");
      save(@"find");

      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      ASSERT_NO_FATAL_FAILURE(AskToSignIn());
      save(@"sign-in");

      ASSERT_NO_FATAL_FAILURE(Show(path, light));
      ASSERT_NO_FATAL_FAILURE(Search(u"va"));
      save(@"command");
      ASSERT_NO_FATAL_FAILURE(CloseSearch());
    }
  }
}

// The command bar in Spaces of several colours, for a person to look at.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, MANUAL_Tints) {
  for (bool light : {false, true}) {
    for (const Tint& tint : kTints) {
      for (const char* path : {"/white", "/colour"}) {
        ASSERT_NO_FATAL_FAILURE(Show(path, light, tint));
        ASSERT_NO_FATAL_FAILURE(Search(u"va"));
        Save([NSString stringWithFormat:@"tint-%s-%@-%s", tint.name,
                                        light ? @"light" : @"dark", path + 1]);
        ASSERT_NO_FATAL_FAILURE(CloseSearch());
      }
    }
  }
}

// CPU time a process has used so far, in seconds, from the kernel's counters.
double CpuSeconds(pid_t pid) {
  rusage_info_v4 usage = {};
  if (proc_pid_rusage(pid, RUSAGE_INFO_V4,
                      reinterpret_cast<rusage_info_t*>(&usage)) != 0) {
    return 0;
  }
  static const double tick = [] {
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    return double(base.numer) / base.denom / 1e9;
  }();
  return (usage.ri_user_time + usage.ri_system_time) * tick;
}

// What a card that stays costs over a page that moves on every frame, against
// the same page with none.
IN_PROC_BROWSER_TEST_F(TangentGlassTest, MANUAL_Cost) {
  ASSERT_NO_FATAL_FAILURE(Show("/moving", false));
  pid_t gpu = 0;
  for (content::BrowserChildProcessHostIterator it(content::PROCESS_TYPE_GPU);
       !it.Done(); ++it) {
    gpu = it.GetProcess().Pid();
  }
  const pid_t page = page_->GetPrimaryMainFrame()->GetProcess()->GetProcess().Pid();
  const auto measure = [&](const char* name) {
    Frames(2000);
    const double own = CpuSeconds(getpid()), its = CpuSeconds(gpu),
                 its_page = CpuSeconds(page), from = CACurrentMediaTime();
    const int frames = content::EvalJs(page_, "n").ExtractInt();
    Frames(10000);
    const double time = CACurrentMediaTime() - from;
    LOG(INFO) << base::StringPrintf(
        "GlassCost %s hz=%ld page=%.1f/s browser=%.1f%% gpu=%.1f%% "
        "renderer=%.1f%% captured=%d",
        name, long(window_.screen.maximumFramesPerSecond),
        (content::EvalJs(page_, "n").ExtractInt() - frames) / time,
        (CpuSeconds(getpid()) - own) / time * 100,
        (CpuSeconds(gpu) - its) / time * 100,
        (CpuSeconds(page) - its_page) / time * 100,
        page_->IsBeingVisiblyCaptured());
  };
  measure("none");
  chrome::ExecuteCommand(browser(), IDC_FIND);
  measure("find");
  controls_->Key(ui::VKEY_ESCAPE);
  measure("none-again");
  Allow(RequestType::kGeolocation);
  measure("permission");
  ASSERT_TRUE(content::ExecJs(page_, "still = true"));
  measure("permission-still-page");
}

}  // namespace
}  // namespace tangent::presentation_test
