#!/bin/bash
# Use a fresh tangent_browser_tests snapshot, without touching a live profile.
set -euo pipefail
cd "$(dirname "$0")/.."
snapshot="${1:?Pass the snapshot from scripts/build-chromium.sh --snapshot tangent_browser_tests}"
python3 scripts/run_tangent_test.py
python3 scripts/fuzz_tangent_test.py

tests=(
    TangentRemoteTabsTest.Pointer
    TangentRemoteTabsTest.Space
    TangentRemoteTabsTest.Return
    TangentRemoteTabsTest.ReportsLeaveLocalStateAlone
    TangentWorkspacePresentationTest.ChromeCursors
    TangentUpdateCardTest.Installed
    TangentUpdateCardTest.Available
    TangentUpdateCardTest.Ready
    TangentUpdateCardTest.Download
    TangentUpdateCardTest.Disabled
    TangentUpdateCardTest.Stopped
    TangentUpdateCardTest.Return
    TangentUpdateCardTest.Space
    TangentUpdateCardTest.Escape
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
    TangentWorkspacePresentationTest.PipDragPreservesPointerOffsetOnRelease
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
    TangentPeekPageCommandTest.SplitUsesThisWindowsLastSingleTab
    TangentPeekPageCommandTest.TranslateReopensOnThePeekAndUsesOriginalText
)
filter="$(IFS=:; echo "${tests[*]}")"
results="$(mktemp)"
trap 'rm -f "$results"' EXIT
scripts/test-browser.sh "$snapshot" \
    --gtest_filter="$filter" --test-launcher-jobs=1 --test-launcher-retry-limit=0 \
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
