<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/design/logo2/header/readme-header-dark.png">
  <img src="docs/design/logo2/header/readme-header-light.png" alt="Ligpit" width="420">
</picture>
</h1>

**Put your papers away.**

[![Build status](https://img.shields.io/github/actions/workflow/status/daydreamingprince/ligpit/ci.yml?branch=main&label=build&labelColor=2A251F)](https://github.com/daydreamingprince/ligpit/actions/workflows/ci.yml) [![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-3B6B54?labelColor=2A251F)](LICENSE) ![For macOS and Windows](https://img.shields.io/badge/for-macOS_and_Windows-2F5D73?labelColor=2A251F) ![Works offline](https://img.shields.io/badge/works-offline-8E6038?labelColor=2A251F) [![Sponsor](https://img.shields.io/badge/%E2%99%A5-sponsor-A8324A?labelColor=2A251F)](https://github.com/sponsors/daydreamingprince)

[See the design](#see-the-design) · [What's planned](#planned) · [What's new](CHANGELOG.md) · [How to help](#how-to-help) · [Support](#support-ligpit)

<img src="docs/images/desk.gif" alt="Ligpit in use. A warranty card is read and described in one sentence. One word is changed from hedge trimmer to hedge cutter, Enter is pressed, the paper is stamped and drops into a wooden drawer. A receipt and a water bill follow quickly, and the screen reads &quot;Your desk is clear.&quot;" width="820">

*Ligpit as it is in the source today, with made-up papers.*

</div>

Ligpit will be a free, offline desktop app for macOS and Windows that files your receipts, bills, IDs and PDFs into ordinary folders you own, with no account.

**There is nothing to download yet.** Ligpit is in early development and has no release.

## The name

Ligpit (say "leeg-PEET") is a Tagalog word for clearing things away and putting them back where they belong. It is what you do with the table after a meal, and what this app is meant to do with your papers.

## See it

The app as it is in the source today. Every paper, shop and number in these pictures is made up.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-desk-dark.webp">
  <img src="docs/images/see-desk-light.webp" alt="The desk. Four papers wait on the left, a warranty card lies in the middle, and beside it one sentence says what it is, who it is from, when it was bought and which drawer it goes in. Six wooden drawers run along the bottom." width="820">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-drawer-dark.webp">
  <img src="docs/images/see-drawer-light.webp" alt="The open Warranties drawer. A list of filed papers is on the left, the chosen warranty card is in the middle, and a menu of the six drawers is open over its sentence to move it." width="820">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-search-dark.webp">
  <img src="docs/images/see-search-light.webp" alt="Search, with the word receipt typed. Three filed receipts are listed, each with its drawer, year and date." width="820">
</picture>

## Where it stands

| Part | Today |
| --- | --- |
| Design | Approved. You can [try the preview](#see-the-design). |
| App | Importing, text reading, naming, filing, undo and search work when built from source. [See what's new](CHANGELOG.md). |
| macOS and Windows | Automated checks build and test the app on both. It has not been tried by hand on Windows. |
| Release | None yet. There is nothing to download. |

## Planned

There is nothing to download yet. Filing and search already work in the source; much of the rest of this list is still to be built.

- Drop in a photo, scan or PDF. Ligpit suggests a name, a date and one of six drawers: Receipts, Warranties, Bills, IDs, Medical and Important. You check it and press Enter.
- Search by file name or by the words on the page.
- Reminders for things that expire or need paying.
- Send a photo from your phone over your home Wi-Fi.
- Shrink, merge, clean up, visually sign and black out PDFs.
- Undo a filing, a move or a rename.
- Find and sort QR codes of every kind (payment, Wi-Fi, link, contact, ticket or pass, event, sign-in code and other), read offline, with the original ready to scan.
- Read amounts and currency from receipts, bills and payslips, and see spending by month, shop and drawer on a Money page.

For search, Ligpit keeps the text it reads, with your notes and dates, in a hidden `.ligpit` folder inside your folder, and a search index in its own app folder. If your folder syncs to a cloud service, the `.ligpit` folder syncs too.

The details are in the [UI spec](docs/design/v1-ui-spec.md), the [architecture](docs/plans/v1-architecture.md) and the [task list](docs/plans/v1-tasks.md).

## See the design

The [design preview](docs/design/preview/) is a set of web pages that run without the internet. Download this repository (the green **Code** button, then **Download ZIP**), unzip it, and open `docs/design/preview/index.html` in your browser. Start with the clickable app, `app.html`. Its papers are invented, and nothing you do there touches your files.

## Build from source

For developers. You need Node.js 22+, Rust 1.94+, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system.

```sh
npm ci
npm run tauri dev
```

Build a desktop bundle:

```sh
npm run tauri build
```

Run the checks:

```sh
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

## How to help

- Try the design preview and say where it confused you.
- Suggest an idea or report a problem in an issue.
- Offer to test on your computer once there is something to test.

Outside code is not accepted yet; [CONTRIBUTING.md](CONTRIBUTING.md) explains why and what is welcome. Please never attach a real document to an issue. For security problems, follow [SECURITY.md](SECURITY.md). Everyone here is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).

## Who makes this

Kumusta! I'm one person in the Philippines, and *ligpit* is what we say when it's time to clear the table.

I decide what Ligpit does and how it looks. AI tools help me write the code. Nothing goes in until it builds and passes its tests on macOS and Windows.

There is no AI service inside the app. It reads your papers on your own computer and never sends them to me or anyone else.

Salamat for stopping by. 🇵🇭

## Support Ligpit

Ligpit is free, and it will stay free. If you would like to help me keep making it, you can [sponsor me on GitHub](https://github.com/sponsors/daydreamingprince), once or every month. It means more to me than I can say.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
