# Icon Composer document for the Tangent app icon

`tangent.icon` is the app icon: the owner's reference artwork cropped to the
icon face (822x822, no backdrop or drop shadow) and scaled to 1024 as the single
background layer `Assets/0-face.png` — a navy starry sky, the cream T and the
amber dot. It has one appearance, used in light and dark mode alike.
`scripts/make-icons.py` compiles it with `actool` into
`theme/tangent/mac/app.icns` and `Assets.car`.

Run `./scripts/make-icons.py --nightly` from the repository root to compile
the Nightly pair into `theme/tangent/mac/nightly/`. The generator copies
`tangent.icon` to a temporary document and replaces the face with the red sky
and gold crescent reference (`nightly/0-face.png`). Both versions keep the
`AppIcon` catalog name. Regenerate both pairs after changing a shared layer.

`tangent-dev.icon` is the Dev build's icon, compiled by
`./scripts/make-icons.py --dev` into `theme/tangent-dev/mac/`. Its single
background layer, `Assets/0-blueprint.png`, is the owner's reference artwork
cropped to the icon face (no backdrop or drop shadow) and scaled to 1024:
a blueprint-blue field of fine grid lines and construction circles, the cream
T, and an amber gear in place of the dot. Icon Composer masks it to the family
squircle.

`../app.png` is a flat 1024 render of the same document, inset to 896, and is
the source for every non-macOS slot. Regenerate it after changing the document:

    ICTOOL="$(xcode-select -p)/../Applications/Icon Composer.app/Contents/Executables/ictool"
    "$ICTOOL" tangent.icon --export-image --output-file render.png \
      --platform macOS --rendition Default --width 1024 --height 1024 --scale 1

then scale `render.png` to 896 and centre it on a transparent 1024 canvas.

The sky is a picture in the style of an oil painting. The mark is not tilted and has no keyline.

Unrelated, despite the name: `branding/vector_icons/tangent/*.icon` are
Chromium's own vector-icon text format, not Apple `.icon` documents.
