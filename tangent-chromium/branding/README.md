# Tangent branding

The single authority for Tangent's product identity: name, bundle identifier,
copyright, and every branded image the Chromium build consumes.

Nothing here is edited by hand except `theme/tangent/BRANDING` and the source
artwork in `src/`. `scripts/make-icons.py` owns the square art and `scripts/brand_type.py` the
wordmarks shared with the native browser UI.

A fork should use its own name, icon, company and identifiers. See
[Releases](../../docs/releases.md) for how a build is packaged and signed.

## How Chromium finds these files

Two GN args, both `declare_args`, so **no Chromium source is patched**:

```gn
branding_path_component = "tangent"      # release and Nightly
branding_path_component = "tangent-dev"  # dev build (scripts/build-chromium.sh)
branding_file_path      = "//chrome/app/theme/tangent/BRANDING"
branding_file_path      = "//chrome/app/theme/tangent/BRANDING.dev"  # dev build
```

`branding_path_component` selects the branded asset tree: `chrome/BUILD.gn`
copies `mac/app.icns` and `mac/Assets.car` from
`chrome/app/theme/$branding_path_component/mac/`, and the `.grd` files resolve
every logo through the same component. A dev build therefore points at
`tangent-dev`, whose `mac/` holds the Dev icon (blueprint field, construction
lines, amber gear) and whose other files are symlinks to `tangent/` so it runs
the same product art. A release keeps `tangent`; Nightly is the same binary
with `tangent/mac/nightly/` swapped in during packaging.

`branding_path_product` stays at Chromium's default. It selects the string
files (`chrome/app/<product>_strings.grd` and two more), and Tangent's product
strings are the wired edits of `chromium_strings.grd`. Set to `"tangent"`, the
build stops before compiling because nothing provides those files.

`scripts/link-tangent.sh` symlinks this directory's contents into the Chromium
checkout at the locations the build expects:

| Symlink in `chromium/src` | Target here |
|---|---|
| `chrome/app/theme/tangent` | `theme/tangent` |
| `chrome/app/theme/default_100_percent/tangent` | `theme/default_100_percent/tangent` |
| `chrome/app/theme/default_200_percent/tangent` | `theme/default_200_percent/tangent` |
| `chrome/app/theme/tangent-dev` | `theme/tangent-dev` |
| `chrome/app/theme/default_100_percent/tangent-dev` | `theme/default_100_percent/tangent-dev` |
| `chrome/app/theme/default_200_percent/tangent-dev` | `theme/default_200_percent/tangent-dev` |
| `components/vector_icons/tangent` | `vector_icons/tangent` |
| `components/vector_icons/tangent-dev` | `vector_icons/tangent-dev` |

Chromium's own `chromium/` branding stays untouched.

## BRANDING

`chrome/BUILD.gn` derives the entire bundle layout from `PRODUCT_FULLNAME`:

```
Tangent.app/
  Contents/MacOS/Tangent
  Contents/Frameworks/Tangent Framework.framework/
  Contents/Frameworks/Tangent Helper.app/          (+ GPU, Renderer, Plugin, Alerts)
```

`scripts/check-branding.py` fails on an empty or placeholder value, so a release
build can't be made with one.

**`MAC_BUNDLE_ID` is permanent.** It keys the profile directory, keychain
items, LaunchServices registration, and the updater's app ID. Changing it after
a release orphans every user's data.

## Asset manifest

Derived from the `_google_chrome` / `_is_chrome_for_testing_branded`
conditionals in `theme_resources.grd` and `chrome_unscaled_resources.grd`, plus
`chrome/BUILD.gn`. A missing file is a grit **build failure**, not a fallback.

`scripts/make-icons.py --verify` lists the set and reports what is absent.

### `theme/tangent/`

| File | Consumer |
|---|---|
| `BRANDING` | `branding_file_path`; product/company names |
| `mac/app.icns` | `chrome/BUILD.gn` — the Dock/Finder icon |
| `mac/Assets.car` | `chrome/BUILD.gn` — compiled asset catalog |
| `mac/nightly/{app.icns,Assets.car}` | Nightly app and Alerts helper during signing, plus the disk image volume icon |
| `product_logo_{48,64,128,256}.png` | `IDR_PRODUCT_LOGO_*` |
| `product_logo_22_mono.png` | `IDR_STATUS_TRAY_ICON` — macOS menu bar |
| `product_logo.svg` | `IDR_PRODUCT_LOGO_SVG` |
| `product_logo_animation.svg` | `IDR_PRODUCT_LOGO_ANIMATION_SVG` |

### `theme/tangent-dev/` and `theme/default_{100,200}_percent/tangent-dev/`

The Dev build's branded asset component. Every file is a symlink to the
matching file in `theme/tangent/` except the macOS icon:

| File | Consumer |
|---|---|
| `mac/app.icns` | `chrome/BUILD.gn` — the Dock/Finder icon of a dev build |
| `mac/Assets.car` | `chrome/BUILD.gn` — compiled asset catalog of a dev build |
| everything else | symlinks to the matching `tangent/` asset |

`vector_icons/tangent-dev/` likewise symlinks `product.icon` and
`product_refresh.icon` to those in `vector_icons/tangent/`.

### `theme/default_{100,200}_percent/tangent/`

The `200_percent` file is **2x the pixel size of its name** — `product_logo_32.png`
there is 64x64. This is grit's scale-factor convention, not a mistake.

| File | 1x | Consumer |
|---|---|---|
| `product_logo_16.png` | 16x16 | `IDR_PRODUCT_LOGO_16` |
| `product_logo_32.png` | 32x32 | `IDR_PRODUCT_LOGO_32` |
| `favicon_password_manager.png` | 16x16 | `IDR_PASSWORD_MANAGER_FAVICON` |
| `product_logo_name_22.png` | 97x22 | `IDR_PRODUCT_LOGO_NAME_22` |
| `product_logo_name_22_white.png` | 97x22 | `IDR_PRODUCT_LOGO_NAME_22_WHITE` |

### `vector_icons/tangent/`

`product.icon` and `product_refresh.icon` (`components/vector_icons/BUILD.gn`).
These are Chromium's vector-icon DSL, **not SVG** and
follow the shapes of `src/icon-composer/tangent.icon/Assets`. `product.icon` is the
mark in one colour, which the surface chooses. `product_refresh.icon` is the app icon:
the mark and its dot on the average colour of the sky. The crossbar and the stem are
separate paths, because as one path their overlap is a hole.

### Deliberately absent

`webstore_icon*.png` and the `product_logo_*_SHORTCUTS` assets look branded but
are hardcoded to `chromium/` in the `.grd` files. They never consult our
branding component, so supplying them here would be dead weight.

## Wordmark and type

The source for the lowercase name is Instrument Sans at weight 640, on a 100-unit
em with round joins. The plain mark uses a 5-unit stroke and −2.2 tracking. The
welcome sticker uses 4 and −0.4, with one closed paper path behind the whole word.
Keep both upright in the app.
The plain SVG inherits the native text colour in About and the update notice.
Chromium uses the same contours in ink and white at 97×22 and 194×44.

The fonts in `tangent-ui/assets/brand` are Latin
subsets, with their SIL Open Font Licenses. The import fixes Fraunces at
weight 620, SOFT 88 and WONK 0 while keeping optical size variable. Secant
registers both fonts privately on the overlay. Other characters fall back to
the platform. Buttons, menus, and browser chrome retain the system font.

## Regenerating

Normal builds use the checked-in outputs. `brand_type.py` makes the wordmarks from
the bundled Instrument Sans. `--site-fonts` takes a folder with newer font files.

```bash
uv run scripts/brand_type.py
uv run scripts/brand_type.py --check
./scripts/make-icons.py tangent-chromium/branding/src/app.png
./scripts/make-icons.py --nightly
./scripts/make-icons.py --dev
./scripts/make-icons.py --verify
```

The release check verifies the four wordmark rasters against their generated
digest, including when the app icon is rebuilt independently. The
menu-bar glyph is scaled down from the colour icon, and the animation SVG is a
static copy of the product logo.

SVG sources need `rsvg-convert` (`brew install librsvg`) or `resvg`. A PNG of at
least 1024x1024 works with no extra tooling via `sips`.

To try the pipeline without artwork:

```bash
./scripts/make-icons.py --placeholder
```

Placeholders are magenta stripes. `theme/GENERATED` records whether the current set is placeholder,
and `check-branding.py` refuses to let a placeholder set reach a release build.

## The disk image window

`dmg/background.jpg` is the picture behind the two icons of a mounted disk
image, at 2x: the icon's blue-hour sky and ridges, and
between the icons a line that touches a circle around the amber dot, which is
how the mark itself is built. `src/dmg/make-background.swift` draws it and
holds the layout. `scripts/make-dmg-background.sh` writes the file, and with
`--preview <png>` a drawing of the whole window to look at.

`scripts/package-release.sh` (`install_dmg_window`) puts the picture, the
app's own icon as the volume icon, and a `.DS_Store` from Chromium's
`generate_dsstore.py` into every disk image, and after signing compares the
mounted image with them. The `.DS_Store` names the volume and the app, so it
is generated per channel and not kept. The icon positions and window size are
in both the Swift file and `install_dmg_window`: change them together.

Finder pins the picture to the top left, never scales it, and paints white
around it whatever background colour the window asks for. The picture is
therefore 3456 by 2160 points, so a larger window, as a window manager makes
it, shows more of the night. Finder also writes the icons' names in black in
light and dark mode, hence the pale plates under them.

Finder finds the picture by the volume's name and creation date, and by the
name alone if no volume has that date. Every Nightly's volume has the same
name, so a wrong date shows no picture as soon as an older disk image is still
open. Chromium's generator can only write a fixed date, so
`tangent-chromium/packaging/date-dmg-picture.py` writes the volume's real one
while the image can still be changed, and the check after signing does the same
to the generated layout before it compares them.

A script cannot see how Finder draws the window. After changing the picture
or the layout, open a packaged disk image and look, once alone and once with
an older image of the same name open.

### No Finder information in the image

Chromium's `pkg-dmg` builds the image with `hdiutil makehybrid`. On macOS 27
that tool puts a `com.apple.FinderInfo` attribute, holding only an unset icon
position, on every file, folder and link. Gatekeeper still accepts such an
app, but `codesign --verify --strict` refuses it, in the image and in every
copy dragged out of it. `scripts/package-release.sh` (`install_dmg_cleaner`)
therefore adds one counted step to its private copy of `pkg-dmg`:
`tangent-chromium/packaging/clean-dmg-image.sh` clears the attribute from the
uncompressed image, before compression, signing and notarization. The volume's
own folder keeps its Finder information, because that is where the "this
volume has its own icon" flag lives. The gateway's strict check of the app in
the finished image is the receipt.
