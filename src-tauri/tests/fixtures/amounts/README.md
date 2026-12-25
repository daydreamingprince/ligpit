# Amount fixtures

All papers here are invented for tests. Names, addresses, reference numbers,
tax IDs and account-like numbers are synthetic; no real person, account, ID or
QR code is included.

- `dev.json` has 167 papers used to develop and tune the rules.
- `heldout.json` has 84 papers held back with the same mix of countries and
  paper kinds. It is scored in aggregate only and is not used for tuning.

The set covers 251 papers from 36 countries, including 84 from the Philippines,
with receipts, bills, invoices, payment screenshots, payslips, refunds,
quotations and papers with no amount. Each paper stores its OCR text, the
currency choices passed in, and the written expected total, currency,
direction and check/guess flags.

Money exam keys were corrected by the coordinator after the q62 audit: a shared sign with an address or country proof is sure, a place name with no sign is a marked guess, and bare-P M19 stays an open question.
