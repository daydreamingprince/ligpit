# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Window permissions and backend commands to look at a folder before choosing it, check the Vault folder freshly on status, and undo a filing made since the app opened.
- An early app shell (Tauri 2, React, TypeScript and Vite) for macOS and Windows; it currently opens to a placeholder window. Automated checks build and test it on both; it has not been tried by hand on Windows.
- Bundled IBM Plex Sans and IBM Plex Mono fonts, loaded locally with their SIL OFL-1.1 license text.
- The full GPL-3.0-or-later license text in `LICENSE` and matching package metadata.
- A shell with no Tauri system permissions and a production content policy that blocks remote sources.
- Contribution, security and code of conduct policies.
- The first real screens: choosing a folder, adding files by dropping or picking them, the waiting pile and grid, the filing sentence, six drawers and the filing stamp. Search, opening a drawer, undo and PDF tools are not there yet.
- The approved v1 design: a written UI spec and a clickable preview in `docs/design/`. The app does not have all of it yet.
