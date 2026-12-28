# Security policy

This policy says which versions get security fixes and what to report.

## Supported versions

Only the latest release receives security fixes, including during the 0.x preview period. Older releases are not supported.

| Version | Supported |
| --- | --- |
| Latest release | Yes |
| Older releases | No |

## Reporting a vulnerability

Please report security problems privately through GitHub's private vulnerability reporting form:

https://github.com/daydreamingprince/ligpit/security/advisories/new

You can also find it under the repository's **Security** tab, under **Report a vulnerability**. Please do not open a public issue for a security problem. Include the version or commit, your operating system, what happened and how to reproduce it. Use synthetic files, and never attach real receipts, IDs, bills, bank statements or other personal documents.

## What is in scope

Ligpit is a desktop app for people's personal documents. Your papers are never sent anywhere. Reading, filing, search, QR codes and reminders never use the internet. Snap with phone uses your own Wi-Fi, not the internet, and only while its window is open. Checking for new versions is off until you turn it on. Then Ligpit asks GitHub about once a day, and downloads a new version only when you say so. It sends nothing about your papers; GitHub sees your internet address, as with any website.

A check is a request for one fixed file, `latest.json`, from this repository's latest release. It names the app (`Ligpit`) and sends no version, system, ID or cookie. A download you asked for is made the same way.

These areas are in scope:

- **Blacking out PDFs** (planned, not built yet): a blacked-out copy that still leaks hidden content through extracted text, metadata, annotations, old revisions, hidden streams, backups, `.ligpit` files or the search list.
- **Sending photos from your phone**: a pairing or token bypass, secret leakage in URLs, logs or requests, missing upload limits, binding to an address other than the chosen LAN address, or a session that stays open after the dialog closes.
- **File handling:** path traversal, unsafe filenames, overwriting an existing file, writing outside the Vault, following links unexpectedly, or deleting a source before the destination is safe.
- **Local data:** reading or writing another document's details, read text or search list entries, or sending document data over the network.
- **In-app updates:** an update request or download made before the person allows checks or presses Check now; a page passing an update address, version or file; any address other than the fixed GitHub release address and its GitHub redirects; identifying headers or telemetry in update requests; a package accepted with a wrong signature, for an equal or older version, or after a redirect to http or another site; update notes becoming working links, markup or script; a release key or signing secret leaking into an artifact, log or pull request; or a macOS bundle replacement that skips the Applications/writable/translocation checks or loses the hardened-runtime signature.
- **Dependencies and release artifacts:** a shipped dependency or installer that does not match what the repository says it is.

Out of scope:

- Problems that need an attacker who already has access to the unlocked computer, your user account or your Vault files; file permissions are the operating system's job.
- The documented warnings for unsigned builds (Gatekeeper, SmartScreen, ad-hoc signing) and the absence of code signing or notarization, which are expected for now.
- The plain-HTTP design of sending photos over a local network by itself; a concrete bypass or leak is in scope.
- OCR mistakes, missing features, and crashes without a security impact.
- Vulnerabilities in GitHub, the operating system or other third-party services outside the app.

## What to expect

Ligpit has one maintainer working on it in spare time. I read every report and will try to acknowledge it within about a week, but I cannot promise a fixed turnaround, fix date or disclosure date. I will tell you what I can when I can and let you know when a fix is released. Please keep the report private until a fix is out; I will credit you in the release notes if you want credit.
