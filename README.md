# Ligpit

Ligpit (say "leeg-PEET") is a free, offline desktop app for macOS and Windows. It turns messy receipts, bills, IDs and PDFs into searchable files in plain folders you own, and helps you keep track of expiry dates.

In Tagalog, *ligpit* means to clear away clutter and put everything back where it belongs. That is the whole idea: tidy up the pile so you can find what you need again.

## Status

Early development. There is no release yet.

## Build from source

You need Node.js 22+, Rust 1.94+, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system.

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

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
