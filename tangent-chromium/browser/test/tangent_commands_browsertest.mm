// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "chrome/browser/ui/view_ids.h"
#include "chrome/browser/browser_process.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "base/auto_reset.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "chrome/browser/extensions/component_loader.h"
#include "extensions/browser/background_script_executor.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/privacy/tangent_privacy_prefs.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "chrome/browser/renderer_context_menu/render_view_context_menu_browsertest_util.h"
#include "chrome/browser/ui/browser_command_controller.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/chrome_pages.h"
#include "chrome/common/pref_names.h"
#include "chrome/common/webui_url_constants.h"
#include "components/browsing_data/core/pref_names.h"
#include "ui/base/ime/input_method.h"
#include "ui/base/ime/text_input_client.h"
#include "ui/shell_dialogs/select_file_dialog.h"
#include "ui/shell_dialogs/select_file_dialog_factory.h"
#include "ui/shell_dialogs/select_file_policy.h"
#include "ui/shell_dialogs/selected_file_info.h"
#include "ui/gfx/range/range.h"
#include "ui/views/focus/focus_manager.h"

namespace tangent::presentation_test {

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest, ChromeCursors) {
  using control_test::Find;
  using control_test::Frames;
  const auto space = base::Uuid::GenerateRandomV4();
  const auto id_string = space.AsLowercaseString();
  auto* host = AddBoundSpace(id_string);
  ASSERT_TRUE(host);
  const auto tab =
      AddTab(host, true, GURL("data:text/html,<title>Start</title>"));
  SelectSpace(id_string);
  SelectTab(tab);
  auto* page = view_->EffectiveActiveWebContents();
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  // Leave Back enabled so its cursor is a test of an actionable button.
  ASSERT_TRUE(content::NavigateToURL(
      page, GURL("data:text/html,<title>Cursor page</title>")));
  ASSERT_TRUE(page->GetController().CanGoBack());
  auto* bridge = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(bridge && bridge->ready());
  auto row = bridge->AddRow(space, "Test", GURL("https://favorite.test/"),
                            u"Cursor favorite", std::nullopt,
                            base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(row);
  ASSERT_TRUE(bridge->SetFavorite(space, "Test", *row, true));
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  [window orderFront:nil];
  control_test::ChromeControl controls(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_CURSOR_CAPTURE"]);
  // Prime the lazy accessibility adapter, then let it publish the layout.
  Find(window, @"Address");
  Frames(600);
  auto check = [&](NSString* label, NSCursor* expected, id root = nil) {
    SCOPED_TRACE(base::SysNSStringToUTF8(label));
    id item = control_test::Await(root ?: window, label);
    ASSERT_TRUE(item);
    NSRect bounds = [item accessibilityFrame];
    ASSERT_FALSE(NSIsEmptyRect(bounds));
    NSPoint screen = NSMakePoint(NSMidX(bounds), NSMidY(bounds));
    NSPoint point = [window convertPointFromScreen:screen];
    ASSERT_TRUE(NSPointInRect(point, window.contentView.bounds));
    // Approach each target from empty sidebar space. A previous hand must
    // never satisfy the next assertion without a fresh cursor update.
    controls.Move([window convertPointToScreen:NSMakePoint(90, 200)]);
    EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.arrowCursor]);
    controls.Move(screen);
    NSCursor* actual = NSCursor.currentCursor;
    const char* name = [actual isEqual:NSCursor.arrowCursor]          ? "arrow"
                       : [actual isEqual:NSCursor.pointingHandCursor] ? "hand"
                       : [actual isEqual:NSCursor.IBeamCursor]        ? "I-beam"
                                                                      : "other";
    fprintf(stderr, "Chrome cursor %s at %.1f,%.1f = %s\n",
            base::SysNSStringToUTF8(label).c_str(), point.x, point.y, name);
    EXPECT_TRUE([actual isEqual:expected]) << name;
  };
  controls.Save(@"chrome");
  check(@"Cursor page", NSCursor.arrowCursor);
  check(@"Cursor favorite", NSCursor.arrowCursor);
  check(@"Back", NSCursor.arrowCursor);
  check(@"Reload", NSCursor.arrowCursor);
  check(@"Test space", NSCursor.arrowCursor, Find(window, @"Spaces"));
  check(@"New Tab", NSCursor.arrowCursor);
  check(@"Address", NSCursor.arrowCursor);

  // The current URL is a button. Editing takes place in the command bar.
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_FOCUS_LOCATION));
  Frames(550);
  controls.Save(@"editor");
  // The current bridge only requests hands. Record the actual native
  // cursor separately from the Text cursor declared by the editor.
  check(@"Search or enter address", NSCursor.arrowCursor);
  controls.Key(ui::VKEY_ESCAPE);
  Frames(350);
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  Frames(700);
  controls.Save(@"settings");
  check(@"Privacy", NSCursor.arrowCursor, Find(window, @"Settings sections"));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ReturningToWindowKeepsSpaceOnTheDisplayedPage) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true);
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  ASSERT_TRUE(content::ExecJs(page, R"(
    window.spaces = 0;
    document.addEventListener('keydown', e => {
      if (e.code === 'Space') ++window.spaces;
    });
  )"));
  // Chromium drops keys until a new page has drawn its first picture. On a busy
  // Mac that comes after the first press here, so end that wait first.
  content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
  ASSERT_EQ(true, content::EvalJs(page, "true"));

  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  auto* focus = view_->GetFocusManager();
  ASSERT_TRUE(focus);
  auto* widget = view_->GetWidget();
  auto* input = page->GetPrimaryMainFrame()->GetRenderWidgetHost();
  NSView* renderer = page->GetContentNativeView().GetNativeNSView();
  const auto press_space = [&] {
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent keyEventWithType:type
                                         location:NSZeroPoint
                                    modifierFlags:0
                                        timestamp:NSProcessInfo.processInfo.systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                       characters:@" "
                      charactersIgnoringModifiers:@" "
                                        isARepeat:NO
                                          keyCode:kVK_Space]];
    }
    content::RunUntilInputProcessed(input);
  };

  // No browser field or menu involved. Exercise the key-window callbacks
  // without bringing the test process to the user's desktop.
  page->Focus();
  ASSERT_EQ(window.firstResponder, renderer);
  auto* omnibox = view_->GetViewByID(VIEW_ID_OMNIBOX);
  ASSERT_TRUE(omnibox);
  EXPECT_FALSE(omnibox->IsFocusable());
  int presses = 0;
  for (bool lose_responder : {false, true}) {
    SCOPED_TRACE(lose_responder);
    widget->OnNativeWidgetActivationChanged(false);
    focus->StoreFocusedView(false);
    input->Blur();
    if (lose_responder) {
      [window makeFirstResponder:nil];
    }
    ASSERT_EQ(false, content::EvalJs(page, "document.hasFocus()"));
    focus->RestoreFocusedView();
    widget->OnNativeWidgetActivationChanged(true);
    ASSERT_EQ(window.firstResponder, renderer)
        << "Views focus: " << (focus->GetFocusedView()
                                  ? focus->GetFocusedView()->GetClassName()
                                  : "none")
        << ", native focus: " << NSStringFromClass(window.firstResponder.class).UTF8String;
    press_space();
    EXPECT_EQ(true, content::EvalJs(page, "document.hasFocus()"));
    EXPECT_EQ(++presses, content::EvalJs(page, "window.spaces"));
  }

  auto* field = view_->gpui_host();
  ASSERT_TRUE(field);
  view_->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":true})");
  // NativeWidgetMac stores and restores the Views target on a key-window
  // round trip. A field that is still open must keep receiving input.
  focus->StoreFocusedView(false);
  EXPECT_TRUE(field->IsFocusable());
  EXPECT_EQ(focus->GetStoredFocusView(), field);
  focus->RestoreFocusedView();
  widget->OnNativeWidgetActivationChanged(true);
  EXPECT_NE(window.firstResponder, renderer);
  view_->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":false})");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window.firstResponder == renderer;
  }));

  // Force the two facts apart. Views can still name the closed field even
  // though the native first responder is already the page.
  focus->SetStoredFocusView(field);
  EXPECT_FALSE(focus->RestoreFocusedView());
  EXPECT_FALSE(field->HasFocus());
  ASSERT_EQ(window.firstResponder, renderer);
  press_space();
  EXPECT_EQ(3, content::EvalJs(page, "window.spaces"));
  EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), page);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SwitchingFavoritesKeepsSpaceOnTheDisplayedPage) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* space_host = AddBoundSpace(space);
  ASSERT_TRUE(space_host);
  const auto today_tab = AddTab(space_host, true);
  const auto fav_youtube = AddTab(space_host, false);
  const auto fav_other = AddTab(space_host, false);
  SelectSpace(space);

  auto* bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(bridge);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space);
  const auto promote_favorite = [&](const std::string& tab_id,
                                    const char* url,
                                    const std::u16string& title) {
    const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
    const std::optional<base::Uuid> saved_id = bridge->AddRow(
        space_uuid, "Test space", GURL(url), title, std::nullopt, tab_uuid);
    ASSERT_TRUE(saved_id);
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space, saved_id->AsLowercaseString()),
                          tab_id, /*favorite=*/true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  };
  ASSERT_NO_FATAL_FAILURE(
      promote_favorite(fav_youtube, "https://youtube.example/", u"YouTube"));
  ASSERT_NO_FATAL_FAILURE(
      promote_favorite(fav_other, "https://other.example/", u"Other"));

  const auto install_counter = [](content::WebContents* page) {
    ASSERT_TRUE(page);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    ASSERT_TRUE(content::ExecJs(page, R"(
      window.spaces = 0;
      document.addEventListener('keydown', e => {
        if (e.code === 'Space') ++window.spaces;
      });
    )"));
  };

  SelectTab(fav_youtube);
  auto* youtube_page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_NO_FATAL_FAILURE(install_counter(youtube_page));

  SelectTab(fav_other);
  auto* other_page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_NO_FATAL_FAILURE(install_counter(other_page));

  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSView* youtube_renderer =
      youtube_page->GetContentNativeView().GetNativeNSView();
  NSView* other_renderer = other_page->GetContentNativeView().GetNativeNSView();
  const auto press_space = [&](content::WebContents* target) {
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent keyEventWithType:type
                                         location:NSZeroPoint
                                    modifierFlags:0
                                        timestamp:NSProcessInfo.processInfo.systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                       characters:@" "
                      charactersIgnoringModifiers:@" "
                                        isARepeat:NO
                                          keyCode:kVK_Space]];
    }
    content::RunUntilInputProcessed(
        target->GetPrimaryMainFrame()->GetRenderWidgetHost());
  };

  // Start on YouTube, then simulate clicking another favorite icon in the
  // sidebar (which moves AppKit's first responder to the window content view)
  // and clicking back to YouTube. Spacebar must work without clicking the page.
  SelectTab(fav_youtube);
  ASSERT_EQ(window.firstResponder, youtube_renderer);
  press_space(youtube_page);
  EXPECT_EQ(true, content::EvalJs(youtube_page, "document.hasFocus()"));
  EXPECT_EQ(1, content::EvalJs(youtube_page, "window.spaces"));

  [window makeFirstResponder:window.contentView];
  SelectTab(fav_other);
  ASSERT_EQ(window.firstResponder, other_renderer);
  press_space(other_page);
  EXPECT_EQ(true, content::EvalJs(other_page, "document.hasFocus()"));
  EXPECT_EQ(1, content::EvalJs(other_page, "window.spaces"));

  [window makeFirstResponder:window.contentView];
  SelectTab(fav_youtube);
  ASSERT_EQ(window.firstResponder, youtube_renderer);
  press_space(youtube_page);
  EXPECT_EQ(true, content::EvalJs(youtube_page, "document.hasFocus()"));
  EXPECT_EQ(2, content::EvalJs(youtube_page, "window.spaces"));

  // Leaving a favorite for a Today tab and returning keeps Spacebar live too.
  [window makeFirstResponder:window.contentView];
  SelectTab(today_tab);
  auto* today_page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(today_page);
  EXPECT_EQ(window.firstResponder,
            today_page->GetContentNativeView().GetNativeNSView());

  [window makeFirstResponder:window.contentView];
  SelectTab(fav_youtube);
  ASSERT_EQ(window.firstResponder, youtube_renderer);
  press_space(youtube_page);
  EXPECT_EQ(true, content::EvalJs(youtube_page, "document.hasFocus()"));
  EXPECT_EQ(3, content::EvalJs(youtube_page, "window.spaces"));

  // An active chrome keyboard claim (e.g. command palette or inline rename)
  // keeps keyboard focus across a tab switch until the claim is released.
  view_->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":true})");
  SelectTab(fav_other);
  EXPECT_NE(window.firstResponder, other_renderer);
  view_->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":false})");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window.firstResponder == other_renderer;
  }));
  press_space(other_page);
  EXPECT_EQ(true, content::EvalJs(other_page, "document.hasFocus()"));
  EXPECT_EQ(2, content::EvalJs(other_page, "window.spaces"));
  ExpectSystemInvariants();
}

// AppKit's key bindings say which edit a key makes. BridgedContentView sends a
// key along that only views::Textfield understands, such as Ctrl-Shift-Backspace
// for Cmd-Backspace. The command bar's field has to make the edit instead.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       MacEditingKeysEditTheCommandBar) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  SelectSpace(space);
  SelectTab(AddTab(host, /*foreground=*/true));
  AddTab(host, /*foreground=*/false,
         GURL("data:text/html,<title>Zebra crossing</title>"));
  BrowserWindow* browser_window = view_;
  browser_window->SetFocusToLocationBar(/*is_user_initiated=*/true);
  const auto field = [&]() -> ui::TextInputClient* {
    ui::InputMethod* method = view_->GetInputMethod();
    ui::TextInputClient* client = method ? method->GetTextInputClient() : nullptr;
    return client && client->GetTextInputType() == ui::TEXT_INPUT_TYPE_TEXT
               ? client
               : nullptr;
  };
  ASSERT_TRUE(base::test::RunUntil([&] { return field() != nullptr; }));

  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto press = [&](unsigned short code, unichar character,
                         NSEventModifierFlags flags) {
    NSString* characters = [NSString stringWithCharacters:&character length:1];
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent keyEventWithType:type
                                         location:NSZeroPoint
                                    modifierFlags:flags
                                        timestamp:NSProcessInfo.processInfo.systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                       characters:characters
                      charactersIgnoringModifiers:characters
                                        isARepeat:NO
                                          keyCode:code]];
    }
  };
  const auto backspace = [&](NSEventModifierFlags flags) {
    press(kVK_Delete, NSDeleteCharacter, flags);
  };
  const auto left = [&](NSEventModifierFlags flags) {
    press(kVK_LeftArrow, NSLeftArrowFunctionKey,
          flags | NSEventModifierFlagFunction | NSEventModifierFlagNumericPad);
  };
  const auto text = [&]() -> std::string {
    if (!field()) {
      return "(no field)";
    }
    gfx::Range whole;
    std::u16string text;
    EXPECT_TRUE(field()->GetTextRange(&whole));
    EXPECT_TRUE(whole.is_empty() || field()->GetTextFromRange(whole, &text));
    return base::UTF16ToUTF8(text);
  };
  const auto selection = [&] {
    gfx::Range range;
    EXPECT_TRUE(field()->GetEditableSelectionRange(&range));
    return std::pair(range.GetMin(), range.GetMax());
  };
  const auto fill = [&] {
    gfx::Range whole;
    EXPECT_TRUE(field()->GetTextRange(&whole));
    field()->SetEditableSelectionRange(whole);
    field()->InsertText(
        u"one two three",
        ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
    EXPECT_EQ(text(), "one two three");
  };
  constexpr auto kCommand = NSEventModifierFlagCommand;
  constexpr auto kOption = NSEventModifierFlagOption;
  constexpr auto kShift = NSEventModifierFlagShift;

  fill();
  backspace(kCommand);
  EXPECT_EQ(text(), "");
  fill();
  backspace(kOption);
  EXPECT_EQ(text(), "one two ");
  fill();
  left(kOption);
  EXPECT_EQ(selection(), std::pair(size_t{8}, size_t{8}));
  backspace(kCommand);
  EXPECT_EQ(text(), "three");
  fill();
  left(kOption | kShift);
  EXPECT_EQ(selection(), std::pair(size_t{8}, size_t{13}));
  left(kCommand | kShift);
  EXPECT_EQ(selection(), std::pair(size_t{0}, size_t{13}));
  fill();
  press(kVK_ANSI_A, 'a', NSEventModifierFlagControl);
  EXPECT_EQ(selection(), std::pair(size_t{0}, size_t{0}));
  press(kVK_ANSI_K, 'k', NSEventModifierFlagControl);
  EXPECT_EQ(text(), "");

  // A period ends a word.
  field()->InsertText(
      u"www.example.com",
      ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
  backspace(kOption);
  EXPECT_EQ(text(), "www.example.");
  left(kOption);
  EXPECT_EQ(selection(), std::pair(size_t{4}, size_t{4}));
  press(kVK_ANSI_K, 'k', NSEventModifierFlagControl);
  EXPECT_EQ(text(), "www.");

  // The Edit menu's commands, which Cmd-A and Cmd-Z also are.
  const auto edit = [&](SEL action) {
    NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:@""
                                                  action:action
                                           keyEquivalent:@""];
    id responder = window.firstResponder;
    EXPECT_TRUE([responder validateUserInterfaceItem:item]);
    [responder doCommandBySelector:action];
  };
  fill();
  edit(@selector(selectAll:));
  EXPECT_EQ(selection(), std::pair(size_t{0}, size_t{13}));
  backspace(0);
  EXPECT_EQ(text(), "");
  edit(@selector(undo:));
  EXPECT_EQ(text(), "one two three");

  // A command counts for one key only.
  press(kVK_ANSI_X, 'x', 0);
  EXPECT_EQ(text(), "x");

  // Cmd-Z and Cmd-Shift-Z as they are pressed, through the menu bar.
  const auto chord = [&](NSEventModifierFlags flags) {
    NSEvent* event =
        [NSEvent keyEventWithType:NSEventTypeKeyDown
                               location:NSZeroPoint
                          modifierFlags:flags
                              timestamp:NSProcessInfo.processInfo.systemUptime
                           windowNumber:window.windowNumber
                                context:nil
                             characters:flags & kShift ? @"Z" : @"z"
            charactersIgnoringModifiers:flags & kShift ? @"Z" : @"z"
                              isARepeat:NO
                                keyCode:kVK_ANSI_Z];
    if (![window performKeyEquivalent:event] &&
        ![NSApp.mainMenu performKeyEquivalent:event]) {
      [window sendEvent:event];
    }
  };
  [window makeKeyWindow];
  ASSERT_TRUE(
      base::test::RunUntil([&] { return view_->GetWidget()->IsActive(); }));
  fill();
  chord(kCommand);
  ASSERT_TRUE(base::test::RunUntil([&] { return text() == "x"; })) << text();
  chord(kCommand | kShift);
  ASSERT_TRUE(base::test::RunUntil([&] { return text() == "one two three"; }))
      << text();

  // Right at the end takes over the address of the highlighted row, here an
  // open tab, and Cmd-Z gives back what was typed.
  field()->SetEditableSelectionRange(gfx::Range(0, text().size()));
  field()->InsertText(
      u"zebra",
      ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
  // The tab's name reaches the chrome once its page has loaded.
  EXPECT_TRUE(base::test::RunUntil([&] {
    press(kVK_RightArrow, NSRightArrowFunctionKey,
          NSEventModifierFlagFunction | NSEventModifierFlagNumericPad);
    return text() != "zebra";
  }));
  ASSERT_TRUE(text().starts_with("data:text/html,")) << text();
  chord(kCommand);
  EXPECT_TRUE(base::test::RunUntil([&] { return text() == "zebra"; }))
      << text();
}

// The window bar's page fact is the displayed page's visible URL together with
// the security_state::SecurityLevel Chromium reports for that same entry,
// pushed in one call. GPUI owns the marker; these tests pin the fact it is
// projected from.
class TangentPageSecurityBrowserTest : public TangentWorkspacePresentationTest {
protected:
  struct PagePush {
    std::string url;
    uint8_t level = 0;
  };

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
    embedded_https_test_server().SetSSLConfig(
        net::EmbeddedTestServer::CERT_TEST_NAMES);
    ASSERT_TRUE(embedded_https_test_server().Start());
    expired_server_.SetSSLConfig(net::EmbeddedTestServer::CERT_EXPIRED);
    expired_server_.AddDefaultHandlers(GetChromeTestDataDir());
    ASSERT_TRUE(expired_server_.Start());
    SetPagePushCallbackForTesting(base::BindRepeating(
        [](TangentPageSecurityBrowserTest *test, uintptr_t,
           const std::string &url, uint8_t level) {
          test->pushes_.push_back({url, level});
        },
        base::Unretained(this)));
  }

  void TearDownOnMainThread() override {
    SetPagePushCallbackForTesting({});
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // Shows one fresh tab in a fresh space and returns its contents.
  content::WebContents *DisplayFreshTab() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser *space_host = AddBoundSpace(space_id);
    EXPECT_NE(space_host, nullptr);
    if (!space_host) {
      return nullptr;
    }
    SelectSpace(space_id);
    SelectTab(AddTab(space_host, /*foreground=*/true));
    base::RunLoop().RunUntilIdle();
    return service_->DisplayedContents(view_->viewport_id());
  }

  // Waits for the bar to be told `url` at `level`. A push that names the URL
  // at another level (a navigation's pending entry has none yet) is not the
  // answer; one that never arrives fails with the last push seen.
  void ExpectPagePush(const GURL &url, security_state::SecurityLevel level) {
    const std::string spec = url.spec();
    const bool arrived = base::test::RunUntil([&] {
      return !pushes_.empty() && pushes_.back().url == spec &&
             pushes_.back().level == static_cast<uint8_t>(level);
    });
    EXPECT_TRUE(arrived)
        << "expected " << spec << " at level " << level << ", last push: "
        << (pushes_.empty() ? std::string("none")
                            : pushes_.back().url + " at level " +
                                  base::NumberToString(pushes_.back().level));
  }

  net::EmbeddedTestServer expired_server_{net::EmbeddedTestServer::TYPE_HTTPS};
  std::vector<PagePush> pushes_;
};

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       HttpAndHttpsReachTheBarAsDifferentFacts) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);

  const GURL http = embedded_test_server()->GetURL("example.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, http));
  ExpectPagePush(http, security_state::WARNING);

  const GURL https =
      embedded_https_test_server().GetURL("a.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, https));
  ExpectPagePush(https, security_state::SECURE);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       ACertificateErrorReachesTheBarAsDangerous) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL expired = expired_server_.GetURL("a.test", "/title1.html");
  // The interstitial commits as an error page, so the navigation "fails".
  std::ignore = content::NavigateToURL(displayed, expired);
  ExpectPagePush(expired, security_state::DANGEROUS);
}

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       FilesAndAboutBlankReachTheBarAsNeutral) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL file = chrome_test_utils::GetTestUrl(
      base::FilePath(), base::FilePath(FILE_PATH_LITERAL("title1.html")));
  ASSERT_TRUE(file.SchemeIsFile());
  ASSERT_TRUE(content::NavigateToURL(displayed, file));
  ExpectPagePush(file, security_state::NONE);

  ASSERT_TRUE(content::NavigateToURL(displayed, GURL(url::kAboutBlankURL)));
  ExpectPagePush(GURL(url::kAboutBlankURL), security_state::NONE);
}

// The level can change with no navigation at all; content reports that only
// to observers of the one WebContents. Without the window page's observer
// the bar keeps the lock it showed before the change.
IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       ALevelChangeWithoutNavigationReachesTheBar) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL https =
      embedded_https_test_server().GetURL("a.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, https));
  ExpectPagePush(https, security_state::SECURE);

  chrome_security_state::ScopedMaliciousContentStatusForTesting malware(
      security_state::MALICIOUS_CONTENT_STATUS_MALWARE);
  displayed->DidChangeVisibleSecurityState();
  ExpectPagePush(https, security_state::DANGEROUS);
}

// One command table (Rust, tangent-ui/src/commands.rs) is what the menu bar
// shows, what keys resolve to and what runs. These tests read the real main
// menu and Chromium's own key lookup, and execute through Chromium's command
// funnel, so they hold the installed result, not the table.
class TangentCommandTableBrowserTest : public TangentWorkspacePresentationTest {
protected:
  struct Run {
    int command = 0;
    bool claimed = false;
  };
  // A Browser a command entered Chromium's command funnel with.
  struct Entry {
    raw_ptr<Browser> browser;
    int command = 0;
  };

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    SetRunCommandCallbackForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, uintptr_t, int command,
           bool claimed) { test->runs_.push_back({command, claimed}); },
        base::Unretained(this)));
    SetBrowserCommandEntryObserverForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, Browser *browser,
           int command) { test->entries_.push_back({browser, command}); },
        base::Unretained(this)));
    TangentBrowserView::SetGpuiEventObserverForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, std::string_view type) {
          test->events_.emplace_back(type);
        },
        base::Unretained(this)));
  }

  void TearDownOnMainThread() override {
    SetRunCommandCallbackForTesting({});
    SetBrowserCommandEntryObserverForTesting({});
    TangentBrowserView::SetGpuiEventObserverForTesting({});
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // The Browser `command` first entered the funnel with since `entries_` was
  // last cleared.
  Browser *FirstEntry(int command) const {
    for (const Entry &entry : entries_) {
      if (entry.command == command) {
        return entry.browser;
      }
    }
    return nullptr;
  }

  bool SawEvent(std::string_view type) const {
    return std::ranges::find(events_, type) != events_.end();
  }

  static NSMenuItem *ItemWithTag(NSMenu *menu, NSInteger tag) {
    for (NSMenuItem *item in menu.itemArray) {
      if (item.hasSubmenu) {
        if (NSMenuItem *found = ItemWithTag(item.submenu, tag)) {
          return found;
        }
      } else if (item.tag == tag) {
        return item;
      }
    }
    return nil;
  }

  // Every main-menu item carrying this key equivalent.
  static void ItemsWithKey(NSMenu *menu, NSString *key,
                           NSEventModifierFlags mask,
                           std::vector<NSMenuItem *> *out) {
    for (NSMenuItem *item in menu.itemArray) {
      if (item.hasSubmenu) {
        ItemsWithKey(item.submenu, key, mask, out);
      } else if ([item.keyEquivalent isEqualToString:key] &&
                 item.keyEquivalentModifierMask == mask) {
        out->push_back(item);
      }
    }
  }

  static int CommandForKey(unsigned short key_code, unichar character,
                           NSEventModifierFlags modifiers) {
    return CommandForKeyEvent(cocoa_test_event_utils::KeyEventWithKeyCode(
                                  key_code, character, NSEventTypeKeyDown,
                                  modifiers))
        .chrome_command;
  }

  // Runs `command` through Chromium's funnel and returns what the command
  // table answered for it.
  std::optional<Run> Execute(int command) {
    runs_.clear();
    chrome::ExecuteCommand(browser(), command);
    for (const Run &run : runs_) {
      if (run.command == command) {
        return run;
      }
    }
    return std::nullopt;
  }

  static size_t TabsShowing(std::string_view url_prefix) {
    size_t count = 0;
    ForEachCurrentBrowserWindowInterfaceOrderedByActivation(
        [&](BrowserWindowInterface *window) {
          TabStripModel *strip = window->GetTabStripModel();
          for (int i = 0; strip && i < strip->count(); ++i) {
            if (strip->GetWebContentsAt(i)->GetVisibleURL().spec().starts_with(
                    url_prefix)) {
              ++count;
            }
          }
          return true;
        });
    return count;
  }

  std::vector<Run> runs_;
  std::vector<Entry> entries_;
  std::vector<std::string> events_;
};

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CmdSIsTheSidebarInTheMenuBarAndSavePageGivesItUp) {
  NSMenu *main_menu = NSApp.mainMenu;
  ASSERT_NE(main_menu, nil);
  std::vector<NSMenuItem *> cmd_s;
  ItemsWithKey(main_menu, @"s", NSEventModifierFlagCommand, &cmd_s);
  ASSERT_EQ(cmd_s.size(), 1u) << "Cmd+S must belong to exactly one item";
  EXPECT_EQ(cmd_s[0].tag, TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR);
  EXPECT_NSEQ(cmd_s[0].title, @"Toggle Sidebar");
  EXPECT_FALSE(cmd_s[0].hidden);

  // Save Page As is Chromium's real save again, with no Cmd+S on it.
  NSMenuItem *save_page = ItemWithTag(main_menu, IDC_SAVE_PAGE);
  ASSERT_NE(save_page, nil);
  EXPECT_NSEQ(save_page.keyEquivalent, @"");

  // Downloads has an item of Tangent's own; History keeps Chromium's.
  NSMenuItem *downloads =
      ItemWithTag(main_menu, TANGENT_COMMAND_TANGENT_DOWNLOADS);
  ASSERT_NE(downloads, nil);
  EXPECT_NSEQ(downloads.title, @"Downloads");
  NSMenuItem *history = ItemWithTag(main_menu, IDC_SHOW_HISTORY);
  ASSERT_NE(history, nil);
  EXPECT_NSEQ(history.title, @"Show History");
  EXPECT_NSEQ(history.keyEquivalent, @"y");

  // Ctrl+1..9 are keyboard-only items.
  for (int n = 0; n <= 8; ++n) {
    NSMenuItem *space =
        ItemWithTag(main_menu, TANGENT_COMMAND_TANGENT_SELECT_SPACE_0 + n);
    ASSERT_NE(space, nil) << "Ctrl+" << n + 1;
    EXPECT_TRUE(space.hidden);
    EXPECT_EQ(space.keyEquivalentModifierMask, NSEventModifierFlagControl);
  }
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       KeysResolveToTheTablesCommands) {
  EXPECT_EQ(CommandForKey(kVK_ANSI_D, 'D',
                          NSEventModifierFlagCommand | NSEventModifierFlagShift),
            TANGENT_COMMAND_TANGENT_TOGGLE_URL_BAR);
  EXPECT_EQ(CommandForKey(kVK_ANSI_C, 'C',
                          NSEventModifierFlagCommand | NSEventModifierFlagShift),
            IDC_COPY_URL);
  EXPECT_EQ(CommandForKey(kVK_ANSI_S, 's', NSEventModifierFlagCommand),
            TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR);
  EXPECT_EQ(CommandForKey(kVK_ANSI_Y, 'y', NSEventModifierFlagCommand),
            IDC_SHOW_HISTORY);
  EXPECT_EQ(CommandForKey(kVK_ANSI_J, 'J',
                          NSEventModifierFlagCommand | NSEventModifierFlagShift),
            TANGENT_COMMAND_TANGENT_DOWNLOADS);
  EXPECT_EQ(CommandForKey(kVK_ANSI_1, '1', NSEventModifierFlagControl),
            TANGENT_COMMAND_TANGENT_SELECT_SPACE_0);
  EXPECT_EQ(CommandForKey(kVK_ANSI_9, '9', NSEventModifierFlagControl),
            TANGENT_COMMAND_TANGENT_SELECT_LAST_SPACE);
  EXPECT_EQ(CommandForKey(kVK_Tab, '\t', NSEventModifierFlagControl),
            IDC_CYCLE_TO_NEXT_TAB);
  // Chromium's tab keys are untouched: Cmd+1 is still the first tab.
  EXPECT_EQ(CommandForKey(kVK_ANSI_1, '1', NSEventModifierFlagCommand),
            IDC_SELECT_TAB_0);
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       HistoryAndDownloadsOpenTangentsSurfacesNotStockPages) {
  const size_t history_before = TabsShowing("chrome://history");
  const size_t downloads_before = TabsShowing("chrome://downloads");
  // Each surface announces itself as it opens: the History tab asks for
  // its first page of results, the Library for its downloads.
  for (const auto &[command, opened] :
       {std::pair{IDC_SHOW_HISTORY, events::kHistoryQuery},
        std::pair{TANGENT_COMMAND_TANGENT_DOWNLOADS, events::kDownloadsOpened},
        std::pair{IDC_SHOW_DOWNLOADS, events::kDownloadsOpened}}) {
    events_.clear();
    std::optional<Run> run = Execute(command);
    ASSERT_TRUE(run) << command << " never reached the command table";
    EXPECT_TRUE(run->claimed) << command;
    EXPECT_TRUE(base::test::RunUntil([&] { return SawEvent(opened); }))
        << command << " did not open its surface (" << opened << ")";
  }
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(TabsShowing("chrome://history"), history_before);
  EXPECT_EQ(TabsShowing("chrome://downloads"), downloads_before);

  // Save Page As is not the table's; Chromium keeps it.
  std::optional<Run> save = Execute(IDC_SAVE_PAGE);
  ASSERT_TRUE(save);
  EXPECT_FALSE(save->claimed);
}

// Review of aef975a: palette and general-menu commands entered Chromium at the
// displayed page's host while keys entered at the window's Browser, so the
// two could disagree (before a presentation commits the palette's owner is
// null, and its New Window did nothing while Cmd+N worked).
IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       PaletteChromiumCommandsEnterTheFunnelWhereKeysDo) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  AddTab(host, /*foreground=*/true);
  base::RunLoop().RunUntilIdle();

  entries_.clear();
  chrome::ExecuteCommand(browser(), IDC_ZOOM_NORMAL);
  Browser *key_entry = FirstEntry(IDC_ZOOM_NORMAL);
  ASSERT_EQ(key_entry, BrowserForInterface(browser()));

  entries_.clear();
  base::DictValue palette;
  palette.Set("type", "browser_command");
  palette.Set("command", IDC_ZOOM_NORMAL);
  view_->OnGpuiEvent(EventJson(std::move(palette)));
  EXPECT_EQ(FirstEntry(IDC_ZOOM_NORMAL), key_entry)
      << "the palette entered at the space host, not where a key enters";
}

// Review of aef975a: Tangent's ids were supported and enabled in every
// Browser, so in a popup or an undocked DevTools window Cmd+S, Cmd+Shift+J
// and Ctrl+1 showed enabled and did nothing.
IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       TangentCommandsAreDisabledWhereNoTangentChromeRunsThem) {
  Browser *popup =
      BrowserForInterface(CreateBrowserForPopup(browser()->GetProfile()));
  ASSERT_NE(popup, nullptr);
  for (int command :
       {TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR,
        TANGENT_COMMAND_TANGENT_DOWNLOADS,
        TANGENT_COMMAND_TANGENT_SELECT_SPACE_0}) {
    EXPECT_TRUE(chrome::SupportsCommand(browser(), command)) << command;
    EXPECT_TRUE(chrome::IsCommandEnabled(browser(), command)) << command;
    EXPECT_FALSE(chrome::SupportsCommand(popup, command)) << command;
    EXPECT_FALSE(chrome::IsCommandEnabled(popup, command)) << command;
  }
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CtrlNineSwitchesToTheLastSpaceInRailOrder) {
  const std::string first = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string last = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(first), nullptr);
  ASSERT_NE(AddBoundSpace(last), nullptr);
  SelectSpace(first);
  base::RunLoop().RunUntilIdle();

  std::optional<Run> run = Execute(TANGENT_COMMAND_TANGENT_SELECT_LAST_SPACE);
  ASSERT_TRUE(run);
  EXPECT_TRUE(run->claimed);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->CommittedSpaceId(view_->viewport_id()) == last;
  })) << "committed: " << service_->CommittedSpaceId(view_->viewport_id());
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CtrlTabSelectsTheNextTabTheSidebarShows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectTab(first);
  base::RunLoop().RunUntilIdle();

  std::optional<Run> run = Execute(IDC_CYCLE_TO_NEXT_TAB);
  ASSERT_TRUE(run);
  EXPECT_TRUE(run->claimed);
  content::WebContents *expected = nullptr;
  for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
    content::WebContents *contents = host->tab_strip_model()->GetWebContentsAt(i);
    if (TangentTabId::GetOrCreate(contents).AsLowercaseString() == second) {
      expected = contents;
    }
  }
  ASSERT_NE(expected, nullptr);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == expected;
  }));
}


// Opens that name no window (docs/tab-model.md). Stock code opens pages for a
// profile without naming a window: an extension's options page, a page its
// background opens, the Web Store's report page. Stock lands such an open in
// the viewport shell (which holds no tab) or in a hidden space host (never
// shown). Every one goes through RouteWindowlessOpen.

// A profile a window shows: the open lands in that window's space host, in
// the background, and the window then displays it. The shell holds nothing
// and no window appears. An open naming the shell itself goes the same way.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenLandsInTheShownSpaceAndIsDisplayed) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const size_t windows = GetAllBrowserWindowInterfaces().size();
  // The harness's launch tab; an open must never add to it.
  const int shell_tabs = browser()->tab_strip_model()->count();

  for (BrowserWindowInterface *named :
       {static_cast<BrowserWindowInterface *>(nullptr), browser()}) {
    const int host_tabs = host->tab_strip_model()->count();
    NavigateParams params(browser()->GetProfile(),
                          GURL("about:blank#windowless"),
                          ui::PAGE_TRANSITION_LINK);
    params.browser = named;
    params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
    params.window_action = NavigateParams::WindowAction::kShowWindow;
    Navigate(&params);

    content::WebContents *opened = params.navigated_or_inserted_contents;
    ASSERT_NE(opened, nullptr) << (named ? "named shell" : "no window");
    EXPECT_EQ(params.browser.get(), host);
    EXPECT_EQ(host->tab_strip_model()->count(), host_tabs + 1);
    EXPECT_NE(host->tab_strip_model()->GetIndexOfWebContents(opened),
              TabStripModel::kNoTab);
    EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
    EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
    EXPECT_TRUE(base::test::RunUntil([&] {
      return service_->DisplayedContents(view_->viewport_id()) == opened;
    }));
  }
  ExpectSystemInvariants();
}

// Two windows show the profile: the open lands in the space of the one
// active most recently, and follows focus when it moves.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenLandsInTheMostRecentlyActiveWindow) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpace(first_space);
  Browser *second_host = AddBoundSpace(second_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);
  SelectSpace(first_space);
  TangentBrowserView *second_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), second_space,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  // The harness's launch tabs; an open must never add to them.
  BrowserWindowInterface *second_shell = second_view->browser();
  const int shell_tabs = browser()->tab_strip_model()->count();
  const int second_shell_tabs = second_shell->GetTabStripModel()->count();

  const auto focus = [&](const std::string &viewport_id) {
    base::test::TestFuture<Status> focused;
    service_->SetFocusedViewport(viewport_id, focused.GetCallback());
    EXPECT_EQ(focused.Get(), Status::kOk);
    base::test::TestFuture<Status> cleared;
    service_->ClearFocusedViewport(viewport_id, cleared.GetCallback());
    EXPECT_EQ(cleared.Get(), Status::kOk);
  };
  const auto open = [&](const GURL &url) -> content::WebContents * {
    NavigateParams params(browser()->GetProfile(), url,
                          ui::PAGE_TRANSITION_LINK);
    params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
    Navigate(&params);
    return params.navigated_or_inserted_contents;
  };

  focus(view_->viewport_id());
  focus(second_view->viewport_id());
  content::WebContents *to_second = open(GURL("about:blank#second"));
  ASSERT_NE(to_second, nullptr);
  EXPECT_NE(second_host->tab_strip_model()->GetIndexOfWebContents(to_second),
            TabStripModel::kNoTab);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(second_view->viewport_id()) ==
           to_second;
  }));

  focus(view_->viewport_id());
  content::WebContents *to_first = open(GURL("about:blank#first"));
  ASSERT_NE(to_first, nullptr);
  EXPECT_NE(first_host->tab_strip_model()->GetIndexOfWebContents(to_first),
            TabStripModel::kNoTab);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == to_first;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(second_shell->GetTabStripModel()->count(), second_shell_tabs);
  ExpectSystemInvariants();
}

// A link opened from another app (Tangent as the default browser) is a
// windowless open: it lands in the space the window shows, never in the
// shell, and no window is created.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       LinkFromAnotherAppLandsInTheShownSpace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const size_t windows = GetAllBrowserWindowInterfaces().size();
  const int shell_tabs = browser()->tab_strip_model()->count();
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");

  [AppController.sharedController application:NSApp
                                     openURLs:@[ net::NSURLWithGURL(url) ]];
  content::WebContents *opened = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
      content::WebContents *contents =
          host->tab_strip_model()->GetWebContentsAt(i);
      if (contents->GetVisibleURL() == url) {
        opened = contents;
      }
    }
    return opened != nullptr;
  }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
  ExpectSystemInvariants();
}

// The shown space has no host yet: it is prepared, then the open lands
// there and is displayed, still without touching the shell.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenPreparesTheShownSpacesHost) {
  const std::string hostless_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::CreateSpaceOutcome> created;
  service_->CreateSpaceForViewport(
      view_->viewport_id(), /*generation=*/77, hostless_space, profile_key_,
      "Hostless", "phosphor:circle", /*theme_colors=*/{"#334455"},
      /*theme_grain=*/0.0, /*theme_appearance=*/0,
      /*theme_translucency=*/0.0, created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::CreateSpaceOutcome::kCommitted);
  ASSERT_FALSE(service_->FindSpace(hostless_space)->host);
  // Preparing the host adds a hidden Browser, never a window.
  const auto windows_shown = [] {
    return std::ranges::count_if(
        GetAllBrowserWindowInterfaces(),
        [](BrowserWindowInterface *b) { return !IsInternalBrowser(b); });
  };
  const auto windows = windows_shown();
  const int shell_tabs = browser()->tab_strip_model()->count();

  const GURL url("about:blank#windowless-hostless");
  NavigateParams params(browser()->GetProfile(), url,
                        ui::PAGE_TRANSITION_LINK);
  params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);

  Browser *host = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    host = service_->SpaceHostBrowser(hostless_space);
    return host && host->tab_strip_model()->count() == 1;
  }));
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(0);
  EXPECT_EQ(opened->GetVisibleURL(), url);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(windows_shown(), windows);
  ExpectSystemInvariants();
}

// Production registers every window as a viewport during its bring-up,
// which browser tests skip; this registers each window a test opens, as it
// is created, so the gateway sees the window it opened.
class ViewportRegistrar : public BrowserCollectionObserver {
public:
  ViewportRegistrar() {
    observation_.Observe(GlobalBrowserCollection::GetInstance());
  }

  void OnBrowserCreated(BrowserWindowInterface *browser) override {
    if (IsInternalBrowser(browser)) {
      return;
    }
    auto *view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(BrowserForInterface(browser)));
    if (view && view->viewport_id().empty()) {
      view->InitializeWorkspaceViewportForTesting();
    }
  }

private:
  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      observation_{this};
};

// The viewport other than `except` that shows `space_id`, or "".
std::string OtherViewportShowing(const std::string &space_id,
                                 const std::string &except) {
  for (const DisplayContext &context :
       DisplayContextRegistry::GetInstance()->All()) {
    if (context.viewport_id != except && context.space_id == space_id) {
      return context.viewport_id;
    }
  }
  return std::string();
}

// The tab of `host` showing `url`, or null.
content::WebContents *TabShowing(Browser *host, const GURL &url) {
  for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
    content::WebContents *contents =
        host->tab_strip_model()->GetWebContentsAt(i);
    if (contents->GetVisibleURL() == url) {
      return contents;
    }
  }
  return nullptr;
}

class TangentExternalLinkTest : public TangentWorkspacePresentationTest {
 protected:
  void CheckDestination(Profile* recent_profile) {
    ASSERT_TRUE(recent_profile);
    ASSERT_TRUE(embedded_test_server()->Start());
    const GURL url = embedded_test_server()->GetURL("/title1.html");
    const auto older_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    const auto recent_space =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* older = AddBoundSpace(older_space);
    auto* recent = AddBoundSpaceForProfile(recent_space, recent_profile);
    ASSERT_TRUE(older);
    ASSERT_TRUE(recent);
    const auto original = AddTab(older, true);
    SelectSpace(older_space);
    SelectTab(original);
    auto* other_page = service_->DisplayedContents(view_->viewport_id());
    ASSERT_TRUE(other_page);
    auto* second = AddViewport();
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(second->viewport_id(), recent_space,
                          selected.GetCallback());
    ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

    // The other app now has focus. Both shells belong to the older profile,
    // which AppController remembers even when the recent space has changed.
    for (auto* window : {view_.get(), second}) {
      base::test::TestFuture<Status> focused;
      service_->SetFocusedViewport(window->viewport_id(),
                                   focused.GetCallback());
      ASSERT_EQ(focused.Get(), Status::kOk);
      base::test::TestFuture<Status> cleared;
      service_->ClearFocusedViewport(window->viewport_id(),
                                     cleared.GetCallback());
      ASSERT_EQ(cleared.Get(), Status::kOk);
    }
    [AppController.sharedController
        setLastProfileForTesting:browser()->GetProfile()];
    ASSERT_EQ(AppController.sharedController.lastProfileIfLoaded,
              older->GetProfile());
    ASSERT_EQ(DisplayContextRegistry::GetInstance()
                  ->AllByFocusRecency()
                  .front()
                  .viewport_id,
              second->viewport_id());
    const auto windows = GetAllBrowserWindowInterfaces().size();
    const int older_tabs = older->tab_strip_model()->count();
    const int recent_tabs = recent->tab_strip_model()->count();
    const int first_shell = browser()->tab_strip_model()->count();
    const int second_shell = second->browser()->GetTabStripModel()->count();

    [AppController.sharedController application:NSApp
                                       openURLs:@[ net::NSURLWithGURL(url) ]];
    ASSERT_TRUE(base::test::RunUntil([&] {
      for (auto* window : {view_.get(), second}) {
        auto* page = service_->DisplayedContents(window->viewport_id());
        if (page && page->GetVisibleURL() == url) {
          return true;
        }
      }
      return GetAllBrowserWindowInterfaces().size() > windows;
    }));
    EXPECT_EQ(older->tab_strip_model()->count(), older_tabs);
    EXPECT_EQ(recent->tab_strip_model()->count(), recent_tabs + 1);
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), other_page);
    EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), older_space);
    EXPECT_EQ(service_->CommittedSpaceId(second->viewport_id()), recent_space);
    EXPECT_EQ(browser()->tab_strip_model()->count(), first_shell);
    EXPECT_EQ(second->browser()->GetTabStripModel()->count(), second_shell);
    EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
    auto* opened = TabShowing(recent, url);
    ASSERT_TRUE(opened);
    EXPECT_EQ(service_->DisplayedContents(second->viewport_id()), opened);
    ExpectSystemInvariants();
  }
};

IN_PROC_BROWSER_TEST_F(TangentExternalLinkTest, RecentSpaceAcrossProfiles) {
  CheckDestination(CreateProfile(u"Recent window"));
}

IN_PROC_BROWSER_TEST_F(TangentExternalLinkTest, RecentSpaceWithinProfile) {
  CheckDestination(browser()->GetProfile());
}

// A profile no window shows: a new window opens on the profile's last-used
// space, not its first, and displays the open. The space's host outlives the
// windows that showed it, so the tab is in it when Navigate() returns, as CDP
// Target.createTarget needs. The window the user is in keeps its space, and no
// shell or other space's host gains a tab.
IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    WindowlessOpenForAnUnshownProfileOpensAWindowOnItsLastUsedSpace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  Profile *unshown = CreateProfile(u"Windowless Unshown");
  ASSERT_NE(unshown, nullptr);
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string last_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpaceForProfile(first_space, unshown);
  Browser *last_host = AddBoundSpaceForProfile(last_space, unshown);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(last_host, nullptr);
  // The window shows the profile's second space, then moves on.
  SelectSpace(last_space);
  SelectSpace(space_id);
  const int first_tabs = first_host->tab_strip_model()->count();
  const int host_tabs = host->tab_strip_model()->count();
  const int shell_tabs = browser()->tab_strip_model()->count();
  ViewportRegistrar registrar;

  const GURL url("about:blank#unshown");
  NavigateParams params(unshown, url, ui::PAGE_TRANSITION_LINK);
  params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);
  content::WebContents *opened = params.navigated_or_inserted_contents;
  ASSERT_NE(opened, nullptr);
  EXPECT_EQ(TabShowing(last_host, url), opened);

  std::string opened_viewport;
  ASSERT_TRUE(base::test::RunUntil([&] {
    opened_viewport = OtherViewportShowing(last_space, view_->viewport_id());
    return !opened_viewport.empty();
  }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(opened_viewport) == opened;
  }));
  Browser *opened_shell =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(
          opened_viewport);
  ASSERT_NE(opened_shell, nullptr);
  EXPECT_EQ(opened_shell->tab_strip_model()->count(), 0);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), space_id);
  EXPECT_EQ(first_host->tab_strip_model()->count(), first_tabs);
  EXPECT_EQ(host->tab_strip_model()->count(), host_tabs);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  ExpectSystemInvariants();
}

// An unshown last profile creates no new window here. Even with a more recent
// private window, the regular window takes the entire batch.
IN_PROC_BROWSER_TEST_F(TangentExternalLinkTest, BatchSkipsIncognito) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* unused = AddBoundSpace(space);
  ASSERT_TRUE(unused);
  auto* other = CreateProfile(u"Link Other");
  ASSERT_TRUE(other);
  const auto shown = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpaceForProfile(shown, other);
  ASSERT_TRUE(host);
  SelectSpace(space);
  SelectSpace(shown);
  auto* private_window =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_TRUE(private_window);
  auto* incognito = TangentBrowserView::ForBrowser(private_window);
  ASSERT_TRUE(incognito);
  incognito->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  ASSERT_FALSE(service_->CommittedSpaceId(incognito->viewport_id()).empty());
  for (auto* window : {view_.get(), incognito}) {
    base::test::TestFuture<Status> focused;
    service_->SetFocusedViewport(window->viewport_id(), focused.GetCallback());
    ASSERT_EQ(focused.Get(), Status::kOk);
  }
  [AppController.sharedController
      setLastProfileForTesting:browser()->GetProfile()];
  const auto windows = GetAllBrowserWindowInterfaces().size();
  const int shell_tabs = browser()->tab_strip_model()->count();
  const int unused_tabs = unused->tab_strip_model()->count();
  const int private_tabs = private_window->tab_strip_model()->count();
  auto* private_page = service_->DisplayedContents(incognito->viewport_id());
  const int before = host->tab_strip_model()->count();
  const GURL first = embedded_test_server()->GetURL("/title1.html");
  const GURL second = embedded_test_server()->GetURL("/title2.html");
  [AppController.sharedController
      application:NSApp
         openURLs:@[
           net::NSURLWithGURL(first), net::NSURLWithGURL(second),
           [NSURL URLWithString:@"unhandled-test://skip"]
         ]];
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* last = TabShowing(host, second);
    return last && service_->DisplayedContents(view_->viewport_id()) == last;
  }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), shown);
  ASSERT_EQ(host->tab_strip_model()->count(), before + 2);
  EXPECT_EQ(host->tab_strip_model()->GetWebContentsAt(before)->GetVisibleURL(),
            first);
  EXPECT_EQ(
      host->tab_strip_model()->GetWebContentsAt(before + 1)->GetVisibleURL(),
      second);
  EXPECT_EQ(unused->tab_strip_model()->count(), unused_tabs);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(private_window->tab_strip_model()->count(), private_tabs);
  EXPECT_EQ(service_->DisplayedContents(incognito->viewport_id()),
            private_page);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
  ExpectSystemInvariants();
}

// Keep the process alive with only a private window. The last regular
// commitment still supplies the fallback space for one new regular window.
IN_PROC_BROWSER_TEST_F(TangentExternalLinkTest, BatchWithoutRegularWindow) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  SelectSpace(space);
  auto* original = browser();
  auto* incognito = CreateIncognitoBrowser(original->GetProfile());
  ASSERT_TRUE(incognito);
  auto* private_view = TangentBrowserView::ForBrowser(incognito);
  ASSERT_TRUE(private_view);
  private_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  SetBrowser(incognito);
  view_ = nullptr;
  CloseBrowserSynchronously(original);
  ASSERT_EQ(service_->LastUsedSpaceId(profile_key_), space);
  [AppController.sharedController
      setLastProfileForTesting:incognito->GetProfile()];
  const auto windows_shown = [] {
    return std::ranges::count_if(
        GetAllBrowserWindowInterfaces(),
        [](BrowserWindowInterface* b) { return !IsInternalBrowser(b); });
  };
  ASSERT_EQ(windows_shown(), 1);
  const int private_tabs = incognito->GetTabStripModel()->count();
  const int before = host->tab_strip_model()->count();
  ViewportRegistrar registrar;
  const GURL first = embedded_test_server()->GetURL("/title1.html");
  const GURL last = embedded_test_server()->GetURL("/title2.html");
  [AppController.sharedController
      application:NSApp
         openURLs:@[ net::NSURLWithGURL(first), net::NSURLWithGURL(last) ]];
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* opened = TabShowing(host, last);
    const auto id = OtherViewportShowing(space, private_view->viewport_id());
    return opened && !id.empty() && service_->DisplayedContents(id) == opened;
  }));
  EXPECT_TRUE(TabShowing(host, first));
  EXPECT_EQ(host->tab_strip_model()->count(), before + 2);
  EXPECT_EQ(incognito->GetTabStripModel()->count(), private_tabs);
  EXPECT_EQ(windows_shown(), 2);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentExternalLinkTest, LinkSurvivesAttachedSheet) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  SelectSpace(space);
  const auto windows = GetAllBrowserWindowInterfaces().size();
  const int before = host->tab_strip_model()->count();
  const int shell_tabs = browser()->tab_strip_model()->count();
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSAlert* alert = [[NSAlert alloc] init];
  [alert beginSheetModalForWindow:window completionHandler:nil];
  EXPECT_EQ(window.attachedSheet, alert.window);
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  [AppController.sharedController application:NSApp
                                     openURLs:@[ net::NSURLWithGURL(url) ]];
  EXPECT_EQ(window.attachedSheet, alert.window);
  [window endSheet:alert.window];
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* page = TabShowing(host, url);
    return page && service_->DisplayedContents(view_->viewport_id()) == page;
  }));
  EXPECT_EQ(host->tab_strip_model()->count(), before + 1);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
  ExpectSystemInvariants();
}

// An Incognito profile no window shows gets a new Incognito window, which is
// its own space's host and holds the open.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenForAnUnshownIncognitoProfileOpensAWindow) {
  Profile *incognito =
      browser()->GetProfile()->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  const GURL url("about:blank#incognito");
  NavigateParams params(incognito, url, ui::PAGE_TRANSITION_LINK);
  params.disposition = ui::mojom::WindowOpenDisposition::kNewForegroundTab;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);

  Browser *window = BrowserForInterface(params.browser);
  ASSERT_NE(window, nullptr);
  EXPECT_EQ(window->GetProfile(), incognito);
  ASSERT_NE(params.navigated_or_inserted_contents, nullptr);
  EXPECT_NE(window->tab_strip_model()->GetIndexOfWebContents(
                params.navigated_or_inserted_contents),
            TabStripModel::kNoTab);
}

// The stock window finders answer "this profile's window" with the window
// that SHOWS the profile: never a hidden space host, and never a shell for a
// profile it does not show. Tab work sent to that shell goes through the
// windowless-open gateway (above). A profile no window shows has none.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StockWindowFindersReturnTheWindowShowingTheProfile) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  SelectSpace(space_id);
  Profile *unshown = CreateProfile(u"Finder Unshown");
  ASSERT_NE(unshown, nullptr);
  ASSERT_NE(AddBoundSpaceForProfile(
                base::Uuid::GenerateRandomV4().AsLowercaseString(), unshown),
            nullptr);

  const auto finders = [](Profile *profile) {
    return std::pair(
        ProfileBrowserCollection::GetForProfile(profile)->FindTabbedBrowser(
            /*match_original_profiles=*/false),
        extensions::browser_window_util::GetLastActiveNormalBrowserWithProfile(
            *profile, /*include_incognito_or_parent=*/false));
  };
  const auto [tabbed, last_active] = finders(browser()->GetProfile());
  EXPECT_EQ(tabbed, browser());
  EXPECT_EQ(last_active, browser());
  const auto [unshown_tabbed, unshown_last_active] = finders(unshown);
  EXPECT_EQ(unshown_tabbed, nullptr);
  EXPECT_EQ(unshown_last_active, nullptr);
}

// Commands are listed where a person sees them, not after every tab, search and
// link. Type into the real field and press the real rows, in the command bar
// over a page and in the new-tab field of an empty space.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TypingFindsACommandInSight) {
  using control_test::Find;
  using control_test::Frames;
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  // The word is only inside this address, so the tab must not lead.
  const auto tab = AddTab(
      host, true, GURL("data:text/html,<title>Cloud plans</title>xabout"));
  SelectSpace(space);
  SelectTab(tab);
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto level = window.level;
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  control_test::ChromeControl controls(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_COMMAND_CAPTURE"]);
  Find(window, @"Address");
  Frames(600);

  const auto shown = [&](NSString* label) {
    return base::test::RunUntil([&] { return Find(window, label) != nil; });
  };
  const auto gone = [&](NSString* label) {
    return base::test::RunUntil([&] { return Find(window, label) == nil; });
  };
  const auto type = [&](const std::u16string& text) {
    ASSERT_TRUE(base::test::RunUntil([&] {
      auto* client = view_->GetWidget()->GetInputMethod()->GetTextInputClient();
      return client && client->GetTextInputType() != ui::TEXT_INPUT_TYPE_NONE;
    }));
    for (char16_t letter : text) {
      view_->GetWidget()->GetInputMethod()->GetTextInputClient()->InsertText(
          std::u16string(1, letter),
          ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
      Frames(40);
    }
    Frames(400);
  };
  // How far below the field's middle the row is.
  const auto below = [&](NSString* field, NSString* row) {
    id from = Find(window, field);
    id to = Find(window, row);
    EXPECT_TRUE(from && to);
    return NSMidY([from accessibilityFrame]) - NSMidY([to accessibilityFrame]);
  };
  const auto open = [&](const std::u16string& text) {
    EXPECT_TRUE(view_->HandleBrowserCommand(IDC_FOCUS_LOCATION));
    ASSERT_TRUE(shown(@"Search or enter address"));
    Frames(400);
    type(text);
  };
  const auto section = [&](NSString* label) {
    return base::test::RunUntil([&] {
      id sections = Find(window, @"Settings sections");
      id item = sections ? Find(sections, label) : nil;
      // AppKit reads a chosen tab from its value.
      return item && [[item accessibilityValue] intValue] == 1;
    });
  };

  // The best row is lit already. Light the one below it, so the pointer's own
  // light can be seen moving up, then press. A row opens on the way down.
  const auto press = [&](NSString* label, NSString* shot) {
    controls.Key(ui::VKEY_DOWN);
    Frames(400);
    id row = control_test::Await(window, label);
    ASSERT_TRUE(row);
    const NSRect frame = [row accessibilityFrame];
    controls.Click(
        {.label = label,
         .shot = shot,
         .moving_sibling = NSInsetRect(
             NSOffsetRect(frame, 0, -NSHeight(frame)), -4, -4),
         .navigates = true});
  };

  open(u"about");
  ASSERT_TRUE(shown(@"About Tangent"));
  controls.Save(@"about");
  // The first row, not the last.
  EXPECT_LT(below(@"Search or enter address", @"About Tangent"), 70);
  press(@"About Tangent", @"about-row");
  ASSERT_TRUE(shown(@"Close About Tangent"));
  Frames(500);
  controls.Save(@"about-open");
  controls.Key(ui::VKEY_ESCAPE);
  ASSERT_TRUE(gone(@"Close About Tangent"));

  open(u"about");
  controls.Key(ui::VKEY_RETURN);
  ASSERT_TRUE(shown(@"Close About Tangent"));
  controls.Key(ui::VKEY_ESCAPE);
  ASSERT_TRUE(gone(@"Close About Tangent"));

  // Half a word: the command is in sight, under what Enter still does.
  open(u"addr");
  ASSERT_TRUE(shown(@"Saved Addresses"));
  controls.Save(@"addr");
  EXPECT_LT(below(@"Search or enter address", @"Saved Addresses"), 110);
  controls.Key(ui::VKEY_ESCAPE);
  ASSERT_TRUE(gone(@"Search or enter address"));

  // While a page loads Escape is also the browser's Stop. What is open closes.
  const auto loading = [&](bool on) {
    chrome::BrowserCommandController::From(host)->LoadingStateChanged(on, true);
    ASSERT_EQ(chrome::IsCommandEnabled(view_->browser(), IDC_STOP), on);
  };
  open(u"addr");
  loading(true);
  control_test::ChromeControl(window, nil).Key(ui::VKEY_ESCAPE);
  EXPECT_TRUE(gone(@"Search or enter address"));
  open(u"about");
  controls.Key(ui::VKEY_RETURN);
  ASSERT_TRUE(shown(@"Close About Tangent"));
  loading(true);
  control_test::ChromeControl(window, nil).Key(ui::VKEY_ESCAPE);
  EXPECT_TRUE(gone(@"Close About Tangent"));
  loading(false);

  for (const auto& [typed, label] :
       {std::pair(u"ad blocker", @"Ad Blocker"),
        // Settings is open by now and turns to the page asked for.
        std::pair(u"keyboard shortcuts", @"Shortcuts")}) {
    open(typed);
    controls.Key(ui::VKEY_RETURN);
    EXPECT_TRUE(section(label)) << base::SysNSStringToUTF8(label);
  }
  controls.Save(@"shortcuts");

  open(u"passwords");
  controls.Save(@"passwords");
  EXPECT_LT(below(@"Search or enter address", @"Saved Passwords"), 70);
  press(@"Saved Passwords", @"passwords-row");
  EXPECT_TRUE(gone(@"Search or enter address"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    auto* page = view_->EffectiveActiveWebContents();
    return page && page->GetVisibleURL().spec().find("passwords") !=
                       std::string::npos;
  }));
  Frames(500);
  controls.Save(@"passwords-open");

  // The list goes round. Up from the first row lights the last, Down from
  // there the first, and Up the last again, which Return then opens. Were
  // either end a stop, another row would be lit by now.
  open(u"addr");
  ASSERT_TRUE(shown(@"Autofill Settings"));
  EXPECT_GT(below(@"Saved Addresses", @"Autofill Settings"), 0);
  controls.Key(ui::VKEY_UP);
  Frames(400);
  controls.Save(@"addr-up");
  controls.Key(ui::VKEY_DOWN);
  controls.Key(ui::VKEY_UP);
  controls.Key(ui::VKEY_RETURN);
  EXPECT_TRUE(gone(@"Search or enter address"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    auto* page = view_->EffectiveActiveWebContents();
    return page && page->GetVisibleURL().spec().find("tangent-settings") !=
                       std::string::npos;
  })) << "The last row was not the lit one";

  // An empty space answers Cmd+T with its own field.
  const auto empty = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_TRUE(AddBoundSpace(empty));
  SelectSpace(empty);
  Frames(600);
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_NEW_TAB));
  Frames(400);
  type(u"about");
  controls.Save(@"empty-about");
  ASSERT_TRUE(shown(@"About Tangent"));
  press(@"About Tangent", @"empty-about-row");
  ASSERT_TRUE(shown(@"Close About Tangent"));
  // The field lets the keyboard go before the sheet takes it, a frame later.
  Frames(500);
  controls.Save(@"empty-about-open");
  // The keys as AppKit delivers them. Tab stays on the sheet, whose first
  // stop is the version.
  control_test::ChromeControl keys(window, nil);
  const auto* keyboard = view_->GetFocusManager()->GetFocusedView();
  keys.Key(ui::VKEY_TAB);
  Frames(200);
  controls.Save(@"empty-about-tab");
  EXPECT_EQ(view_->GetFocusManager()->GetFocusedView(), keyboard);
  keys.Key(ui::VKEY_ESCAPE);
  EXPECT_TRUE(gone(@"Close About Tangent"));
  Frames(500);
  controls.Save(@"empty-about-escaped");
  window.level = level;
}

// Answers the Open File panel with `path` as soon as it's asked for.
class AnsweredFileDialog : public ui::SelectFileDialog {
public:
  AnsweredFileDialog(Listener *listener,
                     std::unique_ptr<ui::SelectFilePolicy> policy,
                     const base::FilePath &path)
      : ui::SelectFileDialog(listener, std::move(policy)), path_(path) {}

  bool IsRunning(gfx::NativeWindow) const override { return false; }
  void ListenerDestroyed() override { listener_ = nullptr; }

protected:
  void SelectFileImpl(Type, const std::u16string &, const base::FilePath &,
                      const FileTypeInfo *, int,
                      const base::FilePath::StringType &, gfx::NativeWindow,
                      const GURL *) override {
    if (listener_) {
      listener_->FileSelected(ui::SelectedFileInfo(path_), 0);
    }
  }

private:
  ~AnsweredFileDialog() override = default;
  bool HasMultipleFileTypeChoicesImpl() override { return false; }

  const base::FilePath path_;
};

class AnsweredFileDialogFactory : public ui::SelectFileDialogFactory {
public:
  explicit AnsweredFileDialogFactory(const base::FilePath &path)
      : path_(path) {}
  ui::SelectFileDialog *
  Create(ui::SelectFileDialog::Listener *listener,
         std::unique_ptr<ui::SelectFilePolicy> policy) override {
    return new AnsweredFileDialog(listener, std::move(policy), path_);
  }

private:
  const base::FilePath path_;
};

// Commands in a space without a page. The displayed space's host is empty
// there, and Chromium's guard for a window without a selected tab swallowed
// every command that wasn't named: New Incognito Window was enabled, and did
// nothing from the menu or the keyboard.
class TangentEmptySpaceCommandTest : public TangentCommandTableBrowserTest {
protected:
  static NSWindow *WindowOf(TangentBrowserView *view) {
    return view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }

  // Whether the menu bar shows `command` lit while `view`'s window is in front.
  static bool Lit(TangentBrowserView *view, int command) {
    NSMenuItem *item = ItemWithTag(NSApp.mainMenu, command);
    EXPECT_TRUE(item) << command;
    return item && [(id)WindowOf(view) validateUserInterfaceItem:item];
  }

  // The real menu item, handed to `view`'s window. No window is key on the
  // virtual display, so NSApp can't find it by itself.
  static void PressMenuItem(TangentBrowserView *view, int command) {
    NSMenuItem *item = ItemWithTag(NSApp.mainMenu, command);
    ASSERT_TRUE(item) << command;
    NSWindow *window = WindowOf(view);
    ASSERT_TRUE([(id)window validateUserInterfaceItem:item])
        << base::SysNSStringToUTF8(item.title) << " is disabled";
    ASSERT_TRUE([window tryToPerform:item.action with:item]);
  }

  // Cmd+Shift+N as AppKit hands it to the window.
  static void PressIncognitoKey(TangentBrowserView *view) {
    NSWindow *window = WindowOf(view);
    NSEvent *event = [NSEvent
                   keyEventWithType:NSEventTypeKeyDown
                           location:NSZeroPoint
                      modifierFlags:NSEventModifierFlagCommand |
                                    NSEventModifierFlagShift
                          timestamp:NSProcessInfo.processInfo.systemUptime
                       windowNumber:window.windowNumber
                            context:nil
                         characters:@"n"
        charactersIgnoringModifiers:@"N"
                          isARepeat:NO
                            keyCode:kVK_ANSI_N];
    ASSERT_EQ(CommandForKeyEvent(event).chrome_command,
              IDC_NEW_INCOGNITO_WINDOW);
    ASSERT_TRUE([window performKeyEquivalent:event]);
  }

  // Scrolls the Settings that `view` shows until `label` is well in view:
  // macOS is only told about rows that are.
  static void ScrollSettingsTo(TangentBrowserView *view, NSString *label) {
    NSWindow *window = WindowOf(view);
    const NSRect frame = window.frame;
    // Over the page, not over the list of sections.
    const NSPoint over = [window
        convertPointFromScreen:NSMakePoint(NSMaxX(frame) - NSWidth(frame) / 4,
                                           NSMidY(frame))];
    const CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    const auto shown = [&] {
      id row = control_test::Find(
          control_test::Find(window, @"Tangent Settings"), label);
      return row && NSMinY([row accessibilityFrame]) > NSMinY(frame) + 60;
    };
    for (int i = 0; i < 150 && !shown(); ++i) {
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1, -30);
      CGEventSetLocation(wheel, CGPointMake(over.x, top - over.y));
      [(NSView *)gpui_bridge_internal::HostViewFor(view->gpui_handle())
          scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      control_test::Frames(60);
    }
    ASSERT_TRUE(shown()) << base::SysNSStringToUTF8(label);
    control_test::Frames(400);
  }

  static control_test::ChromeControl SettingsControls(
      TangentBrowserView *view) {
    return control_test::ChromeControl(
        view, NSProcessInfo.processInfo.environment[@"TANGENT_COMMAND_CAPTURE"],
        @"Tangent Settings");
  }

  // Turns Tangent's own three switches off in the Settings that `view` shows,
  // with the pointer. Any Incognito window made Chromium end the browser here.
  static void PressPrivacySwitches(TangentBrowserView *view,
                                   PrefService *prefs) {
    control_test::ChromeControl controls = SettingsControls(view);
    ASSERT_NO_FATAL_FAILURE(
        controls.Click({.label = @"Privacy", .shot = @"privacy"}));
    control_test::Frames(400);
    for (const auto &[label, pref] :
         {std::pair(@"Fingerprinting Resistance",
                    privacy::kFingerprintingProtectionPref),
          std::pair(@"Strip Tracking Query Parameters",
                    privacy::kStripTrackingParamsPref),
          std::pair(@"Block Trackers in WebKit Tabs",
                    privacy::kWebKitContentBlockingPref)}) {
      ASSERT_NO_FATAL_FAILURE(ScrollSettingsTo(view, label));
      ASSERT_TRUE(prefs->GetBoolean(pref)) << pref;
      ASSERT_NO_FATAL_FAILURE(controls.Click({.label = label, .shot = label}));
      EXPECT_TRUE(
          base::test::RunUntil([&] { return !prefs->GetBoolean(pref); }))
          << pref;
    }
  }

  static std::set<Browser *> IncognitoWindows() {
    std::set<Browser *> windows;
    ForEachCurrentBrowserWindowInterfaceOrderedByActivation(
        [&](BrowserWindowInterface *window) {
          if (window->GetProfile()->IsIncognitoProfile()) {
            windows.insert(BrowserForInterface(window));
          }
          return true;
        });
    return windows;
  }

  // Runs `press` and returns the one Incognito window it opened, set up as
  // production sets up a window, or null.
  TangentBrowserView *OpenedBy(base::FunctionRef<void()> press) {
    const std::set<Browser *> before = IncognitoWindows();
    press();
    if (!base::test::RunUntil(
            [&] { return IncognitoWindows().size() > before.size(); })) {
      return nullptr;
    }
    base::RunLoop().RunUntilIdle();
    std::vector<Browser *> opened;
    for (Browser *window : IncognitoWindows()) {
      if (!before.contains(window)) {
        opened.push_back(window);
      }
    }
    EXPECT_EQ(opened.size(), 1u);
    if (opened.empty()) {
      return nullptr;
    }
    auto *view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(opened.front()));
    EXPECT_TRUE(view);
    if (view && view->viewport_id().empty()) {
      view->InitializeWorkspaceViewportForTesting();
    }
    EXPECT_TRUE(base::test::RunUntil([&] {
      return view && !service_->CommittedSpaceId(view->viewport_id()).empty();
    }));
    return view;
  }

  // Opens an Incognito window from `from` with the menu and with the key, and
  // checks whose it is and that `from` stays as it was. Returns the last one.
  TangentBrowserView *CheckBothWays(TangentBrowserView *from,
                                    Profile *parent) {
    const std::string space = service_->CommittedSpaceId(from->viewport_id());
    TangentBrowserView *last = nullptr;
    for (bool key : {false, true}) {
      SCOPED_TRACE(key ? "Cmd+Shift+N" : "File > New Incognito Window");
      last = OpenedBy([&] {
        if (key) {
          PressIncognitoKey(from);
        } else {
          PressMenuItem(from, IDC_NEW_INCOGNITO_WINDOW);
        }
      });
      EXPECT_TRUE(last);
      if (!last) {
        return nullptr;
      }
      EXPECT_EQ(last->browser()->GetProfile()->GetOriginalProfile(), parent);
      EXPECT_EQ(last->browser()->GetTabStripModel()->count(), 0);
      EXPECT_NE(service_->CommittedSpaceId(last->viewport_id()), space);
      EXPECT_EQ(service_->CommittedSpaceId(from->viewport_id()), space);
      EXPECT_FALSE(service_->DisplayedContents(from->viewport_id()));
    }
    return last;
  }

  // A new empty space of `profile`, shown in the first window.
  Browser *ShowEmptySpace(Profile *profile) {
    const std::string space =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser *host = AddBoundSpaceForProfile(space, profile);
    EXPECT_TRUE(host);
    SelectSpace(space);
    EXPECT_FALSE(service_->DisplayedContents(view_->viewport_id()));
    return host;
  }
};

// The window's own Browser belongs to the first profile throughout, so an
// Incognito window for the window instead of the space fails the second half.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       IncognitoOpensForTheProfileOfTheSpaceShown) {
  Profile *first = browser()->GetProfile();
  Profile *second = CreateProfile(u"Second");
  ASSERT_TRUE(second);
  for (Profile *profile : {first, second}) {
    SCOPED_TRACE(profile == first ? "first profile" : "second profile");
    Browser *host = ShowEmptySpace(profile);
    ASSERT_TRUE(host);
    TangentBrowserView *incognito = CheckBothWays(view_, profile);
    ASSERT_TRUE(incognito);
    EXPECT_EQ(host->tab_strip_model()->count(), 0);
    // And again from that Incognito window, which has no tab either.
    SCOPED_TRACE("from an Incognito window without a tab");
    ASSERT_TRUE(CheckBothWays(incognito, profile));
  }
  EXPECT_EQ(IncognitoWindows().size(), 8u);
  ExpectSystemInvariants();
}

// The other commands the menus offer in a space without a page.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       MenuCommandsWithoutAPageAreNotSilent) {
  Profile *second = CreateProfile(u"Second");
  ASSERT_TRUE(second);
  base::ScopedAllowBlockingForTesting allow_blocking;
  base::ScopedTempDir directory;
  ASSERT_TRUE(directory.CreateUniqueTempDir());
  const base::FilePath file = directory.GetPath().AppendASCII("page.html");
  ASSERT_TRUE(base::WriteFile(file, "<title>Opened file</title>"));
  ui::ScopedSetSelectFileDialogFactory files(
      std::make_unique<AnsweredFileDialogFactory>(file));
  for (int command : {IDC_MANAGE_EXTENSIONS, IDC_HELP_PAGE_VIA_MENU,
                      IDC_OPEN_FILE}) {
    SCOPED_TRACE(command);
    Browser *host = ShowEmptySpace(second);
    ASSERT_TRUE(host);
    PressMenuItem(view_, command);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return host->tab_strip_model()->count() == 1; }));
    content::WebContents *page = host->tab_strip_model()->GetWebContentsAt(0);
    if (command == IDC_MANAGE_EXTENSIONS) {
      EXPECT_EQ(page->GetVisibleURL(), GURL("chrome://extensions"));
    } else if (command == IDC_OPEN_FILE) {
      EXPECT_TRUE(page->GetVisibleURL().SchemeIsFile());
    }
    EXPECT_TRUE(base::test::RunUntil([&] {
      return service_->DisplayedContents(view_->viewport_id()) == page;
    }));
  }

  ASSERT_TRUE(ShowEmptySpace(second));
  const auto task_manager = []() -> NSWindow * {
    for (NSWindow *window in NSApp.windows) {
      if (window.visible && [window.title containsString:@"Task Manager"]) {
        return window;
      }
    }
    return nil;
  };
  ASSERT_FALSE(task_manager());
  // Chromium's own window, which Tangent doesn't draw yet.
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting stock("TaskManagerView");
  PressMenuItem(view_, IDC_TASK_MANAGER_MAIN_MENU);
  EXPECT_TRUE(base::test::RunUntil([&] { return task_manager() != nil; }));
  [task_manager() close];
  ExpectSystemInvariants();
}

// Tab > Add Tab to New Split View and Option+Command+N. Chromium's own handler
// read the active tab of the window, which has none, and stopped the browser.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       NewSplitFromTheMenuAndTheKeyIsAddSplitView) {
  using control_test::Find;
  NSString *const field = @"Split with…";
  const auto key_event = [](NSWindow *window) {
    return
        [NSEvent keyEventWithType:NSEventTypeKeyDown
                               location:NSZeroPoint
                          modifierFlags:NSEventModifierFlagCommand |
                                        NSEventModifierFlagOption
                              timestamp:NSProcessInfo.processInfo.systemUptime
                           windowNumber:window.windowNumber
                                context:nil
                             characters:@"n"
            charactersIgnoringModifiers:@"n"
                              isARepeat:NO
                                keyCode:kVK_ANSI_N];
  };
  const auto press_key = [&](TangentBrowserView *view) {
    NSWindow *window = WindowOf(view);
    NSEvent *event = key_event(window);
    ASSERT_EQ(CommandForKeyEvent(event).chrome_command, IDC_NEW_SPLIT_TAB);
    // Chromium reserves only a few keys for the window. The menu bar gets this
    // one, and presses its item.
    if (![window performKeyEquivalent:event]) {
      ASSERT_NO_FATAL_FAILURE(PressMenuItem(view, IDC_NEW_SPLIT_TAB));
    }
  };
  const auto check = [&](TangentBrowserView *view) {
    NSWindow *window = WindowOf(view);
    Browser *host = service_->CommittedSpaceBrowser(view->viewport_id());
    ASSERT_TRUE(host);
    TabStripModel *tabs = host->tab_strip_model();
    ASSERT_EQ(tabs->count(), 0);
    window.level = NSFloatingWindowLevel;
    [window orderFront:nil];
    const auto press = [&](bool key) {
      runs_.clear();
      if (key) {
        ASSERT_NO_FATAL_FAILURE(press_key(view));
      } else {
        ASSERT_NO_FATAL_FAILURE(PressMenuItem(view, IDC_NEW_SPLIT_TAB));
      }
      // In the key window a page with the focus gets the key first, and hands
      // it back from its own process.
      ASSERT_TRUE(base::test::RunUntil([&] { return !runs_.empty(); }));
      EXPECT_EQ(runs_[0].command, IDC_NEW_SPLIT_TAB);
      EXPECT_TRUE(runs_[0].claimed);
    };

    // Without a page there is nothing to split: the item is dimmed, and the
    // key, which is the item's, does nothing.
    EXPECT_FALSE(Lit(view, IDC_NEW_SPLIT_TAB));
    runs_.clear();
    [window performKeyEquivalent:key_event(window)];
    control_test::Frames();
    EXPECT_TRUE(runs_.empty());
    EXPECT_TRUE(control_test::Goes(window, field));
    EXPECT_EQ(tabs->count(), 0);

    AddTab(host, /*foreground=*/true);
    AddTab(host, /*foreground=*/true);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return service_->DisplayedContents(view->viewport_id()) ==
             tabs->GetWebContentsAt(1);
    }));
    control_test::ChromeControl controls(view, nil);
    for (bool key : {true, false}) {
      ASSERT_NO_FATAL_FAILURE(press(key));
      ASSERT_TRUE(
          base::test::RunUntil([&] { return Find(window, field) != nil; }));
      control_test::Frames(400);
      // The other tab is the only one offered, and lit.
      controls.Key(key ? ui::VKEY_ESCAPE : ui::VKEY_RETURN);
      ASSERT_TRUE(
          base::test::RunUntil([&] { return Find(window, field) == nil; }));
      EXPECT_EQ(tabs->count(), 2);
      if (key) {
        EXPECT_FALSE(tabs->GetTabAtIndex(0)->IsSplit());
      }
    }
    EXPECT_TRUE(base::test::RunUntil([&] {
      return tabs->GetTabAtIndex(0)->IsSplit() &&
             tabs->GetTabAtIndex(1)->IsSplit();
    }));
    EXPECT_EQ(tabs->count(), 2);
  };

  Profile *profile = browser()->GetProfile();
  ASSERT_TRUE(ShowEmptySpace(profile));
  {
    SCOPED_TRACE("regular window");
    ASSERT_NO_FATAL_FAILURE(check(view_));
  }
  TangentBrowserView *incognito = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(incognito);
  {
    SCOPED_TRACE("Incognito window");
    ASSERT_NO_FATAL_FAILURE(check(incognito));
  }
  ExpectSystemInvariants();
}

// Control+Tab with no tab to go to took the first of none. The window's chrome
// stopped there and answered nothing from then on.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       ControlTabWithoutATabLeavesTheChromeAnswering) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  ASSERT_EQ(host->tab_strip_model()->count(), 0);
  NSWindow *window = WindowOf(view_);
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  control_test::Frames();

  NSEvent *event =
      [NSEvent keyEventWithType:NSEventTypeKeyDown
                             location:NSZeroPoint
                        modifierFlags:NSEventModifierFlagControl
                            timestamp:NSProcessInfo.processInfo.systemUptime
                         windowNumber:window.windowNumber
                              context:nil
                           characters:@"\t"
          charactersIgnoringModifiers:@"\t"
                            isARepeat:NO
                              keyCode:kVK_Tab];
  ASSERT_EQ(CommandForKeyEvent(event).chrome_command, IDC_CYCLE_TO_NEXT_TAB);
  runs_.clear();
  ASSERT_TRUE([window performKeyEquivalent:event]);
  ASSERT_FALSE(runs_.empty());
  EXPECT_EQ(runs_[0].command, IDC_CYCLE_TO_NEXT_TAB);
  EXPECT_TRUE(runs_[0].claimed);
  control_test::Frames();
  EXPECT_EQ(host->tab_strip_model()->count(), 0);

  // Settings are drawn by the same chrome.
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host->tab_strip_model()->count() == 1; }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return control_test::Find(window, @"Settings sections") != nil;
  }));
  ExpectSystemInvariants();
}

// An Incognito window hosts its own tabs. It never followed Chromium to a tab
// opened in front, so a link's new tab stayed out of sight while Cmd+R reloaded
// it. The regular window is the measure.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       AWindowShowsTheTabThatOpensInFront) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL page_url("data:text/html,<a target=_blank href='" +
                      embedded_test_server()->GetURL("/title1.html").spec() +
                      "' style='position:fixed;inset:0'>link</a>");
  const auto shown = [&](TangentBrowserView *view) {
    return service_->DisplayedContents(view->viewport_id());
  };
  const auto shows = [&](TangentBrowserView *view,
                         content::WebContents *contents) {
    return base::test::RunUntil([&] { return shown(view) == contents; });
  };
  const auto check = [&](TangentBrowserView *view) {
    NSWindow *window = WindowOf(view);
    window.level = NSFloatingWindowLevel;
    [window orderFront:nil];
    Browser *host = service_->CommittedSpaceBrowser(view->viewport_id());
    ASSERT_TRUE(host);
    TabStripModel *tabs = host->tab_strip_model();
    ASSERT_EQ(tabs->count(), 0);
    AddTab(host, /*foreground=*/true, page_url);
    content::WebContents *page = tabs->GetWebContentsAt(0);
    ASSERT_TRUE(shows(view, page));
    ASSERT_TRUE(content::WaitForLoadStop(page));
    const auto press_link = [&](int modifiers) {
      control_test::Frames(400);
      const int before = tabs->count();
      content::SimulateMouseClickAt(page, modifiers,
                                    blink::WebMouseEvent::Button::kLeft,
                                    gfx::Point(200, 200));
      ASSERT_TRUE(
          base::test::RunUntil([&] { return tabs->count() == before + 1; }));
    };

    // The new tab comes to the front, and the commands act on it.
    ASSERT_NO_FATAL_FAILURE(press_link(0));
    content::WebContents *front = tabs->GetActiveWebContents();
    ASSERT_NE(front, page);
    ASSERT_TRUE(shows(view, front));
    ASSERT_TRUE(content::WaitForLoadStop(front));
    ASSERT_TRUE(content::ExecJs(front, "window.old = true"));
    ASSERT_TRUE(content::ExecJs(page, "window.old = true"));
    ASSERT_NO_FATAL_FAILURE(PressMenuItem(view, IDC_RELOAD));
    EXPECT_TRUE(base::test::RunUntil([&] {
      return !front->IsLoading() &&
             content::EvalJs(front, "!window.old") == true;
    }));
    EXPECT_EQ(content::EvalJs(page, "!!window.old"), true);
    control_test::CommandW(window);
    ASSERT_TRUE(base::test::RunUntil([&] { return tabs->count() == 1; }));
    ASSERT_TRUE(shows(view, page));

    // Command and the link open it behind the page.
    ASSERT_NO_FATAL_FAILURE(press_link(blink::WebInputEvent::kMetaKey));
    control_test::Frames(400);
    EXPECT_EQ(shown(view), page);
    EXPECT_EQ(tabs->GetActiveWebContents(), page);

    // Closing the front tab shows the next one.
    control_test::CommandW(window);
    ASSERT_TRUE(base::test::RunUntil([&] { return tabs->count() == 1; }));
    EXPECT_TRUE(shows(view, tabs->GetWebContentsAt(0)));
  };

  ASSERT_TRUE(ShowEmptySpace(browser()->GetProfile()));
  {
    SCOPED_TRACE("regular window");
    ASSERT_NO_FATAL_FAILURE(check(view_));
  }
  content::WebContents *regular = shown(view_);
  TangentBrowserView *first = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(first);
  {
    SCOPED_TRACE("Incognito window");
    ASSERT_NO_FATAL_FAILURE(check(first));
  }
  content::WebContents *secret = shown(first);
  TangentBrowserView *second = OpenedBy([&] { PressIncognitoKey(first); });
  ASSERT_TRUE(second);
  {
    SCOPED_TRACE("second Incognito window");
    ASSERT_NO_FATAL_FAILURE(check(second));
  }
  EXPECT_EQ(shown(first), secret);
  EXPECT_EQ(shown(view_), regular);
  ExpectSystemInvariants();
}

// Open Link in Incognito Window, with one open already. The window came to the
// front, and its activation put the old tab back before the new one was shown.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       ALinkSentToTheOpenIncognitoWindowIsShown) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL target = embedded_test_server()->GetURL("/title1.html");
  const GURL page_url("data:text/html,<a href='" + target.spec() +
                      "' style='position:fixed;inset:0'>link</a>");
  const auto shown = [&](TangentBrowserView *view) {
    return service_->DisplayedContents(view->viewport_id());
  };

  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  TangentBrowserView *incognito = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(incognito);
  TabStripModel *secrets = incognito->browser()->GetTabStripModel();
  AddTab(BrowserForInterface(incognito->browser()), /*foreground=*/true);
  content::WebContents *secret = secrets->GetWebContentsAt(0);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return shown(incognito) == secret; }));

  AddTab(host, /*foreground=*/true, page_url);
  content::WebContents *page = host->tab_strip_model()->GetWebContentsAt(0);
  ASSERT_TRUE(base::test::RunUntil([&] { return shown(view_) == page; }));
  ASSERT_TRUE(content::WaitForLoadStop(page));

  for (int tabs = 2; tabs <= 3; ++tabs) {
    SCOPED_TRACE(tabs);
    NSWindow *window = WindowOf(view_);
    window.level = NSFloatingWindowLevel;
    [window makeKeyAndOrderFront:nil];
    ASSERT_TRUE(base::test::RunUntil([&] {
      return service_->state()
          .FindViewport(workspace::ViewportId(view_->viewport_id()))
          ->focused;
    }));
    control_test::Frames(400);
    const size_t windows = GetAllBrowserWindowInterfaces().size();

    ContextMenuWaiter menu(IDC_CONTENT_CONTEXT_OPENLINKOFFTHERECORD);
    content::SimulateMouseClickAt(page, 0, blink::WebMouseEvent::Button::kRight,
                                  gfx::Point(200, 200));
    menu.WaitForMenuOpenAndClose();
    ASSERT_EQ(menu.IsCommandExecuted(), true);

    ASSERT_TRUE(
        base::test::RunUntil([&] { return secrets->count() == tabs; }));
    content::WebContents *opened = secrets->GetWebContentsAt(tabs - 1);
    EXPECT_TRUE(
        base::test::RunUntil([&] { return shown(incognito) == opened; }));
    EXPECT_TRUE(content::WaitForLoadStop(opened));
    EXPECT_EQ(opened->GetLastCommittedURL(), target);
    EXPECT_EQ(secrets->GetActiveWebContents(), opened);
    // Without this the window was never activated and the test proves nothing.
    EXPECT_TRUE(base::test::RunUntil([&] {
      return service_->state()
          .FindViewport(workspace::ViewportId(incognito->viewport_id()))
          ->focused;
    }));

    // The window the link came from stays as it was.
    EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
    EXPECT_EQ(shown(view_), page);
    EXPECT_EQ(host->tab_strip_model()->count(), 1);
    EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
  }
  ExpectSystemInvariants();
}

// The dialog's page sits in a hidden space host, whose BrowserView is never a
// visible element. Stock Chromium insists on that element when the dialog is
// cancelled and after history is deleted, and would stop the whole browser.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       DeleteBrowsingDataClosesWithoutTakingTheBrowser) {
  constexpr char kHelpers[] = R"(
    window.find = selector => {
      const walk = root => {
        const found = root.querySelector(selector);
        if (found) return found;
        for (const element of root.querySelectorAll('*')) {
          const inner = element.shadowRoot && walk(element.shadowRoot);
          if (inner) return inner;
        }
        return null;
      };
      return walk(document);
    };
    window.dialogOpen = () => !!find('#deleteBrowsingDataDialog')?.open;
    window.sent = [];
    if (!window.realSend) {
      window.realSend = chrome.send;
      chrome.send = (...all) => {
        sent.push(all[0]);
        realSend.apply(chrome, all);
      };
    }
  )";
  ASSERT_TRUE(embedded_test_server()->Start());
  Profile *profile = browser()->GetProfile();
  profile->GetPrefs()->SetBoolean(browsing_data::prefs::kDeleteBrowsingHistory,
                                  true);

  // Another window, with a page that history remembers.
  const std::string other_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *other_host = AddBoundSpace(other_space);
  ASSERT_TRUE(other_host);
  const GURL visited = embedded_test_server()->GetURL("/title1.html");
  AddTab(other_host, /*foreground=*/true, visited);
  content::WebContents *other_page =
      other_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(other_page));
  TangentBrowserView *other = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(other->viewport_id(), other_space,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(other->viewport_id()) == other_page;
  }));
  const auto remembered = [&] {
    ui_test_utils::HistoryEnumerator history(profile);
    return std::ranges::contains(history.urls(), visited);
  };
  ASSERT_TRUE(base::test::RunUntil(remembered));

  enum class Way { kEscape, kCancel, kDelete };
  for (Way way : {Way::kEscape, Way::kCancel, Way::kDelete}) {
    SCOPED_TRACE(static_cast<int>(way));
    Browser *host = ShowEmptySpace(profile);
    ASSERT_TRUE(host);
    PressMenuItem(view_, IDC_CLEAR_BROWSING_DATA);
    ASSERT_TRUE(base::test::RunUntil([&] {
      content::WebContents *page = host->tab_strip_model()->GetActiveWebContents();
      return page && service_->DisplayedContents(view_->viewport_id()) == page;
    }));
    content::WebContents *page = host->tab_strip_model()->GetActiveWebContents();
    ASSERT_TRUE(content::WaitForLoadStop(page));
    ASSERT_TRUE(content::ExecJs(page, kHelpers));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return content::EvalJs(page, "dialogOpen()").ExtractBool();
    }));
    const size_t windows = GetAllBrowserWindowInterfaces().size();

    if (way == Way::kEscape) {
      content::SimulateKeyPress(page, ui::DomKey::ESCAPE, ui::DomCode::ESCAPE,
                                ui::VKEY_ESCAPE, false, false, false, false);
    } else {
      const std::string button =
          way == Way::kCancel ? "#cancelButton" : "#deleteButton";
      ASSERT_TRUE(base::test::RunUntil([&] {
        return content::EvalJs(page, "!find('" + button + "').disabled")
            .ExtractBool();
      }));
      // The dialog slides in; press where the button comes to rest.
      ASSERT_TRUE(content::ExecJs(
          page, "Promise.all(document.getAnimations().map(a => a.finished))"));
      const auto center = [&](const char *axis) {
        return content::EvalJs(page, "{const r = find('" + button +
                                         "').getBoundingClientRect(); " + axis +
                                         ";}")
            .ExtractInt();
      };
      content::SimulateMouseClickAt(
          page, 0, blink::WebMouseEvent::Button::kLeft,
          gfx::Point(center("Math.round(r.x + r.width / 2)"),
                     center("Math.round(r.y + r.height / 2)")));
    }
    ASSERT_TRUE(base::test::RunUntil([&] {
      return !content::EvalJs(page, "dialogOpen()").ExtractBool();
    }));
    // The page told the browser.
    EXPECT_TRUE(content::EvalJs(page, way == Way::kDelete
                                          ? "sent.includes('clearBrowsingData')"
                                          : "sent.includes("
                                            "'recordClearBrowsingDataCancelled')")
                    .ExtractBool());
    EXPECT_EQ(remembered(), way != Way::kDelete);
    EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()), page);
    EXPECT_EQ(service_->DisplayedContents(other->viewport_id()), other_page);
    EXPECT_FALSE(other_page->IsCrashed());
  }
  ExpectSystemInvariants();
}

// The space's host has no tab, and Chromium's own state for these commands
// doesn't say so: they were lit and did nothing.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       MenuItemsAreLitOnlyWhereTheyDoSomething) {
  Profile *profile = browser()->GetProfile();
  const std::vector<int> page = {
      IDC_SAVE_PAGE,  IDC_PRINT,      IDC_COPY_URL,      IDC_FIND,
      IDC_RELOAD,     IDC_ZOOM_PLUS,  IDC_VIEW_SOURCE,   IDC_DEV_TOOLS,
      IDC_CLOSE_TAB,  IDC_WINDOW_MUTE_SITE, IDC_DUPLICATE_TAB};
  const std::vector<int> always = {
      IDC_NEW_TAB,   IDC_NEW_WINDOW,          IDC_NEW_INCOGNITO_WINDOW,
      IDC_OPEN_FILE, IDC_CLEAR_BROWSING_DATA, IDC_SHOW_HISTORY,
      IDC_CLOSE_WINDOW, TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR};
  const auto check = [&](TangentBrowserView *view, bool shown) {
    for (int command : page) {
      EXPECT_TRUE(base::test::RunUntil(
          [&] { return Lit(view, command) == shown; }))
          << command;
    }
    for (int command : always) {
      EXPECT_TRUE(Lit(view, command)) << command;
    }
    // Chromium's home is its New Tab page, which Tangent doesn't have.
    EXPECT_FALSE(Lit(view, IDC_HOME));
  };
  EXPECT_FALSE(ItemWithTag(NSApp.mainMenu, IDC_NEW_TAB_TO_RIGHT));

  Browser *host = ShowEmptySpace(profile);
  ASSERT_TRUE(host);
  check(view_, false);
  EXPECT_FALSE(Lit(view_, IDC_NEW_SPLIT_TAB));
  EXPECT_FALSE(Lit(view_, IDC_CYCLE_TO_NEXT_TAB));
  // Without a tab to go to, this ended the window's chrome.
  EXPECT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_CYCLE_TO_NEXT_TAB));
  EXPECT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_CLOSE_TAB));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(view_->GetWidget()->IsClosed());
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return host->tab_strip_model()->count() == 1; }))
      << "The window's chrome no longer answers";
  EXPECT_TRUE(base::test::RunUntil([&] { return Lit(view_, IDC_CLOSE_TAB); }));
  EXPECT_FALSE(Lit(view_, IDC_NEW_SPLIT_TAB));
  // Chromium knows that Settings is no page to save.
  EXPECT_FALSE(Lit(view_, IDC_SAVE_PAGE));
  const GURL web_page("data:text/html,<title>A page</title>");
  AddTab(host, /*foreground=*/true, web_page);
  check(view_, true);
  EXPECT_TRUE(
      base::test::RunUntil([&] { return Lit(view_, IDC_NEW_SPLIT_TAB); }));
  EXPECT_TRUE(Lit(view_, IDC_CYCLE_TO_NEXT_TAB));

  PrefService *prefs = profile->GetPrefs();
  prefs->SetBoolean(prefs::kHomePageIsNewTabPage, false);
  prefs->SetString(prefs::kHomePage, "https://home.test/");
  EXPECT_TRUE(Lit(view_, IDC_HOME));
  ASSERT_TRUE(ShowEmptySpace(profile));
  EXPECT_TRUE(base::test::RunUntil([&] { return !Lit(view_, IDC_HOME); }));
  prefs->ClearPref(prefs::kHomePage);
  prefs->ClearPref(prefs::kHomePageIsNewTabPage);

  TangentBrowserView *incognito = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(incognito);
  check(incognito, false);
  AddTab(BrowserForInterface(incognito->browser()), /*foreground=*/true,
         web_page);
  check(incognito, true);
  ExpectSystemInvariants();
}

// Chromium hung a bubble for Incognito on its avatar button, which Tangent
// hides, so it showed up in the window's corner.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       IncognitoOpensTheRegularDeleteBrowsingData) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  TangentBrowserView *incognito = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(incognito);
  PressMenuItem(incognito, IDC_CLEAR_BROWSING_DATA);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return host->tab_strip_model()->count() == 1; }));
  content::WebContents *page = host->tab_strip_model()->GetWebContentsAt(0);
  EXPECT_EQ(page->GetVisibleURL(),
            chrome::GetSettingsUrl(chrome::kClearBrowserDataSubPage));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == page;
  }));
  EXPECT_EQ(incognito->browser()->GetTabStripModel()->count(), 0);

  // Chromium's own ways to History say in a bubble there that there is none.
  runs_.clear();
  chrome::ShowIncognitoHistoryDisclaimerDialog(incognito->browser());
  EXPECT_TRUE(std::ranges::any_of(runs_, [](const Run &run) {
    return run.command == IDC_SHOW_HISTORY && run.claimed;
  }));
  ExpectSystemInvariants();
}

// Settings in an Incognito window are the regular profile's, and offer only
// what that window can do.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       IncognitoSettingsAreTheRegularProfiles) {
  using control_test::Find;
  using control_test::Frames;
  Profile *profile = browser()->GetProfile();
  Browser *host = ShowEmptySpace(profile);
  ASSERT_TRUE(host);
  TangentBrowserView *incognito = OpenedBy([&] { PressIncognitoKey(view_); });
  ASSERT_TRUE(incognito);
  NSWindow *window = WindowOf(incognito);
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  ASSERT_TRUE(incognito->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Settings sections") != nil; }));
  Frames(700);
  // The sidebar's own space strip is called Spaces too.
  control_test::ChromeControl controls(
      incognito,
      NSProcessInfo.processInfo.environment[@"TANGENT_COMMAND_CAPTURE"],
      @"Tangent Settings");

  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Spaces", .shot = @"incognito-spaces"}));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Incognito, active") != nil; }));
  EXPECT_TRUE(control_test::Goes(window, @"Switch to Test space"));
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Profiles", .shot = @"incognito-profiles"}));
  Frames(400);
  EXPECT_TRUE(control_test::Goes(window, @"Switch to Test space"));

  PrefService *prefs = profile->GetPrefs();
  ASSERT_FALSE(prefs->GetBoolean(prefs::kEnableDoNotTrack));
  incognito->OnGpuiEvent(
      R"({"type":"browser_setting_action","key":"do_not_track","value":"true"})");
  EXPECT_TRUE(prefs->GetBoolean(prefs::kEnableDoNotTrack));
  ASSERT_NO_FATAL_FAILURE(PressPrivacySwitches(incognito, prefs));

  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Autofill", .shot = @"incognito-autofill"}));
  Frames(400);
  ASSERT_EQ(host->tab_strip_model()->count(), 0);
  ASSERT_NO_FATAL_FAILURE(controls.Click(
      {.label = @"Saved Passwords", .shot = @"incognito-passwords"}));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return host->tab_strip_model()->count() == 1; }));
  EXPECT_EQ(incognito->browser()->GetTabStripModel()->count(), 1);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       PrivacySwitchesWorkWhileIncognitoIsOpen) {
  Profile *profile = browser()->GetProfile();
  ASSERT_TRUE(ShowEmptySpace(profile));
  // What an Incognito window brings along and Chromium's check hangs on.
  ASSERT_TRUE(profile->GetPrimaryOTRProfile(/*create_if_needed=*/true));
  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return control_test::Find(WindowOf(view_), @"Settings sections") != nil;
  }));
  control_test::Frames(700);
  ASSERT_NO_FATAL_FAILURE(PressPrivacySwitches(view_, profile->GetPrefs()));
  ExpectSystemInvariants();
}

// With the mode "secure" and no server, Chromium opens no website. Custom
// stored just that, and so did Clear. Nothing is looked up here: no page is
// opened while a server is set, and tests resolve no outside name.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       CustomSecureDnsNeedsAServer) {
  using control_test::Find;
  PrefService *local = g_browser_process->local_state();
  const auto stored = [&](const char *mode, const char *servers) {
    return local->GetString(prefs::kDnsOverHttpsMode) == mode &&
           local->GetString(prefs::kDnsOverHttpsTemplates) == servers;
  };
  constexpr char kQuad9[] = "https://dns.quad9.net/dns-query";
  privacy::UseSecureDnsWithoutServers(*local, /*automatic=*/true);
  ASSERT_TRUE(ShowEmptySpace(browser()->GetProfile()));
  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  NSWindow *window = WindowOf(view_);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Settings sections") != nil; }));
  control_test::Frames(700);
  control_test::ChromeControl controls = SettingsControls(view_);
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Privacy", .shot = @"dns-privacy"}));
  control_test::Frames(400);
  ASSERT_NO_FATAL_FAILURE(ScrollSettingsTo(view_, @"Custom"));
  const auto shows = [&](NSString *mode) {
    id page = Find(window, @"Tangent Settings");
    return base::test::RunUntil([&] {
      for (NSString *each in @[ @"Automatic", @"Custom", @"Off" ]) {
        if ([[Find(page, each) accessibilityValue] boolValue] !=
            [each isEqual:mode]) {
          return false;
        }
      }
      return true;
    });
  };
  EXPECT_TRUE(shows(@"Automatic"));
  EXPECT_TRUE(control_test::Goes(window, @"Use Quad9 Secure DNS"));

  // Custom opens the servers, and Automatic stays in force.
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Custom", .shot = @"dns-custom"}));
  EXPECT_TRUE(stored("automatic", ""));
  EXPECT_TRUE(shows(@"Automatic"));

  ASSERT_NO_FATAL_FAILURE(ScrollSettingsTo(view_, @"Use Quad9 Secure DNS"));
  ASSERT_NO_FATAL_FAILURE(controls.Click(
      {.label = @"Use Quad9 Secure DNS", .shot = @"dns-quad9"}));
  EXPECT_TRUE(base::test::RunUntil([&] { return stored("secure", kQuad9); }));
  EXPECT_TRUE(shows(@"Custom"));

  // What isn't a server changes nothing.
  view_->OnGpuiEvent(
      R"({"type":"browser_setting_action","key":"dns_over_https_templates","value":"dns.example"})");
  EXPECT_TRUE(stored("secure", kQuad9));

  ASSERT_NO_FATAL_FAILURE(
      ScrollSettingsTo(view_, @"Clear Custom DoH Provider URL"));
  ASSERT_NO_FATAL_FAILURE(controls.Click(
      {.label = @"Clear Custom DoH Provider URL", .shot = @"dns-clear"}));
  EXPECT_TRUE(base::test::RunUntil([&] { return stored("automatic", ""); }));
  EXPECT_TRUE(shows(@"Automatic"));

  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Off", .shot = @"dns-off"}));
  EXPECT_TRUE(base::test::RunUntil([&] { return stored("off", ""); }));
  EXPECT_TRUE(shows(@"Off"));
}

// The three address fields of Privacy, with a page that had the keyboard
// before Settings opened. The letters are key presses on the window, so they
// go where a person's go.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       PrivacyAddressesTakeLettersAfterAPageHadTheKeyboard) {
  using control_test::Find;
  PrefService *local = g_browser_process->local_state();
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  SelectTab(AddTab(host, true));
  content::WebContents *page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  NSWindow *window = WindowOf(view_);
  page->Focus();
  ASSERT_EQ(window.firstResponder,
            page->GetContentNativeView().GetNativeNSView());

  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Settings sections") != nil; }));
  control_test::Frames(700);
  control_test::ChromeControl controls = SettingsControls(view_);
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Privacy", .shot = @"fields-privacy"}));
  control_test::Frames(400);
  ASSERT_NO_FATAL_FAILURE(ScrollSettingsTo(view_, @"Custom"));
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Custom", .shot = @"fields-custom"}));

  const auto press = [&](unsigned short code, unichar character) {
    NSString *characters = [NSString stringWithCharacters:&character length:1];
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent keyEventWithType:type
                                         location:NSZeroPoint
                                    modifierFlags:0
                                        timestamp:NSProcessInfo.processInfo
                                                      .systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                       characters:characters
                      charactersIgnoringModifiers:characters
                                        isARepeat:NO
                                          keyCode:code]];
    }
    control_test::Frames(20);
  };
  // Clicks the field, types `address` and presses Return.
  const auto fill = [&](NSString *field, NSString *address) {
    ASSERT_NO_FATAL_FAILURE(ScrollSettingsTo(view_, field));
    const NSRect frame =
        [Find(Find(window, @"Tangent Settings"), field) accessibilityFrame];
    const NSPoint middle = NSMakePoint(NSMidX(frame), NSMidY(frame));
    controls.Drag(middle, middle, 1, [](int) {});
    for (NSUInteger i = 0; i < address.length; ++i) {
      press(0xFF, [address characterAtIndex:i]);
    }
    controls.Save([field stringByAppendingString:@"-typed"]);
    press(kVK_Return, '\r');
  };
  const auto stored = [&](const char *pref, const std::string &value) {
    return base::test::RunUntil([&] { return local->GetString(pref) == value; });
  };

  // An address that is none is refused, and one more try is typed after it.
  ASSERT_NO_FATAL_FAILURE(fill(@"Custom DoH Provider URL", @"https:"));
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsTemplates), "");
  EXPECT_NE(local->GetString(prefs::kDnsOverHttpsMode), "secure");
  ASSERT_NO_FATAL_FAILURE(
      fill(@"Custom DoH Provider URL", @"//dns.test/dns-query"));
  EXPECT_TRUE(
      stored(prefs::kDnsOverHttpsTemplates, "https://dns.test/dns-query"))
      << local->GetString(prefs::kDnsOverHttpsTemplates);
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsMode), "secure");

  ASSERT_NO_FATAL_FAILURE(
      fill(@"Component Updater Mirror URL", @"https://parts.test/json"));
  EXPECT_TRUE(stored(privacy::kComponentUpdaterProxyUrlPref,
                     "https://parts.test/json"))
      << local->GetString(privacy::kComponentUpdaterProxyUrlPref);
  ASSERT_NO_FATAL_FAILURE(
      fill(@"Extension Update Proxy URL", @"https://more.test/crx"));
  EXPECT_TRUE(
      stored(privacy::kExtensionUpdateProxyUrlPref, "https://more.test/crx"))
      << local->GetString(privacy::kExtensionUpdateProxyUrlPref);
}

// A mouse wheel and a trackpad over a list Secant scrolls, as AppKit sends
// them. The list's place is read from the rows macOS is told about.
class TangentWheelTest : public TangentEmptySpaceCommandTest {
protected:
  // The top edges, downwards from the window's top, of what `node` shows
  // well inside the window and `wanted` accepts, by name.
  using Rows = std::map<std::string, double>;
  void Collect(id node, base::FunctionRef<bool(NSString *, NSRect)> wanted,
               Rows &rows, std::set<std::string> &twice, int depth = 0) {
    if (depth > 64 ||
        ![node respondsToSelector:@selector(accessibilityChildren)] ||
        ![node respondsToSelector:@selector(accessibilityLabel)]) {
      return;
    }
    NSString *name = [node accessibilityLabel];
    if (!name.length) {
      name = [node accessibilityTitle];
    }
    const NSRect window = WindowOf(view_).frame;
    const NSRect frame = [node accessibilityFrame];
    if (name.length && NSHeight(frame) > 0 && NSHeight(frame) < 120 &&
        NSMaxY(frame) < NSMaxY(window) - 60 &&
        NSMinY(frame) > NSMinY(window) + 60 && wanted(name, frame)) {
      const std::string key = base::SysNSStringToUTF8(name);
      if (!rows.emplace(key, NSMaxY(window) - NSMaxY(frame)).second) {
        twice.insert(key);
      }
    }
    for (id child in [node accessibilityChildren]) {
      Collect(child, wanted, rows, twice, depth + 1);
    }
  }

  // Whether the list gets to `place`. A busy Mac draws late what a finger has
  // already moved.
  bool Reaches(base::FunctionRef<bool(double)> place) {
    return base::test::RunUntil([&] { return place(Offset()); });
  }

  // How far the list is scrolled from where it was first asked, in points.
  // Rows keep their distances, so each one seen places the ones beside it.
  double Offset() {
    Rows rows;
    std::set<std::string> twice;
    Collect(
        WindowOf(view_),
        [&](NSString *name, NSRect frame) { return wanted_.Run(name, frame); },
        rows, twice);
    for (const std::string &name : twice) {
      rows.erase(name);
    }
    std::vector<double> offsets;
    for (const auto &[name, top] : rows) {
      if (const auto known = places_.find(name); known != places_.end()) {
        offsets.push_back(known->second - top);
      }
    }
    if (offsets.empty()) {
      EXPECT_TRUE(places_.empty()) << "no row was seen before";
      offsets.push_back(0);
    }
    std::ranges::nth_element(offsets, offsets.begin() + offsets.size() / 2);
    const double offset = offsets[offsets.size() / 2];
    for (const auto &[name, top] : rows) {
      places_.emplace(name, top + offset);
    }
    return offset;
  }

  double Settled() {
    double last = Offset();
    for (int i = 0; i < 40; ++i) {
      control_test::Frames(120);
      const double now = Offset();
      if (std::abs(now - last) < 0.01) {
        return now;
      }
      last = now;
    }
    ADD_FAILURE() << "it never comes to rest";
    return last;
  }

  // Hands `event` to the view AppKit would, at `at_` in the window.
  NSEvent *Send(CGEventRef event) {
    NSWindow *window = WindowOf(view_);
    NSView *host = (NSView *)gpui_bridge_internal::HostViewFor(
        view_->gpui_handle());
    NSView *hit = [window.contentView
        hitTest:[window.contentView.superview convertPoint:at_ fromView:nil]];
    EXPECT_TRUE(hit);
    // An event made here has no window. The host view takes its place for one
    // in the window, views for one from the top of the screen.
    CGEventSetLocation(
        event,
        CGPointMake(at_.x, [hit isDescendantOf:host]
                               ? NSMaxY(NSScreen.screens.firstObject.frame) -
                                     at_.y
                               : NSHeight(window.contentView.frame) - at_.y));
    NSEvent *native = [NSEvent eventWithCGEvent:event];
    CFRelease(event);
    [hit scrollWheel:native];
    return native;
  }

  // Turns the wheel by `ticks`, up if positive, and returns how far a web
  // page would go: 40 points for a tick.
  double Turn(double ticks) {
    CGEventRef wheel =
        CGEventCreateScrollWheelEvent(nullptr, kCGScrollEventUnitLine, 1,
                                      static_cast<int32_t>(std::round(ticks)));
    CGEventSetDoubleValueField(wheel, kCGScrollWheelEventFixedPtDeltaAxis1,
                               ticks);
    NSEvent *event = Send(wheel);
    EXPECT_FALSE(event.hasPreciseScrollingDeltas);
    EXPECT_EQ(event.phase, NSEventPhaseNone);
    EXPECT_NEAR(event.deltaY, ticks, 0.01);
    return -40 * event.deltaY;
  }

  // Two fingers at `phase`, or the run-out after them at `momentum`, moving
  // the content by `points`, down if positive.
  double Fingers(int phase, int momentum, int points) {
    CGEventRef move = CGEventCreateScrollWheelEvent(
        nullptr, kCGScrollEventUnitPixel, 1, points);
    CGEventSetIntegerValueField(move, kCGScrollWheelEventScrollPhase, phase);
    CGEventSetIntegerValueField(move, kCGScrollWheelEventMomentumPhase,
                                momentum);
    NSEvent *event = Send(move);
    EXPECT_TRUE(event.hasPreciseScrollingDeltas);
    EXPECT_NE(event.phase | event.momentumPhase, NSEventPhaseNone);
    control_test::Frames(20);
    return -event.scrollingDeltaY;
  }

  // The furthest the list strays from `from` in the next while.
  double Strays(double from) {
    double furthest = 0;
    for (int i = 0; i < 12; ++i) {
      furthest = std::max(furthest, std::abs(Offset() - from));
      control_test::Frames(25);
    }
    return furthest;
  }

  // The whole list over which the pointer rests at `at`.
  void CheckList(NSPoint at,
                 base::RepeatingCallback<bool(NSString *, NSRect)> rows) {
    at_ = at;
    wanted_ = std::move(rows);
    places_.clear();
    Settled();
    ASSERT_GT(places_.size(), 2u);
    double top = 0;
    for (int i = 0; i < 20; ++i) {
      const double before = Settled();
      Turn(10);
      top = Settled();
      if (top == before) {
        break;
      }
    }

    // As far as on a web page, wheel after wheel, and back.
    double expected = top;
    for (double ticks : {-0.1, -1.0, -3.0, -1.0, 1.0, 3.0, 1.0, 0.1}) {
      SCOPED_TRACE(ticks);
      expected += Turn(ticks);
      EXPECT_NEAR(Settled(), expected, 1);
    }
    // A fast turn.
    Turn(-10);
    const double fast = Settled();
    EXPECT_GT(fast, top + 100);
    EXPECT_LE(fast, top + 401);

    // It stops at the top and holds nothing back there.
    for (int i = 0; i < 3; ++i) {
      Turn(10);
    }
    EXPECT_NEAR(Settled(), top, 0.6);
    Turn(10);
    EXPECT_LT(Strays(top), 0.6);
    double moved = Turn(-1);
    EXPECT_NEAR(Settled(), top + moved, 1);

    // The same at the bottom.
    double bottom = Settled();
    for (int i = 0; i < 40; ++i) {
      Turn(-10);
      const double now = Settled();
      if (now == bottom) {
        break;
      }
      bottom = now;
    }
    EXPECT_GT(bottom, top + 100);
    Turn(-10);
    EXPECT_LT(Strays(bottom), 0.6);
    moved = Turn(1);
    EXPECT_NEAR(Settled(), bottom + moved, 1);

    // Fingers move it point by point, pull it past its end while they are
    // down, and it comes back when they lift.
    for (int i = 0; i < 40 && Settled() > top + 0.6; ++i) {
      Turn(10);
    }
    Fingers(kCGScrollPhaseBegan, 0, 0);
    for (int i = 0; i < 6; ++i) {
      Fingers(kCGScrollPhaseChanged, 0, 20);
    }
    EXPECT_TRUE(Reaches([&](double now) { return now < top - 5; }));
    Fingers(kCGScrollPhaseEnded, 0, 0);
    EXPECT_NEAR(Settled(), top, 0.6);

    Fingers(kCGScrollPhaseBegan, 0, 0);
    double way = top;
    for (int i = 0; i < 4; ++i) {
      way += Fingers(kCGScrollPhaseChanged, 0, -15);
      EXPECT_TRUE(Reaches([&](double now) { return std::abs(now - way) <= 1; }))
          << i << ": " << Offset() << " and not " << way;
    }
    Fingers(kCGScrollPhaseEnded, 0, 0);
    way += Fingers(0, kCGMomentumScrollPhaseBegin, -10);
    way += Fingers(0, kCGMomentumScrollPhaseContinue, -5);
    Fingers(0, kCGMomentumScrollPhaseEnd, 0);
    EXPECT_NEAR(Settled(), way, 1);
    // And the wheel works straight after them.
    way += Turn(1);
    EXPECT_NEAR(Settled(), way, 1);
  }

  NSPoint at_ = NSZeroPoint;
  base::RepeatingCallback<bool(NSString *, NSRect)> wanted_;
  Rows places_;
};

IN_PROC_BROWSER_TEST_F(TangentWheelTest, SettingsScrollLikeAWebPage) {
  using control_test::Find;
  ASSERT_TRUE(ShowEmptySpace(browser()->GetProfile()));
  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  NSWindow *window = WindowOf(view_);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Settings sections") != nil; }));
  control_test::Frames(700);
  control_test::ChromeControl controls = SettingsControls(view_);
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Privacy", .shot = @"wheel-privacy"}));
  control_test::Frames(400);
  const double beside =
      NSMaxX([Find(window, @"Settings sections") accessibilityFrame]);
  ASSERT_NO_FATAL_FAILURE(CheckList(
      NSMakePoint(NSWidth(window.frame) * 0.75, NSHeight(window.frame) / 2),
      base::BindRepeating(
          [](double left, NSString *name, NSRect frame) {
            return NSMinX(frame) >= left;
          },
          beside)));
}

// The sidebar's events come through Chromium's views, not straight from
// AppKit.
IN_PROC_BROWSER_TEST_F(TangentWheelTest, TheSidebarScrollsLikeAWebPage) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  std::string first;
  for (int i = 0; i < 40; ++i) {
    const std::string tab =
        AddTab(host, i == 0,
               GURL(base::StringPrintf("data:text/html,<title>Row %02d</title>",
                                       i)));
    if (!i) {
      first = tab;
    }
  }
  SelectTab(first);
  // A row says "Untitled" until its page has loaded.
  for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
    ASSERT_TRUE(content::WaitForLoadStop(
        host->tab_strip_model()->GetWebContentsAt(i)));
  }
  NSWindow *window = WindowOf(view_);
  // Over the middle of a row, wherever the sidebar is.
  NSRect row = NSZeroRect;
  ASSERT_TRUE(base::test::RunUntil([&] {
    Rows rows;
    std::set<std::string> twice;
    Collect(
        window,
        [&](NSString *name, NSRect frame) {
          if (![name containsString:@"Row "]) {
            return false;
          }
          row = frame;
          return true;
        },
        rows, twice);
    return rows.size() > 4;
  }));
  control_test::Frames(700);
  const NSPoint at = [window
      convertPointFromScreen:NSMakePoint(NSMidX(row), NSMidY(window.frame))];
  ASSERT_NO_FATAL_FAILURE(
      CheckList(at, base::BindRepeating([](NSString *name, NSRect frame) {
                  return bool([name containsString:@"Row "]);
                })));
}

// What an older Tangent left behind is put right as the browser starts.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       PRE_StoredSecureDnsWithoutAServerIsAutomatic) {
  PrefService *local = g_browser_process->local_state();
  local->SetString(prefs::kDnsOverHttpsMode, "secure");
  local->SetString(prefs::kDnsOverHttpsTemplates, "");
}
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       StoredSecureDnsWithoutAServerIsAutomatic) {
  PrefService *local = g_browser_process->local_state();
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsMode), "automatic");
  // Servers that another mode left behind go, and good ones stay.
  local->SetString(prefs::kDnsOverHttpsTemplates, "https://dns.test/dns-query");
  privacy::RepairSecureDns(*local);
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsTemplates), "");
  ASSERT_TRUE(
      privacy::UseSecureDnsServers(*local, "https://dns.test/dns-query"));
  privacy::RepairSecureDns(*local);
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsMode), "secure");
  EXPECT_EQ(local->GetString(prefs::kDnsOverHttpsTemplates),
            "https://dns.test/dns-query");
}

class TangentFilterListUpdateTest : public TangentEmptySpaceCommandTest {
protected:
  void SetUp() override {
    extensions::ComponentLoader::EnableBackgroundExtensionsForTesting();
    TangentEmptySpaceCommandTest::SetUp();
  }

  // Runs `body` in uBlock Origin's own background page, with its list store as
  // `io`, and waits until it is through.
  void InUBlock(const std::string &body) {
    EXPECT_EQ(extensions::BackgroundScriptExecutor::ExecuteScript(
                  browser()->GetProfile(), kUBlockOriginExtensionId,
                  base::StrCat({"(async () => { try {"
                                "const io = (await import('/js/assets.js'))"
                                ".default;",
                                body,
                                "chrome.test.sendScriptResult('done');"
                                "} catch (e) {"
                                "chrome.test.sendScriptResult(String(e)); }"
                                "})()"}),
                  extensions::BackgroundScriptExecutor::ResultCapture::
                      kSendScriptResult),
              base::Value("done"));
  }

  // Whether the page says `words`. A status line has its words as its value,
  // where Find doesn't look.
  static bool Says(id node, NSString *words) {
    if ([node respondsToSelector:@selector(accessibilityValue)] &&
        [[node accessibilityValue] isEqual:words]) {
      return true;
    }
    if (![node respondsToSelector:@selector(accessibilityChildren)]) {
      return false;
    }
    for (id child in [node accessibilityChildren]) {
      if (Says(child, words)) {
        return true;
      }
    }
    return false;
  }
};

// The real button and the real uBlock Origin. No name outside resolves in a
// test, so the first press fails by itself; the later ones get their lists
// from this test.
IN_PROC_BROWSER_TEST_F(TangentFilterListUpdateTest, EveryPressSaysHowItEnded) {
  using control_test::Find;
  NSString *const button = @"Update Filter Lists";
  UBlockBridge *bridge = UBlockBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(bridge);
  bridge->Refresh();
  {
    // The blocker compiles its lists first, which a busy machine takes long
    // for.
    base::test::ScopedRunLoopTimeout timeout(FROM_HERE, base::Seconds(60));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return bridge->snapshot().ready &&
             !bridge->snapshot().filter_lists.empty();
    }));
  }

  ASSERT_TRUE(ShowEmptySpace(browser()->GetProfile()));
  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  NSWindow *window = WindowOf(view_);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Find(window, @"Settings sections") != nil; }));
  control_test::Frames(700);
  control_test::ChromeControl controls = SettingsControls(view_);
  ASSERT_NO_FATAL_FAILURE(
      controls.Click({.label = @"Ad Blocker", .shot = @"lists-section"}));
  control_test::Frames(400);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Find(window, button) != nil; }));
  NSRect at_rest = [Find(window, button) accessibilityFrame];
  const auto says = [&](NSString *line) {
    // A list that never arrives is waited for.
    base::test::ScopedRunLoopTimeout timeout(FROM_HERE, base::Seconds(30));
    return base::test::RunUntil([&] { return Says(window, line); });
  };
  // The pointer still rests on the button after a press, and Click checks
  // that arriving there shows.
  // After the keyboard, a press also takes the ring around the button away.
  const auto press = [&](NSString *shot, bool ringed = false) {
    controls.Move(NSMakePoint(NSMinX(at_rest) - 60, NSMinY(at_rest) - 60));
    controls.Click({.label = button,
                    .shot = shot,
                    .guard = ringed ? at_rest : NSZeroRect});
  };
  const auto pressable = [&] {
    return base::test::RunUntil(
        [&] { return [Find(window, button) isAccessibilityEnabled]; });
  };

  ASSERT_NO_FATAL_FAILURE(press(@"lists-fail"));
  EXPECT_TRUE(says(@"Couldn’t update some lists. Check your connection."));
  EXPECT_TRUE(pressable());

  // Every list in use is fresh now, so there is nothing to fetch.
  for (const UBlockFilterList &list : bridge->snapshot().filter_lists) {
    if (list.enabled) {
      InUBlock(base::StrCat({"await io.put('", list.key,
                             "', '! Title: T\\n||ads.example^\\n');"}));
    }
  }
  const int filters = bridge->snapshot().net_filter_count;
  ASSERT_GT(filters, 1000);
  ASSERT_TRUE(controls.TabTo(button, @"lists-current"));
  controls.Key(ui::VKEY_SPACE);
  EXPECT_TRUE(says(@"Already up to date"));
  EXPECT_TRUE(pressable());

  // The old number stays until uBlock has built the new filters. The lists
  // above have one each, so the sentence gets shorter and the button moves.
  EXPECT_EQ(bridge->snapshot().net_filter_count, filters);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return bridge->snapshot().net_filter_count < 100; }));
  control_test::Frames(400);
  at_rest = [Find(window, button) accessibilityFrame];

  // One is due, and its download takes a while. The button waits with it.
  InUBlock(R"(
    self.held = new Promise(resolve => { self.letGo = resolve; });
    io.fetchFilterList = async url => {
      await self.held;
      return { url, content: '! Title: T\n||more.example^\n' };
    };
    await io.purge('easylist');)");
  ASSERT_NO_FATAL_FAILURE(press(@"lists-updated", /*ringed=*/true));
  EXPECT_TRUE(says(@"Updating filter lists…"));
  EXPECT_FALSE([Find(window, button) isAccessibilityEnabled]);
  EXPECT_TRUE(NSEqualRects([Find(window, button) accessibilityFrame], at_rest));
  control_test::Frames(3500);
  EXPECT_TRUE(Says(window, @"Updating filter lists…"));
  // uBlock can say it has ended with a list still on its way.
  InUBlock("self.isUpdating = io.isUpdating; io.isUpdating = () => false;");
  control_test::Frames(2000);
  EXPECT_TRUE(Says(window, @"Updating filter lists…"));
  InUBlock("self.letGo(); io.isUpdating = self.isUpdating;");
  EXPECT_TRUE(says(@"Filter lists updated"));
  EXPECT_TRUE(pressable());

  // It says so once the list is in the filters, and not before.
  EXPECT_EQ(bridge->snapshot().net_filter_count, 2);

  // This one comes after uBlock has built its filters, and uBlock builds them
  // no second time by itself.
  control_test::Frames(400);
  at_rest = [Find(window, button) accessibilityFrame];
  InUBlock(R"(
    io.fetchFilterList = () => new Promise(() => {});
    await io.purge('easylist');
    io.isUpdating = () => false;)");
  ASSERT_NO_FATAL_FAILURE(press(@"lists-late"));
  EXPECT_TRUE(says(@"Updating filter lists…"));
  control_test::Frames(2500);
  InUBlock(R"(await io.put('easylist',
      '! Title: T\n||a.example^\n||b.example^\n||c.example^\n');)");
  EXPECT_TRUE(says(@"Filter lists updated"));
  EXPECT_EQ(bridge->snapshot().net_filter_count, 4);
  control_test::Frames(400);
  at_rest = [Find(window, button) accessibilityFrame];

  // uBlock never answers again.
  base::AutoReset<base::TimeDelta> soon(
      &UBlockBridge::UpdateAnswerLimitForTesting(), base::Seconds(2));
  InUBlock("vAPI.messaging.onPortMessage = () => {};");
  ASSERT_NO_FATAL_FAILURE(press(@"lists-silent"));
  EXPECT_TRUE(says(@"Couldn’t update some lists. Check your connection."));
  EXPECT_TRUE(pressable());
}

// A window shows about a second before its first space. Settings asked for in
// between waits for the space, and two presses ask for one page.
IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       APageAskedForWithoutASpaceOpensInTheNextOne) {
  const auto space = [] {
    return base::Uuid::GenerateRandomV4().AsLowercaseString();
  };
  const std::string gone = space(), other = space(), next = space();
  Browser *other_host = AddBoundSpace(other);
  Browser *next_host = AddBoundSpace(next);
  ASSERT_TRUE(AddBoundSpace(gone));
  ASSERT_TRUE(other_host);
  ASSERT_TRUE(next_host);
  SelectSpace(gone);
  TangentBrowserView *second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), other, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  base::RunLoop().RunUntilIdle();
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(gone, removed.GetCallback());
  ASSERT_EQ(removed.Get(), Status::kOk);
  ASSERT_FALSE(Record()->committed_space_id);

  for (int press = 0; press < 2; ++press) {
    events_.clear();
    ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
    ASSERT_TRUE(
        base::test::RunUntil([&] { return SawEvent(events::kNavigate); }));
  }
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(other_host->tab_strip_model()->count(), 0);
  EXPECT_EQ(next_host->tab_strip_model()->count(), 0);

  SelectSpace(next);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return next_host->tab_strip_model()->count() > 0; }));
  content::WebContents *page = next_host->tab_strip_model()->GetWebContentsAt(0);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == page;
  }));
  EXPECT_TRUE(TangentBrowserView::IsSecantOwnedPage(page));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(next_host->tab_strip_model()->count(), 1);
  EXPECT_EQ(other_host->tab_strip_model()->count(), 0);
  // It was for that one space, not for every later one.
  SelectSpace(other);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(other_host->tab_strip_model()->count(), 0);

  // A space that has Settings open already shows it, and gets no second tab.
  ASSERT_TRUE(AddBoundSpace(gone));
  AddTab(next_host, /*foreground=*/true);
  SelectSpace(gone);
  base::RunLoop().RunUntilIdle();
  base::test::TestFuture<Status> removed_again;
  service_->RemoveSpace(gone, removed_again.GetCallback());
  ASSERT_EQ(removed_again.Get(), Status::kOk);
  ASSERT_FALSE(Record()->committed_space_id);
  events_.clear();
  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(base::test::RunUntil([&] { return SawEvent(events::kNavigate); }));
  SelectSpace(next);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == page;
  }));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(next_host->tab_strip_model()->count(), 2);
  ExpectSystemInvariants();
}

// Settings and the other pages Tangent draws have no web contents to take the
// keyboard. Keys go to the window as AppKit sends them, so a renderer that
// still is first responder gets them and the test sees it.
class TangentDrawnPageKeyboardTest : public TangentEmptySpaceCommandTest {
protected:
  static void Press(NSWindow *window, unsigned short code, NSString *characters,
                    NSEventModifierFlags flags = 0) {
    for (NSEventType type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [window sendEvent:[NSEvent keyEventWithType:type
                                         location:NSZeroPoint
                                    modifierFlags:flags
                                        timestamp:NSProcessInfo.processInfo
                                                      .systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                       characters:characters
                      charactersIgnoringModifiers:characters
                                        isARepeat:NO
                                          keyCode:code]];
    }
  }
  static void Tab(NSWindow *window) { Press(window, kVK_Tab, @"\t"); }
  static void F6(NSWindow *window) {
    const unichar key = NSF6FunctionKey;
    Press(window, kVK_F6, [NSString stringWithCharacters:&key length:1],
          NSEventModifierFlagFunction);
  }

  // The name of what VoiceOver takes for focused in the window of `view`.
  static std::string Focused(TangentBrowserView *view) {
    id at = view->GetNativeViewAccessible().Get();
    // The chain ends at a node of the chrome, which does not answer.
    for (int depth = 0;
         [at respondsToSelector:@selector(accessibilityFocusedUIElement)] &&
         depth < 8;
         ++depth) {
      id next = [at accessibilityFocusedUIElement];
      if (!next || next == at) {
        break;
      }
      at = next;
    }
    NSString *name = [at accessibilityLabel];
    if (!name.length &&
        [at respondsToSelector:@selector(accessibilityTitle)]) {
      name = [at accessibilityTitle];
    }
    return base::SysNSStringToUTF8(name ?: @"");
  }
  static bool Reaches(TangentBrowserView *view, const std::string &name) {
    const bool reached =
        base::test::RunUntil([&] { return Focused(view) == name; });
    EXPECT_EQ(Focused(view), name);
    return reached;
  }

  // A page that counts the keys it gets.
  static GURL CountingPage() {
    return GURL("data:text/html,<title>Counts</title><script>keys=0;"
                "addEventListener('keydown',()=>++keys)</script>");
  }
  static content::WebContents *Page(Browser *host, const std::string &tab) {
    return TangentTabId::FindInModel(host->tab_strip_model(),
                                     base::Uuid::ParseLowercase(tab));
  }
  // Whether the next key goes to `page`.
  static bool TakesKeys(TangentBrowserView *view, content::WebContents *page) {
    NSWindow *window = WindowOf(view);
    NSView *renderer = page->GetContentNativeView().GetNativeNSView();
    EXPECT_TRUE(base::test::RunUntil(
        [&] { return window.firstResponder == renderer; }));
    content::SimulateEndOfPaintHoldingOnPrimaryMainFrame(page);
    const int before = content::EvalJs(page, "keys").ExtractInt();
    Press(window, kVK_ANSI_A, @"a");
    content::RunUntilInputProcessed(
        page->GetPrimaryMainFrame()->GetRenderWidgetHost());
    return content::EvalJs(page, "keys").ExtractInt() == before + 1;
  }
  static bool MakeKey(TangentBrowserView *view) {
    [WindowOf(view) makeKeyWindow];
    return base::test::RunUntil([&] { return view->GetWidget()->IsActive(); });
  }
};

IN_PROC_BROWSER_TEST_F(TangentDrawnPageKeyboardTest,
                       TabAfterOpeningSettingsGoesOnInSettings) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  ASSERT_TRUE(MakeKey(view_));
  const std::string web = AddTab(host, true, CountingPage());
  SelectTab(web);
  content::WebContents *page = Page(host, web);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  NSWindow *window = WindowOf(view_);
  page->Focus();
  ASSERT_TRUE(TakesKeys(view_, page));

  ASSERT_TRUE(view_->HandleBrowserCommand(IDC_OPTIONS));
  ASSERT_TRUE(Reaches(view_, "Settings"));
  Tab(window);
  ASSERT_TRUE(Reaches(view_, "General"));
  EXPECT_EQ(content::EvalJs(page, "keys"), 1) << "the page behind got the key";

  // F6 goes to the bars around the page and comes back to the same control,
  // as Escape does.
  for (const bool escape : {false, true}) {
    SCOPED_TRACE(escape);
    F6(window);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return view_->GetFocusManager()->GetFocusedView() == view_->chrome_pane();
    }));
    // VoiceOver hears of it with the next frame.
    EXPECT_TRUE(
        base::test::RunUntil([&] { return Focused(view_) != "General"; }));
    if (escape) {
      Press(window, kVK_Escape, @"\x1b");
    } else {
      F6(window);
    }
    ASSERT_TRUE(Reaches(view_, "General"));
  }

  // Each tab has the keyboard while it shows.
  const std::string settings =
      TangentTabId::GetOrCreate(service_->DisplayedContents(view_->viewport_id()))
          .AsLowercaseString();
  SelectTab(web);
  EXPECT_TRUE(TakesKeys(view_, page));
  SelectTab(settings);
  ASSERT_TRUE(Reaches(view_, "General"));
  Tab(window);
  ASSERT_TRUE(Reaches(view_, "Search"));

  // An address typed over Settings turns the tab into a web page, and back.
  content::WebContents *tab = Page(host, settings);
  ASSERT_TRUE(content::NavigateToURL(tab, CountingPage()));
  EXPECT_TRUE(TakesKeys(view_, tab));
  ASSERT_TRUE(content::NavigateToURL(tab, GURL("about:blank#tangent-settings")));
  ASSERT_TRUE(base::test::RunUntil([&] { return !Focused(view_).empty(); }));
  Tab(window);
  EXPECT_TRUE(base::test::RunUntil([&] {
    const std::string at = Focused(view_);
    return at == "General" || at == "Spaces";
  })) << Focused(view_);

  // Closing the tab uncovers the web page.
  host->tab_strip_model()->CloseWebContentsAt(
      host->tab_strip_model()->GetIndexOfWebContents(tab),
      TabCloseTypes::CLOSE_NONE);
  EXPECT_TRUE(TakesKeys(view_, page));
}

IN_PROC_BROWSER_TEST_F(TangentDrawnPageKeyboardTest,
                       SplitsAndWindowsKeepTheirOwnKeyboard) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  ASSERT_TRUE(MakeKey(view_));
  const std::string settings =
      AddTab(host, true, GURL("about:blank#tangent-settings"));
  const std::string web = AddTab(host, false, CountingPage());
  SelectTab(settings);
  content::WebContents *page = Page(host, web);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(view_->viewport_id(), TabTarget(web),
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);

  // Beside each other, the active one has it.
  SelectTab(settings);
  ASSERT_TRUE(Reaches(view_, "Settings"));
  Tab(WindowOf(view_));
  ASSERT_TRUE(Reaches(view_, "General"));
  SelectTab(web);
  EXPECT_TRUE(TakesKeys(view_, page));
  SelectTab(settings);
  ASSERT_TRUE(Reaches(view_, "General"));

  // A second window with Settings of its own.
  const std::string other = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *other_host = AddBoundSpace(other);
  ASSERT_TRUE(other_host);
  AddTab(other_host, true, GURL("about:blank#tangent-settings"));
  TangentBrowserView *second = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second->viewport_id(), other, selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_TRUE(MakeKey(second));
  ASSERT_TRUE(Reaches(second, "Settings"));
  Tab(WindowOf(second));
  Tab(WindowOf(second));
  ASSERT_TRUE(Reaches(second, "Search"));
  ASSERT_TRUE(MakeKey(view_));
  ASSERT_TRUE(Reaches(view_, "General"));
  Tab(WindowOf(view_));
  EXPECT_TRUE(Reaches(view_, "Search"));
  EXPECT_EQ(content::EvalJs(page, "keys"), 1);
}

// As in a web page: one click in the inactive half does what it says there and
// makes the half the active one, and the keyboard goes along.
IN_PROC_BROWSER_TEST_F(TangentDrawnPageKeyboardTest,
                       APressInTheInactiveHalfActsAndSelectsItsTab) {
  Browser *host = ShowEmptySpace(browser()->GetProfile());
  ASSERT_TRUE(host);
  ASSERT_TRUE(MakeKey(view_));
  const std::string settings =
      AddTab(host, true, GURL("about:blank#tangent-settings"));
  const std::string web = AddTab(host, false, CountingPage());
  SelectTab(settings);
  content::WebContents *page = Page(host, web);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(view_->viewport_id(), TabTarget(web),
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);
  SelectTab(web);
  ASSERT_TRUE(TakesKeys(view_, page));
  const auto displayed = [&] {
    return service_->DisplayedContents(view_->viewport_id());
  };
  ASSERT_EQ(displayed(), page);
  NSWindow *window = WindowOf(view_);
  ASSERT_TRUE(control_test::Goes(window, @"Add custom search engine"));

  // The mark of the active half moves as well, so not only the control changes.
  control_test::ChromeControl controls = SettingsControls(view_);
  ASSERT_NO_FATAL_FAILURE(controls.Click(
      {.label = @"Search", .shot = @"half-search", .navigates = true}));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return displayed() == Page(host, settings); }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return control_test::Find(window, @"Add custom search engine") != nil;
  }));
  ASSERT_TRUE(Reaches(view_, "Search"));
  Tab(window);
  ASSERT_TRUE(Reaches(view_, "Spaces"));
  EXPECT_EQ(content::EvalJs(page, "keys"), 1);

  // And back, by a click in the web page's half.
  SelectTab(web);
  EXPECT_TRUE(TakesKeys(view_, page));
}

// AppKit puts the buttons back whenever the window's title changes, and
// ignores a move made while it does so: they sat 5 points too high after every
// page load.
IN_PROC_BROWSER_TEST_F(TangentEmptySpaceCommandTest,
                       WindowButtonsStayPutWhenTheTitleChanges) {
  NSWindow *window = WindowOf(view_);
  const auto frames = [&] {
    std::vector<NSRect> rects;
    for (NSWindowButton kind : {NSWindowCloseButton, NSWindowMiniaturizeButton,
                                NSWindowZoomButton}) {
      NSButton *button = [window standardWindowButton:kind];
      rects.push_back([button convertRect:button.bounds toView:nil]);
    }
    return rects;
  };
  const auto placed = [&](const std::vector<NSRect> &rects) {
    return std::abs(NSMinX(rects[0]) - 16) < 0.5 &&
           std::ranges::all_of(rects, [&](NSRect rect) {
             return std::abs(NSHeight(window.frame) - NSMidY(rect) - 26) < 0.5;
           });
  };
  ASSERT_TRUE(base::test::RunUntil([&] { return placed(frames()); }));
  const std::vector<NSRect> before = frames();
  for (NSString *title in @[ @"One page", @"Another page", @"" ]) {
    window.title = title;
    EXPECT_TRUE(base::test::RunUntil([&] { return placed(frames()); }))
        << base::SysNSStringToUTF8(title);
    const std::vector<NSRect> after = frames();
    for (size_t i = 0; i < before.size(); ++i) {
      EXPECT_TRUE(NSEqualRects(before[i], after[i])) << i;
    }
  }
}

}  // namespace tangent::presentation_test
