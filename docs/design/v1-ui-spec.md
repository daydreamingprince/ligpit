# Ligpit v1 UI spec: The desk

Owner approval: approved 2026-12-22

Tokens: `src/styles/tokens.css`. Preview: `docs/design/preview/index.html` (every screen and state), `app.html` (the clickable app) and `phone.html` (the phone page, 440×956). Behavior comes from `docs/plans/v1-architecture.md`; visual rules come from the [design guide](guide/README.md). The preview is a snapshot of the approved design that keeps its own copy of the fonts and tokens; later app changes are not copied back into it.

Where this document and the preview differ, this document wins. The preview's papers are invented drawings, its reading, saving and sounds are stand-ins, and its review bar is not part of the app.

## 1. Screen to task map

| Screen or state | Section | Tasks |
| --- | --- | --- |
| Window, top bar, keyboard, focus | 3, 4 | T9, T22 |
| First run and synced-folder note | 5 | T9, T36 |
| Drop, waiting pile, paper, sentence, filing, empty desks | 6 to 10 | T9, T36 |
| All waiting grid | 7 | T9, T36 |
| Search | 12 | T10, T36 |
| Large preview and Show the text | 13 | T10 |
| Rotate, no-text, needs-password, unreadable | 8, 13 | T16, T19 |
| Drawers, Open Vault Folder, undo, recovery, missing folder | 11, 14 | T20 |
| Coming Up card, list, snooze, done, reminder | 15 | T17, T21, T36 |
| Snap with phone dialog | 16 | T18, T36 |
| Phone page | 16 | T14, T18, T23 |
| PDF tools | 17 | T24 to T31, T36 |
| Settings, About, sounds, gratitude card | 18, 19 | T33, T36 |
| QR view and open QR code | 25 | T38, T22 |
| Amount and currency in the filing sentence | 8, 26 | T40, T22 |
| Money page | 26 | T42, T43 |

## 2. The idea

The window is a desk. Waiting papers are stacked on the left, one large paper sits in the middle, an English sentence beside it says what Ligpit thinks it is, and six drawers run along the bottom. The person changes the underlined words if needed and presses Enter. The paper is stamped and goes into its drawer. When nothing is left: "Your desk is clear."

Protect four things: one large paper, an editable sentence, six drawers, and the clear desk. Every other screen uses fewer elements and the same parts. There is no rail, dashboard, table or form.

## 3. Look and shared parts

**Color.** All values come from `tokens.css`. Window behind everything, paper for surfaces, wood for drawer fronts, one pigment per shelf, terracotta accent for the one primary action, focus and selection. Never color a shelf any other way. Drawer fronts are honey wood with a brass pull, like the app icon (`--color-wood` and friends), darker in the dark theme. The grain is inline SVG: lines that follow the board, a different piece for each drawer, no knots. Kraft stays in the tokens for anything that is card. Shelf names are always written; color is never the only cue.

| Shelf | Key | Pigment light / dark |
| --- | --- | --- |
| Receipts | 1 | `#855814` / `#D09A4A` |
| Warranties | 2 | `#A4472F` / `#DC7C61` |
| Bills | 3 | `#2F5D73` / `#74A9C1` |
| IDs | 4 | `#6B4A6E` / `#B594B9` |
| Medical | 5 | `#3B6B54` / `#62A886` |
| Important | 6 | `#8A3A45` / `#D58590` |

**Theme** follows the system, with no switch in the app. `tokens.css` uses `prefers-color-scheme`; `data-theme` exists for tests only. `global.css` sets `color-scheme: light dark`. Document pages and ink stamps stay the same in both themes.

**Type.** IBM Plex Sans; IBM Plex Mono with tabular numbers for counts, filenames, paths, sizes, codes and keys. Loaded from `src/styles/fonts.css`. Body `--text-md`, secondary `--text-sm`, labels `--text-xs`, view titles `--text-xl` semibold, "Your desk is clear." `--text-display`, the sentence `--text-sentence` (25px) with line height `--leading-sentence`.

**Depth.** Paper is lifted off the desk: `--shadow-sheet` under the large paper (as a `drop-shadow` filter so torn edges cast a true shadow), `--shadow-low` under thumbnails, cards and drawer fronts, `--shadow-float` under dialogs, popovers and messages, `--shadow-inset-cabinet` at the top of the cabinet. Floating layers also get a 1px `--color-control-border` edge. No gradients, except on the brass drawer pull.

**Buttons.** Height `--control-height` (32), radius `--radius-md`. Primary: accent fill, `--color-on-accent`; one per view or dialog; "File it" is 44 high, 15px, radius 10. Secondary: paper with control-border. Text-only: no border, secondary ink, paper on hover. Disabled: secondary ink, 1px dashed control-border, `aria-disabled`, reason in visible text. Press: scale .97 over `--duration-press`. No red buttons.

**Fields.** Paper, 1px control-border, `--radius-sm`, height 32 (search 44), visible label above.

**Focus.** `outline: 2px solid var(--color-focus); outline-offset: 2px`; inset (-2px) inside scrolling lists; `--color-window` outline on the dark message slip. Never removed from a control. The window itself takes focus without a ring.

**Selection.** Selected pile or list row: paper fill, `--shadow-low`, 3px accent bar on the left, semibold name, `aria-selected`.

**Icons.** Original inline SVG, 16px, 1.5px stroke, `currentColor`, with a text label or `aria-label`.

**Strict content policy.** Nothing here needs the app's policy weakened. No inline scripts, style tags or `style=""` attributes in markup; dynamic position and size are set through the DOM (React `style` props are fine). The policy has no `img-src`, so no `<img>`, `data:` or `blob:` image URLs: draw page images on `<canvas>` from bytes received over IPC, and draw the QR code, signature and icons as inline SVG. To copy a page for the filing animation, redraw it onto a new canvas.

## 4. Window, keyboard and focus

Default 1200×780, minimum 960×640.

```
┌ top bar 52 ──────────────────────────────────────────────────────────────┐
│ Ligpit  Search ⌘K        Coming Up  Snap with phone P  Sound M  Open…  ⚙ │
├ pile 176 ┬──── stage (flexible) ────┬──── sentence 44%, max 500 ─────────┤
│ Waiting  │                          │                     [Coming Up]    │
│ thumbs   │       one large paper    │  This is a warranty for the …      │
│          │                          │  [File it ⏎]  Rotate  PDF tools    │
├──────────┴──────────────────────────┴────────────────────────────────────┤
│ ledge 44: the message slip, above the drawer it is about                 │
├ cabinet 150 ─────────────────────────────────────────────────────────────┤
│ [1 Receipts] [2 Warranties] [3 Bills] [4 IDs] [5 Medical] [6 Important]  │
└──────────────────────────────────────────────────────────────────────────┘
```

- Desk left padding 16. Sentence column padding right 40, left 16; content vertically centered, scrolls if it must, while the File it row stays visible below it.
- **Narrow** (window width 1080 or less): desk padding 12, pile 148, sentence column 46% with right padding 20, top bar shows icons only for Coming Up, Sound and Open Vault Folder (names kept in `aria-label`; "Snap with phone" keeps its text).
- **Short** (window height 700 or less): cabinet 124, ledge 40, drawers drop the last-filed line, the hint under File it shows only when a drawer must be chosen, and the Coming Up card drops its second line.
- Use container queries on the window, not viewport queries.

**Top bar.** "Ligpit" wordmark with a 7px accent square. "Search ⌘K" (Windows: "Search Ctrl K"), spacer, "Coming Up", "Snap with phone P", "Sound on M" / "Sound off M" (`aria-pressed` when off), "Open Vault Folder", Settings (icon). Dialogs and their scrim start below the bar, so Sound stays reachable; it is in each dialog's focus loop.

**Keys**

| Key | Where | Action |
| --- | --- | --- |
| Cmd/Ctrl+K | anywhere | Search (not over a PDF tool or Snap dialog) |
| Cmd/Ctrl+Z | outside text fields | Undo the last filing, move, rename, snooze or done |
| Enter | desk | File it. Without a drawer: open the drawer menu |
| 1 to 6 | desk, drawer menu, move menu | Choose that shelf |
| J, Down, Right / K, Up, Left | desk | Next / previous waiting paper |
| J, Down / K, Up | open drawer | Next / previous filed paper |
| Space | desk, drawer | Open or close the large preview |
| P | main window | Snap with phone |
| M | outside text fields | Sound on or off |
| Esc | layered | Close the top layer, leave a field, go back to the desk |

- Single-key shortcuts do nothing while typing in a field or editable word, or when Cmd, Ctrl or Alt is held.
- Enter or Space on a focused button or link activates only that control.
- **Held keys do nothing:** ignore `keydown` for Enter when `repeat` is true, everywhere.
- A mouse click on the pile, sentence buttons, drawers or message slip does not move focus, so Enter keeps meaning "File it".
- Tab order: top bar, pile (one stop), paper, Coming Up card, editable words in reading order, File it, Rotate, PDF tools, drawers 1 to 6. Lists and grids use roving `tabindex`.
- Menus: arrows move, Esc closes and returns focus to the button, Tab closes. Dialogs: focus trapped, labelled title, focus returns to the opener.
- The drawer menu opened for a paper with **no** drawer focuses the menu itself, no item, so a second Enter cannot file into the first drawer. Down goes to the first item.

**Announcements** (one polite live region): "Added 1 file to Inbox", "Filed {title} in {shelf}. Next: {sentence}" or "… Your desk is clear.", "Drawer: {shelf}", "Choose a drawer first, keys 1 to 6.", "Reading 12 of 50", "Turned a quarter. Your file is not rewritten.", "PDF ready", and each message slip.

## 5. First run

Desk-colored window with only the wordmark in the bar; no drawers, tour or account. One paper card, 520 wide, padding 32, `--shadow-sheet`, tilted -0.4°.

- "Where should Ligpit keep your files?"
- "Ligpit makes a plain folder here. Your files stay yours, and you can open them without Ligpit."
- Path box (mono, wraps): the full real path, default Documents/Ligpit Vault.
- "Choose another folder" (system picker; cancel keeps the value).
- "Ligpit will add Inbox and six folders: Receipts, Warranties, Bills, IDs, Medical, Important."
- Primary "Continue", focused. Creating: "Setting up…", disabled.

The card opens with the app icon beside the question, and under it "For receipts, bills, warranties, IDs and other papers."

**Synced folder** (iCloud Drive, Google Drive, OneDrive, Syncthing, Dropbox), boxed, ink text, no warning color: "This folder syncs with {service}. That works well. Ligpit keeps the words it reads from your files, plus your notes and dates, in a hidden .ligpit folder here as readable text, so those sync too."
**Folder has files:** the second line becomes "This folder already has files. Ligpit will leave them where they are, add any missing folders, and make them searchable." Button "Use this folder".
**Cannot write:** "Ligpit can't save to this folder. Choose another one." Continue disabled.

On Continue the six drawers rise into place (320ms, `--ease-out`, 40ms apart) under "Your desk is ready."

## 6. Adding files

**Drop.** While files are dragged over the window: window color at 88% with a 3px inset accent edge, and a 300×380 sheet tilted -2° saying "Drop to add to your desk" / "Your originals stay where they are." Fade `--duration-fast`. Esc or drag-out removes it. Dropping over an open dialog still imports. One arrival sound per drop or upload, not per file. New papers join the bottom of the pile; the paper on the desk never changes under the person.

**Not added** (one dismissible band under the top bar per drop):
- "{name} wasn't added. Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files."
- "{n} files weren't added. Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files." + "Show names"
- "Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo. Or save it as JPEG on your phone and add it again."
- "{name} couldn't be copied. Your original is unchanged. Check free space and try again." + "Try again"

## 7. Waiting pile

Heading "Waiting {n}". Each entry is a thumbnail of the top of the page plus its title, and at most one state line in expiry color: "Reading…", "Needs its password", "Couldn't read this page", "No text found", "Check the date", "Needs a drawer". No boxes, dots or badges.

| Waiting | Pile |
| --- | --- |
| 0 | the empty desk (section 10) |
| 1 | hidden; the paper is centered in the stage |
| 2 to 5 | large entries: thumbnail above, title below, centered. Thumbnail height `min(80, floor((deskHeight - 32) / n) - 54)`, width up to 128. If that height is under 52, use rows |
| 6 or more | rows, 66 high minimum: 46-wide thumbnail (36 narrow), title beside it, 2 lines (3 narrow). Scrolls |

- With more than 5: "See all {n}" below, and "{m} need a look" above when m > 0 (opens the grid filtered).
- **Needs a look** means: no drawer, doubtful field, no text, needs password or unreadable.
- **A page still being read:** a line sweeps down the large paper (not with reduced motion), and under it "Reading this page" or "Waiting for its turn" with the seconds counted after 3.
- **Batch** (2 or more still being read): under the heading, "Reading 14 of 50" and a 4px bar. One status line, no dialogs. Unread entries say "Reading…". Ready ones can be filed now.
- The selected entry is always scrolled into view.

**All waiting grid.** Replaces the desk above the cabinet. "Back to desk Esc", "Waiting", segmented "All {n}" / "Need a look {m}", reading count. Cells 136 minimum, thumbnail 104 high, title 2 lines, state or shelf. Arrows move in two dimensions; Enter or click puts that paper on the desk.

## 8. The paper and the sentence

**Paper.** Fit inside the stage less 28 wide and 22 high, keeping its shape, tilted -0.7°. It is a button, "Look closer at {title}". A new one settles in: fade and 14px drop, `--duration-base`.

**Sentence.** A short paragraph, then the note if any, then "Saved as {filename}" (11.5px mono, secondary, wraps anywhere) with an underlined link in secondary ink "Show the text" under it (section 13; also there while the paper is still being read), then "File it ⏎", "Rotate", "PDF tools", then one hint. Reserve room in the sentence layout for the amount and currency slots added in v0.2 (T40); v0.1 shows no amount fields and never asks for an amount.

**Messages.** Each is one whole message with named slots. Never build a sentence by joining fragments, and never put "a" or "an" before free text.

| Key | English |
| --- | --- |
| receipt | This is a receipt for the {item} from {store}, bought {date}. |
| receipt.noItem | This is a receipt from {store}, dated {date}. |
| warranty | This is a warranty for the {item} from {store}, bought {date}. |
| bill | This is a bill for {item} from {store}, sent {date}. |
| bill.noItem | This is a bill from {store}, sent {date}. |
| id | This is your {item} from {store}, issued {date}. |
| yours (Medical, Important) | This is your {item} from {store}, dated {date}. |
| unknown | Ligpit isn't sure what this is. Call it {name}, dated {date}. |
| noText | No words were found on this one. Call it {name}, dated {date}. |
| locked | This PDF needs its password, so Ligpit hasn't read it. Call it {name}, dated {date}. |
| unreadable | Ligpit couldn't read this page. Call it {name}, dated {date}. |
| reading | Still reading this one. The papers that are ready can be filed now. |
| date.doubt | Or is it {altDate}? |
| shelf | Put it in {shelf}. |
| remind.warranty | Remind me when cover ends on {remind}. |
| remind.bill | Remind me to pay by {remind}. |
| remind.id | Remind me before it runs out on {remind}. |
| remind.other | Remind me on {remind}. |
| filed (open drawer) | {name} is in {shelf}, dated {date}. |

Order: main message, date.doubt, shelf, reminder. Receipt and bill use `.noItem` when the item is empty. `reading` stands alone, with no buttons. Which message applies: unread, then noText, locked or unreadable, then the document type; an unrecognised type is `unknown`. The type comes from the suggestion, or from the chosen shelf when there is none.

**Missing values** show a placeholder in the same spot, regular weight, secondary ink, dashed underline:

| Slot | Placeholder |
| --- | --- |
| item | "which item?" (warranty), "what kind of ID?" (ID), "what is it?" (medical, important) |
| store | "who issued it?" (ID), "who from?" (others) |
| date | "add a date" (the filename then uses the file's own date) |
| name | "give it a name" |
| shelf | "which drawer?" |

A missing item, store or date never blocks filing. A missing drawer does: File it is disabled, the hint reads "Press 1 to 6 to choose a drawer.", and Enter opens the drawer menu with "Choose a drawer first: press 1 to 6." in semibold ink.

**Editable words.** Semibold with a 1.5px underline; editable in place (plain text only). Each is a textbox labelled "Item", "Store or issuer", "Date", "Reminder date" or "Name". Enter commits and returns focus to the window; it does not file. Esc restores the earlier value. Editing updates "Saved as" at once. The hint reads "Underlined words can be changed."

**Doubtful values** are flagged in place: 2px dashed expiry underline on expiry surface, plus one note. A date read two ways: "Check the underlined date. It could be read two ways." and the other reading, a button labelled "Use {date} instead", swaps them. Another field: "Check the underlined word. It was hard to read." Editing clears the flag. Flags never block filing.

**Other notes.** Locked: "This PDF needs its password. You can still file it." Unreadable: "Couldn't read this page. Try a clearer photo or enter the details by hand." + "Try reading again" (failure: "Still couldn't read it. Fill in what you can.").

**Drawer chip.** The shelf name on its pigment with `--color-on-pigment`; a button, "Drawer: Warranties. Change". It opens the drawer menu (1 to 6, pigment mark, name). The final period stays on the same line.

**Long names.** Size steps down: over 130 characters of sentence, 21px; over 185, 18px; also step down if it would scroll. At narrow or short size the base is 21 and long is 18. Editable words wrap anywhere. File it never leaves the window. Titles in lists wrap to 2 or 3 lines then ellipsis, with the full name in `title` and the accessible name. A 90-character filename was checked at both sizes.

**Screen readers.** The paragraph reads as normal prose; each editable word announces its label, value and "please check" when doubtful. The pile is a listbox, drawers a group labelled "Drawers", each drawer "Open Bills, 19 papers" plus ". This paper goes here" for the chosen one.

**Translation.** Put the table above in one message file, with ICU-style named slots, so a language can reorder words. Add variants by key (as with `.noItem`), never by joining strings; gender and plurals use ICU select and plural. Slot values (names, dates) are not translated; dates are formatted by locale. The sentence must wrap at any length; test with text 40% longer. v1 ships English.

## 9. Filing

**Drawers.** Six honey wood fronts in a wooden cabinet: one paper label with a 5px pigment edge, holding the shelf name, mono count and the title of the last paper filed (2 lines); under it a brass pull between the key number and the verb, each on its own paper tab. No words sit on the wood. A drawer **click always opens it**. It never chooses the shelf for the waiting paper.

- The chosen shelf's drawer is pulled down 8px with two paper edges showing, its label outlined in accent, verb "Goes here".
- Hover (pointer only): lifts 3px and shows "Open".
- Shelf is chosen with keys 1 to 6 or the chip in the sentence.

**On Enter.** State changes first, instantly: the next paper, pile, counts and sentence are ready before any animation. Next is the following ready paper, else the previous ready one. Then, on a copy of the filed paper drawn on top:

| Step | Time | Motion |
| --- | --- | --- |
| Stamp lands | 0 to 90ms | stamp falls from 1.7, fading in, `cubic-bezier(.3,.7,.4,1)`; paper dips 6px and to .982 |
| Hold | 90 to 160ms | stamp springs from .94 to 1; paper settles back |
| Into the drawer | 160 to 460ms | `--ease-drop`: straightens and shrinks to at most 30% until its foot rests on the drawer's mouth (68% of this step), then slides in, cut off exactly at that line on every frame |
| Drawer answers | 260ms after | front dips to 13px and back |

The **stamp** is the shelf name in capitals over "filed {d MMM yyyy}", 4px double border in the shelf's stamp pigment, on 78% sheet color, turned -11°, on an empty part of the page. **The stamp is only animation. It is never drawn into, saved to or printed from the file, and no file bytes change because of it.** There is no stamp preview on the paper beforehand.

Rapid Enter: each press files the next paper at once; copies may overlap in flight. A paper still being read is never filed. Nothing is filed twice. Undo removes any copy in flight immediately.

**Message slip.** Dark slip in the ledge, centered over the target drawer and kept inside the window, with a small pointer: "Filed in Warranties." + "Undo ⌘Z". One at a time (a new one replaces it), 8s, pauses while hovered or focused, never takes focus, never covers the sentence or drawers. Other texts: "Put back on your desk.", "Moved to {shelf}.", "Moved back.", "Renamed.", "Name put back.", "Put back as {name}, because the old name was taken.", "Couldn't undo. The file has since moved or changed, so it stays where it is." (20s).

**Could not move:** nothing animates; the paper stays; "This file couldn't be moved. It's still in Inbox. Check that the folder is available, then try again."

The filed sound starts with the stamp (section 19).

## 10. Empty desks

**Clear desk** (after filing the last one): up to five of the papers filed this session fanned at small size, tilted, each with its shelf chip; "Your desk is clear."; "{n} papers are exactly where you'd look for them." (1: "1 paper is exactly where you'd look for it."). The Coming Up card sits top right if due. Undo brings the paper back.
**First empty desk** (nothing filed this session): "Your desk is ready." / "Drop a receipt, bill or ID anywhere in this window." / "Ligpit reads it and says what it thinks it is. You check, then press Enter to file it." / "Choose files", under three blank papers, one stamped. "Snap with phone P" joins it when that exists.

## 11. Open drawer

Clicking a drawer (or Enter on it) replaces the desk; the cabinet stays, that drawer pulled out with its label filled in pigment. Head: "Back to desk Esc", shelf name, "{n} papers", "Show in Finder" / "Show in Explorer".

- **List** (250 wide, 200 narrow): year headings, newest first; rows with thumbnail, title (2 lines), mono date, "Remind {date}" in expiry color.
- **Paper:** centered; click or Space for the large preview.
- **Sentence:** `filed` message with editable name and date and the chip as the move button, then "Remind me on {date}." if set; under it the mono path "Warranties/2026/{filename}".
- **Actions:** "Open in system app", "Show in Finder/Explorer", "Move", "Rename", "Show the text" (section 13), "Add reminder" / "Edit reminder", "Rotate", "PDF tools".
- **Move:** the drawer menu; 1 to 6 work. **Rename:** selects the name in place; Enter or leaving saves, Esc restores. Both offer Undo.
- The waiting paper and its chosen shelf are untouched; "Back to desk" or Esc returns to it.

**Empty:** "Nothing in {Shelf} yet." / "File a paper here and it will be waiting for you."
**File gone:** in place of the paper, "This file isn't here any more." / "It may have been moved or renamed." + "Show in Finder/Explorer" (last folder); no sentence or actions.

## 12. Search

Dialog 640 wide, 28 below the top bar, over the scrim. Field 44 high, "Search names and words", focused; the last query is kept and selected. Runs 120ms after typing stops; up to 30 results.

- Groups "Names" and "Words inside". A name result must contain the query in its name ("water" lists only names with "water"). Row: thumbnail, title, mono "Bills / 2026 · 3 Dec 2026" or "On your desk", and for text hits a one-line snippet. Matches semibold with a 2px accent underline. Snippets are rendered as text, never HTML.
- Up and Down move while the field keeps focus (`aria-activedescendant`); Enter opens that paper in its drawer (or on the desk) with the large preview.
- Empty query: "Recent" and, if something is due, "Coming up".
- "No files match “{query}”. Try fewer words, or part of a name."
- "Still indexing your files. Results may be incomplete." A note band 12px below the field and 12px above the results; it never touches the field.
- "Search isn't ready. Rebuild the index in Settings." + "Open Settings"

## 13. Large preview, rotate, locked and unreadable

**Preview:** fills the window below the top bar with 16 padding; title, page on desk color, "Previous page", "Page 1 of 4", "Next page", "Show the text", "Rotate", "Close Esc". Arrows change page; Esc closes, and so does Space unless a button has focus.
**Show the text:** the words Ligpit read, so they can be selected and copied. It is one surface, a panel on the right of the large preview (320 wide, 280 narrow), and the page stays visible beside it.
- Opened from the desk (the link under "Saved as") or from an open drawer (the action after "Rename"), it opens the preview with the panel showing and focus in the text. In the preview the footer button toggles "Show the text" / "Hide the text" (`aria-expanded`). Esc closes the preview and returns focus to where it was opened.
- Head "Text" and "Copy all". The text is mono, selectable, keeps its lines, wraps and scrolls; it is focusable and is inserted as text, never HTML.
- "Copy all" writes the whole text to the clipboard on click and says "Text copied." If the clipboard refuses, it selects everything and says "Selected. Press ⌘C to copy." (Windows: "Ctrl C").
- In place of the text, with no "Copy all": "Still reading this one. The text will show here when it’s ready." / "This PDF needs its password, so Ligpit hasn’t read its text." / "No words were found on this one." / "Ligpit couldn’t read this page." with "Try reading again".
- No new keyboard shortcut. The text comes from `get_preview_text`.

**Rotate:** turns the view 90° clockwise over `--duration-base`; the file is not rewritten and text is read again. Failure: "Couldn't rotate the view. Your file is unchanged." + "Dismiss".
**Password PDF:** drawn as a page with a lock and "Locked PDF"; preview says "This PDF needs its password." / "Open it in your PDF app to view it. Ligpit can still file it." No password field.
**No text** and **unreadable** pages show the image as it is, with the messages in section 8.

## 14. Recovery and missing folder

**Recovery**, a dismissible band under the top bar: "Ligpit closed partway through a move. Your files are safe." + "Show details" (names and where each is now). "Ligpit couldn't tell which file a note belongs to, so it left both as they are."
**Folder missing** (drive unplugged or renamed): the first-run card style: "Ligpit can't find your folder.", the path, "If it is on a drive, plug the drive in and try again.", "Try again", "Choose folder". No drawers.
**Unexpected fault:** "Something stopped Ligpit from finishing that. Your files are unchanged. Try again, or restart Ligpit." Say "unchanged" only when the backend confirms it; otherwise "Check the file in your folder."

## 15. Coming Up

**On the desk:** a torn-off calendar page at the top of the sentence column: month and day in expiry color, "{title}", "Due in 7 days, and 1 more coming up" ("Due today", "Was due 2 Dec"). It shows the most urgent item and opens the list. **When nothing is overdue or due within 30 days it is not rendered at all.** No pop-up, sound or badge.

**List** (card or top bar; works even when empty): "Back to desk Esc", "Coming Up", rows with a date leaf, title, shelf mark and note, "Due 29 Dec" / "Was due 19 Dec", "View", "Snooze", "Done". Overdue first, then by date.
- Snooze: "Tomorrow", "In 3 days", "In 1 week", "Pick a date". Message "Snoozed: in 3 days." with Undo.
- Done: "Marked done." with Undo.
- "Nothing due in the next 30 days." / "Reminders you add to papers show up here."
- "Desktop notifications are off for Ligpit. Reminders still show here. You can turn them on in your system settings."

**Reminder editor** (popover 280): "Remind me on", "Note (optional)", "Save", "Remove reminder". Messages "Reminder set for {date}." / "Reminder removed." Ask for notification permission only when the first reminder is saved. Notification: "Coming up in Ligpit" / "{name} is due today."

## 16. Snap with phone

**Dialog** (560 wide). The server runs only while it is open. Left: "Scan the QR to pair — no code needed" and a 200px QR, black on white in both themes. Right: "Or type the address and enter this code", mono address with "Copy", code `481 906` at `--text-xl`, "Network address" select. Then "Use this on your home Wi-Fi. Uploads are not encrypted, so someone on the same network could read them."; "Phone can't connect?" ("Check that the phone and computer are on the same Wi-Fi. On a Mac, allow Ligpit under Local Network and in the firewall. On Windows, allow Ligpit on private networks. You can also send the photo with AirDrop, a USB cable or Nearby Share."); "Received" with thumbnails and names, or "Waiting for your phone…". "Done" or Esc stops the server.
- "Ligpit can't find a home network. Connect to Wi-Fi and try again, or send the photo with AirDrop, a USB cable or Nearby Share." + "Try again"
- "This pairing code has expired." + "Make a new code"

**Phone page** (`phone.html`, designed at 440×956): title "Add to Ligpit", one large sheet holding a drawing and the message, 56-high full-width actions at the bottom within thumb reach, the network note under them, and safe-area padding on all four sides. System fonts, because the snap server serves none. Camera through `<input type="file" accept="image/*" capture="environment">` only; no live camera.

| State | Drawing | Words | Action |
| --- | --- | --- | --- |
| Ready | a paper flat on a table, all four corners inside the camera frame | "Lay the paper flat in good light, then take one photo." / "Keep all four corners in view." | "Take a photo" |
| Code entry | the computer showing six digits | "Enter the six-digit code shown on your computer." + numeric field, placeholder "000 000" | "Connect" |
| Wrong code | the same, marked | "That code doesn't match. Check the screen on your computer and try again." | "Connect" |
| Sending | a paper on its way to the computer | "Sending…" + bar / "Keep this page open." | none |
| Sent | a paper in a drawer, with a tick | "Sent. You can take another." / "It is on your desk on the computer." | "Take another" |
| Did not send | the broken link between phone and computer | "That didn't send. Check the Wi-Fi and try again." | "Try again", "Take a new photo" |
| Too large | a paper spilling out of the frame | "That photo is too large. Try one under 20 MB." | "Take a photo" |
| Expired | the code with a clock | "This link has expired. Scan the code on your computer again." | none |

The drawings are original inline SVG coloured by tokens, each with an `aria-label`; the preview's `phone.js` holds them. No image files and no `style` attributes.

## 17. PDF tools

"PDF tools" opens a menu: Compress, Merge, Clean scan, Sign, Redact. Photos get Merge and Clean scan only. Locked PDFs: all disabled, "Not available while the PDF is locked." Each tool is a dialog up to 880×640: page on desk color, 280 control column (260 short), "Cancel" and one primary. Cancel and Esc never change a file. Working: "Working…" with page progress, Cancel enabled. Failure: "That didn't work, and your file is unchanged. Try again."

**Compress**, "Make this PDF smaller". "Under 2 MB", "Under 5 MB", "Balanced" (default, focused). Mono "Before 6.8 MB" / "6,812,443 bytes" / "After 1.9 MB" / "1,904,210 bytes"; "4.9 MB smaller" in sage. "Couldn't get under 2 MB. The smallest is 2.4 MB. Text was kept readable." "This PDF is already as small as Ligpit can make it." (primary disabled). "Save smaller PDF". Then "Saved. 4.9 MB smaller." + Undo, with the PDF sound.

**Merge**, "Merge into one PDF". Current file first; "Add files" (PDFs and photos). Numbered page thumbnails with source names. Drag, or Option/Alt with arrows; arrows alone move focus; Delete removes; "Move earlier", "Move later", "Remove". "Makes a new file in Inbox. The originals stay as they are." "Merge {n} pages" (under 2: "Add another file to merge."). Then "Merged into {name} in Inbox.", with the PDF sound.

**Clean scan**, "Clean up this scan". Before and after with a divider ("Compare" slider), "Straighten" (-8° to 8°), "Trim edges", "Lift shadows".
- PDF: "The cleaned copy replaces this file. You can undo for 7 days." "Save cleaned scan"; "Saved the cleaned scan." + Undo.
- Photo: "Makes a new PDF. Your photo is kept." "Make PDF"; "Made a new PDF. Your photo is kept."

**Sign**, "Sign". Boxed: "This adds a visual signature only. It is not a certified digital signature." No signature: "Draw" (pad, "Clear") or "Type" ("Your name", the keyboard route), "Save signature", "Saved on this computer only, never in your folder." Saved: "Your saved signature", "Place on this page", "Delete signature" ("Delete your saved signature? You can draw a new one any time." / "Delete" / "Keep"). Placed: drag; arrows move 1% of the page, Shift 4%, + and - resize, Delete removes. "Save signed PDF" is disabled until placed. "Signed." + Undo.

**True Redact**, "Black out private details". Always visible, boxed and semibold: "Saves a new file. The original stays in place and still contains the information." Drag to draw boxes, or "Add box"; arrows move, Shift+arrows resize, Delete removes. "Boxes" list ("Page 1 · box 1"), "Draw at least one box.", "The new file will be a picture of each page, so its text can't be selected." "Review" shows "This is how the new file will look. 1 box on 1 page.", "Back to boxes", "Save redacted copy". Result dialog "Saved a new file": "Saved as {name}_redacted.pdf." / boxed "The original still contains the information." / "Both files are in your folder. Share the new one." / "Show new file", "Done". No undo, no replace, no sound.

## 18. Settings and About

**Settings** (560, scrolls; changes apply at once; "About Ligpit", "Done"): Sound ("Play sounds": "Three short sounds: a file arrives, a file is filed, a PDF is ready."); Text reading ("Language": "Automatic" and engine languages; "Windows has no text-reading language installed. Add one in Windows language settings, or name files by hand."); Search index ("Rebuild index", "Your files are not touched.", "Rebuilding… 120 of 340", "Index rebuilt.", "The index couldn't be rebuilt. Your files are fine. Try again."); Signature ("Saved on this computer only." with "Replace", "Delete signature", or "No signature saved."); Startup ("Start when I log in", off: "Ligpit starts hidden and stays offline so reminders can reach you. Turn this off here any time."; "Your computer didn't allow that change."); Your folder (path, "Open Vault Folder", "A hidden .ligpit folder here holds readable text from your files, plus notes and dates. It syncs if this folder syncs.").

**About:** "Ligpit" large with "League Peat". "Ligpit is a Tagalog word for clearing things away and putting them back where they belong. It is what you do with the table after a meal, and what this app does with your papers." A disabled "Hear it said" with "A one-second recording will go here." (hide both if no recording ships). "Free and open source, under GPL-3.0-or-later. Works offline." Version. "Third-party notices".

**Support, always shown in About** (owner's words, approved 2026-12-22; do not reword):

> **Salamat for using Ligpit.**
> I make this on my own in the Philippines, where the cost of living keeps going up and some months are hard. Ligpit is free, and it will stay free.
> If it has made your life a little easier, any support means more to me than I can say. If you can't, that's okay. I'm glad it helped.

Directly under it: "Support Ligpit", which opens the support page in the system browser, and the address written out as text that can be copied, so it is still useful offline. It can be reached in two clicks from anywhere: Settings, then About. The address is `https://github.com/sponsors/daydreamingprince`. GitHub Sponsors is the only way to give for now, because it works for people in many countries. Nothing is locked, and nothing changes for people who give or do not.

## 19. Gratitude card and sounds

**Card:** bottom right above the drawers, 300 wide, shows once after 15 files filed, 25 MB saved by compression, or the first reminder marked Done. Waits for a clear desk; never on first run, over a dialog or during reading. Takes no focus.
"Salamat for using Ligpit." / "It's free, and it will stay free. If it has made your life a little easier, you can support the person who makes it." / "How to support" (opens About at the support message), "Close". Either one, or Esc inside it, dismisses it for good.

**Sounds:** exactly three, generated with Web Audio; no audio files. Nothing else makes a sound. Sound off silences all.

"tone" is a sine oscillator gliding exponentially between two frequencies, gain rising to the peak in 6ms then falling exponentially. "noise" is white noise with a half-sine envelope through a band-pass filter. Times are from the trigger plus 5ms.

| Sound | When | Parts (start, length, frequency, peak gain) |
| --- | --- | --- |
| Arrive | a drop or phone upload lands | noise 0ms, 50ms, 2600Hz Q1.2, .12; tone 0ms, 70ms, 520 to 380Hz, .05 |
| Filed | File it succeeds | tone 70ms, 110ms, 230 to 80Hz, .28; noise 70ms, 40ms, 900Hz Q1.5, .18; noise 200ms, 170ms, 1600Hz Q0.8, .09; tone 380ms, 120ms, 140 to 75Hz, .16 |
| PDF done | Compress or Merge confirmed and finished | tone 0ms, 160ms, 392Hz, .08; tone 110ms, 260ms, 587Hz, .08 |

## 20. Motion

| Moment | Motion |
| --- | --- |
| Filing | section 9 |
| New paper on the desk | 14px settle and fade, `--duration-base` |
| Drawer chosen, opened, hover | 3 to 8px move, `--duration-base` |
| Dialog, drop sheet | fade, `--duration-fast` |
| Message slip | 6px rise and fade, `--duration-fast` |
| Rotate, progress bar, switch | `--duration-base` / `--duration-fast` |
| Drawers after first run | rise 320ms, 40ms apart |

Easing `--ease-out` unless said. No loops, spinners, parallax or confetti. **Reduced motion:** no animations or transitions, no flying copy and no stamp; state changes at once, and the message slip, sound and drawer highlight carry the confirmation.

## 21. Contrast record

WCAG 2.2 relative luminance, sRGB, computed 2026-12-22. Every text pair found on every preview screen in both themes was checked; all pass 4.5:1.

| Text on surface | Light | Dark |
| --- | --- | --- |
| ink on window / paper / desk | 15.31 / 16.42 / 13.77 | 15.34 / 14.10 / 16.00 |
| secondary on window / paper | 5.10 / 5.47 | 5.46 / 5.02 |
| expiry on window / paper / expiry surface | 4.75 / 5.10 / 4.61 | 5.50 / 5.05 / 5.05 |
| sage on paper | 5.95 | 5.03 |
| kraft ink on kraft / pressed kraft | 7.02 / 5.94 | 9.79 / 8.12 |
| on-accent on accent | 5.11 | 5.14 |
| slip (window on ink) | 15.31 | 15.34 |
| on-pigment on each pigment (1 to 6) | 5.97, 5.77, 6.92, 7.18, 5.95, 7.33 | 7.24, 6.11, 7.05, 6.80, 6.43, 6.53 |
| stamp pigments on sheet (1 to 6) | 6.07, 5.87, 7.04, 7.30, 6.05, 7.45 | same |

| Non-text (3:1) | Light | Dark |
| --- | --- | --- |
| focus / accent on window, paper, desk | 4.77, 5.11, 4.29 | 5.14, 4.73, 5.36 |
| focus / accent on kraft, pressed kraft | 3.71, 3.14 | 4.22, 3.50 |
| control border on window, paper, desk, kraft, pressed | 5.10, 5.47, 4.59, 3.97, 3.36 | 5.46, 5.02, 5.69, 4.48, 3.71 |
| lowest pigment mark on paper, kraft | 5.77, 4.19 | 5.62, 5.02 |
| redaction fill on sheet | 20.66 | 20.66 |

Drawers: every word is on paper, so no letter has grain under it (ink 16.42 / 14.10, secondary 5.47 / 5.02, light / dark). The focus ring on the cabinet is sheet white. Kraft pairs above no longer apply to the drawers.

Accent text is not used on desk (4.29). Hairlines are decorative only.

## 22. Changes from the earlier spec

1. The left rail is gone. Drawers replace it; Coming Up and Open Vault Folder moved to the top bar.
2. The inbox list is now the waiting pile and grid; the suggestion card is now the sentence.
3. A drawer click opens it. The shelf is chosen with 1 to 6 or the chip.
4. There is no "Later" action; choose another paper in the pile.
5. Messages sit in the ledge above the drawer, not bottom center.
6. PDF tools are a menu beside Rotate, not a grid in a side pane. The side pane for OCR status, path and text is gone: status shows in place, the path under a filed paper, and "Show the text" opens the text beside the large preview.
7. Cmd/Ctrl+Z added.
8. Rename edits in place; Move is a menu; neither opens a card.
9. Search, grid, drawer and Coming Up replace the desk rather than adding panes.
10. The Coming Up strip is now a calendar card.
11. Copy changes: "Drop to add to your desk", "Your desk is ready.", "Your desk is clear.", "Put it in {shelf}", "which drawer?".
12. The gratitude card waits for a clear desk.
13. Clean scan on a photo makes a new PDF and keeps the photo.

## 23. Plan changes

Applied to `docs/plans/v1-tasks.md` and `docs/plans/v1-architecture.md` on 2026-12-22 for U0, T7 to T10, T14, T15, T17 to T22, T28, T30, T31, T33 and T36. Task names, order, dependencies and safety requirements are unchanged.

The owner's decisions of 2026-12-22: a drawer click opens and never files; the Tagalog note is used exactly as written in section 18; Show the text is added; the gratitude card waits for a clear desk; v1 has no dragging onto drawers.

## 24. Not shown in the preview

Built from the text above: "Setting up…", "Working…", copy and HEIC errors, "Search isn't ready", rebuild and startup failures, the missing text-reading language, OS notifications, and translated text.

## 25. QR codes

The layout, visual design and final copy of the QR view are **to be designed and approved by the owner** before implementation. The rules below fix behavior only.

The QR view is a separate place, not a seventh drawer: the six drawers, their keys and the desk stay exactly as specified above. It shows only pictures that are mainly a QR code and have been filed under `Vault/QR Codes/<Kind>/`. A receipt, bill or ID that merely contains a QR code stays in its own drawer and is opened from there; it is not moved to the QR view.

**List and search.** Codes are grouped by kind: Payment, Wi-Fi, Link, Contact, Ticket or pass, Event, Sign-in code and Other. Each row shows the person label, app label when known, kind, masked details and any marks. Search filters by person, app or kind. Lists, search results, accessible names, logs and notifications use only the stored safe fields (kind, label, masked details), never a sign-in secret, Wi-Fi password or full payment account string. When a code is unsure it starts in Other and the person can choose the right kind from these eight; the person can type a name (for example "Ate Joy") and an app label (for example GCash), and the suggested file name is built like `Ate-Joy_GCash_QR.png`.

**Open.** Opening one shows the original image or PDF page large and bright on a plain background, ready to scan; the source file is never redrawn or changed. When a page holds several codes, the view shows the original page and which code was selected. Details are read again from the original image in memory each time it is opened. For a Link, show the full address before any explicit Open link action; Ligpit never opens a link by itself. There is no Pay action and no Connect to Wi-Fi action. For a sign-in code, Wi-Fi code or payment code, show only kind, labels and masked details as text; never display or copy the secret or full payment account string, and keep the original image as the thing to scan.

**Marks.** Label codes that look single-use, carry an expiry, or have a fixed amount. These are visible marks on the row and in the open view, not guarantees. An EMVCo payment code with tag `54` has a fixed amount, dynamic point of initiation `12` looks single-use, and a payload with an explicit expiry date or time is marked with it.

**Editing and files.** Kind, person label and app label can be edited; saving moves or renames the file safely under `Vault/QR Codes/<Kind>/` with no overwrite and updates the search index. Opening, scanning or searching never pays, never connects to Wi-Fi, never opens a link and never uses the network. Every control is keyboard reachable with a visible focus indicator; Esc closes the open code and returns focus to its row. The rest of the keyboard map and focus order for this view are part of the look to be approved by the owner.

## 26. Amounts, currency and the Money page

**Amount and currency in the filing sentence (v0.2).** The sentence shows the amount, currency and direction (money out, money in or not a payment) as editable values when Ligpit reads them, using the existing sentence rules: whole messages, underlined editable values, placeholders for missing values, no pop-up and no blocking. A missing or doubtful amount stays empty or marked; filing is never blocked by it. A guess for `$` or a missing currency is shown as a guess. When `$` is ambiguous, the sentence asks for the currency in place; a batch does not ask once per paper and uses the marked shop/usual guess, and the person can fix any sentence on the desk. An amount read as `590.5` for a two-decimal currency shows as 590.50 with a check mark. The exact copy and visual detail follow the approved desk tokens and design guide.

**Money page (v0.4).** The layout, visual design and final copy of the Money page are **to be designed and approved by the owner** before implementation. The rules below fix behavior only.

**Direction chosen by the owner on 2026-12-22: the month as one long till receipt on the desk.** Types and shops are its lines; choosing a line brings out the papers behind it. The year is twelve receipts side by side, where a longer receipt means more spent. Bills due sit beside it as calendar pages, subscriptions as a stack of membership cards with their yearly cost and price changes, and one key hides every amount. The last line of each receipt is "Ligpit 0.00", with a small link to the support message in About.

- It covers filed papers only and says so on the page. The default view is "Spending"; "Money in" is optional. Do not call it cash flow unless both are present.
- It shows spending by month, by shop and by drawer or type; bills due soon and their total; subscriptions with their yearly total and price changes. Every number opens the papers it came from.
- One total per currency, never added together across currencies. A person may type an exchange rate; show the rate and its date next to any converted total. No online rates, no bank connections, no advice, no budgets or limits.
- A bill, its payment screenshot and its receipt are one payment: possible doubles are shown until the person confirms a link; confirming counts once and undo restores the separate papers. Show the possible double clearly before confirmation.
- Charts must be readable without color (pattern, label or value, never color alone) and each chart has a table view with the same numbers. A paper with no date is listed as undated and is not guessed into a month.
- CSV export writes UTF-8 with a header row and RFC 4180 quoting; cells that start, after trimming leading spaces, with `=`, `+`, `-`, `@`, tab or carriage return are guarded so spreadsheets do not run them as formulas.
- The page's keyboard map, entry point and empty state are part of the look to be approved by the owner.
