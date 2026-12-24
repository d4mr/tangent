# The agent endpoint

Other programs on the same Mac can drive Tangent, if the person at the Mac allows
it. They speak the Chrome DevTools Protocol over a Unix socket. There is no network
port.

`tangent-ui/src/agent/` owns pairings, sessions and every decision about what a
client sends. `tangent-chromium/browser/agent/` attaches to pages and carries out
what was allowed.

## Connecting

The socket is `<user data>/Tangent/agent/endpoint.sock`. The path is a symbolic
link to a socket in a private directory under `/tmp`, because macOS limits a socket
path to 104 bytes. Read the link before connecting. Messages use the framing of
Chromium's `--remote-debugging-pipe`: JSON, ended by a zero byte.

Programs that speak the Model Context Protocol can use the bundled shim:

```sh
tangent mcp --socket "<user data>/Tangent/agent/endpoint.sock"
```

The shim is an ordinary client. It has no rights of its own.

## Pairing

On the first connection Tangent finds the application that started the client, by
walking up from the connecting process past its own shim, and reads its code
signature. A macOS alert asks whether that application may control the profile
shown in the window. Don't Allow is the default.

- A grant is keyed to the code identity of the application, not to a secret the
  client holds. A program without an identity cannot pair. An application with an
  ad hoc signature is asked about again after it changes.
- A grant names one profile. Incognito is never granted.
- Grants are stored in `<user data>/Tangent/agent/pairings.json`, readable only by
  the user. A file that cannot be read is an error, not an empty list.

This is consent, not a sandbox. A process that runs as the same user can already
read that user's files.

## What a client can do

Every command of the protocol is classified by name. A test walks the vendored
protocol and fails if one is missing. An unknown command is refused.

| Class | Handling |
| --- | --- |
| Page content: `Page`, `Runtime`, `DOM`, `Input`, `Accessibility`, most of `Network` | Passed to the page |
| Targets: list, create, attach, close | Answered by Tangent, in terms of its tabs |
| Focus and size emulation | Kept by the endpoint, so that one client cannot disturb another |
| Uploads | Only files in the client's own folder, `agent/uploads/<client>/` |
| Reading or writing cookies, `Fetch`, permissions, download settings, tracing, closing the browser | Refused |
| Activating a tab or bringing a page to the front | Refused. A client never moves what the person sees |

Events are rebuilt from an allowlist of fields for each event, so credentials in
headers and similar fields do not leave. Only `http`, `https`, `about`, `data` and
`blob` pages can be attached.

A client's new tabs open in the background, in a space of its own. Closing a tab
takes the same path as when a person closes it. If a space moves to a profile that
was not granted, the client loses its tabs there.

## Tabs in the background

A tab that nobody looks at normally stops painting and slows its timers. While a
client is attached, the endpoint holds the tab awake: it paints, reports itself as
visible and runs at normal priority. A client can hold 8 tabs. The display is still
allowed to sleep.

## What the person sees

A tab under control has a mark in the sidebar. If it is on screen, Tangent shows the
client's pointer, the element it uses and the text selection. These are drawn by the
interface over the page, so they are not in the page and not in screenshots.

## Tests

The parsers of socket input have fuzz targets in `tangent-ui/fuzz`. After a Chromium
upgrade, `scripts/vendor-cdp-protocol.py` refreshes the protocol, and the
classification test names every new command.
