# Releasing Ligpit

Ligpit is an early preview. This page sets the rules for cutting releases and explains what the release workflow does.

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

- Annotated tags only: `git tag -a v0.1.0 -m "Ligpit v0.1.0"`.
- Tag the exact `main` commit that passed every check: CI, license checks, the version check and the milestone's acceptance gate.
- Published tags are never moved, deleted or reused. A bad release gets fixed and shipped as a new PATCH version with a new tag.
- The maintainer cuts releases; task branches never tag or push to `main`.

## One version everywhere

The version must match in all of these:

- `package.json`
- `package-lock.json`
- `src-tauri/Cargo.toml`
- `src-tauri/Cargo.lock`
- `src-tauri/tauri.conf.json`
- `CHANGELOG.md`
- the git tag (`vMAJOR.MINOR.PATCH`)

`scripts/check-version.mjs` fails when the app version fields disagree with each other, with a tag passed as `--tag vX.Y.Z`, or when that version is missing from `CHANGELOG.md`. The release workflow runs it before building.

## What the release workflow does

`.github/workflows/release.yml` runs when a tag beginning with `v` is pushed, such as `v0.1.0`, and can also be started by hand with **Run workflow** (`workflow_dispatch`) for a trial.

On a tag, the first job stops the release before anything is built when:

- `node scripts/check-version.mjs --tag <tag>` finds that the tag does not match every version field, or the changelog has no heading for it;
- the tag commit is not on `main`;
- the newest run of `version`, `macos`, `windows`, `cargo-deny`, `cargo-deny-advisories` or `notices` on the tagged commit failed, is still running or is missing (`scripts/release-checks.mjs`);
- `node scripts/release-notes.mjs --tag <tag>` finds no entry for that version in `CHANGELOG.md`, or the entry is empty.

The release notes are rendered from that version's changelog entry through `scripts/changelog.mjs`. After the checks pass, the workflow builds the macOS Apple Silicon `.dmg`, its `.app.tar.gz` updater archive and the Windows per-user NSIS `-setup.exe`, which is also the Windows updater file, with their `.sig` files, and runs the same packaged checks as CI: the app copied out of the dmg must pass `scripts/check-macos-app.sh`, the app inside the macOS updater archive must also pass `scripts/check-macos-app.sh`, and the silently installed Windows package must pass its packaged PDF check and fail as expected without its bundled PDFium. A prepare job writes and verifies `latest.json` with `scripts/latest-json.mjs` (version, date, notes, fixed GitHub release address and signature for `darwin-aarch64` and `windows-x86_64`) and then writes and verifies `SHA256SUMS.txt` with `scripts/sha256sums.mjs`. The publishing job verifies both again before creating the draft.

In-app updates need two GitHub Actions secrets, given only to the macOS and Windows build steps: `TAURI_SIGNING_PRIVATE_KEY` (the throw-away or release Tauri signing private key) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. The public key sits in one place, `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, and is still the placeholder `LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET` in the repository: the release workflow refuses to build a tagged release until the owner replaces it with the real base64 minisign public key. Without the secrets or the real public key a tagged release stops with a clear message before building. Ordinary CI and local builds do not need either secret. Never commit a private key or paste one into an issue or pull request.

A run started by hand is a trial: it runs the version check, builds both systems (so it also needs the signing secrets and the real public key), runs the packaged checks and uploads the files as workflow artifacts only. It never creates a tag or a release. For a local manual updater trial without a release, build two trial `.app` bundles with the trial feature and config (`npm run tauri build -- --bundles app --features update-trial --config src-tauri/tauri.trial.conf.json`), make a throw-away key with `node node_modules/@tauri-apps/cli/tauri.js signer generate`, and run `scripts/try-update.sh older.app newer.app throwaway.key password`; the script builds nothing and keeps everything inside a temporary folder with its own HOME, TMPDIR and `app.ligpit.desktop.trial` identifier. Add `--checking-on` to start the trial with checking switched on so the slip comes by itself.

On a Mac running macOS 27, release builds with Rust 1.94.0 fail with `can't find crate for phf_macros` (the stripped helper library is not loadable there); local trial builds use the newer installed Rust.

The publishing job creates a **draft** GitHub Release with the dmg, the macOS update archive, the Windows installer (which is also the Windows updater file), their signatures, `latest.json`, `SHA256SUMS.txt` and the generated release notes. A person reviews the draft and publishes it; the workflow never publishes a release itself. It stops if a release or draft for the tag already exists, so delete an unpublished draft before running it again. The release builds use `--locked`.

The workflow uses narrow permissions: read-only by default, the first job may also read check results, and only the publishing job can write to release contents. Signing secrets are scoped to the two build steps only and are never printed or written into an artifact or available to pull requests. It pins every action to a full commit hash. Untrusted values such as the tag name are passed through environment variables and quoted, never pasted into shell commands.

## Release checklist

The maintainer does these steps after the milestone gate has passed. Nothing is committed straight to `main`: `main` is protected and its CI checks are required, so every change, including the version bump, lands through a pull request from a short release branch.

1. Confirm the milestone's acceptance gate is signed off and the checks on `main` pass.
2. Pick the version from the table above, or raise PATCH for a fix.
3. Create a short release branch from `main`. On it, set the version in `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` and `src-tauri/tauri.conf.json`. Change the version in the download links and file names in `site/public/get/index.html`, `README.md` and `docs/install.md`, and the version lines on the home and Help pages (`node --test scripts/get-page.test.mjs` checks the Get page). Move the `Unreleased` entries in `CHANGELOG.md` under the new version with today's date, rewrite the intro above them, and leave a fresh `Unreleased` section. The intro moves with the entries and heads the download page, What's new and the website, so it must be true on release day; `scripts/release-notes.mjs` stops the release while it still says there is nothing to download. Add the new version's link at the bottom of `CHANGELOG.md`. Then run `node site/changelog.mjs`, which rebuilds the website's What's new page, feed and known problems from `CHANGELOG.md`, commit what it changes, and confirm `node site/changelog.mjs --check` passes.
4. Run the tests, the license checks, `node scripts/check-version.mjs --tag vX.Y.Z` and `node scripts/release-notes.mjs --tag vX.Y.Z` on that release branch commit; commit with a short subject such as `Release vX.Y.Z` and make sure every check passes on it. The changelog entry must not be empty.
5. Open a pull request from the release branch to `main`, let the required checks pass, and merge it. Wait for the checks on `main` to pass on the merged commit.
6. Create the annotated tag on that exact passing `main` commit and push it: `git tag -a vX.Y.Z -m "Ligpit vX.Y.Z"` then `git push origin vX.Y.Z`. Do not tag until the `main` checks pass.
7. Let the release workflow build the macOS and Windows installers from the tag. It stops before building if the tag does not match the version fields, the commit is not on `main`, a needed check has not succeeded, or the changelog entry is missing or empty.
8. Open the draft GitHub Release the workflow created. Its notes come from that version's `CHANGELOG.md` entry; make sure they are in plain words for users and mention anything they need to know about their Vault or settings and known issues. Confirm the draft has the Mac dmg, the macOS update archive and its signature, the Windows per-user NSIS `-setup.exe` and its signature, `latest.json`, `SHA256SUMS.txt` and the release notes. Tick the pre-release box for 0.x releases and Windows preview builds. If the text or files are wrong, fix the problem before publishing; a tag is never moved or reused. Publish the draft yourself when it is right.
   Before publishing, download the draft's files and try the installers:
   - Check both installers against `SHA256SUMS.txt` and check that `latest.json` names the new version and the same update files.
   - On a real Mac with System Integrity Protection on, copy Ligpit from the dmg to Applications and run `scripts/check-macos-app.sh /Applications/Ligpit.app`. The release run cannot prove this part, because GitHub's Macs have that protection off.
   - On a Mac and on a Windows PC, install, open Ligpit and file one made-up paper. If one of these could not be tried, say so in the release notes.
9. After publishing, update the Get Ligpit page: in `site/public/get/index.html` keep `data-release="out"` once a release is out (change `"soon"` to `"out"` only for the first release), put the new version in the download links and file names, and fill in the file sizes. Run `node --test scripts/get-page.test.mjs` and `node --test site/check-get.mjs`, publish the site, then click the download links. Update the version and release lines in `README.md`, `docs/install.md`, `SECURITY.md`, the home page (`site/public/index.html`) and the Help page (`site/public/help/index.html`), and correct any lines that still speak of built features as planned or coming. In `README.md`, also link `docs/install.md` next to the download link and keep what works out of "Planned".
