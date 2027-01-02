# Contributing to Tangent

Building Tangent means compiling Chromium once, which takes hours, and a Rust library, which takes minutes.
It works on a Mac with Apple silicon.

## Prerequisites

- **Xcode**, the full app. The scripts find it by themselves. `TANGENT_XCODE` names another one. Xcode 26 and later
  also need Apple's Metal toolchain: `xcodebuild -downloadComponent MetalToolchain`.
- **rustup.** `tangent-ui/rust-toolchain.toml` pins the version, and the scripts use it whatever else is on `PATH`.
- **Python 3**, **git**, and about 50 GB of free space.
- **Node 24** or newer for the servers and their tests. **LLVM 23** and **ShellCheck** (`brew install llvm@23 shellcheck`)
  for the code checks.

## First build

Tangent and [Secant](https://github.com/d4mr/secant), its interface framework, are built from two folders side by side.

```sh
git clone https://github.com/d4mr/secant.git
git clone https://github.com/d4mr/tangent.git
cd tangent
git clone https://chromium.googlesource.com/chromium/tools/depot_tools.git .depot_tools

./scripts/fetch-chromium.sh           # the pinned version, about 35 GB, 1 to 3 hours
./scripts/build-chromium.sh chrome    # hours the first time, then minutes
./scripts/run-tangent.sh
```

`build-chromium.sh` links Tangent's code into the Chromium tree, applies the
[patches](tangent-chromium/patches/manifest.json), builds the interface and then the app. `chromium/` and
`.depot_tools/` are ignored by git.

`run-tangent.sh` takes an address to open. It uses the profile in `.dev-profile` and writes to `/tmp/chromium.log`.
`TANGENT_PROFILE_DIR` names another profile, and `TANGENT_FIRST_RUN=1` shows the welcome. A development build is an app of its
own to macOS and never updates itself.

## Changing something

| Changed | Then |
| --- | --- |
| Rust in `tangent-ui/` | `./scripts/build-ui.sh`, and start the app again |
| C++ in `tangent-chromium/` | `./scripts/build-chromium.sh chrome`, and start the app again |
| A file of Chromium | Change the patch that owns it. See [Moving to a new Chromium version](docs/chromium-upgrade.md) |

- **Quit Tangent before you build the interface.** Replacing a library that a running app has mapped crashes it. The
  scripts refuse to.
- **Build Chromium only with the script.** Raw `ninja`, `siso` or `gn` can leave the build directory in a state that
  needs a full rebuild.
- **One Chromium build at a time.** All checkouts and worktrees share one Chromium tree, and a lock allows one build per
  machine. `TANGENT_BUILD_JOBS` sets the number of jobs, 8 by default.
- **Other heavy commands share the cores.** `scripts/share-cores.py -n 4 <command>` waits until four are free. The build
  and check scripts use it, in every checkout.

Read [the architecture](docs/architecture.md) before a change that crosses from C++ to Rust, and
[the engineering rules](docs/engineering-rules.md) and [the tab model](docs/tab-model.md) before one that touches state.
Give every fix a test that fails without it. The formatting of a file stays as it is: `tangent-ui` is not formatted with
`rustfmt` as a whole.

## Tests

Choose the smallest check that exercises the change.

| Command | What it checks |
| --- | --- |
| `./scripts/check.sh --tools` | Patches, scripts and test runners on small stand-ins. Needs no Chromium |
| `./scripts/check.sh` | The same, the interface and the boundary to C++ |
| `./scripts/check-semantic.sh --fixtures` | The compiler checks on small examples. Needs no Chromium |
| `./scripts/check-semantic.sh` | The compiler checks on the current build |
| `./scripts/check-upgrade.sh --ref HEAD` | That all patches apply to the fetched Chromium |
| `./scripts/test-browser.sh "$SNAPSHOT" --gtest_filter='TangentFind*'` | Browser tests, all of them without a filter |
| `./scripts/test-presentation-contracts.sh "$SNAPSHOT"` | Windows, links and [short-lived states](docs/surfaces.md#short-lived-states) |
| `sync/check.sh` | [Sync](sync/README.md#checks): library, bridge, protocol and server |
| `./scripts/bench-sidebar.sh` | What scrolling the sidebar costs, without a window |
| `./scripts/test-all.sh` | Everything |

`test-all.sh` needs `npm ci` in `release/worker`, `release/crash-worker`, `release/safe-worker` and `sync/server`.

### Snapshots

Tests of the app run from a copy of the build, so the next build can start while they run:

```sh
./scripts/build-chromium.sh --snapshot chrome unit_tests tangent_browser_tests
./scripts/test-snapshot.sh "$SNAPSHOT" unit_tests --gtest_filter='Tangent*'
./scripts/run-tangent.sh --snapshot "$SNAPSHOT"
```

`SNAPSHOT` is the path that the first command prints. A snapshot shares its disk space with the build until the build
changes. The two newest of a checkout are kept for 12 hours.

In a snapshot, `tangent_browser_tests` is linked as one file instead of a program with 520 libraries. Each process of a
test then starts in a twentieth of the time. `scripts/lib/one_image.py` explains how.

### Browser test speed

Without flags, `test-browser.sh` runs every browser test in the two groups of `scripts/test-filters.json`, most of them
with one browser for each core. The tests in `serial` ask for a frame rate or are sensitive to load. They run alone.

The tests have a clock of their own (`tangent-chromium/browser/test/fast_clock.mm`). Nothing of it is in the app. While
any process of a test works, time passes as it does for a person. While all of them wait, it passes up to 16 times as
fast, and up to 3 times as fast while frames are drawn. It never runs past the next timer.

`TANGENT_TEST_CLOCK=1 TANGENT_TEST_JOBS=6` runs the tests at the speed of a person's browser. Do that when a test fails
only on the clock. With a filter, tests run in real time unless `TANGENT_TEST_CLOCK` is set.

The clock can't see a thread that waits for the disk or for a service of macOS. If a test waits for such work, wait for
what the work brings, and not for a length of time. For a limit on such work, use `control_test::ComesTrue`, which counts
real seconds.

macOS can show a frame seconds after the app drew it, and no clock makes it faster. So a test that looks at a picture of
a window must ask again for a few seconds of real time: use `AtRest`, `DifferenceOnceLike` and `DifferenceOnceUnlike`.

### Browser test display

Browser tests open windows on the desktop. To keep them off it, use the virtual display of the Secant checkout:

```sh
TANGENT_TEST_DISPLAY=offscreen ./scripts/test-browser.sh "$SNAPSHOT"
git config --local tangent.testDisplay offscreen    # always, in this clone
```

If the virtual display isn't available, the run stops. It never falls back to the desktop. The display stays on
between runs. `launchctl remove place.tangent.test-display` ends it.
