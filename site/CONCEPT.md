# The landing page: the page is the desk

The page opens with a short 3D film. Below it, scrolling tidies a desk, and the page ends with nothing left out.

## The opening film

A storm of paper in warm evening light, and you put it away. A corner of a room drawn entirely in code: desk, six-drawer cabinet, window and blind, lamp, mug, rubber stamp, and loose papers painted from the page's own made-up ones.

- **One truth.** Every sheet is in the air, held up to be stamped, on its way to its drawer, in its drawer, or on its way out again. Scrolling and clicking move the same sheets along, and every sheet can be clicked.
- **Click, tap, Enter or "File a paper"** holds that sheet up where it is, the stamp marks it, and it goes to its drawer. Two can wait for the stamp; after that a sheet fans out to a free place, takes its mark and goes. The ink has a bare spot kept for it on each kind of paper, and the ink carries the drawer's name in that drawer's colour. "File the rest" sends everything, and "Take them out again" undoes it.
- **Scroll** gathers the storm, stamps the warranty up close, then fills the drawers, in about two screens. Filed sheets stay filed when the page is scrolled back.
- **A drawer opens only for a sheet** on its way to it, stays while more are coming, and shuts after the last.
- **The finished room never holds the page.** When the last sheet lands the track below is cut at once, and the rest goes when scrolling stops, with the scroll position moved by the same amount, so nothing on screen moves. Scrolling past an unfinished opening, or reloading beyond it, finds it finished.
- **Words and drawers never overlap.** The camera tips up, or stands back in a short window, to keep the cabinet clear of the text and the buttons.
- **The pointer or a finger** stirs the air.
- **Day** is low sun through the blind. **Night** is the same desk under one lamp.
- **Without the film** (reduced motion, no WebGL, a lost context, a script that never arrives): a still of the room, then the desk described below. Without JavaScript the page is unchanged.

### How it should feel

| Beat | Scroll, in screens | Feeling |
|---|---|---|
| Storm | 0 to .3 | too much |
| The stamp | .3 to .6 | certainty |
| Putting away | .4 to 1.6 | release |
| Stillness | 1.6 to 2 | quiet |

The one moment is the stamp. The words take three turns, one line at a time: "Put your papers away." then "Each paper goes to its drawer." then "All put away."

### Rules the film keeps

Words are plain and say what happens. Nothing on screen is there only as decoration: no floating motes, light shafts or glows. No sheet goes into anything solid: each is treated as a ball of its own reach, eased only toward the eye or upward, and enters a drawer through its open top. No sheet crosses the words. The stamp stays out of the desk and cabinet and rests on its pad. Every sheet ends in the drawer of its own colour. A button that shows does something, its label is true, and no more than two show at once.

Code is in `public/js/film/`: `main.js` (the sheets' states, camera and input), `room.js`, `paper.js`, `light.js` (one lighting model for every surface), `art.js` (textures), `solids.js` (where paper may be), `sound.js`, `boot.js` (chooses film or still before the page is drawn). `window.__film` steps it by hand for testing. three.js is copied unmodified into `public/vendor/three/`; its version and file hashes are noted there.

The stills in `public/img/` are frames of the film at the gathered spiral, without the words. Render them again if the room changes.

The sections below the opening are the earlier page, kept until the film continues into them.

The next section slides over the finished room as a sheet of paper.

### The page is the room

One scene and one camera path; each section is a stop on it, with its words as real HTML on paper of the same stock as the rest. The paper takes the colour of the hour and throws its shadow where the light says, never so dark that the ink drops under 4.5:1. At night the cards stand in one column (on a phone, at the foot of the screen) so the cabinet under the lamp stays in view, and the last words lie on a sheet on the desk. Without the film each stop is a still of the room with the same cards on it (`public/img/stop-*`, captured from the film; take them again when a stop changes).

| Stop | What the camera sees | What the visitor can do |
|---|---|---|
| 1. The storm and the cabinet | the opening as it is | stamp and file |
| 2. Under the lamp | the desk at the left, one receipt flat in the lamp's light, the words it read underlined on the paper | change the item, store, date and drawer; the file name follows |
| 3. The open drawer | one drawer pulled out, a folder for each year standing in it | open a drawer, leaf through years |
| 4. Looking a paper up | the drawers shut, one sheet rises out of the one that holds it | type a search; the matching word is marked on the page |
| 5. The calendar | a tear-off calendar on the wall | mark a reminder done, or undo it |
| 6. Night | the desk cleared, the lamp alone | follow, support, the plain facts of what is built |

Keeping it fast: one WebGL canvas for the whole page; only the stop in view is animated, and the picture is not redrawn when nothing moves; things a stop needs are built one screen before it arrives, in idle time; shadows are recast only when paper moves; on phones and slow computers, fewer pixels first, then no lens blur, then a still of each stop. The text, forms and links stay ordinary HTML, so they read and work with the picture off.

## The sections

1. **The mess.** "Put your papers away." Four made-up papers above six drawers. Enter, click or tap: stamp, drop, drawer. Undo works. It finishes with "All four, put away."
2. **Check what it read.** A receipt whose date could be read two ways. Change the item or the store, swap the date, pick a drawer: the file name follows, and the place each word was read from lights up on the paper.
3. **Ordinary folders.** A column of drawers that is also the real folder tree: Ligpit Vault, Inbox, six shelves, a folder per year. One drawer open at a time. The receipt from section 2 moves with the drawer chosen there.
4. **Search by name or words.** A search over the words drawn on the made-up papers, with a marker on the page itself. Then the calendar page: mark a reminder done, or undo it.
5. **Ligpit does not upload your papers.** A still section. Says where the read text is kept, and that it syncs if the folder does.
6. **What is built so far.** The README table on one straight sheet, with GitHub and the museum.
A short support note with one plain link to GitHub Sponsors sits before the end.
7. **The end.** "Your desk is clear." over six closed drawers, then the footer.

## The thread

Loose scraps lie across the top of each section: five askew, then three, two squared up, one straight, none. Nothing announces it and nothing moves on scroll.

"Your desk is clear" is kept for the very end, so the first finish does not spend it.

## The one moment to remember

The stamp landing and the papers going into drawers of their own colour.

## On a phone

The drawers sit right under the paper, in two rows of three, so the drop is seen without scrolling. A note on the paper says "Tap the paper to file it" until the first one is filed. In section 2 the sentence comes before the paper. Sections stack; only the opening is pinned while it plays.

## What the references taught

- **tryalcove.com:** a short, very large headline and one obvious button leave room for the product itself.
- **tryklack.com:** one sensation is enough to sell a small tool; let the visitor cause it, and keep sound theirs to switch on.
- **trycanape.com:** show one real state of the product at a time, with generous space between ideas.
- **scrolltide.co:** what to leave alone. Banners, counters and glow compete with the thing you came to see.
- **scroll-craft and the design skills:** one peak per page, a different device in each section, and a separate composition for the phone.

## The changelog page

`/changelog/` and its feed are written from `CHANGELOG.md` by `node site/changelog.mjs`, using the same reader as the app (`scripts/changelog.mjs`), and committed like any other page. Run it whenever the changelog changes; `--check` says whether the committed files are current, and a badly formed entry stops it with the line number.

## The Get Ligpit page

`/get/` takes a person from the website to the first filed paper. It is a plain page with no 3D: paper slips on the desk, two honey-wood drawer fronts to pick Mac or Windows, and a drawing of each thing the person will see, made in HTML, CSS and SVG (never Apple's or Microsoft's artwork). `js/get.js` shows the reader's own system first from what the browser says about itself and sends nothing anywhere; without it, or on a phone, both systems are on the page. The words follow `docs/install.md`; change both together and keep every caution.

**One switch.** The `<html>` tag of `public/get/index.html` carries `data-release`:

- `soon` (before a release): no download button, and the page says there is nothing to download yet.
- `out` (now): 0.1.0 is published, with a button for each system.

To flip it when the release is published:

1. Change `data-release="soon"` to `data-release="out"`.
2. Replace both `SIZE NOT FILLED` with the real sizes of the `.dmg` and the `-setup.exe`.
3. Open each download link and `SHA256SUMS.txt` and check they download. The links expect the tag `v0.1.0` and the file names in `docs/install.md`.
4. On the landing page, the line saying there is nothing to download yet is no longer true: change it.
5. Run `node --test site/check-get.mjs`. It fails if a size is still unfilled.

## Running it

`node site/serve.mjs` serves `site/public` with the `_headers` rules at http://localhost:8788/. Cloudflare Pages can publish `site/public` as it is, with no build step.

The link preview image, `site/public/preview.jpg`, is a screenshot of the first screen at 1200x630, without the small controls. Retake it if that screen changes.

## Pace

The page is read one stop at a time. One wheel click, one trackpad swipe with all of its momentum, one swipe
of a finger or one press of an arrow or page key moves on by one stop, however hard it is. Scrolling again on
the way gets there sooner and adds at most one more stop; turning back turns at once. The opening has two
beats before the lamp: one paper is stamped and filed, then the rest.

To do this `js/film/pace.js` cancels the wheel, touch and key scrolling in the directed part and moves the page
itself, so the scroll bar, the cards and the room travel together. A spring without overshoot starts softly and
lands slowly, 2.2 to 2.8 seconds from one stop to the next and about 3.5 for End or Home, and the papers,
drawers, stamp and light run slower to match (`PACE.tempo`). The browser keeps the scrolling for the scroll
bar, links, find in page, cards taller than the window and boxes that scroll themselves; when such a scroll
ends between two stops the film settles on one. Keyboard focus moves the film at once, and a resize keeps the
reader's stop. The numbers to tune are at the top of that file.

## The end of the desk

The footer is the front edge of the desk, in the same wood and lamp light, with three drawer fronts carrying
the links. A note can be stamped; nothing depends on it, and it makes a sound only if sound is on.

## Window shapes

The desk and walls run far past any window, so no bare background can show. Upright tablets get a centred
column of slips; large windows scale the paper up with them.
