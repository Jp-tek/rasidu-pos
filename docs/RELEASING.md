# Rasidu: releases and automatic updates

The code and the releases are in one public GitHub repository: `Jp-tek/rasidu-pos`.
A release is a GitHub Release with a tag `vX.Y.Z`. The workflow `.github/workflows/release.yml` builds the installer and attaches it to the release. The app on the shop PC finds the release, downloads it, checks it and installs it.

## Publish a release

1. Make sure that `main` passes CI (`.github/workflows/ci.yml`).
2. On GitHub, open Releases > "Draft a new release".
3. Create a new tag `vX.Y.Z` on `main`. Use a version that is higher than the version on the shop PC. Example: `v0.2.0`.
4. Write the release notes. Do not mark the release as a pre-release when the shop must get it.
5. Click "Publish release".

The workflow then runs on a Windows runner (about 15 minutes):

1. It builds `rasidu.exe` and `rasidu-mcp.exe` with `RASIDU_VERSION=X.Y.Z` (the tag without the "v").
2. It builds the NSIS installer with the same version.
3. It signs the installer with the secret `RASIDU_SIGNING_KEY`.
4. It checks the signature with the public key in the app. A different key stops the workflow.
5. It attaches three files to the release.

To run the workflow again for a release that exists: Actions > Release > "Run workflow", and type the tag. The upload replaces the files (`--clobber`).

A pre-release tag (for example `v0.3.0-beta.1`) also builds and attaches the files. The app does not install it: the GitHub "latest release" address skips pre-releases, and the app skips a tag with a pre-release part.

## The release files

| File | Content |
|---|---|
| `Rasidu-Setup-x64.exe` | The NSIS installer (per user, no admin rights). |
| `Rasidu-Setup-x64.exe.sha256` | `<64 lowercase hex>  Rasidu-Setup-x64.exe` and a newline (the `sha256sum` form). |
| `Rasidu-Setup-x64.exe.sig` | Base64 (standard alphabet, with padding) of the 64-byte ed25519 signature over the raw bytes of the installer, and a newline. Plain ed25519 (RFC 8032), not ed25519ph. |

The formats are in `crates/rasidu-update/src/keys.rs`.

## How the app updates

- 60 seconds after the start, and then every 6 hours, the app reads `https://api.github.com/repos/Jp-tek/rasidu-pos/releases/latest` (User-Agent `rasidu-pos-updater`, no token). Settings > About and updates > "Check for updates automatically" stops the automatic checks. "Check now" always checks.
- No connection, a timeout or the GitHub rate limit (HTTP 403 or 429) give a line in `<data dir>/updates/update.log` and the result text in the settings. The app shows no alarm.
- When the release version is higher than the app version, the app downloads the three files to `<data dir>/updates/`. It checks the size, the SHA-256 and the signature. A file that fails a check is deleted. Only the newest download stays.
- Then a bar at the top of the window shows "Update vX.Y.Z is ready." with "Install now" and "Later". "Install now" is disabled while a bill has lines or the payment dialog is open. "Later" hides the bar until the next start.
- If nobody clicks "Install now", the update installs when the app closes, if no bill is open.
- The install:
  1. The app checks the installer again.
  2. The app copies `rasidu.db` to `<data dir>/backups/rasidu-before-update-<version>-<time>.db` with the SQLite online backup. The copy includes the data in the `-wal` file. The app checks the copy (`PRAGMA quick_check`). The newest 5 of these backups stay. If the backup fails, the install does not start.
  3. The app starts `Rasidu-Setup-x64.exe /S /RELAUNCH` and stops.
  4. The installer waits until `rasidu.exe` stops (up to 2 minutes), replaces the program files, and starts the app again. It does not wait for `rasidu-mcp.exe`: it renames a running copy to `rasidu-mcp-old-N.exe` and deletes it at the next update.
- The data folder is not in the install folder. The installer does not change the database, the settings or the bills.
- If the app version did not change after an install (the install failed), the automatic check skips that version. "Check now" tries it again. The file `<data dir>/updates/attempt.json` keeps the version of the last install.

Data folder on Windows: `%APPDATA%\Rasidu\Rasidu\data\`.

## Roll back

The app installs only a higher version. To go back to old code, publish it as a new, higher version:

1. Make a branch from the good tag. Example: `git switch -c rollback v0.2.0`.
2. Merge or commit it to `main`, so that `main` has the good code.
3. Publish a release with a higher tag, for example `v0.3.1` when the bad version is `v0.3.0`.

A database that the bad version changed stays changed. If the database must go back, stop the app and copy a file from `<data dir>/backups/rasidu-before-update-*.db` to `rasidu.db` (keep a copy of the current file first). Data that was saved after that backup is not in it.

Do not delete a release to roll back. The app does not go to a lower version.

## The signing key

- Private key: `~/.config/rasidu-release/signing.key` on the release Mac (mode 600, never in the repository) and the GitHub Actions secret `RASIDU_SIGNING_KEY` (the same text).
- Public key: `RELEASE_PUBLIC_KEY` in `crates/rasidu-update/src/lib.rs`. The app has it at build time.

The signing tool is `tools/rasidu-sign`:

```sh
cargo run -p rasidu-sign -- keygen <new private key file>      # prints the public key
cargo run -p rasidu-sign -- pubkey <private key file | env:NAME>
cargo run -p rasidu-sign -- sign <private key file | env:NAME> dist/Rasidu-Setup-x64.exe
cargo run -p rasidu-sign -- verify <public key | embedded> dist/Rasidu-Setup-x64.exe
```

Set the secret (one time, or after a key change):

```sh
gh secret set RASIDU_SIGNING_KEY --repo Jp-tek/rasidu-pos < ~/.config/rasidu-release/signing.key
```

### Rotate the key

An app accepts only installers that the key in that app signed. Change the key in two releases:

1. Make a new key: `cargo run -p rasidu-sign -- keygen ~/.config/rasidu-release/signing-new.key`.
2. Put the new public key in `RELEASE_PUBLIC_KEY` and commit it.
3. Publish release A, still signed with the OLD key (do not change the secret yet). The shop PC installs it. Now the app has the new public key.
4. Check on the shop PC (Settings > About and updates) that the app has version A.
5. Replace the secret with the new key, and move the new key file to `signing.key`.
6. Publish release B. It is signed with the new key.

If the old private key is lost or stolen, step 3 is not possible. Then install release A on the shop PC by hand (download the installer and run it), then continue at step 5.

## Build and sign on the Mac

```sh
CARGO_TARGET_DIR=$PWD/target-win VERSION=0.2.0 RASIDU_VERSION=0.2.0 scripts/package-windows.sh x86_64-pc-windows-msvc
cargo run -p rasidu-sign -- sign ~/.config/rasidu-release/signing.key dist/Rasidu-Setup-x64.exe
cargo run -p rasidu-sign -- verify embedded dist/Rasidu-Setup-x64.exe
```

`VERSION` sets the installer version. `RASIDU_VERSION` sets the app version. Use the same value.
