# Contributing to Ligpit

Thanks for caring about Ligpit. It is a small, early project maintained by one person, and help is welcome.

## Ways to help right now

Issues, ideas and testing help are welcome now. Open an issue for a bug, a confusing experience or an idea you want discussed. If you are testing a build, tell us what you tried and what happened. To test from source, follow the [Build from source](README.md#build-from-source) steps in the README.

Please never attach real receipts, IDs, bills, bank statements or other personal documents to an issue, pull request or comment. Use made-up samples, or remove personal details from screenshots before posting.

Outside code cannot be merged yet because the project's contributor terms are still undecided. Please hold off on code pull requests for now; a clear issue or a testing report is the most useful thing you can send. This file will be updated with the agreed terms before outside code is accepted.

## What stays fixed

A few promises are not up for negotiation:

- **Offline:** Ligpit reads, files, searches, handles QR codes and runs reminders on your own computer, with no accounts, telemetry or external AI services. Checking for a new version is off until the person turns it on. When it is on, it asks GitHub about once a day; pressing Check now asks once whether it is on or off. It sends nothing about their papers.
- **Plain folders the user owns:** documents stay in ordinary folders that open in Finder or Explorer. `.ligpit` inside the Vault holds readable metadata, OCR text, amounts, reminders and safe QR code details; the app's search index is a rebuildable cache, never the only copy.
- **Permissive dependencies:** every dependency must be GPL-3.0-compatible and permissive (MIT, BSD, Apache-2.0, ISC or Zlib). SIL OFL-1.1 is allowed for bundled fonts only; MPL-2.0 is flagged, and GPL, AGPL or proprietary dependencies are not used. The one exception is Microsoft's WebView2 bootstrapper and loader in the Windows version, named in the [third-party notices](docs/licenses/THIRD_PARTY_NOTICES.md).
- **License:** Ligpit is licensed under GPL-3.0-or-later.

## Branches and commits

Branches use a short lowercase prefix and a hyphenated name: `feat/`, `fix/`, `docs/`, `design/` or `ci/` (for example `feat/m1-app-shell`). Work happens on a branch; the maintainer merges to `main`.

If a change is something a person using Ligpit would notice, add a line to `CHANGELOG.md` under Unreleased. Say what they can do now, not how it was built.

Keep commits readable for the people who read the history later:

- one logical change per commit;
- a plain imperative subject line up to about 72 characters, with no Conventional Commits prefix such as `feat:` or `fix:`;
- a body that explains why when it is not obvious.

These rules apply to the maintainer's work today and to code contributions once outside contributions open.
