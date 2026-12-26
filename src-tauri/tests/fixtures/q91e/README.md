# Repair papers for the q91e reading faults

All 30 papers here are invented for these tests. Every shop, company, person,
hospital, school, address, account number, TIN, OR number and reference is made
up. No real person, account, ID number or QR code is included.

Each file holds 10 papers in the same JSON shape as the other amount fixtures:
`id`, `rule`, `language`, `country`, `kind`, `text` and `expected`. `expected`
holds `amount_minor` (minor units), `asks` (true when the reader must show a
check instead of a sure answer), `currency`, `first_total_minor` and `why`.

## Fixed split rule, written before the papers

Each of the three kinds has 10 papers, numbered `q91e-r1-01` to `q91e-r3-10`.
For kind 1 and kind 2, papers `01` to `07` are the working set (7 papers) and
papers `08` to `10` are held back (3 papers). For kind 3, papers `01` to `06`
are the working set (6 papers) and papers `07` to `10` are held back (4
papers). That gives 20 working papers and 10 held-back papers; the held-back
third is fixed by number before any paper is written. Held-back papers are
scored once, at the very end, and are not used to tune any rule.

Each kind has 5 ordinary papers (a sure answer, no ask) and 5 ask papers.
Ordinary papers are odd numbers (`01`, `03`, `05`, `07`, `09`) and ask papers
are even numbers (`02`, `04`, `06`, `08`, `10`). Working papers therefore have
11 ordinary papers and 9 ask papers; held-back papers have 4 ordinary papers
and 6 ask papers. So half of all papers (15 of 30) must be read without
asking. Some labels carry invented OCR letter or digit misreads that
normalization already maps back to letters (for example `Ba1ance`, `T0TAL`,
`V0ucher`).

## What the three kinds cover

- Kind 1, money left on a card or load after the amount paid: toll receipts with
  an RFID balance, transport card and phone reloads, e-wallets and gift cards
  with `RFID balance`, `card balance`, `new balance`, `remaining load`,
  `wallet balance` and `available balance`. The toll, load, reload or paid
  amount is the answer. A credit card statement's new balance beside a minimum
  payment still asks, and a bill's own `Balance` or `Balance due` keeps its
  existing reading.
- Kind 2, what the patient or customer pays: a total with `HMO covered`,
  `insurance paid` or `company share` and then `patient pays`, `patient share`,
  `member pays`, `your share`, `customer pays` or `co-pay`. The share is the
  answer when the sums prove it, else ask.
- Kind 3, points or vouchers used after the total: `points used`, `points
  redeemed`, `voucher used` or `gift certificate` with a lower card or cash
  payment. The lower paid amount is the answer when the sums prove it, else
  ask.
