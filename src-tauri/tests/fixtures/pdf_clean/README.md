# PDF page-removal sweep files

Every PDF and every word in these files is invented. They were made locally on
27 December 2026 with tools already on the Mac; nothing was downloaded.

- `chromium_*.pdf`: Chromium headless printed made-up local HTML pages with
  text, tables, links, an image, shapes, columns, landscape pages, a form and
  CSS transforms.
- `cups_*.pdf`: macOS `cupsfilter -m application/pdf` printed made-up plain
  text files.
- `textutil_report.pdf`: macOS `textutil` turned made-up RTF into HTML, which
  Chromium headless printed.
- `synthetic_*.pdf`: made with the lopdf fixture writers in `tests/common`;
  every file has three pages and exercises either an accepted structure or one
  known refusal.

`tests/pdf_clean_sweep.rs` removes a middle page from each file and records
the expected outcome and page count.
