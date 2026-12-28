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

<img src="docs/images/desk.gif" alt="Ligpit in use. Three files are dropped on an empty desk and read. The warranty card is described in one sentence, hedge trimmer is changed to hedge cutter, and the paper is filed: it is stamped and drops into the Warranties drawer. Then a search for warranty finds it." width="820">

*Every paper, shop and number in these pictures is made up.*

</div>

Ligpit is a free desktop app for macOS and Windows that files your receipts, bills, warranties, IDs and PDFs into ordinary folders you own, with no account. Your papers are never sent anywhere. Ligpit goes online only to look for a new version, and only if you allow it.

**Download version 0.4.0:** [Mac](https://github.com/daydreamingprince/ligpit/releases/download/v0.4.0/Ligpit_0.4.0_aarch64.dmg) · [Windows](https://github.com/daydreamingprince/ligpit/releases/download/v0.4.0/Ligpit_0.4.0_x64-setup.exe) · [SHA256SUMS.txt](https://github.com/daydreamingprince/ligpit/releases/download/v0.4.0/SHA256SUMS.txt)

If you have the first version, download this one by hand once, because the first version cannot update itself. Read [how to install it](docs/install.md) first. It is an early preview, and the builds are unsigned, so your computer warns you the first time you open it. The Mac version needs an Apple Silicon Mac with macOS 13 or later. I have not tried the Windows version by hand yet.

## See it

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-desk-dark.webp">
  <img src="docs/images/see-desk-light.webp" alt="The desk. Four papers wait on the left and a warranty card lies in the middle. Beside it, one sentence says what it is, who it is from, when it was bought, which drawer it goes in and when the cover ends, above the file name it will get and a File it button. Six wooden drawers run along the bottom." width="820">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-drawer-dark.webp">
  <img src="docs/images/see-drawer-light.webp" alt="The open Warranties drawer with nine papers. A dated list is on the left, the chosen warranty card is in the middle, and beside it a sentence says where it is filed and what date to remember, with its folder path and buttons to look closer, show the text or show it in Finder." width="820">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/see-search-dark.webp">
  <img src="docs/images/see-search-light.webp" alt="Search, with december 2026 typed. Under Dated Dec 2026, a groceries receipt and a water bill are listed, each with its drawer and date." width="820">
</picture>

## Where it stands

| Part | Today |
| --- | --- |
| Design | Approved. You can [try the preview](#see-the-design). |
| App | Importing, reading, amounts, reminders, QR codes, phone photos, PDF pages, filing, undo, search and in-app updates work. [See what's new](CHANGELOG.md). |
| macOS and Windows | Automated checks build and test the app on both. It has not been tried by hand on Windows. |
| Release | 0.4.0, an early preview. |

## What works

- Drop in a photo, scan or PDF. Ligpit suggests a name, a date and one of six drawers: Receipts, Warranties, Bills, IDs, Medical and Important. You check it and press Enter.
- Read the total and currency from a receipt, bill or warranty. The amount stays with the paper, and you can change it later.
- Set a reminder on a filed paper and see it in Coming Up. Notices are off until you turn them on.
- Keep QR code pictures in their own `QR Codes` folder and screen, with labels, warnings and Undo.
- Remove a paper on a Mac or Windows. It goes to the Trash or Recycle Bin, and Undo puts it back.
- Start Ligpit when you log in, and check for new versions in About. Both are off until you choose them.
- Search by file name, by the words on the page or by a date. A misspelled word finds the closest word in your papers.
- Send a photo from your phone over your own Wi-Fi. Scan the code Ligpit shows; there is nothing to install on the phone.
- Split, join, turn, reorder and leave out PDF pages. Ligpit saves a new file and never changes the original.
- See your spending by month, year, drawer or shop on the Money page, print it, or save it as a CSV file.
- Undo a filing, a move or a rename.

Your papers are never sent anywhere. Reading, filing, search, QR codes and reminders never use the internet. Snap with phone uses your own Wi-Fi, not the internet, and only while its window is open. Checking for new versions is off until you turn it on. Then Ligpit asks GitHub about once a day, and downloads a new version only when you say so. It sends nothing about your papers; GitHub sees your internet address, as with any website.

For search, Ligpit keeps the text it reads, with your notes and dates, amounts, reminders and safe QR code details, in a hidden `.ligpit` folder inside your folder, and a search index in its own app folder. If your folder syncs to a cloud service, the `.ligpit` folder syncs too.

## Planned

These are not built yet.

- Shrink, clean up, visually sign and black out PDFs.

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
- Test it on your computer, especially on Windows, and say what happened.

Outside code is not accepted yet; [CONTRIBUTING.md](CONTRIBUTING.md) explains why and what is welcome. Please never attach a real document to an issue. For security problems, follow [SECURITY.md](SECURITY.md). Everyone here is expected to follow the [code of conduct](CODE_OF_CONDUCT.md).

## The name

Ligpit (say "League Peat") is a Tagalog word for clearing things away and putting them back where they belong. It is what you do with the table after a meal, and what this app does with your papers.

## Who makes this

Kumusta! I'm one person in the Philippines, and *ligpit* is what we say when it's time to clear the table.

I decide what Ligpit does and how it looks. AI tools help me write the code. Nothing goes in until it builds and passes its tests on macOS and Windows.

There is no AI service inside the app. It reads your papers on your own computer and never sends them to me or anyone else.

Salamat for stopping by. 🇵🇭

## Support Ligpit

Ligpit is free, and it will stay free. If you would like to help me keep making it, you can [sponsor me on GitHub](https://github.com/sponsors/daydreamingprince), once or every month. It means more to me than I can say.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
