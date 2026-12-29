# What's new in Ligpit

Every change you would notice, newest first, in plain words. Each version you can download gets its own entry here, with its date.

Version numbers follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html), and the layout follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.4.0] - 2026-12-29

The Money page is here: it adds up the receipts and bills you filed. Your folder and your papers stay where they are. If you turned on checking for new versions, Ligpit offers this one to you. Otherwise, [download it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md) and install it over the old one.

### What you can do

**See your money, month by month**

- Press Money, or the T key, to see a month or a year printed as one long receipt. Every line is a paper you filed. Press a line to see the paper behind it.
- Switch between Spending and Money in, and list a month by paper, by drawer or by shop.
- In a long month, the total, the number of papers and the comparison with the month before are at the top, so you don't have to scroll for them.
- Currencies are never added together. Each has its own total.
- A paper is left out of the total when Ligpit is unsure of its amount, or when the currency or the direction is missing. Ligpit lists these papers and lets you settle them one by one.
- When two papers look like one payment, such as a bill and its receipt, Ligpit asks. Both are counted until you answer.
- A copy you made in PDF pages is counted once, together with the paper it came from. If you say they are different payments, your answer stays.
- If you issue receipts or invoices, say Money in once for a name. New papers from that name then start as Money in, until you say Money out. On a refund, your answer stays with that one paper.
- Press H to cover the amounts when someone is near your screen.
- Print the receipt, or save it as a CSV file for a spreadsheet.

### Repairs

- An amount on a receipt filed before its words were read now shows up once they are read.
- A receipt that shows a balance due of 0.00 is now read as paid, with its amount. Before, Ligpit could take it for something that isn't a payment.
- Ligpit is better at finding who a receipt or invoice is from. A line about their services, a cashier's name or the word "To" no longer takes the place of the name.
- On a bank transfer you saved, Ligpit now shows the name of the person it went to, not their bank. It no longer asks you to check the amount when the page says the same one twice.
- On a receipt with a senior discount and a service charge above "Total due", Ligpit is now sure of the total when the numbers add up.
- Undo works right after you save an amount, and takes back only that change.
- An amount you are typing is no longer lost when an earlier one is still being saved.
- In PDF pages, Escape works as soon as the pages appear.

### Known problems

- The Money page knows only the papers you filed. It is not a full record of what you spend.
- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- Ligpit is unsigned, so your computer warns you the first time you open it, and may warn you again after an update.
- Updating inside the app was tried by hand on a Mac, not yet on Windows.
- Notices come only while Ligpit is running.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them, or save a copy without the password in PDF pages.
- There is no button to change your folder yet. The Help page says how.
- Some PDFs are built in a way that Ligpit cannot take pages out of safely. It says so and saves nothing.
- PDF pages opens files up to 128 MB and 5,000 pages.
- Shrinking, cleaning up, signing and blacking out PDFs are not in this version.
- A receipt that an earlier version already read may still miss a line. Open the paper and press Read it again.

Ligpit is free, and it will stay free. Salamat for trying it.

## [0.3.1] - 2026-12-28

A repair for receipts with a PWD line, common in the Philippines. Your folder and your papers stay where they are. If you turned on checking for new versions, Ligpit offers this one to you. Otherwise, [download it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md) and install it over the old one.

### Repairs

- On a receipt, PWD means person with disability, but Ligpit could take it for a password and leave that line out of the words it saves. The line after it, sometimes the total, could go missing too. Ligpit now keeps them.
- Wi-Fi passwords printed on a receipt are still left out when Ligpit cannot rule out a QR code.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- Ligpit is unsigned, so your computer warns you the first time you open it, and may warn you again after an update.
- Updating inside the app was tried by hand on a Mac, not yet on Windows.
- Notices come only while Ligpit is running.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them, or save a copy without the password in PDF pages.
- There is no button to change your folder yet. The Help page says how.
- Some PDFs are built in a way that Ligpit cannot take pages out of safely. It says so and saves nothing.
- PDF pages opens files up to 128 MB and 5,000 pages.
- Shrinking, cleaning up, signing and blacking out PDFs are not in this version, and neither is the Money page.
- A receipt that an earlier version already read may still miss a line. Open the paper and press Read it again.

Ligpit is free, and it will stay free. Salamat for trying it.

## [0.3.0] - 2026-12-28

Two big things are new: send a photo from your phone, and work with the pages of a PDF. Your folder and your papers stay where they are. If you turned on checking for new versions, Ligpit offers this one to you. Otherwise, [download it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md) and install it over the old one.

### What you can do

**Photos from your phone**

- Press Snap with phone, scan the code with your phone's camera and take a photo. It lands on your desk, ready to check and file. There is nothing to install on the phone.
- You can also choose a photo that is already on your phone.
- It works over your own Wi-Fi, not the internet, and only while that window is open. The code stops working after 10 minutes.
- Only use this on a Wi-Fi you trust. Someone who controls it could take the photo.

**PDF pages**

- Split a PDF, join several into one, turn pages, change their order or leave pages out. Press PDF pages on a paper to start.
- Ligpit always saves a new file. Your originals are not changed, and Undo moves the new files to the Trash or Recycle Bin.
- When you leave pages out, Ligpit checks that they are not still inside the new file. If it cannot be sure, it saves nothing and says so.
- Sometimes letter shapes from a page you left out have to stay. Ligpit warns you before it saves.
- Open a locked PDF there with its password. Ligpit does not keep the password, and the new file has none.
- Before you save, Ligpit tells you what the new file will lose, such as a signature, notes or fill-in boxes.

### Repairs

- Receipts with an empty "ID No" line, common in the Philippines, are now recognised as receipts.
- Clear receipt photos could come out with no words, because Ligpit thought it saw a QR code and hid everything. It now keeps the words. This was also wrong in 0.2.
- Papers that came out empty this way are read again once, by themselves.
- If Ligpit cannot rule out a QR code, it leaves out lines that name a password, and hides all the words only when they mention a sign-in secret, such as a setup key.
- On a Mac, if a photo seems to have no words, Ligpit reads it again before it says so.
- Filing no longer waits while Ligpit builds its list of papers again.
- Papers added while that list is being built are no longer missed.
- With very large text, the ? button at the top is no longer blank.
- On Windows, cleaning up after a copy that failed can no longer remove another new file with the same name.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- Ligpit is unsigned, so your computer warns you the first time you open it, and may warn you again after an update.
- Updating from one published version to the next has not been tried by hand yet.
- Notices come only while Ligpit is running.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them, or save a copy without the password in PDF pages.
- There is no button to change your folder yet. The Help page says how.
- Some PDFs are built in a way that Ligpit cannot take pages out of safely. It says so and saves nothing.
- PDF pages opens files up to 128 MB and 5,000 pages.
- Shrinking, cleaning up, signing and blacking out PDFs are not in this version, and neither is the Money page.

Ligpit is free, and it will stay free. Salamat for trying it.

## [0.2.1] - 2026-12-28

This version is repairs only. Your folder and your papers stay where they are. If you turned on checking for new versions in 0.2.0, Ligpit offers this one to you. Otherwise, [download it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md) and install it over the old one.

### Repairs

**Reading**

- Read again now works while Ligpit is still checking that paper for codes.
- Papers you add are read first, before Ligpit checks older papers for codes.
- A second copy of a paper with a QR code no longer makes Ligpit forget that the code is there.
- When opening another folder fails, Ligpit still finishes reading what was waiting in the old one.

**Amounts**

- An amount such as 12.50 is no longer shown as 1,250 after you choose a currency without cents. It is marked for you to check.

**Updates and opening**

- If an update does not finish, Ligpit says so the next time it opens and offers to try again.
- An update set for the next open that fails is no longer tried again at every open.
- On a Mac, a start that was cut short no longer lets later starts open a second Ligpit.

**Large text**

- With very large text, the drawer menu and very long amounts stay inside the window.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- Ligpit is unsigned, so your computer warns you the first time you open it, and may warn you again after an update.
- Updating from one published version to the next has not been tried by hand yet.
- Notices come only while Ligpit is running.
- On a Mac, the first photo can take a few minutes, and reading sometimes pauses. You can file by hand while you wait.
- Locked PDFs are not read. You can still name them and file them.
- There is no button to change your folder yet. The Help page says how.
- Phone photos, PDF tools and the Money page are not in this version.

Ligpit is free, and it will stay free. Salamat for trying it.

## [0.2.0] - 2026-12-27

Kumusta! This is what is new since 0.1.0. Ligpit is still an early preview, so please keep your own copy of anything you cannot lose.

If you have 0.1.0, download 0.2.0 yourself this one time, because 0.1.0 cannot update itself. Your folder and your papers stay where they are. Windows is still a preview: no person has tried it by hand yet. Before you open it, read [how to install it](https://github.com/daydreamingprince/ligpit/blob/main/docs/install.md). Your computer will warn you, because I have not paid for a signing certificate.

### What you can do

**Amounts**

- Ligpit reads the total on a receipt, bill or warranty and puts it in the sentence, with its currency. Check it before you file.
- If a shop's papers don't show a currency, choose it once. Ligpit remembers it for that shop.
- Change an amount later, or say it was money in. The amount stays with the paper.

**Reminders**

- Set a reminder on a filed paper, for a bill to pay or a warranty that runs out. Coming Up shows what is ahead and what is late.
- Notices are off until you turn them on. Choose how early each kind of paper tells you.

**QR codes**

- Drop in screenshots of QR codes. Ligpit sorts them by kind and keeps them on their own screen. Press Q to see it.
- Wi-Fi passwords, sign-in secrets and full account numbers from a code are not saved in the words, the search or the records.
- A link shows its site, and any warning, before you open it.

**The app**

- Ligpit can start when you log in, so notices can reach you. Start when I log in is off until you turn it on.
- Get new versions from inside Ligpit. Checking is off until you say yes.
- On Windows, remove a paper you don't want. It goes to the Recycle Bin, and Undo puts it back.
- The version now sits beside the Ligpit name.

**Works better**

- Words grow with your text size.
- Some buttons and links are easier to read.
- On Windows, the `.ligpit` folder is now hidden. Your papers and folders stay in view.

**Repairs**

- Ligpit reads dates, amounts and shop names more carefully.
- Undo now follows papers that were moved or copied.
- After you remove a paper, Undo can no longer take a different paper out of the list.
- With very large text, the words on a small page no longer break in the middle.
- If your settings or a paper's saved details are damaged, Ligpit keeps what was there instead of writing over it.
- A saved detail that cannot be read for a moment is tried again, so it does not look lost.
- Work you started in one folder can no longer change it after you have chosen another.

### Your papers stay yours

- No account, no tracking, no ads. Your papers are never sent anywhere.
- Reading, filing, search, QR codes and reminders never use the internet. (On Windows, the installer may download Microsoft's WebView2 once, if your computer does not have it.)
- If you turn on checking for new versions, Ligpit asks GitHub about once a day, and downloads one only when you say so. It sends nothing about your papers. GitHub sees your internet address, as with any website.
- Ligpit keeps the words it reads, with your notes, dates, amounts and reminders, in a hidden `.ligpit` folder inside your folder. If that folder syncs to a cloud service, those sync too.

### Known problems

- Ligpit can guess wrong. Read the sentence before you press Enter, above all the date and the amount.
- The Mac version needs an Apple Silicon Mac with macOS 13 or later.
- I have not tried the Windows version by hand yet. Automated checks build and test it.
- Ligpit is unsigned, so your computer warns you the first time you open it, and may warn you again after an update.
- Updating from one published version to the next has not been tried by hand yet.
- Notices come only while Ligpit is running.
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
[0.4.0]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.4.0
[0.3.1]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.3.1
[0.3.0]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.3.0
[0.2.1]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.2.1
[0.2.0]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.2.0
[0.1.0]: https://github.com/daydreamingprince/ligpit/releases/tag/v0.1.0
