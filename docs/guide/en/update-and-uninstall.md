<!-- source: docs/guide/update-and-uninstall.md sha256:481cbdd13e07 -->

[日本語](../update-and-uninstall.md) | English

# Update and uninstall

This page explains how to update OpenUT, go back to a previous version, uninstall OpenUT, handle messages shown during uninstallation, and find where settings and data are stored.

---

## How to update

When a new version is released, `New version available` appears at the top of the OpenUT main window (when `Check for new versions` in `About` under settings is turned on).

> **Note**
> **Updating from inside the app is still unverified.** The steps below follow the design, but haven't been verified on a real PC. If it doesn't work, use "Update manually" instead.

### Update from inside the app (still unverified)

1. If SteamVR is running, close it.
   - If pairing, setup, or turning off trackers is in progress, wait until it finishes.
2. Select `New version available` at the top of the main window (or select the gear icon (settings) -> `About`).
3. Select `Update and restart` on the `New version` row.
4. After the download and check (`Preparing`) finish, `Restarting` appears. OpenUT closes, the installer overwrites the same folder, and the new version starts automatically.
   - To stop the download partway through, select `Stop`.
5. Make sure `Updated to OpenUT <version>` appears in the new version's main window.

> Because the installer overwrites the same folder, your Start menu entries and taskbar pins continue to work.

### Update manually

1. Open the gear icon (settings) -> `About` in OpenUT, then select `Open download page` on the `New version` row (or open the GitHub Releases page shown in the notice).
2. Download `OpenUT-<version>-windows-x64-setup.exe` for the new version from that page.
3. Exit OpenUT and close SteamVR.
4. Open the downloaded installer, then select `Install` -> `Finish` to overwrite the same folder.

---

## Go back to a previous version

If a problem occurs after updating, you can go back to a previous version.

1. Exit OpenUT and close SteamVR.
2. Download `OpenUT-<previous-version>-windows-x64-setup.exe` for the previous version from the GitHub Releases page.
3. Open the downloaded installer, then select `Install` -> `Finish` to overwrite the same folder.

> Even after going back to a previous version, a notice for the newer version still appears if `Check for new versions` is turned on. As long as you don't select `Update and restart`, you can keep using the previous version.

---

## Uninstall (when you stop using OpenUT)

To remove OpenUT, uninstall it from Windows "Installed apps".

1. Exit OpenUT and close SteamVR.
2. Open Windows `Settings` -> `Apps` -> `Installed apps`.
3. Find `OpenUT` in the list, select `...`, then select `Uninstall`.
4. When the confirmation prompt (`Are you sure you want to completely remove OpenUT and all of its components?`) appears, select `Yes`.

### What's removed and what's kept

- **Removed**:
  - OpenUT program files (`%LOCALAPPDATA%\Programs\OpenUT`)
  - Start menu and desktop shortcuts
  - The `Start OpenUT when Windows starts` registration
  - OpenUT driver registration in SteamVR
  - VIVE Hub SteamVR driver setting (turned back on if OpenUT had turned it off)
  - Temporary update files (`%LOCALAPPDATA%\OpenUT\updates`) and automatically recorded dongle sessions (`%LOCALAPPDATA%\OpenUT\dongle\sessions`)
- **Kept**:
  - **Settings** (`%APPDATA%\OpenUT`) and **data** (app logs, tracker name table, report files, calibration records, and so on in `%LOCALAPPDATA%\OpenUT`)
  - These are kept so you can reuse your settings and calibration if you reinstall OpenUT.

If you want to delete all settings and data as well, delete the two folders in "Settings and data locations" manually after uninstalling.

> To switch back to VIVE Hub temporarily without uninstalling, see "VIVE Hub に戻す手順" in [Getting started (Japanese)](../getting-started.md#vive-hub-に戻す手順).

---

## When a message appears during uninstallation

If `Please close OpenUT, then try uninstalling again.` or `Please close SteamVR, then try uninstalling again.` appears during uninstallation, close that app and try uninstalling again.

If one of the following messages appears, follow the steps for that message.

### `Please close OpenUT and SteamVR, then try uninstalling again. If this message keeps appearing, see the page below.`

Uninstallation was canceled (OpenUT files weren't removed). Check that OpenUT and SteamVR aren't running, then try uninstalling again.

1. Press `Ctrl` + `Shift` + `Esc` to open Task Manager.
2. Check whether `OpenUT.exe`, `vrserver.exe`, or `vrmonitor.exe` is running. If any are running, select them and select `End task`.
3. Check whether another Windows user is still signed in on the same PC. If another user has OpenUT open, switch to that user and exit OpenUT, or sign that user out.
4. Run the uninstaller again.

### `Please follow the steps on the page below to remove the OpenUT registration left in SteamVR.`

OpenUT itself was removed, but removing the driver registration from SteamVR didn't finish automatically.

- Remove the registration by following [Fix the SteamVR driver manually: Remove the OpenUT driver registration manually](steamvr-driver.md#remove-the-openut-driver-registration-manually).

### `Please follow the steps on the page below to turn the VIVE Hub driver for SteamVR back on.`

OpenUT itself was removed, but turning the VIVE Hub SteamVR driver back on didn't finish automatically.

- Turn the driver back on by following [Fix the SteamVR driver manually: Turn the VIVE Hub SteamVR driver back on manually](steamvr-driver.md#turn-the-vive-hub-steamvr-driver-back-on-manually).
- (If this appeared together with the message just above, follow both sets of steps.)

### `Please follow the steps on the page below to check the OpenUT registration in SteamVR and the VIVE Hub driver for SteamVR.`

OpenUT itself was removed, but the uninstaller couldn't verify automatically whether cleanup finished.

- Check the status and fix it manually if needed by following [Fix the SteamVR driver manually: Check the registration and VIVE Hub driver status](steamvr-driver.md#check-the-registration-and-vive-hub-driver-status).
- If `Start OpenUT when Windows starts` was turned on, open Windows `Settings` -> `Apps` -> `Startup` and turn off OpenUT if it's still listed.

---

## Settings and data locations

OpenUT settings and logs are stored outside the program folder (`%LOCALAPPDATA%\Programs\OpenUT`), so they're preserved across updates and uninstallation.

- **Settings**: `%APPDATA%\OpenUT`
- **Data (logs and so on)**: `%LOCALAPPDATA%\OpenUT`

Paste either path into the File Explorer address bar and press `Enter` to open the folder.
