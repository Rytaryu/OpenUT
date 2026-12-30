<!-- source: docs/guide/setup.md sha256:286e7eefa6db -->

[日本語](../setup.md) | English

# Setup (creating a tracking map)

This page explains how to run setup (creating a tracking map) so your trackers learn the shape of your room.

> **Before you start**
> - **Close VIVE Hub while using OpenUT.** If VIVE Hub is running, you can't start setup.
> - Have at least 1 paired tracker ready, turn it on, and make sure it appears in the main window list (see [Pairing](pairing.md)). When no tracking map has been created yet, the status shows `Syncing`, but you can still start setup.
> - Pressing a tracker's power button in step 1 **deletes the currently saved tracking map**. Continue only when you're ready to recreate it.
> - If the screen is hard to read from a distance, maximize the OpenUT window to make the text and illustrations larger.
> - Assigning trackers to body parts is configured in SteamVR, not in OpenUT.

---

## Setup steps

1. Once the powered-on trackers appear in the main window list, select `Start setup` under `Tracker setup` (you can start even if the status is still `Syncing`).
2. **Step 1 (`Pick a tracker`)**: The screen shows `Pick up one tracker that's blinking green, then press its power button`. Pick up 1 tracker that's blinking green and press its power button briefly.
   - **Don't press and hold it**: Pressing and holding for about 5 seconds turns the tracker off.
   - If you aren't ready to start yet, select `Cancel` at the top right to go back without deleting your tracking map.
3. **Step 2 (`Hold still`)**: The screen shows `Point the tracker at your computer and hold it still`. Point the tracker's cameras at your computer and hold it still for about 4 to 5 seconds.
4. **Step 3 (`Set the center`)**: The screen shows `Stand in the center of the room, then press the power button`. Stand in the center of the room and `Hold the tracker at chest height and point it at your computer` (guideline: about 150 cm (5 ft) from your computer, at least 120 cm (4 ft) high).
   - If `Hold the tracker straight` appears, keep the tracker level.
   - Once you're in position, press the tracker's power button briefly.
5. **Step 4 (`Low position`)**: The screen shows `Crouch down and point the tracker at your computer`. Crouch down and point the tracker at your computer.
6. Scanning starts and `Swing the tracker up, down, left, and right` appears. Swing it up, down, left, and right 2 times each.
   - **You don't need to swing it a full 90°.**
   - A sound plays each time a swing is counted, and an arc is added to the ring on the screen. After each swing, bring it back slightly before swinging in the next direction.
   - If `Move the tracker more slowly` appears, slow down your swings.
7. After 8 swings are counted, an arrow pointing right and `Turn 90 degrees to the right` appear on the screen. Turn about 90° to the right to start the next area.
8. In the same way, scan all 4 directions (4 areas total) while crouching.
9. **Step 5 (`High position`)**: After the 4th area finishes, `Stand up and point the tracker at your computer` appears. Stand up and point the tracker at your computer.
10. Just as in steps 6 to 8, swing up, down, left, and right 2 times each while standing, then turn about 90° to the right and scan all 4 directions (4 areas total).
11. **Step 6 (`Result and saving`)**: When all scans finish, `Scan complete` appears along with the results for all 8 areas of the room (`Good`, `Fair`, or `Poor`).
12. Next, `Saving the tracking map` appears (you can't cancel during this step).
13. When `Tracking map saved` appears, select `Close`.
    - Next, put on your headset and `In the SteamVR dashboard, open OpenUT and calibrate` (see [Daily use](daily-use.md) for steps).

---

## Troubleshooting

### If `The tracker lost track of its position` appears during scanning

1. Follow the on-screen instruction (`Hold the tracker at chest height, point it at your computer, and keep it still`), pointing the tracker's cameras at your computer without moving.
2. When the tracker recovers its position, a sound plays and scanning resumes from where it left off.
3. If it doesn't recover and stops with `The tracker couldn't recover its position`, select `Start over` and run setup again from step 1.

### If saving is still being checked or fails

- **`Checking whether the tracking map was saved`**: `Wait a moment`. Even if you select `Close` to return to the main window, `Tracking map` in the main window shows `Checking`.
- **`Couldn't confirm that the tracking map was saved`**: `If tracking doesn't start, run setup again`.
- **`Couldn't save the tracking map`**: `Run setup again` (you can select `Start over` to try again).
- **`The tracking map wasn't saved because there wasn't enough scan data`**: `Run setup again` (you can select `Start over` to try again).
- **`The tracking map wasn't saved because its quality couldn't be confirmed`**: `Run setup again` (you can select `Start over` to try again). If the same screen keeps appearing after retrying, you can exit OpenUT and run setup in VIVE Hub (see "Switch back to VIVE Hub" in [Getting started](getting-started.md#switch-back-to-vive-hub)).

### If setup won't start when you select `Start setup`

- **`VIVE Hub is running`**: Close VIVE Hub, then try again.
- **`The dongle isn't connected`**: Connect the dongle to your computer, then try again.
- **`No trackers connected`**: Turn on a tracker, then try again.
- **`Some trackers connected before OpenUT started`**: Turn the trackers off and on again, then try again.
- **`Tracker controls are unavailable because VIVE Hub started`** / **`Tracker controls are unavailable because the dongle was disconnected`** / **`Tracker controls are unavailable because of a problem communicating with the dongle`**: Fix the cause by following the on-screen instructions, then restart OpenUT (`Restart OpenUT`).
