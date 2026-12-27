<!-- source: docs/guide/steamvr-driver.md sha256:ada7952e984d -->

[日本語](../steamvr-driver.md) | English

# Fix the SteamVR driver manually

Use these steps when automatic registration or unregistration, or switching the VIVE Hub driver, doesn't work.
Follow the steps in the section you need from top to bottom.

---

## Register the OpenUT driver

If the main window shows `Couldn't register OpenUT with SteamVR` and you opened this page from `Open guide`, try registering from OpenUT settings first.

### Register from settings

1. Select the gear icon (settings) at the top right of the OpenUT main window.
2. Select `SteamVR` from the left menu.
3. Check the `OpenUT driver` row, then select `Register` next to `Not registered`.
4. Make sure the status changes to `Registered`.
   - If `Restart SteamVR to apply this change` appears, restart SteamVR.
   - If `SteamVR not found` or `Couldn't register the driver` appears, or if you can't operate OpenUT settings, continue to "Register manually" below.

### Register manually

If registering from settings fails or you can't use OpenUT settings, register manually in PowerShell.

1. Close SteamVR and exit OpenUT.
2. Open PowerShell from the Start menu.
3. Replace `<SteamVR folder>` and `<OpenUT install folder>` in the following command with the actual paths, then run it.

```powershell
& "<SteamVR folder>\bin\win64\vrpathreg.exe" adddriver "<OpenUT install folder>\openut"
```

(Example: SteamVR is in `C:\Program Files (x86)\Steam\steamapps\common\SteamVR` and OpenUT is installed in the default `%LOCALAPPDATA%\Programs\OpenUT` folder)

```powershell
& "C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrpathreg.exe" adddriver "$env:LOCALAPPDATA\Programs\OpenUT\openut"
```

4. Start OpenUT again, then open the gear icon (settings) -> `SteamVR` and make sure `OpenUT driver` is `Registered`.

---

## Remove the OpenUT driver registration manually

If `Please follow the steps on the page below to remove the OpenUT registration left in SteamVR.` appears after uninstalling, follow these steps to remove the registration.

1. Close SteamVR (and exit OpenUT if it's still running).
2. Open PowerShell from the Start menu.
3. Replace `<SteamVR folder>` and `<OpenUT install folder>` in the following command with the actual paths, then run it.

```powershell
& "<SteamVR folder>\bin\win64\vrpathreg.exe" removedriver "<OpenUT install folder>\openut"
```

(Example: SteamVR is in `C:\Program Files (x86)\Steam\steamapps\common\SteamVR` and OpenUT was installed in the default `%LOCALAPPDATA%\Programs\OpenUT` folder)

```powershell
& "C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrpathreg.exe" removedriver "$env:LOCALAPPDATA\Programs\OpenUT\openut"
```

---

## Turn the VIVE Hub SteamVR driver back on manually

If `Please follow the steps on the page below to turn the VIVE Hub driver for SteamVR back on.` appears after uninstalling, follow these steps to restore the setting.

1. Close SteamVR.
2. Paste `%LOCALAPPDATA%\openvr` into the File Explorer address bar and press `Enter`.
3. Open `openvrpaths.vrpath` in that folder with Notepad.
4. Check the folder path listed under `"config"` (usually `C:\Program Files (x86)\Steam\config`).
5. Open that folder in File Explorer and copy `steamvr.vrsettings` in the same folder as a backup.
6. Open `steamvr.vrsettings` with Notepad and find `"enable": false` inside `"driver_vive_ultimate_tracker"`.
7. Change `"enable": false` to `"enable": true` and save the file.

> If you want to delete all OpenUT settings and data after restoring the driver, see [Update and uninstall](update-and-uninstall.md#settings-and-data-locations) and delete those folders.

---

## Check the registration and VIVE Hub driver status

If `Please follow the steps on the page below to check the OpenUT registration in SteamVR and the VIVE Hub driver for SteamVR.` appears after uninstalling, follow these steps to check both.

1. Close SteamVR.
2. Paste `%LOCALAPPDATA%\openvr` into the File Explorer address bar and press `Enter`.
3. Open `openvrpaths.vrpath` with Notepad.
4. Check whether any line ending with `\openut` (for example, `...\Programs\OpenUT\openut`) remains under `"external_drivers"`.
   - If one remains, remove it using the steps in "[Remove the OpenUT driver registration manually](#remove-the-openut-driver-registration-manually)" above.
5. Open the folder listed under `"config"` in `openvrpaths.vrpath`, then open `steamvr.vrsettings` with Notepad.
6. Check whether `"enable": false` is set inside `"driver_vive_ultimate_tracker"`.
   - If it's `"enable": false` and you use VIVE Hub, turn it back on using the steps in "[Turn the VIVE Hub SteamVR driver back on manually](#turn-the-vive-hub-steamvr-driver-back-on-manually)" above.
