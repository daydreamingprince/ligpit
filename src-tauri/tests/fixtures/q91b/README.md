# Repair papers for the q91 reading faults (q91b)

All 60 papers here are invented for these tests. Every shop, company, person,
address, number and date is made up. No real person, account, ID number or QR
code is included.

Each paper is one JSON object in the same fixture style as the other amount
fixtures: `id`, `rule`, `language`, `country`, `kind`, `text` and `expected`.
`expected` holds `amount_minor` (minor units), `asks` (true when the reader
must show a check instead of a sure answer), `currency` and `why`.

## Fixed split rule, written before the papers

Every rule has 12 papers, numbered `q91b-r<rule>-01` to `q91b-r<rule>-12`.
For every rule, papers `01` to `08` are the working set (8 papers) and papers
`09` to `12` are held back (4 papers). That gives 40 working papers and 20
held-back papers; the held-back third is fixed by number before any paper is
written. Held-back papers are scored once, at the very end, and are not used
to tune any rule.

## What the five groups cover

- Rule 1, fare is only a part of the price: a fare alone, fare with tender and
  change, fare plus toll/tip/tax/fee/surcharge/fare difference with the paid
  amount later, adult and child fares, and mismatches that must ask. Languages:
  English, Spanish, French, Turkish, German, Chinese, Japanese.
- Rule 2, deposit printed before the total: deposit, advance, Anzahlung,
  acompte, anticipo, zaliczka, kapora, deposit-total words before the total
  that must ask, and papers whose own sums prove the total or the amount due.
  Languages: English, German, French, Spanish, Polish, Turkish, Chinese,
  Japanese.
- Rule 3, a total word inside another label: discount, tax, items, subtotal,
  net and points totals for the Turkish, Polish, Arabic, Chinese, Japanese and
  Thai total words added by q91, plus a direct check of older total words in
  other languages. A discount total with no other total must ask.
- Rule 4, discount or payment after the total: total, discount and lower paid
  or due amount in English, Chinese, Japanese, Turkish, Thai and Spanish; sums
  that prove the paid amount and sums that do not and must ask.
- Rule 5, joining broken lines: broken `Sub`+`total`, `Tax`+`Total`,
  `VAT`+`Total`, `Total`+`Discount`, `Total`+`Tax`, `Net`+`total`,
  `Tip`+`Total`, German `Gesamt`+`Rabatt`, French `Sous`+`total` and Chinese
  `合`+`计` with a discount. Also every exclusion word tried as the first half.
  Joining must keep the joined meaning and must never make an ordinary line a
  total.
