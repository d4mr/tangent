# Crash reports

When Tangent or a page crashes, Crashpad writes a report (a minidump) into its
own folder in the profile folder. It can contain addresses, form contents and
parts of open pages, so nothing leaves this Mac before the person says yes.

## Who decides

Crashpad's database is the only place that says whether reports may leave, and
`tangent/browser/crash` is the only code that writes there on a person's behalf:

- **"Send Crash Reports"** is Crashpad's own `uploads_enabled` setting. It is
  off until someone turns it on. The crash handler obeys exactly that setting,
  also while no browser is running. It has nothing to do with Chromium's
  "usage statistics" switch, which Tangent doesn't show, and
  `SetUploadConsent()` does nothing on macOS (`privacy.patch`).
- **A crash is unanswered** while its report is there and was neither sent, nor
  tried, nor asked for. The next start asks about it with one card, however
  many there are. Send Report asks Crashpad to send exactly those. Always Send
  also turns the setting on. Not Now deletes the report. Turning the setting
  off deletes every report that hasn't left.

Only a crash of Tangent itself asks. A page's report follows the setting, and
a report from before the yes is deleted, because nobody was shown it.

A report is deleted from this Mac after 14 days. A crash loop asks about its
five newest crashes. An upload that failed is tried again at the next three
starts. Crashpad looks for requested reports as it starts and every 15 minutes,
so Send Report isn't instant.

`chrome://crashes` and Clear Browsing Data also use the database, and Remove
Data at sign-out removes the folder. Each step here therefore looks at the
report again instead of trusting what the card showed.

## Where reports go

`upload_url.h` answers that for the handler, the card and the switch:

- In a release it is `tangent_crash_report_url` of `features.gni`, and empty
  while `tangent_crash_reporting_enabled` is false. Without an address there is
  no card and no switch, and the handler starts without its upload thread, so
  it contacts nobody, whatever the database says.
- A development build has no address unless it is started with
  `--tangent-crash-report-url`, which the tests use for a receiver on the same
  Mac.

Turn it on only after the receiver answers: see
[its README](../../release/crash-worker/README.md). The values are plain ones,
not build arguments, because a changed argument recompiles all of Chromium.
`client_config` also gives the few targets that need it `TANGENT_VERSION`, so a
report names Tangent's version and not Chromium's.

The receiver takes Crashpad's gzip-compressed form with the one file
`upload_file_minidump` and refuses attachments. The upload's address carries no
ID. The report itself contains one that Crashpad made up for this profile
folder, so don't call reports anonymous.

## Reading a report

`scripts/symbolicate-crash.py REPORT.dmp --symbols FOLDER` prints the crashed
thread with function names. It needs the symbols of exactly that build, and
every build has different ones. A release build leaves them in
`out/TangentRelease-arm64`, where the next release overwrites them, so keep
these for as long as someone uses the release:

- `Tangent Framework.dSYM`: nearly all of the browser
- `libtangent_ui.dylib`: the sidebar and the other drawn surfaces; the shipped
  file still has its names
- `Tangent.dSYM`, the four `Tangent Helper*.dSYM` and
  `chrome_crashpad_handler.dSYM`: small
- `libEGL.dylib.dSYM`, `libGLESv2.dylib.dSYM` and
  `libvk_swiftshader.dylib.dSYM`: graphics

Together they are 2.1 GB, or about 0.5 GB compressed with zstd.

A file from another build is never used by mistake, because the script compares
the build's UUID.

Where the linker folded identical functions into one, a frame reads
`<deduplicated_symbol>`: the callers around it have their names.
