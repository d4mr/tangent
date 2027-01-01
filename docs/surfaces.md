# Surfaces

A **surface** is anything that appears because a page or the browser needs an
answer: a permission prompt, a sign-in dialog, a download warning, the find bar, a
crashed page. Chromium draws these on the window that owns the tab. In Tangent
that window is hidden, so each one needs a deliberate home.

- An **owned** surface has an adapter. Chromium keeps the decision, and Tangent
  draws the card.
- A **native** surface is a real macOS alert or panel.
- An **unowned** surface has no adapter yet. It shows as Chromium drew it, on the
  window that presents its tab.

A surface is never lost silently. That is the rule the rest of this document
serves.

## The model

### A surface is a fact about a tab

A prompt belongs to a page, not to a window, because pages move between windows.
`TangentTabSurfaces` is attached to the `WebContents` and is the one owner of its
live surfaces.

```text
Chromium's controller
  → adapter, which holds a ScopedSurface
  → TangentTabSurfaces, one per page
  → TangentSurfacesController, one per window, a projection of the pages it shows
  → the interface draws a card
  → surface_action { surface_id, action }
  → adapter → Chromium's delegate
```

### Rules

- **Lifetime is structural.** An adapter holds a `ScopedSurface`. When Chromium
  withdraws the request, or the page goes away, the registration ends and so does
  the card. A `SurfaceId` is never reused, so a late answer finds nothing.
- **Facts cross, not sentences.** The host sends the kind, the origin and the
  fields. The interface decides the words, the icons and the layout. Text that
  matters for security, such as an origin, is shown exactly as Chromium formatted
  it.
- **Actions are a closed set.** A kind that does not accept an action rejects it.
- **Choices name keys, not positions.** A list that changes between paint and
  click can make an answer fail. It cannot redirect it.
- **Secrets stay in the host.** A saved login is offered by its user name, and
  choosing it makes the adapter use the password it kept. What a person types into
  a sign-in card crosses once and is never logged. Find queries are not logged
  either.
- **Where a card appears is derived.** It is drawn over the pane that displays its
  page. A page that no window shows keeps its prompt until it is shown.
- **A surface nobody can ever see is ended.** If no window can show it, the
  audit reports it and it is answered as dismissed, so the page's request does
  not hang.
- **A download outlives its tab.** Its card goes on the tab that started it, or on
  the tab shown by the profile's most recently focused window. While no window shows
  one, the warning waits and looks again whenever a window's tabs change. That is
  also the moment after a tab that a link opened only to download closed itself.
- **A held download's row asks too.** The sidebar, the recent downloads and the
  Library show its reason with Keep and Delete. An answer there goes to the same
  `tangent_download_warning` as the card's, needs no tab, and ends the card. The
  row offers only what the warning offers at that moment.

### Peek pages

The page of an attached [Peek](peek.md) lies above everything the interface draws.
Its surfaces are rows of the Peek card, below the bar, and the page starts under
them. `surfaces::RendersOverPeek` lists the kinds that fit there. Other kinds are
ended.

## Adapters

An adapter is the thinnest implementation of Chromium's view interface. It turns
Chromium's state into one set of facts, and one answer into one call. It decides
no policy. It is reached through one edit, at the narrowest place that every path
in Chromium passes, so an upgrade has one edit to check for each surface.

| Surface | Adapter in `browser/surfaces/` |
| --- | --- |
| Permissions | `tangent_permission_prompt` |
| USB, Bluetooth, HID and serial devices | `tangent_device_chooser` |
| Sign-in with an identity provider | `tangent_fedcm` |
| HTTP authentication | `tangent_login_handler` |
| Password save and update | `tangent_password_save` |
| Address save and update | `tangent_address_save` |
| Download warnings | `tangent_download_warning` |
| Extension install, removal and reload | `tangent_extension_install_prompt`, `tangent_extension_dialogs` |
| Extension popups | `tangent_extension_popup` |
| Confirm infobars | `tangent_infobars` |
| Find in page | `tangent_find_bar` |
| Blocked pop-ups | `tangent_content_chips` |
| Links to other apps | `tangent_external_protocol` |
| Sending a form again | `tangent_repost_form` |
| Crashed and unresponsive pages | `tangent_sad_tab`, `tangent_hung_renderer` |
| Protected media | `tangent_protected_media` |
| Page alerts, confirms and prompts | `tangent_javascript_dialog` |

## Rendering

### Cards

- A card that asks something names the requesting origin in full.
- It ignores input for 500 ms after it appears, and while its window is inactive.
  A page cannot place a prompt under a click that is already on its way.
- It takes no keyboard focus by itself. ⌘⌥⇧A moves the keyboard to the first card.
  Tab and the arrows move through it, Return and Space press, and Escape closes
  what can be closed. Find is the exception, because only a person can open it.
- The interface reports the rectangle of every card, and the host claims exactly
  those from the page.

### System alerts are native

A message that stops a person until they choose is a real `NSAlert`, as a sheet on
its window: `beforeunload`, a page's `alert`, or a question such as removing an
extension. The interface never draws an imitation of one: no centred panel, no app
icon beside bold text, no pair of buttons in the corner.

The host reports the facts through `surfaces::WindowConfirmation`. The interface
writes the words and presents the alert (`alerts.rs`, `window_confirm.rs`). A
question that cannot be asked, because there is no window, is declined. A new
question adds a kind, not a second channel.

The open and save panels, the system print dialog and `<select>` menus are native
too.

### Extension installs and popups

Chromium owns the permission decision, the install and the enabled extension. An
install from the Chrome Web Store shows its progress in a card on the requesting
tab. Closing the card only stops watching. Chromium's own confirmation of the
install is the only thing that shows success.

An extension's popup belongs to its window. A press that starts in it stays with
it until release. Closing it returns the keyboard to the page if the popup had
it.

### Protected media

Some video needs a decryption module that Chromium does not include. When a page
asks for one, a card offers to open the tab with WebKit, which can use Apple's
FairPlay. The choice can be remembered for the site. The card names no player and
stays while the page plays something else, because Chromium does not say which
player was refused.

## The surface audit

`SurfaceAudit` watches every widget and infobar that Chromium creates and gives it
one verdict:

- `kFrame`: one of Tangent's own windows,
- `kTolerated`: listed, with a reason,
- `kUnowned`: everything else. It is logged as an error and counted.

A dialog is judged when it is built, because it might never be shown. Its parent is
checked again when it appears. Anything that ends up on a hidden host is reported
as `hidden-host:<name>`, whatever its class.

Browser tests run with `--tangent-strict-surfaces`, in which an unowned surface
stops the process. Two exceptions exist: `kKnownUnowned`, a short list with a
reason for each entry, and a test that raises one on purpose with
`ScopedExpectedUnownedForTesting`. A new surface therefore fails the first test
that reaches it. An entry point that Tangent replaces needs a browser test that
drives it, because strict mode only sees what a test reaches.

## Unowned surfaces show through

Chromium has three ways to choose the window for a piece of interface: the
browser that owns the tab, the window that holds its view, and the dialog manager
of the page. In Tangent the first is a hidden host.

`tangent::surfaces::PresentUnownedSurface` runs where every widget is created. If
the parent is hidden, or the anchor has no area, it moves the surface to the pane
that presents the requesting page, with that page's top edge as its anchor.

- The requesting page must be known. If it is not, the surface stays where it is
  and the audit reports it. The front window is never used as a guess.
- An anchor that is visible and has an area is kept.
- Dialogs of a page are placed against its pane and hide when it is detached.
- Infobars without an adapter appear in a strip above the pane.

### Placement of autofill bubbles

`scripts/check-wiring-complete.py` compares this table with the methods of
Chromium's `AutofillBubbleHandler`. A new method upstream fails the check until it
has a row.

| Surface | Status | Entry point |
| --- | --- | --- |
| Save an address | Owned | `ShowSaveAddressProfileBubble` |
| Update an address | Owned | `ShowUpdateAddressProfileBubble` |
| Address sign-in promotion | Unowned, on the pane | `ShowAddressSignInPromo` |
| Save a card | Unowned, on the pane | `ShowSaveCreditCardBubble` |
| Card saved | Unowned, on the pane | `ShowSaveCardConfirmationBubble` |
| Details of a filled card | Unowned, on the pane | `ShowFilledCardInformationBubble` |
| Virtual card | Unowned, on the pane | `ShowVirtualCardEnrollBubble` |
| Virtual card added | Unowned, on the pane | `ShowVirtualCardEnrollConfirmationBubble` |
| Payment offer | Unowned, on the pane | `ShowOfferNotificationBubble` |
| Save an IBAN | Unowned, on the pane | `ShowIbanBubble` |
| IBAN saved | Unowned, on the pane | `ShowSaveIbanConfirmationBubble` |
| Require sign-in to fill | Unowned, on the pane | `ShowMandatoryReauthBubble` |
| Autofill from the address bar | Unowned, on the pane | `ShowOmniboxAutofillBubble` |
| Return to payments | Unowned, on the pane | `ShowPaymentsChurnedUsersBubble` |
| Returned to payments | Unowned, on the pane | `ShowPaymentsChurnedUsersConfirmationBubble` |
| Wallet reminder | Unowned, on the pane | `ShowWalletReminderNoticeBubble` |
| Save other details | Unowned, on the pane | `ShowSaveAutofillAiDataBubble` |
| Other details saved here | Unowned, on the pane | `ShowAutofillAiLocalSaveNotification` |

## Checking a surface

When you build or fix a card, sheet, page, menu or notice, check all of it:

- Every control does what its label says in every state. A press is never silent.
- What can be closed closes, and stays closed until its cause returns.
- What looks pressable has hover, pressed, focused and disabled states. What is not
  pressable has none.
- Tab reaches it, Return or Space presses it, Escape closes it.
- No internal value is visible: no IDs, no raw error codes.
- It holds in light and dark, at the narrowest width, and with two windows open.

### Short-lived states

States that are hard to reach, such as an interrupted update, have their own suite.
`tangent-chromium/browser/test/rare_states.inc` registers each state with a picture
name, the method that sets it up and the methods that press its controls.
`TangentRareStateTest` implements them. Run it on a build snapshot:

```sh
python3 scripts/rare_states.py --snapshot "$SNAPSHOT"
```

Hold the state through the service that owns it, check it before the picture is
taken, and verify the lasting effect of each action and that a second window did
not change. `scripts/check.sh --tools` compares the known state families with the
registry.
