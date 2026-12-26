# Repair papers for the q91c reading faults

All 60 papers here are invented for these tests. Every shop, company, person,
address, number and date is made up. No real person, account, ID number or QR
code is included.

Each file holds 12 papers in the same JSON shape as the other amount
fixtures: `id`, `rule`, `language`, `country`, `kind`, `text` and `expected`.
`expected` holds `amount_minor` (minor units), `asks` (true when the reader
must show a check instead of a sure answer), `currency`, `first_total_minor`
and `why`.

## Fixed split rule, written before the papers

Every rule has 12 papers, numbered `q91c-r<rule>-01` to `q91c-r<rule>-12`.
For every rule, papers `01` to `08` are the working set (8 papers) and papers
`09` to `12` are held back (4 papers). That gives 40 working papers and 20
held-back papers; the held-back third is fixed by number before any paper is
written. Held-back papers are scored once, at the very end, and are not used
to tune any rule. At least half of every rule's papers are ordinary papers
that must be read without asking.

## What the five groups cover

- Rule 1, ordinary travel papers: ride apps with a fare, a promo or discount
  below zero and a clear total; coach and train tickets listing single and
  return fares with one paid line; ferries and toll roads; budget airlines
  with base fare, taxes, bag or seat and a grand total whose parts add up;
  unknown words (bag, seat, meal, insurance, promo) count as parts when the
  sum fits; a clear single total or grand total is trusted when parts are
  incomplete; mismatched paid lines with no total still ask. Languages:
  English, Spanish, German, Japanese, Filipino.
- Rule 2, fare difference is not a fare and a change fee is not change:
  fare difference with change fee, change penalty or rebooking fee and a
  paid line gives the paid line; the word for change money also means
  alteration in the other languages; normal change money still works.
  Languages: English, Spanish, French, German, Japanese.
- Rule 3, a yearly total beside what is due now: total for the year, annual
  total, contract total and total of payments lose to due now, due today and
  this month. Languages: English, Spanish, French, German, Japanese, Italian,
  Portuguese, Filipino.
- Rule 4, card statements: a new balance beside a minimum payment asks when
  the statement's own rows do not add up to it; a proven new balance, a new
  balance without a minimum payment, a statement balance and a total amount
  due still do not ask. Languages: English, Spanish, French, German,
  Japanese, Portuguese.
- Rule 5, money returned after the total: refunded, refund or returned with
  an amount below a total asks; a refund word above the total, a refund word
  without an amount, or change money does not ask. Languages: English,
  Spanish, French, German, Japanese.
