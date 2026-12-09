#!/usr/bin/env python3
"""Remove stock Chromium first-run, auto-import, What's New, and default-browser prompts.

Tangent owns its own first-run onboarding and multi-browser migration flow
(docs/onboarding-spec.md). Stock Chromium first-run dialogs, silent auto-import,
WebUI FRE sign-in prompts, What's New tabs, and stock default-browser nags must
never appear on launch.

Runs after the main Tangent wiring edits. Every replacement is exact and
idempotent against the pinned Chromium tree: an upstream drift is a hard error,
not a silently skipped product boundary.
"""

import pathlib
import sys


def require_marker(relative, marker, text):
    """The marker is the step's own already-applied test, so it must be in
    what the step writes, or the next run would apply the step again."""
    if marker not in text:
        raise RuntimeError(
            f"{relative}: marker {marker[:80]!r} is absent after the edit, "
            "so the next run would repeat it")


def replace_exact(root, relative, old, new, marker):
    path = root / relative
    text = path.read_text()
    if marker in text:
        print(f"already removed: {relative} ({marker})")
        return
    if old not in text:
        raise RuntimeError(
            f"anchor not found in {relative}: {old[:160]!r}")
    text = text.replace(old, new, 1)
    require_marker(relative, marker, text)
    path.write_text(text)
    print(f"removed: {relative} ({marker})")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {pathlib.Path(__file__).name} chromium-src",
              file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()

    edits = [
        # 1. Disable stock macOS/POSIX first-run consent/default-browser dialog.
        (
            "chrome/browser/first_run/first_run_internal_posix.cc",
            """bool ShouldShowFirstRunDialog() {
  if (g_forced_show_dialog_state != ForcedShowDialogState::kNotForced)
    return g_forced_show_dialog_state == ForcedShowDialogState::kForceShown;""",
            """bool ShouldShowFirstRunDialog() {
  // Tangent owns its own first-run onboarding surface (docs/onboarding-spec.md).
  // Never present Chromium's stock first-run consent or default-browser dialog.
  return false;""",
            "Tangent owns its own first-run onboarding surface",
        ),
        # 2. Disable silent stock AutoImport on first run so Tangent's Beat 1
        #    Migration Studio is the sole import gateway.
        (
            "chrome/browser/first_run/first_run.cc",
            """void AutoImport(
    Profile* profile,
    const std::string& import_bookmarks_path) {
  g_auto_import_state |= AUTO_IMPORT_CALLED;""",
            """void AutoImport(
    Profile* profile,
    const std::string& import_bookmarks_path) {
  // Tangent owns browser migration explicitly via Beat 1 Migration Studio.
  // Never silently auto-import from another browser during Chromium startup.
  g_auto_import_state |= AUTO_IMPORT_CALLED;
  return;""",
            "Never silently auto-import from another browser during Chromium startup",
        ),
        # 3. Disable Chromium's DICE WebUI First-Run Experience interception.
        (
            "chrome/browser/ui/startup/startup_browser_creator.cc",
            """#if BUILDFLAG(ENABLE_DICE_SUPPORT)
    auto* fre_service = FirstRunServiceFactory::GetForBrowserContext(profile);
    if (fre_service && fre_service->ShouldOpenFirstRun()) {
      // Show the FRE and let `OpenNewWindowForFirstRun()` handle the browser
      // launch. This `StartupBrowserCreator` will get destroyed when the method
      // returns so the relevant data is copied over and passed to the callback.
      fre_service->OpenFirstRunIfNeeded(base::BindOnce(
          &OpenNewWindowForFirstRun, command_line, profile, cur_dir,
          first_run_tabs_, process_startup, is_first_run));
      return;
    }
#endif""",
            """#if BUILDFLAG(ENABLE_DICE_SUPPORT)
    // Tangent owns first-run onboarding; Chromium's WebUI FRE is inert.
    (void)profile;
#endif""",
            "Chromium's WebUI FRE is inert",
        ),
        # 4. Disable stock DefaultBrowserPromptManager infobar / app-menu nag.
        #    Tangent owns the default-browser prompt in Beat 3 and Settings.
        (
            "chrome/browser/ui/startup/default_browser_prompt/default_browser_prompt_manager.cc",
            """bool DefaultBrowserPromptManager::MaybeShowPrompt() {
  SetAppMenuItemVisibility(true);

  if (!ShouldShowPrompts()) {
    return false;
  }""",
            """bool DefaultBrowserPromptManager::MaybeShowPrompt() {
  // Tangent owns default-browser onboarding (Beat 3) and settings; never show
  // stock Chromium default-browser infobars or app-menu badges.
  return false;""",
            "Tangent owns default-browser onboarding (Beat 3)",
        ),
        # 5. Disable stock What's New background fetch and startup tab injection.
        (
            "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
            """    if (tab.url == whats_new::GetWebUIStartupURL()) {
      whats_new::StartWhatsNewFetch(browser);
      continue;
    }""",
            """    if (tab.url == whats_new::GetWebUIStartupURL()) {
      // Tangent does not surface Chromium's What's New page.
      continue;
    }""",
            "Tangent does not surface Chromium's What's New page",
        ),
        # 6. Prevent master_prefs first-run tabs from being injected on startup.
        (
            "chrome/browser/chrome_browser_main.cc",
            """#if !BUILDFLAG(IS_ANDROID) && !BUILDFLAG(IS_CHROMEOS)
  if (first_run::IsChromeFirstRun()) {
    if (!base::CommandLine::ForCurrentProcess()->HasSwitch(switches::kApp) &&
        !base::CommandLine::ForCurrentProcess()->HasSwitch(switches::kAppId)) {
      browser_creator_->AddFirstRunTabs(master_prefs_->new_tabs);
    }
  }
#endif  // !BUILDFLAG(IS_ANDROID) && !BUILDFLAG(IS_CHROMEOS)""",
            """#if !BUILDFLAG(IS_ANDROID) && !BUILDFLAG(IS_CHROMEOS)
  // Tangent owns first-run presentation; never inject Chromium first-run tabs.
#endif  // !BUILDFLAG(IS_ANDROID) && !BUILDFLAG(IS_CHROMEOS)""",
            "never inject Chromium first-run tabs",
        ),
    ]

    for relative, old, new, marker in edits:
        replace_exact(root, relative, old, new, marker)

    return 0


if __name__ == "__main__":
    sys.exit(main())
