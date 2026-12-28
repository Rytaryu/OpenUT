<!-- source: docs/guide/getting-started.md sha256:84d3a13db7a4 -->

[日本語](../getting-started.md) | English

# Getting started

OpenUT is unofficial software for using VIVE Ultimate Tracker with SteamVR on Windows instead of VIVE Hub. It isn't affiliated with, endorsed by, or supported by HTC, VIVE, or Valve.

This page explains how closed beta users can install OpenUT, start it for the first time, and switch back to VIVE Hub.

> **Note**
> - **Installation on a separate PC** (one not used for development) **is still being verified.**
> - OpenUT doesn't update tracker firmware. Keep using VIVE Hub for firmware updates.

---

## Requirements

- **OS**: Windows (64-bit)
- **VR environment**: SteamVR (already installed)
- **Hardware**: VIVE Ultimate Tracker, VIVE Wireless Dongle
- **VIVE Hub**: Used to update tracker firmware and when switching back from OpenUT to VIVE Hub

For firmware and SteamVR versions verified with OpenUT, **check the release notes** on the download page.

---

## Download

1. Open the GitHub Releases page shared with you.
2. Select `OpenUT-<version>-windows-x64-setup.exe` (for example, `OpenUT-0.2.0-windows-x64-setup.exe`) to download it.

> Closed beta releases aren't code-signed. If needed, you can verify the downloaded installer using the `.sha256` file on the same release page.

---

## Installation and first launch

1. Open the downloaded `OpenUT-<version>-windows-x64-setup.exe`.
   - If a SmartScreen warning appears, follow "If a SmartScreen warning appears" below.
2. When the `Select Additional Tasks` screen appears, select `Install`.
   - To create a desktop shortcut, check `Create a desktop shortcut` before selecting `Install` (unchecked by default).
   - The install folder is fixed to `%LOCALAPPDATA%\Programs\OpenUT` and can't be changed. Administrator privileges aren't required, and no User Account Control (UAC) prompt appears.
3. When installation finishes, the completion screen appears. `Launch OpenUT` is checked by default, so select `Finish` to open OpenUT.

From the second time on, start OpenUT from `OpenUT` in the Start menu (or `OpenUT` on the desktop if you created a shortcut).

> **If installation stops partway through**
> If OpenUT is already running, or if a previous version is installed and SteamVR is running, `Please close OpenUT, then try again.` or `Please close SteamVR, then try again.` appears. Close the app shown in the message, then try again (for a first-time installation, you can continue even while SteamVR is running).

### If a SmartScreen warning appears

Because closed beta releases aren't code-signed, Windows may show "Windows protected your PC" (SmartScreen).

1. Select `More info` on the left side of the warning screen.
2. Select `Run anyway` at the bottom right.

> How SmartScreen appears on a separate PC not used for development is still being verified.

### If Smart App Control blocks OpenUT

Because closed beta releases aren't code-signed, Windows Smart App Control may block the installer or `OpenUT.exe` from starting.

- If it's blocked, you can't run it as-is. There's no way to allow individual apps.
- Whether you can turn Smart App Control back on after turning it off depends on your Windows update status and diagnostic data settings. Before changing the setting, check the [Microsoft official FAQ (Smart App Control frequently asked questions)](https://support.microsoft.com/windows/smart-app-control-faq-285ea03d-fa88-4d56-882e-6698afdb7003).

> How OpenUT appears and whether it can start when Smart App Control is on is still being verified.

### Driver registration and checking VIVE Hub at startup

When you start OpenUT for the first time, it registers the SteamVR driver automatically. Usually no action is needed.

1. If one of the following messages appears in the main window, follow the instructions:
   - If `Restart SteamVR to show the trackers` appears, restart SteamVR.
   - If `Couldn't register OpenUT with SteamVR` appears, select the gear icon (settings) -> `SteamVR`, then select `Register` on the `OpenUT driver` row. For detailed steps, or manual registration if registering from settings fails, select `Open guide` or see [Register the OpenUT driver](steamvr-driver.md#register-the-openut-driver).
2. If the VIVE Hub SteamVR driver is on, the `The VIVE Hub driver for SteamVR is on` dialog appears.
   - Usually, select `Turn off`. Trackers won't appear twice in SteamVR even if you start VIVE Hub (you can turn it back on anytime under `SteamVR` in settings).
   - If you select `Turn off` while SteamVR is running, `Close SteamVR, then select the button again` appears. Close SteamVR, then select `Turn off` again.
   - To decide later, select `Not now`. To stop seeing this prompt, select `Don't ask again`.

---

## Working with VIVE Hub

- **Close VIVE Hub while using OpenUT.** When VIVE Hub is running, OpenUT can't send commands to trackers.
- **Use VIVE Hub for firmware updates.** OpenUT doesn't rewrite tracker firmware.

---

## Switch back to VIVE Hub

When you want to update firmware in VIVE Hub or use VIVE Hub temporarily, follow these steps to switch back.

1. If SteamVR is running, close it.
2. Select the gear icon (settings) at the top right of the OpenUT main window.
3. Select `SteamVR` from the left menu and check the `VIVE Hub driver` status.
   - If the status is `Off`: select `Turn on`, then make sure the status changes to `On`.
   - If the status is already `On` (for example, if you selected `Not now` in the first-launch dialog): no action is needed. Continue to the next step.
4. Exit OpenUT.
5. Start and use VIVE Hub.

> Even if `OpenUT driver` stays `Registered`, trackers won't appear twice as long as OpenUT isn't running. If you want to stop using OpenUT completely, see "Uninstall (when you stop using OpenUT)" in [Update and uninstall](update-and-uninstall.md).

---

## Fix the SteamVR driver manually

If automatic registration or unregistration doesn't work, see [Fix the SteamVR driver manually](steamvr-driver.md).
