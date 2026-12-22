# PDF test fixtures

`locked.pdf` is a small synthetic password-protected PDF with one page and no
personal data. It is used to check the calm `NeedsPassword` state.

- User password: `ligpit-open`
- Owner password: `ligpit-owner`
- Encryption: standard security handler, revision 2, 128-bit RC4 (PDF 1.5)

It was generated once with `lopdf` 0.48 by building a one-page Helvetica PDF
with the text `Ligpit synthetic locked PDF`, setting fixed trailer `/ID` values
(`ligpit-fixture1` and `ligpit-fixture2`), encrypting it with
`EncryptionVersion::V2` and saving it as `tests/fixtures/locked.pdf`.

Other PDF fixtures (text layer, scanned image, zero-page and huge-page files)
are synthesized in `src-tauri/tests/pdf_text.rs` so the tests run offline.
