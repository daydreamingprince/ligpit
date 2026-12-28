# Ligpit window commands and events

This is the contract between the Rust core and the window. Commands are Tauri
commands on the `main` window; the window has no filesystem permissions and
draws page images from bytes received over IPC. Its `default` capability grants
exactly `core:event:allow-listen`, `core:event:allow-unlisten`,
`core:path:allow-resolve-directory`, `core:path:allow-join` and
`dialog:allow-open`; the window invokes our own commands directly and has no
filesystem, shell, opener, notification or autostart permission.

All object fields and enum values are camelCase and stable. Dates are local
calendar dates in `YYYY-MM-DD` form. Vault paths are relative, slash-separated
strings such as `Inbox/scan.pdf` or `Receipts/2026/2026-03-14_acme.pdf`.

## Errors

Every command that can fail returns `{ "code": string, "message": string }`.
`code` is stable; `message` is one short plain sentence with no path and no
document text. Errors never contain a file path or anything read from a
document.

```json
{ "code": "shelfRequired", "message": "Choose a drawer first, keys 1 to 6." }
```

Command error codes:

| Code | Meaning |
| --- | --- |
| `noVault` | No Vault has been chosen yet. |
| `vaultMissing` | The saved Vault folder is missing or no longer there. Settings are kept and no new Vault is created. |
| `vaultUnavailable` | The Vault folder could not be opened or created. |
| `invalidPath` | The chosen Vault path is empty or not absolute. |
| `settingsUnreadable` | The settings file could not be read. |
| `settingsWriteFailed` | Settings could not be saved. |
| `invalidTimes` | A reminder time or reminder kind was not supported. Nothing was changed. |
| `settingsFailed` | Reminder settings could not be saved, or the file was damaged or saved by a newer Ligpit. The file was left alone and notices stayed as they were. |
| `notFound` | No indexed file has that id. |
| `outsideVault` | The resolved file is outside the Vault or a link to the outside. |
| `fileMissing` | The indexed file is no longer on disk. |
| `vaultChanged` | The Vault changed while the call was running. Try again against the current Vault. |
| `notFile` | The path is not a regular file. |
| `shelfRequired` | `file_file` was called without a drawer. |
| `invalidShelf` | The drawer is not one of the six. |
| `invalidDate` | A date was not a real `YYYY-MM-DD` date, or a snooze date was not after today. |
| `invalidSha` | A paper's content hash was not valid. Nothing was changed. |
| `invalidNote` | A reminder note was too long or had an unsupported character. Nothing was changed. |
| `noReminder` | The paper has no reminder for that action. Nothing was changed. |
| `nothingToUndo` | There is no reminder action to undo in this Vault session. Nothing was changed. |
| `metadataFailed` | The file's metadata could not be saved or was damaged. A damaged record is left untouched. |
| `invalidAmount` | A money field was not a valid amount, currency code or direction. Nothing was changed. |
| `moneyFailed` | A typed money change could not be read or saved, or the paper's money record is damaged. Nothing was changed. Damaged records never block filing, moving or Undo when no typed money change is involved, and are left untouched. |
| `moveFailed` | A move failed and nothing was lost. For `file_file` the file is still in Inbox; for a filed paper the message names a read-only folder or says nothing was changed. |
| `notFiled` | `move_file` or `rename_file` was called on a paper still in Inbox. |
| `notPaper` | A paper action or `file_file` was called on a picture filed under QR Codes. Use QR commands instead. |
| `invalidLabel` | A QR label was too long, had hidden characters, or held something secret from that code. Nothing was changed. |
| `notPicture` | `qr_keep` was called on a file that is not a picture. |
| `notInInbox` | `qr_keep` was called on a paper that is filed or not in Inbox. Nothing was changed. |
| `notInQrCodes` | `qr_not_code` was called on a picture that is not in QR Codes. Nothing was changed. |
| `alreadyKept` | `qr_keep` was called on a picture already in QR Codes. Nothing was changed. |
| `recordUnreadable` | The QR saved record is damaged or was saved by a newer Ligpit. It was left alone and nothing was changed. |
| `recordFailed` | The QR saved record could not be saved or removed. Any picture move was undone and nothing was changed. |
| `invalidName` | `rename_file` was called with an empty name. |
| `fileChanged` | The file's bytes no longer match what Ligpit filed, so nothing was moved. |
| `fileInUse` | Windows refused the move because another program has the file open. |
| `notDownloaded` | The file is a synced-folder placeholder that is not downloaded. |
| `newerLigpit` | A newer Ligpit saved this paper's details or money record. Reminder changes and typed money changes refuse it and leave it untouched; nothing was moved or written. Without a typed money change, a newer money record is left untouched and does not block the action. |
| `unsupported` | Ligpit does not read this type of file. |
| `showFailed` | The system could not show the file in Finder or Explorer. |
| `indexFailed` | The index could not be read, rebuilt or updated. |
| `undoUnavailable` | No active filing, move or rename matches the id, or the file has since moved, been renamed or changed, so it stays where it is. Also returned after the app restarts or the Vault switches, because undo history is kept only for the current Vault session. |
| `invalidLink` | `open_link` was called with a name other than `support` or `source`. |
| `openFailed` | The system could not open the default browser, or Ligpit could not start itself again after an update. |
| `unavailable` | Updates are unavailable because the built-in public key is unset, or the update command cannot run in this copy. The page never passes a key, address, version or file. |
| `offline` | There was no internet, or the fixed update server could not be reached or stopped sending. |
| `stopped` | The download was stopped by the person, or another download is already running. |
| `badFile` | The update list, notes or package was broken, too large, from a wrong address, not newer, or did not pass the signature check. Any saved file was thrown away. |
| `diskFull` | The disk reported that it is full while saving the update in the app's own folder. |
| `storage` | Ligpit could not read or save the update in its own folder for a reason other than a full disk. Nothing else was changed. |
| `busy` | A download is already under way; only one download runs at a time. |
| `installFailed` | The installer could not start or put the update in place. The "Updated to" marker was undone, the saved file was kept, and the same Vault reopened. |
| `cannotReplace` | On macOS Ligpit is not in Applications, is on a disk image or a translocated copy, or its folder is not writable, so it must not download or replace itself. |
| `papersBusy` | A paper is being read, queued to be read now, imported, moved or saved. Waiting cloud or unavailable-reader files do not count. |
| `noUpdate` | There is no verified update ready to use. Pressing Download again looks again first. |
| `readFailed` | A file's text could not be read. |
| `invalidSize` | `maxPx` was zero. |
| `needsPassword` | The PDF needs its password before it can be shown. |
| `pageOutOfRange` | The page is outside the file. |
| `tooLarge` | The file is too large to show. |
| `pdfUnavailable` | The bundled PDF library is unavailable. |
| `pdfNotOpened` | The PDF reader could not open the file just now: the helper stopped, timed out, or the bundled PDF library was unavailable. The file has not changed. |
| `heicUnavailable` | Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo. |
| `unreadable` | The file or page could not be opened. |
| `readingFailed` | Text reading could not start. |
| `searchFailed` | The search index is unavailable. |
| `internal` | An unexpected failure occurred. |

## Shared objects

### `FileView`

```json
{
  "id": 12,
  "path": "Inbox/photo.png",
  "filename": "photo.png",
  "sha256": "5f0c...",
  "bytes": 2048,
  "ext": "png",
  "shelf": null,
  "year": null,
  "date": "2026-03-14",
  "store": "Acme Hardware",
  "item": "Claw Hammer",
  "dueDate": null,
  "reminderNote": null,
  "state": "none",
  "snoozedUntil": null,
  "ocrState": "done",
  "ocrEngine": "vision",
  "ocrDetail": null,
  "rotatedDeg": 0
}
```

`ocrState` is one of `queued`, `running`, `done`, `partial`, `noText`,
`needsPassword`, `waiting`, `failed`, `unsupported`. `unsupported` is for a
file Ligpit lists and finds by name but does not take, such as a text file
placed in the Vault by hand; it is never sent to reading and its detail is
`Ligpit can't read this type of file.` `waiting` is a live state for a queued
row whose file cannot be read yet (for example a HEIC photo without a system
decoder, a cloud file that is not downloaded, or a temporary failure from the
system text reader); `ocrDetail` explains what is missing in one plain
sentence, such as `Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to
open this HEIC photo.` The stored row remains `queued` so it retries on the
next start or when support appears. On macOS a timed-out, dead, bad-answering or temporarily failing Vision helper
is ended and reaped, then a new helper retries that page once; a permanent
engine failure keeps the helper, and a second failure leaves the row queued and
reports `waiting` with the plain `text recognition failed` detail while the
rest of the queue continues.

### `ImportedFile`

```json
{
  "sourceName": "photo.png",
  "status": "imported",
  "path": "Inbox/photo.png",
  "duplicateOf": null,
  "sha256": "5f0c...",
  "bytes": 2048,
  "id": 12,
  "code": null,
  "message": null,
  "inQrCodes": false
}
```

`status` is one of:

- `imported` — a new copy is in Inbox and indexed, or in `QR Codes/<Kind>/`
  when `inQrCodes` is true.
- `duplicate` — the same bytes are already in the Vault; `duplicateOf` and
  `path` point at the existing copy. Nothing new is copied, lost or overwritten.
- `alreadyInVault` — the source path is already inside the Vault; `path` is its
  relative path and nothing is copied.
- `notAdded` — the source was not copied; `code` and `message` give a plain
  reason. Codes: `notFound`, `readFailed`, `link`, `folder`, `notFile`,
  `notDownloaded`, `emptyFile`, `unsupportedType`, `tooLarge`,
  `changedDuringCopy`, `copyFailed`, `indexFailed`.

`inQrCodes` is true only when the dropped picture was mainly a QR code and was
put in `QR Codes/<Kind>/` with a name made from safe labels only. Its row has
no shelf, stays out of Inbox and all six drawer counts, and its safe record is
written to `.ligpit/qr/<sha256>.json`; ids are kept like any other import so
one Undo can take back a whole drop. Pixels only choose a candidate: one
detected code must fill at least 4% of the picture. Other pictures stay
ordinary Inbox papers without reading words. For a candidate, the app's own
text reader looks at the picture off the window thread for at most 3 seconds
while adding progress keeps moving. Any paper sign sends the picture to Inbox:
total, amount due, paid, change, balance, deposit, receipt, invoice, OR no.,
bill, account no., due, warranty, serial, valid until, reference no., job or
ticket number, a labeled amount of money, or a date of purchase, in English
and Filipino. If the reader is not ready, is slow, fails, or returns words it
cannot place, the picture also stays in Inbox; unsure means ordinary. A
Wi-Fi, contact or payment code with no paper sign is a code; a plain link gets
a closer look for receipt-like dates, money, long numbers, and words that
cannot be placed on a code card. The reading is handed to the OCR queue or its
cache with secrets taken out as before, so a candidate is not read twice. A
picture with several codes of different kinds is filed under `Other`; several
codes of the same kind keep that kind. A link in place of `QR Codes` or a kind
folder is refused like a drawer link, and a record saved by a newer Ligpit is
left byte for byte. `sourceName` is the name of your own file as you see it;
it is returned as typed and never saved with the record.

If the copy into Inbox succeeds but the index insert fails, the result is
`imported` with `path`, `sha256` and `bytes` set, `id` null, `code`
`indexFailed` (or `vaultChanged` when a switch closed the index), and the plain
message `This file is in Inbox and will be indexed when the index is rebuilt.`
For a QR Codes copy the message says `This file is in QR Codes and will be
indexed when the index is rebuilt.` A duplicate drop of the same content reports the
existing copy as `duplicate` and does not copy again, even when several drops
arrive at once.

### `QrRecord`

```json
{
  "version": 1,
  "sha256": "5f0c...",
  "last_known_rel_path": "QR Codes/Wi-Fi/Sample-Home_QR.png",
  "kind": "wifi",
  "person_label": "Sample Home",
  "app_label": null,
  "masked_details": ["Network: Sample Home"],
  "marks": {
    "fixed_amount": null,
    "looks_single_use": false,
    "expiry": null
  },
  "contains_sign_in_code": false
}
```

No field holds a secret, password, key, account number or full payload.
`kind` is one of `payment`, `wifi`, `link`, `contact`, `ticket_or_pass`,
`event`, `sign_in_code`, `other`. `contains_sign_in_code` is true when any code
on the picture is a sign-in code, even if the picture's kind is another kind
(for several codes of different kinds it is `other`). It is omitted when not
known. Only a full code check that worked writes `false`: the import's quick
look writes `true` if it saw a sign-in code and otherwise leaves the field out;
when the reading queue's full check finishes it writes `true` or `false` into an
existing valid record, keeping every other field (including labels a person
typed) under the same content gate and atomic record lock as other record
changes. Damaged or newer records are left alone, an unreadable picture stays
not known, search words need no refresh, and the open QR screen reloads the list
when `ocr-progress` reports a finished reading. Older records without the field
still open and read as not known, so the screen keeps the picture covered until
it has been read or the person chooses "Show it anyway". `qr_open` returns the
codes read now, and if any is a sign-in code the picture is covered whatever
the saved record says. The record files live under `Vault/.ligpit/qr/` and are
read strictly; damaged or newer records are left alone.

### `QrOpened`, `QrFound`, `QrBox`, `LinkPreview`

```json
{
  "id": 12,
  "codes": [
    {
      "box": { "x": 0.05, "y": 0.1, "width": 0.4, "height": 0.6 },
      "kind": "link",
      "person_label": "Sample Shop",
      "app_label": null,
      "masked_details": ["host: example.test"],
      "marks": { "fixed_amount": null, "looks_single_use": false, "expiry": null },
      "link": {
        "address": "https://example.test/invented",
        "host": "example.test",
        "flags": { "not_https": false, "lookalike_letters": false, "user_info_before_host": false }
      }
    }
  ]
}
```

`id` is the index id of the picture, used by `qr_not_code` and
`undo_filing`. `box` is fractions of the turned page width and height. `link`
is null unless the code holds a web address; its full address is returned for
the screen to show and is never saved or logged. No text or command reply
contains a Wi-Fi password, one-time secret, full account number or raw payload;
the list record, search words and suggestion fields carry only safe labels,
kind, masked details and marks. An empty `codes` list means no code on the
picture could be read. The window shows a sign-in code's picture only after
"Show it anyway"; when any sign-in code is on the picture, the whole picture
is covered in the list, stage and sorted drop slip until then.

### `FileEdits`

```json
{
  "shelf": "Receipts",
  "date": "2026-03-14",
  "store": "Acme Hardware",
  "item": "Claw Hammer",
  "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
  "dueDate": null,
  "reminderNote": null,
  "totalMinor": null,
  "currency": null,
  "moneyDirection": null
}
```

Every field is optional on the wire. `shelf` is required by `file_file`. An
absent `date`, `store`, `item` or `filename` uses the suggestion; an empty
string clears an optional value or falls back to the suggested date/name.
`filename` is always passed through the same safe naming rules as suggestions.
The year folder comes from the chosen date. `totalMinor` is whole smallest
units as text in the chosen currency's scale; an empty string removes the
amount. `currency` is a three-letter ISO 4217 code (uppercased) or an empty
string is invalid; when `totalMinor` is also present it is taken to be in that
currency's scale, otherwise the saved amount is rescaled. `moneyDirection` is
`out`, `in` or `notPayment`. Invalid values return `invalidAmount` before
anything changes. A money edit makes the saved record `typed`, but it fixes
only the values the person typed or confirmed. An amount or currency that came
from reading or backfill follows the newest finished reading of the same
content, together with its "check this" mark; a chosen paper currency still
wins, while a currency marked `currencyFrom: "shop"` follows the shop's saved
answer. Only choosing a currency counts as a currency answer for the shop and
the usual currency.

The window sends `currency` only when the person chooses a currency or
explicitly confirms the currency shown for a guessed paper
(`currencyIsGuess: true`). To confirm the guessed currency while filing, the
window sends the shown three-letter code in `currency`, for example
`{ "store": "Pine Mart", "totalMinor": "4500", "currency": "PHP", "moneyDirection": "out" }`;
`totalMinor` is optional and, when sent, is in that currency's scale, otherwise
the saved amount is rescaled. The window must include `currency` even when the
code equals the guess, and must not include a currency code merely because a
guess is shown or the person changed only the amount or direction. Correcting
only the amount sends `totalMinor` (and `moneyDirection` if changed) with
`currency` omitted or `null`; on a paper with its own clear sign the sign still
fills the record, and on a guessed-currency paper the guess is not saved, but
in neither case is the shop remembered or other papers filled. Choosing a
currency through `money_set_currency` counts as choosing; clearing with `null`
does not.

### `MoneyPaperView`

```json
{
  "docKind": "receipt",
  "money": {
    "totalMinor": "125000",
    "currency": "PHP",
    "moneyDirection": "out",
    "amountNeedsCheck": false,
    "currencyIsGuess": false
  }
}
```

Returned by `money_get`, `money_set` and `money_undo`. `docKind` is the
paper's kind (`receipt`, `warranty`, `bill`, `id`, `medical`, `letter` or
`unknown`) and `money` has the same shape and meaning as the `money` field of
`SuggestionView`: the saved money record first, else a reading from the saved
text, and `null` when there is no amount reading. A guessed currency is shown
with `currencyIsGuess: true`; an amount with no currency is in hundredths
(`currency: null`).

### `FileResult`

```json
{
  "file": { "id": 12, "path": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png", "shelf": "Receipts", "year": 2026 },
  "from": "Inbox/photo.png"
}
```

`file` is the updated `FileView`; `from` is the Vault-relative path before the
command ran. Returned by `file_file`, `move_file` and `rename_file`.

### `ReminderRow`

```json
{
  "sha256": "5f0c...",
  "path": "Bills/2026/water-bill.pdf",
  "title": "Water bill, Acme Utilities",
  "shelf": "Bills",
  "dueDate": "2026-03-14",
  "state": "pending",
  "note": "Bring the blue slip"
}
```

One open reminder. `shelf` is `null` for papers in Inbox. `state` is
`pending` or `snoozed` in the lists; a snoozed reminder is left out until its
snooze date. `note` is `null` when there is no note. Identical copies of the
same paper show once.

## Commands

### `vault_status()`

Arguments: none.

Result: `VaultStatus`.

```json
{
  "state": "ready",
  "vault": "/example/Ligpit Vault",
  "syncKind": "GoogleDrive",
  "code": null,
  "message": null
}
```

`state` is `noVault`, `ready`, `missing` or `error`. When the saved folder is
missing, `state` is `missing`, `code` is `vaultMissing`, `message` explains it,
settings are kept, the index is left untouched, and no empty Vault is created.
`error` carries a stable `code` and plain `message`; a broken settings file
reports `settingsUnreadable`, and choosing a Vault still works by keeping the
broken file aside under a new name and saving fresh settings.

Every call checks the saved Vault folder on disk. While the folder is there, a
ready status returns the known result without scanning the Vault. If the folder
goes away while running, the next call reports `missing` and closes the session;
when the folder returns, the next call opens a working session again and
reconciles any files that changed while it was away, without creating any
folder. Repeated calls while the folder is still missing report `missing`
without scanning and never create an empty Vault.

### `vault_inspect(path)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `path` | string | Absolute folder path to look at; the folder does not need to exist. |

Result: `VaultInspect`. Existing files and settings are left alone; to check
`writable` it creates one hidden temporary file and removes it at once.

```json
{
  "path": "/example/Google Drive/Ligpit Vault",
  "exists": false,
  "writable": true,
  "hasFiles": false,
  "isVault": false,
  "syncKind": "GoogleDrive"
}
```

`path` echoes the argument. `exists` is true when the path is an existing
folder; a file or link is reported as not existing. `isVault` is true when the
folder already holds a Ligpit `.ligpit` folder. `hasFiles` is true when the top
level holds anything other than hidden entries or Ligpit's own `Inbox` and six
shelf folders; it reads only top-level entries, stops at the first answer and
never walks subfolders. `writable` creates one unique hidden
`.ligpit-inspect-*` temporary file and removes it at once on every path, so no
test file is left behind. A missing folder reports `writable` and `syncKind`
from its nearest existing parent, and an ancestor that is not a folder makes
`writable` false. In a synced folder it creates that one hidden temporary file
and removes it at once, so a sync client scanning at that moment may see or
upload a transient hidden file; no Ligpit data is written. Empty, relative or
NUL paths return `invalidPath`.

### `vault_choose(path)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `path` | string | Absolute folder to use as the Vault; created if missing. |

Result: `VaultChoice`.

```json
{ "vault": "/example/Google Drive/Ligpit Vault", "syncKind": "GoogleDrive" }
```

`syncKind` is `null` or one of `iCloudDrive`, `GoogleDrive`, `OneDrive`,
`Syncthing`, `Dropbox` (the setup note data). The folder is never rejected for being
synced. Missing Inbox, `.ligpit` and shelf folders are created non-destructively,
existing files are indexed, and settings keep the choice. Choosing, using an
existing folder, `set_mute` and `rebuild_index` run one at a time, so status,
settings, index and file list agree on the final Vault. Listing and search keep
reading the current Vault while a new one is prepared. A failed switch leaves
the previously open Vault working with its files, search and readings in
progress; a failed move of the live index keeps that index. Before a new index
replaces the old one, the old reading queue is stopped and its index connection
is closed, even if a call is still running; a late call returns `vaultChanged`
with `The Vault changed. Try again.`

### `vault_use_existing(path)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `path` | string | Existing folder to use without moving or overwriting anything. |

Result: `VaultChoice` (same shape as `vault_choose`).

```json
{ "vault": "/example/Ligpit Vault", "syncKind": null }
```

Refuses a folder that is no longer there with `vaultMissing`; adds missing
folders, indexes existing files, and stores the choice in settings. If switching
fails (for example settings cannot be saved or the new index cannot be built),
the previously open Vault keeps working with its files, search and readings in
progress; the old queue is closed before a new index replaces it. A broken
settings file is moved aside under a new name, never deleted, before fresh
settings are saved. `set_mute` keeps a broken settings file aside the same way.

### `import_paths(paths)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `paths` | string[] | External source paths from a drop or picker. |

Result: `ImportedFile[]`, one result per input path in the same order. Copies
are made into `Vault/Inbox` through the safe copy helper, except pictures that
are mainly a QR code go to `Vault/QR Codes/<Kind>/` with a name made from safe
labels only and `inQrCodes: true`; originals are never moved or changed. Those
folders and `.ligpit/qr/` are made on first use, never on opening an old
folder. Accepted extensions: PDF, JPEG/JPG, PNG, WebP, TIF/TIFF and
HEIC. Images over 64 MiB and PDFs over 128 MiB, empty files, folders, links,
unsupported types, cloud files that are not downloaded, and files already in
the Vault each get a plain result and never stop the other paths. Locked PDFs
are indexed as `needsPassword`. HEIC is accepted on every system; when the
system decoder is missing the row stays queued and reports `waiting` with a
plain `ocrDetail`. Normally OCR starts in the background and is not awaited;
for a QR candidate the import waits at most 3 seconds for its shared reading
so the queue does not read it again. A taken QR name is numbered, never
overwritten; a link in place of `QR Codes` or a kind folder is refused as a
link; a record saved by a newer Ligpit stays untouched. The record says whether
any code on the picture is a sign-in code.

```json
[
  {
    "sourceName": "receipt.png",
    "status": "imported",
    "path": "Inbox/receipt.png",
    "duplicateOf": null,
    "sha256": "a1b2...",
    "bytes": 2048,
    "id": 12,
    "code": null,
    "message": null,
    "inQrCodes": false
  },
  {
    "sourceName": "notes.txt",
    "status": "notAdded",
    "path": null,
    "duplicateOf": null,
    "sha256": null,
    "bytes": null,
    "id": null,
    "code": "unsupportedType",
    "message": "Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files.",
    "inQrCodes": false
  }
]
```

### `list_inbox()`

Arguments: none.

Result: `FileView[]` for files whose path is under `Inbox/`, oldest id first.
OCR state is live from the queue.

```json
[
  {
    "id": 12,
    "path": "Inbox/photo.png",
    "filename": "photo.png",
    "sha256": "a1b2...",
    "bytes": 2048,
    "ext": "png",
    "shelf": null,
    "year": null,
    "date": "2026-03-14",
    "store": "Acme Hardware",
    "item": "Claw Hammer",
    "dueDate": null,
    "reminderNote": null,
    "state": "none",
    "snoozedUntil": null,
    "ocrState": "waiting",
    "ocrEngine": null,
    "ocrDetail": "Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.",
    "rotatedDeg": 0
  }
]
```

### `get_file(id)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id from `FileView` or `SearchResult`. |

Result: `FileView`. Refuses unknown ids with `notFound` and any row whose path
is outside the Vault (or a link outside) with `outsideVault`.

```json
{
  "id": 12,
  "path": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
  "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
  "sha256": "a1b2...",
  "bytes": 2048,
  "ext": "png",
  "shelf": "Receipts",
  "year": 2026,
  "date": "2026-03-14",
  "store": "Acme Hardware",
  "item": "Claw Hammer",
  "dueDate": null,
  "reminderNote": null,
  "state": "none",
  "snoozedUntil": null,
  "ocrState": "done",
  "ocrEngine": "vision",
  "ocrDetail": null,
  "rotatedDeg": 0
}
```

### `suggest_file(id)`

Arguments: `id` (number).

Result: `SuggestionView` from the deterministic local rules over the file name,
OCR text, EXIF date and modified date, using the system region's date order.
No network, no model, no default shelf.

```json
{
  "date": "2026-03-14",
  "dateNeedsCheck": false,
  "store": "Acme Hardware",
  "item": "Claw Hammer",
  "shelf": "Receipts",
  "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.pdf",
  "reminder": null,
  "docKind": "receipt",
  "doubtfulFields": [],
  "altDate": null,
  "hasQrCode": false,
  "money": {
    "totalMinor": "125000",
    "currency": "PHP",
    "moneyDirection": "out",
    "amountNeedsCheck": false,
    "currencyIsGuess": false
  }
}
```

`docKind` is `receipt`, `warranty`, `bill`, `id`, `medical`, `letter` or
`unknown`. `money` is `null` when the paper has no amount reading; otherwise
it holds the saved money record first, or an amount worked out from the saved
text when no record exists. A guessed currency is shown with
`currencyIsGuess: true` and is never saved; an amount with no currency yet is
in hundredths (`currency: null`). A clear currency sign or code on the paper
settles the currency by itself, whatever was remembered. A country, address or
tax clue alone is only a guess, offered after the usual currency; a clue beside
a shared sign (`$`, `kr`, `¥`, `£`, `₩`, `Rs`) may settle which currency that
sign means. A person's chosen currency for a shop settles that shop's later
papers without a guess mark, matching the same shop written with different
capitals, spaces, accents, `Inc.`, `Corp.`, `Store`, or a branch in brackets or
after a dash that has a space on at least one side. A dash is not a branch
separator when the words after it name a kind of shop (for example pharmacy,
bakery, cafe, clinic, hardware or optical), so `Pine Mart-Pharmacy` and
`Pine Mart - Pharmacy` are not merged into `Pine Mart`; when unsure, Ligpit
treats the names as two shops. Letters outside Latin (Japanese, Greek, Cyrillic
and others) keep their letters in the key. A paper with no shop name asks each
time and offers the usual currency first. The newest chosen answer for a shop
wins; papers already filed stay as they are, except that a background fill can
fill the currency of older untyped papers for that shop that have none. Currency
choices come only from typed records that carry the recorded currency-choice
time; a typed record from before that marker existed is not remembered as an
answer (this branch was never released). That list is read once in the
background after opening and kept current as records change, and each open
folder has its own list.
`hasQrCode` is true only for a waiting picture (not a PDF) whose saved OCR
record says its page code check found at least one readable code. It is read
from the `has-code: yes|no` line in the OCR record header, which the queue
writes beside `code-check:` from its existing check; `suggest_file` and
`suggest_file_with_edits` never open the picture again for it, and missing
older headers mean false. It carries no code or secret and lets the desk offer
"Put it in QR codes" without slowing down.
`doubtfulFields` names fields to check (for example `date`,
`shelf`, `store`, `item`). When an ambiguous numeric date has two readings,
`dateNeedsCheck` is true and `altDate` holds the other reading (also listed as
`date` in `doubtfulFields`). `reminder` is `null` or
`{ "date", "kind": "warranty" | "bill" | "id" | "other", "source": "explicitDate" | "duration", "isPast": bool }`.

### `file_file(id, edits)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of the waiting file. |
| `edits` | `FileEdits` | Chosen shelf and optional edits. |

Result: `FileResult`.

```json
{
  "file": {
    "id": 12,
    "path": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "sha256": "a1b2...",
    "bytes": 2048,
    "ext": "png",
    "shelf": "Receipts",
    "year": 2026,
    "date": "2026-03-14",
    "store": "Acme Hardware",
    "item": "Claw Hammer",
    "dueDate": null,
    "reminderNote": null,
    "state": "none",
    "snoozedUntil": null,
    "ocrState": "done",
    "ocrEngine": "vision",
    "ocrDetail": null,
    "rotatedDeg": 0
  },
  "from": "Inbox/photo.png"
}
```

`shelf` must be one of `Receipts`, `Warranties`, `Bills`, `IDs`, `Medical`,
`Important`; a missing shelf returns `shelfRequired` and an unknown one returns
`invalidShelf`, leaving the file in Inbox. The year folder comes from the
chosen date. The move uses the no-clobber helper, so an existing file is never
overwritten and a collision gets a numbered suffix. Metadata `.ligpit` JSON is
written before and after the move; if the index update fails after the move,
the file and metadata are still correct after a rebuild and the command returns
`indexFailed`. A file still being read can be filed, and its OCR result lands on
the new row by content hash. Money edits are checked and saved with the paper.
When no amount was typed, a paper with no finished reading gets no money record
yet; when its reading finishes, an amount is filled in if it is still filed, or
an existing read record is updated. A reading that finishes while the paper is
being filed is filled in after filing without reopening the folder. Turning the
paper, "Read again" and any later finished reading replace a read or backfill
amount and currency together with the check mark; if the new words have no
amount the old read amount is removed. Typed or confirmed values stay fixed and
a new reading that disagrees leaves them quietly. A chosen paper currency or a
remembered shop currency still wins. If the app closes before an update is
written, the next opening finishes it from the saved reading. A finished
reading that truly has no amount may keep an empty record so it is not read
again. A damaged or newer money record never blocks filing: it is left
byte-for-byte untouched and the paper still files. Only choosing a currency in `FileEdits` (a non-empty `currency`) counts as a
currency answer; correcting only the amount or direction does not, even when
the paper has its own clear sign or was shown with a guessed currency. Choosing
a currency remembers it for the normalised shop in this folder and sends a
background fill job to the folder's money worker, off the filing thread.
`file_file` returns without waiting for that fill. The worker fills older
papers for that shop that have no currency and are not typed, and updates
papers whose currency came only from a shop answer (marked with the optional
money JSON field `"currencyFrom": "shop"`; a record without the field is
treated as read from the paper and is left alone, so older records stay
valid). It takes each paper's gates, re-reads its record and shop, and writes
only if the answer is still current and the record still exists and its
currency is not typed, rescaling amounts with the same rule and marking any
inexact amount for check. When the shop has no answer left, marked papers go
back to no currency with their amount in hundredths and ask again; a marked
paper whose amount is typed keeps its amount, and if changing places would
lose digits the paper is left alone and marked for check. A newer answer for
the shop, Undo of the answer before its turn, removing the record, a typed
currency or closing the folder wins. Work remaining
after an early close finishes on the next opening using the remembered shop
answer. A kept reading, backfill or clear sign does not change what was
remembered. Backfill leaves currency open and marks the amount for check when
the paper's shop has no remembered answer; when the shop has one, backfill uses
that answer, never the usual currency, both for papers with no record and for
remaining untyped papers with no currency. If disk refuses to save a self-read
amount, the paper still files and the background backfill fills it in later. If a typed amount cannot be saved,
papers, metadata and money are left as they were and nothing moves. Calling `file_file` twice quickly files once:
the second call returns the same filed file with `from` set to the new path.

### `undo_filing(id)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a paper filed since the app was opened. |

Result: `UndoResult`.

```json
{
  "file": {
    "id": 12,
    "path": "Inbox/photo.png",
    "filename": "photo.png",
    "sha256": "a1b2...",
    "bytes": 2048,
    "ext": "png",
    "shelf": null,
    "year": null,
    "date": null,
    "store": null,
    "item": null,
    "dueDate": null,
    "reminderNote": null,
    "state": "none",
    "snoozedUntil": null,
    "ocrState": "done",
    "ocrEngine": "vision",
    "ocrDetail": null,
    "rotatedDeg": 0
  },
  "restoredName": "original"
}
```

`file` is the restored Inbox row, keeping its row id, extracted text and
working search. `restoredName` is `original` when the prior name was free and
`changed` when the move used the normal safe numbering such as
`photo (2).png`. The file moves from its drawer back to `Inbox` with the
existing no-clobber move helper, so nothing is overwritten. Metadata and index
fields (`date`, `store`, `item`, `dueDate`, `reminderNote`, `state`,
`snoozedUntil`) return to their values before filing, and a metadata record
that did not exist before filing is removed so the next suggestion matches the
one before filing. A year folder Ligpit created for the filing is removed only
when it is truly empty; a year folder that existed before filing stays, and a
drawer folder is never removed. `shelf_summary` count and last filed title
agree afterwards.

Undo works for any filing, move or rename from the current Vault session in
the order chosen, not only the last one, and it is one step back per paper: a
move followed by a rename undoes the rename first and then has no further step.
Undo always takes back the newest action on a picture: a later successful
filing, move, rename, removal or import Undo clears an older QR Undo for that
picture, and a failed later action leaves the older Undo usable. A QR action
after a filing is the newest.
The history is kept in memory only for the current Vault session. After the
app quits and starts again, or after switching the Vault, the history is gone:
`undo_filing` returns `undoUnavailable` with `Couldn't undo. The file has since
moved or changed, so it stays where it is.` and the paper stays where it is.
This first undo is separate from the 7-day / 100-operation journal history
planned for the later crash-safe filing task. Every refusal, including an
unknown id, an already undone operation or a paper with no operation, returns
`undoUnavailable` with that same message and moves nothing; the same code
applies when the file is gone, was moved or renamed outside Ligpit, or its
bytes no longer match the recorded SHA-256. Undoing a move or rename puts the
paper back in its previous drawer, year folder and name (with the usual safe
numbering and `restoredName: "changed"` when that name is taken), and restores
its previous date, store, item, reminder and notes. A turn made after the move
stays as it is. If the old year folder was created by the move and is now
empty, it is removed; drawer folders are never removed. The command is safe
for a double call, for undo right after `file_file`, `move_file` or
`rename_file` returns, for undo while another paper is being moved, and for
filing the same paper again after undo. Undo also puts back or removes the
money record written by filing; if the money record was changed by hand after
filing it is kept, while an automatic reading refresh is not a later change and
is restored exactly. A damaged or newer money record is left untouched while
the paper still returns to Inbox. If the undone filing supplied a shop's remembered
currency and no other filed paper still carries that answer, the shop asks
again, and a background fill job for that answer stops at its next check;
papers that were filled only from that answer follow the change or go back to
no currency in hundredths and ask again, while currencies read from the paper
or typed stay as they are. If the move back succeeds but the
index update fails, it returns
`indexFailed`; the file and metadata are already restored and the next start
shows the file correctly. Undo also reverses `qr_set_labels`, `qr_keep` and
`qr_not_code` for a code picture: the previous path, kind, labels, saved record
and search words return, with the usual safe numbering when the old name is
taken. A QR record changed after the command is kept and Undo is refused.

### `undo_import(ids)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `ids` | number[] | Index ids from one drop, from `import_paths` results. |

Result: `ImportUndoResult`.

```json
{ "removed": [12, 13], "stayed": [14], "message": "1 copy changed since the drop, so it stays where it is." }
```

One call takes back the copies made by a whole drop. Each copy's source path is
remembered for the current Vault session only. If the original is still at that
path with the same bytes, the copy itself is deleted and the original is left
alone. Otherwise an unchanged copy is moved to the Trash like a basket removal;
where the system offers no Trash, the copy stays where it is and the message
says so. The last copy of the bytes is never deleted outright. A QR record
written by that drop is removed or its previous bytes put back, and the OCR
reading saved for that copy is removed. The queue filling the automatic
`contains_sign_in_code` answer does not count as a later change, so Undo still
removes that record. Folders created by that drop (`QR
Codes`, its kind folder, `.ligpit/qr`, `.ligpit/ocr`) are removed only when
truly empty; folders that existed before the drop stay, even when empty.
Originals outside the Vault are never moved or changed. A copy whose bytes
changed since the drop stays where it is. For every copy that stays, its id is
listed in `stayed` and `message` gives the true reason: changed since the drop,
there is no Trash, or it could not be taken back. Records that are newer,
damaged or changed after the drop are left untouched. The history is kept only
for the current Vault session; unknown ids stay and are reported in `stayed`.

### `money_set_currency(id, currency?)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a filed paper. |
| `currency` | string or null | Three-letter ISO 4217 code, or `null` to clear the chosen currency. |

Result: none (`null` on the wire).

The record is rescaled to the new currency's decimal places using whole-number
arithmetic; a change that cannot be exact keeps the old total and places and
sets `amountNeedsCheck`. Choosing a non-null currency fixes the chosen
currency, so a later reading never replaces it, while a read amount still
follows the newest reading rescaled to that currency, together with its check
mark. A later reading fills in a missing amount while keeping the chosen
currency. It also records a new currency-choice time for that paper's
normalised shop in this folder for later papers, and sends the folder's
background money worker to fill older untyped papers for that shop that have
none and update papers whose currency came only from a shop answer, rescaling
their amounts by the same rule. Choosing the same currency again still records
a new answer time and sends the fill. The worker takes each paper's gates,
re-reads the record and shop, and writes only while the answer is still
current, the record still exists, its currency is not typed and it is either
marked as coming from a shop answer or still has no currency; a marked paper
with a typed amount keeps its amount, and a change of places that would lose
digits leaves it alone and marks it for check. A newer answer, Undo before
its turn, removing the record, a typed currency or closing wins, and remaining
work finishes on the next opening using the remembered answer. Choosing `null`
does not count as an answer: it clears the currency and its choice-time marker
without changing the record's source, and when there is no saved record it
changes nothing. It also sends marked papers of that shop back to no currency
with their amount in hundredths so they ask again. A read amount still follows
later readings, and a later reading may supply a currency again. A filed paper with no saved record starts
from its saved reading, just as `file_file` does; if its reading has not
finished, the record keeps the chosen currency and no amount, and the later
reading fills in the amount. Invalid codes return `invalidAmount` and change nothing. The
command takes the file gates for every index row with the same content hash in
ascending id order, then the content gate, then the shared folder lock, before
writing. Only filed papers can be changed; an unfiled paper with no saved
record returns `notFiled`.

### `money_get(id)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a paper. |

Result: `MoneyPaperView`.

Reads the paper's kind and money without changing the file, index or money
record. A damaged or newer money record is refused with `moneyFailed` or
`newerLigpit` and left untouched. Missing or removed papers return `notFound`.

### `money_set(id, totalMinor?, currency?, moneyDirection?)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a filed paper. |
| `totalMinor` | string or null, optional | Whole smallest units as text; an empty string removes the amount. Absent or null leaves it unchanged. |
| `currency` | string or null, optional | Three-letter ISO 4217 code; absent or null leaves it unchanged. An empty or unknown code is invalid. |
| `moneyDirection` | string or null, optional | `out`, `in` or `notPayment`; absent or null leaves it unchanged. |

Result: `MoneyPaperView` for the paper after the change.

Changes only the parts given and returns the paper's kind and money in the same
reply, so the window needs no second call. The command takes the same file
gates, content gate and folder lock as `money_set_currency`, and reads the
record under that lock. A damaged or newer money record is refused with
`moneyFailed` or `newerLigpit` and left exactly as it was; `fileChanged`
refuses when the file changed outside Ligpit. Invalid values return
`invalidAmount` before anything is written. Only filed papers can gain a
record: an unfiled paper with no saved record returns `notFiled`. A call with
no answer (`totalMinor`, `currency` and `moneyDirection` all absent or null)
never saves a record: it returns the current view without writing. A call
whose edits equal the current record also writes nothing.

Giving a total or a currency makes the record `typed` and marks the values
given or already typed; values that came from reading or backfill stay
untyped and still follow the newest reading. Giving a total sets it in the
currency's scale (or hundredths when there is no currency) and clears
`amountNeedsCheck`; giving an empty total removes it. Giving a currency alone
rescales the saved total by the same checked rule as `money_set_currency` and
can set `amountNeedsCheck` when the change is not exact. Giving only
`moneyDirection` changes the direction and marks the record typed without
fixing the amount or currency. Editing the amount alone never remembers a shop
currency; choosing a currency (a non-null `currency` when the record has one
after the edit) records a new currency-choice time for the paper's normalised
shop and wakes the background money fill, just as choosing through
`money_set_currency` does; marked papers of that shop follow the new answer,
and taking a chosen currency back sends them to the older answer or lets them
ask again. Remembering a shop follows the same shop and currency rules
documented under `suggest_file`.

Each successful write keeps one Undo snapshot per paper; a later change on the
same paper replaces the previous snapshot. The snapshot is kept in memory,
keyed to the paper id, content hash and Vault, and is dropped after `money_undo`
or when Ligpit restarts.

### `money_undo(id)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a paper changed by `money_set`. |

Result: `MoneyPaperView` for the paper after Undo.

Takes back the last `money_set` on this paper exactly: the previous money
record is restored, or the record written from nothing is removed. It takes
the same file gates and content gate, and refuses with `nothingToUndo` when
there is no snapshot for this paper in this Vault or with `fileChanged` when
the record is no longer the one `money_set` wrote. A refused Undo changes
nothing and keeps the snapshot. Restoring a record through Undo puts back the
shop's earlier state, so a remembered shop currency that came only from the
undone choice stops applying to later papers, and papers of that shop marked
`currencyFrom: "shop"` follow the older answer or go back to no currency and
ask again. Damaged or newer records are left untouched.

### `move_file(id, shelf, date?)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a filed paper. |
| `shelf` | string | One of `Receipts`, `Warranties`, `Bills`, `IDs`, `Medical`, `Important`. |
| `date` | string or null, optional | New local calendar date as `YYYY-MM-DD`; absent or null keeps the current date. |

Result: `FileResult`.

```json
{
  "file": {
    "id": 12,
    "path": "Bills/2025/2025-02-03_Acme-Hardware_claw-hammer-receipt.png",
    "filename": "2025-02-03_Acme-Hardware_claw-hammer-receipt.png",
    "sha256": "a1b2...",
    "bytes": 2048,
    "ext": "png",
    "shelf": "Bills",
    "year": 2025,
    "date": "2025-02-03",
    "store": "Acme Hardware",
    "item": "Claw Hammer",
    "dueDate": "2028-03-04",
    "reminderNote": "Keep the receipt",
    "state": "pending",
    "snoozedUntil": null,
    "ocrState": "done",
    "ocrEngine": "vision",
    "ocrDetail": null,
    "rotatedDeg": 0
  },
  "from": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png"
}
```

Moves a filed paper to another drawer and/or another year folder. The date
decides the year folder: changing the date moves the paper to the matching
`<Shelf>/<Year>/` folder, even within the same drawer; a date in the same year
updates the saved date and, when the date changed, any date at the front of the
name. When the date changes and the name starts with the paper's previous date
as `YYYY-MM-DD` followed by an underscore, that front part is replaced with the
new date in the same step, for example
`2026-03-14_Acme-Hardware_receipt.png` becomes
`2025-02-03_Acme-Hardware_receipt.png` when the date changes to `2025-02-03`
(even when the year stays the same). If the name starts with anything else,
including a different date someone typed, the name is left as it is. The
filename otherwise stays the same unless `rename_file` is used. One
`undo_filing` puts back drawer, date and name together. Missing shelf or year
folders are created non-destructively. Existing files are never overwritten: if the name is taken
in the destination folder (including names differing only in capitals,
trailing dots/spaces or Unicode normalization), the usual ` (2)`, ` (3)` suffix
is used. Saved notes, reminder, date, store, item, turn, OCR state and read text
follow the paper, and the index row keeps its id and search text. Calling
`move_file` with the same drawer and date returns the same file unchanged. A
file still in Inbox returns `notFiled` with `File this paper first, then move or
rename it.`; an unknown drawer returns `invalidShelf` and a bad date returns
`invalidDate`. Before moving, Ligpit checks the file is still inside the Vault
and has the same bytes as when it was filed. A changed file returns `fileChanged`
with `This file changed, so nothing was moved.`; a missing file returns
`fileMissing`; a link or path outside the Vault returns `outsideVault`; a synced
folder placeholder that is not downloaded returns `notDownloaded` with `This
file isn't downloaded yet. Download it and try again.`; a file held open by
another app on Windows returns `fileInUse` with `This file is open in another
app. Close it and try again.`; a read-only folder returns `moveFailed` with
`This file couldn't be moved. The folder can't be written to.`; any other move
failure returns `moveFailed` with `This file couldn't be moved. Nothing was
changed.` In every refusal the paper stays at its old path with its old notes,
reminder, date, index row and bytes. `metadataFailed` and `indexFailed` mean
the file moved but the saved record or index needs the next start's repair;
starting again puts the index and saved path right. A move or rename is
undoable for the current Vault session with `undo_filing(id)` and is one step
back; after a restart undo is unavailable and the paper stays where it is.

A picture filed under `QR Codes` cannot be moved here; the command returns `notPaper` with a plain message and nothing is changed.

### `rename_file(id, name)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a filed paper. |
| `name` | string | New display name; the extension is kept and the name passes the same safe naming rules as filing. |

Result: `FileResult` (same shape as `move_file`), with `from` the previous path.

```json
{
  "file": { "id": 12, "path": "Receipts/2026/Café facture.png", "filename": "Café facture.png", "rotatedDeg": 0 },
  "from": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png"
}
```

Renames a filed paper in place without changing its drawer, year, notes,
reminder, date, turn, OCR state or read text. The name is NFC-normalized,
forbidden characters and bidi controls are removed, Windows device names and
trailing dots/spaces are safely handled, the component is capped at 120
characters with the original extension kept, and the same no-clobber suffix
rules apply. Forbidden names return `invalidName` with `Enter a name for this
file.`; empty names do the same. A name differing only in capitals from the
paper's own name is a normal case-only rename; a name differing only in
capitals from another paper gets a suffix instead of overwriting it. The same
checks and errors as `move_file` apply: `notFiled`, `fileMissing`,
`outsideVault`, `fileChanged`, `notDownloaded`, `fileInUse`, `moveFailed`,
`metadataFailed`, `indexFailed`. A rename that only changes capitals of the
paper's own name is one atomic rename step. If the name belongs to another
file it gets the usual suffix, including on a case-sensitive disk; if the
system refuses that single capital-only step, Ligpit returns `moveFailed` with
`This file system can't change only the capitals of a name. Choose a different
name.` and leaves the old name in place instead of using a hidden temporary
name. It is undoable for the current Vault session with `undo_filing(id)`;
after a restart that history is gone.

A picture filed under `QR Codes` cannot be renamed here; the command returns `notPaper` with a plain message telling the person to use QR codes, and nothing is changed.

### `rotate_file(id, clockwise)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of a paper. |
| `clockwise` | boolean | `true` turns a quarter turn clockwise; `false` turns a quarter turn left. |

Result: `FileView`.

```json
{
  "id": 12,
  "path": "Receipts/2026/photo.png",
  "rotatedDeg": 90,
  "ocrState": "queued",
  "ocrDetail": null
}
```

Turns the view by a quarter turn in the saved record and index, wrapping
`0`, `90`, `180`, `270`. The original file's bytes and path never change. The
turn is saved as an optional `rotated_deg` field in
`.ligpit/metadata/<sha256>.json` (same record version 1); records without the
field load as upright `0`. The turn survives a restart and deleting the search
index; startup and rebuild read it back from the saved record. Page images turn
immediately and the page is read again the right way up. The old text stays in
the saved OCR record and search until the new reading finishes. A turn while a
reading is running discards a result made in the old direction and reads again,
so old-direction text is never saved after the turn. Locked PDFs keep
`needsPassword` and are not sent to reading. A rotated page is not an undo
step; undo of a filing or move leaves the current turn as it is. Errors:
`notFound`, `outsideVault`, `fileMissing`, `metadataFailed` with `This file's
details couldn't be saved.`, `indexFailed` with `This file's index entry
couldn't be updated.` (the saved turn is already on disk and the next start
repairs the index).

### `read_again(id)`

Arguments: `id` (number, index id of a paper).

Result: `FileView` of the paper, normally with `ocrState: "queued"` or
`"running"` until the new reading finishes.

```json
{
  "id": 12,
  "path": "Receipts/2026/photo.png",
  "ocrState": "queued",
  "ocrDetail": null,
  "rotatedDeg": 0
}
```

Asks Ligpit to read a paper again when it failed, found no text, only read some
pages, or read badly. It never replaces anything the person typed (store, item,
date, reminder, notes or filename stay as they are), and the old text stays in
the saved OCR record and search until new text is ready. Asking twice while the
file is already queued or running queues the reading once and returns the
current view. Saving new text updates every copy of the same bytes. A locked
PDF is refused with `needsPassword` and `This PDF needs its password.` and stays
`needsPassword`; `unsupported` returns `unsupported` with `Ligpit can't read
this type of file.`; a synced-folder placeholder waits without replacing text
and reports `ocrState: "waiting"` with the existing plain detail. Other errors:
`notFound`, `outsideVault`, `fileMissing`, `indexFailed`. Reading again is not
an undo step.

### `show_in_folder(id)`

Arguments: `id` (number, index id of a paper).

Result: no value (`null`).

Shows the paper's file selected in Finder (macOS) or Explorer (Windows). The
window sends only the index id and can never pass a path. Ligpit resolves the
index row inside the canonical Vault, refuses a missing file, a path outside
the Vault, a symbolic link or junction, or a link leading elsewhere (and a
directory with `notFile`), then starts the system program directly with
separate arguments and no shell. On macOS it runs `/usr/bin/open -R <absolute
file>`. On Windows it runs `explorer.exe` with one raw argument in the form
Microsoft documents, `/select,"C:\path with spaces\file.pdf"`; after the
inside-the-Vault check a verbatim canonical path is turned into the ordinary
form for Explorer only (`\\?\C:\...` becomes `C:\...` and
`\\?\UNC\server\share` becomes `\\server\share`). The started program is
waited for on a background thread so finished processes are reaped without
holding up the command. No window capability is added; the `default`
capability keeps exactly the permissions it has today. Errors: `notFound`,
`outsideVault`, `fileMissing`, `notFile`, and `showFailed` with `Couldn't show
this file in its folder.` when the system program cannot be started.

### `search(query)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `query` | string | Words to find in names and OCR text; empty returns `[]`. |

Result: `SearchResult[]` (up to 30), name matches weighted above OCR text.
Snippets are escaped text with only `<mark>` and `</mark>` highlight tags from
the index itself. An index failure returns `searchFailed`, never an empty list.

```json
[
  {
    "id": 12,
    "path": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "shelf": "Receipts",
    "year": 2026,
    "date": "2026-03-14",
    "snippet": "Total <mark>coffee</mark> 4.50",
    "matchedIn": "text",
    "nameMatch": false
  }
]
```

`matchedIn` is `name`, `text` or `nameAndText`. QR code pictures are also
found by their saved labels, kind and masked safe details (for example
`Sample Home`, `Wi-Fi` or `security: WPA`); passwords, keys and full payloads
are never searchable. No index schema version change is needed. Search itself
never opens saved QR records: the search words are updated when a QR picture is
imported, changed by a QR command or Undo, restored, rebuilt, or when the Vault
is opened. A record edited by hand outside Ligpit is picked up at the next
Vault opening or rebuild.

### `get_preview_text(id)`

Arguments: `id` (number).

Result: `PreviewText` for the "Show the text" panel.

```json
{
  "id": 12,
  "state": "done",
  "text": "ACME HARDWARE\nOFFICIAL RECEIPT\nTotal 12.00",
  "engine": "vision",
  "detail": null
}
```

For `noText` the text is empty; for `needsPassword`, queued, running, waiting,
failed or `unsupported` files the text is empty and `state`/`detail` show the
matching state.

### `get_page_image(id, page, maxPx)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of an image or PDF. |
| `page` | number | Zero-based page. Images have page 0 only. |
| `maxPx` | number | Longest edge cap in pixels, clamped to 1..3500. Zero is `invalidSize`. |

Result: raw PNG bytes (`ArrayBuffer` in the window; the Rust command returns a
Tauri byte response, never a URL). Images apply EXIF orientation and
`rotatedDeg`; PDFs render through PDFium at 250 DPI and then cap to `maxPx`.
HEIC uses the system decoder; when it is missing the command returns
`heicUnavailable` with the message `Install HEIF Image Extensions and HEVC Video Extensions from the
Microsoft Store to open this HEIC photo.` A locked PDF returns `needsPassword`.

```js
const bytes = await invoke("get_page_image", { id: 12, page: 0, maxPx: 1200 });
const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
```

### `get_page_count(id)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `id` | number | Index id of an image or PDF. |

Result: a number of pages, read without rendering any page. Images (JPEG, PNG,
WebP, TIFF, HEIC) have 1 page. A PDF returns its page count through the PDF
reader; a locked PDF returns `needsPassword` and an unreadable file returns
`unreadable`.

```json
2
```

### `shelf_summary()`

Arguments: none.

Result: `ShelfSummary[]` in drawer key order 1..6.

```json
[
  { "shelf": "Receipts", "key": 1, "count": 3, "lastFiledTitle": "2026-03-14_Acme-Hardware_receipt.png" },
  { "shelf": "Warranties", "key": 2, "count": 0, "lastFiledTitle": null },
  { "shelf": "Bills", "key": 3, "count": 0, "lastFiledTitle": null },
  { "shelf": "IDs", "key": 4, "count": 0, "lastFiledTitle": null },
  { "shelf": "Medical", "key": 5, "count": 0, "lastFiledTitle": null },
  { "shelf": "Important", "key": 6, "count": 0, "lastFiledTitle": null }
]
```

### `list_shelf(shelf)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `shelf` | string | One of the six drawer names. |

Result: `FileView[]` for filed papers in that drawer, newest year/date first.
An invalid shelf returns `invalidShelf`.

```json
[
  {
    "id": 12,
    "path": "Receipts/2026/2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
    "sha256": "a1b2...",
    "bytes": 2048,
    "ext": "png",
    "shelf": "Receipts",
    "year": 2026,
    "date": "2026-03-14",
    "store": "Acme Hardware",
    "item": "Claw Hammer",
    "dueDate": null,
    "reminderNote": null,
    "state": "none",
    "snoozedUntil": null,
    "ocrState": "done",
    "ocrEngine": "vision",
    "ocrDetail": null,
    "rotatedDeg": 0
  }
]
```

### `recent_filings(limit)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `limit` | number | Most papers to return; capped at 20. Zero or negative returns `[]`. |

Result: `FileView[]` of filed papers whose file still exists, newest filed
first, up to `limit`. Only papers in a drawer are included; Inbox papers and
undone filings are left out, and a row whose file is gone from disk is skipped.
The list is read from the index in one ordered query with a `LIMIT`: rows carry
`files.filed_at_us`, copied from metadata when a paper is filed, restored on
undo, and read back from `.ligpit/metadata/<sha256>.json` during startup
reconcile and index rebuild. Only the returned rows are checked on disk; if a
row's file is missing the next rows are asked for until the limit or the end.
The op reads no metadata files per paper.

`filed_at_us` is an ordinary optional field of the metadata record (serde
default, omitted when absent), in Unix microseconds. It syncs with the Vault
and survives restarts, rebuilds, renames and metadata migrations. A value that
is not a positive integer, is too large, or is more than 24 hours ahead of the
current clock is treated as unknown (`NULL` in the index and omitted from
metadata on the next write) and never stops filing, undoing, listing or
migrating. Within one session new filings get a strictly increasing value even
when the system clock moves back or forward, so newer filings stay first; a
bad far-future value therefore does not keep a paper on top across a restart.
Unknown values sort after timestamped papers, by file modified time then path.
Identical bytes in two drawers share one metadata record and its latest
`filed_at_us`; both existing copies appear in recent filings and, after
rebuild or reconcile, carry that same latest time with path as the tie-break.
The window's search "Recent" list before typing calls this with `limit: 6`.

### `qr_list()`

Arguments: none.

Result: `QrRecord[]` for records whose picture is still present in a `QR Codes`
folder, in vault path order and once per content hash. A picture placed in
`QR Codes` by hand is listed and never moved; a missing picture, a newer record
and a damaged record are left out or left alone. `QR Codes` is part of the
folder scan with no shelf, so its rows are absent from Inbox, all six drawer
lists and counts and recent filings, while rebuild and start-up repair give the
same codes back. The index schema stays version 3 and old folders open
unchanged without creating `QR Codes` or `.ligpit/qr`. A picture with an unknown
or plain-link code is filed when its words have no paper sign and either carry
a card or payment cue (including pay, bank, wallet, merchant and Filipino
payment words) or are only a very short name (at most two lines of 24
characters, no digits); money, date, phone, long-number and paper-word signs
always keep it in Inbox.

### `qr_open(sha256)`

Arguments: `sha256` (the code picture's content hash).

Result: `QrOpened`. The picture is read again every time from disk with the
current turn; saved labels and kind do not replace what the code holds. Every
code on the page returns its box, kind, labels, masked details, marks and link
preview. The picture's saved record is not changed and damaged or newer records
do not prevent reading the picture. A missing picture returns `notFound`.

### `qr_image(sha256, maxPx)`

Arguments: `sha256` and `maxPx`, with the same limits as `get_page_image`
(`1` to `3500`, clamped to the largest page edge; zero returns `invalidSize`).

Result: PNG bytes of the turned code picture, scaled to fit `maxPx`. Returns
`notFound` when the picture is missing and `unreadable` when it cannot be
decoded.

### `qr_open_link(sha256, code)`

Arguments: `sha256` and the zero-based `code` index in the `qr_open` list.

Result: nothing. The picture is read again and the code at `code` must hold an
`http://` or `https://` address; any other scheme, missing picture, out-of-range
code or unreadable picture returns `invalidLink` or the matching missing error
without opening anything. Opening only happens because the person pressed the
control; if the system opener fails it returns `openFailed` with the existing
message. The window never sends the address itself.

### `qr_set_labels(sha256, kind, personLabel, appLabel)`

Arguments: `sha256`, `kind` (one of the `QrKind` values) and optional labels.

Result: the saved `QrRecord`. Labels are trimmed and limited to 80 characters
with no hidden or control characters; a label containing a secret of that code
(Wi-Fi password, one-time secret, account number) returns `invalidLabel` and
nothing is changed. The picture is moved to `QR Codes/<Kind>/` with the safe
label filename using the normal no-overwrite move (a taken name gets ` (2)` and
so on), the record is saved, and the index row and search words are updated. A
damaged or newer record, or a missing picture, is refused with nothing moved.
If an older record lacks `contains_sign_in_code`, the save fills it from the
same full picture check: `true` or `false` only when that check worked and left
the field unknown when it could not check. On a failure at the move, record
write or index update, earlier steps are rolled back. Undo returns the previous name, folder, record, kind,
search words and row fields; a taken old name gets the usual safe number and
the restored record points at the new path.

### `qr_keep(id)`

Arguments: `id` (an Inbox picture row).

Result: `FileView` of the picture now filed under `QR Codes/<Kind>/`. Only an
Inbox picture can be kept; filed papers, non-pictures and already-filed codes
are refused with `notInInbox`, `notPicture` or `alreadyKept` and nothing is
touched. The picture keeps its safe filename, gets its kind/labels from the
picture when no valid record exists, including `contains_sign_in_code` from the
same full check (unknown when it could not read the picture), and gets a valid
saved record (a damaged or newer record refuses the call). The
index row and search words are updated.
Undo moves it back to Inbox and restores or removes the record and row fields.
A hand choice is not undone by rebuilding the index.

### `qr_not_code(id)`

Arguments: `id` (a picture filed under `QR Codes`).

Result: `FileView` of the picture now back in Inbox. The picture is moved with
the normal no-overwrite move, its valid saved record is removed when no other
indexed copy of the same bytes exists (otherwise the record stays), and its
index row and search words are updated. A filed paper or a picture not in
`QR Codes` is refused with `notInQrCodes` and nothing is touched. A damaged or
newer record is left byte for byte; the picture still returns to Inbox and
nothing about the record is overwritten. Undo moves the picture back and
restores the record and row fields. A hand choice is not undone by rebuilding
the index.

### `get_settings()`

Arguments: none.

Result: `SettingsView`.

```json
{ "vaultPath": "/example/Ligpit Vault", "mute": false }
```

### `set_mute(mute)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `mute` | boolean | New sound mute setting. |

Result: `SettingsView` (the saved settings, preserving the Vault path).

```json
{ "vaultPath": "/example/Ligpit Vault", "mute": true }
```

### `open_link(link)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `link` | string | The name `support` or `source`; never an address. |

Result: no value (`null`).

Opens exactly one fixed address in the system default browser through the
opener plugin from Rust: `support` opens
`https://github.com/sponsors/daydreamingprince` and `source` opens
`https://github.com/daydreamingprince/ligpit`. The addresses live in Rust; the
window never sends an address, and any other value returns `invalidLink`
without opening anything. The window has no opener permission, and only the
About screen's buttons call this command. Ligpit itself sends nothing over the
network. If the system cannot launch the browser the command returns
`openFailed` with the message
`Couldn't open your browser. You can copy the address.`, and the About screen
shows that sentence while keeping each address on screen to copy.

### `coming_up(today)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `today` | string | Local calendar date as `YYYY-MM-DD`. |

Result: `ReminderRow[]` of overdue papers and papers due within 30 days of
`today`, inclusive, overdue first and then by due date. A snoozed reminder
stays out until its snooze date. Papers are read from the index and only open
reminders have their saved details opened; no money record, QR record or saved
paper text is read. The old `reminders` table is not read. A paper whose
indexed path is missing is left out of the answer while one background search
for all missing papers looks through the open folders once; the caller's
thread never hashes papers. Files are compared by size with the size known
from the index before anything is hashed. When the paper is found, its path is
updated in saved details and the index under the usual gates, and it appears
on the next call. A missing paper is not searched again until the folder
changes or opens again.

### `list_reminders(today)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `today` | string | Local calendar date as `YYYY-MM-DD`. |

Result: `ReminderRow[]` of every open reminder, however far off, in the same
order as `coming_up`. There is no 30-day limit. A snoozed reminder stays out
until its snooze date. The same read rules apply: no money record, QR record
or saved paper text is read, and a missing paper is left out while the
background search runs.

### `set_reminder(sha256, dueDate, note)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |
| `dueDate` | string | Local calendar date as `YYYY-MM-DD`. |
| `note` | string or null | Optional short note; whitespace only is stored as `null`. |

Result: no value (`null`).

Sets the reminder to `pending` and clears any snooze and undo state for it.
The note is trimmed and limited to 8192 bytes. The paper is found through the
index by content; the folder is not scanned. If the indexed path is missing,
the paper's content is matched on disk at its new path and its saved path is
updated. When the reminder is new or its due date changes, its start time is
saved in the paper's details as `reminderOriginUs` (microseconds since the Unix
epoch, in the `extra` fields) using the session clock; a lead whose local 09:00
moment was already before that time stays silent forever, while later leads
announce normally and the paper still appears in Coming Up and the full list.
Changing only the note keeps the start time and any already announced leads.
The command takes all file gates for the hash in ascending id order, then the
content gate, then the Vault session's reminder lock, and updates the index so
drawer lists show the new date, note and state immediately. A damaged or newer
saved-details record is left untouched and returns `metadataFailed` or
`newerLigpit`. Errors return `invalidSha`, `invalidDate`, `invalidNote`,
`notFound`, `noVault` or `metadataFailed` with a plain sentence and no path or
paper text.

### `remove_reminder(sha256)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |

Result: no value (`null`).

Clears the reminder's due date, note and snooze, sets its state to `none` and
clears its notice mark. Takes the same gates and updates the index like
`set_reminder`. A paper with no reminder returns `noReminder`. Damaged or newer
saved details are left untouched.

### `snooze_reminder(sha256, until)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |
| `until` | string | Date after today as `YYYY-MM-DD`. |

Result: no value (`null`).

Sets an open reminder to `snoozed` until `until`; it reappears in Coming Up and
the full list on that date. `until` must be after today's local date. Takes the
same gates and updates the index like `set_reminder`, so a snooze during a
filing, move, rename or Undo cannot be overwritten. `until` today or earlier,
or an invalid date, returns `invalidDate`. A paper with no open reminder
returns `noReminder`.

### `done_reminder(sha256)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |

Result: no value (`null`).

Marks an open reminder `done` and clears its notice mark. It leaves the due
date and note in saved details and removes it from the lists. The undo state
is kept in the current Vault session only. Takes the same gates and updates
the index like `set_reminder`. A paper with no open reminder returns
`noReminder`.

### `undo_done(sha256)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |

Result: no value (`null`).

Puts back a reminder marked done in this Vault session, restoring its earlier
state and snooze date. Restoring is treated as the reminder coming into being
again: its start time for notices becomes the current session time, saved in
this computer's notice mark so the paper's restored details are left
untouched; leads whose moment already passed stay silent and later leads still
announce. After a restart, a still-`done` paper can still be put back as
pending or snoozed. Takes the same gates and updates the index. Returns
`nothingToUndo` when there is nothing to put back.

### `undo_snooze(sha256)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `sha256` | string | Content hash of a paper in the Vault. |

Result: no value (`null`).

Puts a snoozed reminder back to its earlier state, snooze date and notice mark
from this Vault session. Undo also resets the reminder's start time for
notices to the current session time in this computer's notice mark, leaving
the paper's saved details as restored, so a lead whose moment already passed
does not fire again; the notice mark keeps leads that already announced. The
undo state is dropped when another folder is opened or the app restarts.
Takes the same gates and updates the index. Returns `nothingToUndo` when there
is no snooze to undo.

### `get_reminder_settings()`

No arguments. Result: `ReminderSettings`:

```json
{
  "notices": false,
  "permission": "prompt",
  "times": {
    "bills": [{ "days": 3 }, { "days": 0 }],
    "warranties": [{ "days": 30 }],
    "ids": [{ "days": 90 }],
    "passports": [{ "months": 6 }],
    "medical": [{ "days": 7 }],
    "important": [{ "days": 7 }]
  }
}
```

Settings live in `reminder-settings.json` in the app data folder, never in
`settings.json`. Notices are `false` until the person turns them on. A missing
file returns the defaults without creating the file. A damaged, too large or
symlink file, or one saved by a newer Ligpit (`version` greater than 1), is
left untouched and returns the defaults with notices off. `permission` is
`granted`, `denied` or `prompt`; it starts as `prompt` for the run and changes
only when `request_notification_permission` is called, never at app start.

Times are per kind of paper. A lead is `{ "days": n }` or `{ "months": n }`;
`0` days is the day itself. Bills default to 3 days before and on the day,
Warranties 30 days before, IDs 90 days before, Passports 6 months before,
Medical and Important 7 days before. Passports are told from other IDs by the
paper's saved item text. Months are calendar months; a month without that day
uses its last day. Each kind accepts up to 16 distinct leads; days up to 3650
and months 1 to 120.

### `set_reminder_notices(notices)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `notices` | boolean | Whether notices are shown on this computer. |

Result: `ReminderSettings` after saving. Writes `reminder-settings.json`
atomically and never changes `settings.json`. Returns `settingsFailed` and
leaves the file untouched when it is damaged, too large, a link or from a
newer Ligpit. Turning notices on, whether for the first time or again after
they were turned off, marks every lead whose 09:00 moment has already passed
(including moments that passed while notices were off) as announced without
showing a notice; future leads still announce and the papers still appear in
Coming Up. Turning notices off clears the started flag for every folder
recorded on this computer, not only the open one, so whichever folder is
opened after the next turn-on marks reached leads silently too. This command
does not ask for system permission.

### `set_reminder_times(kind, before)`

Arguments:

| Argument | Type | Meaning |
| --- | --- | --- |
| `kind` | string | `bills`, `warranties`, `ids`, `passports`, `medical` or `important`. |
| `before` | `Lead[]` | Ordered list of leads for that kind. |

Result: `ReminderSettings` after saving. Only that kind's list changes.
Returns `invalidTimes` for an unknown kind, a repeated lead, more than 16
leads, days over 3650 or months outside 1 to 120, with nothing changed.
Returns `settingsFailed` for a damaged or newer file, leaving it untouched.

### `login_start_get()`

Returns `{ enabled }` read live from the computer's per-user login startup entry
every time it is called. The app keeps no saved copy of the switch. The window
calls this command each time the "When to tell you" panel opens. The frontend
uses only `login_start_get` and `login_start_set`; the autostart plugin's own
commands are never allowed in `capabilities/default.json`.

### `login_start_set(enabled)`

Returns `{ enabled }` with the live state the computer reports after the change.
Enabling adds one entry for the current user only, with no administrator
rights, and starts Ligpit with `--ligpit-hidden`. Disabling removes that entry
fully. If the computer refuses, the command fails with `code: "loginStartRefused"`
and message `"Your computer didn't allow that change."`; the switch then calls
`login_start_get` again and shows the real state. On a Mac the login state is
read from the system's status for the Launch Agent file: when the file is
there, only status 2 (`RequiresApproval`, turned off in System Settings) means
off; statuses 0, 1, 3, any unknown status and an unreadable status mean on.
When the file is not there, it is off. If the file is there with status 2 and
the person turns the switch on, the command does not rewrite the file; it
fails with `code: "loginStartNeedsApproval"` and message `"Ligpit is turned
off in System Settings. Turn it on under General → Login Items."` so the
person knows where to allow it. On a Mac the app must be in `/Applications` to
register: an app opened from a disk image or a translocated folder fails with
`code: "notInApplications"` and message `"Ligpit must be in Applications
first."` No install, update or first run adds the entry without a press of
this switch; on a normal open with the switch already on, a missing or stale
entry (app moved, replaced, or missing `--ligpit-hidden`) is repaired, and a
file turned off in System Settings is left alone.

### `window_visibility_get()`

Returns whether the main window is currently shown. When Ligpit starts at login
with `--ligpit-hidden`, it stays hidden and `window_visibility_get()` is
`false`; no window is shown, focused, or used to play a sound. The Vault opens
and notices run. A normal open always shows the window, including when a hidden
instance is already running (the reopen event and single-instance handoff call
the same show path). When the login switch is on, closing the window hides it
instead of quitting; the Mac keeps its Dock icon and Quit, and Windows shows a
notification-area icon with "Open Ligpit" and "Quit Ligpit". Quitting is never
held up. The first hide shows the system notice `"Ligpit is still running so
notices can reach you."` once, and only when notices are allowed; a marker file
`login-start-hint` in app data remembers it was shown.

### `request_notification_permission()`

No arguments. Result: `granted`, `denied` or `prompt`. This is the only place
that asks the system for permission; nothing asks at app start. On desktop
macOS and Windows the notification plugin reports permission as always granted
without prompting, so the answer is `granted`; a system that refuses shows
`denied` and no notice is shown while it stays denied. The answer is kept for
this run only.

## Phone Snap

Called only while `PHONE_SNAP` in `src/features/snap/switch.ts` is on. The wire
protocol between phone and computer is in `phone-snap-protocol.md`.

### `snap_start()`

Starts a session on one private address and returns `{ url, qrSvg, lanAddress,
addresses, port, expiresAt }`. Errors: `noNetwork`, `qrFailed`, `snapFailed`.
Starting again ends the session before it.

### `snap_report()`

`{ active, paired, receiving, refused, names }`. `receiving` is 0 to 1 while a
photo is coming in, else null. `refused` is `tooLarge`, `notPicture` or null.
`names` are the Inbox names of the photos this session added. `active` is false
once the session has expired or ended.

### `snap_stop()`

Closes the listener and forgets the session. Also run on a vault switch and on
quit.

## Notices and the timer

Each computer keeps notice marks in `reminders-notices.json` in its own app
data folder, not in the synced Vault. The file is version 2 with a `folders`
object keyed by a hex digest of the folder path; the folder path itself is
never stored. Each folder entry has `notices_started` and an `announced` map
from paper hash to a mark. A mark records the due date, which leads were
announced (`days:3`, `months:6` and so on), an old-mark flag, the last snooze
date announced, the date it was announced, only when the paper has no saved
start time the first-observed fallback start time, and for a reminder restored
by Undo on this computer the Undo start time, so 3 days before and the day
itself are separate notices and an old mark without a lead never causes a
second notice for the same day. Damaged or too-large mark files are
set aside as `reminders-notices.json.corrupt-<16 hex>-<8 hex>` and only the
newest three are kept; a newer version, link, folder or unreadable file is left
untouched and marks stay in memory for the run.

A lead's moment is its local 09:00 on the lead date. The paper's saved start
time is `reminderOriginUs` in its saved details, written when the reminder is
filed, set or given a new due date; it travels with the Vault folder and
survives an index rebuild. A reminder restored by Undo starts again at the
Undo session time, stored as that computer's start time in its notice mark so
the restored paper details are not rewritten. Leads whose moment is before the
reminder's start time are recorded as already accounted for without a notice
and stay silent forever, while later leads announce normally. If that saved
time is missing (for example a paper filed by an older Ligpit or one without
details), the first tick or notice-marks read uses its own clock time as the
fallback start time and stores it in that computer's notice mark; old leads
stay silent without a storm, while a future lead still announces, and
computers or rebuilds with no mark each make the same silent first
observation. If a saved, fallback or Undo start time lies more than one day
ahead of the present clock (for example a computer clock that was a year
ahead when the paper was filed and later corrected), the first tick or timer
check replaces it once with the present time in the notice mark only, never in
the paper's saved details; a start time exactly one day ahead is kept. This
keeps real later leads from being silenced forever, and the timer and tick
make the same correction. A reminder that existed before its lead's moment
still announces if the computer was off or asleep across that moment. When a
snooze ends, only leads whose moment has passed are marked announced; the
snooze gets one notice even if it ends on a lead morning, and later leads
including the day itself still come. Turning notices off clears
`notices_started` for every folder in the notice file, so turning them back on
uses the same silent backfill as the first turn-on for every moment that
passed while they were off, whichever folder is opened next and across app
restarts.

One decision function (`decide_paper`) decides whether a paper is announced
now, whether its mark changes quietly, and when it can next need attention;
both the tick and the timer's next-wake calculation call it, so the timer never
wakes for something a tick ignores and never sleeps past something a tick
would announce.

While a folder is open one timer thread sleeps until the next local 09:00
moment a lead or snooze can be due, and never more than an hour at a time so
computer sleep and clock changes are noticed. With notices off, or permission
denied, it waits without waking. It makes no per-second or per-minute polling
and stops promptly when the folder closes or changes. After a long break it
sends one summary notice instead of many. Notice text carries only each
paper's title and due date, never an amount, QR text, note or path. Notices
appear only while Ligpit is running. Starting at login and running with the
window closed follow `login_start_get`, `login_start_set`, and
`window_visibility_get` above.

## Updates

In-app updates use the updater plugin only inside the Rust core. The window
has no updater plugin permission, no new capability and no CSP change: it calls
the narrow commands below and never passes an address, version, file path or
signature. The app keeps its update settings in its own `settings.json`, never
in the Vault: `updates_checking` (off until the person says yes, and missing,
damaged or unreadable settings mean off), `updates_asked`,
`updates_last_checked`, `updates_last_attempt_day`,
`updates_first_opened_day`, `updates_next_open` and
`updates_installed: { version, date }`. All read-change-write updates of
those settings happen under one shared lock and never across a network wait, so
turning checking off or choosing another Vault folder during a look is kept.
A saved day later than today is written back as today, so looks resume
tomorrow.

The only update address in a released app is
`https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json`.
Requests carry only the plain `User-Agent: Ligpit` and `Accept: application/json`;
there are no cookies, identifiers, telemetry or paper data. The list is read
with a fixed size cap (256 KiB) and a 20 second limit; a redirect to http or
another site is refused. Downloads come only from
`https://github.com/daydreamingprince/ligpit/releases/download/...` on
`github.com` plus GitHub's own release-asset redirects, with a 300 MiB size
cap. A download has a 30 second silence limit (not a whole-file time limit) and
Stop acts within a second even when no bytes arrive. Only one download runs at
a time, and a stopped download never saves its file. Progress is our own
`update-progress` event with byte counts only.

The public key is in one place, `plugins.updater.pubkey` in
`src-tauri/tauri.conf.json`. It is the placeholder
`LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET` until the owner sets the real key; while it
is unset or empty, updates are unavailable and automatic looks never ask.
Every package must pass the built-in signature check and be strictly newer
than the running version; a wrong, incomplete or tampered file is thrown away
and nothing is changed. The verified file and its small metadata are kept in
the app's own folder (`updates/pending.pkg` and `updates/pending.json`), not in
the Vault, and the signature is checked again before install. A kept file for
the same or an older version than the running Ligpit (for example after a
manual update) is dropped silently at the next opening and never offered.
Release notes from `latest.json` are plain text tokens only, never parsed as
links, markup or script, and are limited to 20,000 bytes.

### `update_state()`

No arguments. Result: `UpdateSnapshot`:

```json
{
  "checking": false,
  "asked": false,
  "lastChecked": null,
  "lastAttemptDay": null,
  "firstOpenedDay": "2026-12-25",
  "installed": null,
  "cached": null,
  "nextOpen": false,
  "currentVersion": "0.1.0",
  "platform": "macos",
  "available": true,
  "canReplace": true
}
```

`checking` is true only when the saved switch is on and the built-in key is
configured. `installed` is the one-time "Updated to" marker for the running
version; a marker for another version is cleared. `cached` is the verified
kept update `{ version, date, notes }`, and `nextOpen` is true only while a
newer kept file is waiting for the next opening. On first call it saves
`firstOpenedDay` as today; saved days in the future are corrected to today and
a stale or older kept file is removed silently. `canReplace` reports the
macOS Applications/disk-image/translocation/writable-folder check before any
download.

### `update_answer(yes)`

Argument `yes: boolean`. Saves `updates_asked = true` and the switch; a `yes`
also makes the daily look eligible. Returns `unavailable` while the key is
unset or settings cannot be saved.

### `update_set_checking(on)`

Argument `on: boolean`. Changes the saved switch (marking the question asked).
Turning it off while a daily look is running prevents that look from bringing
out a slip; a failed daily look stays quiet on the desk. Returns `unavailable`
while the key is unset.

### `update_mark_asked()`

No arguments. Saves that the one question was shown, so it is never asked
again. Returns `unavailable` while the key is unset.

### `update_check_daily()`

No arguments. Result: `UpdateCheckReply`:

```json
{ "attempted": true, "result": "found", "release": { "version": "0.2.0", "date": "2026-12-25", "notes": "..." }, "at": "2026-12-25T09:00:00+08:00" }
```

The lowest gate before any automatic request: it does nothing when the saved
switch is off, settings are missing/damaged/unreadable, the key is unset, a
look already tried today, or a saved day is in the future (that day is written
as today and the next try waits for tomorrow). `result` is `skipped`, `found`,
`newest`, `failed` or `unavailable`. A look turned off while it was out
returns `skipped` and saves no new answer; a failed daily look is silent on the
desk and only About says so. It never asks the question and never saves a
package.

### `update_check_now()`

No arguments. Same reply shape. An explicit look is allowed while the switch
is off but not while the key is unset; its answer still comes back to About.
It still uses the one fixed address and the same manifest limits.

### `update_download()`

No arguments. Uses the release the core already found from the fixed manifest;
the page cannot supply an address, version or file. If there is no release in
memory (for example after the kept file was thrown away), it looks again first
with the same explicit check and then downloads. It refuses with
`cannotReplace` before any request when macOS cannot replace this copy. It
returns `ReleaseView` `{ version, date, notes }` after the package passes the
built-in signature and version checks and is saved atomically in the app's own
folder. Only one download may run; a second returns `busy`. `Stop` cancels it
within a second even with no bytes arriving; a stopped or failed download
never saves and clears only its own cancel switch. Errors are `unavailable`,
`cannotReplace`, `busy`, `offline`, `stopped`, `badFile`, `diskFull`,
`storage` or `noUpdate`; a full disk is reported only for a real full-disk
error, and a save error is not reported as a bad file check.

### `update_stop()`

No arguments. Sets the cancel switch for the one running download; returns
`{}`. It never clears a newer download's switch.

### `update_choose_next_open()`

No arguments. Requires a verified, newer kept file; saves
`updates_next_open = true`. Returns `noUpdate` when no kept file exists and
`unavailable` while the key is unset.

### `update_clear_next_open()`

No arguments. Saves `updates_next_open = false`. Returns `{}`.

### `update_install()`

No arguments. First refuses with `papersBusy` while a paper is being read or
queued to be read now, imported, moved or saved (waiting cloud or
reader-unavailable files are not busy). It checks the kept file's signature
and signed version again, writes the `updates_installed` marker (and clears
`updates_next_open`), closes the Vault and reading queue exactly as Quit does,
removes the kept file and runs the platform installer. On Windows this starts
the passive per-user NSIS installer and closes Ligpit once it starts; on macOS
the bundle is swapped and Ligpit starts itself again. On failure the marker is
undone, the kept file is restored, the same Vault session is reopened so the
desk keeps working, and `installFailed` (or `openFailed` if only the restart
failed) is returned with a plain sentence for the slip. On success the app
exits; the new version shows "Updated to X" once.

### `update_install_next_open()`

No arguments. Result: `NextOpenReply`:

```json
{ "status": "notSet", "release": null }
```

`status` is `notSet` (no next-open choice, or a kept file same/older than the
running version was dropped silently), `discarded` (the kept file was
incomplete or changed and was thrown away), `papersBusy` (retry when the desk
is quiet), `cannotReplace` (keep the file but cannot replace here) or
`installing`. When it installs, it does the same check, marker, close, swap
and rollback as `update_install`.

### `update_ack_installed()`

No arguments. Clears the one-time `updates_installed` marker after the stamp
was shown; returns `{}`.

### `update_open_download_page()`

No arguments. Opens the fixed download page
`https://github.com/daydreamingprince/ligpit/releases/latest`; the page cannot
pass a URL. Returns `openFailed` if the browser could not be opened.

### Local trial builds only

A released build never honours a local update address or key. Only a build
compiled with the Cargo feature `update-trial` accepts the loopback-only
variables `LIGPIT_UPDATE_TRIAL_ENDPOINT` and `LIGPIT_UPDATE_TRIAL_PUBLIC_KEY`,
and only a copy with the trial identifier `app.ligpit.desktop.trial` is used
by `scripts/try-update.sh`. Tests prove the feature-off build ignores those
variables and still uses the fixed https address. The trial script builds
nothing, serves the newer app from 127.0.0.1 to a temporary copy of the older
app with its own HOME, app data and Vault, and never touches
`/Applications/Ligpit.app`, the owner's settings or the real Ligpit folder.

## Events

### `window-visibility`

Sent to the window with a boolean payload when the main window is hidden
(`false`) or shown again (`true`). While `false` the window does not draw or
run animations, and its sound listeners are stopped until it is shown again.

### `ocr-progress`

One event name carries typed OCR progress to the window. Totals always describe
the current queue batch. `files` lists only the files that are new or whose
state or detail changed since the previous event; removed entries are not sent
because a new batch replaces the list. The event sent when a session opens
carries the totals and an empty `files` list; when a new batch starts after an
idle queue, its new files appear in `files`. The window should read `list_inbox`
for the current per-file states and apply these updates on top.

```json
{
  "files": [
    { "relPath": "Inbox/photo.png", "state": "done", "detail": null }
  ],
  "total": 50,
  "completed": 14,
  "running": 2,
  "queued": 34,
  "waiting": 0,
  "failed": 0
}
```

`files[].state` is one of `queued`, `running`, `done`, `partial`, `noText`,
`needsPassword`, `waiting`, `failed`. During a large batch the event is emitted
at most about ten times a second plus one final update after the last change,
so the last state is always delivered. Event queue entries are relative paths;
no absolute path or document text is included. The tiny first-photo warm-up
never appears in these events and has no command.

### `update-progress`

Our own download event with byte counts only; it carries no version, URL,
path or document data. `total` is null when the server does not give a size.

```json
{ "received": 12345, "total": 1048576 }
```

`received` grows as verified bytes arrive; a stopped or failed download stops
sending it. The event is emitted by the Rust core, not by the updater plugin.

## Startup notes for the window

On startup the app removes leftover `index.sqlite3.stage-*` and
`index.sqlite3.previous-*` files from an interrupted switch, leaves every other
file in app data alone, reads settings and opens the saved Vault. Every start
compares the Vault with the index by path, size and modified time: it hashes
only new or changed files, keeps the row id of a renamed file with the same
content, removes rows for files that are gone, and queues new files for reading.
It also compares metadata and OCR records in `.ligpit` with the index and
updates rows when store, date, due date, state, notes, turn (`rotated_deg`) or
text changed on another computer, without opening unchanged files. Files not downloaded from a cloud
folder are never opened. File types Ligpit does not take are listed and
searchable by name with `ocrState: "unsupported"` and are never sent to reading.
If the saved Vault folder is missing (for example an unplugged drive),
`vault_status` reports `missing` with `code: "vaultMissing"`, settings are kept,
the index is left alone, and no new empty Vault is created. Startup work runs
off the main thread so the window stays responsive; closing a session stops its
queue and progress thread and closes its index connection without waiting for a
long reading to finish, so running calls do not keep the index file open. The
macOS Vision helper starts on the first reading, is reused for the session, and
exits when its stdin closes; quitting or switching the Vault does not wait for
a helper timeout.

When opening a Vault, existing read and backfill money records follow a saved
reading that is newer than the money record; typed or confirmed values stay
fixed. A money record whose currency came only from a remembered shop answer
is marked with the optional field `currencyFrom: "shop"`; a record without it
is treated as read from the paper and is not changed by shop answers. Marked
papers follow the shop's current answer, or go back to no currency in
hundredths when the answer is gone. A changed OCR check header without changed words is not a newer reading
and keeps the OCR file's old time, so opening an unchanged folder does not
rewrite money records. An update interrupted by closing finishes on the next
opening. A typed money record left behind because an older Ligpit moved a
paper's details to a new content hash without moving the money record is
copied to the new hash with `amountNeedsCheck: true`; the old record stays
untouched, and nothing is copied when two papers or two records could own the
same path. QR records are never recovered this way. A changed picture at the
same path may hold a different code, and copying the old record would show the
old person's name or details on someone else's code. A changed code picture is
read afresh; its old label or details stays with the old record and is not
moved to the new code, which is the safer loss.
