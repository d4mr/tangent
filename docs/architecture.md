# Architecture

Tangent is a Chromium browser whose window is drawn by Rust. Three parts, each
with one job:

| Part | Where | Job |
| --- | --- | --- |
| Chromium | fetched to `chromium/`, changed by `tangent-chromium/patches/` | Pages, networking, storage, extensions, processes |
| The adapter | `tangent-chromium/` | Turns Chromium's objects into Tangent's facts, and the user's intent into Chromium's operations |
| The interface | `tangent-ui/` | Draws everything around the page and decides how it looks and responds |

The interface is a dynamic library, `libtangent_ui.dylib`, drawn with
[Secant](https://github.com/d4mr/secant), a GPU interface framework in Rust that
is developed beside Tangent. Sync has its own code in `sync/`. An earlier
interface used GPUI. Names such as `tangent_gpui.h`, the header both sides
share, still say so, but no GPUI is linked.

[Engineering rules](engineering-rules.md) explain how state is owned. This
document explains where code goes and what may not cross each boundary.

## Which side decides

C++ talks to Chromium. It reports which tabs exist, what the bookmark tree
contains and which page a view shows, and it carries out operations that need
Chromium. Rust decides everything a person sees that has no Chromium content:
which section a row belongs to, what a menu offers, how a colour is derived, how
something moves. A value that Rust could compute from what it already receives
is not sent.

## The adapter

`tangent-chromium/browser/` is linked into the Chromium tree as
`//tangent/browser`.

| Directory | Contents |
| --- | --- |
| `workspace/` | `WorkspaceState`, the coordinator that runs every transition, and the backends that carry them out |
| `spaces/`, `saved_tabs/`, `session/` | The catalogue of spaces, saved tabs in the bookmark model, and session restore |
| `tabs/` | Tab identity, typed targets, Peek triggers, sleeping tabs |
| `surfaces/` | Prompts, cards and chips that belong to a page |
| `extensions/` | The extension API over spaces |
| `agent/` | The local automation endpoint |
| `webkit/` | The WebKit tab used for protected media |
| `ui/views/` | The browser window, the bridge to the interface, and native layers |
| `import/`, `archive/`, `crash/`, `privacy/`, `safe_browsing/`, `safe_storage/`, `sync/`, `update/` | One feature each |
| `test/` | Browser tests that run the real app |

Changes to Chromium's own files are patches, one per concern, listed with a one
line reason in `tangent-chromium/patches/manifest.json`. A patch adds a hook or
corrects a fact and stays small. The logic lives in `tangent-chromium/`.

Conventions:

- **Controllers, not one large class.** A feature is an object owned by
  `TangentBrowserView`, with its own observers and state.
- **Events go through a table.** The bridge parses an event once and dispatches
  it to a named method.
- **Observers use `base::ScopedObservation`.** Diagnostics on ordinary paths use
  `VLOG`. `LOG(ERROR)` means something failed. Switches are command-line
  switches or `base::Feature`, never environment variables.
- **Take a copy before moving a request.** C++ does not fix the order in which
  arguments are evaluated. Read every field first, then build the callback that
  takes the request.
- **A browser that is closing is not a container.** Keeping a window open when
  its last tab goes is decided in every observer that can mark it as closing,
  including `UnloadController`, not only in `Browser`.
- **Native menus go through `TangentContextMenus::RunContextMenu`.** It pauses
  pointer delivery before the menu takes capture and resumes it once when the
  menu closes, so a page never loses its next move or click.

## The interface

Each window has a `BrowserFrame` and a `WindowState`. A feature is a module in
`tangent-ui/src/frame/` that adds methods to the frame. Views are functions of
the window's state. They read, and handlers write.

- **Commands** are rows in `commands.rs`: the title, the shortcut, where the
  command applies and what it does. Menus, the command bar and shortcuts read
  the same row.
- **Drag listeners are always registered** and return early when idle. A
  listener added in the middle of a gesture misses the release.
- **A flag that suppresses input is derived** from the layout on screen or
  cleared by the state machine that set it. A stored flag that one missed event
  can leave on is a defect.

### Colour

Colours are computed in OKLCH.

- A gradient follows the OKLCH path between its stops, sampled at knots no more
  than `MAX_HUE_HOP_DEG` apart, so it stays colourful between distant hues. Every
  region of the window samples the same function, so there is no seam between
  them.
- A mark that says "this belongs to this space" takes a role from the space's
  `IdentityRamp`. It never derives its own tint. Roles are chosen against the
  measured lightness of the surface, `surface_l`, not a light or dark flag.
- In the colour picker, a new colour starts in harmony with the first
  (`derive_harmonic_seed`). While linked, the colours turn together and keep
  their intervals. Unlinked, a drag changes one. Untouched colours keep their
  stored bytes.

[Motion](motion.md) covers how things move.

## The boundary

`tangent-ui/include/tangent_gpui.h` is the contract between the two sides. Its
functions are named `tangent_gpui_*`. The names are part of the ABI.

- **Host to interface** is a C function per fact, defined with
  `ffi_window_setter!` or `ffi_window_list_setter!`. The macros validate the
  window handle and the slice and keep a panic from crossing the boundary.
- **Interface to host** is a `HostEvent` variant, serialised as JSON. Event
  names for C++ are generated from the enum:
  `UPDATE_EVENT_NAMES=1 cargo test --test event_names`.
- **Structs are `#[repr(C)]`** with natural alignment. New fields go at the end.
  `tests/abi_drift.rs` compares symbols, layouts and schemas with the header,
  and the bridge refuses a library whose fingerprint differs.
- **Buffers belong to the caller** for the length of the call. The receiver
  copies.
- **Window handles are generational.** A call that arrives after a window was
  destroyed finds nothing instead of another window.
- **A panic stops at the boundary.** It marks one window as failed. Other
  windows continue.

### Re-entrancy

Most of the difficult bugs in this design come from one side calling the other
while the first still holds a borrow. The host can call back into the interface
from inside a callback, and native menus and dialogs run nested event loops.

- Nothing holds a `RefCell` borrow across a call into the host.
- Every entry point runs inside a `DispatchGuard`. Events for the host and
  updates to a busy frame are queued, in one FIFO, and run when the outermost
  guard is dropped.
- C++ code reached from an interface event posts a task before it opens a menu
  or a dialog.

## Layers

From back to front, a window is:

1. the desktop backdrop, where the window's glass comes from,
2. the underlay: the frame's colour and the plate and shadow behind the page,
3. Chromium's compositor, with every page,
4. the overlay: the sidebar, bars, cards, menus and everything else drawn by the
   interface,
5. the page inside a Peek, which has a native layer of its own.

The overlay is the only layer that takes input for the interface. The underlay
only paints. Two native views carry the order: Chromium sorts a window's
subviews each time a page is attached, and a small patch teaches the sorter
about `-tangentBelowCompositor` and `-tangentAboveOverlay`.

Nothing in the interface is drawn around a hole for the page. Effects between
two pages, such as the scrim under a Peek, are native layers. The interface owns
the value and the clock of such an effect and reports it each frame. The host
applies it. A display link drives frames only while something moves.

## First run and import

First run and Import from Another Browser in Settings use the same pages and the
same writer. `tangent-ui/src/onboarding/` holds the choices a person makes, and
`tangent-chromium/browser/import/` reads the other browser.

- Discovery is read-only and asks for nothing. It lists browsers and profiles
  from metadata, never triggers a Keychain prompt and never opens a password or
  cookie database.
- Only Import starts a write. Every source is read from a private copy or from
  memory, with limits on size and depth. The copies are deleted afterwards.
- Passwords and cookies need one approval from macOS for each browser. All
  protected data is read before a profile or space is created. The interface
  receives counts, never a secret.
- Nothing here is replaced. An existing password stays. A site with a cookie that
  would be replaced is left out whole and counted.
- An unknown version or a damaged file is reported, never guessed at.
- One window imports at a time. A record of each import sends the next one from
  the same source to the same place and skips what already arrived.
- A window that closes in the middle leaves the setup unfinished, not completed.

## The library in the app

The app loads the library from the `Libraries` directory of its versioned
framework. Browser and interface are therefore replaced together by an update,
and a running browser keeps the pair it started with. During development, never
rebuild the library a running browser has mapped: macOS stops the process.
`scripts/build-chromium.sh --snapshot` makes a copy to run from.
