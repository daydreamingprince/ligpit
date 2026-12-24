# What's new in Ligpit

Every change you would notice, newest first, in plain words. Each version you can download gets its own entry here, with its date.

Version numbers follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html), and the layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

**There is nothing to download yet.** This is what already works in the source code and will be in the first version, 0.1.0.

### Added

**Filing**

- Drop in photos, scans and PDFs, or pick them. Ligpit copies them, so your originals stay where they were.
- Ligpit reads each paper on your own computer and writes one sentence about it: what it is, who it's from, its date and which drawer it should go in. Every underlined word can be changed.
- Six drawers: Receipts, Warranties, Bills, IDs, Medical and Important. Press Enter and the paper is stamped and filed.
- Filed papers go into ordinary folders by drawer and year, with names you can read, like `Receipts/2026/2026-12-18_Fennel-and-Rye_receipt.png`. You can open them without Ligpit.
- Undo puts a filed paper back on your desk under its old name. If the file has changed since, Ligpit leaves it alone and tells you.
- Undo only ever takes back the paper it names, also when several are being filed at once.
- On a Mac, remove a paper you don't want. It goes to the Trash, and Undo puts it back. Windows comes later.
- If the drive with your folder is unplugged, a drawer or a paper you are looking at says so. It no longer says the paper is gone.
- Messy scans are read more carefully: swapped letters and numbers in dates, missing spaces and Filipino wording such as "isang taon" are understood.
- A receipt for one thing is named after it, like "Hex key set". When a receipt lists several things, Ligpit leaves them out of the name and uses the shop and the date.
- Banners like "Sale" or "Paid", titles cut in two and branch numbers are left out of shop names. A date like 03/04/2026 follows the order of other dates on the same paper; when nothing on the paper proves it, Ligpit asks you to check.
- The shop is told apart from titles like "Sales Invoice", and quantities and currency signs are left out of item names.
- Totals with the currency sign after the number, like 24.50 €, count as receipt totals too.
- Photos of up to 50 megapixels open, the full size many newer phones take.
- A photo from a phone or chat app is filed under the date printed on the paper, not the day in its file name.
- More receipts from outside the Philippines are recognised, such as Spanish, French, German and Italian ones, and month names in Spanish, French and German are read.
- Till slips with broken lines, copy marks or faded words are read better: more of them get the right drawer, date and shop, and an item name.
- Paid receipts, unpaid bills, quotations and price lists are told apart better, also when the shop's own name has a word like Budget or Menu in it.
- Due dates are told apart from adverts. A promo or points that expire no longer hide the day a bill is due.
- A paper you file, move or rename while it waits its turn is still read, and a page you turned is read the right way up.
- A paper with a huge amount of text keeps the first part of its words, so you can still search for it.
- The first photo after installing or updating can take a few minutes on a Mac. Ligpit now says why, and that you can file by hand while you wait.
- A locked PDF, a damaged file, a page with no words or a file type Ligpit can't read is marked on the paper itself, with a next step. A paper that can't be read yet says why in plain words.
- Add hundreds of files at once. Ligpit counts them as it copies, and the first papers are on your desk while the rest are still coming. A second drop waits its turn.
- Drop a file you already have, and Ligpit tells you where it is and can show it. It checks first that the saved copy is still the same.
- When some files can't be added, Ligpit says how many and why, and keeps saying so until you close the message.
- Papers that need a look have a tab in the waiting pile and in See all.
- If a paper is changed outside Ligpit while it waits, Ligpit reads it again and you can file it straight away.
- Two copies of the same receipt share the details you typed, and the second one shows them before you file it.
- Renaming a paper leaves it in the folder it is in, also one you made yourself.
- If something goes wrong just after a file moves, Ligpit says that it moved, and repairs its records the next time it starts.
- The details you typed stay with their paper, also when filing fails, when you undo it, when another file is saved in its place, when reading finishes while you type, or when a drive comes back.
- If a sync service leaves two versions of a paper's details, Ligpit keeps both.
- Words already read from a paper are kept if reading it again fails. A turned PDF scan keeps its typed text too.
- A paper that can't be opened for a moment waits and is read later, and one you file or rename while it is being read is still read.
- If a paper's saved details can't be read for a moment, its name and dates stay as they were.
- If you use a newer Ligpit on another computer with the same folder, this version keeps the details the newer one saved.
- Undo puts a paper back under the exact name you gave it, and says so when the paper is open in another app or only in the cloud.
- If the name is already taken in the drawer, the paper gets the next number, and you see that name before you file it.
- If the computer stops in the middle of filing, your paper is still there when you open Ligpit again.
- A half-copied file left behind by a crash comes back to your desk if it is the only copy. Other leftovers are cleared a day later.
- When Ligpit isn't sure about a date or a word, it marks it so you can check. If you type a date it can't read, it waits for you to fix it before filing.

**Finding**

- Search by file name or by the words inside a paper, with Cmd+K on a Mac or Ctrl+K on Windows.
- Search shows the papers you filed last, before you type anything.
- Type a date or a month, like "March 2024", to see the papers from it, then any paper with those words on the page. Search says why each paper matched, and what to try when nothing does.
- Misspelled words find the closest word in your papers, and search tells you which word it used. It never guesses at numbers.
- Search shows how many papers match and loads more as you go down the list. Short words like "TV" are found inside papers too.
- Search says when a paper has not been read yet, so only its name can match, and marks a file that is no longer in its folder.
- Search shows a waiting paper under the name it has on your desk, and finds it by its file name too, like `IMG_4801`.
- A large preview of any paper, with zoom, pages and the text Ligpit read. Long receipts open at a size you can read.
- A PDF that gets stuck no longer holds up your other papers. Ligpit tries it twice, then says it couldn't be read.
- If the computer sleeps while a paper is being read, Ligpit carries on when it wakes.
- The words you searched for are marked in file names and in the text.
- If a file was moved or deleted outside Ligpit, or a PDF is locked, Ligpit says so and tells you what to do.
- Open a drawer by clicking it or pressing 1 to 6. Inside, each year has its own tab, and Page Up, Page Down, Home and End move faster through a long list.
- Fix a paper after filing it: change its name, date or drawer right in the sentence, with Undo.
- Turn a sideways page left or right. Your file isn't changed; Ligpit remembers the turn and reads the page again.
- Ask Ligpit to read a paper again, or show it in Finder or Explorer.

**Your folder**

- A paper you edit several times in another app keeps its date, shop and other details. Two copies of one paper keep theirs too when you turn, move or undo one of them.
- The first screen shows the drawers Ligpit will make in your folder.
- Choose where your papers live. Ligpit tells you first if the folder already has files, syncs to a cloud service or can't be written to.
- When saved names or dates in your folder need a look, for example after two computers synced, a small tag above the drawers says what happened and what to do.
- If the folder goes missing, for example when a drive is unplugged, Ligpit says so and carries on when it's back.
- Empty year folders that Ligpit made are removed after an Undo or a move. Folders you made are never touched.

**The app itself**

- PDF pages show much sooner, and small PDF pages are sharp. With hundreds of papers waiting to be read, Ligpit asks for less at once.
- Works without the internet and without an account.
- Opening Ligpit a second time shows the window that is already open.
- Reading large scans and photos uses much less memory. The part that reads text closes after five quiet minutes and starts again when you need it.
- Your search index and settings can be opened only by your own account on a Mac.
- Make the words bigger, up to twice the size, with Cmd or Ctrl and + or the Aa button at the top.
- Light and dark, and the main steps work from the keyboard. Press ? to see the keys that work where you are. Sounds can be turned off with M.
- Easier with a keyboard or a screen reader: you keep your place in the waiting list, and a letter or number pressed on a button does nothing by mistake. With very large text the drawers make two rows, so their names fit.
- Windows high contrast shows the edges of papers and drawers, the paper you picked, the drawer it is going to and the word you searched for.
- Close a search, a drawer or the large preview, and the keyboard is back where you were.
- A logo: a receipt folded into an L, on a honey wood drawer.
- An About screen with the version, the license and a few words from the maker. Its source code and support links open in your browser.
- A What’s new screen, opened from About, that lists the changes in your version and older ones.
- The Mac and Windows installers have Ligpit’s own look. On a Windows computer without Microsoft’s WebView2, the installer downloads it from Microsoft. Ligpit itself never goes online.
- The website has a Get Ligpit page. It shows how to open Ligpit the first time and file your first paper.
- The website fits a phone held sideways, is easier to tap, and shows still pictures if you ask your browser to save data.
- The website has a Help page with answers about your papers, your folder and moving to another computer.

### Known problems

- On a Mac, reading can pause for about a minute, and sometimes for several. Apple's text reader freezes now and then; Ligpit restarts it and reads the page again. You can file papers by hand while you wait.
- Ligpit has not been tried by hand on Windows yet. Automated checks build and test it there.

### For developers

- Built with Tauri 2, Rust, React and TypeScript. The window has five narrow permissions and cannot open files by itself or load anything from the internet.
- Licensed under GPL-3.0-or-later. Bundled fonts and libraries are listed with their licenses in `docs/licenses/`.
- Every change is built and tested on macOS and Windows before it is added.
- Known security notices for the Rust libraries are checked on every push and once a week.

[Unreleased]: https://github.com/daydreamingprince/ligpit/commits/main
