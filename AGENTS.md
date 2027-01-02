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
- Quit Tangent before building the interface. Replacing a mapped library crashes the running app.
- Start the app only with `./scripts/run-tangent.sh`. It refuses a second instance.
- Run browser tests with `TANGENT_TEST_DISPLAY=offscreen`, so no window opens on somebody's desktop. If that fails,
  report it. Don't run them on the desktop instead.

## Changing code

- Never hold a `RefCell` borrow in `tangent-ui` across a call to the host. The host can call back before it returns. See
  [Re-entrancy](docs/architecture.md#re-entrancy).
- When a fault comes from a wrong assumption, name the two facts that can differ, and look for other code that assumes the
  same, including the patches. Add a test that makes the two differ.
- A fix to something a person sees covers all of it, whether or not the request named the rest. Read every control and
  every text in every state the surface can be in, such as ready, busy and failed. Fix what breaks one of these, in the
  same change. Don't leave it for later, and don't ask first:
  - Each control does what its label says, or is disabled. No press is silent.
  - Whatever can be closed closes in every state, with its button and with Escape, and stays closed.
  - Whatever can be pressed can be reached and pressed from the keyboard, and has hover, pressed, focus and disabled
    styles.
  - No text shows an internal name, an ID or an error code. The app is called Tangent in every text. Chromium is named
    only where the engine itself is the subject, as in About.
  - It works in light and dark, at the narrowest width and in two windows.
- Say what you tested and what you could not.
