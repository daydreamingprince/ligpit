# Ligpit design guide

Ligpit (Tagalog, "League Peat": clearing clutter and putting things back where they belong) is a free macOS and Windows desktop app. A user drops in a messy receipt, bill, warranty, ID or PDF; Ligpit OCRs it offline, renames it, files it into plain folders the user owns, makes it searchable, and reminds them before expiry.

## How to use this guide

- Read it before designing, building or reviewing any screen, interaction, motion, sound or interface copy.
- Before merging a UI or copy change, apply the [acceptance checklist](acceptance.md) and collect the evidence it asks for.
- The approved screens, states and copy are in the [UI spec](../v1-ui-spec.md). The [first design preview](../preview/index.html) is a historical snapshot; the spec wins where they differ.

## Non-negotiables

- Offline: no internet requests at all — no accounts, telemetry, cloud, or external AI APIs. The only permitted network use is the Phone Snap local server, on the home network, and only while its modal is open. $0 to run and launch.
- No Docker or terminal setup for users. Plain folders are the source of truth; any index must be rebuildable. Light on ordinary laptops.
- Stack: Tauri 2 (Rust), React, TypeScript, Vite. License: GPL-3.0-or-later.
- Dependencies must be GPL-3.0 compatible and permissive (MIT, BSD, Apache-2.0, ISC, Zlib; flag MPL-2.0), so the owner can also offer separate commercial terms later. No GPL, AGPL, or proprietary dependencies. OFL-1.1 is allowed for fonts only (see Type).

## Visual identity

"The desk": physical paper stationery in cream, kraft and ink. Uncoated paper lifted off the desk with shadows from the `--shadow-*` tokens, kraft drawer fronts, one pigment per shelf, ink stamps. Protect one large paper, an editable sentence, six drawers and "Your desk is clear." Avoid blue-and-white SaaS dashboards, glossy 3D, stacked badges, generic gradients, and cold minimalism. Exact layout, states and copy are in `docs/design/v1-ui-spec.md`; values are in `src/styles/tokens.css`.

### Color tokens

The theme follows the system; the app has no theme switch.

| Token | Light | Dark | Role |
| --- | --- | --- | --- |
| Window | `#F6F3EC` | `#171614` | App background |
| Paper | `#FDFBF7` | `#201E1B` | Cards and surfaces |
| Desk | `#EDE7DA` | `#121110` | Cabinet and page backgrounds |
| Hairline | `#E4DDD0` | `#302C27` | Decorative rules only |
| Ink | `#1F1C18` | `#EFECE6` | Primary text |
| Secondary ink, control border | `#6E665B` | `#958C7F` | Supporting text, control edges |
| Accent, focus | `#B24C32` | `#D46A4E` | Primary action, focus, selection |
| On accent, on pigment | `#FDFBF7` | `#171614` | Text on fills |
| Expiry | `#96601B` | `#C57E24` | Due and doubtful |
| Expiry surface | `#F7EFE1` | `#201E1B` | Behind expiry |
| Sage | `#3B6B54` | `#559B7A` | Space saved |
| Kraft / pressed / ink | `#E4D7BD` / `#D6C6A6` / `#4A4136` | `#2B2721` / `#3A342B` / `#D9D1C3` | Drawers |
| Receipts | `#855814` | `#D09A4A` | Shelf 1 |
| Warranties | `#A4472F` | `#DC7C61` | Shelf 2 |
| Bills | `#2F5D73` | `#74A9C1` | Shelf 3 |
| IDs | `#6B4A6E` | `#B594B9` | Shelf 4 |
| Medical | `#3B6B54` | `#62A886` | Shelf 5 |
| Important | `#8A3A45` | `#D58590` | Shelf 6 |

Scanned pages (`#FFFDF8`) and ink stamps (the light pigments) look the same in both themes. A shelf's name is always written; color is never the only cue.

### Contrast

Computed 2026-12-22 with the WCAG 2.2 relative luminance formula (https://www.w3.org/TR/WCAG22/; sRGB; 4.5:1 for normal text, 3:1 for large text and UI parts).

| Text on surface | Light | Dark |
| --- | --- | --- |
| Ink on window / paper / desk | 15.31 / 16.42 / 13.77 | 15.34 / 14.10 / 16.00 |
| Secondary on window / paper | 5.10 / 5.47 | 5.46 / 5.02 |
| Expiry on window / paper / expiry surface | 4.75 / 5.10 / 4.61 | 5.50 / 5.05 / 5.05 |
| Sage on paper | 5.95 | 5.03 |
| Kraft ink on kraft / pressed | 7.02 / 5.94 | 9.79 / 8.12 |
| On accent on accent | 5.11 | 5.14 |
| On pigment on each shelf, 1 to 6 | 5.97, 5.77, 6.92, 7.18, 5.95, 7.33 | 7.24, 6.11, 7.05, 6.80, 6.43, 6.53 |
| Stamp pigments on scanned page | 5.87 to 7.45 | same |

| Non-text | Light | Dark |
| --- | --- | --- |
| Accent focus ring: window, paper, desk, kraft, pressed | 4.77, 5.11, 4.29, 3.71, 3.14 | 5.14, 4.73, 5.36, 4.22, 3.50 |
| Control border: window, paper, desk, kraft, pressed | 5.10, 5.47, 4.59, 3.97, 3.36 | 5.46, 5.02, 5.69, 4.48, 3.71 |

All pass. Flags:

- Do not set accent text on the desk color (4.29:1).
- Dark accent buttons need `#171614` labels; `#FDFBF7` on `#D46A4E` is 3.40:1 and fails.
- Hairlines are below 3:1 (1.20 to 1.31). Never make one the only boundary of a control or state.
- `#A66A1E` is retired as a text color.

## Type

Use one readable grotesque sans plus one monospace. Set dates, sizes, shortcuts, and OCR snippets in the mono with tabular numerals (`font-variant-numeric: tabular-nums`).

Chosen and bundled: IBM Plex Sans + IBM Plex Mono, under SIL OFL 1.1 with the license text shipped (https://github.com/IBM/plex/blob/master/LICENSE.txt). OFL-1.1 is allowed for fonts only.

Alternatives considered (not chosen, not bundled; all SIL OFL 1.1, licenses verified 2026-12-22):

| Sans | Monospace | License sources |
| --- | --- | --- |
| Inter | JetBrains Mono | https://github.com/rsms/inter/blob/master/LICENSE.txt and https://github.com/JetBrains/JetBrainsMono/blob/master/OFL.txt |
| Source Sans 3 | Source Code Pro | https://github.com/adobe-fonts/source-sans/blob/release/LICENSE.md and https://github.com/adobe-fonts/source-code-pro/blob/release/LICENSE.md |

Recheck notes: TTFs inspected from Google Fonts (https://github.com/google/fonts/tree/main/ofl) on 2026-12-22. IBM Plex Mono has fixed-width digits (600/1000 units), so dates, sizes, shortcuts, and OCR snippets stay aligned; Inter also exposes an explicit `tnum` feature.

## Layout: one window

- Top bar: Search, Coming Up, Snap with phone, Sound, Open Vault Folder, Settings. No rail.
- Desk: waiting pile, one large paper, sentence with File it.
- A ledge for messages, then six drawers. A drawer click opens it; it never chooses a shelf.
- Coming Up is a calendar card on the desk, absent unless something is due within 30 days.
- Other screens replace the desk or sit in dialogs, and use fewer elements than the desk.
- QR codes live in a separate QR view, not a seventh drawer; the approved six-drawer desk stays. The QR view look is to be designed and approved by the owner.
- The Money page covers filed papers only, shows one total per currency, opens the papers behind every number, and has charts readable without color and as a table. Its look is to be designed and approved by the owner.
- Down to 960x640 with no sideways scroll; 90-character filenames wrap or truncate with the full name reachable.
- 50 files at once get one progress line and a 4px bar, not 50 dialogs.
- Unreadable OCR gets a clear status with retry or editing.

## Depth

Shadows from the tokens `--shadow-*` for the paper, thumbnails, drawers and floating layers; floating layers also get a control-border edge. No gradients, no stacked badges.

## Keyboard

| Key | Action |
| --- | --- |
| Cmd/Ctrl+K | Search |
| Cmd/Ctrl+Z | Undo filing, move, rename, snooze or done (not in text fields) |
| J/K or arrows | Move through waiting or filed papers |
| Enter | File it (a held key does nothing) |
| 1-6 | Choose shelf 1-6 |
| P | Phone snap |
| Space | Preview |
| M | Sound on or off |

Sound control stays visible and its state persists. Single-key shortcuts must not fire while typing. Focus is always visible.

Phone Snap runs its local server on the home network only while its modal is open. If a firewall or network mismatch blocks it, show one short plain-English message with the cause and what to do next, with no red error, and offer AirDrop, USB, or Nearby Share as fallbacks.

## Sound and motion

- Exactly three sounds: file arrives, file filed, PDF compress/merge done. Recipes are in the spec.
- Filing: state changes at once, then a copy is stamped (90ms), held (70ms) and dropped into its drawer (300ms). The stamp is animation only and is never written to the file.
- Other motion only shows cause and state. No loops, parallax or confetti.
- `prefers-reduced-motion`: no animation, no flying copy, no stamp; state changes stay instant.

## Copy

Plain, concrete English. No hype, no guilt, no red errors, no pop-ups. Say what happened and what to do next. Test every change with 90-character filenames, unreadable OCR, and 50 files at once. Avoid "Oops", "Uh oh", "Failed!", exclamation marks, blame ("You forgot"), and inflated claims. Example: "Couldn't read this page. Try a clearer photo or enter the details by hand." instead of "OCR failed".

## Gratitude card

Show one card in the corner that takes no focus, only after measurable value: 15 documents filed, OR 25 MB or more saved by compression, OR the first expiry reminder marked Done. Never show it on first launch or before a threshold is met. It is permanently dismissible; once dismissed it never appears again, and there is one variant only.

Copy is plain and honest with no guilt, no hype and no pressure, says Ligpit stays free, and makes support optional. The full support message is always in About. Other support links live only on the Money page receipt, on the website and in the repository.

## Libraries, fonts and assets

- $0 only. Nothing that needs payment or an account.
- Check the license file at the source before adding anything, and record the URL and date.
- Dependencies must be permissive and GPL-3.0 compatible (see Non-negotiables). OFL-1.1 is allowed for fonts only.
- Other people's designs and sites are for study. Never copy them.
