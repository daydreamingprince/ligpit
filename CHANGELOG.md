# What's new in Ligpit

Every change you would notice, newest first, in plain words. Each version you can download gets its own entry here, with its date.

Version numbers follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html), and the layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

Kumusta! This is what is new since 0.1.0. It is still an early preview, so please keep your own copy of anything you cannot lose. Before you open it, read [how to install it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md). The builds are still unsigned, so your computer may warn you again after an update.

### What you can do

**Amounts**

- Ligpit reads the total and currency from a receipt, bill or warranty and shows them in the sentence. Check them before you file.
- If a paper does not say which currency, choose one or leave it blank. You can change the amount or currency later, mark it as money in or not a payment, and Undo the change. The amount stays with the paper.

**Reminders**

- Add a reminder with a date and a note to a filed paper. Coming Up lists what is overdue and what is ahead, and a small calendar on the desk shows dates in the next 30 days.
- Turn on notices in When to tell you; they are off until you do. Choose how early each kind of paper tells you. Mark a bill paid or a paper done, put it off, and Undo if needed.

**QR codes**

- QR code pictures now have their own `QR Codes` folder, sorted by kind, and their own screen (press Q). Change a name or kind, move a picture to Inbox with This is not a code, and take a whole drop back with Undo.
- Wi-Fi passwords, sign-in secrets and full account numbers are not saved in the words, search or records. Login code pictures start covered, and link codes show the site and any warnings before you open one.

**The app**

- Start when I log in is off until you turn it on in When to tell you. Ligpit starts hidden and keeps running so notices can reach you.
- Check for new versions in About is off until you say yes. Ligpit asks GitHub about once a day, or when you press Check now, and downloads an update only when you say so.
- Remove a paper on Windows too. It goes to the Recycle Bin, and Undo puts it back while it is still there.
- The version now sits beside the Ligpit name.

**Reading and repairs**

- Reading is more careful with dates, amounts and shop names. Turning a paper or reading it again keeps the words already saved, and a read amount follows the newest reading.
- Many repairs: Undo follows moved and copied papers, search and QR codes keep working after moves and a rebuilt list, and a failed look for an update never repeats in a tight loop.

### Your papers stay yours

- No account, no tracking, no ads. Reading, filing, search, QR codes and reminders never use the internet. Your papers are never sent anywhere. (On Windows, the installer may download Microsoft's WebView2 once, if your computer does not have it.)
- Checking for a new version is off until you turn it on. When it is on, Ligpit asks GitHub about once a day. Pressing Check now asks once whether it is on or off. Ligpit downloads an update only when you say so. It sends nothing about your papers; GitHub sees your internet address, as with any website.
- It keeps the words it reads, with your notes and dates, amounts, reminders and safe QR code details, in a hidden `.ligpit` folder inside your folder. If that folder syncs to a cloud service, those sync too.
- Ligpit shows a note if your folder is in iCloud Drive, Google Drive, OneDrive, Dropbox or Syncthing. It may not notice other services.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet, including removing a paper to the Recycle Bin and updating in place. Automated checks build and test it.
- The builds are unsigned, so your computer warns you the first time you open Ligpit, and may warn again after an update.
- Updating from one published version to the next has not been tried by hand yet.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them.
- There is no button to change your folder yet. The Help page says how.
- Phone photos, PDF tools and the Money page are not in this version.

Ligpit is free, and it will stay free. Salamat for trying it.

## [0.1.0] - 2026-12-24

Kumusta! This is the first version of Ligpit. It is an early preview, so please keep your own copy of anything you cannot lose. Before you open it, read [how to install it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md). Your computer will warn you, because I have not paid for a signing certificate.

### What you can do

- Drop in photos, scans and PDFs. Ligpit copies them, so your originals stay where they were.
- Ligpit reads each paper on your own computer and says what it thinks it is. Check it, change any word that is wrong, and press Enter.
- Your papers go into ordinary folders, by drawer and year, with names you can read. You can open them without Ligpit.
- Search by file name, by the words on the paper, or by date.
- Look closer at a paper, turn a sideways page, rename it or move it to another drawer.
- Undo a filing, a move or a rename.
- On a Mac, remove a paper you don't want. It goes to the Trash, and Undo puts it back.
- Make the words bigger, use it from the keyboard, in light or dark.

### Your papers stay yours

- No account, no tracking, no ads. Ligpit never goes online. (On Windows, the installer may download Microsoft's WebView2 once, if your computer does not have it.)
- It keeps the words it reads, with your notes and dates, in a hidden `.ligpit` folder inside your folder. If that folder syncs to a cloud service, the words sync too.
- Ligpit shows a note if your folder is in iCloud Drive, Google Drive, OneDrive, Dropbox or Syncthing. It may not notice other services.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- On Windows, you can't remove a paper from inside Ligpit yet. Delete it in its folder instead.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them.
- There is no button to change your folder yet. The Help page says how.
- Reminders, phone photos, PDF tools, QR codes and the Money page are not in this version.

Ligpit is free, and it will stay free. Salamat for trying it.

[Unreleased]: https://github.com/daydreamingprince/ligpit/commits/main
[0.1.0]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.1.0
