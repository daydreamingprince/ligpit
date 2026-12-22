---
name: ligpit-design
description: Use when designing, reviewing, or changing Ligpit UI, interaction, motion, sound, or interface copy. Encodes the warm stationery visual system, contrast limits, three-pane layout, keyboard and sound rules, copy tests, and review checklists for this offline desktop app.
---

# Ligpit Design

Ligpit (Tagalog, "leeg-PEET": clearing clutter and putting things back where they belong) is a free macOS and Windows desktop app. A user drops in a messy receipt, bill, warranty, ID or PDF; Ligpit OCRs it offline, renames it, files it into plain folders the user owns, makes it searchable, and reminds them before expiry.

## When to use

- Building or reviewing any Ligpit screen, component, interaction, motion, sound, or interface copy.
- Adding a dependency, font, icon, or visual asset: check `references/resources.md` first.
- Running a pre-merge review: apply `references/acceptance.md`.

## Non-negotiables

- Offline: no internet requests at all — no accounts, telemetry, cloud, or external AI APIs. The only permitted network use is the Phone Snap local server, on the home network, and only while its modal is open. $0 to run and launch.
- No Docker or terminal setup for users. Plain folders are the source of truth; any index must be rebuildable. Light on ordinary laptops.
- Stack: Tauri 2 (Rust), React, TypeScript, Vite. License: GPL-3.0-or-later.
- Dependencies must be GPL-3.0 compatible and permissive (MIT, BSD, Apache-2.0, ISC, Zlib; flag MPL-2.0), so the owner can also offer separate commercial terms later. No GPL, AGPL, or proprietary dependencies. Font licenses need owner confirmation (see Type).

## Visual identity

Warm physical stationery: uncoated paper, hairline ink rules, restrained stamp pigment. Avoid blue-and-white SaaS dashboards, glossy 3D, stacked badges, generic gradients, and cold minimalism.

### Color tokens

Light (default):

| Token | Hex | Role |
| --- | --- | --- |
| Window | `#F6F3EC` | App background |
| Paper | `#FDFBF7` | Cards and surfaces |
| Hairline | `#E4DDD0` | 1px rules, not heavy shadows |
| Ink | `#1F1C18` | Primary text |
| Secondary ink | `#6E665B` | Supporting text |
| Terracotta accent | `#B24C32` | Sparing accent and selected state |
| Expiry | `#A66A1E` on `#F7EFE1` | Expiry label and tinted surface |
| Space-saved sage | `#3B6B54` | Space-saved state |

Dark:

| Token | Hex |
| --- | --- |
| Surface base | `#171614` |
| Surface raised | `#201E1B` |
| Hairline | `#302C27` |
| Ink | `#EFECE6` |
| Accent | `#D46A4E` |

Dark secondary ink, expiry, and sage tokens are not specified in the brief. Do not invent them; define and contrast-check them before shipping those states in dark mode.

### Contrast

Computed 2026-12-22 from the hex values with the WCAG 2.2 relative luminance formula (https://www.w3.org/TR/WCAG22/; sRGB; 4.5:1 for normal text, 3.0:1 for large text and UI parts). Ratios are rounded to two decimals. No colors were changed.

Light theme text on surfaces:

| Text token | On window `#F6F3EC` | On paper `#FDFBF7` | On expiry surface `#F7EFE1` | Verdict |
| --- | --- | --- | --- | --- |
| Ink `#1F1C18` | 15.31:1 | 16.42:1 | 14.86:1 | Pass normal |
| Secondary ink `#6E665B` | 5.10:1 | 5.47:1 | 4.95:1 | Pass normal |
| Accent `#B24C32` | 4.77:1 | 5.11:1 | 4.63:1 | Pass normal |
| Expiry `#A66A1E` | 4.03:1 | 4.32:1 | 3.91:1 | **Fails normal text** (< 4.5); passes large text only (>= 3.0) |
| Sage `#3B6B54` | 5.55:1 | 5.95:1 | 5.38:1 | Pass normal |

Dark theme text on surfaces:

| Text token | On base `#171614` | On raised `#201E1B` | Verdict |
| --- | --- | --- | --- |
| Ink `#EFECE6` | 15.34:1 | 14.10:1 | Pass normal |
| Accent `#D46A4E` | 5.14:1 | 4.73:1 | Pass normal |

Text on accent fills (button labels):

| Theme | Fill | Label | Ratio | Verdict |
| --- | --- | --- | --- | --- |
| Light | Accent `#B24C32` | `#FDFBF7` | 5.11:1 | Pass normal |
| Dark | Accent `#D46A4E` | `#FDFBF7` | 3.40:1 | **Fails normal text** (< 4.5); passes large text only (>= 3.0) |
| Dark | Accent `#D46A4E` | `#171614` | 5.14:1 | Pass normal |

Light accent buttons pass normal text with `#FDFBF7`. Dark accent buttons need dark text (`#171614`, 5.14:1); `#FDFBF7` labels on dark accent are 3.40:1 and fail normal text.

Flags:

- **Expiry `#A66A1E` fails normal text** on all three light surfaces (4.03:1, 4.32:1, 3.91:1). Use it only for large text (24px regular or 18.66px bold and up) or non-text indicators, or pair it with a text label. Do not change the hex; a token change needs owner approval and a fresh contrast calculation.
- Hairlines are decorative and below 3:1: light `#E4DDD0` is 1.22:1 on window and 1.31:1 on paper; dark `#302C27` is 1.30:1 on base and 1.20:1 on raised. Never make a hairline the only visible boundary of a control or state.
- Expiry surface `#F7EFE1` on paper is 1.10:1: a tint, not a border; always pair it with text or an icon.

## Type

Use one readable grotesque sans plus one monospace. Set dates, sizes, shortcuts, and OCR snippets in the mono with tabular numerals (`font-variant-numeric: tabular-nums`).

Openly licensed pairs, licenses verified 2026-12-22 (all SIL OFL 1.1):

| Sans | Monospace | License sources |
| --- | --- | --- |
| IBM Plex Sans | IBM Plex Mono | https://github.com/IBM/plex/blob/master/LICENSE.txt |
| Inter | JetBrains Mono | https://github.com/rsms/inter/blob/master/LICENSE.txt and https://github.com/JetBrains/JetBrainsMono/blob/master/OFL.txt |
| Source Sans 3 | Source Code Pro | https://github.com/adobe-fonts/source-sans/blob/release/LICENSE.md and https://github.com/adobe-fonts/source-code-pro/blob/release/LICENSE.md |

Recheck notes: inspected TTFs from Google Fonts (https://github.com/google/fonts/tree/main/ofl) on 2026-12-22. IBM Plex Mono, JetBrains Mono, and Source Code Pro all have fixed-width digits (600/1000 units), so numerals stay aligned; Inter also exposes an explicit `tnum` feature. OFL 1.1 is not on the project's explicit permissive dependency list; confirm font bundling with the owner before shipping.

## Layout: one window

- Left rail: Inbox count, shelves, Coming Up, Open Vault Folder.
- Center column: inbox cards or list.
- Right pane: preview, four PDF tools, OCR status, path.
- Coming Up strip is hidden unless something is due within 30 days.
- Use 1px hairline rules, not heavy shadows. No stacked badges.
- 90-character filenames must wrap or truncate without breaking the layout; keep the full name reachable (title, tooltip, or accessible label and path).
- 50 files at once need one calm batch state with progress, not 50 dialogs.
- Unreadable OCR needs a clear status plus manual retry or edit.

## Keyboard

| Key | Action |
| --- | --- |
| Cmd/Ctrl+K | Search |
| J/K or Up/Down | Move through the inbox |
| Enter | File the focused item |
| 1-6 | Assign shelf 1-6 |
| P | Phone snap |
| Space | Preview |
| M | Mute or unmute |

Mute stays visible at all times and its state persists. Single-key shortcuts must not fire while focus is in a text field. Focus states must be visible without relying on hairlines alone.

Phone Snap runs its local server on the home network only while its modal is open. If a firewall or network mismatch blocks it, show a calm plain-English explanation and offer AirDrop, USB, or Nearby Share as fallbacks.

## Sound and motion

- Exactly three sound moments: file arrives, file filed, PDF compress/merge done. No other sounds. Mute is always visible.
- Motion only shows cause and state: arrival, filing, PDF completion, pane or selection change. No decorative loops, parallax, or confetti.
- Respect `prefers-reduced-motion`: remove transforms and animations while keeping state changes instant.
- No gratuitous motion.

## Copy

Plain, concrete English. No hype, no guilt, no scary errors. Say what happened and what to do next. Test every change with 90-character filenames, unreadable OCR, and 50 files at once. Avoid "Oops", "Uh oh", "Failed!", exclamation marks, blame ("You forgot"), and inflated claims. Example: "Couldn't read this page. Try a clearer photo or enter the details by hand." instead of "OCR failed".

## Gratitude card

Show one quiet card in the corner only after measurable value: 15 documents filed, OR 25 MB or more saved by compression, OR the first expiry reminder used. Never show it on first launch or before a threshold is met. It is permanently dismissible; once dismissed it never appears again, and there is one variant only.

Copy is warm and honest with zero guilt, says Ligpit stays free and open source, and makes support optional. Otherwise support links live only in About and on the website.

## Resources and review

- Before adding a library, template, font, icon, or asset, read `references/resources.md`. Verdicts are final: $0 only, verify LICENSE files, study without copying, React libraries render in HTML outside any Phaser/Three.js canvas.
- Before merging any UI or copy change, apply `references/acceptance.md` and collect the evidence it asks for.
