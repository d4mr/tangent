"""Compiler probes for both accepted constructs and deliberate regressions."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import analyze
import contracts


class CompilerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        analyze.build_tool()

    def compile(self, path, source):
        with tempfile.TemporaryDirectory() as tmp:
            unit = Path(tmp) / path
            unit.parent.mkdir(parents=True, exist_ok=True)
            unit.write_text(source)
            output = subprocess.check_output(
                [analyze.TOOL, analyze.LLVM / "bin/clang++", "-fsyntax-only",
                 "-std=c++20", "-Wno-objc-root-class", path], cwd=tmp, text=True)
            return [json.loads(line) for line in output.splitlines()]

    def test_unrelated_playback_does_not_resolve_refusal(self):
        rows = self.compile("tangent/browser/surfaces/tangent_protected_media.cc", """
            namespace content {
            struct WebContentsObserver { virtual void MediaStartedPlaying(); };
            struct WebContents {
              bool IsCurrentlyAudible();
              int GetCurrentlyPlayingVideoCount();
            };
            }
            struct Notice : content::WebContentsObserver {
              void MediaStartedPlaying() override {}
              bool Suppress(content::WebContents& page) {
                return page.IsCurrentlyAudible() || page.GetCurrentlyPlayingVideoCount();
              }
            };
        """)
        failures = contracts.collect(rows, {})[-1]
        self.assertEqual(sum("tab playback" in f for f in failures), 3, failures)

    def test_resolved_owner_through_alias_and_macro(self):
        rows = self.compile("tangent/browser/example.cc", r"""
            struct TabStripModel { void ActivateTabAt(int); };
            struct Other { void ActivateTabAt(int); };
            using Model = TabStripModel;
            #define ACTIVATE(m) (m).ActivateTabAt(1)
            void Allowed(Other& object) { ACTIVATE(object); }
            // model.ActivateTabAt(1)
            void Violation(Model& model) { ACTIVATE(model); }
        """)
        edges = contracts.collect(rows, {})[0]
        self.assertEqual(set(edges["writers"]), {"Violation -> TabStripModel::ActivateTabAt"})

    def test_remote_tabs_cannot_change_local_membership_or_selection(self):
        rows = self.compile("tangent/browser/sync/tangent_account_mac.mm", """
            struct TabStripModel {
              int count();
              void CloseAllTabs();
              void ActivateTabAt(int);
            };
            void Report(TabStripModel& tabs) {
              if (tabs.count()) {
                tabs.ActivateTabAt(0);
                tabs.CloseAllTabs();
              }
            }
        """)
        failures = contracts.collect(rows, {})[-1]
        self.assertEqual(sum("cannot mutate a local strip" in f for f in failures), 2, failures)

    def test_external_link_requires_window_choice_and_revalidation(self):
        path = "chrome/browser/app_controller_mac.mm"
        source = """
            namespace tangent {
            struct ExternalLinkTarget {
              static ExternalLinkTarget MostRecent();
              void ResolveWindow();
            };
            }
            namespace app_controller_mac { void RunInLastProfileSafely(); }
            void Navigate();
            void OpenStartupTabsInBrowser() { CHOOSE }
            void OpenStartupTabsInBrowserWithProfile(tangent::ExternalLinkTarget target) {
              RESOLVE
              Navigate();
            }
        """
        for choose, resolve, missing in [
            ("tangent::ExternalLinkTarget::MostRecent();", "target.ResolveWindow();", []),
            ("app_controller_mac::RunInLastProfileSafely();", "", ["MostRecent", "ResolveWindow"]),
            ("tangent::ExternalLinkTarget::MostRecent();", "", ["ResolveWindow"]),
        ]:
            with self.subTest(choose=choose, resolve=resolve):
                rows = self.compile(path, source.replace("CHOOSE", choose).replace("RESOLVE", resolve))
                failures = contracts.check(rows, {path: range(1, 30)})
                self.assertEqual(sorted(f.rsplit("::", 1)[-1] for f in failures
                                        if "ExternalLinkTarget::" in f), missing)

    def test_lazy_service_still_requires_early_factory(self):
        factory = self.compile("tangent/browser/lazy.cc", """
            struct ProfileKeyedServiceFactory {
              virtual void BuildServiceInstanceForBrowserContext() = 0;
            };
            namespace tangent {
            using Base = ProfileKeyedServiceFactory;
            namespace {
            struct LazyFactory : Base {
              static LazyFactory* GetInstance() { return nullptr; }
              void BuildServiceInstanceForBrowserContext() override {}
            };
            }
            void EnsureLazyFactoryBuilt() { LazyFactory::GetInstance(); }
            void GetForProfile() { LazyFactory::GetInstance(); }
            }
        """)
        for call in ["", "tangent::EnsureLazyFactoryBuilt();"]:
            startup = self.compile("chrome/browser/profiles/startup.cc", """
                namespace tangent { void EnsureLazyFactoryBuilt(); }
                struct ChromeBrowserMainExtraPartsProfiles {
                  static void EnsureBrowserContextKeyedServiceFactoriesBuilt() { CALL }
                  void PostProfileInit() { tangent::EnsureLazyFactoryBuilt(); }
                };
            """.replace("CALL", call))
            failures = contracts.collect(factory + startup, {})[-1]
            self.assertEqual(len(failures), 0 if call else 1, failures)
            if not call:
                self.assertIn("register tangent::LazyFactory", failures[0])

    def test_bundled_defaults_and_extension_card_permissions(self):
        rows = self.compile("tangent/browser/extensions/bundled_extensions.cc", """
            struct ToolbarActionsModel { void SetActionVisibility(); };
            void Defaults(ToolbarActionsModel& model) {
              [&] { model.SetActionVisibility(); }();
            }
        """)
        self.assertIn("toolbar pins", contracts.collect(rows, {})[-1][0])
        source = """
            namespace extensions {
            struct ManagementPolicy {
              bool UserMayModifySettings();
              bool MustRemainInstalled();
            };
            }
            namespace tangent {
            struct TangentExtensionsController {
              bool PermissionsFor(extensions::ManagementPolicy& policy) {
                return policy.UserMayModifySettings() EXTRA;
              }
            };
            }
        """
        for extra in ("", "&& !policy.MustRemainInstalled()"):
            rows = self.compile("tangent/browser/ui/views/tangent_extensions_controller.cc",
                                source.replace("EXTRA", extra))
            failures = contracts.collect(rows, {})[-1]
            self.assertEqual(len(failures), 0 if extra else 1, failures)

    def test_restore_notice_delivery_and_count(self):
        source = """
            namespace infobars {
            struct BrowserInfoBarManager { void ShowGlobally(); };
            }
            namespace session_restore_infobar {
            void IncrementInfoBarShownCount();
            struct SessionRestoreInfoBarManager {
              void InitTabStripTracker();
              void ShowInfoBar(infobars::BrowserInfoBarManager& bars) {
                ACTION
              }
            };
            }
            void OtherPrompt(infobars::BrowserInfoBarManager& bars) {
              bars.ShowGlobally();
            }
        """
        for action in ("", "InitTabStripTracker();", "bars.ShowGlobally();",
                       "IncrementInfoBarShownCount();"):
            with self.subTest(action=action):
                rows = self.compile(contracts.SESSION_RESTORE_INFOBAR_FILES[1],
                                    source.replace("ACTION", action))
                failures = contracts.collect(rows, {})[-1]
                self.assertEqual(len(failures), 1 if action else 0)

    def test_restore_fallback_metric_is_not_the_window_source(self):
        source = """
            namespace waap {
            enum class NewWindowCreationSource { kSessionRestoreFallback };
            }
            struct BrowserWindowCreateParams {
              enum class CreationSource { kUnknown, kStartupCreator };
              CreationSource creation_source = CreationSource::kUnknown;
            };
            void Create(BrowserWindowCreateParams, waap::NewWindowCreationSource);
            class SessionRestoreImpl {
              bool synchronous_;
              void FinishedTabCreation() {
                BrowserWindowCreateParams params;
                if (synchronous_)
                  params.creation_source = BrowserWindowCreateParams::CreationSource::kStartupCreator;
                Create(params, waap::NewWindowCreationSource::kSessionRestoreFallback);
              }
            };
        """

        def failures(code):
            rows = self.compile("chrome/browser/sessions/session_restore.cc", code)
            return contracts.collect(rows, {})[-1]

        self.assertEqual(failures(source), [])
        for broken in (source.replace("kStartupCreator", "kOther"),
                       source.replace("if (synchronous_)", "")):
            self.assertEqual(len(failures(broken)), 1)

    def test_native_menus_and_capture_use_the_actual_owners(self):
        source = """
            namespace views {
            struct MenuRunner { void RunMenuAt(); };
            struct Widget { void ReleaseCapture(); };
            struct View { virtual void OnMouseCaptureLost(); };
            }
            struct Other { void RunMenuAt(); };
            #define SHOW(x) (x).RunMenuAt()
            namespace tangent {
            using Runner = views::MenuRunner;
            struct TangentContextMenus {
              void RunContextMenu(Runner& r) { SHOW(r); }
            };
            void Good(Other& other, views::Widget& w) { SHOW(other); w.ReleaseCapture(); }
            void Bypass(Runner& r) { SHOW(r); }
            void Fake(views::View& root) { root.OnMouseCaptureLost(); }
            }
        """
        for path in ("tangent/browser/menu.cc", "chrome/browser/menu.cc"):
            rows = self.compile(path, source)
            if path.startswith("chrome/"):
                self.assertFalse(contracts.collect(rows, {})[-1])
            failures = contracts.collect(rows, {path: set(range(1, 20))})[-1]
            self.assertEqual(len(failures), 2, failures)
            self.assertIn("RunContextMenu", failures[0])
            self.assertIn("ReleaseCapture", failures[1])

    def test_installed_acknowledgement_is_independent_of_the_visible_phase(self):
        path = "tangent/browser/update/tangent_updater_mac.mm"
        rows = self.compile(path, """
            namespace {
            int CurrentNotice() { return 0; }
            void PublishNotice() { CurrentNotice(); }
            }
            void ActOnNotice() { CurrentNotice(); }
        """)
        failures = contracts.collect(rows, {})[-1]
        self.assertEqual(len(failures), 1, failures)
        self.assertIn("installed build", failures[0])

    def test_restart_cannot_recheck_or_gate_on_check_availability(self):
        path = "tangent/browser/update/tangent_updater_mac.mm"
        rows = self.compile(path, """
            @protocol TangentSPUUpdater
            @property(readonly) bool canCheckForUpdates;
            - (void)checkForUpdates;
            @end
            @interface Driver { id<TangentSPUUpdater> updater; }
            @end
            @implementation Driver
            - (void)checkForUpdateIfAllowed {
              if (updater.canCheckForUpdates) [updater checkForUpdates];
            }
            - (void)tangentUpdateAction:(id)sender {
              if (updater.canCheckForUpdates) [updater checkForUpdates];
            }
            @end
        """)
        failures = contracts.collect(rows, {})[-1]
        self.assertEqual(len(failures), 2, failures)
        self.assertTrue(all("staged reply" in f for f in failures))

    def test_native_menu_shortcuts(self):
        rows = self.compile("tangent/browser/shortcut.mm", """
            @interface NSMenu
            + (void)popUpContextMenu:(id)menu withEvent:(id)event forView:(id)view;
            @end
            namespace views { struct MenuRunner { void RunMenuAt(); }; }
            void bypass() {
              [NSMenu popUpContextMenu:0 withEvent:0 forView:0];
              auto run = &views::MenuRunner::RunMenuAt;
            }
        """)
        self.assertEqual(len(contracts.collect(rows, {})[-1]), 2)

    def test_menu_handoff_order_and_forwarding(self):
        source = """
            @interface Host
            @property(readonly) bool trackingContextMenu;
            @end
            namespace views {
            struct MenuRunner { void RunMenuAt(); };
            struct Widget { void ReleaseCapture(); };
            }
            namespace base { struct ScopedClosureRunner { void RunAndReset(); }; }
            namespace tangent {
            namespace gpui_bridge_internal {
            struct TangentGpuiApi { void (*window_handle_mouse)(); };
            }
            void Forward(Host* host, gpui_bridge_internal::TangentGpuiApi api) {
              if (!host || host.trackingContextMenu) return;
              api.window_handle_mouse();
              api.window_handle_mouse = nullptr;
            }
            void PauseContextMenuPointerMac();
            struct TangentBrowserView {
              views::Widget widget;
              void PrepareForNativeContextMenu() { widget.ReleaseCapture(); }
              void OnNativeContextMenuClosed();
            };
            struct TangentContextMenus {
              TangentBrowserView view;
              base::ScopedClosureRunner resume;
              void RunContextMenu(views::MenuRunner& runner) {
                PauseContextMenuPointerMac();
                view.PrepareForNativeContextMenu();
                runner.RunMenuAt();
              }
              void FinishTracking() {
                resume.RunAndReset();
                view.OnNativeContextMenuClosed();
              }
            };
            }
        """

        def failures(code):
            rows = self.compile("tangent/browser/menu.mm", code)
            return contracts.collect(rows, {}, require_menu=True)[-1]

        self.assertEqual(failures(source), [])
        for missing in ("widget.ReleaseCapture();", "resume.RunAndReset();", " || host.trackingContextMenu"):
            with self.subTest(missing=missing):
                self.assertEqual(len(failures(source.replace(missing, ""))), 1)
        self.assertEqual(len(failures(source.replace(" || host.", " && host."))), 1)
        self.assertEqual(len(failures(source.replace(" || host.", " || !host."))), 1)
        late = source.replace("PauseContextMenuPointerMac();\n                view.PrepareForNativeContextMenu();",
                              "view.PrepareForNativeContextMenu(); PauseContextMenuPointerMac();")
        self.assertEqual(len(failures(late)), 1)

    def pointer_failures(self, code):
        rows = self.compile("tangent/browser/pointer.mm", """
            @interface Host
            @property(readonly) bool trackingContextMenu;
            @property(readonly) id panel;
            @end
            typedef enum { TANGENT_MOUSE_DOWN, TANGENT_MOUSE_EXITED = 4 } Kind;
            namespace tangent {
            namespace gpui_bridge_internal {
            struct TangentGpuiApi { bool (*window_handle_mouse)(Host*, unsigned, double); };
            }
            gpui_bridge_internal::TangentGpuiApi g_api;
        """ + code + "}")
        failures = contracts.collect(rows, {})[-1]
        for failure in failures:
            self.assertIn("check trackingContextMenu", failure)
        return len(failures)

    def test_a_helper_counts_for_the_menu_check_in_its_body(self):
        source = """
            bool TakesPointer(Host* host) {
              if (!host) { return false; }
              return !host.trackingContextMenu && !host.panel;
            }
            bool Forward(Host* host, unsigned kind) {
              if (!TakesPointer(host)) { return false; }
              return g_api.window_handle_mouse(host, kind, 0);
            }
        """
        self.assertEqual(self.pointer_failures(source), 0)
        for old, new in [
            # Without the check, or with a helper that doesn't make it.
            ("if (!TakesPointer(host)) { return false; }", ""),
            ("!host.trackingContextMenu && ", ""),
            ("!host.trackingContextMenu &&", "!host.trackingContextMenu ||"),
            ("!host.trackingContextMenu", "host.trackingContextMenu"),
            ("if (!host) { return false; }", "if (!host) { return true; }"),
            ("return !host.tracking", "auto unused = [&] { return !host.trackingContextMenu; }; return host.panel || !host.tracking"),
            # The answer the wrong way round, or without effect.
            ("if (!TakesPointer(host))", "if (TakesPointer(host))"),
            ("if (!TakesPointer(host))", "if (kind && !TakesPointer(host))"),
            ("{ return false; }\n              return g_api", "{ kind = 0; }\n              return g_api"),
        ]:
            with self.subTest(old=old, new=new):
                self.assertEqual(source.count(old), 1)
                self.assertEqual(self.pointer_failures(source.replace(old, new)), 1)
        # One level only: a helper's helper isn't read.
        nested = source.replace("bool Forward", "bool Outer(Host* host) { return TakesPointer(host); }\n            bool Forward")
        self.assertEqual(self.pointer_failures(nested.replace("if (!TakesPointer", "if (!Outer")), 1)
        # A helper this file only declares can't be read either.
        declared = "bool TakesPointer(Host*);" + source[source.index("            bool Forward"):]
        self.assertEqual(self.pointer_failures(declared), 1)

    def test_only_the_pointer_leaving_needs_no_menu_check(self):
        source = """
            void Forget(Host* host, unsigned kind) {
              g_api.window_handle_mouse(host, TANGENT_MOUSE_EXITED, -1);
            }
        """
        self.assertEqual(self.pointer_failures(source), 0)
        for kind in ("TANGENT_MOUSE_DOWN", "kind", "4", "kind ? TANGENT_MOUSE_EXITED : TANGENT_MOUSE_DOWN"):
            with self.subTest(kind=kind):
                self.assertEqual(self.pointer_failures(source.replace("TANGENT_MOUSE_EXITED", kind)), 1)

    def test_direct_viewport_writes_even_from_a_friend(self):
        rows = self.compile("tangent/browser/spaces/adapter.cc", """
            namespace tangent {
            class ViewportRegistration {
              friend struct Adapter;
              int id_;
            };
            class DisplayContextRegistry {
              friend struct Adapter;
              int entries_;
              void ExchangeViewportShells();
            };
            struct TangentBrowserView { int viewport_id_; };
            struct Adapter {
              void Swap(DisplayContextRegistry& registry, ViewportRegistration& link,
                        TangentBrowserView& view) {
                registry.entries_ = 1;
                link.id_ = 2;
                view.viewport_id_ = 3;
                registry.ExchangeViewportShells();
              }
            };
            }
        """)
        failures = set(contracts.collect(rows, {})[-1])
        self.assertEqual(len(failures), 4, failures)
        self.assertEqual(sum("viewport identity" in f for f in failures), 3)
        self.assertTrue(any("exchange registrations" in f for f in failures))

    def test_profile_deletion_window_gateway(self):
        rows = self.compile("tangent/browser/profile.cc", """
            namespace tangent {
            void RecordViewportSessionSpace();
            namespace workspace {
              struct WorkspaceCoordinator { void TryReplaceViewportShells(); };
            }
            struct ProfileDeletionWindows {
              void Move(workspace::WorkspaceCoordinator& c) {
                c.TryReplaceViewportShells();
              }
            };
            struct SpaceRegistry {
              void MoveWindowsForDeletion();
              void OnProfileDeletionTargetReady() { MoveWindowsForDeletion(); }
              void Observer(workspace::WorkspaceCoordinator& c) {
                MoveWindowsForDeletion();
                c.TryReplaceViewportShells();
                RecordViewportSessionSpace();
              }
            };
            }
        """)
        failures = contracts.collect(rows, {})[-1]
        self.assertEqual(len(set(failures)), 3, failures)
        for reason in ("deletion gateway", "checked window batch", "session writer"):
            self.assertTrue(any(reason in message for message in failures), failures)

    def test_viz_test_recording_is_unavailable_to_production(self):
        rows = self.compile("components/viz/host/host_frame_sink_manager.cc", """
            namespace viz::mojom {
            struct FrameSinkManager {
              void CreateMetricsRecorderForTest();
              void GetPresentedFrameCount();
            };
            }
            void Sample(viz::mojom::FrameSinkManager& manager) {
              manager.CreateMetricsRecorderForTest();
              manager.GetPresentedFrameCount();
            }
        """)
        # Chromium's existing test helper is fine. A new production call is not.
        self.assertFalse(contracts.collect(rows, {})[-1])
        changed = {"components/viz/host/host_frame_sink_manager.cc": {9, 10}}
        failures = contracts.collect(rows, changed)[-1]
        self.assertEqual(len(failures), 1)
        self.assertIn(":9: Viz test recording", failures[0])

    def test_live_downloads_and_file_actions_are_independent_of_the_list(self):
        source = """
            namespace download { struct DownloadItem { int GetMimeType(); int GetState(); }; }
            namespace tangent {
            struct TangentDownloadsController {
              bool library_open_;
              void PushActive() {}
              void RunActivePush() { GUARD PushActive(); }
              int PrepareFileMenu(download::DownloadItem& item) { return item.QUERY(); }
            };
            }
        """
        def check(guard, query):
            code = source.replace("GUARD", guard).replace("QUERY", query)
            return contracts.collect(self.compile("tangent/browser/example.mm", code), {})[-1]
        self.assertFalse(check("", "GetState"))
        self.assertIn("closed Library", check("if (library_open_)", "GetState")[0])
        self.assertIn("independent of type", check("", "GetMimeType")[0])

    def test_download_history_accessor_does_not_load_history(self):
        source = """
            struct DownloadCoreService { void GetDownloadHistory(); void InitializeHistory(); };
            namespace tangent {
            struct TangentDownloadsController {
              void RebindProfile(DownloadCoreService& service) { service.CALL(); }
            };
            }
        """
        for call, invalid in (("GetDownloadHistory", True), ("InitializeHistory", False)):
            rows = self.compile("tangent/browser/example.cc", source.replace("CALL", call))
            self.assertEqual(bool(contracts.collect(rows, {})[-1]), invalid)

    def test_split_writers_include_restore_and_membership(self):
        rows = self.compile("tangent/browser/split.cc", """
            struct TabStripModel {
              void RestoreSplit();
              void MoveTabForSplit();
              void UpdateTabInSplit();
            };
            void Bypass(TabStripModel& model) {
              model.RestoreSplit();
              model.MoveTabForSplit();
              model.UpdateTabInSplit();
            }
        """)
        writers = contracts.collect(rows, {})[0]["writers"]
        self.assertEqual(set(writers), {
            f"Bypass -> TabStripModel::{name}"
            for name in ("RestoreSplit", "MoveTabForSplit", "UpdateTabInSplit")
        })

    def test_implicit_split_partner(self):
        source = """
            struct TabStripModel { void AddToNewSplit(int const (&)[2]);
                                  void AddToNewSplit(int const (&)[1]); };
            namespace tangent::production::SplitParticipants {
            void Commit(TabStripModel& model) { model.AddToNewSplit({1, 2}); }
            }
        """
        for arg, invalid in (("1, 2", False), ("1", True)):
            rows = self.compile("tangent/browser/split.cc", source.replace("1, 2", arg))
            self.assertEqual(bool(contracts.collect(rows, {})[-1]), invalid)

    def test_cursor_requires_this_windows_positive_guard(self):
        source = """
            enum { NSWindowStyleMaskFullScreen = 1 };
            @interface Window
            @property(readonly) unsigned styleMask;
            @end
            @interface NSCursor
            + (id)currentSystemCursor;
            @end
            @interface View
            @property(readonly) Window* window;
            @end
            @implementation View
            - (void)mouseEvent:(View*)other {
              if (GUARD [NSCursor currentSystemCursor]) {}
            }
            @end
        """
        mask = "(self.window.styleMask & NSWindowStyleMaskFullScreen)"
        for guard, valid in ((mask + " &&", True), ("!" + mask + " &&", False),
                             (mask + " ||", False), ("", False),
                             (mask.replace("self", "other") + " &&", False)):
            rows = self.compile("render_widget_host_view_cocoa.mm", source.replace("GUARD", guard))
            self.assertTrue(any(row[3] == "cursor" for row in rows))
            self.assertEqual(not contracts.collect(rows, {})[-1], valid)

    def test_new_default_virtual_requires_policy_and_override(self):
        rows = self.compile("tangent/browser/interface.cc", """
            struct TabListInterface { virtual void Surprise() {} };
        """)
        problems = contracts.check(rows, {})
        self.assertTrue(any("TabListInterface::Surprise" in p for p in problems))

    def test_same_name_overload_needs_distinct_policy(self):
        rows = self.compile("tangent/browser/interface.cc", """
            struct TabListInterface {
              virtual void ActivateTab() {}
              virtual void ActivateTab(int) {}
            };
        """)
        self.assertTrue(any("ambiguous overloads" in p for p in contracts.check(rows, {})))

    def test_required_fullscreen_hook_at_updated_stock_location(self):
        path = "chrome/browser/ui/browser_web_contents_delegate.cc"
        rows = self.compile(path, """namespace tangent { bool IsFullscreenForPage(); }
            struct BrowserWebContentsDelegate {
              bool GetDisplayMode() { return tangent::IsFullscreenForPage(); }
            };""")
        # A zero-context diff can include a deletion and a shifted addition.
        changed = contracts.added_lines(f"+++ b/{path}\n@@ -1 +1,0 @@\n@@ -3,0 +3 @@\n")
        self.assertEqual(changed[path], {3})
        missing = ("missing hooks edge BrowserWebContentsDelegate::GetDisplayMode"
                   " -> tangent::IsFullscreenForPage")
        self.assertNotIn(missing, contracts.check(rows, changed))
        self.assertIn(missing, contracts.check([], changed))

    def test_wrong_handler_is_detected(self):
        rows = self.compile("tangent/browser/extensions/tangent_extension_functions.cc", """
            void Wrong();
            struct pair { pair(const char*, void (*)()); };
            void MakeFixedFlatMap(pair (&&)[1]);
            void Install() { MakeFixedFlatMap({{"tabs.move", &Wrong}}); }
        """)
        problems = contracts.check(rows, {})
        self.assertTrue(any("unreviewed functions edge tabs.move -> Wrong" in p for p in problems))
        self.assertIn("missing functions edge tabs.move -> tangent::TabMove", problems)

    def test_changed_stock_code_and_bubble(self):
        rows = self.compile("chrome/browser/extensions/example.cc", """
            void Navigate();
            struct LocationBarBubbleDelegateView {
              LocationBarBubbleDelegateView(int, void*);
            };
            void Bypass() { Navigate(); LocationBarBubbleDelegateView view(0, nullptr); }
        """)
        edges = contracts.collect(rows, {})[0]
        self.assertIn("Bypass -> Navigate", edges["extension-hosts"])
        self.assertTrue(edges["bubbles"])

    def test_active_tab_changed_and_tab_hidden_callbacks_are_physical_reads(self):
        rows = self.compile("tangent/browser/example.cc", """
            struct TabStripSelectionChange { bool active_tab_changed() const; };
            namespace tabs {
            struct TabInterface {
              void RegisterWillBecomeHidden();
              void RegisterWillDeactivate();
            };
            }
            void Watch(const TabStripSelectionChange& sel, tabs::TabInterface& tab) {
              if (sel.active_tab_changed()) {
                tab.RegisterWillBecomeHidden();
                tab.RegisterWillDeactivate();
              }
            }
        """)
        physical = contracts.collect(rows, {})[0]["physical"]
        self.assertEqual(set(physical), {
            "Watch -> TabStripSelectionChange::active_tab_changed",
            "Watch -> tabs::TabInterface::RegisterWillBecomeHidden",
            "Watch -> tabs::TabInterface::RegisterWillDeactivate",
        })

    def test_present_unowned_surface_forbids_host_fallback(self):
        source = """
            namespace tangent {
            struct DisplayContextRegistry {
              static DisplayContextRegistry* GetInstance();
              void All();
              void AllByFocusRecency();
              void ForOwner();
              void ForContents();
            };
            namespace surfaces {
            void PresentUnownedSurface() {
              DisplayContextRegistry::GetInstance()->CALL();
            }
            }
            }
        """
        for call, invalid in (("All", True), ("AllByFocusRecency", True),
                              ("ForOwner", True), ("ForContents", False)):
            with self.subTest(call=call):
                rows = self.compile("tangent/browser/surfaces/unowned.cc",
                                    source.replace("CALL", call))
                failures = contracts.collect(rows, {})[-1]
                self.assertEqual(bool(failures), invalid, failures)

    def test_dialog_lifecycle_audits_unpatched_chromium_lines(self):
        path = "chrome/browser/ui/tabs/tab_dialog_manager.cc"
        rows = self.compile(path, """
            namespace tabs {
            struct TabInterface {
              bool IsActivated() const;
              void* GetBrowserWindowInterface() const;
              void RegisterWillBecomeHidden();
            };
            struct TabDialogManager {
              TabInterface* tab_;
              TabDialogManager() { tab_->RegisterWillBecomeHidden(); }
              bool GetDialogWidgetVisibility() {
                return tab_->IsActivated() && tab_->GetBrowserWindowInterface();
              }
            };
            }
        """)
        # Even with changed={} (unpatched lines in a dialog-lifecycle file),
        # every host/activation read must surface for review.
        edges = contracts.collect(rows, {})[0]["dialog-lifecycle"]
        self.assertEqual(set(edges), {
            "tabs::TabDialogManager::TabDialogManager -> tabs::TabInterface::RegisterWillBecomeHidden",
            "tabs::TabDialogManager::GetDialogWidgetVisibility -> tabs::TabInterface::IsActivated",
            "tabs::TabDialogManager::GetDialogWidgetVisibility -> tabs::TabInterface::GetBrowserWindowInterface",
        })

    def test_untyped_bubble_catches_non_location_bar_delegates(self):
        rows = self.compile("chrome/browser/ui/views/webid/example.cc", """
            namespace std {
            template <typename T>
            struct unique_ptr {
              unique_ptr() = default;
              explicit unique_ptr(T* p) : ptr(p) {}
              template <typename U>
              unique_ptr(unique_ptr<U>&& other) : ptr(other.ptr) {}
              T* ptr = nullptr;
            };
            template <typename T>
            unique_ptr<T> make_unique() { return unique_ptr<T>(new T()); }
            template <typename T>
            T&& move(T& x) { return static_cast<T&&>(x); }
            }
            namespace views {
            struct BubbleDialogDelegate {
              static void CreateBubble(BubbleDialogDelegate*);
              static void CreateBubbleDeprecated(std::unique_ptr<BubbleDialogDelegate>);
              static void CreateBubbleDeprecated(BubbleDialogDelegate*);
            };
            struct BubbleDialogDelegateView : BubbleDialogDelegate {
              template <typename T>
              static void CreateBubble(std::unique_ptr<T>);
              static void CreateBubble(BubbleDialogDelegateView*);
            };
            }
            struct LocationBarBubbleDelegateView : views::BubbleDialogDelegateView {};
            struct GoodBubble : LocationBarBubbleDelegateView {};
            struct AccountSelectionBubbleDelegate : views::BubbleDialogDelegate {};
            struct PlainBubbleView : views::BubbleDialogDelegateView {};

            void ShowGood(GoodBubble* raw, std::unique_ptr<GoodBubble> owned) {
              views::BubbleDialogDelegate::CreateBubble(raw);
              views::BubbleDialogDelegate::CreateBubbleDeprecated(
                  std::make_unique<GoodBubble>());
              views::BubbleDialogDelegate::CreateBubbleDeprecated(std::move(owned));
              views::BubbleDialogDelegateView::CreateBubble(new GoodBubble());
            }
            void ShowBad(AccountSelectionBubbleDelegate* fedcm,
                         views::BubbleDialogDelegate* base_ptr,
                         std::unique_ptr<PlainBubbleView> plain) {
              views::BubbleDialogDelegate::CreateBubbleDeprecated(fedcm);
              views::BubbleDialogDelegate::CreateBubbleDeprecated(
                  std::make_unique<AccountSelectionBubbleDelegate>());
              views::BubbleDialogDelegate::CreateBubbleDeprecated(base_ptr);
              views::BubbleDialogDelegateView::CreateBubble(std::move(plain));
            }
        """)
        untyped = contracts.collect(rows, {})[0]["untyped-bubbles"]
        self.assertEqual(set(untyped), {
            "ShowBad -> AccountSelectionBubbleDelegate",
            "ShowBad -> views::BubbleDialogDelegate",
            "ShowBad -> PlainBubbleView",
        })

    def test_dialog_widget_creation_tracked(self):
        rows = self.compile("chrome/browser/ui/views/webid/modal.cc", """
            namespace std {
            template <typename T>
            struct unique_ptr {
              template <typename U>
              unique_ptr(unique_ptr<U>&&) {}
              unique_ptr() = default;
            };
            template <typename T>
            unique_ptr<T> make_unique() { return unique_ptr<T>(); }
            }
            namespace views {
            struct WidgetDelegate {};
            struct DialogDelegate : WidgetDelegate {
              static void CreateDialogWidget(std::unique_ptr<WidgetDelegate>);
              static void CreateDialogWidget(WidgetDelegate*);
            };
            }
            struct AccountSelectionModalDelegate : views::DialogDelegate {};
            void ShowModal(AccountSelectionModalDelegate* raw) {
              views::DialogDelegate::CreateDialogWidget(
                  std::make_unique<AccountSelectionModalDelegate>());
              views::DialogDelegate::CreateDialogWidget(raw);
            }
        """)
        tab_dialogs = contracts.collect(rows, {})[0]["tab-dialogs"]
        self.assertEqual(set(tab_dialogs), {
            "ShowModal -> AccountSelectionModalDelegate",
        })

    def test_selection_fields_and_browser_enumeration_are_physical_reads(self):
        rows = self.compile("tangent/browser/example.cc", """
            struct TabStripSelectionChange {
              void* old_contents;
              void* new_contents;
              void* old_tab;
              void* new_tab;
            };
            struct TabStripModel {
              void GetActiveTabModel();
              void GetForegroundTabs();
            };
            namespace tabs {
            struct TabInterface {
              void RegisterDidActivate();
              void RegisterDidBecomeVisible();
            };
            }
            struct BrowserCollection { void ForEach(); };
            struct GlobalBrowserCollection : BrowserCollection {};
            struct ProfileBrowserCollection { void ForEach(); };
            void Inspect(const TabStripSelectionChange& sel,
                         TabStripModel& model,
                         tabs::TabInterface& tab,
                         GlobalBrowserCollection& global_browsers,
                         ProfileBrowserCollection& profile_browsers) {
              (void)sel.old_contents;
              (void)sel.new_contents;
              (void)sel.old_tab;
              (void)sel.new_tab;
              model.GetActiveTabModel();
              model.GetForegroundTabs();
              tab.RegisterDidActivate();
              tab.RegisterDidBecomeVisible();
              global_browsers.ForEach();
              profile_browsers.ForEach();
            }
        """)
        physical = contracts.collect(rows, {})[0]["physical"]
        self.assertEqual(set(physical), {
            "Inspect -> TabStripSelectionChange::old_contents",
            "Inspect -> TabStripSelectionChange::new_contents",
            "Inspect -> TabStripSelectionChange::old_tab",
            "Inspect -> TabStripSelectionChange::new_tab",
            "Inspect -> TabStripModel::GetActiveTabModel",
            "Inspect -> TabStripModel::GetForegroundTabs",
            "Inspect -> tabs::TabInterface::RegisterDidActivate",
            "Inspect -> tabs::TabInterface::RegisterDidBecomeVisible",
            "Inspect -> BrowserCollection::ForEach",
            "Inspect -> ProfileBrowserCollection::ForEach",
        })

    def test_chromium_160_extension_boundaries(self):
        path = "chrome/browser/extensions/api/tabs/tabs_api.cc"
        rows = self.compile(path, """
            namespace ui::mojom {
            enum class WindowOpenDisposition { kNewPopup };
            }
            namespace extensions {
            struct WindowController {
              void GetActiveTab();
              void GetBrowserWindowInterface();
            };
            struct TabsCaptureVisibleTabFunction {
              void GetWebContentsForID(WindowController& w) { w.GetActiveTab(); }
            };
            struct ChromeExtensionFunctionDetails {
              void GetCurrentWindowController(WindowController& w) {
                w.GetBrowserWindowInterface();
              }
            };
            }
            auto Open() { return ui::mojom::WindowOpenDisposition::kNewPopup; }
        """)
        edges = contracts.collect(rows, {})[0]
        self.assertEqual(len(edges["physical"]), 2)
        self.assertEqual(len(edges["hooks"]), 1)
        edges = contracts.collect(rows, {path: set(range(1, 30))})[0]
        self.assertIn("Open -> ui::mojom::WindowOpenDisposition::kNewPopup", edges["hooks"])

    def test_hidden_host_birth_hider_requires_was_hidden(self):
        source = """
            namespace content {
            struct WebContents {
              void UpdateWebContentsVisibility();
              void WasHidden();
            };
            }
            namespace tangent {
            struct TangentBrowserView {
              void HideIfUndisplayedInternalContents(content::WebContents* wc) {
                wc->CALL();
              }
            };
            }
        """
        for call, invalid in (("UpdateWebContentsVisibility", True),
                              ("WasHidden", False)):
            with self.subTest(call=call):
                rows = self.compile("tangent/browser/ui/views/bv.cc",
                                    source.replace("CALL", call))
                failures = contracts.collect(rows, {})[-1]
                self.assertEqual(bool(failures), invalid, failures)

    def test_browser_view_host_binding_requires_guard(self):
        rows = self.compile("chrome/browser/ui/views/frame/browser_view.cc", """
            struct ContentsWebView { void SetWebContents(); };
            namespace infobars {
            struct InfoBarContainer { void ChangeInfoBarManager(); };
            }
            struct MultiContentsView { void EnterSplitView(); };
            struct BrowserView {
              ContentsWebView contents;
              infobars::InfoBarContainer infobar;
              MultiContentsView multi;
              bool ShouldBindActiveContentsToBrowserView();
              ~BrowserView() { contents.SetWebContents(); }
              void SafeBind() {
                if (!ShouldBindActiveContentsToBrowserView()) return;
                contents.SetWebContents();
                infobar.ChangeInfoBarManager();
                multi.EnterSplitView();
              }
              void UnsafeBind() {
                contents.SetWebContents();
                infobar.ChangeInfoBarManager();
                multi.EnterSplitView();
              }
            };
        """)
        bindings = contracts.collect(rows, {})[0]["host-binding"]
        self.assertEqual(set(bindings), {
            "BrowserView::UnsafeBind -> ContentsWebView::SetWebContents",
            "BrowserView::UnsafeBind -> infobars::InfoBarContainer::ChangeInfoBarManager",
            "BrowserView::UnsafeBind -> MultiContentsView::EnterSplitView",
        })

    def test_tab_dialog_clients_and_active_contents_anchor_tracked(self):
        rows = self.compile("chrome/browser/ui/views/webid/fedcm.cc", """
            namespace tabs {
            struct TabDialogManager {
              void ShowDialog();
              void CreateAndShowDialog();
              void CreateTabScopedDialog();
            };
            }
            const int kActiveContentsWebViewRetrievalId = 1;
            int GetAnchorView() {
              // kActiveContentsWebViewRetrievalId in comment must be ignored.
              return kActiveContentsWebViewRetrievalId;
            }
            void Open(tabs::TabDialogManager& mgr) {
              mgr.ShowDialog();
              mgr.CreateAndShowDialog();
              mgr.CreateTabScopedDialog();
            }
        """)
        tab_dialogs = contracts.collect(rows, {})[0]["tab-dialogs"]
        self.assertEqual(set(tab_dialogs), {
            "GetAnchorView -> kActiveContentsWebViewRetrievalId",
            "Open -> tabs::TabDialogManager::ShowDialog",
            "Open -> tabs::TabDialogManager::CreateAndShowDialog",
            "Open -> tabs::TabDialogManager::CreateTabScopedDialog",
        })


if __name__ == "__main__":
    unittest.main()
