# Everyday papers for the q91d reading faults

All 72 papers here are invented for these tests. Every shop, school, hospital,
company, person, address, TIN, OR number, account number and reference is made
up. No real person, account, ID number or QR code is included.

## Split rule, written before the papers

Each of the six kinds has 12 papers, numbered `q91d-r1-01` to `q91d-r6-12`.
For every kind, papers `01` to `08` are the working set (8 papers) and papers
`09` to `12` are held back (4 papers). That gives 48 working papers and 24
held-back papers; the held-back third is fixed by number before any paper is
written. Held-back papers are scored once, at the very end, and are not used
to tune any rule.

Each kind has 9 ordinary papers (a sure answer, no ask) and 3 ask papers:
working 6 ordinary + 2 asks, held back 3 ordinary + 1 ask. So 54 of the 72
papers (75%) must be read without asking. Kinds 1 to 5 are mostly Philippine
papers. A third of the papers (4 per kind, numbers 03, 06, 10 and 12) carry
invented OCR letter or digit misreads that keep the labels readable.

`expected` holds `amount_minor` (minor units), `asks` (true when the reader
must show a check instead of a sure answer), `currency`, `first_total_minor`
(the printed total before a discount, coverage or payment, when one is
printed) and `why`.

## What the six kinds cover

- Kind 1, senior citizen and PWD discounts after a total: SC/PWD discount,
  VAT-exempt sale and less 12% VAT lines followed by net amount, net due,
  amount due, total after discount, or cash given with change.
- Kind 2, a ticket with one money amount and only numbers that are not
  money beside it: seat, class, trip, plate, kilometres and tickets.
- Kind 3, a fare in parts with base fare, distance, time, waiting, booking
  or platform fee and promo, ending in total fare, Gesamtpreis, 合計 or
  รวมทั้งหมด.
- Kind 4, a statement balance beside a minimum due, with statement,
  outstanding, current or total balance wording and statement rows.
- Kind 5, a school, hospital or contractor bill with a total, payments or
  coverages (enrolment payment, PhilHealth, HMO, insurance) and a balance.
- Kind 6, VAT and subtotal lines around the total in Turkish and Thai.
