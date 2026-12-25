# Working on Tangent with a coding agent

[CONTRIBUTING.md](CONTRIBUTING.md) has the build steps and the tests. Read these before you change code:

- [Engineering rules](docs/engineering-rules.md) for anything that holds state. Each fact has one owner and one way to
  change it.
- [Architecture](docs/architecture.md) for a change that crosses from C++ to Rust.
- [The tab model](docs/tab-model.md) for tabs, spaces, profiles, windows, extensions and session restore. If the code and
  the document disagree, one of them has a fault. Fix it.
- [Surfaces](docs/surfaces.md) for prompts, cards, menus and notices.

## Building and running

- Build with `./scripts/build-ui.sh` and `./scripts/build-chromium.sh`, never with raw `cargo build --release`, `ninja`,
  `siso` or `gn`. The scripts pin the toolchain, hold the lock and limit the load.
- Run one build at a time. Check the end of the build log as well as the exit code.
- Start other heavy commands with `scripts/share-cores.py`, for example `scripts/share-cores.py nice cargo test --lib`.
  It waits until enough cores are free, so several agents can work on one machine. Don't add a lock or a wait loop of
  your own. `build-ui.sh`, `check.sh`, `test-all.sh` and `sync/check.sh` already use it.
- Quit Tangent before building the interface. Replacing a mapped library crashes the running app.
- Start the app only with `./scripts/run-tangent.sh`. It refuses a second instance.
- Run browser tests with `TANGENT_TEST_DISPLAY=offscreen`, so no window opens on somebody's desktop. If that fails,
  report it. Don't run them on the desktop instead.

## Changing code

- Never hold a `RefCell` borrow in `tangent-ui` across a call to the host. The host can call back before it returns. See
  [Re-entrancy](docs/architecture.md#re-entrancy).
- When a fault comes from a wrong assumption, name the two facts that can differ, and look for other code that assumes the
  same, including the patches. Add a test that makes the two differ.
- A fix to something a person sees covers all of it. Check every control in every state: hover, pressed, focus, disabled,
  keyboard, light and dark, the narrowest width and two windows. No press is silent, whatever can be closed stays closed,
  and no internal name or error code is shown.
- Say what you tested and what you could not.
