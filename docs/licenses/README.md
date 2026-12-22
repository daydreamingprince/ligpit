# License policy and third-party notices

Ligpit is licensed under GPL-3.0-or-later (see `LICENSE`). Dependencies must be
GPL-3.0 compatible and permissive. The policy applies to direct and transitive
Rust crates and npm packages:

- Allowed: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unlicense and
  Unicode-3.0.
- SIL OFL-1.1 is allowed for bundled fonts only (IBM Plex Sans and IBM Plex
  Mono), never for code packages.
- CC0-1.0 is allowed for `notify` only, per owner decision 4 (2026-12-22).
- MPL-2.0, GPL, AGPL, LGPL, CC-BY-SA and unknown or missing licenses are
  rejected. Exceptions are added only after the owner or plan approves them.
- Exceptions pair one package name with one license. A different license on the
  same package still fails, and an approved license on another package still
  fails. Neither MPL-2.0 nor BlueOak-1.0.0 is on a general allowlist.

## Approved per-package exceptions (2026-12-22)

The owner approved exactly these nine exceptions by package name:

| Package | Ecosystem | License | Role |
| --- | --- | --- | --- |
| `option-ext` | Rust | MPL-2.0 | Linked into the app through `tauri` and `tauri-plugin-autostart` (`dirs` -> `dirs-sys` -> `option-ext`). |
| `cssparser` | Rust | MPL-2.0 | Build-time only, reached through `tauri-macros`/`tauri-codegen` -> `tauri-utils` -> `dom_query`. |
| `cssparser-macros` | Rust | MPL-2.0 | Build-time only, a proc-macro used by `cssparser`. |
| `dtoa-short` | Rust | MPL-2.0 | Build-time only, a dependency of `cssparser`. |
| `selectors` | Rust | MPL-2.0 | Build-time only, reached through `dom_query`. |
| `lightningcss` | npm | MPL-2.0 | Development tool, a dependency of Vite. |
| `lightningcss-darwin-arm64` | npm | MPL-2.0 | Development tool, the optional macOS arm64 binary for `lightningcss`. |
| `lightningcss-win32-x64-msvc` | npm | MPL-2.0 | Development tool, the optional Windows x64 binary for `lightningcss`. |
| `lru-cache` | npm | BlueOak-1.0.0 | Development tool, a dependency of jsdom. |

Checked with `cargo tree`: `option-ext` is the only one of the five Rust crates
linked into the app. The other four are reached only through the
`tauri-macros`/`tauri-codegen` proc-macro path used at build time. The npm
packages are development tools installed from `devDependencies` (Vite and
jsdom); they are not shipped in the built application.

The nine exceptions are listed in `deny.toml` (Rust crates), `about.toml`
(Rust notice rendering) and `scripts/check-licenses.mjs` (npm policy check and
the shared per-package test list).

## What checks what

- `deny.toml` is enforced by `cargo-deny` for Rust crates, checking both the
  macOS Apple Silicon (`aarch64-apple-darwin`) and Windows x64
  (`x86_64-pc-windows-msvc`) targets:
  `cargo deny --manifest-path src-tauri/Cargo.toml check licenses`.
- `about.toml` configures `cargo-about` for rendering notices.
- `scripts/check-licenses.mjs` reads `package-lock.json` and checks every npm
  package required by the policy targets (macOS arm64 and Windows x64: universal
  packages plus packages whose `os`/`cpu` match a target). This gives the same
  result on every OS instead of depending on which optional platform packages
  are installed. It also checks the bundled font files and OFL license text,
  checks the pinned PDFium manifest and complete archive license set, and
  verifies that `docs/licenses/THIRD_PARTY_NOTICES.md` matches generated output.
- `scripts/check-licenses.test.mjs` has fixture tests for denied, allowed,
  missing and font-only licenses, the approved exception pairs, and the
  OS-independent npm policy scope.

Other `lightningcss` platform packages in `package-lock.json` (Linux, Android,
FreeBSD, macOS x64 and Windows arm64) are listed in the notices with their
declared license, but they are not policy targets and are not checked.
`lightningcss-win32-x64-msvc` (MPL-2.0), required by the Windows x64 target, is
one of the nine approved exceptions.

## Regenerating notices

Install dev tools into an ignored folder inside the worktree, not globally:

```sh
cargo install --locked --root src-tauri/target/tools cargo-deny --version 0.22.3
cargo install --locked --root src-tauri/target/tools cargo-about --version 0.9.3 --features cli
node scripts/check-licenses.mjs --write
node scripts/check-licenses.mjs
```

The script finds `cargo-about` on `PATH`, via `CARGO_ABOUT`, or in
`src-tauri/target/tools/bin`. CI installs pinned `cargo-deny` and `cargo-about`
releases with `taiki-e/install-action`.

`THIRD_PARTY_NOTICES.md` contains the bundled font license text, license texts
for Rust crates built for macOS and Windows, and license texts for npm packages
from `package-lock.json` (including platform-specific optional packages by
declared license, so the generated file is identical on every OS). It includes
the MPL-2.0 text and the exact source location for the linked `option-ext`
version.

## Bundled native code

### PDFium (approved 2026-12-22, pinned release only)

The owner approved PDFium for the pinned `bblanchon/pdfium-binaries`
`chromium/8218` release (version `161.0.8218.0`) on 2026-12-22, on these terms:

- Only these exact archives and SHA-256 values are approved, as recorded in
  `PDFIUM_APPROVAL` in `scripts/check-licenses.mjs` and pinned in
  `src-tauri/pdfium-checksums.json`:
  - `pdfium-mac-arm64.tgz` — `2252fbdd084c6691da6b53629c2c512fcbe04cd20baae1eae3c4fb573e59f18f`
  - `pdfium-mac-x64.tgz` — `29112f4f2ea351b8285ca62dacbcbd825f184f914cbe8486b1de4a4c85013082`
  - `pdfium-win-x64.tgz` — `b2618ee0062c49b784d42457f8ec9a7fa600f2068f3a3da29abed81966eae6ec`
- A different PDFium release, version, target set, URL or archive checksum
  needs a new owner review. `node scripts/check-licenses.mjs` fails when any of
  those changes.
- The FreeType License (FTL), the Independent JPEG Group License (IJG), the
  Anti-Grain Geometry 2.3 license (AGG-2.3), the Boost Software License 1.0
  (BSL-1.0) and Apache-2.0 WITH LLVM-exception are allowed only as parts of
  PDFium. They are not added to `ALLOWED_LICENSES`, `deny.toml` or `about.toml`,
  and tests confirm they still fail for any ordinary dependency.
- LGPL, GPL and MPL stay blocked. The complete archive license set ships under
  `docs/licenses/native/pdfium/` (root `LICENSE` plus `licenses/`, 21 files) and
  is bundled with the app under `licenses/pdfium/`. Its own license and
  third-party licenses are included in `docs/licenses/THIRD_PARTY_NOTICES.md`.
- The 2.6 MB general Rust standard library notice
  (`docs/licenses/native/pdfium/licenses/rust-library.html`) ships as a
  separate file and is not inlined in `THIRD_PARTY_NOTICES.md`. It includes
  MPL-2.0 and LGPL-3.0+ entries (`fortanix-sgx-abi`, `gmp-mpfr-sys`, `rug`)
  that belong only to the general Rust standard library notice. No trace of
  those crates was found in the shipped macOS arm64 or Windows x64 PDFium
  libraries; that is recorded as "no trace found", not as proof.
- The binary distribution credits the FreeType Team and the Independent JPEG
  Group in `THIRD_PARTY_NOTICES.md` as their license terms request.

`scripts/check-licenses.mjs` keeps a registry of native components. PDFium is
marked `included = true` with its complete archive license file list; Tesseract,
Leptonica and `tessdata_fast` remain `included = false` and are not bundled yet.
The generator fails if an included component is missing a license file, has an
unlisted license file in its archive folder, or its pinned manifest changed.

## Development tools not shipped

`cargo-deny` 0.22.3 and `cargo-about` 0.9.3 are development-only CI tools, not
part of Ligpit. Both are MIT OR Apache-2.0 (LICENSE-APACHE and LICENSE-MIT,
checked 2026-12-22). Playwright browser binaries are downloaded in CI and are
not shipped.
