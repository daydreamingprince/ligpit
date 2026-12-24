# Real v0.1.0 folder

`Vault/` was created by the real `v0.1.0` code (tag `v0.1.0`, commit
`f490763`) in a detached git worktree under `/tmp`, not by present code and
not by hand-editing the JSON. All app data, settings, sources and pretend
Trash were in temporary folders. The folder is 96 KB and contains only
invented papers and invented text.

The temporary test driver used the real `v0.1.0` `AppState` and filing
commands, a deterministic OCR engine that derives invented receipt text from
the first pixel of a 16x16 synthetic PNG, and this sequence of operations:

1. Import six invented PNGs (seeds 201, 202, 203, 204, 205, 206).
2. File seed 201 in `Bills/2026` as `kettle.png`, invented store
   `Corner Shop`, item `Invented Kettle`, date `2026-03-01`, due
   `2027-03-01`, note `Invented reminder A`, then rotate clockwise once.
3. File seed 202 in `Receipts/2026` as `ladder.png`, invented store
   `Acme Hardware`, item `Invented Ladder`, date `2026-03-02`, due
   `2027-04-15`, note `Invented reminder B`, move it to `Warranties/2026`
   with date `2026-04-02`, then rename it to `ladder-warranty.png`.
4. File seed 203 in `IDs/2026` as `passport.png`, invented store
   `Example Office`, item `Invented Passport`, date `2026-05-03`, then
   undo the filing and file it again in `Medical/2026` as
   `passport-again.png` with date `2026-06-03`, due `2027-02-03`, note
   `Invented reminder D`.
5. File seed 204 in `Important/2026` as `letter.png`, invented store
   `Example Post`, item `Invented Letter`, date `2026-07-04`, due
   `2027-01-05`, note `Invented reminder C`, remove it with the basket
   through a pretend Trash, then restore it.
6. File seed 205 in `Medical/2026` as `fan.png`, invented store
   `Corner Shop`, item `Invented Fan`, date `2026-08-05`, then rotate
   counterclockwise once.
7. Leave seed 206 in `Inbox/f206.png`.
8. Rebuild the index with the real `v0.1.0` code and copy only the resulting
   Vault folder here.

Because `v0.1.0` had no money or QR records, this folder has none. The test
`checked_in_v010_folder_opens_with_its_invented_papers_and_details` copies it
to a temporary folder, opens it with present code, and checks the six papers,
their invented details, reminder states, rotation, unchanged bytes and
unchanged metadata records.
