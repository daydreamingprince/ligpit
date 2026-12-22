# Ligpit logo: the folded receipt

A till receipt folded once into a sharp L, going into a brass slot on a honey wood drawer front, with a red label. **This is the approved logo.** The app icons and the root README header come from here. The files in `web/` are ready for the site.

`index.html` shows it large, at every size, in grayscale, in a mock Dock, taskbar and browser tab, with the wordmark and the README header. It works offline. `npm run render` also writes `proof.png`, a picture of the first part at one image pixel per screen pixel, which is not committed.

## Files

| Path | What it is |
| --- | --- |
| `icons/Ligpit.icns` | macOS app icon |
| `icons/Ligpit.ico` | Windows app icon: 16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256 |
| `icons/macos-*.png` | The macOS icon as PNG, 1024 to 16 |
| `icons/windows-*.png` | Windows PNGs: every size in the `.ico`, plus 128, 512, 1024 |
| `web/favicon.svg`, `web/apple-touch-icon.png` | Website tab and 180 px touch icon |
| `header/readme-header-*.png` | Icon and wordmark for the top of the README, light and dark, 840 px wide |
| `flat/icon.svg` | The flat icon |
| `flat/lockup*.svg` | Icon and wordmark: color and one ink, light and dark |
| `flat/mark*-one-color*.svg` | The mark in one ink, large and 16 px, for light and dark |
| `flat/icon-{16,20,24,32}-*.svg` | Small drawings on their own pixel grids |
| `tools/` | Source. `scene.js` is the three.js model and lighting, `flat.mjs` draws the flat art |

Sizes of 48 px (Windows) and 64 px (macOS) upward are renders. Smaller ones are flat drawings: one fold, no grain, no brass.

## Colors

The honey wood is matched by eye to the drawer fronts in the landing page room. The label is Ligpit's ink red (`#B24C32` in the render's card, `#A63B26` in the flat art, a shade deeper so that it stays apart from honey at 16 px).

## Guidance followed

Read on 2026-12-22.

**Apple**, [App icons](https://developer.apple.com/design/human-interface-guidelines/app-icons): 1024 px canvas, content kept centered, recognizable without text. The page asks for unmasked, layered art made with Icon Composer. **We have not done that.** `Ligpit.icns` is the older kind: an 824 px rounded square with 100 px margins and its own shadow. Tried on macOS 27.0.1, the system showed it as a full icon, redrawn to its own rounder corners. It shrinks art onto a grey plate if the outline is not exactly that square, so `build.mjs` cuts it to the exact shape.

**Microsoft**, [design](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-design) and [construction](https://learn.microsoft.com/en-us/windows/apps/design/style/iconography/app-icon-construction): transparent background, a simple silhouette, light from the top left, a straight-on view, and the listed sizes. Small corner radius. Departures: this is a lit object, not a flat two-step gradient drawing, and the drawer's lower edge shows. The same art serves light and dark themes. MSIX tile assets (`AppList.targetsize-*`, altform variants) are not made; the app ships an `.ico`.

## Similar marks

**This is not a trademark check.** It is a few web searches in plain words ("app icon folded receipt letter L", "receipt scanner logo", "paper slot logo" and others) and a look through 213 icons returned by Apple's public App Store search for "receipt scanner", "document organizer" and similar, on 2026-12-22. Nothing of ours was uploaded and the project was not named. Text search cannot compare pictures, and no trademark register was searched.

### The closest: LumiDoc PDF Scanner

[LumiDoc](https://apps.apple.com/us/app/lumidoc-pdf-scanner/id6804972439), a document scanner, also uses a folded L. Its picture is not copied or included here.

| | LumiDoc | Ligpit |
| --- | --- | --- |
| Ground | A smooth red-to-orange gradient | A honey wood drawer front with grain |
| The L | A glossy white ribbon, folded | A torn till receipt with printing, folded |
| Around it | Nothing | A dark drawer opening behind the paper and a brass slot it goes into |
| Top right | Empty ground | A red label |
| At 64 px | A white L on red-orange | A cream L on brown-gold, with a red block top right and dark gaps beside the paper |
| At 16 to 32 px | A white L on red-orange | A cream L on honey, with the red label and a dark slot |

The two still share the idea of a pale folded L. The ground color, the label and the drawer are what set them apart at small sizes.

### Others

| Found | What is alike | How this differs |
| --- | --- | --- |
| [Receipt Scanner - Easy Manager](https://apps.apple.com/us/app/receipt-scanner-easy-manager/id1545815944) | A receipt that curls over and runs sideways | Blue, upright sheet with the word "RECEIPT", no L, no slot |
| [Tiveren: The Receipt Holder](https://apps.apple.com/us/app/tiveren-the-receipt-holder/id1458049140) | A torn receipt and a slot | Paper hangs straight down out of the slot, a blue T shape |
| [Receipt Scanner - Tax Export](https://apps.apple.com/us/app/receipt-scanner-tax-export/id6757635916) | A curved receipt going into an object | Into a phone, dark green, no L |
| [POS Receipt Printer & Maker](https://apps.apple.com/us/app/pos-receipt-printer-maker/id6754807040) | A torn receipt in a slot | A printer, seen from the front |

## Render it again

```sh
cd docs/design/logo2/tools
npm run setup    # first time only: pinned copies of three, Playwright, fontkit and a headless Chromium
npm run render   # rewrites the icons, SVGs, proof.png and index.html
```

Needs Node 22. The `.icns` step uses `iconutil`, which ships with macOS. `tools/node_modules` is not committed and the app gains no dependency. three.js and fontkit are MIT, Playwright is Apache-2.0. The model, textures and lights are made in code; no picture files go into the render. The wordmark is IBM Plex Sans SemiBold (SIL OFL 1.1) as paths.
