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
| `notFound` | No indexed file has that id. |
| `outsideVault` | The resolved file is outside the Vault or a link to the outside. |
| `fileMissing` | The indexed file is no longer on disk. |
| `vaultChanged` | The Vault changed while the call was running. Try again against the current Vault. |
| `notFile` | The path is not a regular file. |
| `shelfRequired` | `file_file` was called without a drawer. |
| `invalidShelf` | The drawer is not one of the six. |
| `invalidDate` | A date was not a real `YYYY-MM-DD` date. |
| `metadataFailed` | The file's metadata could not be saved. |
| `moveFailed` | The file could not be moved and is still in Inbox. |
| `indexFailed` | The index could not be read, rebuilt or updated. |
| `undoUnavailable` | No active filing matches the id, or the filed file has since moved, been renamed or changed, so it stays where it is. |
| `invalidLink` | `open_link` was called with a name other than `support` or `source`. |
| `openFailed` | The system could not open the default browser. |
| `readFailed` | A file's text could not be read. |
| `invalidSize` | `maxPx` was zero. |
| `needsPassword` | The PDF needs its password before it can be shown. |
| `pageOutOfRange` | The page is outside the file. |
| `tooLarge` | The file is too large to show. |
| `pdfUnavailable` | The bundled PDF library is unavailable. |
| `heicUnavailable` | Install HEIF Image Extensions from the Microsoft Store to open this HEIC photo. |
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
sentence, such as `Install HEIF Image Extensions from the Microsoft Store to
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
  "message": null
}
```

`status` is one of:

- `imported` — a new copy is in Inbox and indexed.
- `duplicate` — the same bytes are already in the Vault; `duplicateOf` and
  `path` point at the existing copy. Nothing new is copied, lost or overwritten.
- `alreadyInVault` — the source path is already inside the Vault; `path` is its
  relative path and nothing is copied.
- `notAdded` — the source was not copied; `code` and `message` give a plain
  reason. Codes: `notFound`, `readFailed`, `link`, `folder`, `notFile`,
  `notDownloaded`, `emptyFile`, `unsupportedType`, `tooLarge`,
  `changedDuringCopy`, `copyFailed`, `indexFailed`.

If the copy into Inbox succeeds but the index insert fails, the result is
`imported` with `path`, `sha256` and `bytes` set, `id` null, `code`
`indexFailed` (or `vaultChanged` when a switch closed the index), and the plain
message `This file is in Inbox and will be indexed when the index is rebuilt.` A duplicate drop of the same content reports the
existing copy as `duplicate` and does not copy again, even when several drops
arrive at once.

### `FileEdits`

```json
{
  "shelf": "Receipts",
  "date": "2026-03-14",
  "store": "Acme Hardware",
  "item": "Claw Hammer",
  "filename": "2026-03-14_Acme-Hardware_claw-hammer-receipt.png",
  "dueDate": null,
  "reminderNote": null
}
```

Every field is optional on the wire. `shelf` is required by `file_file`. An
absent `date`, `store`, `item` or `filename` uses the suggestion; an empty
string clears an optional value or falls back to the suggested date/name.
`filename` is always passed through the same safe naming rules as suggestions.
The year folder comes from the chosen date.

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
`Syncthing` (the setup note data). The folder is never rejected for being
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
are made into `Vault/Inbox` through the safe copy helper; originals are never
moved or changed. Accepted extensions: PDF, JPEG/JPG, PNG, WebP, TIF/TIFF and
HEIC. Images over 64 MiB and PDFs over 128 MiB, empty files, folders, links,
unsupported types, cloud files that are not downloaded, and files already in
the Vault each get a plain result and never stop the other paths. Locked PDFs
are indexed as `needsPassword`. HEIC is accepted on every system; when the
system decoder is missing the row stays queued and reports `waiting` with a
plain `ocrDetail`. OCR starts in the background and is not awaited.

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
    "message": null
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
    "message": "Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files."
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
    "ocrDetail": "Install HEIF Image Extensions from the Microsoft Store to open this HEIC photo.",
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
  "altDate": null
}
```

`docKind` is `receipt`, `warranty`, `bill`, `id`, `medical`, `letter` or
`unknown`. `doubtfulFields` names fields to check (for example `date`,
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
the new row by content hash. Calling `file_file` twice quickly files once: the
second call returns the same filed file with `from` set to the new path.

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

Undo works for any filing from the current Vault session in the order chosen,
not only the last one, and the history is kept in memory until a Vault switch
forgets it. This first undo is separate from the 7-day / 100-operation journal
history planned for the later crash-safe filing task. Every refusal, including
an unknown id or an already undone filing, returns `undoUnavailable` with
`Couldn't undo. The file has since moved or changed, so it stays where it is.`
and moves nothing; the same code applies when the filed file is gone, was moved
or renamed, or its bytes no longer match the recorded SHA-256. The command is
safe for a double call, for undo right after `file_file` returns, for undo while
another paper is being filed, and for filing the same paper again after undo.
If the move succeeds but the index update fails, it returns `indexFailed`; the
file and metadata are already restored and the next start shows the file
correctly.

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

`matchedIn` is `name`, `text` or `nameAndText`.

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
`heicUnavailable` with the message `Install HEIF Image Extensions from the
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

## Events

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

## Startup notes for the window

On startup the app removes leftover `index.sqlite3.stage-*` and
`index.sqlite3.previous-*` files from an interrupted switch, leaves every other
file in app data alone, reads settings and opens the saved Vault. Every start
compares the Vault with the index by path, size and modified time: it hashes
only new or changed files, keeps the row id of a renamed file with the same
content, removes rows for files that are gone, and queues new files for reading.
It also compares metadata and OCR records in `.ligpit` with the index and
updates rows when store, date, due date, state, notes or text changed on another
computer, without opening unchanged files. Files not downloaded from a cloud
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
