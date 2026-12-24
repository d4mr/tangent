# Icon Composer document for the Tangent app icon

`tangent.icon` is the app icon: a painted night sky (`Assets/0-sky.png`), the
cream T (`Assets/2-mark.svg`) and the amber dot (`Assets/3-dot.svg`). It has one
appearance, used in light and dark mode alike. `scripts/make-icons.py` compiles
it with `actool` into `theme/tangent/mac/app.icns` and `Assets.car`.

Run `./scripts/make-icons.py --nightly` from the repository root to compile
the Nightly pair into `theme/tangent/mac/nightly/`. The generator copies
`tangent.icon` to a temporary document and replaces the sky and dot with
the red sunset painting (`nightly/0-sunset.png`) and gold crescent
(`nightly/3-moon.svg`). Both versions keep the same T, material settings
and `AppIcon` catalog name. Regenerate
both pairs after changing a shared layer.

`../app.png` is a flat 1024 render of the same document, inset to 896, and is
the source for every non-macOS slot. Regenerate it after changing the document:

    ICTOOL="$(xcode-select -p)/../Applications/Icon Composer.app/Contents/Executables/ictool"
    "$ICTOOL" tangent.icon --export-image --output-file render.png \
      --platform macOS --rendition Default --width 1024 --height 1024 --scale 1

then scale `render.png` to 896 and centre it on a transparent 1024 canvas.

The sky is a picture in the style of an oil painting. The mark is not tilted and has no keyline.

Unrelated, despite the name: `branding/vector_icons/tangent/*.icon` are
Chromium's own vector-icon text format, not Apple `.icon` documents.
