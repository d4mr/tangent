#!/usr/bin/env python3
"""Wire TangentBrowserView into the Chromium build (Phase 2).

Idempotent, anchored on exact strings from the 150.0.7871.115 tree.
Run only AFTER the stock chrome build launches (Phase 1):

    python3 tangent-chromium/patches/apply-wiring.py chromium/src
    autoninja -C out/Tangent chrome

Revert with:  git checkout -- chrome/browser/ui/BUILD.gn \
    chrome/browser/ui/views/frame/browser_window_factory.cc
"""

import pathlib
import sys

PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[2]

EDITS = [
    # (file, anchor, insertion, marker-that-means-already-applied)
    (
        "chrome/browser/ui/views/frame/browser_view.h",
        "  gfx::Rect GetFindBarBoundingBox() const;\n",
        "  // TangentBrowserView positions the find bar against its GPUI content\n"
        "  // island instead of Chromium's hidden native toolbar.\n"
        "  virtual gfx::Rect GetFindBarBoundingBox() const;\n",
        "virtual gfx::Rect GetFindBarBoundingBox() const",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.h",
        "  ~JavaScriptTabModalDialogManagerDelegateDesktop() override;\n",
        "  ~JavaScriptTabModalDialogManagerDelegateDesktop() override;\n"
        "\n"
        "  // Tangent: a cross-profile tab transplanted into the active window is\n"
        "  // foremost even though it is absent from that window's TabStripModel.\n"
        "  static void SetContentsTransplanted(content::WebContents* contents,\n"
        "                                       bool transplanted);\n",
        "SetContentsTransplanted(content::WebContents* contents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        '#include "content/public/browser/navigation_handle.h"\n',
        '#include "content/public/browser/navigation_handle.h"\n'
        '#include "content/public/browser/web_contents_user_data.h"\n',
        "content/public/browser/web_contents_user_data.h",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)\n",
        "namespace {\n"
        "\n"
        "// Lifetime-safe marker for WebContents temporarily hosted by Tangent's\n"
        "// visible window. WebContents owns and automatically destroys the flag.\n"
        "class TangentTransplantedContents\n"
        "    : public content::WebContentsUserData<TangentTransplantedContents> {\n"
        " public:\n"
        "  ~TangentTransplantedContents() override = default;\n"
        "\n"
        " private:\n"
        "  explicit TangentTransplantedContents(content::WebContents* contents)\n"
        "      : WebContentsUserData(*contents) {}\n"
        "\n"
        "  friend WebContentsUserData;\n"
        "  WEB_CONTENTS_USER_DATA_KEY_DECL();\n"
        "};\n"
        "\n"
        "WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentTransplantedContents);\n"
        "\n"
        "}  // namespace\n"
        "\n"
        "#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)\n",
        "class TangentTransplantedContents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "void JavaScriptTabModalDialogManagerDelegateDesktop::WillRunDialog() {\n",
        "// static\n"
        "void JavaScriptTabModalDialogManagerDelegateDesktop::\n"
        "    SetContentsTransplanted(content::WebContents* contents,\n"
        "                             bool transplanted) {\n"
        "  if (transplanted) {\n"
        "    TangentTransplantedContents::CreateForWebContents(contents);\n"
        "  } else {\n"
        "    contents->RemoveUserData(TangentTransplantedContents::UserDataKey());\n"
        "  }\n"
        "}\n"
        "\n"
        "void JavaScriptTabModalDialogManagerDelegateDesktop::WillRunDialog() {\n",
        "TangentTransplantedContents::CreateForWebContents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "bool JavaScriptTabModalDialogManagerDelegateDesktop::IsWebContentsForemost() {\n",
        "bool JavaScriptTabModalDialogManagerDelegateDesktop::IsWebContentsForemost() {\n"
        "  if (TangentTransplantedContents::FromWebContents(web_contents_)) {\n"
        "    return true;\n"
        "  }\n"
        "\n",
        "TangentTransplantedContents::FromWebContents(web_contents_)",
    ),
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        '#include "ui/views/widget/widget.h"\n',
        '#include "ui/views/widget/widget.h"\n'
        "\n"
        "#if BUILDFLAG(IS_MAC)\n"
        '#include "tangent/browser/ui/views/tangent_browser_view.h"\n'
        "#endif\n",
        "tangent_browser_view.h",
    ),
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        "  view = new BrowserViewAsh(browser);\n",
        "  view = new BrowserViewAsh(browser);\n"
        "#elif BUILDFLAG(IS_MAC)\n"
        "  // Tangent: GPUI browser chrome.\n"
        "  view = new tangent::TangentBrowserView(browser);\n",
        "TangentBrowserView(browser)",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        '#include "chrome/browser/ui/browser_command_controller.h"\n',
        '#include "chrome/browser/ui/browser_command_controller.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        "  // The order of commands in this switch statement must match the function\n",
        "  // Tangent: offer the command to the GPUI chrome first (Cmd+T ->\n"
        "  // palette, etc.). Single funnel for menu, shortcuts, programmatic.\n"
        "  if (tangent::MaybeHandleBrowserCommand(browser_, id)) {\n"
        "    return true;\n"
        "  }\n"
        "\n"
        "  // The order of commands in this switch statement must match the function\n",
        "MaybeHandleBrowserCommand",
    ),
    (
        "chrome/browser/ui/browser.cc",
        '#include "chrome/browser/ui/browser.h"\n',
        '#include "chrome/browser/ui/browser.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
    ),
    (
        "chrome/browser/ui/browser.cc",
        "void Browser::TabStripEmpty() {\n",
        "void Browser::TabStripEmpty() {\n"
        "  // Tangent: a window whose last tab was taken by another window stays open\n"
        "  // showing a ghost viewport (bring-back UI) instead of closing.\n"
        "  if (tangent::ShouldKeepEmptyWindowOpen(this)) {\n"
        "    return;\n"
        "  }\n",
        "ShouldKeepEmptyWindowOpen",
    ),
    (
        "chrome/browser/ui/views/frame/browser_frame_view_mac.mm",
        '#include "chrome/browser/ui/views/frame/browser_frame_view_mac.h"\n',
        '#include "chrome/browser/ui/views/frame/browser_frame_view_mac.h"\n'
        "\n"
        '#include "tangent/browser/ui/views/tangent_browser_view.h"\n'
        '#include "ui/views/view_utils.h"\n',
        "tangent_browser_view.h",
    ),
    (
        "chrome/browser/ui/views/frame/browser_frame_view_mac.mm",
        "void BrowserFrameViewMac::OnPaint(gfx::Canvas* canvas) {\n",
        "void BrowserFrameViewMac::OnPaint(gfx::Canvas* canvas) {\n"
        "  // Tangent: the GPUI frame renders behind the compositor; painting the\n"
        "  // native frame color here would occlude it.\n"
        "  if (views::IsViewClass<tangent::TangentBrowserView>(GetBrowserView())) {\n"
        "    return;\n"
        "  }\n",
        "IsViewClass<tangent::TangentBrowserView>",
    ),
    # Tangent: re-enable Manifest V2 extensions completely. Neutralize the MV2
    # deprecation subsystem at its single predicate, allow MV2 past the
    # manifest-version policy/feature gate, and suppress the deprecation nag.
    (
        "extensions/browser/mv2_deprecation_impact_checker.cc",
        "  // The extension is an MV2 (or lower) extension; we should warn the user\n"
        "  // about it.\n"
        "  return true;\n",
        "  // Tangent: MV2 is a fully supported manifest version, so no extension is\n"
        "  // ever \"affected\" by the (neutralized) MV2 deprecation. Returning false here\n"
        "  // is the single chokepoint that disables the entire deprecation subsystem:\n"
        "  // the startup auto-disable sweep, install/enable blocking, the\n"
        "  // chrome://extensions deprecation panel, the \"MV2 disabled\" dialog, and\n"
        "  // metrics all route through this method (directly or via\n"
        "  // ManifestV2ExperimentManager). MV2 extensions a prior build auto-disabled\n"
        "  // are re-enabled on the next startup sweep\n"
        "  // (ManifestV2ExperimentManager::MaybeReEnableExtension).\n"
        "  return false;\n",
        "Tangent: MV2 is a fully supported manifest version",
    ),
    (
        "chrome/browser/extensions/extension_management.cc",
        "    Manifest::Type manifest_type) {\n"
        "  bool enabled_by_default =\n"
        "      !base::FeatureList::IsEnabled(\n"
        "          extensions_features::kExtensionsManifestV3Only) ||\n"
        "      manifest_version >= 3;\n",
        "    Manifest::Type manifest_type) {\n"
        "  // Tangent: never gate an extension out on manifest version. MV1/MV2 are\n"
        "  // treated as fully supported regardless of the ExtensionManifestV2Availability\n"
        "  // enterprise policy or the ManifestV3Only feature flag.\n"
        "  if (manifest_version <= 2) {\n"
        "    return true;\n"
        "  }\n"
        "  bool enabled_by_default =\n"
        "      !base::FeatureList::IsEnabled(\n"
        "          extensions_features::kExtensionsManifestV3Only) ||\n"
        "      manifest_version >= 3;\n",
        "Tangent: never gate an extension out on manifest version",
    ),
    (
        "extensions/common/extension.cc",
        "    // Emit a warning for unpacked extensions on Manifest V2 warning that\n"
        "    // MV2 is deprecated.\n"
        "    if (type == Manifest::Type::kExtension && manifest_version == 2 &&\n"
        "        Manifest::IsUnpackedLocation(location) &&\n"
        "        !g_silence_deprecated_manifest_version_warnings) {\n"
        "      *warning = errors::kManifestV2IsDeprecatedWarning;\n"
        "    }\n",
        "    // Tangent: MV2 is fully supported; never surface the deprecated-manifest\n"
        "    // install warning (nag UI) for unpacked MV2 extensions.\n",
        "never surface the deprecated-manifest",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "webui/settings/settings_utils_mac.mm",\n',
        '      "webui/settings/settings_utils_mac.mm",\n'
        "\n"
        "      # Tangent: GPUI browser chrome integration.\n"
        '      "//tangent/browser/ui/views/tangent_browser_view.cc",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.cc",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/spaces/space_registry.cc",\n'
        '      "//tangent/browser/spaces/space_registry.h",\n'
        '      "//tangent/browser/spaces/space_tab_registry.cc",\n'
        '      "//tangent/browser/spaces/space_tab_registry.h",\n'
        '      "//tangent/browser/ui/tangent_commands.cc",\n'
        '      "//tangent/browser/ui/tangent_commands.h",\n',
        "tangent_browser_view.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.h",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.mm",\n'
        '      "//tangent/browser/boosts/boost_registry.cc",\n'
        '      "//tangent/browser/boosts/boost_registry.h",\n'
        '      "//tangent/browser/boosts/boost_tab_helper.cc",\n'
        '      "//tangent/browser/boosts/boost_tab_helper.h",\n'
        '      "//tangent/browser/notes/notes_registry.cc",\n'
        '      "//tangent/browser/notes/notes_registry.h",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.cc",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.h",\n'
        '      "//tangent/browser/tangent_features.h",\n',
        "tangent_content_transplant.mm",
    ),
]


def main() -> int:
    if len(sys.argv) > 2:
        print(f"usage: {pathlib.Path(sys.argv[0]).name} [chromium-src]", file=sys.stderr)
        return 2

    src = (
        pathlib.Path(sys.argv[1]).resolve()
        if len(sys.argv) == 2
        else PROJECT_ROOT / "chromium/src"
    )
    if not (src / "chrome").is_dir():
        print(f"ERROR: Chromium source not found at {src}", file=sys.stderr)
        return 1

    for rel_path, anchor, insertion, applied_marker in EDITS:
        path = src / rel_path
        text = path.read_text()
        if applied_marker in text:
            print(f"already applied: {rel_path} ({applied_marker})")
            continue
        if anchor not in text:
            print(f"ERROR: anchor not found in {rel_path}:\n{anchor!r}")
            print("Upstream changed; update this script's anchors.")
            return 1
        path.write_text(text.replace(anchor, insertion, 1))
        print(f"patched: {rel_path}")
    print("done — rebuild with: autoninja -C out/Tangent chrome")
    return 0


if __name__ == "__main__":
    sys.exit(main())
