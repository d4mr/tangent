#!/bin/bash
# Use a fresh tangent_browser_tests snapshot, without touching a live profile.
set -euo pipefail
cd "$(dirname "$0")/.."
snapshot="${1:?Pass the snapshot from scripts/build-chromium.sh --snapshot tangent_browser_tests}"
# "routing" or "rare" runs one of the two parts.
part="${2:-all}"
case "$part" in all | routing | rare) ;; *) echo "Unknown part: $part" >&2; exit 2 ;; esac
# Includes the update card drag and relaunch regressions in both appearances.
rare() { python3 scripts/rare_states.py --snapshot "$snapshot"; }
[ "$part" != rare ] || { rare; exit; }
python3 scripts/run_tangent_test.py
python3 scripts/fuzz_tangent_test.py

tests=(
    TangentWorkspacePresentationTest.ChromeCursors
    TangentExternalLinkTest.RecentSpaceAcrossProfiles
    TangentExternalLinkTest.RecentSpaceWithinProfile
    TangentExternalLinkTest.BatchSkipsIncognito
    TangentExternalLinkTest.BatchWithoutRegularWindow
    TangentExternalLinkTest.LinkSurvivesAttachedSheet
    TangentOnboardingReadyTest.LinkWaitsBehindWelcome
    TangentWorkspacePresentationTest.SavedDataManagersOpenLockedInTheirOwnWindow
    TangentFrameClockTest.MonitorLeavesAnIdleWindowAsleep
    TangentWorkspacePresentationTest.FrameRateMonitorFollowsOnlyThisWindowsPage
    TangentOwnedSurfacesTest.BrowserWindowsRespectDisplayMode
    TangentOwnedSurfacesTest.MenuOutranksStaleDragZones
    TangentOwnedSurfacesTest.DownloadMenuReturnsTheFirstMoveAndClickToThePage
    TangentWindowConfirmTest.ExtensionContextMenuKeepsSiteControlsOnPinAndEndsOnRemove
    TangentOwnedSurfacesTest.DownloadsLeavesPageInteractiveAndEdgeResizable
    TangentOwnedSurfacesTest.ExtensionSidePanelDividerFollowsNativeDrag
    TangentOwnedSurfacesTest.ExtensionSidePanelSlideKeepsSplitPagesAligned
    TangentOwnedSurfacesTest.ExtensionSidePanelDefaultSurvivesInvokerClose
    TangentOwnedSurfacesTest.ExtensionPopupIsATangentPanelInTheWindow
    TangentOwnedSurfacesTest.ExtensionSidePanelRespectsTabScope
    TangentOwnedSurfacesTest.EveryBrowserTestRunsWithStrictSurfaces
    TangentOwnedSurfacesTest.UnownedSurfacesShowOnThePresentingViewport
    TangentWorkspacePresentationTest.PasskeyQrDialogUsesPresentingPaneWithOwnerDelegate
    TangentWorkspacePresentationTest.JavaScriptDialogsAreNativeSheetsThatAnswerThePage
    TangentWorkspacePresentationTest.ClosingATabEndsItsJavaScriptDialogSheet
    TangentWorkspacePresentationTest.FullscreenUsesViewportAndKeepsFramesFlowing
    TangentWorkspacePresentationTest.FullscreenNoticePreservesOriginAndShortcut
    TangentWorkspacePresentationTest.TwoFingersTakeTheVideoAsFarAsThePointerGoes
    TangentWorkspacePresentationTest.PipControlsStayCenteredWhenSeekReturns
    TangentWorkspacePresentationTest.PipMuteTracksOnlyThePresentedPlayer
    TangentWorkspacePresentationTest.SidebarMuteTargetsVideoWithoutMutingTabOrOtherAudio
    TangentWorkspacePresentationTest.ReturningToWindowKeepsSpaceOnTheDisplayedPage
    TangentWorkspacePresentationTest.SwitchingFavoritesKeepsSpaceOnTheDisplayedPage
    TangentWorkspacePresentationTest.AWindowThatLostItsTabClearsItsUrlBar
    TangentRestoreBrowserTest.RestoresFourPanesWithoutDividingAnotherSplit
    TangentRestoreBrowserTest.SavedSplitsRestoreEveryPaneInOrder
    TangentRestoreBrowserTest.FourPaneHistorySurvivesRestart
    TangentWorkspacePresentationTest.SplitEdgeDropsKeepFourLivePanes
    TangentWorkspacePresentationTest.SplitCreateRejectsPaneClaimedBySecondViewport
    TangentWorkspacePresentationTest.SuccessfulSplitCreatePublishesEventsAfterVerifiedNativeEffect
    TangentWorkspacePresentationTest.FailedSplitCreateLeavesProductionSelectionAndOrderUntouched
    TangentWorkspacePresentationTest.SplitTheIslandDoesNotShowIsNeverCreated
    TangentWorkspacePresentationTest.SplitMenuEligibilityMatchesTheGateway
    TangentWorkspacePresentationTest.SavedAndFavoritePairsOpenWithoutMovingEitherSource
    TangentWorkspacePresentationTest.OverviewPreparesBackgroundSpaceAndHonorsSibling
    TangentWorkspacePresentationTest.OverviewMovesPinnedAndOpenTabsByProfile
    TangentWorkspacePresentationTest.OverviewMovesSingleDisplayedTabToEmptySpace
    TangentWorkspacePresentationTest.BackHistoryChoosesExactEntryAndRejectsStaleMenu
    TangentWorkspacePresentationTest.RebindMovesTheSpacesTabsAndSavedFolder
    TangentWorkspacePresentationTest.WebRequestIdsRoundTripAcrossSpaces
    TangentWorkspacePresentationTest.NoTabIdCallsActOnTheDisplayedFavoriteNotTheHostTab
    TangentWorkspacePresentationTest.IncognitoViewportCreatesAndClosesASplit
    TangentPeekNavigationBrowserTest.RendererCrossSiteClickOpensLivePeekWithoutNavigatingFavoriteAndDismisses
    TangentPeekPageCommandTest.OpenInSplitLeavesTheOtherWindowsTab
    TangentPeekPageCommandTest.TranslateReopensOnThePeekAndUsesOriginalText
)
filter="$(IFS=:; echo "${tests[*]}")"
results="$(mktemp)"
trap 'rm -f "$results"' EXIT
# Each job has its own browser, profile and window, as in rare_states.py. Tests
# that need the machine to themselves are the serial ones in test-filters.json.
scripts/test-browser.sh "$snapshot" \
    --gtest_filter="$filter" --test-launcher-jobs=4 --test-launcher-retry-limit=0 \
    --test-launcher-timeout=120000 \
    --test-launcher-summary-output="$results"
# gtest silently accepts filters for tests removed or absent in an old build.
python3 - "$results" "${tests[@]}" <<'PY'
import json
import sys
from pathlib import Path

runs = json.loads(Path(sys.argv[1]).read_text())["per_iteration_data"]
for name in sys.argv[2:]:
    if not runs or any([r["status"] for r in run.get(name, [])] != ["SUCCESS"]
                       for run in runs):
        sys.exit(f"Missing or unsuccessful presentation regression: {name}")
PY

[ "$part" = routing ] || rare
