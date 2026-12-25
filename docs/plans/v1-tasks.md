# Ligpit v1 Implementation Tasks

> **How to use this plan:** Work one task per branch/worktree. Read `docs/plans/v1-architecture.md` first; it is the spec this plan implements. Steps use checkbox (`- [ ]`) syntax for tracking. Commit only to your task branch; the coordinator merges.

**Goal:** Ship the smallest usable offline filing slice first (drop, OCR, suggest, file, find), then everyday intake, PDF tools, and a $0 unsigned launch.

**Architecture:** Tauri 2 (Rust) core with a React + TypeScript + Vite UI; plain Vault folders with hidden `.ligpit` metadata/OCR files as source of truth; disposable SQLite FTS5 index in app data; OS OCR in M1 with bundled Tesseract fallback added in M2; PDFium for render/text and lopdf for writes.

**Tech Stack:** Rust 1.94+ (Tauri 2.13, rusqlite 0.44 bundled FTS5, pdfium-render 0.9.8 + PDFium chromium/8218, lopdf 0.48, image 0.25, notify 9, axum 0.8 + tokio 1.55, tesseract 0.15, tauri-plugin-dialog/opener/notification/autostart, objc2-image-io), React 19, TypeScript 7.1, Vite 8.4, Vitest 5.1, Playwright 1.66, bundled IBM Plex Sans/Mono (OFL-1.1).

**Spec:** `docs/plans/v1-architecture.md` (decisions and sources checked 2026-12-22).

## Global Constraints

- 100% offline at runtime: no accounts, telemetry, cloud calls or external AI APIs; no network in tests. Local OS notifications and the optional start-when-I-log-in setting stay fully offline.
- License GPL-3.0-or-later. Dependencies must be GPL-3.0 compatible and permissive (MIT, BSD, Apache-2.0, ISC, Zlib; Unlicense/MIT choice; CC0 `notify` only if open decision 4 approved; MPL-2.0 flagged; no GPL/AGPL/proprietary code). SIL OFL-1.1 is allowed for bundled fonts only (IBM Plex Sans/Mono with license text).
- Plain Vault folders are the source of truth; `.ligpit` holds typed data, readable OCR text and notes (it syncs with synced folders); SQLite in app data is rebuildable by deleting it.
- Decided layout: shelf-first `Vault/<Shelf>/<Year>/` with `Vault/Inbox` at the root.
- Never overwrite or lose an existing file; all Vault writes go through atomic temp + verify + no-clobber publish. True Redact never backs up or replaces the original: it saves `<name>_redacted.pdf` and the original stays in place.
- UI, copy, motion, sound and component work follow `docs/design/guide/README.md` and the `docs/design/guide/acceptance.md` checklist, including the owner-decided fonts (IBM Plex Sans/Mono, OFL-1.1) and colors (light expiry `#96601B`, dark secondary `#958C7F`, dark expiry `#C57E24`, dark sage `#559B7A`; all others unchanged). Every UI task attaches the checklist evidence. Owner approval of `docs/design/v1-ui-spec.md` (U0) gates every [UI] task.
- Keyboard map: Cmd/Ctrl+K, Cmd/Ctrl+Z, J/K or arrows, Enter, 1-6, P, Space, M; single-key shortcuts never fire while typing. Mute is always visible. The Coming Up card is absent when nothing is due. The approved layout, states and copy are in `docs/design/v1-ui-spec.md`.
- No task touches `main`; each task uses its exact branch name, edits only its Owned paths, and commits to its branch. Parallel-safe tasks in a milestone have disjoint paths and do not modify shared files (`lib.rs`, `commands/mod.rs`, `App.tsx` are owned by wiring tasks).
- Every test uses synthetic fixtures; no real receipts, IDs or personal data.

## Review Focus

These are the failure modes most likely to hurt a real user; each has a test pinned to its owning task.

1. Two files with the same name (or names differing only by case/trailing dot/Unicode normalization) arrive together on macOS/Windows — both must survive with safe names (Task T3).
2. The app crashes or quits between copying, publishing and removing the source, or while replacing a PDF — no lost or half-written document, and recovery is deterministic (Tasks T15, T24, T30).
3. A redacted PDF still contains the secret in hidden text, metadata, annotations, raw streams, an older revision, a hidden backup, `.ligpit` OCR/metadata or index rows — the control fixture must yield the secret before redaction, and the new `<name>_redacted.pdf` plus `.ligpit`/index rows tied to its hash must yield nothing (Task T25).
4. The phone page or upload endpoint accepts unauthenticated/wrong-token/oversized requests, leaks the QR fragment secret, breaks CSP or fights the typo-prone code path, or the live-camera path fails on plain HTTP over iPhone Safari — fragment-secret, lockout, token, CSP, binding and limit tests plus capture-input only, with a hardware check (Tasks T14, T18, T23).
5. Deleting `index.sqlite3`, renaming/moving files in Finder/Explorer, editing a file in another app (new hash), or replacing a PDF loses reminders or OCR text the user typed — rebuild, last-known-path migration, identical-bytes and hash-migration tests (Tasks T4, T17, T24, T30).
6. Amounts and the Money page: a subtotal is taken as the total, a floating-point amount loses centavos, totals are added across currencies, a bill, its payment screenshot and its receipt are counted twice, old metadata stops loading, or an exported CSV cell executes as a formula — tests pinned to Tasks T39, T41 and T42.

---

## Milestones

Release order (owner, 2026-12-22): v0.1 filing and search; v0.2 adds amounts with currency and QR codes; v0.3 PDF tools; v0.4 the Money page (new milestone with its own acceptance gate and tag); v1.0 launch and polish. Change (2026-12-22): `budgeting charts` was removed from the out-of-scope list when the owner approved the Money page for v0.4.

- **M1 — v0.1 filing and search:** shell, baseline CI/license check, first-run Vault, drop, OS OCR, suggest, file to disk, find it again (Tasks U0, T1–T11).
- **M2 — v0.2 everyday intake, amounts and QR codes:** bundled Tesseract, watched Inbox, Phone Snap, rotation/no-text/needs-password, crash-safe moves/cross-volume/undo, drawers, rebuild, Coming Up with local notifications, amounts and currency, QR codes (Tasks T12–T23, T37–T40).
- **M3 — v0.3 PDF tools:** render core, True Redact (new file), Compress, Merge (PDFs + photos), Clean Scan, Sign (saved signature), UI and gate (Tasks T24–T32).
- **M4 — v0.4 Money page:** money totals, bills due soon, subscriptions, duplicate links and CSV export backend, Money page UI with its look to be designed and approved by the owner, and acceptance gate with tag v0.4.0 (Tasks T41–T43).
- **M5 — v1.0 launch and polish:** settings/start-at-login/sounds/gratitude, unsigned release pipeline and install docs, contributor terms, Playwright flows and manual checklists (Tasks T33–T36).

## Milestone 1 — Smallest usable slice

### Task U0 — UI/UX spec and tokens [UI/UX — owner approval required]

**Branch:** `design/v1-ui-spec`
**Owns:** `docs/design/v1-ui-spec.md`, `src/styles/tokens.css`
**Depends:** none. **Runs in parallel with:** T1–T8 backend tasks (no shared paths). **Gate:** every task marked [UI] waits for the owner's written approval of this spec.

- [ ] Follow `docs/design/guide/README.md` and `docs/design/guide/acceptance.md`. Apply owner decisions: bundle IBM Plex Sans and IBM Plex Mono (OFL-1.1, license text included) and the changed colors (light expiry text `#96601B`; dark secondary `#958C7F`; dark expiry `#C57E24`; dark sage `#559B7A`; all other tokens unchanged). Recalculate WCAG 2.2 ratios for every changed pair and record method/ratio/pass-fail; if a pair fails normal text, use it only under the guide's contrast rules or ask the owner.
- [ ] Spec covers every screen and state of the approved desk design (approved 2026-12-22): first run with the synced-folder note; top bar; waiting pile, one large paper, editable sentence and six drawers; drawer click opens and never files; drop overlay and a 50-file batch with one progress line and no per-file dialogs; search; large preview with Show the text; rotate, no-text, needs-password and unreadable states; Coming Up card and list; Snap with phone and the phone page; five PDF tools; settings, About and gratitude card; exactly three sound moments; empty, error, HEIC-on-Windows and offline states; full keyboard map; reduced motion; 90-character filename handling.
- [ ] `tokens.css` defines color, type, spacing, radius, shadow and duration custom properties for the decided fonts/colors; no CSS framework, icon library or remote webfont.
- **Acceptance:** owner approval link recorded in the spec header; every screen/state implemented by T9, T10, T18, T19, T20, T21, T31, T33 and T36 is named; contrast calculations attached; tokens file contains only custom properties.

### Task T1 — Project shell, fonts and pinned dependencies

**Branch:** `feat/m1-app-shell`
**Owns:** `package.json`, `package-lock.json`, `vite.config.ts`, `tsconfig.json`, `tsconfig.node.json`, `index.html`, `.gitignore`, `LICENSE`, `README.md`, `src/main.tsx`, `src/App.tsx`, `src/App.test.tsx`, `src/styles/global.css`, `src/styles/fonts.css`, `src/assets/fonts/ibm-plex-sans/*`, `src/assets/fonts/ibm-plex-mono/*`, `src/assets/fonts/OFL-IBM-Plex.txt`, `src/test/setup.ts`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/build.rs`, `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `src-tauri/icons/*`, `src-tauri/src/main.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/commands/mod.rs`
**Depends:** none. **Parallel with:** U0.

- [ ] Scaffold Tauri 2.13 + React 19 + TypeScript 7.1 + Vite 8.4 with the exact direct dependency versions in architecture section 11, including `tauri-plugin-dialog`, `tauri-plugin-opener`, `tauri-plugin-notification` 2.8.1, `tauri-plugin-autostart` 2.7.0, `objc2-image-io` 0.3.2, and the matching npm plugin packages. Pin `Cargo.toml`/`Cargo.lock`/`package.json` now **except** `tesseract`, `notify` and `notify-debouncer-full`: leave those three out of T1 so the first build needs no Tesseract native libraries and `notify` waits for decision 4 approval. T12 adds `tesseract` and owns the Cargo.toml/Cargo.lock change; T13 (after T12) adds `notify` + `notify-debouncer-full` and owns the next Cargo.toml/Cargo.lock change. App identifier `app.ligpit.desktop`, product name `Ligpit`, license GPL-3.0-or-later.
- [ ] Bundle IBM Plex Sans and IBM Plex Mono woff2 files with the full OFL-1.1 license text from the IBM/plex repository (pin IBM/plex v6.4.2 or the OFL-1.1 @ibm/plex-sans 2.0.0 / @ibm/plex-mono 2.5.0 files); declare `@font-face` locally in `fonts.css`; no remote font requests. Add `LICENSE` (GPL-3.0-or-later full text), placeholder `App.tsx` ("Ligpit is starting"), and a global CSS reset importing only `fonts.css`: do **not** import `tokens.css` (U0 creates it in parallel; T9 adds the import after U0 approval), and use no color values of your own (no hex/rgb/hsl/named colors in `global.css` or `fonts.css`; only layout and base font defaults). Tauri capabilities limited to dialog/opener/window plus notification/autostart permissions scoped to first use.
- [ ] Write failing smoke tests `src/App.test.tsx` (app name renders) and `src-tauri/tests/smoke.rs` (placeholder command ok); implement to pass.
- **Tests/checks:** `npm test`, `npm run build`, `cargo test --manifest-path src-tauri/Cargo.toml`, `npm run tauri build -- --debug` on macOS.
- **Acceptance:** clean checkout builds without `tokens.css` and without Tesseract/notify installed; fonts load from local files and license text is present; `global.css` imports no `tokens.css` and defines no color values; no runtime network permission; all other dependencies pinned to section 11.

### Task T2 — Baseline macOS + Windows CI and license policy

**Branch:** `ci/m1-baseline`
**Owns:** `.github/workflows/ci.yml`, `.github/workflows/licenses.yml`, `deny.toml`, `about.toml`, `scripts/check-licenses.mjs`, `scripts/check-licenses.test.mjs`, `scripts/check-version.mjs`, `scripts/check-version.test.mjs`, `docs/licenses/THIRD_PARTY_NOTICES.md`, `docs/licenses/README.md`
**Depends:** T1. **Parallel with:** U0. Must land before any Windows-specific code (T3 and later depend on it).

- [ ] `ci.yml` on `macos-latest` (arm64) and `windows-latest`: `npm ci`, typecheck, `npm test`, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `npm run tauri build -- --debug` (or release), artifact upload, a conditional Playwright step (`npx playwright install chromium && npx playwright test` when `playwright.config.ts` exists), and `node scripts/check-version.mjs`. No network needed by tests.
- [ ] `licenses.yml` + local scripts: `cargo-deny` allowlist MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unlicense, Unicode-3.0, CC0-1.0 only if decision 4 approves `notify`; explicitly allow **SIL OFL-1.1 for bundled fonts only** (not code packages); deny GPL, AGPL, LGPL, MPL-2.0, CC-BY-SA and unknown; npm script checks every installed package's license and renders license texts; no extra npm dependency. Audit bundled native code (PDFium third-party manifest, Tesseract/Leptonica deps) as permissive and include their texts.
- [ ] `scripts/check-licenses.test.mjs` fixture tests: GPL fails, MPL fails, MIT passes, missing license fails, OFL allowed only for font packages (non-font OFL fails, font OFL passes).
- [ ] `scripts/check-version.test.mjs` fixture tests and `scripts/check-version.mjs`: fail when `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` or `src-tauri/tauri.conf.json` disagree, or when an optional tag argument differs from them; matching fields and a matching tag pass.
- [ ] Generate `docs/licenses/THIRD_PARTY_NOTICES.md` with PDFium BSD-3-Clause, Tesseract Apache-2.0, Leptonica BSD-2-Clause, tessdata_fast Apache-2.0, IBM Plex OFL-1.1 text + `src/assets/fonts/OFL-IBM-Plex.txt` reference, all Rust and npm notices; dev-only `cargo-deny`/`cargo-about` are MIT OR Apache-2.0 (LICENSE-APACHE/LICENSE-MIT checked 2026-12-22).
- **Acceptance:** `node scripts/check-licenses.test.mjs`, `node scripts/check-licenses.mjs`, `node scripts/check-version.test.mjs`, `node scripts/check-version.mjs`, `cargo deny check licenses` pass; notices match generated output; version fields and tags match; CI is green on both OSes; every direct dependency in architecture section 11 appears with a checked license.

### Task T3 — Path safety, atomic publish, collisions and synced-folder detection

**Branch:** `feat/m1-paths-safe-copy`
**Owns:** `src-tauri/src/paths.rs`, `src-tauri/src/fsops.rs`, `src-tauri/src/sync.rs`, `src-tauri/tests/common/mod.rs`, `src-tauri/tests/filing.rs`, `src-tauri/tests/sync.rs`
**Depends:** T1, T2. **Parallel with:** U0, T5 (disjoint paths).

- **Interfaces (Produces):** `paths::sanitize_component(&str) -> String`; `paths::filing_dir(vault, shelf, year) -> PathBuf` (hard-coded decided shelf-first layout `Vault/<Shelf>/<Year>/`; no year-first branch); `paths::shelf_dir(vault, shelf)`; `paths::shelves() -> [ShelfKind; 6]` with keys 1-6 = Receipts, Warranties, Bills, IDs, Medical, Important; `fsops::copy_into_dir(src, dest_dir, preferred_name) -> Result<PublishedFile>`; `fsops::move_into_dir(...)`; `PublishedFile { path, sha256, bytes }`; `fsops::sha256_file(path)`; `sync::detect_synced_root(path) -> Option<SyncKind>` (`iCloudDrive`, `GoogleDrive`, `OneDrive`, `Syncthing`, `Dropbox`).
- [ ] Failing tests first in `tests/filing.rs`: Windows reserved names (`CON`, `NUL.txt`, `COM1`, `LPT9`), `<>:"/\|?*`, control chars, trailing dot/space, `..`, NFC normalization, 120-char component cap, case-insensitive collision suffix ` (2)`/` (3)`, existing file never overwritten, two threads copying the same name both succeed with distinct paths, read failure mid-copy leaves no destination or partial, publish failure leaves source intact, shelf-first path exact.
- [ ] Implement streaming SHA-256 to `.<name>.ligpit-partial-<rand>` in the destination dir, fsync, verify size+hash, publish no-clobber (`renamex_np` on macOS, `MoveFileExW` without replace on Windows, hard-link fallback), delete source only after publish for moves, cleanup guard removes partials.
- [ ] `tests/sync.rs`: fake paths under iCloud Drive, Google Drive, OneDrive, Dropbox and Syncthing markers (e.g. `.stfolder`) return the right kind; ordinary local folders return none; detection never writes.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test filing --test sync`; no code path calls `fs::rename` over an existing destination; layout order only appears in `paths::filing_dir`.

### Task T4 — Vault creation, metadata storage, migration and rebuildable index

**Branch:** `feat/m1-vault-and-index`
**Owns:** `src-tauri/src/vault.rs`, `src-tauri/src/db.rs`, `src-tauri/src/metadata.rs`, `src-tauri/src/search.rs`, `src-tauri/src/settings.rs`, `src-tauri/tests/vault.rs`, `src-tauri/tests/index.rs`, `src-tauri/tests/search.rs`
**Depends:** T3. **Parallel with:** T5, T7 (after T3).

- **Interfaces (Produces):** `vault::create_vault(root) -> VaultLayout` (creates `.ligpit`, `Inbox`, six shelves at the root, never overwrites); `vault::scan_vault(root)`; `vault::rebuild_index(root, &Db) -> RebuildReport`; `Db::open(app_data_dir)` with schema from architecture section 3 (including `ocr_state` values `queued|running|done|no_text|needs_password|failed`); metadata JSON `{version, sha256, last_known_rel_path, store, item, date, due_date, reminder_note, state, snoozed_until}`; `metadata::{write_metadata, read_metadata, migrate_metadata, write_ocr_text, write_ocr_text_with_engine, write_ocr_state, read_ocr_text, read_ocr_record}`; `search::search(&Db, query) -> Result<Vec<SearchHit>, DbError>`; `settings::Settings { vault_path, mute }` in app-data JSON.
- [ ] Failing tests first: creates decided shelf-first folders without touching existing files; SQLite schema/migrations/WAL with the exact field names (`due_date`, `reminder_note`, `state`, `snoozed_until`) and a `needs_password` row that stays `needs_password` after rebuild (never failed); FTS search names/OCR with escaped snippets, punctuation/1-char fallback; deleting `index.sqlite3` then rebuild restores rows/metadata/OCR; Finder rename + rebuild reconnects by hash and updates `last_known_rel_path`; editing a file in another app (new hash) migrates user-entered metadata by `last_known_rel_path` only when the old hash is gone from the Vault and never copies old OCR text; old hash still present leaves old metadata alone and starts the edited copy fresh; two files with identical bytes share one metadata record/reminder and both paths; ambiguous path matches produce a recovery report; missing `.ligpit/ocr` requeues; metadata rejects invalid paths; `mute` defaults false and persists.
- [ ] Implement and pass `cargo test --manifest-path src-tauri/Cargo.toml --test vault --test index --test search`.
- **Acceptance:** deleting SQLite loses no reminders, typed fields or OCR text; no SQLite file is ever inside the Vault; field names match reminders; identical-byte behavior and path migration covered by tests.

### Task T5 — PDF text/render helper and locked-PDF fixture

**Branch:** `feat/m1-pdf-core`
**Owns:** `src-tauri/src/pdf/mod.rs`, `src-tauri/build.rs` (Modify), `scripts/fetch-pdfium.mjs`, `src-tauri/pdfium-checksums.json`, `src-tauri/resources/pdfium/` (generated, gitignored), `src-tauri/tests/pdf_text.rs`, `src-tauri/tests/fixtures/locked.pdf`, `src-tauri/tests/fixtures/README.md`
**Depends:** T1, T2. **Parallel with:** U0, T3, T4.

- **Interfaces (Produces):** `pdf::open(bytes) -> Result<PdfOpen, PdfError>` with `PdfOpen { Ok(PdfDocumentInfo { pages }), NeedsPassword, Invalid }`; `pdf::extract_text(bytes) -> Result<PdfText>`; `pdf::render_page(bytes, page, dpi) -> Result<DynamicImage>`; `Ok(NeedsPassword)` and `Ok(Invalid)` are normal states, not errors, and `Err` is only `LibraryNotFound` or `LibraryUnavailable`. Loads the bundled PDFium dynamic library from the app resources path (tests and development also use the build folder).
- [ ] **Pinned PDFium acquisition (build time only, never runtime):** add `src-tauri/pdfium-checksums.json` with the three pinned `bblanchon/pdfium-binaries` release `chromium/8218` URLs and SHA-256 values from architecture section 5 (`pdfium-mac-arm64.tgz`, `pdfium-mac-x64.tgz`, `pdfium-win-x64.tgz`); `scripts/fetch-pdfium.mjs` downloads only the current platform archive when missing, verifies its SHA-256 against the manifest **before** extracting/using it, and fails the build on mismatch; `build.rs` invokes the fetch during the build (or uses a pre-fetched verified cache) and embeds the extracted library under `src-tauri/resources/pdfium/`. The runtime app never downloads PDFium.
- [ ] Add a small synthetic password-protected PDF fixture (known password, no personal data) plus a README explaining its generation; synthesize other PDF fixtures in tests.
- [ ] Failing tests first: text-layer PDF extracts text; scanned-image PDF renders at requested DPI; corrupt PDF returns Invalid; locked fixture returns NeedsPassword without panic or OCR attempt; page count and rotation respected; checksum mismatch fixture fails the fetch before extraction; running the built binary/test performs no PDFium network fetch.
- [ ] Implement PDFium init/build wiring in `build.rs` and pass `cargo test --manifest-path src-tauri/Cargo.toml --test pdf_text`.
- **Acceptance:** text extraction, rendering and password detection work on macOS and Windows CI; PDFium is fetched at build time from the pinned URLs only after SHA-256 verification and never at runtime; OCR is not part of this task.

### Task T6 — OCR queue, OS engines and HEIC decoding

**Branch:** `feat/m1-ocr-queue`
**Owns:** `src-tauri/src/ocr/mod.rs`, `src-tauri/src/ocr/queue.rs`, `src-tauri/src/ocr/vision.rs`, `src-tauri/src/ocr/windows.rs`, `src-tauri/src/decode.rs`, `src-tauri/tests/ocr.rs`
**Depends:** T4, T5. **Parallel with:** T7 (disjoint paths).

- **Interfaces (Produces):** `OcrOutput { text, lines, engine, duration_ms }`; `trait OcrEngine { fn ocr_image(&self, &DynamicImage) -> Result<OcrOutput>; }`; `decode::decode_image(path) -> Result<DynamicImage, DecodeError>` (JPEG, PNG, WebP, TIFF, HEIC via ImageIO on macOS using `objc2-image-io`; Windows evaluates the system HEIC decoder WIC/HEIF Image Extensions and returns a plain `HeicUnavailable` error when absent); `ocr::ocr_file(path) -> Result<OcrOutcome>` (`Done(OcrOutput) | NoText | NeedsPassword`); `ocr::queue::OcrQueue::enqueue(Vec<PathBuf>)`; writes `.ligpit/ocr/<sha>.txt` then row `done|no_text|needs_password|failed`. M1 has no Tesseract; OS engine only behind a mockable trait.
- [ ] Failing tests first: enqueue 50 synthetic images returns in <200 ms; max concurrent workers <=2; per-file progress; resume queued rows after restart; sub-8-alphanumeric result sets `no_text`; locked PDF fixture sets `needs_password` with no OCR, no red error and no modal; corrupt PDF/image marks `failed` without blocking queue; macOS HEIC fixture decodes (or Windows returns plain `HeicUnavailable` when the decoder is absent); mocked trait covers Vision and Windows.Media.Ocr branches on either OS; Windows CI uses the mock engine (GitHub image may lack an OCR language pack, unverified); macOS runs real Vision on a fixture.
- [ ] Implement engines behind `cfg(target_os)`, PDF text-first then rasterize 250 DPI; tests run offline.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test ocr`; no OCR text lives only in SQLite; password PDFs are normal files in `needs_password` state.

### Task T7 — Deterministic filing suggestions

**Branch:** `feat/m1-suggestions`
**Owns:** `src-tauri/src/rules.rs`, `src-tauri/tests/rules.rs`
**Depends:** T3 (sanitizer and shelf list). **Parallel with:** T4, T5, T6.

- **Interfaces (Produces):** `rules::suggest(input: SuggestInput) -> Suggestion { date, date_needs_check, store, item, shelf: Option<ShelfKind>, filename, reminder: Option<ReminderCandidate>, doc_kind, doubtful_fields, alt_date: Option }`; fixed const rule table with ids, regexes and shelf mappings; no default shelf.
- [ ] Failing tests first: receipts -> Receipts; utility bills -> Bills; warranties + duration -> reminder; IDs and passports with `expires`/`valid until`/`expiry`/`date of expiry` get expiry reminders (no longer "IDs no reminder"); medical letters -> Medical; unknown/ambiguous document returns `shelf: None`; filenames with dates; `due`/`expires`/`valid until`/month-name dates; ambiguous numeric dates (`03/04/2026`) follow injected system region order (DMY vs MDY) and set `date_needs_check = true`; unambiguous dates leave it false; deterministic output independent of map order; sanitizer reuse from T3.
- [ ] For the approved sentence UI, tests also cover: `doc_kind` (receipt, warranty, bill, id, medical, letter or unknown) picks the sentence; `doubtful_fields` names each field to check (at least `date` when `date_needs_check`); an ambiguous date returns the other reading in `alt_date`.
- [ ] Implement pure rules with `regex`, `chrono`, EXIF date input and platform locale/region date order (no network, no LLM, no default shelf).
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test rules`; every table row has expected shelf (or None), date, check flag and filename; output filename passes `paths::sanitize_component`.

### Task T8 — Slice commands and wiring

**Branch:** `feat/m1-slice-commands`
**Owns:** `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/src/commands/vault.rs`, `src-tauri/src/commands/files.rs`, `src-tauri/src/commands/search.rs`, `src-tauri/src/intake.rs`, `src-tauri/src/lib.rs` (Modify), `src-tauri/tests/slice_flow.rs`
**Depends:** T3, T4, T5, T6, T7. **Parallel with:** none (wires modules).

- **Interfaces (Produces commands):** `vault_status()`, `vault_choose(path) -> { vault, sync_kind: Option<SyncKind> }` (sync-note data with no warning color, never blocks synced folders), `vault_use_existing(path)`; `import_paths(Vec<String>) -> Vec<ImportedFile>` (copies external files into Inbox, never moves/deletes originals, accepts PDF/JPEG/PNG/WebP/TIFF and HEIC where `decode_image` supports it, locked PDFs create `needs_password` rows, inserts queued rows, enqueues OCR); `list_inbox()`, `get_file(id)`, `suggest_file(id)`, `file_file(id, edits) -> FileResult` (rejects missing shelf or invalid shelf; moves via `fsops::move_into_dir`, writes `.ligpit` metadata, updates index); `search(query)`; `get_preview_text(id)`; `get_page_image(id, page, max_px)` returning image bytes over IPC (no URLs); `shelf_summary()` (count and last filed title per shelf) and `list_shelf(shelf)` (filed papers with year, date and reminder); `suggest_file` passes through `doc_kind`, `doubtful_fields` and `alt_date`; `get_settings()`, `set_mute(bool)`; `intake::import_local_file(src, inbox_dir) -> ImportedFile`.
- [ ] Failing integration test first in `tests/slice_flow.rs`: create vault; import 3 synthetic files including an image, a PDF, and a locked PDF fixture; locked PDF files normally with `needs_password`; unknown-shelf suggestion rejected by `file_file`; choose a shelf and file to decided shelf-first path; original outside file byte-identical; search only-done OCR word; mute persists; sync_kind returned for fake synced path; delete index then rebuild keeps file and metadata.
- [ ] Implement plain functions on an app state struct for tests, register commands in `lib.rs`/`commands/mod.rs`, patch dependencies via `fsops` only.
- **Tests/checks:** `cargo test --manifest-path src-tauri/Cargo.toml --test slice_flow`, `cargo test --manifest-path src-tauri/Cargo.toml`.
- **Acceptance:** drop-to-search flow works without UI; no command performs filesystem writes outside `fsops`; missing shelf returns a plain message; unsupported HEIC on Windows returns a plain message.

### Task T9 — First-run, drop, suggestion, filing and shell UI [UI — needs approved U0]

**Branch:** `ui/m1-intake-and-filing`
**Owns:** `src/lib/ipc.ts`, `src/features/shell/TopBar.tsx`, `src/features/shell/TopBar.test.tsx`, `src/features/setup/FirstRun.tsx`, `src/features/setup/FirstRun.test.tsx`, `src/features/setup/SyncNote.tsx`, `src/features/setup/SyncNote.test.tsx`, `src/features/intake/DropOverlay.tsx`, `src/features/intake/DropOverlay.test.tsx`, `src/features/desk/Pile.tsx`, `src/features/desk/Pile.test.tsx`, `src/features/desk/Paper.tsx`, `src/features/desk/Sentence.tsx`, `src/features/desk/Sentence.test.tsx`, `src/features/desk/messages.ts`, `src/features/desk/WaitingGrid.tsx`, `src/features/desk/WaitingGrid.test.tsx`, `src/features/desk/Drawers.tsx`, `src/features/desk/Drawers.test.tsx`, `src/features/desk/FilingAnimation.tsx`, `src/features/desk/FilingAnimation.test.tsx`, `src/App.tsx` (Modify), `src/styles/global.css` (Modify)
**Depends:** T8, T1, and owner approval of U0. **Parallel with:** none (T10 follows).

- [ ] Follow the design guide and attach `docs/design/guide/acceptance.md` evidence. Failing component tests first (mock invoke and Tauri drag-drop events): first-run asks one question, default path contains Documents, synced-folder note renders the approved copy with no warning color for iCloud Drive/Google Drive/OneDrive/Syncthing/Dropbox (supported; mentions readable OCR text in `.ligpit` syncs), Continue calls `vault_choose`; folder picker uses dialog plugin; drop overlay calls `import_paths`; 50 files show one progress line and a 4px bar with no per-file dialogs; the waiting pile works for 1, 4, 12 and 50 files and shows queued, reading and needs-a-look states, with the all-waiting grid; the sentence is built from whole messages with named slots (one message file), its words are editable, and a doubtful date is flagged in place; a shelf is required (1-6 or the chip) before Enter files; no-text, unreadable and locked PDF states are plain sentences in ordinary ink with no red error; six drawers show counts and the chosen one; held or repeated Enter never double-files or files into an unchosen shelf; the filing stamp is animation only, never written to the file, never delays the next paper and is skipped with reduced motion; page images are drawn on canvas from IPC bytes (the app policy has no `img-src`); Esc leaves a field or closes the top layer; TopBar always shows Mute (persistent via `set_mute`) and search hint.
- [ ] After U0 is approved, add `@import './tokens.css';` (or the per-file token import) to `src/styles/global.css` (T1 never imports it) and implement shell keyboard map (Cmd/Ctrl+K, Cmd/Ctrl+Z, J/K or arrows, Enter, 1-6, P, Space, M) with single-key shortcuts never firing in text fields; accessible components using U0 tokens/fonts/colors.
- [ ] Leave room in the sentence layout for an amount and currency added in v0.2 (T40); v0.1 shows no amount fields and never asks for an amount.
- [ ] Run `npm test -- src/features/shell src/features/setup src/features/intake src/features/desk` and `npm run build`.
- **Acceptance:** keyboard-only drop/suggest/file flow passes; shelf cannot be skipped; only T8 commands are called; `App.tsx` has no filesystem code; acceptance checklist evidence attached.

### Task T10 — Search palette and preview UI [UI — needs approved U0]

**Branch:** `ui/m1-search-and-preview`
**Owns:** `src/features/search/SearchPalette.tsx`, `src/features/search/SearchPalette.test.tsx`, `src/features/preview/PreviewPane.tsx`, `src/features/preview/PreviewPane.test.tsx`, `src/features/preview/TextPanel.tsx`, `src/features/preview/TextPanel.test.tsx`, `src/features/desk/Sentence.tsx` (Modify), `src/App.tsx` (Modify), `src/lib/ipc.ts` (Modify)
**Depends:** T9. **Parallel with:** none (T11 depends on both).

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first: Cmd/Ctrl+K opens palette and focuses input; typing calls `search` after debounce; name and OCR hits show filename, shelf/year, date and escaped highlighted snippet; arrow keys + Enter open preview, Esc closes; Space opens preview without scrolling; the large preview (`PreviewPane`) draws pages on canvas and has no side pane of metadata; Show the text (desk link and preview button) opens a panel beside the page with selectable text and Copy all, using `get_preview_text`, with plain no-text, needs-password, unreadable and still-reading cases in ordinary ink and no red error; OCR text is rendered as text, never HTML; shortcuts inside the search input do not trigger single-key actions; Mute stays visible in top bar.
- [ ] Implement palette and preview per U0; render snippets safely without raw HTML injection; no file moves/writes from search.
- [ ] Run `npm test -- src/features/search src/features/preview` and `npm run build`.
- **Acceptance:** tests pass; searching never calls write commands; keyboard map holds in text fields; acceptance checklist evidence attached.

### Task T11 — M1 acceptance gate

**Branch:** `feat/m1-acceptance`
**Owns:** `src-tauri/tests/m1_slice.rs`, `docs/testing/m1-smoke.md`
**Depends:** T9, T10. **Parallel with:** none.

- [ ] `tests/m1_slice.rs` using the real OS engine on macOS (Vision; assert engine id) and the mocked engine on Windows CI (no Tesseract in M1): create temp vault, import synthetic receipt image + locked PDF fixture, assert suggestion store/date/shelf is None for unknown document, choose shelf 1-6, file to shelf-first path, delete SQLite index, rebuild, search finds OCR-only token, assert locked PDF is `needs_password`, file it, and external original unchanged.
- [ ] `docs/testing/m1-smoke.md` manual steps on MacBook Air M4: first launch + sync note, drop 3 files including PDF, locked PDF and no-text image, choose shelf and Enter, Esc cancels, Cmd+K search, delete index and recover, two same-name files both survive, Mute stays visible and persists.
- [ ] Coordinator gate close: set version `0.1.0` in every version field, add the `0.1.0` entry to `CHANGELOG.md`, and create annotated tag `v0.1.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Checks:** `cargo test --manifest-path src-tauri/Cargo.toml --test m1_slice`; `npm test`; `npm run build`; manual smoke executed.
- **Acceptance:** checks pass and smoke checklist is signed off; version `0.1.0`, changelog entry and annotated tag `v0.1.0` are in place; no M2 work merges before this gate.

## Milestone 2 — Everyday intake, amounts and filing (v0.2)

**Parallel rules for M2:** every M2 task depends on M1 gate T11. Backend tasks T12, T14, T15, T16, T17 touch disjoint files and run in parallel after M1 (T12's native build cannot block M1). T13 depends on T12 because both edit `Cargo.toml`/`Cargo.lock` (T12 adds Tesseract; T13 adds notify after decision 4); T37 depends on T13 because it also edits `Cargo.toml`/`Cargo.lock` to add the QR reader; T13 runs alongside T14–T17, and T37 runs alongside T14–T17 after T13. T39 depends on T37 because both edit `db.rs` (metadata too) and runs alongside T14–T17 after T37; T39 also needs the owner's answers to the amounts open questions (architecture section 15). UI tasks T18, T19, T20, T21 own disjoint feature folders (`src/features/snap`, `src/features/preview`, `src/features/vault|undo|recovery`, `src/features/reminders`) and run in parallel once U0 is approved and T11 passes; T38 owns `src/features/qr` and runs after T37 and owner approval of the QR view look (UI spec section 25); T40 edits `src/features/desk/Sentence.tsx` and runs after T39. All UI tasks mock command contracts and do not edit `App.tsx`. T22 alone owns `lib.rs`, `commands/mod.rs` and `App.tsx` wiring; T23 is the gate and covers amounts and QR codes.

### Task T12 — Bundled Tesseract engine (M2, never blocks M1)

**Branch:** `feat/m2-tesseract`
**Owns:** `src-tauri/src/ocr/tesseract.rs`, `src-tauri/src/ocr/mod.rs` (Modify), `src-tauri/build.rs` (Modify), `src-tauri/Cargo.toml` (Modify), `src-tauri/Cargo.lock` (Modify), `src-tauri/tests/tesseract.rs`
**Depends:** T6, T2, T11, open decision 3 (installer-size approval). **Parallel with:** T14, T15, T16, T17 (T13 depends on T12).

- **Interfaces (Produces):** `TesseractEngine` implementing `OcrEngine`; fallback wiring in `ocr/mod.rs` selects OS engine first, then Tesseract when the OS engine is unavailable, returns an engine error (Windows without an OCR language pack), or runs on old macOS. Failed/unsupported engine is never fatal to the file.
- [ ] Add the `tesseract` crate (0.15) and its native build/link configuration to `Cargo.toml`/`Cargo.lock` (T1 deliberately omitted it so M1 builds without Tesseract installed); pin Tesseract 5.5.6 + Leptonica 1.87.0 + `tessdata_fast` `eng` (4.1 MB, Apache-2.0) in `build.rs`/native build scripts; include license notices via T2; no network at runtime.
- [ ] Failing tests first: golden synthetic receipt fixture finds expected tokens on both macOS and Windows CI; fallback chosen when OS engine is mocked unavailable/errors; no Tesseract use when OS engine succeeds; missing traineddata returns readable error; measured binary+traineddata sizes recorded in PR for decision 3.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test tesseract` passes on both CI OSes; M1 tests untouched and still pass; notices updated.

### Task T13 — Watched Inbox

**Branch:** `feat/m2-watched-inbox`
**Owns:** `src-tauri/src/watcher.rs`, `src-tauri/src/intake.rs` (Modify), `src-tauri/Cargo.toml` (Modify), `src-tauri/Cargo.lock` (Modify), `src-tauri/tests/watcher.rs`
**Depends:** T8, T12, T11, open decision 4 (CC0 notify approval). **Parallel with:** T14, T15, T16, T17 (T12 is a dependency).

- **Interfaces (Produces):** `watcher::start(vault, import_sink) -> WatcherHandle`; `intake::import_inbox_file(vault, path)`; `intake::sweep_inbox(vault)`.
- [ ] Add `notify` 9 and `notify-debouncer-full` 0.8 to `Cargo.toml`/`Cargo.lock` only after open decision 4 approves CC0-1.0 (otherwise fall back to 2 s polling and add no dependency; T1 deliberately left both out).
- [ ] Failing tests first: slowly written file imports only after size is stable across two checks; `.hidden`, `.ligpit*`, `*.ligpit-partial-*` ignored; unsupported extension left untouched with plain error event; HEIC from AirDrop imports where `decode_image` supports it and gives the plain Windows message otherwise; locked PDFs import as `needs_password`; duplicate bytes flagged `duplicate_of` (never deleted); watcher recreated after folder replaced; 30 s poll sweep catches missed events; no double import of same path+hash; sync clients writing temporary files do not create partial imports.
- [ ] Implement `notify` 9 + `notify-debouncer-full` 0.8 (800 ms) plus initial/final sweeps and 30 s timer; events feed T8's `intake::import_local_file` (queued OCR, suggestions).
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test watcher`; files never read while still being written; manual Finder/AirDrop/iCloud/OneDrive path covered in T23.

### Task T14 — Local Wi-Fi Phone Snap server

**Branch:** `feat/m2-snap-server`
**Owns:** `src-tauri/src/snap/mod.rs`, `src-tauri/tests/snap.rs`
**Depends:** T11, T6, T8. **Parallel with:** T12, T13, T15, T16, T17.

- **Interfaces (Produces commands):** `snap_start() -> SnapSession { url, qr_svg, code, lan_address, addresses, port, expires_at }`; `snap_start_on(address)`; `snap_status() -> SnapState { uploads, active }`; `snap_stop()`; `UploadedSnap { filename, bytes }`. Writes accepted images through T8's `intake::import_local_file` into `Vault/Inbox`.
- [ ] Failing tests first with a real `tokio` test server: enumerates LAN IPv4 addresses and binds the chosen address on an ephemeral port (tests bind `127.0.0.1`; never `0.0.0.0` when an address is chosen); QR decodes to `http://<lan-ip>:<port>/#<secret>` with the one-time 256-bit secret in the fragment; initial HTTP request line contains no secret; page JS reads fragment, posts secret to `/api/pair`, clears it with `history.replaceState`; secret is single-use and compared constant-time; typing address without fragment requires the six-digit code and locks after 5 wrong codes; correct pair returns 256-bit upload token; upload without/wrong token returns 401; body >20 MB rejected before buffering; >10 uploads or >50 MB total rejected; wrong magic bytes or >50 MP rejected; `snap_stop` closes listener and invalidates tokens; page HTML/JS/CSS has no external resources and never calls `getUserMedia`; CSP header is `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`; `/app.js` and `/app.css` load and an inline script is blocked; page contains the plain-HTTP interception warning and AirDrop/USB/Nearby Share fallback copy.
- [ ] The page has the approved states from the UI spec (ready, code entry, wrong code, sending, sent, did not send, too large, expired), each with its inline SVG drawing and copy, safe-area padding, and no `style` attributes; tests cover the success copy "Sent. You can take another."
- [ ] Implement `axum` router with only `/`, `/app.js`, `/app.css`, `/api/pair`, `/api/upload`, no request logging of secrets, no listing route, capture-input page re-encoding to JPEG in canvas.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test snap`; no route lists files; listener cannot outlive session drop; CSP and chosen-address binding tested.

### Task T15 — Crash-safe filing, cross-volume, undo and backups

**Branch:** `feat/m2-safe-filing-hardening`
**Owns:** `src-tauri/src/journal.rs`, `src-tauri/src/fsops.rs` (Modify), `src-tauri/tests/recovery.rs`, `src-tauri/tests/cross_volume.rs`, `src-tauri/tests/undo.rs`
**Depends:** T11, T3, T4. **Parallel with:** T12, T13, T14, T16, T17.

- **Interfaces (Produces):** journaled `move_file(id, shelf)` and `rename_file(id, name)` for filed papers (no-clobber, metadata follows, both undoable with `undo_last`); journal entries `{op_id, kind, source, dest, sha256, created_ms}` in app-data `operations.jsonl` (fsynced before publish); `fsops::recover_on_start(vault, app_data) -> RecoveryReport`; `fsops::undo_last(vault, app_data) -> UndoResult`; `fsops::backup_before_replace(vault, path, op_id) -> BackupId` (for Compress, Clean Scan and Sign only; never called by True Redact).
- [ ] Failing tests first: crash matrix at 6 points (partial written, fsynced, published, source deleted, metadata written, index updated) with restart recovery leaving either source or dest with exact hash, never both half-written; copy across a fault-injected volume boundary writes partial on destination and keeps source on failure; macOS hdiutil RAM-disk cross-volume test (skipped with explicit reason if unavailable); 7-day/100-op undo expiry; undo refuses when original path is occupied and restores with suffix; `backup_before_replace` + restore; read-only destination errors without touching source; stale partial cleanup only when unreferenced by journal.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test recovery --test cross_volume --test undo`.

### Task T16 — Rotation, no-text and needs-password states

**Branch:** `feat/m2-rotation-no-text`
**Owns:** `src-tauri/src/ocr/preprocess.rs`, `src-tauri/src/ocr/queue.rs` (Modify), `src-tauri/src/commands/files.rs` (Modify), `src-tauri/tests/rotate_no_text.rs`
**Depends:** T11, T6, T8. **Parallel with:** T12, T13, T14, T15, T17.

- **Interfaces (Produces commands):** `rotate_file(id, clockwise: bool) -> FileView` (updates `rotated_deg` in `.ligpit` metadata and index, never rewrites original, re-queues OCR on rotated raster); `ocr::preprocess::rotate_dynamic(img, deg)`; `preview_rotation(id)`; no-text sets `ocr_state = no_text`; locked PDFs keep `ocr_state = needs_password` and are not retried as failures.
- [ ] Failing tests first: 90/180/270 rotations transform synthetic text image and OCR finds token at each angle; original bytes hash unchanged after rotate; `no_text` fixture produces no error and stays searchable by filename; locked PDF keeps plain `needs_password` state with no red error or retry loop; corrupt image marks `failed` with retry; rotating a PDF page stores page rotation for preview/OCR without rewriting; repeated rotate wraps modulo 360.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test rotate_no_text`; no-text and needs-password never emit a modal or red error.

### Task T17 — Reminders backend and local desktop notifications

**Branch:** `feat/m2-reminders`
**Owns:** `src-tauri/src/reminders.rs`, `src-tauri/src/commands/reminders.rs`, `src-tauri/tests/reminders.rs`
**Depends:** T11, T4, T8. **Parallel with:** T12, T13, T14, T15, T16.

- **Interfaces (Produces commands):** `coming_up(today) -> Vec<ReminderRow>` (30-day window plus overdue, overdue first then due date, rows `{sha256, path, title, shelf, due_date, state, note}`); `set_reminder(sha256, due_date, note)`; `snooze_reminder(sha256, until)`; `done_reminder(sha256)`; `undo_done(sha256)`; `undo_snooze(sha256)`; `request_notification_permission() -> PermissionState`. Uses `tauri-plugin-notification` 2.8.1 locally; requests permission only when the first reminder is set; while Ligpit runs, fires one desktop notification per reminder on its due date at 09:00 local (or shortly after launch/catch-up if due or overdue) and never sends anything over the network; denied permission returns a plain status line with no red error and keeps Coming Up working.
- [ ] Failing tests first: 30-day inclusive boundary (day 30 in, day 31 out); overdue rows first; snoozed until future date hidden then reappears; Done removes but keeps history; Undo Done restores; metadata JSON written before index with exact fields `due_date`, `reminder_note`, `state`, `snoozed_until` and survives index delete + rebuild; deleted file disappears; local midnight handling; identical-byte duplicates share reminder; notice fires once per due date while running and catch-up fires once on launch for due/overdue; no notice when permission denied; mocked notification plugin asserts no network.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test reminders`; metadata schema matches T4; no background work when Ligpit is closed.

### Task T18 — Phone Snap modal [UI — needs approved U0]

**Branch:** `ui/m2-snap-modal`
**Owns:** `src/features/snap/SnapModal.tsx`, `src/features/snap/SnapModal.test.tsx`, `src/features/snap/ipc.ts`
**Depends:** T11, U0 approval, T10; command contract from T14. **Parallel with:** T19, T20, T21 (disjoint folders).

- [ ] Follow the design guide and attach acceptance evidence. Failing component tests (mock IPC): open calls `snap_start` and shows QR, six-digit code labelled for typing the address by hand, LAN address selector when several addresses exist, copyable fallback URL, "Scan the QR to pair — no code needed" and "Or type the address and enter this code"; plain warning that uploads use unencrypted HTTP and someone on the network could read them; macOS Local Network/firewall and Windows firewall guidance; unreachable state offers AirDrop, USB or Nearby Share fallbacks; uploaded files appear in list; Close calls `snap_stop`; no LAN address shows the plain "Ligpit can't find a home network" message with Try again and no red error; modal never renders a camera preview or calls `getUserMedia`.
- [ ] Layout and copy follow the UI spec's Snap section; the QR is inline SVG.
- [ ] Implement accessible dialog with focus trap, Escape=Close, local-only assets; no marketing copy.
- **Acceptance:** `npm test -- src/features/snap`; component calls only `snap_*` commands; checklist evidence attached.

### Task T19 — Rotation, no-text and needs-password preview UI [UI — needs approved U0]

**Branch:** `ui/m2-rotate-no-text`
**Owns:** `src/features/preview/RotateControl.tsx`, `src/features/preview/RotateControl.test.tsx`, `src/features/preview/PreviewPane.tsx` (Modify), `src/features/preview/PreviewPane.test.tsx` (Modify)
**Depends:** T11, U0 approval, T10; command contract from T16. **Parallel with:** T18, T20, T21.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first: rotate button calls `rotate_file(id, true)` and applies rotation from returned `rotated_deg`; preview never rewrites image; a no-text file shows the approved sentence "No words were found on this one. Call it {name}, dated {date}." with an editable name, no red error; unreadable shows its sentence and Try reading again; locked PDF shows the plain "This PDF needs its password" state in ordinary ink with no red error, explaining no OCR ran and the file still files normally, with no retry loop; rotate failure dismissible.
- [ ] Implement controls and states per U0; Space opens preview without scroll; shortcuts inert in text fields; accessible labels.
- **Acceptance:** `npm test -- src/features/preview`; acceptance checklist evidence attached.

### Task T20 — Folder rail, Open Vault Folder, undo and recovery notice UI [UI — needs approved U0]

**Branch:** `ui/m2-vault-rail`
**Owns:** `src/features/vault/DrawerView.tsx`, `src/features/vault/DrawerView.test.tsx`, `src/features/desk/Drawers.tsx` (Modify), `src/features/vault/ipc.ts`, `src/features/undo/MessageSlip.tsx`, `src/features/undo/MessageSlip.test.tsx`, `src/features/recovery/RecoveryNotice.tsx`, `src/features/recovery/RecoveryNotice.test.tsx`
**Depends:** T11, U0 approval, T9; command contracts T15/T8. **Parallel with:** T18, T19, T21.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first: clicking a drawer opens it (papers grouped by year) and never files or chooses a shelf; a filed paper can be previewed, moved, renamed, shown as text and given a reminder; Open Vault Folder calls the opener with the Vault path; counts and order come from the backend, not hard-coded; the message slip sits above the drawer it is about, offers Undo (and Cmd/Ctrl+Z) for filing, move, rename, snooze and done, reports refusal or a suffixed restore, and dismisses after 8 s; recovery notice appears after startup recovery (including ambiguous metadata matches) and dismisses; 90-character filename wraps/truncates with full name reachable; no hairlines as only control boundary.
- [ ] Implement components with keyboard focus and screen-reader labels.
- **Acceptance:** `npm test -- src/features/vault src/features/undo src/features/recovery`; checklist evidence attached.

### Task T21 — Coming Up strip and panel UI [UI — needs approved U0]

**Branch:** `ui/m2-coming-up`
**Owns:** `src/features/reminders/ComingUp.tsx`, `src/features/reminders/ComingUp.test.tsx`, `src/features/reminders/ipc.ts`
**Depends:** T11, U0 approval, T10; command contract from T17. **Parallel with:** T18, T19, T20.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first (mock IPC): the desk's Coming Up card renders nothing when nothing is due within 30 days (no empty card, badge or dot); the list opens from the top bar even when empty with plain empty state; overdue first then due within 30 days; View opens preview callback; Snooze offers Tomorrow/3 days/1 week/date; Done calls `done_reminder` and shows Undo; the card says when something is due today or overdue; permission-denied status shown as a plain status line with no red error when relevant; no direct OS notification calls in UI.
- [ ] Implement the desk card and the list view from `coming_up(today)`.
- **Acceptance:** `npm test -- src/features/reminders`; card-absent test passes; checklist evidence attached.

### Task T22 — M2 wiring and integration flow

**Branch:** `feat/m2-wire-commands`
**Owns:** `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src/App.tsx` (Modify), `src-tauri/tests/m2_flow.rs`
**Depends:** T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T37, T38, T39, T40. **Parallel with:** none.

- [ ] Register all M2 commands (`snap_*`, `coming_up`/reminder actions, `rotate_file`, `undo_last`, `vault_tree`, recovery report, notification permission, `qr_*`, amount fields in `suggest_file`/`file_file` and amount commands) and plugins (including `tauri-plugin-notification`) in `lib.rs`/`commands/mod.rs`; wire components into `App.tsx`: drawers and open-drawer view, Open Vault Folder, snap button/modal, Coming Up card absent when nothing due + list, rotate control, message slip, recovery notice, QR view, amount/currency in the sentence; wire keyboard map (Cmd/Ctrl+K, Cmd/Ctrl+Z, J/K/arrows, Enter, 1-6, P, Space, M) and single-key guard for text fields; keep Mute always visible in TopBar.
- [ ] Failing integration test first in `tests/m2_flow.rs`: temp vault watched Inbox import (including HEIC where available and a locked PDF), start snap server on loopback, QR-fragment pair + upload, rotate uploaded image and re-OCR, set reminder + list Coming Up + mocked notification delivery, import invented QR-only image and PDF with two codes, file under `QR Codes/<Kind>/`, search by person/app/kind, open without storing secret, file an invented Philippine receipt with PHP total and a foreign receipt with `$` currency guess, reopen with metadata v2, simulate crash recovery and undo; assert metadata/index/disk agree.
- [ ] Run `cargo test --manifest-path src-tauri/Cargo.toml --test m2_flow`, `npm test`, `npm run build`, `cargo test --manifest-path src-tauri/Cargo.toml`.
- **Acceptance:** full M2 command flow passes; `App.tsx` is only wiring; no parallel task paths modified; design acceptance checklist evidence for wired screens.

### Task T23 — M2 acceptance gate

**Branch:** `feat/m2-acceptance`
**Owns:** `src-tauri/tests/m2_slice.rs`, `docs/testing/m2-smoke.md`
**Depends:** T11, T22, T37, T38, T39, T40. **Parallel with:** none.

- [ ] `tests/m2_slice.rs`: real temp dirs: watcher imports a file placed in Inbox; QR-fragment HTTP pairing and upload with an authenticated client; typed-code lockout; CSP header check; rotating re-OCRs; locked PDF exits OCR queue as `needs_password` and files normally; filing moves with journal/undo; deleting SQLite index rebuilds reminders from `.ligpit` with exact fields; notification mock fires once while running; invented QR payment code with valid/invalid CRC, Wi-Fi/link/sign-in code, two codes on one PDF page, QR-only image filed under `QR Codes/<Kind>/`, receipt with QR stays in Receipts, search by person/app/kind finds only safe fields and no secret or full account string appears in `.ligpit`, SQLite/FTS, logs or notifications, original bytes unchanged; invented papers from the Philippines and other countries with PHP, JPY, USD, SGD and EUR amounts stored as whole minor units with ISO 4217 codes, `1,234.50` and `1.234,50` parse, `590.5` becomes 590.50 marked for check, `$` guess is marked, old v1 metadata loads and writes v2, backfill suggestions never replace typed values, and filing never blocks on a missing or doubtful amount.
- [ ] `docs/testing/m2-smoke.md` manual steps on MacBook Air M4 + iPhone 17 Pro Max: watched Inbox copy, synced folder note with no warning color (iCloud Drive/OneDrive), AirDrop HEIC intake, 50-file drag/drop responsiveness, Phone Snap QR scan with no typed code over `http://<lan-ip>:<port>/#...`, secret cleared from address bar, typed address + six-digit code path, wrong-code lockout, uploads use plain HTTP warning, closing modal revokes upload, macOS Local Network/firewall allow+deny, guest-network AirDrop/USB/Nearby Share fallback message, real cross-volume move to USB, undo, Finder rename + edit in another app + rebuild, rotation, no-text, password PDF plain needs-password state (no red error), Coming Up strip hidden when nothing due and View/Snooze/Done, local notification while running, invented QR codes of every kind grouped and searchable in the QR view, original shown large on a plain background ready to scan, link address shown before an explicit open, single-use/expiry/fixed-amount marks, six drawers unchanged, invented Philippine and foreign receipts showing total/currency/direction in the sentence, sorted currency without pop-ups, missing amount left empty, currency guess marked.
- [ ] Coordinator gate close: set version `0.2.0` in every version field, add the `0.2.0` entry to `CHANGELOG.md`, and create annotated tag `v0.2.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Acceptance:** automated checks pass; every manual step has pass/fail/date on test hardware; QR tests use invented codes only and prove no secret or full account string is stored; amount tests use whole minor units and invented papers from several countries and currencies; version `0.2.0`, changelog entry and annotated tag `v0.2.0` are in place; failures become follow-up tasks before M3 UI merges.

### Task T37 — QR code reader, kinds and filing (M2, backend)

**Branch:** `feat/m2-qr-core`
**Owns:** `src-tauri/src/qr/mod.rs`, `src-tauri/src/qr/reader.rs`, `src-tauri/src/qr/emvco.rs`, `src-tauri/src/qr/classify.rs`, `src-tauri/src/qr/store.rs`, `src-tauri/src/commands/qr.rs`, `src-tauri/src/db.rs` (Modify), `src-tauri/Cargo.toml` (Modify), `src-tauri/Cargo.lock` (Modify), `docs/licenses/THIRD_PARTY_NOTICES.md` (Modify), `src-tauri/tests/qr.rs`
**Depends:** T11, T2, T4, T5, T6, T8, T13 (Cargo files). **Parallel with:** T14, T15, T16, T17.

- **Interfaces (Produces commands):** `QrKind = payment | wifi | link | contact | ticket_or_pass | event | sign_in_code | other`; `qr::scan_image(&DynamicImage) -> Vec<QrHit>` and `qr::scan_document(bytes, ext) -> Result<Vec<QrHit>>` (images, and PDF pages rendered through PDFium; several codes per page with page index and rects); `qr::classify(payload) -> QrClassification { kind, person_label, app_label, masked_details, marks: { looks_single_use, expiry, fixed_amount }, needs_kind_choice }`; `emvco::parse_mpm(payload) -> Result<EmvMpm, EmvError>` (CRC check, name/city/country/amount read without returning or storing account strings); safe QR metadata `{version, sha256, last_known_rel_path, kind, person_label, app_label, masked_details, marks}` in `.ligpit/qr/<sha256>.json`; commands `qr_scan(file_id)`, `qr_list(kind: Option<QrKind>, query: Option<String>)` (filters by person, app or kind using only safe fields), `qr_open(id) -> { original_bytes_or_page, kind, person_label, app_label, masked_details, marks, link_address: Option<String> }` (link address decoded from the original in memory only; no secret returned), `qr_update(id, {kind, person_label, app_label}) -> QrEntry` (safe refile under `Vault/QR Codes/<Kind>/`).
- [ ] Add the recommended reader `rqrr` 0.11.0 (`=0.11.0`) only after owner approval of the architecture section 14 recommendation; `deny.toml` stays unchanged (MIT, Apache-2.0 and ISC already allowed), and regenerate notices with `node scripts/check-licenses.mjs --write`; if the license check fails, stop and report it with no exception. T37 owns this Cargo/notices change; no dependency is added by the docs plan.
- [ ] Failing tests first with invented codes generated in test code only (never a real person's code, account or password): EMVCo MPM payment payload with valid CRC, wrong CRC, tag 59 name present and absent (typed person label fallback), tag 60 city present and absent, fixed amount tag 54, dynamic point-of-initiation 12, expiry mark when payload has an explicit expiry value; all eight kinds plus an ambiguous payload choosing Other and setting `needs_kind_choice`; two QR codes in one image and two on one PDF page found with page/rect and the original bytes unchanged; QR-only image filed under `Vault/QR Codes/<Kind>/` through the safe copy/move helper with suggested name `Ate-Joy_GCash_QR.png` from typed "Ate Joy" plus GCash, collision suffix, and no seventh drawer; a receipt/bill/ID containing a QR stays in its own drawer; QR files never overwritten; `.ligpit/qr/<sha256>.json`, whole `.ligpit` tree, SQLite rows/FTS, logs and notifications contain no sign-in secret, Wi-Fi password or full payment account string; `qr_open` re-reads full link address from the image without persisting it and never opens the link; Wi-Fi/otp secrets never returned or logged; index delete + rebuild restores safe QR entries; kind/label edit refiles safely and updates search; no network in any path.
- [ ] Implement TLV parser, CRC-16 (`1021`, init `FFFF`) and classifier as pure functions; wire `rqrr` on both macOS and Windows with identical decode and parse results; file QR-only pictures with the existing safe-filing helper; scan intake images/screenshots and PDF pages offline.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test qr` passes on both CI OSes; original bytes unchanged; no secret or full payment account string in `.ligpit`, index, logs or notifications; tests use only invented codes.

### Task T38 — QR view, kinds and labels [UI — look to be designed and approved by the owner; needs approved U0]

**Branch:** `ui/m2-qr-view`
**Owns:** `src/features/qr/QrView.tsx`, `src/features/qr/QrView.test.tsx`, `src/features/qr/QrOpen.tsx`, `src/features/qr/QrOpen.test.tsx`, `src/features/qr/ipc.ts`
**Depends:** T11, U0 approval, owner approval of the QR view look (UI spec section 25), T10, T37; command contract from T37. **Parallel with:** T18, T19, T20, T21 (disjoint folders).

- [ ] Follow the design guide and attach acceptance evidence. The QR view look (layout, visual design and final copy) must be designed and approved by the owner before implementation; UI spec section 25 fixes behavior only.
- [ ] Failing component tests (mock IPC): entries grouped by kind Payment, Wi-Fi, Link, Contact, Ticket or pass, Event, Sign-in code and Other; search/filter by person, app or kind; rows show only kind, labels, masked details and marks, with no secret or full payment account string in DOM text or accessible names; open shows the original image or PDF page drawn on canvas large and bright on a plain background ready to scan; a PDF page with several codes shows the original page and the selected code; a link shows its full address before an explicit Open link action and never opens by itself; no Pay and no Connect to Wi-Fi action; marks show looks single-use, expiry and fixed amount; when unsure the code starts as Other and the person chooses a kind; editing a label shows suggested name `Ate-Joy_GCash_QR.png`; a QR-only picture is not a seventh drawer and the six drawers stay unchanged; a receipt/bill/ID with a QR stays in its drawer; opening reads details again from the image; Esc closes the open code and returns focus to the row.
- [ ] Implement accessible components from the owner-approved look; draw original images and PDF pages on canvas from IPC bytes (no `<img>`, `data:` or `blob:`), call only T37 commands, and add no network, payment, Wi-Fi connection or automatic link opening.
- **Acceptance:** `npm test -- src/features/qr`; owner approval of the look recorded; acceptance checklist evidence attached; no secret or full account string rendered, stored or announced.

### Task T39 — Amount and currency reading, metadata and backfill (M2, backend)

**Branch:** `feat/m2-amounts-core`
**Owns:** `src-tauri/src/amounts.rs`, `src-tauri/src/commands/amounts.rs`, `src-tauri/src/metadata.rs` (Modify), `src-tauri/src/db.rs` (Modify), `src-tauri/src/commands/files.rs` (Modify), `src-tauri/tests/amounts.rs`
**Depends:** T11, T4, T6, T7, T8, T37; owner answers to the amounts open questions (architecture section 15). **Parallel with:** T14, T15, T16, T17.

- **Interfaces (Produces commands):** `MoneyDirection = out | in | not_payment`; `ParsedAmount { minor_units: i64, needs_check: bool }`; `AmountReading { total_minor: Option<i64>, currency: Option<String>, money_direction: Option<MoneyDirection>, amount_needs_check: bool, currency_is_guess: bool, source: AmountSource }` where `AmountSource = read | typed | backfill`; `amounts::parse_minor(text, currency) -> Result<ParsedAmount, AmountError>` (integer math only, local static ISO 4217 minor-unit table, no floats); `amounts::read_total(text, doc_kind, context) -> AmountReading`; `amounts::resolve_currency(page_clues, money_prefs) -> CurrencyChoice`; `.ligpit/money.json` `{version, usual_currency, shop_currencies}` load/save; metadata v2 fields `{amount_minor, currency, money_direction, amount_needs_check, currency_is_guess, amount_source}`; `amounts::backfill_from_ocr(vault, db) -> BackfillReport`; commands `suggest_file`/`file_file` extended with the amount fields and `set_amount(id, ...)` for a filed paper.
- [ ] Failing tests first with invented papers from several countries and currencies, including Philippine ones (PHP, USD, SGD, JPY, EUR, KWD): total chosen over subtotal, tax, cash given, change, balance and minimum due; full bill amount distinct from minimum due; direction out, in and not_payment; amounts stored as whole minor units with ISO 4217 codes, no floating point; PHP/USD/EUR 2 decimals, JPY 0, KWD 3; `1,234.50` and `1.234,50`; `590.5` for a 2-decimal currency -> 59050 with `amount_needs_check = true`; ambiguous separators or missing amount stay empty or marked; explicit code/symbol first; `$` uses country/address/tax clues, else asks in the sentence, else uses last shop choice then usual currency and sets `currency_is_guess = true`; batch never asks once per paper; filing never blocked by missing/doubtful; metadata version 1 without amount fields loads, write upgrades to version 2, version 3 is rejected untouched; typed values never overwritten by backfill; backfill from saved OCR marks suggestions and is idempotent; deleting index rebuilds amount fields from metadata; old index schema rebuilds.
- [ ] Implement integer minor-unit parser and local ISO 4217 table, total/direction rules, currency clue/guess resolution, metadata v1/v2 compatibility (version 1 and 2 accepted; writes version 2; newer rejected untouched), money.json preferences, index projection and safe backfill from `.ligpit/ocr`.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test amounts`; no floats for amounts; old metadata loads; filing never blocked; no new dependency.

### Task T40 — Amount and currency in the filing sentence [UI — needs approved U0]

**Branch:** `ui/m2-amounts-sentence`
**Owns:** `src/features/desk/Sentence.tsx` (Modify), `src/features/desk/Sentence.test.tsx` (Modify), `src/features/desk/messages.ts` (Modify), `src/features/desk/AmountField.tsx`, `src/features/desk/AmountField.test.tsx`, `src/lib/ipc.ts` (Modify)
**Depends:** T11, U0 approval, T9, T39; command contract from T39. **Parallel with:** T18, T19, T20, T21, T38.

- [ ] Follow the design guide and attach acceptance evidence. Failing component tests (mock IPC): the sentence shows total, currency and direction as editable whole-message slots when known; missing or doubtful amount stays empty or marked without a red error; currency guess is marked as a guess; `$` ambiguity asks in the sentence, never with a pop-up; a 50-file batch does not ask once per paper, uses the marked shop/usual guess and lets the person fix a sentence; `590.5` is shown as 590.50 with a check mark; editing amount/currency/direction sends the fields to T39; filing is never blocked by a missing or doubtful amount; the layout follows the T9 reserved space and passes 90-character filename and long amounts.
- [ ] Implement the sentence slots and editable amount/currency/direction fields using U0 tokens, existing whole-message rules and T39 commands; no pop-up, no blocking dialog, no network.
- **Acceptance:** `npm test -- src/features/desk`; `npm run build`; batch test proves no per-paper prompt; acceptance checklist evidence attached.

## Milestone 3 — PDF tools (v0.3)

**Parallel rules for M3:** T25, T26, T27, T28, T29 depend only on T24 and own separate modules/tests, so all five run in parallel. T30 alone wires commands into `lib.rs`/`commands/mod.rs`; T31 is the only M3 task that edits `App.tsx`/`PreviewPane.tsx` and is [UI — needs approved U0]; T32 is the gate. Every tool works on temp copies and previews before Confirm; Cancel deletes temp. In-place tools (Compress, Clean Scan, Sign) back up and replace only on Confirm with Undo; new-file tools (Merge, True Redact) never replace or back up a source. Password-protected PDFs show the plain needs-password state with no red error and disable tools.

### Task T24 — PDF tool core, save pipelines and fixtures

**Branch:** `feat/m3-pdf-core`
**Owns:** `src-tauri/src/pdf/tools.rs`, `src-tauri/src/pdf/mod.rs` (Modify), `src-tauri/src/pdf/redact.rs` (stub), `src-tauri/src/pdf/compress.rs` (stub), `src-tauri/src/pdf/merge.rs` (stub), `src-tauri/src/pdf/clean.rs` (stub), `src-tauri/src/pdf/sign.rs` (stub), `src-tauri/tests/pdf_core.rs`, `src-tauri/tests/common/pdf_fixtures.rs`
**Depends:** T5, T15, T23. **Parallel with:** none before it; T25–T29 start after it.

- **Interfaces (Produces):** `tools::begin_inplace_edit(vault, path) -> InplaceSession { id, original, temp, backup_id, original_bytes }`; `tools::confirm_inplace_edit(session, output: &[u8]) -> ConfirmResult { path, sha256, before_bytes, after_bytes, backup_id }` (backup via `fsops::backup_before_replace`, atomic sibling temp replace, metadata migrated to new hash, re-OCR only when the tool drops the text layer, index updated, undo entry); `tools::begin_new_file(vault, suggested_name, source_path) -> NewFileSession`; `tools::confirm_new_file(session, output: &[u8], options: NewFileOptions { queue_ocr: bool }) -> NewFileResult { path, sha256, bytes }` (unique name in Inbox, no replacement, **no backup of the source**, fresh metadata, fresh OCR, never copies old OCR text, notes or snippets); `tools::cancel(session)`; `pdf_fixtures` builds synthetic PDFs (text, hidden text, off-page text, metadata, annotation, incremental revision, images) using `lopdf`, and reuses T5's locked fixture read-only.
- [ ] Failing tests first: cancel deletes temp and original is byte-identical for both session kinds; `confirm_inplace_edit` backs up, replaces atomically, migrates metadata, updates index, leaves undo entry; injected write/fsync failure leaves original untouched; backup failure aborts before replace; `confirm_new_file` leaves original byte-identical, creates no backup anywhere, writes fresh metadata/OCR and never copies source notes/OCR; session ids cannot escape app-data temp; locked PDF fixture returns the plain needs-password result rather than a crash.
- [ ] Implement shared pipeline; declare submodules in `pdf/mod.rs` and create compiling stubs for the five tool modules (T25–T29 replace their own stubs without editing `pdf/mod.rs`); tools return bytes from pure functions, never write the Vault themselves.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test pdf_core`; True Redact and Merge cannot reach backup or replace code; no tool bypasses confirm.

### Task T25 — True Redact saving a new file [highest priority]

**Branch:** `feat/m3-pdf-redact`
**Owns:** `src-tauri/src/pdf/redact.rs` (Modify stub), `src-tauri/tests/redact.rs`
**Depends:** T24. **Parallel with:** T26, T27, T28, T29.

- **Interfaces (Produces):** `redact::apply(input: &[u8], boxes: &[RedactBox { page, x, y, w, h }]) -> Result<Vec<u8>>`; `redact::inspect(input) -> RedactReport` (page count, text/metadata/annots/revisions present, warning data); `redact::suggested_name(original_name) -> String` returning `<name>_redacted.pdf`.
- [ ] Failing test first in `tests/redact.rs` using `pdf_fixtures::secret_pdf()`: control extraction via pdfium-render MUST find `TOPSECRET-4242`, `SECRET-HIDDEN` and `SECRET-OFFPAGE`; control `lopdf` parse MUST find `SECRET-META`, `SECRET-ANNOT`, `SECRET-REV` and `/Prev`. Apply redaction over the visible text using T24's new-file path and assert: (a) output path ends `_redacted.pdf`, original still exists byte-identical, and no backup file or copy of the original exists under `Vault/.ligpit/backups`; (b) pdfium-render text extraction on output returns empty (image-only) and contains no secret; (c) `lopdf` parse finds no `/Prev`, one xref revision, no `/Annots`, `/AcroForm`, `/Names`, `/EmbeddedFiles`, `/Metadata`, empty/absent `/Info`, and decompressed streams/raw bytes contain none of the secret literals; (d) pixels inside boxes have luma < 10 and sampled pixels outside match pre-redaction render within tolerance; (e) every `.ligpit` file and every SQLite row/FTS text tied to the redacted hash contains none of the secret literals, fresh metadata has no carried notes, and fresh OCR is queued and stores empty text; the untouched original's own records may still contain the secret because the original remains; (f) invalid/empty boxes rejected; locked PDF fixture returns the plain needs-password result rather than an error.
- [ ] Implement rendering every page at 200 DPI via PDFium, filling boxes opaque black in `image`, assembling image-only PDF from JPEG pages with `lopdf`, no original objects/metadata/bookmarks; never write a backup.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test redact` passes including control and leak assertions; UI/T30/T32 agree original stays and still contains the information.

### Task T26 — Compress with exact sizes

**Branch:** `feat/m3-pdf-compress`
**Owns:** `src-tauri/src/pdf/compress.rs` (Modify stub), `src-tauri/tests/compress.rs`
**Depends:** T24. **Parallel with:** T25, T27, T28, T29.

- **Interfaces (Produces):** `compress::plan(input, target: CompressTarget) -> CompressPlan { before_bytes, after_bytes, met, steps, preview_pdf }` where `CompressTarget = Under2Mb | Under5Mb | Balanced`; `compress::apply(plan)` bytes.
- [ ] Failing tests first: large-image fixture shrinks for Balanced and reports exact before/after bytes matching actual length; Under 5 MB and Under 2 MB meet targets or return `met=false` with smallest achieved size; text layer survives (extracted text still found); no target path rasterizes text; long-edge caps 2200/1600/1200 and JPEG ladder 85/70/55/40 deterministic; locked PDF rejected with the plain needs-password result; confirm uses in-place backup/undo and metadata migration; Cancel leaves original untouched; text-preserving output needs no forced re-OCR.
- [ ] Implement lossless cleanup then `lopdf` image XObject replacement using `image`, trying ladder until target met.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test compress`.

### Task T27 — Merge and reorder PDFs and photos

**Branch:** `feat/m3-pdf-merge`
**Owns:** `src-tauri/src/pdf/merge.rs` (Modify stub), `src-tauri/tests/merge.rs`
**Depends:** T24. **Parallel with:** T25, T26, T28, T29.

- **Interfaces (Produces):** `merge::plan(inputs: &[MergeInput]) -> MergePlan { pages: Vec<PageRef { source_index, source_kind: Pdf | Image, page_index, rotation, width, height }>, total_pages }`; `merge::apply(inputs, order: &[PageRef]) -> Result<Vec<u8>>`; thumbnails rendered through PDFium for PDF pages and `image`/decode for photos.
- [ ] Failing tests first: merge PDFs preserves page count/order (check extracted text per page); photos (JPEG, PNG, WebP, TIFF, HEIC on macOS) become one page each with EXIF orientation applied and image fitted to page; mixed front/back ID example (photo + photo + PDF) reorders correctly; rotated PDF page keeps `/Rotate`; locked PDF input returns the plain needs-password result and no output; corrupt input readable error; output assembled with `lopdf` into new Inbox file with unique name, sources byte-identical, no zero-page output.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test merge`.

### Task T28 — Clean Scan (deskew, crop, shadows)

**Branch:** `feat/m3-pdf-clean-scan`
**Owns:** `src-tauri/src/pdf/clean.rs` (Modify stub), `src-tauri/tests/clean.rs`
**Depends:** T24. **Parallel with:** T25, T26, T27, T29.

- **Interfaces (Produces):** `clean::analyze(image_or_pdf) -> CleanParams { angle_deg, crop_rect, shadow_strength }`; `clean::apply_page(img, params) -> RgbImage`; output PDF builder from processed page images at 300 DPI; a photo input always produces a new PDF and the photo is kept; preview before/after images; handles photos including HEIC when decoded.
- [ ] Failing tests first: synthetic page skewed +4° deskews within 1°; dark border crop removes border keeping 12 px margin; gradient shadow fixture lowers illumination variance while preserving text contrast; PDF page pipeline at 300 DPI; locked PDF rejected with the plain needs-password result; output image-only PDF re-OCRed after confirm; in-place backup/undo and metadata migration for PDFs; a photo yields a new uniquely named PDF in Inbox, the photo stays byte-identical and nothing is replaced; Cancel leaves original untouched.
- [ ] Implement projection-profile angle search ±8°, edge crop with safety margin, blurred-background division, cap 50 MP.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test clean`.

### Task T29 — Sign with reused local signature store

**Branch:** `feat/m3-pdf-sign`
**Owns:** `src-tauri/src/pdf/sign.rs` (Modify stub), `src-tauri/src/signature_store.rs`, `src-tauri/tests/sign.rs`
**Depends:** T24. **Parallel with:** T25, T26, T27, T28.

- **Interfaces (Produces):** `sign::apply(input, placements: &[SignPlacement { page, x, y, w, h, image_png }]) -> Result<Vec<u8>>`; signature store in app-data `signatures/default.png` (never in the Vault): `signature_store::{save_png(app_data, bytes), load_png(app_data), delete(app_data), path(app_data)}`. Saving once is reusable across PDFs; delete removes the file.
- [ ] Failing tests first: place signature on fixtures with page rotation 0/90/180/270 and assert PDFium render shows signature pixels inside expected rect, not mirrored/offset; text layer unchanged; no `/Annots` added; no cryptographic claim; invalid PNG rejected; locked PDF rejected with the plain needs-password result; save -> load -> delete round trip writes only under app-data `signatures/`, never inside Vault; delete removes file; in-place backup/undo and metadata migration; Cancel untouched.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test sign`; no signature bytes ever land in the Vault.

### Task T30 — PDF commands and wiring

**Branch:** `feat/m3-pdf-commands`
**Owns:** `src-tauri/src/commands/pdf.rs`, `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/tests/pdf_flow.rs`
**Depends:** T25, T26, T27, T28, T29. **Parallel with:** none.

- **Interfaces (Produces commands):** `pdf_compress_plan(file_id, target) -> { token, before_bytes, after_bytes, met, steps }` / `pdf_compress_confirm(token)`; `pdf_merge_plan(file_ids) -> { token, pages, total_pages }` (PDFs or photos) / `pdf_merge_confirm(token, order)`; `pdf_clean_plan(file_id) -> { token, angle_deg, crop, preview_before, preview_after }` / `pdf_clean_confirm(token)`; `pdf_sign_plan(file_id, placements) -> { token, preview_png }` / `pdf_sign_confirm(token)`; `pdf_redact_plan(file_id, boxes) -> { token, inspect }` / `pdf_redact_confirm(token) -> { new_path, original_kept: true, original_still_contains_info: true }`; `pdf_cancel(token)`; `signature_load()`, `signature_save(png_bytes)`, `signature_delete()`.
- [ ] Failing integration test first in `tests/pdf_flow.rs`: for in-place tools (Compress, Clean Scan on a PDF, Sign), plan/cancel leaves original byte-identical, plan/confirm replaces atomically, returns before/after sizes, migrates metadata to new hash, keeps backup, and Undo restores original. For Merge, confirm creates a new unique Inbox file (PDFs + mixed photos/HEIC where available) and sources stay byte-identical with no backup. Clean Scan on a photo behaves like a new-file tool: a new PDF, the photo byte-identical, no backup. For True Redact, confirm creates `<name>_redacted.pdf`, leaves original byte-identical, creates no backup, fresh metadata/OCR with no secret in `.ligpit` or index rows tied to redacted hash, and response carries `original_still_contains_info: true`. Unknown/expired tokens rejected; locked PDF fixture returns the plain needs-password result for every tool; signature save/load/delete only under app data.
- [ ] Register commands in `lib.rs`/`commands/mod.rs`; tokens are server-side random ids mapped to app-data temp sessions, expiring after 30 minutes or app restart (startup cleans old temp dirs); no command accepts arbitrary output paths.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test pdf_flow`; redaction never touches backup/replace/undo-restore paths.

### Task T31 — PDF tools UI [UI — needs approved U0]

**Branch:** `ui/m3-pdf-tools`
**Owns:** `src/features/pdf/PdfToolsMenu.tsx`, `src/features/pdf/CompressPanel.tsx`, `src/features/pdf/MergePanel.tsx`, `src/features/pdf/CleanPanel.tsx`, `src/features/pdf/SignPanel.tsx`, `src/features/pdf/RedactPanel.tsx`, `src/features/pdf/ipc.ts`, `src/features/pdf/PdfToolsMenu.test.tsx`, `src/features/pdf/CompressPanel.test.tsx`, `src/features/pdf/MergePanel.test.tsx`, `src/features/pdf/CleanPanel.test.tsx`, `src/features/pdf/SignPanel.test.tsx`, `src/features/pdf/RedactPanel.test.tsx`, `src/App.tsx` (Modify), `src/features/preview/PreviewPane.tsx` (Modify)
**Depends:** U0 approval, T30. **Parallel with:** none in M3.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first (mock IPC): Compress shows three targets, exact before/after sizes, "target not met" when `met=false`, Confirm calls confirm + shows Undo, Cancel calls `pdf_cancel`; Merge accepts PDFs and photos (file picker accepts both; front/back ID case), thumbnails with drag and keyboard reorder, confirmation; Clean before/after slider + params, and for a photo "Makes a new PDF. Your photo is kept."; photos offer only Merge and Clean scan; Sign has draw/type canvas, saves signature once locally (app data, never Vault), reuses on next open, Delete removes it, label "visual signature only"; Redact draws boxes, requires at least one, shows inspect warnings and image-only warning, after Confirm plainly says "Saved as <name>_redacted.pdf. The original still contains the information." with no Undo-replace promise; locked PDF shows the plain "This PDF needs its password" state with no red error and disables tools; panels emit a completion callback for Compress/Merge success (wired to sound in T33).
- [ ] The tools are a menu beside Rotate that opens one dialog per tool, as in the UI spec; there is no side pane.
- [ ] Implement panels and keyboard-accessible controls per U0; all previews come from backend temp tokens; no client-side PDF mutation.
- **Acceptance:** `npm test -- src/features/pdf`; `npm run build`; cancel leaves original untouched; redaction never claims original was removed; checklist evidence attached.

### Task T32 — M3 acceptance gate

**Branch:** `feat/m3-acceptance`
**Owns:** `src-tauri/tests/m3_slice.rs`, `docs/testing/m3-smoke.md`
**Depends:** T31. **Parallel with:** none.

- [ ] `tests/m3_slice.rs`: end-to-end commands over synthetic fixtures: compress large-image PDF to target and assert exact before/after sizes + text preserved + Undo restores; merge/reorder PDFs and ID photos and check extracted text order/pages; clean skewed/shadowed scan and assert metrics + re-OCR queued; sign rotated page and verify pixels + saved signature store outside Vault + delete; redact secret fixture and run the full extraction/raw-stream/pixel/no-`.ligpit`/no-index proof with original unchanged and no backup; locked PDF plain needs-password state for every tool.
- [ ] `docs/testing/m3-smoke.md` manual steps on MacBook Air: open a real-looking PDF and a locked bank-statement PDF (plain needs-password state with no red error, file normally), try each tool, Cancel leaves original unchanged, Confirm shows exact before/after sizes, Undo restores in-place tools, True Redact saves `<name>_redacted.pdf` and plainly tells user original still contains the information (verify original still there, no backup, search cannot find secret in redacted copy), merge PDFs + front/back ID photos, signature save/reuse/delete, visual checks.
- [ ] Coordinator gate close: set version `0.3.0` in every version field, add the `0.3.0` entry to `CHANGELOG.md`, and create annotated tag `v0.3.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Acceptance:** automated checks pass; manual steps recorded with dates; version `0.3.0`, changelog entry and annotated tag `v0.3.0` are in place.

## Milestone 4 — Money page (v0.4)

**Parallel rules for M4:** every M4 task starts after M3 gate T32; T41 depends on T32, T39, T40 and the owner's answers to the Money open questions (architecture section 16). T42 depends on T41 and owner approval of the Money page look (UI spec section 26). T43 is the gate and owns the v0.4.0 tag. Its look is to be designed and approved by the owner; charts must be readable without color and as a table.

### Task T41 — Money totals, links, subscriptions and CSV export (M4, backend)

**Branch:** `feat/m4-money-core`
**Owns:** `src-tauri/src/money/mod.rs`, `src-tauri/src/money/aggregate.rs`, `src-tauri/src/money/links.rs`, `src-tauri/src/money/subscriptions.rs`, `src-tauri/src/money/export.rs`, `src-tauri/src/commands/money.rs`, `src-tauri/src/db.rs` (Modify), `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/tests/money.rs`
**Depends:** T32, T39, T40; owner answers to the Money page open questions (architecture section 16). **Parallel with:** none (T42 follows).

- **Interfaces (Produces commands):** `money::summary(range) -> MoneySummary` with `spending_by_month`, `spending_by_shop`, `spending_by_drawer_or_type`, `bills_due_soon`, `subscriptions`, each total keyed by currency and carrying source file ids/hashes; `money::suggest_links() -> Vec<LinkSuggestion>` and `confirm_link(ids)`, `undo_link(group_id)`; `money::subscriptions() -> Vec<SubscriptionRow { shop, yearly_total, currency, charges, price_changes }>`; `money::export_csv() -> String`; typed exchange rates `set_exchange_rate(from, to, rate, date)` stored with rate and date; commands `money_summary`, `money_suggest_links`, `money_confirm_link`, `money_undo_link`, `money_export_csv`, `money_set_rate`, `money_set_subscription_mark`; `.ligpit/money.json` extended with optional `links`, `exchange_rates`, `subscription_marks` while version 1 files load with defaults.
- [ ] Failing tests first with invented filed papers from several countries and currencies, including Philippine ones (PHP, USD, SGD, JPY, EUR, KWD): spending by month, shop, drawer and type; bills due soon and total per currency; subscriptions with yearly total and price change from same shop, similar amount, regular dates at least three charges, or marked by the person; every number returns the papers it came from; month = payment date else paper date; covers filed papers only (Inbox papers excluded); one total per currency never added together; typed exchange rate stored with rate and date and applied per currency pair only after typing, no online rates; duplicate suggestions from amount, shop, reference number and dates, show possible double until confirmed, confirmed group counts once, undo restores; refund, installment and part-payment rules exactly per owner answers; missing dates listed as undated; CSV export RFC 4180 quoting and formula-injection guard on trimmed cells starting with `=`, `+`, `-`, `@`, tab or carriage return, whole minor units and ISO 4217 codes; no bank connections, advice or budgets; deleting index rebuilds from metadata and `.ligpit/money.json`; old v0.2 `money.json` loads; no network anywhere.
- [ ] Implement the proposed rules confirmed in architecture section 16, file-paper-only queries, per-currency totals, typed-rate conversion (shown with rate and date), link suggestions/confirm/undo, subscription grouping, CSV guard and export; add only the index changes needed for queries and keep `.ligpit/money.json` as the source of truth.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test money`; no cross-currency addition; every total opens its source papers; CSV formula cells are guarded; rebuild keeps confirmed links, rates and subscription marks.

### Task T42 — Money page [UI — look to be designed and approved by the owner; needs approved U0]

**Branch:** `ui/m4-money-page`
**Owns:** `src/features/money/MoneyPage.tsx`, `src/features/money/MoneyPage.test.tsx`, `src/features/money/ChartTable.tsx`, `src/features/money/ChartTable.test.tsx`, `src/features/money/ipc.ts`, `src/features/shell/TopBar.tsx` (Modify), `src/App.tsx` (Modify)
**Depends:** T32, T41, U0 approval, owner approval of the Money page look (UI spec section 26). **Parallel with:** none.

- [ ] Follow the design guide and attach acceptance evidence. The Money page look (layout, visual design, final copy, entry point and keyboard map) must be designed and approved by the owner before implementation; UI spec section 26 fixes behavior only.
- [ ] Failing component tests (mock IPC): the page says it covers filed papers only; default view is "Spending"; "Money in" is optional and the words "cash flow" appear only when both are present; spending by month, shop and drawer or type, bills due soon and their total, subscriptions with yearly total and price changes; every number opens the papers it came from; one total per currency and never across currencies; converted total shows the typed rate and its date next to it; no online-rate action or network call; possible double shown until confirmed; confirm and undo link actions call T41 commands; charts have a table view and are readable without color (pattern, label or text, never color alone); CSV export action calls T41 and shows the saved result; empty state for no filed papers; no advice, budgets, limits or bank connections; 960x640, 90-character names and large amounts do not break layout.
- [ ] Implement accessible components per the owner-approved look using U0 tokens and T41 commands; render every chart with a table equivalent and non-color cues; no network, no bank connections, no advice or budget controls.
- **Acceptance:** `npm test -- src/features/money`; `npm run build`; owner approval of the look recorded; acceptance checklist evidence attached.

### Task T43 — M4 acceptance gate and v0.4.0 tag

**Branch:** `feat/m4-acceptance`
**Owns:** `src-tauri/tests/m4_slice.rs`, `docs/testing/m4-smoke.md`
**Depends:** T41, T42. **Parallel with:** none.

- [ ] `tests/m4_slice.rs`: end-to-end over invented papers from the Philippines and other countries (PHP, USD, SGD, JPY, EUR): v0.1 metadata without amounts loads, writes v2, backfill suggestions fill only empty fields and never replace typed values; amounts stored as whole minor units with ISO 4217 codes and direction; `590.5` marked for check; `$` guess marked; filing not blocked; Money page covers filed papers only, totals per month/shop/drawer/type per currency, bills due soon, subscriptions yearly total and price change, every total returns source file ids, month rule, duplicate link suggestion confirm/undo counts one payment, refund/installment/part-payment rules from owner answers, typed exchange rate shown with rate/date, missing dates undated; CSV export formula injection guard; deleting SQLite index rebuilds amounts and money data from `.ligpit`; no network.
- [ ] `docs/testing/m4-smoke.md` manual steps on MacBook Air M4: invented Philippine and foreign receipts, bills and payslips filed through the sentence with amount/currency/direction, batch with ambiguous `$` does not ask once per paper, missing/doubtful amount leaves filing unblocked; Money page numbers open the papers they came from, Spending default and Money in optional, table view and readable without color, one total per currency, typed rate and date shown, duplicate suggestion confirm/undo, subscription yearly total and price change, CSV opens with formula cells guarded, old Vault with v0.1 metadata rebuilds and backfills suggestions without replacing typed values.
- [ ] Coordinator gate close: set version `0.4.0` in every version field, add the `0.4.0` entry to `CHANGELOG.md`, and create annotated tag `v0.4.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Acceptance:** automated checks pass; every manual step has pass/fail/date on test hardware; only invented papers used; version `0.4.0`, changelog entry and annotated tag `v0.4.0` are in place; failures become follow-up tasks before M5 launch work.

## Milestone 5 — Launch and polish (v1.0)

**Parallel rules for M5:** every M5 task starts after M4 gate T43. Existing task branch names keep their `m4` prefix (T33–T36 are not renumbered). T33 and T35 touch disjoint paths and run in parallel. T34 depends on T33, T2's baseline CI/licenses and the M1–M4 gates. T36 depends on T33, T34 and T43. All UI work needs approved U0 and follows the design guide's acceptance checklist.

### Task T33 — Settings, start-at-login, three sounds and gratitude card [UI — needs approved U0]

**Branch:** `feat/m4-settings-sound-gratitude`
**Owns:** `src-tauri/src/settings.rs` (Modify), `src-tauri/src/gratitude.rs`, `src-tauri/src/commands/settings.rs`, `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/tests/gratitude.rs`, `src-tauri/tests/settings.rs`, `src/lib/sound.ts`, `src/lib/sound.test.ts`, `src/features/settings/Settings.tsx`, `src/features/settings/Settings.test.tsx`, `src/features/settings/ipc.ts`, `src/features/gratitude/GratitudeCard.tsx`, `src/features/gratitude/GratitudeCard.test.tsx`, `src/App.tsx` (Modify)
**Depends:** U0 approval, T22, T31, T43. **Parallel with:** T35 (T34 after T33).

- **Interfaces (Produces commands):** `get_settings()/set_settings()` (vault path, mute, OCR language, `start_when_i_log_in` default false, version); `set_start_when_i_log_in(bool)` using `tauri-plugin-autostart` 2.7.0 (2.7.0 MIT OR Apache-2.0, verified from `plugins-workspace` LICENSE_MIT/LICENSE_APACHE-2.0); `get_launch_mode() -> { started_hidden }`; `rebuild_index()`; `record_value_event(kind: "filed" | "compressed", bytes_saved?) -> GratitudeState { filed_count, bytes_saved, first_reminder_used, show_card, dismissed }`; `dismiss_gratitude()`; `get_version()`; `notification_permission_state()`.
- [ ] Follow `docs/design/guide/README.md` and attach `docs/design/guide/acceptance.md` checklist evidence. Failing backend tests first: settings JSON persists mute/OCR language/`start_when_i_log_in: false` default and gratitude; `set_start_when_i_log_in(true)` enables the OS login item through the mocked autostart plugin, `false` disables it, failure returns plain message; when start-at-login launches the app, it starts hidden and keeps running offline so T17 notifications can fire; normal launch shows window; counters trigger gratitude card only at 15 filed, 25 MB saved (only positive after<before compress deltas), or first reminder Done, once per Vault; dismiss hides forever; deleting SQLite index does not reset counters or re-show card; no network in any path.
- [ ] Failing frontend tests first: `sound.ts` exposes exactly three event functions `fileArrived`, `fileFiled`, `pdfFinished` (compress or merge finished), each an oscillator+gain envelope with no audio files/network; Mute suppresses all three; AudioContext unlocks on first gesture; no sound on failure/search/hover/OCR/reminders/Escape; TopBar Mute stays visible; Settings toggles mute, OCR language, rebuild index, saved signature replace/delete, a "Start when I log in" switch (off by default) with plain copy, vault path, version; the switch copy explains Ligpit runs hidden/offline to deliver reminders and can be turned off here. Gratitude card: one corner card that takes no focus, one variant, plain honest zero-guilt copy with no pressure says Ligpit stays free and open source, makes support optional, includes one optional support link/button; never on first launch/before threshold; permanently dismissible; otherwise support links only in About/website. Attach design acceptance checklist evidence including 90-character filename, unreadable OCR and 50-file copy tests.
- [ ] About follows the UI spec: "League Peat", the approved Tagalog note word for word, a voice button only if a recording ships, and "Support on GitHub Sponsors" (the address is still needed from the owner). Sounds use the spec's recipes; the gratitude card waits for a clear desk.
- [ ] Register settings commands + autostart plugin in `lib.rs`/`commands/mod.rs`; wire App: `fileArrived` after import arrival, `fileFiled` after `file_file` success, `pdfFinished` after T31 Compress/Merge completion callback, record events, show card once; no sounds on anything else.
- **Tests/checks:** `cargo test --manifest-path src-tauri/Cargo.toml --test gratitude --test settings`; `npm test -- src/lib/sound.test.ts src/features/settings src/features/gratitude`; `npm run build`.
- **Acceptance:** tests prove exactly three sound events + mute, start-at-login off by default with mocked autostart and hidden launch, card once with optional support; rebuild index works from UI; design checklist evidence attached.

### Task T34 — Unsigned release pipeline and install instructions

**Branch:** `ci/m4-release`
**Owns:** `.github/workflows/release.yml`, `src-tauri/tauri.conf.json` (Modify), `scripts/sign-macos.sh`, `scripts/verify-macos-signatures.sh`, `docs/install.md`
**Depends:** T33, T2, M1–M4 gates, open decisions 6/7/8. **Parallel with:** T35.

- [ ] Release-only workflow (CI and license jobs stay in T2's `ci.yml`/`licenses.yml`): on version tag build macOS `.dmg`/`.app` and Windows per-user NSIS `.exe`; `tauri.conf.json` sets `bundle.macOS.signingIdentity: "-"`, bundles PDFium dylib, `tessdata_fast/eng.traineddata`, IBM Plex font files + OFL license, Windows `webviewInstallMode` per decision 6 and NSIS currentUser install; no signing secrets; artifacts + `SHA256SUMS.txt` attached to GitHub Release.
- [ ] `scripts/sign-macos.sh`: ad-hoc sign bundled PDFium dylib (and any nested dylib) then `.app` inside-out (`codesign --force --sign -`); `scripts/verify-macos-signatures.sh` runs `codesign --verify --deep --strict --verbose=2` and fails on unsigned nested code; `spctl -a -vv` expected to reject and documented.
- [ ] `docs/install.md`: exact macOS Gatekeeper alert names and System Settings > Privacy & Security > Open Anyway steps (Apple 102445/mh40616; state Open Anyway is available for about an hour after you try to open the app); ad-hoc signing note; Windows SmartScreen "Windows protected your PC" > More info > Run anyway, per-user install, possible unknown-publisher UAC, Windows 11 Smart App Control note, Windows marked preview/untested by hand per decision 7; WebView2 requirement per decision 6; SHA256SUMS; offline runtime/no telemetry; mention "Start when I log in" setting works offline and how to disable it.
- [ ] Run `node scripts/check-version.mjs` against the pushed tag (`GITHUB_REF_NAME`) as the first release-workflow check; fail before building when the tag differs from the version fields.
- [ ] Validate YAML locally, run sign+verify scripts on a local bundle, run `workflow_dispatch` on the branch/PR CI to confirm both OS jobs build.
- **Acceptance:** release artifacts include SHA256SUMS; release workflow rejects a tag that differs from the version fields; macOS `codesign --verify --deep --strict` passes; install doc steps match the 2026-12-22 sources and corrected Open Anyway wording.

### Task T35 — Contributor terms documents

**Branch:** `docs/m4-contributor-terms`
**Owns:** `CONTRIBUTING.md` (Modify), `docs/legal/CLA.md`, `docs/legal/dco-policy.md`, `docs/legal/README.md`
**Depends:** T43, open decision 2 (owner choice); can start once option A is chosen. **Parallel with:** T33, T34.

- [ ] Update the existing `CONTRIBUTING.md` rather than replacing it: keep the existing intro, current limitations, fixed promises, branch names and commit style, and add the decided contributor terms: build/test offline steps, DCO `Signed-off-by` (`git commit -s`), sign individual/corporate CLA before first PR merge, SPDX `GPL-3.0-or-later` headers, no drive-by formatting.
- [ ] `docs/legal/CLA.md`: template for option A from architecture section 10 — perpetual, worldwide, non-exclusive, royalty-free, irrevocable, sublicensable license to use, modify and distribute contributions under any terms including commercial terms; contributor keeps copyright; no assignment; patent grant; representations; corporate path. Header: "template — not legal advice; requires owner's lawyer approval before use".
- [ ] `docs/legal/dco-policy.md`: DCO 1.1 reference + CI check for `Signed-off-by` matching author; `docs/legal/README.md` explains CLA vs DCO options and points to architecture section 10.
- [ ] Verify links to DCO 1.1, Harmony, Apache contributor agreements resolve; grep no adopted section promises assignment unless owner chose option C.
- **Acceptance:** consistent with recorded owner decision; flagged for lawyer review before enforcing CLA; no code changes.

### Task T36 — Playwright flows, manual test plans and README screenshots

**Branch:** `test/m4-ui-and-manual`
**Owns:** `playwright.config.ts`, `e2e/mockBackend.ts`, `e2e/filing.spec.ts`, `e2e/snap-reminders.spec.ts`, `e2e/pdf-tools.spec.ts`, `e2e/settings.spec.ts`, `e2e/money.spec.ts`, `docs/testing/manual-macos.md`, `docs/testing/manual-windows.md`, `README.md` (Modify)
**Depends:** U0 approval, T33, T34, T43. **Parallel with:** none. **Marked UI test work** — selectors follow approved UI spec; follow design copy guardrails.

- [ ] Follow `docs/design/guide/README.md` and attach `docs/design/guide/acceptance.md` evidence for the UI flows. Configure Playwright against built Vite app with `e2e/mockBackend.ts` injected before load (mock Tauri invoke/events, deterministic fixtures, no real runtime/network).
- [ ] `filing.spec.ts`: first-run vault choice + synced-folder note with no warning color, simulated drop, batch 50 one progress line without per-file dialogs, the sentence requires a shelf (1-6), doubtful date flag, Enter files + message slip + Cmd/Ctrl+Z, a drawer click opens and never files, rapid Enter double-files nothing, Show the text and Copy all, Cmd/Ctrl+K search snippet, preview via Space, J/K/arrow navigation, P/M/1-6 shortcuts, single-key shortcuts inert in text fields, Mute always visible, Open Vault Folder button calls opener, Coming Up card absent when nothing due, password PDF plain needs-password state with no red error, no-text state.
- [ ] `snap-reminders.spec.ts`: Snap modal shows QR + typed-address code copy, LAN selector, plain-HTTP warning, firewall/AirDrop fallback guidance, close revokes session, upload list; Coming Up overdue first, View/Snooze/Done + Undo, due-today card text, card absent when nothing due; no camera preview.
- [ ] `pdf-tools.spec.ts`: Compress exact before/after sizes/not-met + Undo, Merge PDFs + photos reorder, Clean before/after, Sign save/reuse/delete + "visual signature only", Redact warning + result copy "original still contains the information" and no Undo-replace; locked PDF disabled with plain needs-password message and no red error; Cancel leaves state.
- [ ] `settings.spec.ts`: mute persists, OCR language/rebuild, "Start when I log in" off by default + toggle copy, signature delete, version, gratitude card thresholds/once/optional support copy, exactly three sound events with mute suppressing.
- [ ] `money.spec.ts`: sentence amount/currency/direction with missing value unblocked and currency guess marked, Money page Spending default, Money in optional, table view and no color-only charts, every number opens its source papers, one total per currency, typed rate with date, duplicate suggestion confirm/undo, CSV export.
- [ ] `docs/testing/manual-macos.md`: full MacBook Air M4 + iPhone 17 Pro Max checklist from architecture section 9 (all items including QR scan no typed code, typed code lockout, AirDrop HEIC, password PDF, True Redact new-file/no-.ligpit-leak spot check, ID photos merge, saved signature, "Start when I log in" hidden launch + notification while running + offline check, Gatekeeper Open Anyway, fonts/colors visual check with design acceptance evidence) with pass/fail/date/notes.
- [ ] `docs/testing/manual-windows.md`: untested-by-hand Windows list from architecture section 9 (SmartScreen, firewall, per-user install/UAC, clean-machine WebView2, Windows.Media.Ocr language packs, Windows HEIC decoder, reserved names in Explorer, OneDrive sync, sleep/resume, antivirus false positives, DPI, screen readers, toast notifications and "Start when I log in" hidden launch) marked "must pass before Windows leaves preview".
- [ ] Add real app screenshots to `README.md`, captured from a running build; never use mockups or design renders shown as the finished app. Caption them plainly; if the app cannot honestly show a feature yet, leave it out until it can.
- **Checks:** `npx playwright test`; execute manual macOS checklist; Windows items stay unchecked until hardware exists (open decision 7).
- **Acceptance:** Playwright specs pass in CI without network; manual checklists complete and linked from `docs/install.md`; design checklist evidence for UI flows attached; README screenshots are real captures from a running build, never mockups shown as finished.

---

## Scope to task map

| Scope item | Tasks | Architecture |
|---|---|---|
| First launch: one question, Vault default in Documents, create six shelves + Inbox, synced-folder note with no warning color | T4, T9 | §2, §7 |
| Drag and drop anywhere, 50-file batch with one progress line and no per-file dialogs | T8, T9, T23 | §6 |
| Watched Inbox folder (including AirDrop/HEIC and locked PDFs) | T13, T23 | §6 |
| Local Wi-Fi Phone Snap: QR fragment auto-pair + typed-address code, LAN-only server, token auth, limits, CSP, plain-HTTP warning, OS prompts, AirDrop/USB/Nearby Share fallback | T14, T18, T23, T34 | §6 |
| Offline OCR, 50 files queued without freezing UI; OS vs bundled comparison; Tesseract in M2 | T6, T12, T16, T19, T23 | §4 |
| Password-protected PDFs: file normally, no OCR, plain needs-password state with no red error, tools disabled | T5, T6, T8, T9, T16, T19, T24–T32 | §4, §5, §6 |
| HEIC: ImageIO decode on macOS, Windows system decoder evaluated with plain message | T1, T6, T9, T13, T27 | §6, §11 |
| Deterministic suggestions: date (system region + check flag), store, item, shelf (unselected until chosen), reminder (IDs/passports included) | T7, T8, T9, T23 | §2 |
| Enter files to shelf-first Vault path; never lose/overwrite; collisions, cross-volume, Windows reserved names, crash mid-move, undo; synced folders supported; drawers over real shelf folders | T3, T15, T20, T23 | §2 |
| Search Cmd/Ctrl+K names + OCR snippets; rebuildable index; last-known-path metadata migration; identical bytes; reminders/OCR live in `.ligpit` | T4, T10, T17, T33 | §3 |
| Coming Up: 30 days, View/Snooze/Done, card absent when nothing due; local desktop notifications while running; optional start-at-login off by default, offline | T17, T21, T22, T33, T36 | §3, §7 |
| PDF Compress, Merge (PDFs + photos), Clean Scan, Sign (saved local signature), True Redact (new file, no backup, proof test, original stays) | T24–T32 | §5 |
| QR codes (v0.2): read offline in images, screenshots and PDF pages (several per page); eight kinds with Other when unsure; EMVCo MPM payment fields and CRC check; QR-only pictures filed under `Vault/QR Codes/<Kind>/` as a separate place, not a seventh drawer, while receipts/bills/IDs stay in their drawer; search by person, app or kind; QR view grouped by kind with original large on a plain background ready to scan; single-use/expiry/fixed-amount marks; link address shown before an explicit open; no secrets or full account strings in `.ligpit`, index, logs or notifications; invented test codes only | T22, T23, T37, T38 | §14 |
| Amounts and currency (v0.2): read the total actually owed or paid, currency and direction from receipts, bills, subscriptions, payment screenshots, payslips and similar papers; never subtotal, tax, cash given, change, balance or minimum due as total; whole minor units with ISO 4217 code, no floating point; 0, 2 and 3 decimal currencies; `1,234.50` and `1.234,50`; `590.5` marked for check; explicit code/symbol first, `$` clues/last shop choice/usual currency marked as guess; ask in the filing sentence only, never per paper in a batch; missing or doubtful never blocks filing; metadata v2 loads v1 and keeps values; backfill suggestions from saved OCR never replace typed values | T22, T23, T39, T40 | §15 |
| Money page (v0.4): spending by month, shop and drawer or type; bills due soon and their total; subscriptions with yearly total and price changes; every number opens its papers; filed papers only, says so on the page; Spending default and Money in optional, no cash-flow wording unless both; one total per currency, typed exchange rate shown with rate and date, no online rates; duplicate links suggested from amount/shop/reference/dates, confirm or undo, possible double shown until confirmed; refunds, installments and part payments rules; month = payment date else paper date; subscriptions same shop, similar amount, regular dates at least three times or marked; CSV export guarded against formula injection; no bank connections, advice, budgets or limits; charts readable without color and as a table; look to be designed and approved by the owner | T41, T42, T43 | §16 |
| 90-degree rotation; no-text plain handling with no red error | T16, T19 | §4 |
| Full keyboard map, shortcuts inert in text fields, always-visible mute, Open Vault Folder button | T9, T20, T22, T33, T36 | §7 |
| Exactly three synthesized sounds (file arrives, file filed, PDF compress or merge finished) with mute | T9, T31, T33, T36 | §7 |
| One dismissible gratitude card after value (15 filed, 25 MB saved, first reminder) with optional support | T33, T36 | §7 |
| Design system: paper stationery in cream, kraft and ink, owner colors, IBM Plex fonts OFL-1.1, design guide acceptance checklist on every UI task | U0, T1, T2, T9, T10, T18–T21, T31, T33, T36, T38, T40, T42 | §7 |
| Distribution at $0: unsigned Windows, ad-hoc/non-notarized macOS, Gatekeeper/SmartScreen steps, free signing options | T2, T34 | §8 |
| Testing: MacBook Air M4 + iPhone 17 Pro Max hardware, Windows CI-only and untested list, baseline CI from M1 | T2, T11, T23, T32, T34, T36, T43 | §9 |
| Contributor terms (CLA vs DCO, separate commercial terms) | T35 | §10 |
| Dependency table + checked licenses (plugins/autostart/notification, HEIC binding, OFL fonts only for fonts) and CI enforcement | T1, T2, T12 | §11 |
| First milestone: drop, OCR, suggest, file to disk, find it again | U0, T1–T11 | §1–§3 |

**Out of scope (no tasks):** cloud sync, accounts, local LLMs, native mobile apps, full PDF editing, Office converters, multi-user, Docker, plugins. Change (2026-12-22): `budgeting charts` was removed from this list when the owner approved the Money page (v0.4); its charts must be readable without color and as a table.

## Sequencing and parallel summary

- **Before coding:** U0 runs parallel with T1; no [UI] task starts before owner approval of U0. T1 first, then T2 baseline CI + license policy must land before Windows-specific code. T1 excludes `tesseract`, `notify` and `notify-debouncer-full`, does not import `tokens.css`, and uses no color values; T9 adds the `tokens.css` import after U0 approval, T12 adds `tesseract` to Cargo files, and T13 adds `notify` + debouncer after T12. After T2: T3 and T5 run in parallel (T5 adds the pinned PDFium fetch/checksum script and resources; fetched at build time only, never runtime); T4 and T7 after T3; T6 after T4 and T5; T8 after T3–T7; T9 after T8 + U0 approval; T10 after T9; T11 gate. M1 leaves room in the sentence for v0.2 amounts but shows no amount fields. T12 (Tesseract) waits for M2 and never blocks M1; M1 uses macOS Vision for real OCR and mocks the engine on Windows CI.
- **Gate ordering:** T11 is in the Depends of every M2 task (T12–T23, T37–T40), so no M2 work reaches file-sharing tasks before M1 passes; T23 is in T24's Depends, so no M3 work shares `lib.rs`, `commands/mod.rs`, `App.tsx`, `PreviewPane.tsx` or `tests/` with M2 before the M2 gate; T32 is in T41's Depends, so the Money page starts after v0.3 PDF tools; T43 is in every M5 task's Depends, so launch work starts after the v0.4 Money page gate. Every shared path in the task graph is ordered by a transitive dependency (verified).
- **Open decisions needed early:** decision 3 (Tesseract installer size) before T12; decision 4 (CC0 notify) before T13; decision 5 (iPhone capture) before T14/T23; owner approval of the QR reader recommendation (architecture section 14) before T37 adds it; owner approval of the QR view look (UI spec section 25) before T38; owner answers to the amounts open questions (architecture section 15) before T39; owner answers to the Money page open questions (architecture section 16) before T41; owner approval of the Money page look (UI spec section 26) before T42; decision 2 (contributor terms) before T35; decisions 6/7/8 before T34; decision 12 (password prompt) revisits after v1; decision 9 (no auto-update) reflected in T34. Decided already: layout, synced folders, reminders/notifications/start-at-login, fonts, colors, app license, HEIC, sounds, gratitude, redaction new-file rule, QR codes for v0.2, amounts and currency for v0.2, Money page for v0.4, budgeting charts exclusion reversed on 2026-12-22.
- **M2 parallel:** after T11, T12, T14, T15, T16, T17 (backend) run together; T13 depends on T12 (Cargo files) and then runs alongside T14–T17; T37 depends on T13 (Cargo files) and runs alongside T14–T17; T39 depends on T37 (shared `db.rs`, metadata) and then runs alongside T14–T17; T18, T19, T20, T21 (UI components, disjoint folders) run together after T11 + U0 approval; T38 runs after T37, T10 and owner approval of the QR view look; T40 runs after T39; T22 wiring; T23 gate.
- **M3 parallel:** T24 depends on T23 (plus T5 and T15); T25–T29 run together after T24; T30 wiring; T31 UI; T32 gate.
- **M4 parallel:** T41 depends on T32, T39, T40 and the Money open questions; T42 depends on T41 and the approved Money page look; T43 gate and tag v0.4.0.
- **M5 parallel:** after T43, T33 and T35 together; T34 after T33 and M1–M4 gates; T36 after T33, T34 and T43.
- **Branch rule:** each task branches from current `main` after its dependencies merge, uses the exact branch name given, edits only its Owned paths, and never touches `main`.
