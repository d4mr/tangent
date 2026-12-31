# Peek

A Peek is a page shown on a card above a favorite. A link that would leave a
favorite's site opens in one, so the favorite stays where it is. A person can
close the Peek or keep it as a tab.

[The tab model](tab-model.md) defines favorites, hosts and windows.

## Behaviour

- A favorite has at most one Peek. Links inside a Peek navigate it. They never
  open a second one.
- Escape, ⌘W, the close button or a click on the inert area around the card
  closes it. A click on another control does what that control does.
- ⌘O or Open Peek as Tab turns the live page into an ordinary tab. Open Peek in
  Split shows the page beside the favorite's address.
- While the favorite is not on screen, its Peek is parked: the page stays alive
  and hidden. When the favorite is shown again, in any window, the same page
  returns.
- Every tile of the favorite carries a small badge with the icon of the peeked
  page, whether or not the Peek is on screen.
- A Peek lasts as long as the process. It is not saved in the session, in
  Recently Closed or anywhere else.

## State

`WorkspaceState::peeks` is the authority. A Peek is keyed by
`{profile_key, anchor_tab_id}`, where the anchor is the favorite, and is
`Opening` or `Live`. Where it appears is derived: a Live Peek is attached to the
window that displays its anchor, and parked if there is none.

Each Peek has a hidden `Browser` of its own with the role `kPeek` and exactly
one tab. The favorites host cannot hold it, because every tab there belongs to a
favorite and is saved with the session.

These hold at all times:

- Every bound `kPeek` host has one entry in `peeks`, and every entry has one host
  with the same profile, anchor, generation and tab.
- The anchor's row exists in the profile's Favorites.
- An attached Peek has one native attachment and one projection, in the window
  that shows its anchor. A parked Peek has neither, and its page is hidden.
- The peeked page has no saved row, is in no space, and is invisible to
  extensions until it becomes a tab.

### Why a parked Peek is not a leak

A parked Peek and an orphaned page look alike: both are live pages in a hidden
host that nothing shows. The difference is the chain of ownership, checked in
both directions: one favorite row, one entry in `peeks`, one host, one page.
`TangentInvariants::Check()` starts from every live `kPeek` browser as well as
from the map, so losing either side is found.

## What opens a Peek

The **site** of an address is its registrable domain in lower case, or its host
if it has none, such as an IP address or `localhost`. Scheme, port and subdomain
do not count. Only `http` and `https` addresses have a site. The favorite's site
comes from its saved address, not from the page it shows at the moment.

A navigation opens a Peek when all of this is true:

- it starts in the main frame of a favorite that a regular window displays,
- it is a link click with user activation, not a form or a context menu,
- it targets the current tab, a Shift+click (which Chromium delivers as a
  new-window open through `OpenURLFromTab`, never through CanCreateWindow), or,
  with `target=_blank`, a new foreground tab,
- it leaves the favorite's site, or asks for a new tab or window.

A redirect that leaves the site during such a navigation counts too. The
navigation is stopped before it commits, so the favorite keeps its page.

These do not open a Peek and keep their usual behaviour: links within the site;
subframes; script, history and `window.location` navigations; `window.open`;
forms; ⌘, Ctrl and Alt modified clicks; drags; commands; extensions; downloads;
empty responses; and any scheme that is not `http` or `https`. A new tab that
a favorite opens without qualifying goes to the space the window shows.

## Opening

1. Validate the row, the live page, the window that displays it and the click.
2. Create the entry as `Opening`, with a new generation, and begin loading. The
   card appears at once with a placeholder. The page loads at foreground
   priority but is not attached.
3. When a response arrives, check everything again. The window it came from need
   not be the one that shows the favorite now.
4. Attach the page to the window that displays the anchor, or park it. Verify,
   then commit `Live`.

A download or an empty response produces no Peek. A second eligible click while
one is opening replaces it.

**A navigation that was taken over is never lost.** If anything fails after the
original navigation was cancelled, the address opens as a tab in the window's
space. An `Opening` Peek that never completes ends after 30 seconds in the same
way.

Creating a browser takes long enough to disturb the first frames of an
animation, so each profile that has favorites keeps one spare host, created
while the browser is idle. A click binds it, once. A retired host is closed and
never reused.

## Closing and lifetime

| Event | Result |
| --- | --- |
| Another tab, space or split is shown | Parked |
| The favorite is shown again | The same page is attached |
| Another window takes the favorite | The Peek moves with it, in one transaction |
| One of several windows closes | Parked |
| The favorite is unloaded, reloaded or renamed | The Peek stays |
| The favorite is removed or changes identity | Closed with it |
| The peeked page crashes | The Peek stays and can be reloaded |
| The profile is unloaded or deleted | Closed |
| The last window closes, or the app quits | Closed |

Closing destroys the page without asking. Closing while the Peek is still opening
cancels the load.

## Keeping it as a tab

The page itself moves: its history, form contents, media and tab identity are
kept.

1. Validate the target and the window that shows it.
2. Find or create the host of the window's space.
3. Hold all events, so that no observer sees a step in between.
4. Take the page off the card, move the tab to the host, and present it.
5. Commit once: the entry is gone and the window shows the tab.

If a step fails, the tab returns to its host at its exact place, and the card
returns with it. If that is impossible, the window goes to its landing page and a
surviving Peek is parked.

## Command routing

A window with an attached Peek sends page commands to it: reload, back, zoom, find
and DevTools. The window's own bar keeps showing the favorite. A command from the
card names the window, the anchor, the generation and the tab, and is refused if
any of them has changed.

## Presentation

The peeked page has a native layer above the interface, so nothing the interface
draws can cover it (`PeekNativeLayer`). The page view sits in it directly.
[Architecture](architecture.md#layers) describes the other layers.

- **The card is the window's own floating card.** Centred over the whole window
  at four fifths of its width, from a small margin off the top to the same
  margin off the bottom, in fullscreen as well as windowed. It belongs to the
  window, not to the island: the sidebar lies behind it and dims with the rest
  of the window, so no sidebar is ever part of the preview.
- **The card has its own compact top bar**: back, forward and reload on the
  left, then the address (the site's label and the page's title). Its three own
  actions sit at the trailing end: open as tab, open in split, and close.
- **The card is one object in every frame.** Bar, page, plate and link picture
  share one rectangle and one corner radius while it opens, rests and closes.
- **Behind it, the original page recedes and dims.** The recede is one transform
  on the native layer of the window's pages. It never lays a page out again. The
  scrim covers everything outside the card: the sidebar, the window's own bar
  and the frame around them.
- **It opens from the link.** The card starts at the link's rectangle with a
  picture of the link and grows into place. The picture fades into the page, or
  into the page's colour while there is no page yet.
- **A page is never shown before its first paint.** Until then the card shows a
  plate in the page's own colour, once that is known.
- **It closes along the same path**, back into the link. The event that closes the
  Peek is sent when this ends. Parking has no motion.
- **Nothing carries over** from one Peek to the next: colour, picture and
  visibility reset with each attachment.

The interface owns the values and the clock. On every tick it reports the recede,
the scrim, the rectangle in which the page is shown, the opacity of the link
picture and the colour of the plate (`TangentPeekPresentationCallback`). The host
applies them in the same Core Animation transaction as the frame that drew the
card. The page's own frame stays at its final size, so the page is never laid out
during the motion.
