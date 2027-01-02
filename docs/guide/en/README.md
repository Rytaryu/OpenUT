<!-- source: README.md sha256:e806243c9210 -->

[日本語](../../../README.md) | English

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../design/ui/brand/openut-logo-on-dark.svg">
    <img src="../../design/ui/brand/openut-logo-on-light.svg" alt="OpenUT" width="400">
  </picture>
</p>

<p align="center">Unofficial software for using VIVE Ultimate Tracker with SteamVR on Windows instead of VIVE Hub</p>

<p align="center">
  <a href="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml"><img src="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="../../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D4.svg" alt="Platform: Windows">
  <img src="https://img.shields.io/badge/status-beta-orange.svg" alt="Status: beta">
</p>

<p align="center">OpenUT is unofficial software. It isn't affiliated with, endorsed by, or supported by HTC, VIVE, or Valve.</p>

## What is OpenUT?

OpenUT is Windows software for using VIVE Ultimate Tracker with SteamVR without starting VIVE Hub. You can do tracking, pairing, setup, and space calibration in OpenUT alone.

## Highlights

- Avoids the common VIVE Hub issue where tracking doesn't start on some trackers. If tracking still doesn't start, the main window shows what to do.
- When tracking is lost, OpenUT estimates the tracker's position from the movement of your headset and other trackers, and keeps passing it to SteamVR (an experimental feature; you can turn it off in settings).
- While your saved calibration is valid, you don't need to redo calibration every time you start.
- If you keep using VIVE Hub, OpenUT reads the VIVE Hub logs and explains why tracking won't start or drops, along with how to fix it.

## Requirements

- Windows
- SteamVR
- VIVE Ultimate Tracker and VIVE Wireless Dongle

Keep using VIVE Hub to update firmware and drivers. OpenUT doesn't rewrite tracker firmware.

## Installation and guides

OpenUT is currently in closed beta, and public release announcements haven't started yet. Preparation for the public release (1.0.0) is in progress.

If you've received the closed beta, install it by following [Getting started](getting-started.md).

| Guide | Contents |
|---|---|
| [Getting started](getting-started.md) | Installation, first launch, and switching back to VIVE Hub |
| [Daily use](daily-use.md) | From launch to calibration and exit |
| [Pairing](pairing.md) | Pairing trackers with the dongle |
| [Setup](setup.md) | Creating a tracking map |
| [Update and uninstall](update-and-uninstall.md) | In-app updates and how to uninstall |
| [Troubleshooting](troubleshooting.md) | What to do for each symptom, and how to report a problem |
| [Fix the SteamVR driver manually](steamvr-driver.md) | Steps for when trackers don't appear in SteamVR |
| [Known limitations](known-issues.md) | Limitations and verified combinations |

## Supported features

- Tracking without VIVE Hub, and passing poses to SteamVR
- Space calibration in VR
- Pairing and setup
- Position estimation during tracking loss (experimental)
- In-app updates
- Creating problem report files (not sent automatically)
- Log monitoring and guidance when used alongside VIVE Hub
- Japanese and English display

Firmware updates aren't supported. See the [changelog](CHANGELOG.md) for changes in each version.

## Safety policy

OpenUT only sends commands to trackers and dongles that are listed in the design document ([docs/design/commands.md](../../design/commands.md)). It doesn't send commands that could damage your hardware, such as flashing firmware or resetting to factory defaults.

However, software that sends commands to dongles and trackers can damage hardware. The code in this repository comes with no warranty.

## Contributing

Issues and PRs from outside are welcome. Build instructions, key documents, and notes on pasting logs are in [CONTRIBUTING.md](../../../CONTRIBUTING.md) (in Japanese).

## License

MIT License ([LICENSE](../../../LICENSE)). The skills in `.claude/skills/` are used by the AI agents that develop OpenUT and aren't part of OpenUT. Each follows the license of its distributor ([.claude/skills/README.md](../../../.claude/skills/README.md)).
