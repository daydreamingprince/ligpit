# Releasing Ligpit

Ligpit is in early development: the app shell exists, but there is no release yet. This page sets the rules for cutting releases.

## Version numbers

Ligpit uses [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html). Tag releases `vMAJOR.MINOR.PATCH`, such as `v0.2.0`; the version fields in app files hold the bare version, `0.2.0`.

A change is breaking when existing user data may stop working: the Vault folder layout (`Vault/<Shelf>/<Year>/` and `Vault/Inbox`), the `.ligpit` metadata or OCR text, or settings that an older or newer version can no longer read. Internal code and command names do not break users by themselves; their files and settings do.

During 0.x, Ligpit is a preview. SemVer allows breaking changes in a MINOR release while the version starts with 0, but we still call them out plainly in the changelog. PATCH releases fix bugs and must not break existing data. From 1.0.0 on, a breaking change needs a new MAJOR version.

## Milestones and test builds

| Version | When it is cut |
| --- | --- |
| `v0.1.0` | After acceptance gate T11 (milestone M1, filing and search) |
| `v0.2.0` | After acceptance gate T23 (milestone M2, amounts with currency and QR codes) |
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

T2 adds the version check script (`scripts/check-version.mjs`), which fails when the app version fields disagree with each other or with a tag. The release checklist below also checks the changelog.

## Release checklist

The maintainer does these steps after the milestone gate has passed. Nothing is committed straight to `main`: `main` is protected and CI checks will become required, so every change, including the version bump, lands through a pull request from a short release branch.

1. Confirm the milestone's acceptance gate is signed off and the checks on `main` pass.
2. Pick the version from the table above, or raise PATCH for a fix.
3. Create a short release branch from `main`. On it, set the version in `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` and `src-tauri/tauri.conf.json`. Move the `Unreleased` entries in `CHANGELOG.md` under the new version with today's date and leave a fresh `Unreleased` section.
4. Run the tests, the license checks and `node scripts/check-version.mjs` on that release branch commit; commit with a short subject such as `Release vX.Y.Z` and make sure every check passes on it.
5. Open a pull request from the release branch to `main`, let the required checks pass, and merge it. Wait for the checks on `main` to pass on the merged commit.
6. Create the annotated tag on that exact passing `main` commit and push it: `git tag -a vX.Y.Z -m "Ligpit vX.Y.Z"` then `git push origin vX.Y.Z`. Do not tag until the `main` checks pass.
7. Let the release workflow (T34 adds it) build the macOS and Windows installers and `SHA256SUMS.txt` from the tag. Confirm all of them are attached to the GitHub Release.
8. Write the GitHub Release notes for users, not a raw commit list: what changed, anything they need to know about their Vault or settings, how to install, and known issues. Confirm the installers and `SHA256SUMS.txt` are listed. Mark every 0.x release and every Windows build as a preview.
