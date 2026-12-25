# Releasing

## Steps

1. Set the version in `Cargo.toml` (`[workspace.package]`) and in
   `crates/nd-app/resources/app.rc`. The scripts stop if they differ.
2. Replace "not released yet" in `CHANGELOG.md` with the date. That section becomes the release notes.
3. Commit, wait for CI, then tag the commit: `git tag v5.0.0` and `git push origin v5.0.0`.
4. The Release workflow tests, builds and leaves a **draft** on GitHub. Download its installer, run
   it on a computer that has the previous version, and update from inside the app if you can.
5. Publish the draft with *Set as the latest release* on. From then on installed copies offer it.

Never replace a file of a published release: its checksum is in `latest.yml`, and updates would fail.
Release a new version instead.

## On your computer

```powershell
pwsh scripts/package.ps1      # program, installer and zip, into dist/
pwsh scripts/manifest.ps1     # latest.yml and SHA256SUMS.txt
pwsh scripts/test-installer.ps1
```

The scripts need PowerShell 7 and what is needed to build the app. NSIS is downloaded into
`target/tools` and checked against its SHA-256. Built twice from one commit with the same Visual
Studio tools, the files are identical.

`test-installer.ps1` installs a stand-in with its own name and ids and removes it afterwards. It never
touches an installed Network Doctor and shows no window.

## What is in a release

| File | For |
|---|---|
| `Network-Doctor-Setup-x64.exe`, `-arm64.exe` | People, and updates |
| `Network-Doctor-Portable-x64.zip`, `-arm64.zip` | People who do not want to install |
| `latest.yml` | Updates on Windows, from version 4 and 5 |
| `latest-linux.yml`, `latest-mac.yml` | Version 4 on Linux and macOS, see below |
| `SHA256SUMS.txt` | People who check |

The names carry no version, so links to `releases/latest/download/...` keep working.

## How an update works

Both generations look at the latest release that is neither a draft nor a prerelease, take
`latest.yml` from it, choose the file with their processor in its name and compare the SHA-512.

| | Version 4 (electron-updater 6.8) | Version 5 (`nd-core/src/update.rs`) |
|---|---|---|
| Downloads to | `%LOCALAPPDATA%\network-doctor-updater\pending` | `%TEMP%\network-doctor-update` |
| Starts the installer with | `--updated --force-run` | nothing yet; the installer recognizes the folder |
| Then | quits | quits |

With `--updated` the installer asks nothing, waits up to ten seconds for the app to close, closes it
through the Restart Manager if it is still there, replaces it and starts it again.

Version 4 also asks for a `.blockmap` file to download only the differences. There is none; it notes
that in its log and downloads the whole file.

### From version 4

electron-builder registers an app under a GUID made from its app id. The new installer uses the same
one, so it finds the old folder, and Windows shows one entry in the list of apps.

- **Installed for one user:** the old uninstaller runs silently with `--updated --keep-shortcuts`,
  then the new files go into the same folder under the same program name. Pinned icons keep working.
- **Installed for all users:** the new version goes to the user's own folder. Then the installer
  explains why Windows will ask for permission, and removes the old one. If that is refused, both stay.
  A silent install without administrator rights leaves the old one alone.
- **Settings** stay in `%APPDATA%\network-doctor`. The app reads them on its first start and writes its
  own to `%APPDATA%\NetworkDoctor`.

To test this change with a real version 4 installer, pack any small program with electron-builder,
`appId: com.cyberkird.ndsetuptest` and `productName: ND Setup Test`, and pass the result to
`scripts/test-installer.ps1 -Version4 <installer>`.

### Linux and macOS

Version 4 looks there for `latest-linux.yml` and `latest-mac.yml` in every new release, and shows an
error if they are missing. `packaging/legacy` holds the ones from 4.2.1, which tell a 4.2.1 that it is
up to date. Their file names start with `../v4.2.1/`, so an older one downloads it from that release.

## Signing

The files are not signed. With a certificate, sign the program before `makensis` runs, the uninstaller
through `!uninstfinalize` in `installer.nsi`, and the installer before `manifest.ps1`, because signing
changes the checksum.
