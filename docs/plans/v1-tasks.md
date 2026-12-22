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

---

## Milestones

- **M1 — Smallest usable slice:** shell, baseline CI/license check, first-run Vault, drop, OS OCR, suggest, file to disk, find it again (Tasks U0, T1–T11).
- **M2 — Everyday intake and filing:** bundled Tesseract, watched Inbox, Phone Snap, rotation/no-text/needs-password, crash-safe moves/cross-volume/undo, drawers, rebuild, Coming Up with local notifications (Tasks T12–T23).
- **M3 — PDF tools:** render core, True Redact (new file), Compress, Merge (PDFs + photos), Clean Scan, Sign (saved signature), UI and gate (Tasks T24–T32).
- **M4 — Launch and polish:** settings/start-at-login/sounds/gratitude, unsigned release pipeline and install docs, contributor terms, Playwright flows and manual checklists (Tasks T33–T36).

## Milestone 1 — Smallest usable slice

### Task U0 — UI/UX spec and tokens [UI/UX — owner approval required]

**Branch:** `design/v1-ui-spec`
**Owns:** `docs/design/v1-ui-spec.md`, `src/styles/tokens.css`
**Depends:** none. **Runs in parallel with:** T1–T8 backend tasks (no shared paths). **Gate:** every task marked [UI] waits for the owner's written approval of this spec.

- [ ] Follow `docs/design/guide/README.md` and `docs/design/guide/acceptance.md`. Apply owner decisions: bundle IBM Plex Sans and IBM Plex Mono (OFL-1.1, license text included) and the changed colors (light expiry text `#96601B`; dark secondary `#958C7F`; dark expiry `#C57E24`; dark sage `#559B7A`; all other tokens unchanged). Recalculate WCAG 2.2 ratios for every changed pair and record method/ratio/pass-fail; if a pair fails normal text, use it only under the guide's contrast rules or ask the owner.
- [ ] Spec covers every screen and state of the approved desk design (approved 2026-12-22): first run with the synced-folder note; top bar; waiting pile, one large paper, editable sentence and six drawers; drawer click opens and never files; drop overlay and calm 50-file batch; search; large preview with Show the text; rotate, no-text, needs-password and unreadable states; Coming Up card and list; Snap with phone and the phone page; five PDF tools; settings, About and gratitude card; exactly three sound moments; empty, error, HEIC-on-Windows and offline states; full keyboard map; reduced motion; 90-character filename handling.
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

- **Interfaces (Produces):** `paths::sanitize_component(&str) -> String`; `paths::filing_dir(vault, shelf, year) -> PathBuf` (hard-coded decided shelf-first layout `Vault/<Shelf>/<Year>/`; no year-first branch); `paths::shelf_dir(vault, shelf)`; `paths::shelves() -> [ShelfKind; 6]` with keys 1-6 = Receipts, Warranties, Bills, IDs, Medical, Important; `fsops::copy_into_dir(src, dest_dir, preferred_name) -> Result<PublishedFile>`; `fsops::move_into_dir(...)`; `PublishedFile { path, sha256, bytes }`; `fsops::sha256_file(path)`; `sync::detect_synced_root(path) -> Option<SyncKind>` (`iCloudDrive`, `GoogleDrive`, `OneDrive`, `Syncthing`).
- [ ] Failing tests first in `tests/filing.rs`: Windows reserved names (`CON`, `NUL.txt`, `COM1`, `LPT9`), `<>:"/\|?*`, control chars, trailing dot/space, `..`, NFC normalization, 120-char component cap, case-insensitive collision suffix ` (2)`/` (3)`, existing file never overwritten, two threads copying the same name both succeed with distinct paths, read failure mid-copy leaves no destination or partial, publish failure leaves source intact, shelf-first path exact.
- [ ] Implement streaming SHA-256 to `.<name>.ligpit-partial-<rand>` in the destination dir, fsync, verify size+hash, publish no-clobber (`renamex_np` on macOS, `MoveFileExW` without replace on Windows, hard-link fallback), delete source only after publish for moves, cleanup guard removes partials.
- [ ] `tests/sync.rs`: fake paths under iCloud Drive, Google Drive, OneDrive and Syncthing markers (e.g. `.stfolder`) return the right kind; ordinary local folders return none; detection never writes.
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
- [ ] Failing tests first: enqueue 50 synthetic images returns in <200 ms; max concurrent workers <=2; per-file progress; resume queued rows after restart; sub-8-alphanumeric result sets `no_text`; locked PDF fixture sets `needs_password` with no OCR and no scary error; corrupt PDF/image marks `failed` without blocking queue; macOS HEIC fixture decodes (or Windows returns plain `HeicUnavailable` when the decoder is absent); mocked trait covers Vision and Windows.Media.Ocr branches on either OS; Windows CI uses the mock engine (GitHub image may lack an OCR language pack, unverified); macOS runs real Vision on a fixture.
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

- **Interfaces (Produces commands):** `vault_status()`, `vault_choose(path) -> { vault, sync_kind: Option<SyncKind> }` (calm note data, never blocks synced folders), `vault_use_existing(path)`; `import_paths(Vec<String>) -> Vec<ImportedFile>` (copies external files into Inbox, never moves/deletes originals, accepts PDF/JPEG/PNG/WebP/TIFF and HEIC where `decode_image` supports it, locked PDFs create `needs_password` rows, inserts queued rows, enqueues OCR); `list_inbox()`, `get_file(id)`, `suggest_file(id)`, `file_file(id, edits) -> FileResult` (rejects missing shelf or invalid shelf; moves via `fsops::move_into_dir`, writes `.ligpit` metadata, updates index); `search(query)`; `get_preview_text(id)`; `get_page_image(id, page, max_px)` returning image bytes over IPC (no URLs); `shelf_summary()` (count and last filed title per shelf) and `list_shelf(shelf)` (filed papers with year, date and reminder); `suggest_file` passes through `doc_kind`, `doubtful_fields` and `alt_date`; `get_settings()`, `set_mute(bool)`; `intake::import_local_file(src, inbox_dir) -> ImportedFile`.
- [ ] Failing integration test first in `tests/slice_flow.rs`: create vault; import 3 synthetic files including an image, a PDF, and a locked PDF fixture; locked PDF files normally with `needs_password`; unknown-shelf suggestion rejected by `file_file`; choose a shelf and file to decided shelf-first path; original outside file byte-identical; search only-done OCR word; mute persists; sync_kind returned for fake synced path; delete index then rebuild keeps file and metadata.
- [ ] Implement plain functions on an app state struct for tests, register commands in `lib.rs`/`commands/mod.rs`, patch dependencies via `fsops` only.
- **Tests/checks:** `cargo test --manifest-path src-tauri/Cargo.toml --test slice_flow`, `cargo test --manifest-path src-tauri/Cargo.toml`.
- **Acceptance:** drop-to-search flow works without UI; no command performs filesystem writes outside `fsops`; missing shelf returns a plain message; unsupported HEIC on Windows returns a plain message.

### Task T9 — First-run, drop, suggestion, filing and shell UI [UI — needs approved U0]

**Branch:** `ui/m1-intake-and-filing`
**Owns:** `src/lib/ipc.ts`, `src/features/shell/TopBar.tsx`, `src/features/shell/TopBar.test.tsx`, `src/features/setup/FirstRun.tsx`, `src/features/setup/FirstRun.test.tsx`, `src/features/setup/SyncNote.tsx`, `src/features/setup/SyncNote.test.tsx`, `src/features/intake/DropOverlay.tsx`, `src/features/intake/DropOverlay.test.tsx`, `src/features/desk/Pile.tsx`, `src/features/desk/Pile.test.tsx`, `src/features/desk/Paper.tsx`, `src/features/desk/Sentence.tsx`, `src/features/desk/Sentence.test.tsx`, `src/features/desk/messages.ts`, `src/features/desk/WaitingGrid.tsx`, `src/features/desk/WaitingGrid.test.tsx`, `src/features/desk/Drawers.tsx`, `src/features/desk/Drawers.test.tsx`, `src/features/desk/FilingAnimation.tsx`, `src/features/desk/FilingAnimation.test.tsx`, `src/App.tsx` (Modify), `src/styles/global.css` (Modify)
**Depends:** T8, T1, and owner approval of U0. **Parallel with:** none (T10 follows).

- [ ] Follow the design guide and attach `docs/design/guide/acceptance.md` evidence. Failing component tests first (mock invoke and Tauri drag-drop events): first-run asks one question, default path contains Documents, sync note renders calm copy for iCloud Drive/Google Drive/OneDrive/Syncthing (supported; mentions readable OCR text in `.ligpit` syncs), Continue calls `vault_choose`; folder picker uses dialog plugin; drop overlay calls `import_paths`; 50 files show one calm batch state with progress; the waiting pile works for 1, 4, 12 and 50 files and shows queued, reading and needs-a-look states, with the all-waiting grid; the sentence is built from whole messages with named slots (one message file), its words are editable, and a doubtful date is flagged in place; a shelf is required (1-6 or the chip) before Enter files; no-text, unreadable and locked PDF states are calm sentences with no red error; six drawers show counts and the chosen one; held or repeated Enter never double-files or files into an unchosen shelf; the filing stamp is animation only, never written to the file, never delays the next paper and is skipped with reduced motion; page images are drawn on canvas from IPC bytes (the app policy has no `img-src`); Esc leaves a field or closes the top layer; TopBar always shows Mute (persistent via `set_mute`) and search hint.
- [ ] After U0 is approved, add `@import './tokens.css';` (or the per-file token import) to `src/styles/global.css` (T1 never imports it) and implement shell keyboard map (Cmd/Ctrl+K, Cmd/Ctrl+Z, J/K or arrows, Enter, 1-6, P, Space, M) with single-key shortcuts never firing in text fields; accessible components using U0 tokens/fonts/colors.
- [ ] Run `npm test -- src/features/shell src/features/setup src/features/intake src/features/desk` and `npm run build`.
- **Acceptance:** keyboard-only drop/suggest/file flow passes; shelf cannot be skipped; only T8 commands are called; `App.tsx` has no filesystem code; acceptance checklist evidence attached.

### Task T10 — Search palette and preview UI [UI — needs approved U0]

**Branch:** `ui/m1-search-and-preview`
**Owns:** `src/features/search/SearchPalette.tsx`, `src/features/search/SearchPalette.test.tsx`, `src/features/preview/PreviewPane.tsx`, `src/features/preview/PreviewPane.test.tsx`, `src/features/preview/TextPanel.tsx`, `src/features/preview/TextPanel.test.tsx`, `src/features/desk/Sentence.tsx` (Modify), `src/App.tsx` (Modify), `src/lib/ipc.ts` (Modify)
**Depends:** T9. **Parallel with:** none (T11 depends on both).

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first: Cmd/Ctrl+K opens palette and focuses input; typing calls `search` after debounce; name and OCR hits show filename, shelf/year, date and escaped highlighted snippet; arrow keys + Enter open preview, Esc closes; Space opens preview without scrolling; the large preview (`PreviewPane`) draws pages on canvas and has no side pane of metadata; Show the text (desk link and preview button) opens a panel beside the page with selectable text and Copy all, using `get_preview_text`, with calm no-text, needs-password, unreadable and still-reading cases; OCR text is rendered as text, never HTML; shortcuts inside the search input do not trigger single-key actions; Mute stays visible in top bar.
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

## Milestone 2 — Everyday intake and filing

**Parallel rules for M2:** every M2 task depends on M1 gate T11. Backend tasks T12, T14, T15, T16, T17 touch disjoint files and run in parallel after M1 (T12's native build cannot block M1). T13 depends on T12 because both edit `Cargo.toml`/`Cargo.lock` (T12 adds Tesseract; T13 adds notify after decision 4), then T13 runs alongside T14–T17. UI tasks T18, T19, T20, T21 own disjoint feature folders (`src/features/snap`, `src/features/preview`, `src/features/vault|undo|recovery`, `src/features/reminders`) and run in parallel once U0 is approved and T11 passes; they mock command contracts and do not edit `App.tsx`. T22 alone owns `lib.rs`, `commands/mod.rs` and `App.tsx` wiring; T23 is the gate.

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
- [ ] Failing tests first: 90/180/270 rotations transform synthetic text image and OCR finds token at each angle; original bytes hash unchanged after rotate; `no_text` fixture produces no error and stays searchable by filename; locked PDF keeps calm `needs_password` state with no error/retry loop; corrupt image marks `failed` with retry; rotating a PDF page stores page rotation for preview/OCR without rewriting; repeated rotate wraps modulo 360.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test rotate_no_text`; no-text and needs-password never emit scary modal errors.

### Task T17 — Reminders backend and local desktop notifications

**Branch:** `feat/m2-reminders`
**Owns:** `src-tauri/src/reminders.rs`, `src-tauri/src/commands/reminders.rs`, `src-tauri/tests/reminders.rs`
**Depends:** T11, T4, T8. **Parallel with:** T12, T13, T14, T15, T16.

- **Interfaces (Produces commands):** `coming_up(today) -> Vec<ReminderRow>` (30-day window plus overdue, overdue first then due date, rows `{sha256, path, title, shelf, due_date, state, note}`); `set_reminder(sha256, due_date, note)`; `snooze_reminder(sha256, until)`; `done_reminder(sha256)`; `undo_done(sha256)`; `undo_snooze(sha256)`; `request_notification_permission() -> PermissionState`. Uses `tauri-plugin-notification` 2.8.1 locally; requests permission only when the first reminder is set; while Ligpit runs, fires one desktop notification per reminder on its due date at 09:00 local (or shortly after launch/catch-up if due or overdue) and never sends anything over the network; denied permission returns a calm status and keeps Coming Up working.
- [ ] Failing tests first: 30-day inclusive boundary (day 30 in, day 31 out); overdue rows first; snoozed until future date hidden then reappears; Done removes but keeps history; Undo Done restores; metadata JSON written before index with exact fields `due_date`, `reminder_note`, `state`, `snoozed_until` and survives index delete + rebuild; deleted file disappears; local midnight handling; identical-byte duplicates share reminder; notice fires once per due date while running and catch-up fires once on launch for due/overdue; no notice when permission denied; mocked notification plugin asserts no network.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test reminders`; metadata schema matches T4; no background work when Ligpit is closed.

### Task T18 — Phone Snap modal [UI — needs approved U0]

**Branch:** `ui/m2-snap-modal`
**Owns:** `src/features/snap/SnapModal.tsx`, `src/features/snap/SnapModal.test.tsx`, `src/features/snap/ipc.ts`
**Depends:** T11, U0 approval, T10; command contract from T14. **Parallel with:** T19, T20, T21 (disjoint folders).

- [ ] Follow the design guide and attach acceptance evidence. Failing component tests (mock IPC): open calls `snap_start` and shows QR, six-digit code labelled for typing the address by hand, LAN address selector when several addresses exist, copyable fallback URL, "Scan the QR to pair — no code needed" and "Or type the address and enter this code"; plain warning that uploads use unencrypted HTTP and someone on the network could read them; macOS Local Network/firewall and Windows firewall guidance; unreachable state offers AirDrop, USB or Nearby Share fallbacks; uploaded files appear in list; Close calls `snap_stop`; no LAN address shows calm Retry; modal never renders a camera preview or calls `getUserMedia`.
- [ ] Layout and copy follow the UI spec's Snap section; the QR is inline SVG.
- [ ] Implement accessible dialog with focus trap, Escape=Close, local-only assets; no marketing copy.
- **Acceptance:** `npm test -- src/features/snap`; component calls only `snap_*` commands; checklist evidence attached.

### Task T19 — Rotation, no-text and needs-password preview UI [UI — needs approved U0]

**Branch:** `ui/m2-rotate-no-text`
**Owns:** `src/features/preview/RotateControl.tsx`, `src/features/preview/RotateControl.test.tsx`, `src/features/preview/PreviewPane.tsx` (Modify), `src/features/preview/PreviewPane.test.tsx` (Modify)
**Depends:** T11, U0 approval, T10; command contract from T16. **Parallel with:** T18, T20, T21.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first: rotate button calls `rotate_file(id, true)` and applies rotation from returned `rotated_deg`; preview never rewrites image; a no-text file shows the approved sentence "No words were found on this one. Call it {name}, dated {date}." with an editable name, no red error; unreadable shows its sentence and Try reading again; locked PDF shows calm "This PDF needs its password" state explaining no OCR ran and the file still files normally, with no retry loop; rotate failure dismissible.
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

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first (mock IPC): the desk's Coming Up card renders nothing when nothing is due within 30 days (no empty card, badge or dot); the list opens from the top bar even when empty with plain empty state; overdue first then due within 30 days; View opens preview callback; Snooze offers Tomorrow/3 days/1 week/date; Done calls `done_reminder` and shows Undo; the card says when something is due today or overdue; permission-denied status shown calmly when relevant; no direct OS notification calls in UI.
- [ ] Implement the desk card and the list view from `coming_up(today)`.
- **Acceptance:** `npm test -- src/features/reminders`; card-absent test passes; checklist evidence attached.

### Task T22 — M2 wiring and integration flow

**Branch:** `feat/m2-wire-commands`
**Owns:** `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src/App.tsx` (Modify), `src-tauri/tests/m2_flow.rs`
**Depends:** T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21. **Parallel with:** none.

- [ ] Register all M2 commands (`snap_*`, `coming_up`/reminder actions, `rotate_file`, `undo_last`, `vault_tree`, recovery report, notification permission) and plugins (including `tauri-plugin-notification`) in `lib.rs`/`commands/mod.rs`; wire components into `App.tsx`: drawers and open-drawer view, Open Vault Folder, snap button/modal, Coming Up card absent when nothing due + list, rotate control, message slip, recovery notice; wire keyboard map (Cmd/Ctrl+K, Cmd/Ctrl+Z, J/K/arrows, Enter, 1-6, P, Space, M) and single-key guard for text fields; keep Mute always visible in TopBar.
- [ ] Failing integration test first in `tests/m2_flow.rs`: temp vault watched Inbox import (including HEIC where available and a locked PDF), start snap server on loopback, QR-fragment pair + upload, rotate uploaded image and re-OCR, set reminder + list Coming Up + mocked notification delivery, simulate crash recovery and undo; assert metadata/index/disk agree.
- [ ] Run `cargo test --manifest-path src-tauri/Cargo.toml --test m2_flow`, `npm test`, `npm run build`, `cargo test --manifest-path src-tauri/Cargo.toml`.
- **Acceptance:** full M2 command flow passes; `App.tsx` is only wiring; no parallel task paths modified; design acceptance checklist evidence for wired screens.

### Task T23 — M2 acceptance gate

**Branch:** `feat/m2-acceptance`
**Owns:** `src-tauri/tests/m2_slice.rs`, `docs/testing/m2-smoke.md`
**Depends:** T11, T22. **Parallel with:** none.

- [ ] `tests/m2_slice.rs`: real temp dirs: watcher imports a file placed in Inbox; QR-fragment HTTP pairing and upload with an authenticated client; typed-code lockout; CSP header check; rotating re-OCRs; locked PDF exits OCR queue as `needs_password` and files normally; filing moves with journal/undo; deleting SQLite index rebuilds reminders from `.ligpit` with exact fields; notification mock fires once while running.
- [ ] `docs/testing/m2-smoke.md` manual steps on MacBook Air M4 + iPhone 17 Pro Max: watched Inbox copy, synced folder calm note (iCloud Drive/OneDrive), AirDrop HEIC intake, 50-file drag/drop responsiveness, Phone Snap QR scan with no typed code over `http://<lan-ip>:<port>/#...`, secret cleared from address bar, typed address + six-digit code path, wrong-code lockout, uploads use plain HTTP warning, closing modal revokes upload, macOS Local Network/firewall allow+deny, guest-network calm AirDrop/USB/Nearby Share fallback, real cross-volume move to USB, undo, Finder rename + edit in another app + rebuild, rotation, no-text, password PDF calm state, Coming Up strip hidden when nothing due and View/Snooze/Done, local notification while running.
- [ ] Coordinator gate close: set version `0.2.0` in every version field, add the `0.2.0` entry to `CHANGELOG.md`, and create annotated tag `v0.2.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Acceptance:** automated checks pass; every manual step has pass/fail/date on test hardware; version `0.2.0`, changelog entry and annotated tag `v0.2.0` are in place; failures become follow-up tasks before M3 UI merges.

## Milestone 3 — PDF tools

**Parallel rules for M3:** T25, T26, T27, T28, T29 depend only on T24 and own separate modules/tests, so all five run in parallel. T30 alone wires commands into `lib.rs`/`commands/mod.rs`; T31 is the only M3 task that edits `App.tsx`/`PreviewPane.tsx` and is [UI — needs approved U0]; T32 is the gate. Every tool works on temp copies and previews before Confirm; Cancel deletes temp. In-place tools (Compress, Clean Scan, Sign) back up and replace only on Confirm with Undo; new-file tools (Merge, True Redact) never replace or back up a source. Password-protected PDFs show the calm needs-password state and disable tools.

### Task T24 — PDF tool core, save pipelines and fixtures

**Branch:** `feat/m3-pdf-core`
**Owns:** `src-tauri/src/pdf/tools.rs`, `src-tauri/src/pdf/mod.rs` (Modify), `src-tauri/src/pdf/redact.rs` (stub), `src-tauri/src/pdf/compress.rs` (stub), `src-tauri/src/pdf/merge.rs` (stub), `src-tauri/src/pdf/clean.rs` (stub), `src-tauri/src/pdf/sign.rs` (stub), `src-tauri/tests/pdf_core.rs`, `src-tauri/tests/common/pdf_fixtures.rs`
**Depends:** T5, T15, T23. **Parallel with:** none before it; T25–T29 start after it.

- **Interfaces (Produces):** `tools::begin_inplace_edit(vault, path) -> InplaceSession { id, original, temp, backup_id, original_bytes }`; `tools::confirm_inplace_edit(session, output: &[u8]) -> ConfirmResult { path, sha256, before_bytes, after_bytes, backup_id }` (backup via `fsops::backup_before_replace`, atomic sibling temp replace, metadata migrated to new hash, re-OCR only when the tool drops the text layer, index updated, undo entry); `tools::begin_new_file(vault, suggested_name, source_path) -> NewFileSession`; `tools::confirm_new_file(session, output: &[u8], options: NewFileOptions { queue_ocr: bool }) -> NewFileResult { path, sha256, bytes }` (unique name in Inbox, no replacement, **no backup of the source**, fresh metadata, fresh OCR, never copies old OCR text, notes or snippets); `tools::cancel(session)`; `pdf_fixtures` builds synthetic PDFs (text, hidden text, off-page text, metadata, annotation, incremental revision, images) using `lopdf`, and reuses T5's locked fixture read-only.
- [ ] Failing tests first: cancel deletes temp and original is byte-identical for both session kinds; `confirm_inplace_edit` backs up, replaces atomically, migrates metadata, updates index, leaves undo entry; injected write/fsync failure leaves original untouched; backup failure aborts before replace; `confirm_new_file` leaves original byte-identical, creates no backup anywhere, writes fresh metadata/OCR and never copies source notes/OCR; session ids cannot escape app-data temp; locked PDF fixture returns calm needs-password result rather than a crash.
- [ ] Implement shared pipeline; declare submodules in `pdf/mod.rs` and create compiling stubs for the five tool modules (T25–T29 replace their own stubs without editing `pdf/mod.rs`); tools return bytes from pure functions, never write the Vault themselves.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test pdf_core`; True Redact and Merge cannot reach backup or replace code; no tool bypasses confirm.

### Task T25 — True Redact saving a new file [highest priority]

**Branch:** `feat/m3-pdf-redact`
**Owns:** `src-tauri/src/pdf/redact.rs` (Modify stub), `src-tauri/tests/redact.rs`
**Depends:** T24. **Parallel with:** T26, T27, T28, T29.

- **Interfaces (Produces):** `redact::apply(input: &[u8], boxes: &[RedactBox { page, x, y, w, h }]) -> Result<Vec<u8>>`; `redact::inspect(input) -> RedactReport` (page count, text/metadata/annots/revisions present, warning data); `redact::suggested_name(original_name) -> String` returning `<name>_redacted.pdf`.
- [ ] Failing test first in `tests/redact.rs` using `pdf_fixtures::secret_pdf()`: control extraction via pdfium-render MUST find `TOPSECRET-4242`, `SECRET-HIDDEN` and `SECRET-OFFPAGE`; control `lopdf` parse MUST find `SECRET-META`, `SECRET-ANNOT`, `SECRET-REV` and `/Prev`. Apply redaction over the visible text using T24's new-file path and assert: (a) output path ends `_redacted.pdf`, original still exists byte-identical, and no backup file or copy of the original exists under `Vault/.ligpit/backups`; (b) pdfium-render text extraction on output returns empty (image-only) and contains no secret; (c) `lopdf` parse finds no `/Prev`, one xref revision, no `/Annots`, `/AcroForm`, `/Names`, `/EmbeddedFiles`, `/Metadata`, empty/absent `/Info`, and decompressed streams/raw bytes contain none of the secret literals; (d) pixels inside boxes have luma < 10 and sampled pixels outside match pre-redaction render within tolerance; (e) every `.ligpit` file and every SQLite row/FTS text tied to the redacted hash contains none of the secret literals, fresh metadata has no carried notes, and fresh OCR is queued and stores empty text; the untouched original's own records may still contain the secret because the original remains; (f) invalid/empty boxes rejected; locked PDF fixture returns calm needs-password error.
- [ ] Implement rendering every page at 200 DPI via PDFium, filling boxes opaque black in `image`, assembling image-only PDF from JPEG pages with `lopdf`, no original objects/metadata/bookmarks; never write a backup.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test redact` passes including control and leak assertions; UI/T30/T32 agree original stays and still contains the information.

### Task T26 — Compress with exact sizes

**Branch:** `feat/m3-pdf-compress`
**Owns:** `src-tauri/src/pdf/compress.rs` (Modify stub), `src-tauri/tests/compress.rs`
**Depends:** T24. **Parallel with:** T25, T27, T28, T29.

- **Interfaces (Produces):** `compress::plan(input, target: CompressTarget) -> CompressPlan { before_bytes, after_bytes, met, steps, preview_pdf }` where `CompressTarget = Under2Mb | Under5Mb | Balanced`; `compress::apply(plan)` bytes.
- [ ] Failing tests first: large-image fixture shrinks for Balanced and reports exact before/after bytes matching actual length; Under 5 MB and Under 2 MB meet targets or return `met=false` with smallest achieved size; text layer survives (extracted text still found); no target path rasterizes text; long-edge caps 2200/1600/1200 and JPEG ladder 85/70/55/40 deterministic; locked PDF rejected calmly; confirm uses in-place backup/undo and metadata migration; Cancel leaves original untouched; text-preserving output needs no forced re-OCR.
- [ ] Implement lossless cleanup then `lopdf` image XObject replacement using `image`, trying ladder until target met.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test compress`.

### Task T27 — Merge and reorder PDFs and photos

**Branch:** `feat/m3-pdf-merge`
**Owns:** `src-tauri/src/pdf/merge.rs` (Modify stub), `src-tauri/tests/merge.rs`
**Depends:** T24. **Parallel with:** T25, T26, T28, T29.

- **Interfaces (Produces):** `merge::plan(inputs: &[MergeInput]) -> MergePlan { pages: Vec<PageRef { source_index, source_kind: Pdf | Image, page_index, rotation, width, height }>, total_pages }`; `merge::apply(inputs, order: &[PageRef]) -> Result<Vec<u8>>`; thumbnails rendered through PDFium for PDF pages and `image`/decode for photos.
- [ ] Failing tests first: merge PDFs preserves page count/order (check extracted text per page); photos (JPEG, PNG, WebP, TIFF, HEIC on macOS) become one page each with EXIF orientation applied and image fitted to page; mixed front/back ID example (photo + photo + PDF) reorders correctly; rotated PDF page keeps `/Rotate`; locked PDF input returns calm needs-password error and no output; corrupt input readable error; output assembled with `lopdf` into new Inbox file with unique name, sources byte-identical, no zero-page output.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test merge`.

### Task T28 — Clean Scan (deskew, crop, shadows)

**Branch:** `feat/m3-pdf-clean-scan`
**Owns:** `src-tauri/src/pdf/clean.rs` (Modify stub), `src-tauri/tests/clean.rs`
**Depends:** T24. **Parallel with:** T25, T26, T27, T29.

- **Interfaces (Produces):** `clean::analyze(image_or_pdf) -> CleanParams { angle_deg, crop_rect, shadow_strength }`; `clean::apply_page(img, params) -> RgbImage`; output PDF builder from processed page images at 300 DPI; a photo input always produces a new PDF and the photo is kept; preview before/after images; handles photos including HEIC when decoded.
- [ ] Failing tests first: synthetic page skewed +4° deskews within 1°; dark border crop removes border keeping 12 px margin; gradient shadow fixture lowers illumination variance while preserving text contrast; PDF page pipeline at 300 DPI; locked PDF rejected calmly; output image-only PDF re-OCRed after confirm; in-place backup/undo and metadata migration for PDFs; a photo yields a new uniquely named PDF in Inbox, the photo stays byte-identical and nothing is replaced; Cancel leaves original untouched.
- [ ] Implement projection-profile angle search ±8°, edge crop with safety margin, blurred-background division, cap 50 MP.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test clean`.

### Task T29 — Sign with reused local signature store

**Branch:** `feat/m3-pdf-sign`
**Owns:** `src-tauri/src/pdf/sign.rs` (Modify stub), `src-tauri/src/signature_store.rs`, `src-tauri/tests/sign.rs`
**Depends:** T24. **Parallel with:** T25, T26, T27, T28.

- **Interfaces (Produces):** `sign::apply(input, placements: &[SignPlacement { page, x, y, w, h, image_png }]) -> Result<Vec<u8>>`; signature store in app-data `signatures/default.png` (never in the Vault): `signature_store::{save_png(app_data, bytes), load_png(app_data), delete(app_data), path(app_data)}`. Saving once is reusable across PDFs; delete removes the file.
- [ ] Failing tests first: place signature on fixtures with page rotation 0/90/180/270 and assert PDFium render shows signature pixels inside expected rect, not mirrored/offset; text layer unchanged; no `/Annots` added; no cryptographic claim; invalid PNG rejected; locked PDF rejected calmly; save -> load -> delete round trip writes only under app-data `signatures/`, never inside Vault; delete removes file; in-place backup/undo and metadata migration; Cancel untouched.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test sign`; no signature bytes ever land in the Vault.

### Task T30 — PDF commands and wiring

**Branch:** `feat/m3-pdf-commands`
**Owns:** `src-tauri/src/commands/pdf.rs`, `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/tests/pdf_flow.rs`
**Depends:** T25, T26, T27, T28, T29. **Parallel with:** none.

- **Interfaces (Produces commands):** `pdf_compress_plan(file_id, target) -> { token, before_bytes, after_bytes, met, steps }` / `pdf_compress_confirm(token)`; `pdf_merge_plan(file_ids) -> { token, pages, total_pages }` (PDFs or photos) / `pdf_merge_confirm(token, order)`; `pdf_clean_plan(file_id) -> { token, angle_deg, crop, preview_before, preview_after }` / `pdf_clean_confirm(token)`; `pdf_sign_plan(file_id, placements) -> { token, preview_png }` / `pdf_sign_confirm(token)`; `pdf_redact_plan(file_id, boxes) -> { token, inspect }` / `pdf_redact_confirm(token) -> { new_path, original_kept: true, original_still_contains_info: true }`; `pdf_cancel(token)`; `signature_load()`, `signature_save(png_bytes)`, `signature_delete()`.
- [ ] Failing integration test first in `tests/pdf_flow.rs`: for in-place tools (Compress, Clean Scan on a PDF, Sign), plan/cancel leaves original byte-identical, plan/confirm replaces atomically, returns before/after sizes, migrates metadata to new hash, keeps backup, and Undo restores original. For Merge, confirm creates a new unique Inbox file (PDFs + mixed photos/HEIC where available) and sources stay byte-identical with no backup. Clean Scan on a photo behaves like a new-file tool: a new PDF, the photo byte-identical, no backup. For True Redact, confirm creates `<name>_redacted.pdf`, leaves original byte-identical, creates no backup, fresh metadata/OCR with no secret in `.ligpit` or index rows tied to redacted hash, and response carries `original_still_contains_info: true`. Unknown/expired tokens rejected; locked PDF fixture returns calm needs-password error for every tool; signature save/load/delete only under app data.
- [ ] Register commands in `lib.rs`/`commands/mod.rs`; tokens are server-side random ids mapped to app-data temp sessions, expiring after 30 minutes or app restart (startup cleans old temp dirs); no command accepts arbitrary output paths.
- **Acceptance:** `cargo test --manifest-path src-tauri/Cargo.toml --test pdf_flow`; redaction never touches backup/replace/undo-restore paths.

### Task T31 — PDF tools UI [UI — needs approved U0]

**Branch:** `ui/m3-pdf-tools`
**Owns:** `src/features/pdf/PdfToolsMenu.tsx`, `src/features/pdf/CompressPanel.tsx`, `src/features/pdf/MergePanel.tsx`, `src/features/pdf/CleanPanel.tsx`, `src/features/pdf/SignPanel.tsx`, `src/features/pdf/RedactPanel.tsx`, `src/features/pdf/ipc.ts`, `src/features/pdf/PdfToolsMenu.test.tsx`, `src/features/pdf/CompressPanel.test.tsx`, `src/features/pdf/MergePanel.test.tsx`, `src/features/pdf/CleanPanel.test.tsx`, `src/features/pdf/SignPanel.test.tsx`, `src/features/pdf/RedactPanel.test.tsx`, `src/App.tsx` (Modify), `src/features/preview/PreviewPane.tsx` (Modify)
**Depends:** U0 approval, T30. **Parallel with:** none in M3.

- [ ] Follow the design guide and attach acceptance evidence. Failing tests first (mock IPC): Compress shows three targets, exact before/after sizes, "target not met" when `met=false`, Confirm calls confirm + shows Undo, Cancel calls `pdf_cancel`; Merge accepts PDFs and photos (file picker accepts both; front/back ID case), thumbnails with drag and keyboard reorder, confirmation; Clean before/after slider + params, and for a photo "Makes a new PDF. Your photo is kept."; photos offer only Merge and Clean scan; Sign has draw/type canvas, saves signature once locally (app data, never Vault), reuses on next open, Delete removes it, label "visual signature only"; Redact draws boxes, requires at least one, shows inspect warnings and image-only warning, after Confirm plainly says "Saved as <name>_redacted.pdf. The original still contains the information." with no Undo-replace promise; locked PDF shows calm "This PDF needs its password" and disables tools; panels emit a completion callback for Compress/Merge success (wired to sound in T33).
- [ ] The tools are a menu beside Rotate that opens one dialog per tool, as in the UI spec; there is no side pane.
- [ ] Implement panels and keyboard-accessible controls per U0; all previews come from backend temp tokens; no client-side PDF mutation.
- **Acceptance:** `npm test -- src/features/pdf`; `npm run build`; cancel leaves original untouched; redaction never claims original was removed; checklist evidence attached.

### Task T32 — M3 acceptance gate

**Branch:** `feat/m3-acceptance`
**Owns:** `src-tauri/tests/m3_slice.rs`, `docs/testing/m3-smoke.md`
**Depends:** T31. **Parallel with:** none.

- [ ] `tests/m3_slice.rs`: end-to-end commands over synthetic fixtures: compress large-image PDF to target and assert exact before/after sizes + text preserved + Undo restores; merge/reorder PDFs and ID photos and check extracted text order/pages; clean skewed/shadowed scan and assert metrics + re-OCR queued; sign rotated page and verify pixels + saved signature store outside Vault + delete; redact secret fixture and run the full extraction/raw-stream/pixel/no-`.ligpit`/no-index proof with original unchanged and no backup; locked PDF calm needs-password for every tool.
- [ ] `docs/testing/m3-smoke.md` manual steps on MacBook Air: open a real-looking PDF and a locked bank-statement PDF (calm state, file normally), try each tool, Cancel leaves original unchanged, Confirm shows exact before/after sizes, Undo restores in-place tools, True Redact saves `<name>_redacted.pdf` and plainly tells user original still contains the information (verify original still there, no backup, search cannot find secret in redacted copy), merge PDFs + front/back ID photos, signature save/reuse/delete, visual checks.
- [ ] Coordinator gate close: set version `0.3.0` in every version field, add the `0.3.0` entry to `CHANGELOG.md`, and create annotated tag `v0.3.0` on the passing `main` commit (`docs/RELEASING.md`).
- **Acceptance:** automated checks pass; manual steps recorded with dates; version `0.3.0`, changelog entry and annotated tag `v0.3.0` are in place.

## Milestone 4 — Launch and polish

**Parallel rules for M4:** T33 and T35 touch disjoint paths and run in parallel. T34 depends on T33 and T2's baseline CI/licenses. T36 depends on T33 and T34. All UI work needs approved U0 and follows the design guide's acceptance checklist.

### Task T33 — Settings, start-at-login, three sounds and gratitude card [UI — needs approved U0]

**Branch:** `feat/m4-settings-sound-gratitude`
**Owns:** `src-tauri/src/settings.rs` (Modify), `src-tauri/src/gratitude.rs`, `src-tauri/src/commands/settings.rs`, `src-tauri/src/lib.rs` (Modify), `src-tauri/src/commands/mod.rs` (Modify), `src-tauri/tests/gratitude.rs`, `src-tauri/tests/settings.rs`, `src/lib/sound.ts`, `src/lib/sound.test.ts`, `src/features/settings/Settings.tsx`, `src/features/settings/Settings.test.tsx`, `src/features/settings/ipc.ts`, `src/features/gratitude/GratitudeCard.tsx`, `src/features/gratitude/GratitudeCard.test.tsx`, `src/App.tsx` (Modify)
**Depends:** U0 approval, T22, T31. **Parallel with:** T35 (T34 after T33).

- **Interfaces (Produces commands):** `get_settings()/set_settings()` (vault path, mute, OCR language, `start_when_i_log_in` default false, version); `set_start_when_i_log_in(bool)` using `tauri-plugin-autostart` 2.7.0 (2.7.0 MIT OR Apache-2.0, verified from `plugins-workspace` LICENSE_MIT/LICENSE_APACHE-2.0); `get_launch_mode() -> { started_hidden }`; `rebuild_index()`; `record_value_event(kind: "filed" | "compressed", bytes_saved?) -> GratitudeState { filed_count, bytes_saved, first_reminder_used, show_card, dismissed }`; `dismiss_gratitude()`; `get_version()`; `notification_permission_state()`.
- [ ] Follow `docs/design/guide/README.md` and attach `docs/design/guide/acceptance.md` checklist evidence. Failing backend tests first: settings JSON persists mute/OCR language/`start_when_i_log_in: false` default and gratitude; `set_start_when_i_log_in(true)` enables the OS login item through the mocked autostart plugin, `false` disables it, failure returns plain message; when start-at-login launches the app, it starts hidden and keeps running offline so T17 notifications can fire; normal launch shows window; counters trigger gratitude card only at 15 filed, 25 MB saved (only positive after<before compress deltas), or first reminder Done, once per Vault; dismiss hides forever; deleting SQLite index does not reset counters or re-show card; no network in any path.
- [ ] Failing frontend tests first: `sound.ts` exposes exactly three event functions `fileArrived`, `fileFiled`, `pdfFinished` (compress or merge finished), each an oscillator+gain envelope with no audio files/network; Mute suppresses all three; AudioContext unlocks on first gesture; no sound on failure/search/hover/OCR/reminders/Escape; TopBar Mute stays visible; Settings toggles mute, OCR language, rebuild index, saved signature replace/delete, a "Start when I log in" switch (off by default) with plain copy, vault path, version; the switch copy explains Ligpit runs hidden/offline to deliver reminders and can be turned off here. Gratitude card: one quiet corner card, one variant, warm zero-guilt copy says Ligpit stays free and open source, makes support optional, includes one optional support link/button; never on first launch/before threshold; permanently dismissible; otherwise support links only in About/website. Attach design acceptance checklist evidence including 90-character filename, unreadable OCR and 50-file copy tests.
- [ ] About follows the UI spec: "leeg-PEET", the approved Tagalog note word for word, a voice button only if a recording ships, and "Support on GitHub Sponsors" (the address is still needed from the owner). Sounds use the spec's recipes; the gratitude card waits for a clear desk.
- [ ] Register settings commands + autostart plugin in `lib.rs`/`commands/mod.rs`; wire App: `fileArrived` after import arrival, `fileFiled` after `file_file` success, `pdfFinished` after T31 Compress/Merge completion callback, record events, show card once; no sounds on anything else.
- **Tests/checks:** `cargo test --manifest-path src-tauri/Cargo.toml --test gratitude --test settings`; `npm test -- src/lib/sound.test.ts src/features/settings src/features/gratitude`; `npm run build`.
- **Acceptance:** tests prove exactly three sound events + mute, start-at-login off by default with mocked autostart and hidden launch, card once with optional support; rebuild index works from UI; design checklist evidence attached.

### Task T34 — Unsigned release pipeline and install instructions

**Branch:** `ci/m4-release`
**Owns:** `.github/workflows/release.yml`, `src-tauri/tauri.conf.json` (Modify), `scripts/sign-macos.sh`, `scripts/verify-macos-signatures.sh`, `docs/install.md`
**Depends:** T33, T2, M1–M3 gates, open decisions 6/7/8. **Parallel with:** T35.

- [ ] Release-only workflow (CI and license jobs stay in T2's `ci.yml`/`licenses.yml`): on version tag build macOS `.dmg`/`.app` and Windows per-user NSIS `.exe`; `tauri.conf.json` sets `bundle.macOS.signingIdentity: "-"`, bundles PDFium dylib, `tessdata_fast/eng.traineddata`, IBM Plex font files + OFL license, Windows `webviewInstallMode` per decision 6 and NSIS currentUser install; no signing secrets; artifacts + `SHA256SUMS.txt` attached to GitHub Release.
- [ ] `scripts/sign-macos.sh`: ad-hoc sign bundled PDFium dylib (and any nested dylib) then `.app` inside-out (`codesign --force --sign -`); `scripts/verify-macos-signatures.sh` runs `codesign --verify --deep --strict --verbose=2` and fails on unsigned nested code; `spctl -a -vv` expected to reject and documented.
- [ ] `docs/install.md`: exact macOS Gatekeeper alert names and System Settings > Privacy & Security > Open Anyway steps (Apple 102445/mh40616; state Open Anyway is available for about an hour after you try to open the app); ad-hoc signing note; Windows SmartScreen "Windows protected your PC" > More info > Run anyway, per-user install, possible unknown-publisher UAC, Windows 11 Smart App Control note, Windows marked preview/untested by hand per decision 7; WebView2 requirement per decision 6; SHA256SUMS; offline runtime/no telemetry; mention "Start when I log in" setting works offline and how to disable it.
- [ ] Run `node scripts/check-version.mjs` against the pushed tag (`GITHUB_REF_NAME`) as the first release-workflow check; fail before building when the tag differs from the version fields.
- [ ] Validate YAML locally, run sign+verify scripts on a local bundle, run `workflow_dispatch` on the branch/PR CI to confirm both OS jobs build.
- **Acceptance:** release artifacts include SHA256SUMS; release workflow rejects a tag that differs from the version fields; macOS `codesign --verify --deep --strict` passes; install doc steps match the 2026-12-22 sources and corrected Open Anyway wording.

### Task T35 — Contributor terms documents

**Branch:** `docs/m4-contributor-terms`
**Owns:** `CONTRIBUTING.md` (Modify), `docs/legal/CLA.md`, `docs/legal/dco-policy.md`, `docs/legal/README.md`
**Depends:** open decision 2 (owner choice); can start once option A is chosen. **Parallel with:** T33, T34.

- [ ] Update the existing `CONTRIBUTING.md` rather than replacing it: keep the welcoming intro, current limitations, fixed promises, branch names and commit style, and add the decided contributor terms: build/test offline steps, DCO `Signed-off-by` (`git commit -s`), sign individual/corporate CLA before first PR merge, SPDX `GPL-3.0-or-later` headers, no drive-by formatting.
- [ ] `docs/legal/CLA.md`: template for option A from architecture section 10 — perpetual, worldwide, non-exclusive, royalty-free, irrevocable, sublicensable license to use, modify and distribute contributions under any terms including commercial terms; contributor keeps copyright; no assignment; patent grant; representations; corporate path. Header: "template — not legal advice; requires owner's lawyer approval before use".
- [ ] `docs/legal/dco-policy.md`: DCO 1.1 reference + CI check for `Signed-off-by` matching author; `docs/legal/README.md` explains CLA vs DCO options and points to architecture section 10.
- [ ] Verify links to DCO 1.1, Harmony, Apache contributor agreements resolve; grep no adopted section promises assignment unless owner chose option C.
- **Acceptance:** consistent with recorded owner decision; flagged for lawyer review before enforcing CLA; no code changes.

### Task T36 — Playwright flows, manual test plans and README screenshots

**Branch:** `test/m4-ui-and-manual`
**Owns:** `playwright.config.ts`, `e2e/mockBackend.ts`, `e2e/filing.spec.ts`, `e2e/snap-reminders.spec.ts`, `e2e/pdf-tools.spec.ts`, `e2e/settings.spec.ts`, `docs/testing/manual-macos.md`, `docs/testing/manual-windows.md`, `README.md` (Modify)
**Depends:** U0 approval, T33, T34. **Parallel with:** none. **Marked UI test work** — selectors follow approved UI spec; follow design copy guardrails.

- [ ] Follow `docs/design/guide/README.md` and attach `docs/design/guide/acceptance.md` evidence for the UI flows. Configure Playwright against built Vite app with `e2e/mockBackend.ts` injected before load (mock Tauri invoke/events, deterministic fixtures, no real runtime/network).
- [ ] `filing.spec.ts`: first-run vault choice + sync calm note, simulated drop, batch 50 calm state, the sentence requires a shelf (1-6), doubtful date flag, Enter files + message slip + Cmd/Ctrl+Z, a drawer click opens and never files, rapid Enter double-files nothing, Show the text and Copy all, Cmd/Ctrl+K search snippet, preview via Space, J/K/arrow navigation, P/M/1-6 shortcuts, single-key shortcuts inert in text fields, Mute always visible, Open Vault Folder button calls opener, Coming Up card absent when nothing due, password PDF calm state, no-text state.
- [ ] `snap-reminders.spec.ts`: Snap modal shows QR + typed-address code copy, LAN selector, plain-HTTP warning, firewall/AirDrop fallback guidance, close revokes session, upload list; Coming Up overdue first, View/Snooze/Done + Undo, due-today card text, card absent when nothing due; no camera preview.
- [ ] `pdf-tools.spec.ts`: Compress exact before/after sizes/not-met + Undo, Merge PDFs + photos reorder, Clean before/after, Sign save/reuse/delete + "visual signature only", Redact warning + result copy "original still contains the information" and no Undo-replace; locked PDF disabled calmly; Cancel leaves state.
- [ ] `settings.spec.ts`: mute persists, OCR language/rebuild, "Start when I log in" off by default + toggle copy, signature delete, version, gratitude card thresholds/once/optional support copy, exactly three sound events with mute suppressing.
- [ ] `docs/testing/manual-macos.md`: full MacBook Air M4 + iPhone 17 Pro Max checklist from architecture section 9 (all items including QR scan no typed code, typed code lockout, AirDrop HEIC, password PDF, True Redact new-file/no-.ligpit-leak spot check, ID photos merge, saved signature, "Start when I log in" hidden launch + notification while running + offline check, Gatekeeper Open Anyway, fonts/colors visual check with design acceptance evidence) with pass/fail/date/notes.
- [ ] `docs/testing/manual-windows.md`: untested-by-hand Windows list from architecture section 9 (SmartScreen, firewall, per-user install/UAC, clean-machine WebView2, Windows.Media.Ocr language packs, Windows HEIC decoder, reserved names in Explorer, OneDrive sync, sleep/resume, antivirus false positives, DPI, screen readers, toast notifications and "Start when I log in" hidden launch) marked "must pass before Windows leaves preview".
- [ ] Add real app screenshots to `README.md`, captured from a running build; never use mockups or design renders shown as the finished app. Caption them plainly; if the app cannot honestly show a feature yet, leave it out until it can.
- **Checks:** `npx playwright test`; execute manual macOS checklist; Windows items stay unchecked until hardware exists (open decision 7).
- **Acceptance:** Playwright specs pass in CI without network; manual checklists complete and linked from `docs/install.md`; design checklist evidence for UI flows attached; README screenshots are real captures from a running build, never mockups shown as finished.

---

## Scope to task map

| Scope item | Tasks | Architecture |
|---|---|---|
| First launch: one question, Vault default in Documents, create six shelves + Inbox, calm synced-folder note | T4, T9 | §2, §7 |
| Drag and drop anywhere, 50-file calm batch | T8, T9, T23 | §6 |
| Watched Inbox folder (including AirDrop/HEIC and locked PDFs) | T13, T23 | §6 |
| Local Wi-Fi Phone Snap: QR fragment auto-pair + typed-address code, LAN-only server, token auth, limits, CSP, plain-HTTP warning, OS prompts, AirDrop/USB/Nearby Share fallback | T14, T18, T23, T34 | §6 |
| Offline OCR, 50 files queued without freezing UI; OS vs bundled comparison; Tesseract in M2 | T6, T12, T16, T19, T23 | §4 |
| Password-protected PDFs: file normally, no OCR, calm needs-password state, tools disabled | T5, T6, T8, T9, T16, T19, T24–T32 | §4, §5, §6 |
| HEIC: ImageIO decode on macOS, Windows system decoder evaluated with plain message | T1, T6, T9, T13, T27 | §6, §11 |
| Deterministic suggestions: date (system region + check flag), store, item, shelf (unselected until chosen), reminder (IDs/passports included) | T7, T8, T9, T23 | §2 |
| Enter files to shelf-first Vault path; never lose/overwrite; collisions, cross-volume, Windows reserved names, crash mid-move, undo; synced folders supported; drawers over real shelf folders | T3, T15, T20, T23 | §2 |
| Search Cmd/Ctrl+K names + OCR snippets; rebuildable index; last-known-path metadata migration; identical bytes; reminders/OCR live in `.ligpit` | T4, T10, T17, T33 | §3 |
| Coming Up: 30 days, View/Snooze/Done, card absent when nothing due; local desktop notifications while running; optional start-at-login off by default, offline | T17, T21, T22, T33, T36 | §3, §7 |
| PDF Compress, Merge (PDFs + photos), Clean Scan, Sign (saved local signature), True Redact (new file, no backup, proof test, original stays) | T24–T32 | §5 |
| 90-degree rotation; no-text graceful handling | T16, T19 | §4 |
| Full keyboard map, shortcuts inert in text fields, always-visible mute, Open Vault Folder button | T9, T20, T22, T33, T36 | §7 |
| Exactly three synthesized sounds (file arrives, file filed, PDF compress or merge finished) with mute | T9, T31, T33, T36 | §7 |
| One dismissible gratitude card after value (15 filed, 25 MB saved, first reminder) with optional support | T33, T36 | §7 |
| Design system: warm stationery, owner colors, IBM Plex fonts OFL-1.1, design guide acceptance checklist on every UI task | U0, T1, T2, T9, T10, T18–T21, T31, T33, T36 | §7 |
| Distribution at $0: unsigned Windows, ad-hoc/non-notarized macOS, Gatekeeper/SmartScreen steps, free signing options | T2, T34 | §8 |
| Testing: MacBook Air M4 + iPhone 17 Pro Max hardware, Windows CI-only and untested list, baseline CI from M1 | T2, T11, T23, T32, T34, T36 | §9 |
| Contributor terms (CLA vs DCO, separate commercial terms) | T35 | §10 |
| Dependency table + checked licenses (plugins/autostart/notification, HEIC binding, OFL fonts only for fonts) and CI enforcement | T1, T2, T12 | §11 |
| First milestone: drop, OCR, suggest, file to disk, find it again | U0, T1–T11 | §1–§3 |

**Out of scope (no tasks):** cloud sync, accounts, local LLMs, native mobile apps, full PDF editing, Office converters, budgeting charts, multi-user, Docker, plugins.

## Sequencing and parallel summary

- **Before coding:** U0 runs parallel with T1; no [UI] task starts before owner approval of U0. T1 first, then T2 baseline CI + license policy must land before Windows-specific code. T1 excludes `tesseract`, `notify` and `notify-debouncer-full`, does not import `tokens.css`, and uses no color values; T9 adds the `tokens.css` import after U0 approval, T12 adds `tesseract` to Cargo files, and T13 adds `notify` + debouncer after T12. After T2: T3 and T5 run in parallel (T5 adds the pinned PDFium fetch/checksum script and resources; fetched at build time only, never runtime); T4 and T7 after T3; T6 after T4 and T5; T8 after T3–T7; T9 after T8 + U0 approval; T10 after T9; T11 gate. T12 (Tesseract) waits for M2 and never blocks M1; M1 uses macOS Vision for real OCR and mocks the engine on Windows CI.
- **Gate ordering:** T11 is in the Depends of every M2 task (T12–T23), so no M2 work reaches file-sharing tasks before M1 passes; T23 is in T24's Depends, so no M3 work shares `lib.rs`, `commands/mod.rs`, `App.tsx`, `PreviewPane.tsx` or `tests/` with M2 before the M2 gate. Every shared path in the task graph is ordered by a transitive dependency (verified).
- **Open decisions needed early:** decision 3 (Tesseract installer size) before T12; decision 4 (CC0 notify) before T13; decision 5 (iPhone capture) before T14/T23; decision 2 (contributor terms) before T35; decisions 6/7/8 before T34; decision 12 (password prompt) revisits after v1; decision 9 (no auto-update) reflected in T34. Decided already: layout, synced folders, reminders/notifications/start-at-login, fonts, colors, app license, HEIC, sounds, gratitude, redaction new-file rule.
- **M2 parallel:** after T11, T12, T14, T15, T16, T17 (backend) run together; T13 depends on T12 (Cargo files) and then runs alongside T14–T17; T18, T19, T20, T21 (UI components, disjoint folders) run together after T11 + U0 approval; T22 wiring; T23 gate.
- **M3 parallel:** T24 depends on T23 (plus T5 and T15); T25–T29 run together after T24; T30 wiring; T31 UI; T32 gate.
- **M4 parallel:** T33 and T35 together; T34 after T33; T36 after T33 and T34.
- **Branch rule:** each task branches from current `main` after its dependencies merge, uses the exact branch name given, edits only its Owned paths, and never touches `main`.
