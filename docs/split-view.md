# Split view

A split shows two to four tabs of one space beside or above each other.

## Rules

- All panes belong to the same space. A favorite is never a pane. Splitting one
  opens a copy of its page in an ordinary tab.
- Membership, order, layout and ratio belong to the host's `TabStripModel`.
  Every change is a coordinator transaction with a checked effect.
- The interface holds one value of its own: the position of the divider while it
  is dragged.
- A split is one item in the sidebar, entirely among the open tabs or entirely
  among the saved ones.

## Page area

Each pane is a card with its own bar, 8 points from the next. The gap shows the
window's frame. The active pane has a thin ring in the space's accent, drawn
outside the page. Pages are never dimmed. Clicking or typing in a pane makes it
active. Scrolling does not.

A control in an inactive pane's bar acts on that pane's tab without activating
it first. When a pane is narrow, controls leave in this order: extensions,
reload, forward, back. The address, the split button and close always stay. Find
in page, prompts and dialogs belong to the active pane.

## Divider

- A pair has a draggable divider. Three or four panes share the space equally.
- Dragging follows the pointer with no animation. The divider snaps to one
  third, one half and two thirds within 10 points. Holding ⌘ turns snapping off.
- Panes side by side are at least 320 points wide, and stacked panes at least 200
  points high. If there is no room for two of these, both get half.
- A double-click resets the divider to one half.
- The divider is a focusable separator. Arrow keys move it 1 %, or 4 % with
  Shift.
- The ratio is committed once, on release or on each key press.

The divider never lies over a page, and no page appears on another page's side.
The divider reaches the screen with the frame that drew it. The pages go through
Chromium's compositor and arrive a few frames later. `PagePlacements` keeps every
layout that may still be on screen, and each card shows its page only where all
of them agree, with the page's background colour in the rest. The compositor's
presentation feedback settles it. If an answer is lost, it is asked for again
after one second.

## Creating a split

- Drag an open tab onto the middle of another. The top and bottom of the row
  still reorder. The split zone engages after a short pause, so passing over a
  row does nothing.
- Drag a saved tab or a favorite onto the left or right half of a tab.
- Drag a tab over the page. The outer quarters create a pane on that side. Over
  an existing split, an edge or a seam inserts a pane and the centre of a pane
  replaces it. The replaced tab stays open in the sidebar.
- Select two rows and choose Open in Split View.
- Press ⌃⇧= and choose a tab, or type an address.
- ⌥⇧-click a link, or choose Open Link in Split View.
- Choose Open Peek in Split on a [Peek](peek.md).

During a page drag, the preview moves the clip of the page and nothing else. The
page is not laid out again until the drop.

| Command | Keys |
| --- | --- |
| Add Split View | ⌃⇧= |
| Separate Split | ⌃⇧− |
| Swap Split Sides | ⌃⇧S |
| Focus Other Pane | ⌃⇧O |
| Save the shown split | ⌘D |

Closing a pane leaves the others together. Closing a whole split adds one entry
to Recently Closed, and reopening it restores the split. With two panes, a pane
can open its links in the other pane. Each such link opens a new tab, and the
replaced tab stays open.

## Transactions

| Transaction | Receipt | On failure |
| --- | --- | --- |
| Create, on a given side | Both panes attached in order, read back before the commit | The previous presentation is restored and read back |
| Insert or replace a pane | Every member attached and read back | The incoming tab returns to its exact position |
| Set the ratio or the layout | The model's value reads back | The old value stands |
| Swap sides | Panes attached in the new order, then the model's order | The old order is restored |
| Open an address in a split | As create | The new tab is closed |

A tab that another window displays cannot join, replace or leave a split through
a stale command. Hovering never changes a model.

### Page pop-ups

A pop-up window that a page opens (`window.open` with features) is a tab beside
the page that opened it, never a window of its own.

- `Navigate()` hands every such pop-up to `tangent::OpenPagePopup`. Real picture
  in picture windows, DevTools and an extension's `windows.create` keep
  Chromium's way.
- The tab holds the contents Chromium created, so `window.opener`, `postMessage`,
  form data and `noopener` keep working.
- The pop-up becomes the active pane to the right of its opener, if the opener is
  shown, is not a favorite or part of a saved split, and there is room.
  Otherwise it is the shown tab.
- A pop-up from a favorite or a Peek goes to the space of the window that shows
  it. When it closes, the opener is shown again, unless the person has moved on.
- A pop-up of a page that no window shows waits in the background.

A page in a WebKit tab gets an ordinary tab with no link to its opener. After a
restart, a pop-up is an ordinary tab.

### The window a page sees

Scripts are told that a page fills its window: `outerWidth`, `outerHeight`,
`screenX` and `screenY` are those of the page itself, on every site. The sidebar
and the other panes are not part of them. Some sites take a window much wider than
its page for open developer tools. Discord then hides the login token.

`ContentBrowserClient::IsPageItsOwnWindow()` says so for every page inside a
Tangent window. A picture in picture window keeps its real size, which its page may
change.

## Saved splits

A saved split is a bookmark folder that holds two to four pages with distinct
tab identities. The folder carries `tangent.split.layout` (`side_by_side` or
`stacked`) and `tangent.split.ratio`. Its title is the name a person gave it, or
empty. Bookmark sync carries it like any folder.

- Opening one pane opens the whole split. A failed attempt closes only the tabs
  it opened. Closing a pane unloads the whole split, so a saved split is always
  completely loaded or unloaded. To keep one page, separate the split first.
- Separating or unsaving moves every row in one bookmark transaction.
- Single rows cannot be moved in or out of the folder.
- A folder with these keys that does not hold two to four pages, for example
  after a sync conflict, is shown as an ordinary folder and is not rewritten.

## WebKit panes

A WebKit tab can be a pane. Its link clicks do not pass through Chromium, so
Open Links in Other Pane is not offered for it.
