# Releasing Ligpit

Ligpit is an early preview. This page sets the rules for cutting releases, explains the files the workflow makes and says how to take a bad release back.

## Version numbers

Ligpit uses [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html). Tag releases `vMAJOR.MINOR.PATCH`, such as `v0.2.0`; the version fields in app files hold the bare version, `0.2.0`.

A change is breaking when existing user data may stop working: the Vault folder layout (`Vault/<Shelf>/<Year>/`, `Vault/QR Codes/<Kind>/` and `Vault/Inbox`), the `.ligpit` metadata, OCR, money or QR records, or settings that an older or newer version can no longer read. Internal code and command names do not break users by themselves; their files and settings do.

During 0.x, Ligpit is a preview. SemVer allows breaking changes in a MINOR release while the version starts with 0, but we still call them out plainly in the changelog. PATCH releases fix bugs and must not break existing data. From 1.0.0 on, a breaking change needs a new MAJOR version.

## Milestones and test builds

| Version | When it is cut |
| --- | --- |
| `v0.1.0` | After acceptance gate T11 (milestone M1, filing and search) |
| `v0.2.0` | After acceptance gate T23 (milestone M2: amounts with currency, QR codes, reminders, login start, in-app updates and Windows removal) |
| `v0.3.0` | After acceptance gate T32 (milestone M3, PDF tools) |
| `v0.4.0` | After acceptance gate T43 (milestone M4, Money page) |
| `v1.0.0` | After the last v1 task (T36) and its acceptance checks (milestone M5, launch and polish) |

Fixes between milestones raise the PATCH number, for example `v0.1.1`. Test builds use the SemVer pre-release suffix `-beta.N`, for example `v0.2.0-beta.1`. Each new test build raises `N`; the final release drops the suffix.

## Tags

- Annotated tags only: `git tag -a v0.2.0 -m "Ligpit v0.2.0"`.
- Tag the exact `main` commit that passed every check: CI, license checks, the version check and the milestone's acceptance gate.
- Published tags are never moved, deleted or reused. A bad release gets fixed and shipped as a new PATCH version with a new tag.
- The maintainer cuts releases; task branches never tag or push to `main`.

## One version everywhere

The version must match in all of these:

- `package.json` and `package-lock.json` (top level and `packages[""]`)
- `src-tauri/Cargo.toml` and the `ligpit` entry in `src-tauri/Cargo.lock`
- `src-tauri/tauri.conf.json`
- `README.md`, `docs/install.md`
- `site/public/index.html`, `site/public/get/index.html`, `site/public/help/index.html`, `site/check-get.mjs`
- `.github/ISSUE_TEMPLATE/bug.yml` and `.github/ISSUE_TEMPLATE/idea.yml`
- `e2e/about.e2e.ts`
- `CHANGELOG.md` (the release heading, added by hand)
- the git tag (`vMAJOR.MINOR.PATCH`)

On a clean release branch, change every app version field and public version line with one command:

```sh
node scripts/set-version.mjs 0.2.0
```

It checks the current files first, changes all the places listed above except `CHANGELOG.md`, and checks the result. It refuses a malformed version or a tree whose versions already disagree. `CHANGELOG.md` is never changed by the command: move the `Unreleased` entries under the new version with today's date, rewrite the intro above them, leave a fresh `Unreleased` section and add the new version's link at the bottom.

Once the version is dated, `scripts/site-claims.test.mjs` must point at that entry instead of `Unreleased`.

`scripts/check-version.mjs` fails when any of these files disagree, when the public page or issue template still carries another version, with `--tag vX.Y.Z` when the tag disagrees, or when that version is missing from `CHANGELOG.md`. The release workflow runs it before building.

## Release files and who uses them

A tagged release makes these files for version `X.Y.Z`:

| File | System | Who uses it |
| --- | --- | --- |
| `Ligpit_X.Y.Z_aarch64.dmg` | macOS Apple Silicon | A person downloading the app. Its Ligpit.app is ad-hoc signed, hardened runtime, with the PDFium entitlement; not notarized. Not used by the updater. |
| `Ligpit.app.tar.gz` | macOS updater | The in-app updater: downloads, checks the `.sig` against the app's built-in public key and swaps the `.app` bundle. |
| `Ligpit.app.tar.gz.sig` | macOS updater | The signature Tauri makes for the updater archive. Its contents go into `latest.json`; the file is also published and listed in `SHA256SUMS.txt`. |
| `Ligpit_X.Y.Z_x64-setup.exe` | Windows | A person downloading the per-user NSIS installer, and the in-app updater (the same file, run with `/UPDATE` in passive mode). |
| `Ligpit_X.Y.Z_x64-setup.exe.sig` | Windows updater | The signature Tauri makes for the setup file. Its contents go into `latest.json`; the file is also published and listed in `SHA256SUMS.txt`. |
| `latest.json` | Both updaters | The one fixed update address, `https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json`. Holds version, date, notes and, for `darwin-aarch64` and `windows-x86_64`, the GitHub download address, the size in bytes and the minisign signature. Listed in `SHA256SUMS.txt`; never downloaded directly by a person. |
| `SHA256SUMS.txt` | People | The fingerprints of every published release file except itself, using the `sha256sum -c` line shape. Linked from the Get page and `docs/install.md`; a person compares the line for the file they downloaded. |
| Release notes | People | The version's `CHANGELOG.md` entry, rendered by `scripts/release-notes.mjs`. It is the GitHub Release body (a draft until a person publishes it) and the `notes` text inside `latest.json`. |

Inside the installed macOS app the files are `Contents/Info.plist`, `Contents/MacOS/ligpit`, `Contents/_CodeSignature/CodeResources`, `Contents/Resources/icon.icns`, `Contents/Resources/pdfium/libpdfium.dylib`, `Contents/Resources/licenses/LICENSE`, `Contents/Resources/licenses/THIRD_PARTY_NOTICES.md` and the 21 files under `Contents/Resources/licenses/pdfium/`. The Windows installer places Ligpit's `.exe`, `pdfium\pdfium.dll`, `licenses\LICENSE`, `licenses\THIRD_PARTY_NOTICES.md` and `licenses\pdfium\...`, plus its uninstaller and WebView2 bootstrapper. The 0.2.0 build has the same installed file list as 0.1.0; its notices file is larger because it lists the updater, QR and other new crates, and its NSIS hooks remove the person's login-start entry on uninstall (not on `/UPDATE`).

The macOS and Windows build steps compare the installed license and notice files with `docs/licenses/` and `docs/licenses/THIRD_PARTY_NOTICES.md` before uploading anything (`scripts/check-bundle-licenses.mjs`). `docs/licenses/README.md` explains how to regenerate the notices and lists the approved license exceptions.

## What the release workflow does

`.github/workflows/release.yml` runs when a tag beginning with `v` is pushed, such as `v0.2.0`, and can also be started by hand with **Run workflow** (`workflow_dispatch`) for a trial.

On a tag, the first `check` job stops the release before anything is built or uploaded when:

- `node scripts/check-version.mjs --tag <tag>` finds that the tag does not match every version field or public page, or the changelog has no heading for it;
- `node scripts/check-update-key.mjs` finds that `plugins.updater.pubkey` is still `LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET` or is not a readable minisign public key;
- the tag commit is not on `main`;
- the newest run of `version`, `macos`, `windows`, `cargo-deny`, `cargo-deny-advisories` or `notices` on the tagged commit failed, is still running or is missing (`scripts/release-checks.mjs`);
- `node scripts/release-notes.mjs --tag <tag>` finds no entry for that version in `CHANGELOG.md`, or the entry is empty.

The release notes are rendered from that version's changelog entry through `scripts/changelog.mjs`. After the checks pass, the `release macos` job builds the Apple Silicon `.dmg` and `.app.tar.gz` with its `.sig`, checks the dmg contents (background, the Applications link, the copied app and `scripts/check-macos-app.sh`), checks the app inside the updater archive, and checks the update signature against the public key before uploading its artifact. The `release windows` job builds the per-user NSIS `-setup.exe` with its `.sig`, checks that signature against the public key, installs it silently, checks the packaged PDF self-check passes and fails without its bundled PDFium, checks the installed license and notice files, and uploads its artifact. Missing or wrong signing secrets stop the build in those jobs before their upload steps; a wrong or placeholder public key also stops the local release build because `src-tauri/tauri.release.conf.json` runs `check-update-key.mjs` before the frontend and Rust build.

The `prepare` job downloads both built artifacts, renders the release notes, checks that the folder holds exactly the five pre-release files (`scripts/check-release-files.mjs --stage pre`), writes and verifies `latest.json` with `scripts/latest-json.mjs` using `--pubkey-file src-tauri/tauri.conf.json` and `--tag`, writes and verifies `SHA256SUMS.txt`, and checks the final seven-file set (`--stage final`). The Mac updater archive keeps the name Tauri gives it, without a version. `latest-json.mjs` checks the exact updater file names, addresses, sizes, signature file name and version, and verifies each signature bytes-for-bytes with the app's public key, so a signature made for another file or another signing key stops the release here. The `publish` job checks out the config again, checks the file set, `latest.json` and checksums again with the tag and public key, and only then creates the draft release. Neither job uploads a release asset until the build's signature and license checks pass.

In-app updates need two GitHub Actions secrets, given only to the macOS and Windows build steps: `TAURI_SIGNING_PRIVATE_KEY` (the release Tauri signing private key) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Never put either in a file in this repository, an issue, a pull request, chat, a script or a log. Ordinary CI and local builds do not need either secret. A missing or wrong private key, password or public-key pairing stops the release before its artifact is uploaded.

The two build jobs are named `release macos` and `release windows` so that neither can be mistaken for the `macos` and `windows` checks the first job asks for. Each uploads its files from one folder, so the later jobs find them side by side.

### When a run fails half way

Nothing is offered to anybody until a person publishes the draft.

- **A build, `prepare` or a passing fault in `publish`:** choose **Re-run failed jobs**. The tag stays.
- **`publish` failed after it started creating the release:** look on the Releases page for a draft for the tag, delete the draft (not the tag), then re-run the failed job.
- **The fault is in the tagged code or files:** a tag is never moved or reused. Fix it on `main` and release the next PATCH version. A version that was tagged but never published is simply skipped.
- **A secret or setting is wrong:** correct it in GitHub and re-run the failed jobs.

A run started by hand is a trial: it runs the version check, builds both systems (so it also needs the signing secrets and the real public key), runs the packaged checks and uploads the files as workflow artifacts only. It never creates a tag or a release. For a local manual updater trial without a release, build two trial `.app` bundles with the trial feature and config (`npm run tauri build -- --bundles app --features update-trial --config src-tauri/tauri.trial.conf.json`), make a throw-away key with `node node_modules/@tauri-apps/cli/tauri.js signer generate --write-keys throwaway.key`, and run `scripts/try-update.sh older.app newer.app throwaway.key password`; the script builds nothing and keeps everything inside a temporary folder with its own HOME, TMPDIR and `app.ligpit.desktop.trial` identifier. Add `--checking-on` to start the trial with checking switched on so the slip comes by itself.

On a Mac running macOS 27, release builds with Rust 1.94.0 fail with `can't find crate for phf_macros` (the stripped helper library is not loadable there); local trial builds use the newer installed Rust.

The `publish` job creates a **draft** GitHub Release with the dmg, the macOS updater archive, the Windows installer, their two `.sig` files, `latest.json`, `SHA256SUMS.txt` and the generated release notes. A person reviews the draft and publishes it; the workflow never publishes a release itself. It stops if a release or draft for the tag already exists, so delete an unpublished draft before running it again. The release builds use `--locked`.

The workflow uses narrow permissions: read-only by default, the first job may also read check results, and only the publishing job can write to release contents. Signing secrets are scoped to the two build steps only and are never printed or written into an artifact or available to pull requests. It pins every action to a full commit hash. Untrusted values such as the tag name are passed through environment variables and quoted, never pasted into shell commands.

## The update key: make it and back it up

Do this once for the release key, on your own Mac, in a private folder outside this repository. Never print, copy into chat or paste the private key anywhere except the two GitHub secrets below. The public key is not secret.

1. Generate the key. The command asks for a password twice; choose a long one and keep it in your password manager. The password is not shown on screen or written to a log.

   ```sh
   node node_modules/@tauri-apps/cli/tauri.js signer generate --write-keys ../ligpit-update.key
   ```

   It writes `../ligpit-update.key` (private, never share) and `../ligpit-update.key.pub` (public).
2. Show only the **public** key with `cat ../ligpit-update.key.pub`. It is one base64 line beginning with `dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6`. Paste that whole line into `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, replacing `LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET`. Run `node scripts/check-update-key.mjs`; it should print `update public key is set`. The placeholder can no longer be released: `node scripts/check-update-key.mjs` fails and a release build with `tauri.release.conf.json` stops before compiling.
3. Back up the private key file and the password separately, in two safe places (for example an encrypted drive and your password manager's secure notes). Losing either the key or its password means you cannot sign another update. Anyone with both can sign an update for Ligpit. Do not keep the only copy on this computer or in the repository.
4. In GitHub, open the repository's **Settings → Secrets and variables → Actions** and add two repository secrets: `TAURI_SIGNING_PRIVATE_KEY` is the exact contents of `../ligpit-update.key` (use a text editor to copy the file; do not run a command that prints it), and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` is its password. Save them as repository secrets only. The release workflow passes them only to the macOS and Windows build steps; logs never contain them. Do not put them in Dependabot or environment files, issues or pull requests.
5. To check the setup without releasing, run a manual **Release → Run workflow** trial (`workflow_dispatch`). It builds both systems, checks each update signature against the public key, and uploads only workflow artifacts. It creates no tag and no release.

If the private key or password is ever exposed, treat the key as compromised: generate a new key on a clean Mac, back it up, replace the GitHub secrets and the public key in the next version, and never move an old tag. A version already installed keeps trusting the public key it shipped with, so an old key cannot be retired from old copies until they update.

## latest.json and what people see

`latest.json` is written by `scripts/latest-json.mjs` with the tag's version, UTC date, rendered release notes and both platform entries. Each entry has the GitHub address `https://github.com/daydreamingprince/ligpit/releases/download/vX.Y.Z/<file>`, the size in bytes and the base64 minisign signature from the matching `.sig` file. A signature whose trusted comment names another file, another version, or fails the public-key check is refused.

The updater asks `https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json`. GitHub's `/releases/latest` skips **drafts** and **pre-releases**. So for a real version that people should receive in the app (such as 0.2.0), leave **Set as a pre-release** unchecked and publish the draft as a normal release. A pre-release or draft is only for a test build that should not be offered by the updater; its JSON is not at `/releases/latest`. The 0.1.0 app has no updater at all (its tag has no updater plugin or update menu), so people on 0.1.0 see no update question and must download 0.2.0 from the Releases page or the Get page themselves. People on 0.2.0 see the normal update question or slip when 0.2.1 or later is published normally.

An installed 0.2.0 handles the endpoint changing without breaking: if no latest release exists (GitHub returns 404), the look fails and says Ligpit couldn't reach GitHub; if the newest release is older than or equal to 0.2.0, it says it is newest and never downgrades; if `latest.json` is damaged, too large, redirected or missing its platform fields, it refuses it and keeps the switch as it was. A failed look never repeats in a tight loop: a daily look waits for the next day, and a downloaded verified update already waiting is kept. These cases are covered by `src-tauri/tests/updates.rs`.

## If a release is bad

The shortest safe plan, with no tag reuse:

1. **Take it back from `/releases/latest`.** On GitHub, edit the bad release and tick **Set as a pre-release** (or delete the release; its tag stays). `/releases/latest` skips pre-releases and drafts, so installed apps stop being offered the bad version within their next look. Do not delete or move the tag, and do not publish a corrected file under the same tag. If the bad version was never published, delete the draft before running the workflow again. People who already installed it keep it; if it cannot open, tell them on the Releases page to download the fixed version from the Get page.
2. **Fix it on a new branch and ship a new PATCH.** Make the fix on `main` through a pull request, write the changelog entry (including what went wrong in plain words), and on the release branch run `node scripts/set-version.mjs 0.2.1`, move the changelog entry and run `node site/changelog.mjs`. Run all checks and `node scripts/check-version.mjs --tag v0.2.1` and `node scripts/release-notes.mjs --tag v0.2.1`.
3. **Tag and publish 0.2.1 normally.** Tag the passing `main` commit `v0.2.1`, let the workflow build and verify it, and publish the draft as a normal release (not a pre-release) so `/releases/latest` points at 0.2.1. Installed 0.2.0 then sees 0.2.1 as newer and updates; 0.1.0 users download 0.2.1 from the Get page. Update the Get page links and sizes.

If only a draft asset or `latest.json` is wrong and nothing was published, fix the problem and rerun the workflow after deleting the draft; never reuse a published tag.

## Release checklist

The maintainer does these steps after the milestone gate has passed. Nothing is committed straight to `main`: `main` is protected and its CI checks are required, so every change, including the version bump, lands through a pull request from a short release branch.

1. Confirm the milestone's acceptance gate is signed off and the checks on `main` pass.
2. Pick the version from the table above, or raise PATCH for a fix.
3. Create a short release branch from `main`. On it, run `node scripts/set-version.mjs X.Y.Z` (this updates package and lock files, Cargo files, README, `docs/install.md`, site home/get/help, `site/check-get.mjs`, issue templates and `e2e/about.e2e.ts`). In `CHANGELOG.md`, move the `Unreleased` entries under `## [X.Y.Z] - YYYY-MM-DD`, rewrite the intro above them so it is true on release day, leave a fresh `Unreleased` section and add the new version's link at the bottom. Run `node site/changelog.mjs` to rebuild the What's new page, feed and known problems, commit what it changes, and confirm `node site/changelog.mjs --check` passes. `node --test scripts/get-page.test.mjs` checks the Get page links.
4. Run the tests, the license checks, `node scripts/check-version.mjs --tag vX.Y.Z` and `node scripts/release-notes.mjs --tag vX.Y.Z` on that release branch commit; commit with a short subject such as `Release vX.Y.Z` and make sure every check passes on it. The changelog entry must not be empty.
5. Open a pull request from the release branch to `main`, let the required checks pass, and merge it. Wait for the checks on `main` to pass on the merged commit.
6. Create the annotated tag on that exact passing `main` commit and push it: `git tag -a vX.Y.Z -m "Ligpit vX.Y.Z"` then `git push origin vX.Y.Z`. Before the first tag that has an updater, the real public key and both signing secrets must be in place (see [the update key](#the-update-key-make-it-and-back-it-up)) and a **Run workflow** trial on that `main` commit must have passed. Do not tag until the `main` checks pass.
7. Let the release workflow build the macOS and Windows installers from the tag. It stops before building if the tag does not match the version fields, the public key is still the placeholder or invalid, the commit is not on `main`, a needed check has not succeeded, the changelog entry is missing or empty, the signing secrets are missing, or either update signature or the installed license files fail their checks.
8. Open the draft GitHub Release the workflow created. Its notes come from that version's `CHANGELOG.md` entry; make sure they are in plain words for users and mention anything they need to know about their Vault or settings and known issues. Confirm the draft has all seven files: the Mac dmg, the macOS updater archive and its `.sig`, the Windows per-user NSIS `-setup.exe` and its `.sig`, `latest.json` and `SHA256SUMS.txt` (the release notes are the release body). For a real release such as 0.2.0, leave **Set as a pre-release** unchecked and publish it. Keep **Set as the latest release** ticked. A pre-release is skipped by `/releases/latest`, so only tick it for a test build that should not reach the updater. If the text or files are wrong, fix the problem before publishing; a tag is never moved or reused. Publish the draft yourself when it is right.
   Before publishing, download the draft's files and try them:
   - Check the dmg and setup exe against `SHA256SUMS.txt`.
   - On a real Mac with System Integrity Protection on, copy Ligpit from the dmg to Applications and run `scripts/check-macos-app.sh /Applications/Ligpit.app`. The release run cannot prove this part, because GitHub's Macs have that protection off.
   - On a Mac and on a Windows PC, install, open Ligpit and file one made-up paper. If one of these could not be tried, say so in the release notes.
9. After publishing, update the Get Ligpit page: `site/public/get/index.html` stays `data-release="out"` after the first release; add the new dmg and setup file sizes as `<span class="size">N.N MB</span>` after each file name (sizes are not known until the build, so take old ones out with the version change), keep the version links current with `set-version.mjs`, and check `node --test scripts/get-page.test.mjs` and `node --test site/check-get.mjs` (this last one needs Playwright). Update any lines that still speak of an earlier release in this page, `docs/install.md`, `SECURITY.md`, `README.md`, the home page (`site/public/index.html`) and the Help page (`site/public/help/index.html`). Publish the site only after the GitHub Release is published, or its links lead nowhere; then click all three download links. Last, check that `https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json` shows the new version.
