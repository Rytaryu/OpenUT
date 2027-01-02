<!-- source: CHANGELOG.md sha256:25638c2bbb4c -->

[日本語](../../../CHANGELOG.md) | English

# Changelog

Changes in each OpenUT release, newest first.

## Unreleased

### Changes

- OpenUT now keeps the scale history when calibration detects a change of tracking map. If a later calibration matches a previous map, OpenUT uses that map's history again.
- OpenUT now uses updated learning rules by default to estimate tracker positions during tracking loss, including how it chooses which data to learn from. In a replay of 46 recorded tracking losses, the median gap between the estimated and tracked positions when tracking resumed was smaller.
- Fixed a bug that could cause OpenUT to crash when opening the "Language" list in settings.

## 0.2.1

### Changes

- OpenUT screens, notifications, and the installer are now available in English. To change the language of screens and notifications, open "General" in settings and select "Language".
- After you update to this version, OpenUT displays its screens in whichever comes first in the Windows preferred display languages: Japanese or English. If neither is listed, OpenUT uses English. To switch back to Japanese, select it under "Language" in settings.
- When you turn left during tracker setup, the text and room diagram now match the direction of the turn.
- OpenUT now checks that the downloaded file came from this repository's release workflow when you select "Update and restart". If OpenUT can't verify the file, it skips the update and continues using the installed version.
- Fixed a bug where some or all recent dongle records could be left out when creating a report file under "Report a problem" in settings.
- If a tracker disconnects after 15 minutes of tracking loss, OpenUT now shows a notification in VR once. A disconnection can be hard to notice while OpenUT is estimating position. When you see the notification, press the tracker's power button to turn it on. The notification doesn't appear if you're not wearing the headset or if setup is in progress. To turn it off, go to "General" in settings and turn off "Show notifications in VR".
- VR notifications now appear in front of other screens, so they don't get hidden behind the desktop screen in VR.
- You can now read the installation and update instructions in the English user guide. When OpenUT is displayed in English, select "Open on GitHub" under "Report a problem" in settings to open the English report form.
- When the SteamVR space changes, OpenUT now logs information that helps determine whether the saved calibration still works. How OpenUT handles calibration is unchanged.
- The `openut motion eval` command processes recorded motion faster. Use `--jobs` to set how many jobs run in parallel.

### Known issues

- For known limitations, see the [user guide (Japanese)](https://github.com/Rytaryu/OpenUT/blob/v0.2.1/docs/guide/known-issues.md).
