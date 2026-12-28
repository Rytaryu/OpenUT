<!-- source: README.md sha256:3a1786fe803f -->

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
  <img src="https://img.shields.io/badge/status-in%20development-orange.svg" alt="Status: in development">
</p>

<p align="center">OpenUT is unofficial software. It isn't affiliated with, endorsed by, or supported by HTC, VIVE, or Valve.</p>

## What is OpenUT?

OpenUT is PC software (written in Rust) for using VIVE Ultimate Tracker with SteamVR on Windows instead of VIVE Hub.

- **Handles daily use on your PC**: Start tracking, pass poses to SteamVR, run space calibration, pair trackers, and create a room map (setup) in OpenUT without starting VIVE Hub.
- **Prevents problems and guides you**: Includes measures to avoid the common VIVE Hub issue where tracking doesn't start on some trackers. If tracking still doesn't start, the main window shows what to do.
- **Keeps passing positions when tracking is lost**: Estimates the position of a tracker that lost camera tracking from the movement of your headset and other trackers. This is an experimental feature coming in the next version (0.2.0).
- **Also works alongside VIVE Hub**: Monitors VIVE Hub logs and explains why tracking won't start or drops, along with how to fix it.

## What it can do now

OpenUT is currently in **closed beta**. The latest public release is 0.1.6, and the developer uses OpenUT alone for daily full-body tracking without VIVE Hub.

| Feature | Status | Notes |
|---|---|---|
| Tracking without VIVE Hub | Available | Dongle connection, starting tracking, and passing poses to SteamVR |
| Space calibration | Available | Hold a tracker and controller together in VR and draw a figure eight |
| Pairing and setup | Available | Unpairing hasn't been verified on real hardware yet |
| In-app updates | Available | Update from "About" in settings |
| Creating problem report files | Available | Not sent automatically. You can attach the anonymized file when reporting a problem |
| VIVE Hub log monitoring and guidance | Available | Problem detection, guidance, notifications, and daily summaries when used alongside VIVE Hub |
| Position estimation during tracking loss | Next version (0.2.0) | Experimental feature. You can turn it off in settings |
| Firmware updates | Not available | Keep using VIVE Hub |

See [Known limitations and verified combinations](known-issues.md) for known limitations.

OpenUT only sends commands to trackers and dongles that are listed in the design document ([docs/design/commands.md](../../design/commands.md)). It doesn't send commands that could damage your hardware, such as flashing firmware or resetting to factory defaults.

## Requirements

- **OS**: Windows
- **VR environment**: SteamVR
- **Hardware**: VIVE Ultimate Tracker, VIVE Wireless Dongle

OpenUT doesn't rewrite tracker firmware or replace internal tracker software. Keep using **VIVE Hub** to update firmware and drivers.

## Getting started

OpenUT is currently distributed as a closed beta. Public release announcements haven't started yet. Preparation for the public release (1.0.0) is in progress.

If you've received the closed beta, see the guides below:

- [Getting started (installation, first launch, and switching back to VIVE Hub)](getting-started.md)
- [Daily use](daily-use.md)
- [Pairing](pairing.md)
- [Setup (creating a tracking map)](setup.md)
- [Update and uninstall](update-and-uninstall.md)
- [Fix the SteamVR driver manually](steamvr-driver.md)
- [Troubleshooting](troubleshooting.md)
- [Known limitations and verified combinations](known-issues.md)

## Roadmap

| Stage | Scope | Status |
|---|---|---|
| Foundation | Checks, log anonymization, replay tests, and VIVE Hub log reading | Done |
| Log monitoring (alongside VIVE Hub) | Problem detection and guidance, daily summaries, notifications, tray, and main window | Done |
| Core features without VIVE Hub | Dongle connection, tracking, SteamVR integration, space calibration, pairing, and setup | Done (released as 0.1.0 on December 8, 2026) |
| Quality improvements (0.1.x) | Fixes for issues found in use and calibration improvements | 0.1.6 released (December 17, 2026) |
| 0.2.0 | Position estimation during tracking loss | Verifying in development builds |
| 1.0.0 (public release) | Separate stable and beta channels, plus English, Chinese, and Korean support | In progress |

## For developers

This project is developed by multiple AI agents with separate roles, using issues and PRs to hand off work. External issues and PRs are welcome, though we decide what to accept.

### Building and checking

OpenUT is developed in Rust (toolchain specified in `rust-toolchain.toml`). Before opening a PR, run the following checks:

```bash
bash .github/scripts/verify.sh
```

### Key documents

- [AGENTS.md](../../../AGENTS.md): Common rules for all agents and developers working on the project
- [docs/project/STATUS.md](../../project/STATUS.md): Current status and next tasks
- [docs/product/PRD.md](../../product/PRD.md): Product requirements (PRD)
- [docs/design/overview.md](../../design/overview.md): Design overview
- [docs/project/OPERATING.md](../../project/OPERATING.md): Development roles, workflow, and PR/review rules

### Notes on pasting logs

When pasting logs into an issue or PR, replace and remove **serial numbers, wireless addresses, Wi-Fi names and passwords, PC names, and user folder names**, and check the contents yourself before posting. Tracker logs also contain body movement data (positions and orientations), so judge for yourself whether it's okay to publish them.

## Notes and license

- Software that sends commands to dongles or trackers can damage hardware. The code in this repository is provided **without warranty**.
- HTC binaries and firmware, third-party code without a license notice, and un-anonymized user logs aren't included in this repository.
- License: MIT License ([LICENSE](../../../LICENSE))
- `.claude/skills/` contains skills used by AI development agents and isn't part of OpenUT. Each skill follows its original distribution license ([.claude/skills/README.md](../../../.claude/skills/README.md)).
- This translation was created by AI. To suggest a correction, [open an issue](https://github.com/Rytaryu/OpenUT/issues/new).
