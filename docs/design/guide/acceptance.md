# Ligpit UI and copy acceptance checklist

Apply this to every UI or copy change. Mark each item pass, fail, or N/A with evidence; a fail blocks merge. Tokens, ratios and dependency rules come from the [design guide](README.md).

## 1. Identity and tokens

- [ ] The screen reads as The desk: paper, kraft, shelf pigments and ink; one primary action.
- [ ] No blue-and-white SaaS dashboard look, glossy 3D, stacked badges, generic gradients, or cold minimalism.
- [ ] Colors, type, shadows and durations come from `src/styles/tokens.css`; values match the table in the [design guide](README.md).
- [ ] Each shelf uses its own pigment and always shows its name.
- [ ] Depth follows the shadow tokens; floating layers have a control-border edge.
- [ ] The theme follows the system in light and dark, with no switch.
- [ ] No hex value was changed to make a check pass.

## 2. Contrast and accessibility

- [ ] Pigment text, kraft ink and focus rings match the ratios in the [design guide](README.md); no accent text on the desk color.
- [ ] Every text/background pair matches the computed table in the [design guide](README.md).
- [ ] Text on accent fills matches the computed ratios: light `#B24C32` with `#FDFBF7` is 5.11:1 (pass normal); dark `#D46A4E` with `#FDFBF7` is 3.40:1 (fails normal text) and with `#171614` is 5.14:1 (pass normal). Dark accent buttons need dark text `#171614`.
- [ ] Expiry text uses `#96601B` in light and `#C57E24` in dark; `#A66A1E` may remain only as a non-text marker color. Light expiry passes normal text (4.75:1 on window, 5.10:1 on paper, 4.61:1 on expiry surface); dark secondary `#958C7F` (5.46:1, 5.02:1), expiry `#C57E24` (5.50:1, 5.05:1), and sage `#559B7A` (5.47:1, 5.03:1) all pass normal text on base and raised surfaces.
- [ ] Hairlines are never the only visible boundary of a control, focus state, or state change (they measure 1.20:1 to 1.31:1).
- [ ] Any new or changed color pair has a fresh WCAG 2.2 calculation recorded with method, ratio, and pass/fail.
- [ ] Every control is keyboard reachable with a visible focus indicator; icons and fields have accessible names.
- [ ] A 90-character filename exposes the full name through title, tooltip, or accessible label, not clipped text alone.
- [ ] `prefers-reduced-motion` is honored: no transforms or animation, state changes stay instant.

## 3. Layout

- [ ] One window: top bar, waiting pile, one large paper, sentence, message ledge, six drawers.
- [ ] Clicking a drawer opens it and never chooses the shelf.
- [ ] Coming Up is absent unless something is due within 30 days.
- [ ] Works at 1200x780 and 960x640; 90-character filenames break nothing.
- [ ] 1, 4, 12 and 50 waiting papers each work; 50 shows one batch summary with a progress line and no per-file dialogs.
- [ ] Unreadable OCR shows a clear status and a retry or manual edit path.
- [ ] Phone Snap runs only while its modal is open, on the home network; if a firewall or network mismatch blocks it, the UI gives one short plain-English message with no red error and offers AirDrop, USB, or Nearby Share.
- [ ] The QR view is separate from the six drawers, groups codes by kind, shows masked details only, shows a link's full address before opening, marks codes that look single-use or have an expiry or fixed amount, and its look is approved by the owner.
- [ ] Amounts and currency in the sentence never block filing, keep missing or doubtful amounts empty or marked, mark guesses, and ask in the sentence without a pop-up or once per paper in a batch.
- [ ] The Money page says filed papers only, defaults to Spending with Money in optional, uses one total per currency, shows typed rate and date, opens the papers behind every number, shows possible doubles until confirmed, guards CSV formula cells, and has charts readable without color and as a table; its look is approved by the owner.
- [ ] Nothing needs inline scripts or styles, remote assets, or `<img>`, `data:` or `blob:` images.

## 4. Keyboard

- [ ] Cmd/Ctrl+K opens search; Cmd/Ctrl+Z undoes outside text fields.
- [ ] J/K or arrows move through papers.
- [ ] Enter files; without a shelf it opens the shelf menu with no item preselected.
- [ ] Held and rapid Enter never double-file or file into an unchosen shelf.
- [ ] 1-6 chooses the matching shelf.
- [ ] P opens phone snap; Space previews without scrolling; M toggles sound, which stays visible and persistent.
- [ ] Single-key shortcuts do not fire while typing.

## 5. Sound and motion

- [ ] Sound plays at exactly three moments: file arrives, file filed, PDF compress/merge done.
- [ ] Filing animation never delays the next paper; undo removes a copy in flight.
- [ ] The stamp is never written to the file.
- [ ] No decorative loops, parallax, confetti, or gratuitous motion.
- [ ] With reduced motion there is no flying copy or stamp and nothing essential is lost.

## 6. Copy

- [ ] Plain, concrete English: no hype, no guilt, no red errors, no pop-ups.
- [ ] No "Oops", "Uh oh", "Failed!", exclamation marks, blame ("You forgot"), or inflated claims.
- [ ] Errors say what happened and what the user can do next.
- [ ] Copy was tested against a 90-character filename, an unreadable OCR result, and a 50-file import.
- [ ] Dates, sizes, shortcuts, and OCR snippets use the monospace face with tabular numerals.

## 7. Gratitude card

- [ ] At most one card exists, in the corner, takes no focus, with one variant.
- [ ] It appears only after a measurable threshold: 15 documents filed, OR 25 MB or more saved by compression, OR the first expiry reminder marked Done; never on first launch or before a threshold is met.
- [ ] Copy is plain and honest with no guilt, no hype and no pressure, says Ligpit stays free and open source, and makes support optional; otherwise support links live only in About and on the website.
- [ ] It is permanently dismissible; after dismissal and an app restart it does not return.

## 8. Product and license guardrails

- [ ] No internet requests at all: no accounts, telemetry, cloud calls, or external AI APIs were added. The only permitted network use is the Phone Snap local server, on the home network, and only while its modal is open.
- [ ] $0 to run and launch; no Docker or terminal setup for users.
- [ ] Plain folders remain the source of truth; any index is rebuildable; ordinary-laptop performance was considered.
- [ ] New dependencies were checked against their LICENSE file: GPL-3.0-or-later compatible and permissive (MIT, BSD, Apache-2.0, ISC, Zlib). MPL-2.0 is flagged for review; no GPL, AGPL, or proprietary dependency.
- [ ] Licenses of anything new were checked at the source; nothing was copied from another design or site.
- [ ] IBM Plex Sans and IBM Plex Mono (OFL-1.1) are chosen and bundled with the license text shipped; OFL-1.1 is allowed for fonts only, and the other pairs stay alternatives only.
- [ ] Release-facing changes follow `vMAJOR.MINOR.PATCH`, matching git tags, GitHub Releases for installers, and human commit messages.

## 9. Evidence to attach

- Light default screenshot and dark screenshot, or a note that dark is unchanged.
- Keyboard pass list.
- Results for the 90-character filename, unreadable OCR, and 50-file batch cases.
- Contrast calculation for any new pair.
- Offline check: with internet access blocked and the local network still available, confirm via request logs or network inspector that Ligpit never attempts an internet request (not merely that requests fail), and that Phone Snap either works locally or shows the fallback message with no red error.
- License check note with primary LICENSE URL and the date checked.
