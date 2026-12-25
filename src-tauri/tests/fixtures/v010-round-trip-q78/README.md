# Real v0.1.0 folder with money, QR, past and damaged records

`Vault/` was created by the real `v0.1.0` code (tag `v0.1.0`, commit
`f490763`) in a temporary folder under `/tmp`, using the app's own commands
and a deterministic OCR engine. All names, numbers and codes are invented.
The folder is about 31 KB and contains only invented papers and text.

The temporary driver made this sequence with the real `v0.1.0` `AppState`:

1. Import an invented bill PNG, file it in `Bills/2026` as
   `invented-bill.png`, store `Corner Shop`, item `Invented Kettle`, date
   `2026-08-08`, due `2027-04-04`, note `Invented bill reminder`.
2. Import an invented receipt PNG with an accented name, file it in
   `Receipts/2025` as `reçu-été.png`, store `Acme Hardware`, item
   `Invented Ladder`, date `2025-09-09`, due `2025-12-31` (in the past),
   note `Invented past reminder`.
3. Import an invented locked PDF, file it in `Important/2026` as
   `locked-passport.pdf`, store `Example Office`, item `Invented Locked
   Passport`, date `2026-07-04`, due `2027-07-04`, note `Invented locked
   reminder`.
4. Leave an invented Wi-Fi QR picture in `Inbox/invented-code.png` (v0.1.0
   kept it as an ordinary picture).
5. File an invented plain text code card picture in `IDs/2026` as
   `plain-code-card.png`, store `Invented Code Store`, item `Invented Plain
   Code Card`, date `2026-03-04`.
6. Import an invented hand-moved picture, file it in `Receipts/2024` as
   `hand-moved.png`, store `Sample Clinic`, item `Invented Hand Moved`, date
   `2024-05-05`, due `2027-11-05`, note `Invented moved reminder`, then move
   the file by hand in Finder to `Warranties/2024/hand-moved-in-finder.png`
   (the metadata still says `Receipts/2024/hand-moved.png`, as v0.1.0 left
   it).
7. Leave an invented PDF in `Inbox/src-fixture-inbox.pdf` and a damaged
   invented picture whose metadata file was truncated part way through (it
   has no details or reminder).
8. Rebuild the index with the real `v0.1.0` code and copy only the resulting
   Vault folder here.

The tests in `src-tauri/tests/q78_round_trip.rs` copy this folder to a
temporary place, open it with present code through an invented old settings
file (`mute` true, larger text), and check that:

- present code shows all eight papers with the invented details and reminder
  states; the locked PDF says it needs its password;
- four filed papers get money records filled from the old readings
  (`1250.00`, `420.50`, `780.00`, `199.00` PHP); the damaged paper gets an
  empty filed record, the locked PDF and the two Inbox papers get none;
- the four reminders (including the past one) are listed; the damaged
  metadata file is reported once as unreadable and left on disk untouched;
- the hand-moved paper's metadata path catches up while old user papers stay
  byte for byte the same;
- using present code (typed amount, unknown-currency answer, finished and
  snoozed reminders, kept Wi-Fi QR picture with labels, a new filed paper and
  Undo, updates checking on) keeps the old settings keys, and a later
  old-style move is followed by the money record when present code opens the
  folder again.
