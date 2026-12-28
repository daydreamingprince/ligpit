# Installing Ligpit

Ligpit is a free desktop app that puts your receipts, bills, IDs and PDFs into
ordinary folders you choose, and it has no account. Your papers are never sent anywhere. Ligpit goes online only to look
for a new version, and only if you allow it. Version
0.3.0 is an early preview.

Ligpit does not have a paid signing certificate yet. That means macOS and
Windows show a warning the first time you open it. This page tells you what
warning to expect, why it appears, and how to open Ligpit anyway after you
have checked the download.

Only download Ligpit from this project's Releases page:
<https://github.com/daydreamingprince/ligpit/releases>. Do not use a copy from
another site.

**If you already have the first version,** download this one by hand, once. The
first version cannot update itself. Quit Ligpit, then follow the steps below.
On a Mac, choose **Replace** when you drag Ligpit onto **Applications**. Your
papers folder stays where it is.

## Before you start

- **Mac:** an Apple Silicon Mac (M1 or later) running macOS 13 or later. The
  0.3.0 download does not run on Intel Macs. To see which you have, open the
  Apple menu, then **About This Mac**: an Apple Silicon Mac shows **Chip**.
- **Windows:** 64-bit Windows 10 or 11. **Windows is a preview and has not been
  tried by hand.** Automated checks build and test it on Windows, but nobody
  has yet clicked through the installer and warnings on a real Windows PC.
- **Windows WebView2:** Ligpit uses Microsoft Edge WebView2, which comes with
  Windows 11 and is often already present on updated Windows 10. If it is
  missing, the installer downloads it from Microsoft, so that one time it needs
  the internet. Your papers are never sent anywhere. Inside Ligpit, the only
  time it uses the internet is to check for a new version, and only when you
  allow it.
- **Reading on Windows:** Ligpit reads photos and scans with Windows' own text
  recognition, which needs a language that supports it to be installed. iPhone
  HEIC photos also need **HEIF Image Extensions** and **HEVC Video Extensions**
  from the Microsoft Store. Not yet confirmed on a real PC.
- **Files:** Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files. A PDF can
  be up to 128 MB. A picture can be up to 64 MB and 50 megapixels.
- **Your papers:** when Ligpit first opens, it asks you to choose a folder for
  your papers. Ligpit copies files into that folder, so the originals you drop
  in stay where they were.

## Download and check the file

Download the installer for your computer and `SHA256SUMS.txt` from the same
GitHub Release. The release has one file for each system:

- Mac: `Ligpit_0.3.0_aarch64.dmg`
- Windows: `Ligpit_0.3.0_x64-setup.exe`

Check the checksum before opening the file. Steps are in
[Check the download](#check-the-download-sha256sumstxt) below.

## Install on a Mac

1. Double-click `Ligpit_0.3.0_aarch64.dmg`. A window opens showing **Ligpit**
   and a link to the **Applications** folder.
2. Drag **Ligpit** onto the **Applications** link, then eject the Ligpit disk
   image.
3. Open **Applications** and double-click **Ligpit**.
4. macOS stops the first launch with a warning. Click **Done**, not **Move to
   Trash**.

Apple documents these warnings for apps that are not notarized or whose
developer Apple cannot verify:

- “Apple cannot check ‘Ligpit’ for malicious software.”
- A warning that the app developer cannot be verified.

**Why this happens:** Ligpit is signed only with an ad-hoc signature, which is
what a free, unregistered Mac build can use. It is not signed with a paid
Apple Developer ID certificate and has not been through Apple's notarization.
So macOS cannot confirm who made Ligpit or that it has not been changed.
Apple's support page warns that opening apps from unknown developers is a
common way a Mac gets infected. Only continue if you downloaded Ligpit from
the official Releases page above and its checksum matched.

To open it anyway:

1. Open **System Settings**.
2. Click **Privacy & Security** in the sidebar. Scroll down if you do not see
   it.
3. Scroll to **Security** and click **Open Anyway**. Apple says this button is
   available for about an hour after you try to open the app. If it is not
   there, double-click Ligpit again, then look again. Apple's Mac User Guide
   also lists a click on **Open** before **Open Anyway**; if you see that
   button, click it. We have not been able to confirm what it looks like.
4. The warning appears again. Click **Open**.
5. Enter your Mac login password, then click **OK**.

Ligpit opens, and macOS remembers your choice as an exception for Ligpit
alone. From then on you can open it by double-clicking it normally.

**Do not** turn off Gatekeeper, change your Mac's setting to allow apps from
anywhere, or run a command that disables macOS security for every app. The
**Open Anyway** button is a one-app exception and leaves your Mac's protection
on for everything else.

## Install on Windows (preview)

**Windows has not been tried by hand yet.** The steps below follow Microsoft's
documentation, but the exact dialogs may look different on your PC.

1. Double-click `Ligpit_0.3.0_x64-setup.exe`.
2. Windows may show a blue box saying **“Windows protected your PC”**. Click
   **More info**, then click **Run anyway**.
3. Follow the installer. It installs Ligpit for your user account only, not
   for every person who uses the PC. A per-user install normally does not ask
   for administrator permission.

Microsoft's pages name this warning and **Run anyway**, but not **More info**.
We have not been able to confirm that button on a real PC. On a work computer,
your company's rules may block Ligpit with no way to continue.

**Why this happens:** Ligpit has no paid Authenticode code-signing
certificate. Microsoft's documentation says an unsigned download has no
SmartScreen reputation, so SmartScreen shows the “Windows protected your PC”
warning and you must choose **Run anyway** before the app can run. Only do
this if you downloaded Ligpit from the official Releases page and the
checksum matched.

If a **User Account Control** question appears and names an unknown publisher,
continue only if you started the Ligpit installer yourself. If you did not,
click **No**.

Some Windows 11 PCs have **Smart App Control** turned on. Microsoft's support
page says Smart App Control blocks unsigned apps unless it is confident they
are safe, and there is no way to let one specific app through: the only switch
turns the protection off for the whole PC. If Smart App Control blocks Ligpit,
we do not have a workaround for you. **Do not turn off Smart App Control** to
install Ligpit. Wait for a future signed release instead.

**Do not** turn off SmartScreen, Smart App Control, Microsoft Defender, or
any other security protection for the whole computer to install Ligpit. The
**Run anyway** button applies only to that one download.

## Check the download (SHA256SUMS.txt)

`SHA256SUMS.txt` lists every download for the release. Each line has a long
64-character SHA-256 fingerprint, two spaces, and the file name. You only need
to check the line for the file you downloaded.

**On a Mac:** open **Terminal**, go to your Downloads folder, and run the
command for the Mac file:

```sh
cd ~/Downloads
shasum -a 256 Ligpit_0.3.0_aarch64.dmg
```

Compare the 64 characters it prints with the line in `SHA256SUMS.txt` that
ends in `Ligpit_0.3.0_aarch64.dmg`. They should be exactly the same.

**On Windows:** open **PowerShell**, go to your Downloads folder, and run the
command for the Windows file:

```powershell
cd $HOME\Downloads
Get-FileHash .\Ligpit_0.3.0_x64-setup.exe -Algorithm SHA256
```

Compare the **Hash** value it prints with the line in `SHA256SUMS.txt` that
ends in `Ligpit_0.3.0_x64-setup.exe`. Upper and lower case letters do not
matter.

If the fingerprint does not match, do not open the file. Delete it, download
it again from the official Releases page, and check again. If it still does
not match, please report it in an issue on the project page and do not attach
any real papers.

## Your papers stay in your folder

Ligpit does not have an account, cloud service, telemetry or ads. It reads
papers on your own computer. Reading, filing, search, QR codes and reminders
never use the internet. Snap with phone uses your own Wi-Fi, not the internet,
and only while its window is open. Checking for a new version is the only time
Ligpit itself uses the internet, and only when you allow it.

A check asks GitHub for one fixed file. The request says it comes from Ligpit.
It does not say which version or which computer you have, carries no ID and no
cookie, and nothing about your papers. GitHub sees your internet address, as
with any website. If you press **Update**, Ligpit downloads the new version from
GitHub the same way.

When you choose a folder, your filed papers live there as ordinary files that
you can open with or without Ligpit. Ligpit also keeps a hidden `.ligpit`
folder inside your chosen folder with the words read from your papers, your
notes and dates, amounts, reminders and safe QR code details.
**Keep `.ligpit` with your papers when you copy or back up the folder.** Deleting
it does not delete your papers, but your notes, dates, amounts, reminders, QR
code details and turned pages are lost. Ligpit can read the papers again, but it
cannot bring those back. Removing Ligpit does not remove your papers folder.

## Remove Ligpit

Your papers stay in the folder you chose when you remove the app.

**Mac:**

If you turned on **Start when I log in**, open Ligpit, open **Coming Up**, press **When to tell you**, and turn it off before you delete Ligpit. That removes the login entry. Then:

1. Quit Ligpit (press **Command-Q** while it is open).
2. Open **Finder**, then **Applications**.
3. Drag **Ligpit** to the Trash and empty the Trash.

Ligpit also keeps its settings and a search list, which holds the words read
from your papers and safe QR code details, in
`~/Library/Application Support/app.ligpit.desktop`. Delete that folder too if
you want those removed. The part of macOS that draws the
window may also leave folders named `app.ligpit.desktop` in `~/Library/Caches`
and `~/Library/WebKit`; delete them if they are there. (Not yet confirmed on a
real install.) Your papers folder is not touched.

**Windows:**

1. Quit Ligpit.
2. Open **Settings** > **Apps** > **Installed apps** (Windows 11) or
   **Apps & features** (Windows 10).
3. Find **Ligpit**, choose **Uninstall**, and follow the uninstaller.

Ligpit also keeps its settings and a search list, which holds the words read
from your papers and safe QR code details, in `%APPDATA%\app.ligpit.desktop`.
Delete that folder too if you want those removed. The part of Windows that draws the window may also leave
a folder at `%LOCALAPPDATA%\app.ligpit.desktop`; delete it if it is there. (Not
yet confirmed on a real install.) Your papers folder is not touched.

## Where this comes from

Wording and steps checked on 2026-12-23 from the makers' own pages:

- Apple Support, “Mac computers with Apple silicon”:
  <https://support.apple.com/en-us/116943>
- Apple Support, “Safely open apps on your Mac”:
  <https://support.apple.com/en-us/102445>
- Apple Mac User Guide, “Open a Mac app from an unknown developer”:
  <https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unidentified-developer-mh40616/mac>
- Microsoft Learn, “SmartScreen reputation for Windows app developers”:
  <https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation>
- Microsoft Learn, “Code signing options for Windows app developers”:
  <https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options>
- Microsoft Learn, “Distribute your app and the WebView2 Runtime”:
  <https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution>
- Microsoft Support, “Smart App Control Frequently Asked Questions”:
  <https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions>
