# Windows testing

This document gives three ways to test the Windows version from a Mac:

1. **Wine** on the Mac. This is a fast smoke test. It is not proof that the app works on Windows.
2. **A local Windows 11 ARM VM in UTM.** This is the real test on this Mac.
3. **GitHub Actions** on `windows-latest`. This is the hosted test.

## 1. Wine smoke test (fast, not proof)

Wine Staging from the Gcenx tap is installed on this Mac. The WineHQ casks in Homebrew core are disabled.

> **Caution:** Gatekeeper blocks the unsigned Wine app, and `wine` hangs. Remove the quarantine attribute one time after the install.

```sh
brew install --cask gcenx/wine/wine@staging                        # one time only
xattr -dr com.apple.quarantine "/Applications/Wine Staging.app"    # one time only
scripts/run-windows.sh                        # build x64 exe and start it under Wine
scripts/test-windows.sh                       # run the Rust tests as Windows exes under Wine
scripts/test-windows.sh --no-run              # only cross-compile the Windows tests
```

The scripts use the Wine prefix `~/.wine-rasidu`. They do not change `~/.wine`.
The scripts set `SLINT_BACKEND=winit-software`.

Wine does not test these items:

- Real Windows printer drivers and the print spooler.
- Windows Credential Manager (the `keyring` crate).
- Windows Defender SmartScreen and installer behaviour.
- Font rendering and DPI scaling on real Windows.

## 2. Local VM in UTM (real Windows)

UTM is installed in `/Applications/UTM.app`. The Windows image is not downloaded. You must get it and choose the licence.

> **Caution:** The Windows 11 ARM image is approximately 5 GB to 6 GB. The VM needs approximately 64 GB of disk. Make sure that you have the disk space before you start.

### 2.1 Get Windows 11 ARM

Use one of these two methods:

- **CrystalFetch** (free, Mac App Store, by the UTM team):
  1. Install CrystalFetch from the Mac App Store.
  2. Open CrystalFetch.
  3. Select "Windows 11", "Apple Silicon" (ARM64), and your language.
  4. Click "Download". CrystalFetch makes an ISO file.
- **Microsoft download page:**
  1. Open <https://www.microsoft.com/software-download/windows11arm64>.
  2. Download the Windows 11 ARM64 ISO.

Windows runs without activation for testing, with a watermark and some locked settings. Buy a licence if you use the VM for more than tests.

### 2.2 Make the VM

1. Open UTM.
2. Click "Create a New Virtual Machine".
3. Select "Virtualize". Do not select "Emulate".
4. Select "Windows".
5. Select "Install Windows 10 or higher".
6. Select "Install drivers and SPICE tools".
7. Click "Browse" and select the ISO file.
8. Set memory to 8192 MB.
9. Set CPU cores to 4.
10. Set the disk size to 64 GB.
11. On the "Shared Directory" page, select the `dist/` folder of this repository.
12. Name the VM `Rasidu-Win11`.
13. Click "Save".
14. Start the VM.
15. Press a key when the VM shows "Press any key to boot from CD or DVD".
16. Complete the Windows setup.

If the setup asks for a network and a Microsoft account, do this:

1. Press Shift+F10 to open a command prompt.
2. Type `OOBE\BYPASSNRO` and press Enter.
3. After the restart, select "I don't have internet".

After the first start of Windows, install the SPICE guest tools:

1. Open the UTM guest tools drive (`D:` or `E:`) in File Explorer.
2. Run `spice-guest-tools` or `utm-guest-tools`.
3. Restart Windows.

### 2.3 Share the `dist/` folder

The UTM shared folder uses WebDAV (SPICE).

1. In Windows, open File Explorer.
2. Go to "This PC". The shared folder shows as a network drive (often `Z:`).
3. If the drive is not there, run `spice-webdavd` from the guest tools again.

Another method: copy the exe files into the VM with drag-and-drop.

### 2.4 Build the exe files on the Mac

```sh
scripts/build-windows.sh x86_64-pc-windows-msvc    # dist/rasidu-x86_64-pc-windows-msvc.exe
scripts/build-windows.sh aarch64-pc-windows-msvc   # dist/rasidu-aarch64-pc-windows-msvc.exe
scripts/package-windows.sh                         # dist/Rasidu-Setup-x64.exe
```

### 2.5 Which exe to run

- `rasidu-aarch64-pc-windows-msvc.exe` runs natively on Windows 11 ARM. Test it first in the VM.
- `rasidu-x86_64-pc-windows-msvc.exe` runs in Windows-on-ARM x64 emulation. Most shop PCs use this build. Test it too.
- `Rasidu-Setup-x64.exe` is the installer for x64 shop PCs. It also runs under emulation in the VM.

> **Caution:** Windows SmartScreen can block an unsigned exe. Click "More info" and then "Run anyway". Code signing is not set up yet.

### 2.6 Manual smoke checklist

Do these steps in order for each exe. Write down the result of each step.

1. **Install.** Run `Rasidu-Setup-x64.exe`. Make sure that it does not ask for admin rights.
2. **Shortcuts.** Make sure that the Start menu and the desktop have a "Rasidu POS" shortcut.
3. **Start.** Start the app from the shortcut. Make sure that the window opens in less than 5 seconds.
4. **Onboarding.** Complete the onboarding: shop name, owner account, PIN.
5. **Product.** Add one product with a price and a stock quantity.
6. **Sale.** Make a sale of that product. Pay with cash.
7. **Stock.** Make sure that the stock quantity decreases.
8. **Receipt.** Print the receipt to the test printer (see below).
9. **Close.** Close the app with the window close button.
10. **Reopen.** Start the app again. Make sure that the shop, the product, and the sale are still there.
11. **Uninstall.** Uninstall from "Settings > Apps". Make sure that the shortcuts are gone.
12. **Data kept.** Install again. Make sure that the old data is still there.

Test printer: use "Microsoft Print to PDF". This printer is part of Windows. It writes the receipt to a PDF file.
For a raw ESC/POS test, add a "Generic / Text Only" printer on port `FILE:`.

## 3. Hosted tests (GitHub Actions)

The workflows are `.github/workflows/ci.yml` and `.github/workflows/release.yml`.

> **Note:** The workflows start to run only after you push the repository to GitHub. The repository is local only now.

- `ci.yml` runs format check, clippy, tests and a release build on Windows, macOS and Linux. It runs on each push and pull request.
- `release.yml` runs when you push a tag such as `v0.1.0`. It builds the binaries and the Windows installers and makes a draft GitHub release.
