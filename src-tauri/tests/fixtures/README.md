# OCR and PDF test fixtures

All fixtures are synthetic, created for these tests with invented names and no
personal data.

- `locked.pdf` is a small password-protected PDF with one page. It is used to
  check that a locked PDF reports `NeedsPassword`.
  - User password: `ligpit-open`
  - Owner password: `ligpit-owner`
  - Encryption: standard security handler, revision 2, 128-bit RC4 (PDF 1.5)
  - Generated once with `lopdf` 0.48 by building a one-page Helvetica PDF with
    the text `Ligpit synthetic locked PDF`, setting fixed trailer `/ID` values
    (`ligpit-fixture1` and `ligpit-fixture2`), encrypting it with
    `EncryptionVersion::V2` and saving it as `tests/fixtures/locked.pdf`.
- `receipt.png` (900x700) is a synthetic receipt for the store "Maple Corner
  Market" with item names on the left and prices on the right, drawn with
  macOS AppKit into a PNG. It checks real Vision text reading and natural
  reading order, including keeping each price on the same line as its item.
- `receipt-flat.png`, `receipt-tilt3.png`, `receipt-tilt6.png`,
  `receipt-tight.png` and `receipt-tight-tilt3.png` (1800x1800) are synthetic
  receipt photos for "Sunrise Supermarket" at 0, 3, 6 and -3 degrees with
  normal and tight line spacing plus a small tilt. They check page-angle
  estimation, item and price pairing, and the full picture-to-suggestion path.
- `vision-boxes-macos26.txt` and `vision-boxes-macos27.txt` are recorded Apple
  Vision observations (corners, normalised top-left origin, and the top three
  candidates) for the five synthetic receipt pictures above, captured on two
  macOS versions. Deterministic grouping tests run on every system from these
  numbers; no scratch-machine paths are stored here.
- `footer.pdf` is a synthetic single-page electric bill from "Northlight
  Electric Company" rendered as a large picture with a small text footer
  ("Scanned with ExampleScanner"), checking the picture-coverage rule and
  duplicate removal.
- `receipt.heic` (360x280) is the synthetic receipt converted to HEIC with
  `sips -Z 360 -s format heic receipt.png --out receipt.heic`. It checks HEIC
  decoding through ImageIO on macOS (and the plain `HeicUnavailable` state on
  Windows when the system decoder is absent).
- `oriented.jpg` and `oriented.heic` (80x40) are a synthetic four-quadrant
  colour image written with macOS CoreGraphics/ImageIO with EXIF orientation 6.
  They check that EXIF orientation is applied exactly once for JPEG and HEIC.
- `receipt-photos/` holds twelve invented Philippine receipt pictures drawn by
  `scripts/draw_receipt_photos.swift`: a hardware sales invoice with blank
  SC/PWD lines, a supermarket thermal VAT breakdown, a restaurant bill with
  service charge and senior discount, pharmacy, fuel, an official receipt with
  a handwritten-like boxed amount, electric and water bills with previous
  balance and due date, an e-wallet payment-sent screenshot with reference, a
  cafe slip with a printed Wi-Fi password, a P-instead-of-₱ slip, and a slip
  with no currency. Each file is stored as an upright 2400x1800 JPEG with EXIF
  Orientation 6 (viewers show 1800x2400) and slight phone-photo tilt, uneven
  light, a crease and noise; EXIF capture dates are in December 2026 while the
  printed receipt dates are in November 2026. Some carry finder-only QR-like
  marks so the code check answers `CouldNotCheck` without reading a code. They
  check the real Apple Vision path from picture import through saved words,
  suggestion, filing and Money page totals, and the one-month CSV and waiting
  list in `src-tauri/tests/receipt_photos.rs` and `ledger.test.ts`. On macOS 27
  and later all twelve match the table's amount-check marks strictly; on older
  macOS up to three table-certain papers may ask for a check, and the counted
  total follows those marks.

48-megapixel HEIC images are generated into a temporary directory by the
macOS test using `sips`; they are not committed. Other PDF fixtures (text
layer, scanned image, mixed text and scanned pages, zero-page and huge-page
files) are synthesized in `src-tauri/tests/ocr.rs` and
`src-tauri/tests/pdf_text.rs` so the tests run offline.
- `v010-round-trip/Vault` is a 96 KB folder made by the real `v0.1.0` code
  from six synthetic invented PNGs (file, undo and re-file, move, rename,
  rotate, basket remove and restore, index rebuild). See
  `v010-round-trip/README.md` for the exact sequence. It checks that present
  code opens a real old folder without changing its papers or metadata.
