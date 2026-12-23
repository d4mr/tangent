// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Each journey runs first with the mouse, then after relaunch with the
// keyboard. Steps share the live owner until a new setup is requested.
// STATE(production phase, picture, setup, controls and their receipts...)
// Keep names unique across journeys. scripts/rare_states.py checks these
// against the product enums and the results of the linked browser tests.
JOURNEY(ShippingAddress)
STATE("SurfaceFacts.AddressSave", AddressSave, NewAddress, &TangentRareStateTest::AcceptAddress)
STATE("SurfaceFacts.AddressSave", AddressUpdate, ChangedAddress, &TangentRareStateTest::AcceptAddressUpdate)

JOURNEY(AddressDismissal)
STATE("SurfaceFacts.AddressSave", AddressDecline, NewAddress, &TangentRareStateTest::DeclineAddress)
STATE("SurfaceFacts.AddressSave", AddressNarrow, LongAddress, &TangentRareStateTest::CloseAddress)

JOURNEY(Installed)
STATE("installed", Installed, Install, &TangentRareStateTest::OpenNotes, &TangentRareStateTest::Acknowledge)

JOURNEY(Available)
STATE("available", Available, Offer, &TangentRareStateTest::Dismiss)

JOURNEY(Download)
STATE("available", Offer, Offer, &TangentRareStateTest::Expand)
STATE("available", OfferOpen, Continue, &TangentRareStateTest::OpenNotes, &TangentRareStateTest::EnableAuto, &TangentRareStateTest::DisableAuto, &TangentRareStateTest::Download)
STATE("downloading", UnknownLength, Continue, &TangentRareStateTest::ShowProgress)
STATE("downloading", Percent, ReceiveBytes, &TangentRareStateTest::ShowProgress)
STATE("preparing", Preparing, Extract, &TangentRareStateTest::Dismiss)

JOURNEY(Restart)
STATE("ready-on-quit", Ready, Stage, &TangentRareStateTest::Expand)
STATE("ready-on-quit", ReadyOpen, Continue, &TangentRareStateTest::OpenNotes, &TangentRareStateTest::EnableAuto, &TangentRareStateTest::Restart)
STATE("restarting", Restarting, Continue, &TangentRareStateTest::ShowRestart)
STATE("waiting-for-quit", Waiting, WaitForQuit, &TangentRareStateTest::RetryQuit)
STATE("quit-requested", QuitRequested, Continue, &TangentRareStateTest::Dismiss)

JOURNEY(Disabled)
STATE("available", Disabled, BlockChecks, &TangentRareStateTest::DisabledAuto, &TangentRareStateTest::DisabledDownload, &TangentRareStateTest::Dismiss)
STATE("ready-on-quit", ReadyBusy, BlockStagedChecks, &TangentRareStateTest::DisabledAuto, &TangentRareStateTest::Restart)
STATE("restarting", RestartBusy, Continue, &TangentRareStateTest::Dismiss)

JOURNEY(Transfer)
STATE("downloading", UnknownClose, BeginDownload, &TangentRareStateTest::Dismiss)
STATE("downloading", PercentClose, DownloadBytes, &TangentRareStateTest::Dismiss)
STATE("waiting-for-quit", WaitingClose, DelayQuit, &TangentRareStateTest::Dismiss)
STATE("restart-failed", Stopped, FailRestart, &TangentRareStateTest::Dismiss)

JOURNEY(Background)
STATE("idle", Idle, Launch, &TangentRareStateTest::NoCard)
STATE("checking", Checking, Check, &TangentRareStateTest::NoCard)
STATE("idle", Interrupted, Interrupt, &TangentRareStateTest::NoCard)
STATE("up-to-date", UpToDate, NoUpdate, &TangentRareStateTest::NoCard)
STATE("error", Error, FailCheck, &TangentRareStateTest::NoCard)

JOURNEY(Footer)
STATE("installed", UpdateBoth, Both, &TangentRareStateTest::Acknowledge)
STATE("idle", Both, Continue, &TangentRareStateTest::NoCard)
STATE("installed", UpdateMedia, Media, &TangentRareStateTest::Acknowledge)
STATE("idle", Media, Continue, &TangentRareStateTest::NoCard)
STATE("installed", UpdateFile, File, &TangentRareStateTest::Acknowledge)
STATE("idle", File, Continue, &TangentRareStateTest::NoCard)
STATE("installed", UpdateOnly, Neither, &TangentRareStateTest::Acknowledge)
STATE("idle", Empty, Continue, &TangentRareStateTest::NoCard)

JOURNEY(OnboardingSync)
STATE("OnboardingBeat.Sync", SyncOffer, SetupSync, &TangentRareStateTest::SyncBackAndForward, &TangentRareStateTest::SyncSound, &TangentRareStateTest::SyncNotNow)
STATE("OnboardingBeat.Sync", SyncMuted, ReturnToSync, &TangentRareStateTest::SyncSkip)
STATE("OnboardingBeat.Sync", SyncNarrow, NarrowSync, &TangentRareStateTest::SyncOpen)
STATE("Account.Welcome", SyncEmail, Continue, &TangentRareStateTest::SyncPassword)
STATE("Account.Password", SyncPassword, Continue, &TangentRareStateTest::SubmitPassword)
STATE("Account.SigningIn", SyncPending, Continue, &TangentRareStateTest::RefusePassword)
STATE("Account.Refused", SyncRefused, Continue, &TangentRareStateTest::CloseSync)

JOURNEY(OnboardingImport)
STATE("Page.Summary", ImportSummary, ImportChoice, &TangentRareStateTest::ToggleImportPasswords)
STATE("Page.Keychain", ImportApproval, ExplainApproval, &TangentRareStateTest::LeaveApproval)
STATE("Page.Committing", ImportWaiting, HoldApproval, &TangentRareStateTest::DenyApproval)
STATE("Page.Done", ImportDenied, Continue, &TangentRareStateTest::RetryImport)
STATE("Page.Done", ImportResult, Continue, &TangentRareStateTest::LeaveImport)

JOURNEY(Account)
STATE("Account.Unavailable", AccountDone, AccountUnavailable, &TangentRareStateTest::AccountDone)
STATE("Account.Unavailable", AccountClose, AccountUnavailable, &TangentRareStateTest::AccountClose)

JOURNEY(FavoritesHint)
STATE("Hint.Favorites", Favorites, Hint, &TangentRareStateTest::HideHint)

JOURNEY(Downloads)
STATE("DownloadState.InProgress", DownloadingFile, InProgress, &TangentRareStateTest::OpenDownloads)
STATE("DownloadState.InProgress", UnknownFile, UnknownFile, &TangentRareStateTest::OpenDownloads)
STATE("DownloadState.Paused", PausedFile, Paused, &TangentRareStateTest::OpenDownloads)
STATE("DownloadState.Held", HeldFile, Held, &TangentRareStateTest::OpenDownloads)
STATE("DownloadState.Complete", FinishedFile, CompletedFile, &TangentRareStateTest::OpenDownloads)

JOURNEY(Extension)
STATE("InstallPhase.Prompt", InstallPrompt, ExtensionPrompt, &TangentRareStateTest::CancelInstall)
STATE("SurfaceFacts.ExtensionInstall", InstallAccept, ExtensionPrompt, &TangentRareStateTest::AcceptInstall)
STATE("InstallPhase.Installing", Installing, Continue, &TangentRareStateTest::Installing)
STATE("InstallPhase.Failed", InstallFailed, FailInstall, &TangentRareStateTest::DismissInstall)

JOURNEY(ExtensionAdded)
STATE("InstallPhase.Installed", AddedClose, InstalledExtension, &TangentRareStateTest::DismissInstall)
STATE("InstallPhase.Installed", AddedLink, InstalledExtension, &TangentRareStateTest::OpenShortcuts)

JOURNEY(Playback)
STATE("Media.Playing", Playing, StartPlayback, &TangentRareStateTest::Mute)
STATE("Media.Muted", Muted, Continue, &TangentRareStateTest::Unmute, &TangentRareStateTest::Pause)
STATE("Media.Paused", Paused, Continue, &TangentRareStateTest::Play)

JOURNEY(Permission)
STATE("PermissionKind.MidiSysex", MidiAllow, Midi, &TangentRareStateTest::Grant)
STATE("SurfaceFacts.Permission", MidiDeny, Midi, &TangentRareStateTest::Deny)
STATE("SurfaceFacts.Permission", MidiCancel, Midi, &TangentRareStateTest::Cancel)
STATE("PermissionKind.Geolocation", LocationOnce, Location, &TangentRareStateTest::Once)

JOURNEY(FairPlay)
STATE("SurfaceFacts.InfoBar", FairPlay, FairPlay, &TangentRareStateTest::PlayWebKit)

JOURNEY(FairPlayAlways)
STATE("FairPlay.Remember", FairPlayNarrow, NarrowFairPlay, &TangentRareStateTest::AlwaysWebKit)

JOURNEY(FairPlayClose)
STATE("FairPlay.Dismiss", FairPlayClose, FairPlay, &TangentRareStateTest::CloseFairPlay)

JOURNEY(FairPlayPrivate)
STATE("FairPlay.Private", FairPlayPrivate, FairPlay, &TangentRareStateTest::PlayWebKit)

JOURNEY(FairPlayPrivateClose)
STATE("FairPlay.Private", FairPlayPrivateClose, FairPlay, &TangentRareStateTest::CloseFairPlay)

JOURNEY(FairPlayPeek)
STATE("FairPlay.Peek", FairPlayPeek, FairPlayPeek, &TangentRareStateTest::ClosePeekNotice)

JOURNEY(FairPlayInsecure)
STATE("FairPlay.Insecure", FairPlayInsecure, InsecureFairPlay, &TangentRareStateTest::CloseFairPlay)

JOURNEY(CrashReload)
STATE("SurfaceFacts.SadTab", CrashReload, Crash, &TangentRareStateTest::Reload)

JOURNEY(CrashHelp)
STATE("SurfaceFacts.SadTab", CrashHelp, Crash, &TangentRareStateTest::Help)

JOURNEY(SignIn)
STATE("SignInState.Choose", SignInChoose, SeveralAccounts, &TangentRareStateTest::PickNewAccount)
STATE("SignInState.Confirm", SignInConfirm, Continue, &TangentRareStateTest::ReadPrivacy, &TangentRareStateTest::ReadTerms, &TangentRareStateTest::BackToAccounts, &TangentRareStateTest::PickNewAccount, &TangentRareStateTest::AgreeToSignIn)
STATE("SignInState.Verifying", SignInVerifying, Continue, &TangentRareStateTest::CloseSignIn)

JOURNEY(SignInKnown)
STATE("SurfaceFacts.FedCm", SignInKnown, KnownAccount, &TangentRareStateTest::UseAnotherAccount, &TangentRareStateTest::AgreeToSignIn)
STATE("SurfaceFacts.FedCm", SignInNarrow, NarrowSignIn, &TangentRareStateTest::CloseSignIn)

JOURNEY(SignInAway)
STATE("SignInState.Connecting", SignInConnecting, Connecting, &TangentRareStateTest::CloseSignIn)
STATE("SignInState.SignedOut", SignInSignedOut, SignedOutOfProvider, &TangentRareStateTest::SignInAtProvider, &TangentRareStateTest::CloseSignIn)

JOURNEY(SignInFailed)
STATE("SignInState.Failed", SignInFailed, FailSignIn, &TangentRareStateTest::FailureDetails)
STATE("SignInState.Failed", SignInFailedClose, FailSignIn, &TangentRareStateTest::AcceptFailure)

// Existing gaps in other producers. These are NOT counted as tests.
// Move each variant into an executable STATE as its live setup joins.
// This is the pre-registry backlog only. Do not add to it.
// Pending SurfaceFacts: ContentChip DeviceChooser DownloadWarning Find HttpAuth PasswordSave
// Pending PermissionKind: Ar AutoPictureInPicture Camera CameraPanTiltZoom CapturedSurfaceControl Clipboard FileSystemAccess HandTracking IdentityProvider IdleDetection JavaScript KeyboardLock LocalFonts LocalNetwork Microphone MultipleDownloads Notifications Other PointerLock Popups ProtocolHandler Sensors Sound StorageAccess Vr WebAppInstallation WindowManagement
// Pending AlertPhase: Form Notice SaveFailed Saved
// Pending OnboardingBeat: Arrival CheckingStorage Completed Home Import OpeningStorage Search Storage Tone WaitingForStorage
// Pending ImportRunState: Failed Finished Idle Running
// Pending DiscoveryState: Idle Ready Scanning
// Pending AccessState: Corrupt NeedsPermission Readable
// Pending Page: Browsers Data Destination Discovering Profiles Reading Review
// Pending DownloadState: Cancelled Interrupted
// Pending Stage: Applying Checking Download Failed Message Ready Restoring Translated Translating
// Pending SpaceDraftState: Editing Submitting
// Pending ProfileCreationState: Creating Editing
