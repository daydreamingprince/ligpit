# Hard reading fixtures

This folder holds 100 invented papers for the hard reading exam. Every name,
company, address, account number, reference number, and date was made up for
these tests. The papers are plain text files that stand in for the text read
from scans and photos.

`manifest.tsv` has one row per paper with the expected answers:

- `id`: paper file name without `.txt`.
- `split`: `working` (60 papers) or `heldback` (40 papers).
- `country`, `lang`, `date_order`: the locale hints for the paper.
- `filename`: the kind of file the paper came from.
- `expected_date`: the main document date as `YYYY-MM-DD`, or `-` when the
  paper is not a document.
- `expected_store`: who the paper is from, or `-` when it is not a document.
- `expected_item`: the main item, product, or subject, or `-`.
- `expected_drawer`: `Receipts`, `Warranties`, `Bills`, `IDs`, `Medical`,
  `Important`, or `-` for papers that belong in none of the six.
- `expected_reminder`: the due, expiry, follow-up, or deadline date as
  `YYYY-MM-DD`, or `-` when there is none.
- `expected_ask`: `true` when the paper should be left for the person to
  decide, `false` when it has a clear answer.

The 80 document papers cover all six drawers, with 20 further papers that do
not belong in any drawer. Thirty-four papers are from the Philippines and the
rest cover sixteen other countries.

The papers are long and messy on purpose. They include whole item lists,
terms and conditions, adverts, several dates of different kinds, several
company names, page headers, two columns read across, broken words, wrong
OCR-style characters, missing first lines, and faded middles.

`baseline.tsv` records the per-paper outcomes measured before any rule was
changed. `snapshot.tsv` records the current outcomes for the same papers; the
hard reading test fails and names the paper and field if any outcome changes.
