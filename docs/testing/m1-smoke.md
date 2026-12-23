# Try Ligpit by hand before 0.1.0

This takes about 30 minutes. You do not need to know anything about programming. Do the part for your computer (Mac or Windows), then the part for both, then remove Ligpit.

**Use only made-up papers.** Never use a real receipt, ID, bill or medical paper for this test.

How to fill it in: tick the box when you have done the step, and write what happened after **Result**. "OK" is enough when it did what the line says. If something looks wrong, take a picture of the screen, write one line, and carry on if you can.

| | |
| --- | --- |
| Tester | ______________________ |
| Date | ______________________ |
| Computer and system version | ______________________ |
| Name of the installer file | ______________________ |

## Before you start

Whoever hands you the test gives you one folder with these made-up files. They are not timed.

| File | What it is |
| --- | --- |
| The installer and `SHA256SUMS.txt` | From the same draft release or trial run |
| `receipt.png` | `src-tauri/tests/fixtures/receipt.png` |
| `locked.pdf` | `src-tauri/tests/fixtures/locked.pdf`, a PDF that needs a password |
| `bill.pdf` | A made-up bill with a due date, saved as a PDF |
| `blank.jpg` | A photo of a plain wall, with no words |
| `photo.heic` | `src-tauri/tests/fixtures/receipt.heic`, renamed |
| `second/receipt.png` | A **different** made-up receipt with the same file name, in a folder called `second` |

On a Mac, "Cmd" below is the ⌘ key. On Windows, use Ctrl instead.

## Mac: install

- [ ] **M1** In **About This Mac**, check that it says **Chip** (Apple) and macOS 13 or later.<br>Result: ______________________________

- [ ] **M2** Check the download: follow "Check the download" in `docs/install.md`. The two long codes are the same.<br>Result: ______________________________

- [ ] **M3** Open the `.dmg` and drag **Ligpit** onto **Applications**.<br>Result: ______________________________

- [ ] **M4** Open Ligpit. macOS warns you. Click **Done**, not Move to Trash. Write the words of the warning.<br>Result: ______________________________

- [ ] **M5** Open **System Settings**, **Privacy & Security**, click **Open Anyway**, then confirm. Ligpit opens. Write any step that differed from `docs/install.md`.<br>Result: ______________________________

## Windows: install

- [ ] **W1** Check the download: follow "Check the download" in `docs/install.md`. The two long codes are the same.<br>Result: ______________________________

- [ ] **W2** Double-click the setup file. If a blue box says **Windows protected your PC**, click **More info**, then **Run anyway**. Write what you saw.<br>Result: ______________________________

- [ ] **W3** If **Smart App Control** blocks it, stop and write that. **Do not turn any protection off.**<br>Result: ______________________________

- [ ] **W4** The installer finishes without asking for an administrator password. If it downloaded Microsoft WebView2, write that.<br>Result: ______________________________

- [ ] **W5** Open Ligpit from the Start menu. A window opens and is not blank.<br>Result: ______________________________

## Both: first launch

- [ ] **1** You see **Where should Ligpit keep your files?** and a suggested folder.<br>Result: ______________________________

- [ ] **2** Press **Choose another folder** and pick a folder inside iCloud Drive (Mac) or OneDrive (Windows). A note says **This folder syncs with ...**. If you have neither, write "no sync folder".<br>Result: ______________________________

- [ ] **3** Press **Choose another folder** again, make a new empty folder in Documents, then press **Continue** or **Use this folder**. You see **Your desk is ready.**<br>Result: ______________________________

## Both: add and file

- [ ] **4** Drag `receipt.png`, `bill.pdf` and `locked.pdf` onto the window together. While you hold them over it you see **Drop to add to your desk**.<br>Result: ______________________________

- [ ] **5** All three appear. Each gets a sentence about it. Write how many seconds the first one took.<br>Result: ______________________________

- [ ] **6** The locked PDF says it needs a password. You can still choose a drawer and file it.<br>Result: ______________________________

- [ ] **7** Add `blank.jpg`. It says no words were found, and you can still file it.<br>Result: ______________________________

- [ ] **8** On the receipt, click an underlined word, type something else, then press **Esc**. The old word comes back.<br>Result: ______________________________

- [ ] **9** Choose a drawer with a number from **1** to **6**, then press **Enter**. The paper is stamped and a note says **Filed in ...**.<br>Result: ______________________________

- [ ] **10** Press **Undo** on that note. The paper returns to the desk. File it again, then file the others.<br>Result: ______________________________

- [ ] **11** When the last one is filed you see **Your desk is clear.**<br>Result: ______________________________

- [ ] **12** Add `photo.heic`. It is read, or Ligpit says what to install. On Windows, write what it asked for.<br>Result: ______________________________

- [ ] **13** Add `receipt.png` again. Ligpit says you already have it and does not add a second copy.<br>Result: ______________________________

- [ ] **14** Add `second/receipt.png` and file it in the same drawer. **Both** receipts are still in your folder (one name may end in a number).<br>Result: ______________________________

## Both: find and look

- [ ] **15** Press **Cmd K** and type a word you can see on the bill. The bill shows. Press **Esc**.<br>Result: ______________________________

- [ ] **16** Open a drawer, choose a paper, press **Look closer**. You see the picture. **Turn right** then **Turn left** turns it and turns it back.<br>Result: ______________________________

- [ ] **17** Press **Show in Finder** or **Show in Explorer**. A window opens with that file in it, and it opens normally.<br>Result: ______________________________

- [ ] **18** The files you added are still where they were, unchanged.<br>Result: ______________________________

- [ ] **19** The sound button is visible at the top. Press **M**: it changes to **Sound off**. Quit Ligpit and open it again: it still says **Sound off**.<br>Result: ______________________________

- [ ] **20** Turn off Wi-Fi and unplug any cable. Add one more copy of any made-up picture you have. Ligpit still reads and files it. Turn the internet back on.<br>Result: ______________________________

## Both: lose the search list and get it back

Ligpit keeps a search list apart from your papers. This checks that it can make a new one.

- [ ] **21** Quit Ligpit. Mac: in Finder, choose **Go**, **Go to Folder**, and enter `~/Library/Application Support/app.ligpit.desktop`. Windows: press the Windows key and **R**, and enter `%APPDATA%\app.ligpit.desktop`.<br>Result: ______________________________

- [ ] **22** Delete only the files whose names start with `index.sqlite3`. Keep everything else.<br>Result: ______________________________

- [ ] **23** Open Ligpit. Your papers are still in their drawers, and searching for the word from step 15 finds the bill again.<br>Result: ______________________________

## Mac: remove

- [ ] **M6** Quit Ligpit with **Cmd Q**, drag it from **Applications** to the Trash and empty the Trash.<br>Result: ______________________________

- [ ] **M7** Your papers folder is still there and the files open.<br>Result: ______________________________

- [ ] **M8** Using **Go to Folder**, look for `app.ligpit.desktop` in `~/Library/Application Support`, `~/Library/Caches` and `~/Library/WebKit`. Write which ones exist, then delete them.<br>Result: ______________________________

## Windows: remove

- [ ] **W6** Quit Ligpit. Open **Settings**, **Apps**, find **Ligpit** and choose **Uninstall**.<br>Result: ______________________________

- [ ] **W7** Your papers folder is still there and the files open.<br>Result: ______________________________

- [ ] **W8** Look in `%APPDATA%` and `%LOCALAPPDATA%` for a folder called `app.ligpit.desktop`. Write which ones exist, then delete them.<br>Result: ______________________________

## Finish

Last of all, delete the test folder you made, if it holds only made-up papers.

What confused you: ______________________________________________

What went wrong: ________________________________________________

## Sign-off

The owner fills this in. Version 0.1.0 is not tagged until it is signed (`docs/RELEASING.md`, step 1).

| | Result (passed, failed, not tried) | Signed | Date |
| --- | --- | --- | --- |
| Mac | | | |
| Windows | | | |

If Windows was not tried, the release notes must say so.
