# Tangent

Tangent is a web browser for macOS. Pages run in Chromium. Everything around them, from the sidebar to
the settings, is drawn on the GPU by a Rust interface.

[Download](https://tangent.place) · [Build it](CONTRIBUTING.md) · [Architecture](docs/architecture.md)

## What it does

- **Spaces** keep the tabs of one part of life together, each with its own colour and a profile. Tabs you save
  stay until you remove them, favorites are there in every space of a profile, and unused tabs go to the archive.
- **Split View** shows several pages side by side. **Peek** opens a link over the page you are on.
- **Extensions** from the Chrome Web Store work, and uBlock Origin is included. An extension sees each space as a
  window. [Some calls are refused](docs/extension-model.md), such as creating tab groups.
- **Sync** is encrypted on the device. The [protocol](docs/sync-protocol.md) is open, and you can run
  [your own server](sync/server/README.md).
- **Privacy.** There is no Google sign-in, and Chromium's usage metrics are off. Third-party cookies are blocked by default.
  [Every connection Tangent makes on its own](docs/network.md) is listed. Google Safe Browsing is off, so Tangent
  doesn't warn about dangerous sites or downloads.
- **Automation.** Other programs on the Mac can drive the browser through a
  [local socket](docs/agent-endpoint.md), after you allow it.

Tangent runs on Apple silicon with macOS 14 or later.

## How it is built

| Part | Where | What it is |
|---|---|---|
| Chromium 160 | fetched by a script | Unmodified source at a pinned version |
| Patches | [`tangent-chromium/patches`](tangent-chromium/patches/) | 36 patches that add hooks to Chromium |
| Adapter | [`tangent-chromium`](tangent-chromium/) | About 196,000 lines of C++ and Objective-C++, 84,000 of them tests |
| Interface | [`tangent-ui`](tangent-ui/) | About 142,000 lines of Rust with its tests, built as one dynamic library |
| Sync | [`sync`](sync/README.md) | The client library, the bridge to Chromium and the server |

The interface is drawn with [Secant](https://github.com/d4mr/secant), a Rust framework developed beside Tangent.
C++ reports facts about Chromium and carries out requests. Rust decides what a person sees.

Building needs a Mac with Xcode, about 50 GB of free space and a few hours for the first Chromium build. After that,
a change to the interface takes seconds to minutes. [CONTRIBUTING.md](CONTRIBUTING.md) has the steps.

## Documentation

| | |
|---|---|
| [Architecture](docs/architecture.md) | The parts, and what may cross between them |
| [Engineering rules](docs/engineering-rules.md) | How state is owned and changed |
| [The tab model](docs/tab-model.md) | Tabs, spaces, profiles, windows and session restore |
| [Split view](docs/split-view.md), [Peek](docs/peek.md) | Two ways to show more than one page |
| [Surfaces](docs/surfaces.md) | Prompts, cards, menus and notices |
| [Motion](docs/motion.md) | How it moves |
| [Extensions](docs/extension-model.md) | How spaces appear to an extension |
| [The agent endpoint](docs/agent-endpoint.md) | Driving Tangent from another program |
| [Network connections](docs/network.md) | What Tangent sends without being asked |
| [Sync](sync/README.md), [its protocol](docs/sync-protocol.md) | What syncs, how, and how to check it |
| [Moving to a new Chromium version](docs/chromium-upgrade.md) | The patches and the shared source tree |
| [Releases](docs/releases.md) | Versions, packaging and updates |

## License

Tangent's own code is under the [MIT license](LICENSE). Bundled and fetched parts keep theirs: Chromium
(BSD-3-Clause), uBlock Origin ([GPL-3.0-or-later](tangent-chromium/packaging/extensions/ublock-origin/README.md)),
the Fraunces and Instrument Sans fonts (SIL Open Font License), Phosphor icons (MIT) and Lucide icons (ISC).

The license doesn't cover Tangent's name, logo, icons and artwork. A version you change and share needs its own.
