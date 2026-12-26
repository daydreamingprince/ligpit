# Reading exam from many countries (q91)

All 80 papers here are invented for these tests. Every shop, company, person,
address, tax number, account-like number and date is made up. No real person,
account, ID number or QR code is included.

Each file in this folder holds 10 papers in the same JSON shape as the other
amount fixtures: `id`, `country`, `kind`, `group`, `faults`, `date_order`,
`text`, `choices` and `expected`. The expected answers also store
`expected_date` (the main document date as `YYYY-MM-DD`), `date_asks` (true
when the paper does not show the date order and both readings are possible),
and `expected_end_date` (the due, expiry or warranty end date, or `null`).


## Fixed split rule, written before the papers

Files `01` to `05` hold the 50 working papers (`q91-001` to `q91-050`). Files
`06` to `08` hold the 30 held-back papers (`q91-051` to `q91-080`). The split
is by file, fixed before the first paper was written. The held-back set is
looked at once, at the very end, and is not used to tune any rule.

## What the papers cover

- Countries: 31 countries across Europe, the Americas, Asia, the Middle East
  and Africa.
- Groups: shop receipts, restaurant and transport, household bills,
  warranties and repair slips, official papers.
- Money styles: `1.234,56`, `1 234,56`, `1'234.56`, `1,23,456.00`;
  zero-decimal JPY, KRW and VND; three-decimal KWD and BHD; tax included and
  tax added; change, cash given, tips, discounts, deposits, refunds; an
  earlier balance beside the amount due; a paper with two currencies; a paper
  with no amount at all.
- Dates: day-month and month-day, dots, slashes, dashes, month names in the
  country's language, year-first dates, two-digit years, Buddhist-era years in
  Thailand, Japanese-era years in Japan, and a Hijri date beside the common
  date on one Saudi paper. Dates were set by the fixed formula in the job
  brief: for paper n, day = (n*7 mod 28) + 1, month = (n*5 mod 12) + 1,
  year = 2023 + (n mod 3). Other dates on a paper moved by the same number of
  days, and `date_asks` is true where no country clue and no day above 12
  settles the order.
- Reading faults on more than half the papers: broken lines, an amount on the
  line after its label, the letter O for zero, a lost decimal sign, two
  columns read one after the other, and a cut edge.

## Expected answers

`expected.amount_minor` is in the currency's ISO minor units: JPY, KRW and VND
have no decimal places, KWD and BHD have three, and the rest have two.
`direction` is `out`, `in` or `not_payment`. `needs_check` is true when the
amount is a marked guess or should be asked; `currency_is_guess` is true when
the currency is only a marked guess. `null` means the paper does not let a
careful person know the answer, so the app should ask or leave it empty.
