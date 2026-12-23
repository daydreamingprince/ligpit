# Take a paper off the desk

Branch `daydreamingprince/remove-paper`. Window only; `src/dev/fakeCore.ts` imitates the core.
**Do not ship it before the core has the three commands below.** Without them "Remove…" only says it could not remove.

## Where it is
| Place | Action |
|---|---|
| Waiting paper on the desk | "Remove…" under the paper, far from "File it" |
| Filed paper in a drawer | "Remove…" at the foot of its card, apart from the other actions |
| Large view | "Remove…" under the file name, away from Close |
| See all | "Remove…" at the top right, for the marked paper |

- Keys: **R**, or forward Delete (Fn+delete on a Mac laptop). Both only ask. Neither is Enter, and the Mac delete key above Return does nothing. They do nothing while the Keys card or a sheet of folder notices (`.fn-sheet`) is open.
- The question opens with the keyboard on "Keep it", so Enter keeps the paper. Held keys and double clicks remove nothing. Once the answer is yes, it cannot be called off; Undo takes it back.
- Undo (⌘Z or Ctrl Z, and the slip) puts it back. It is one step deep: after removing two papers, Undo returns the second only, and the next Undo takes back a filing. The first is still in the Trash.
- A paper being read can be removed; the question says the reading stops.
- A second identical copy: the question says it stays with the same details.

## Two directions
- **A, wooden basket** (chosen by the owner): a honey wood basket slides in from the left, above the ledge so the folder-notices tag stays clear. The paper drops between its back and front halves, so it is never cut off. Undo brings the same picture back out. It covers part of the waiting pile for about a second.
- **B, lifts away**: `direction-B-lift-*.png`. Quicker and quieter, but it crosses the next paper and reads like deleting for good.

Reduced motion shows neither. To try B: `data-away="lift"` on `<html>` (`src/features/remove/away.ts`).

## Every sentence ("Trash" reads "Recycle Bin" on Windows)
- Remove…
- Remove {title} (screen reader name)
- Remove this paper?
- Ligpit’s copy goes to the Trash. The file you added it from is not touched.
- Ligpit did not copy this file in, so it may be the only one. The file itself goes to the Trash.
- Another copy of this paper stays in Ligpit, with the same details.
- Ligpit is still reading this one. Removing it stops the reading.
- Move to Trash
- Keep it
- Close
- Ligpit can’t remove this
- There’s no Trash on this drive, so nothing was removed. The file is where it was.
- Copy moved to the Trash.
- File moved to the Trash.
- Put back.
- Put back as {name}, because the old name was taken.
- This file isn’t there any more, so there was nothing to remove.
- Ligpit couldn’t remove this. Your file is unchanged.
- Ligpit couldn’t put it back. Look for it in the Trash.
- Keys card: "Removing", "Remove a paper (asks first)"

## What the core must do
Exact names and answers, as `src/lib/ipc.ts` calls them and `src/dev/fakeCore.ts` answers them. Errors are `{ code, message }`.

```ts
invoke('removal_check', { id }) -> { name: string; onlyCopy: boolean; otherCopies: number; reading: boolean; canTrash: boolean }
invoke('remove_file',   { id }) -> { file: FileView }
invoke('restore_removed', { id }) -> { file: FileView; restoredName: 'original' | 'changed' }   // UndoResult
```
Codes the window tells apart: `noTrash` (remove_file), `fileMissing` and `notFound` (removal_check, remove_file). Any other code gets the general sentence. Any error from restore_removed says it could not be put back.

**`removal_check({ id })` → `{ name, onlyCopy, otherCopies, reading, canTrash }`** (changes nothing)
- `onlyCopy`: false only if Ligpit recorded that it copied this file in. The core must record that at import. With no record (found in the folder, or added by an older version) it is true.
- `otherCopies`: other files in the folder with the same SHA-256.
- `reading`: queued or being read.
- `canTrash`: false if the drive holding the file has no Trash or Recycle Bin.
- Errors: `notFound`, `fileMissing`, `vaultMissing`.

**`remove_file({ id })` → `{ file }`** (the `FileView` as it was, filed or waiting)
- Stop reading it, then move only the file inside the Ligpit folder to the system Trash. Never unlink, never fall back to deleting, never touch the original elsewhere.
- No Trash: error `noTrash`, nothing changed. Check again here, not only in `removal_check`.
- Keep the details record (it is shared by identical copies and needed for Undo). Drop the file from the Inbox list, drawers, counts, recent and search.
- Once the file is in the Trash, answer success even if the index could not be updated; repair it at the next scan. The window tells the person the file is unchanged on any error.
- Remember where the Trash put it.
- Mac: `NSFileManager trashItemAtURL:resultingItemURL:` and keep the resulting URL.
- Windows: `IFileOperation` with `FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE` and a progress sink that refuses the delete unless the item will be recycled. Some network and removable drives otherwise delete for good. Verify this on a real network share and a USB stick.

**`restore_removed({ id })` → `{ file, restoredName }`**
- Move that exact item back. If the name is taken, add a number and answer `changed`. A paper that was being read is queued again.
- Error `undoUnavailable` if the Trash was emptied or the item is gone.

## Small hooks outside `src/features/remove`
`App.tsx`, `ipc.ts`, `deskStore.ts` (`takenOff`, `broughtBack`, Undo order), `Paper.tsx`, `FiledSentence.tsx`, `Preview.tsx`, `WaitingGrid.tsx`, `keys.ts`, the fake core and two dev scenes (`remove-only`, `remove-no-bin`).

## Not checked
- Nothing has run against a real Trash or on Windows.
- The full browser visits were not run.
- On the desk the paper is a little smaller, to make room for "Remove…".

## Proposed CHANGELOG line
- Remove a paper: it goes to the Trash or Recycle Bin, and Undo puts it back.
