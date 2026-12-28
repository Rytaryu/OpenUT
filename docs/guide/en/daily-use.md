<!-- source: docs/guide/daily-use.md sha256:d9ec0d364d6f -->

[日本語](../daily-use.md) | English

# Daily use

This page explains the daily workflow for full-body tracking with OpenUT, from starting the app and turning on the trackers to calibration and exiting.

> **Before you start**
> - If you haven't installed OpenUT and registered the driver yet, see [Getting started](getting-started.md).
> - If you haven't paired your trackers yet, see [Pairing](pairing.md).
> - If you haven't created a tracking map for your room yet, see [Setup](setup.md). (You can also check `Tracking map` in the main window after turning on the trackers.)
> - **Close VIVE Hub while using OpenUT.** If VIVE Hub is running, OpenUT can't send commands to the trackers.

---

## 1. Start OpenUT and prepare the trackers

1. Make sure the dongle (VIVE Wireless Dongle) is connected to your PC.
2. Open `OpenUT` from the Start menu (or `OpenUT` on the desktop if you created a shortcut).
   - If `Start OpenUT when Windows starts` is turned on, the normal window opens when Windows starts.
   - If OpenUT is already running, opening it brings the running window to the front.
3. In the main window status, make sure `Dongle` shows `Connected`.
4. Press the power button on each tracker you want to use to turn it on.
5. In the main window status, make sure `Tracking map` shows `Ready`.
   - If it shows `Not created`, go to [Setup](setup.md) and create a tracking map.
6. In the main window list, wait until the status of each tracker you turned on changes to `Connected`.
   - If `Syncing` or `Getting ready` continues, hold the tracker in front of your chest with the cameras facing the room. If it still stays on `Getting ready`, turn the tracker off and on again with its power button.
7. Start SteamVR (if it's already running, continue as is).

> **Power frequency setting**
> To reduce flicker from room lighting, you can select `50 Hz` (eastern Japan) or `60 Hz` (western Japan) under the gear icon (settings) at the top right of the main window -> `General` -> `Power frequency`. If `Turn the trackers off and on again to apply this change` appears after changing it, turn the trackers off and on again to apply the setting.

---

## 2. Calibration

OpenUT calibration is done from the SteamVR dashboard (the overlay inside VR).

> Assigning trackers to body parts is configured in SteamVR, not in OpenUT.

> The button positions below are for v0.1.3. The button positions and behavior in v0.1.3 are still being verified on real hardware.

### Before you start

1. Put on your headset and press the dashboard button on a controller to open the SteamVR dashboard.
2. Select the `OpenUT` tab from the bottom tab bar.
3. Check the heading.
   - If it shows `Calibration needed` or `Recalibration needed`, continue to "Calibration steps" below.
   - If it shows `Calibrated`, your saved calibration is active and you can start using your trackers right away. (Only calibrate again using "If calibration fails or positions are off" below when the positions are off.)
4. In the top row of device cards (left controller, right controller, and trackers), make sure the devices you'll use are connected.
   - When you move a device you're holding, the icon on its card wiggles.

### Calibration steps

The screen shows 2 steps: `Hold both in one hand` › `Draw a figure eight`.

1. Hold 1 tracker and a controller together in one hand.
2. With the controller in your other hand, select `Start calibration` on the screen.
3. When `Calibrating` appears on the screen, slowly draw a figure eight while keeping the tracker and controller held together.
   - While measurement is going well, the dot on the figure eight turns into a blue circle and advances, and the `%` and progress bar increase.
   - If `Keep the tracker and controller together while you move them` appears, move them together so they don't shift apart.
   - If `Draw a bigger figure eight` appears, draw a larger figure eight.
4. Saving starts at `100%` (`Wait a moment`).
5. When the heading changes to `Ready to go`, select `Done` at the bottom right or close the dashboard, and check the tracker positions in VR. Selecting `Done` switches to the `Calibrated` screen without re-saving or recalculating.
   - If `Calibration complete` appears and any tracker is outlined in blue, follow the instructions on the screen. (This outline and message remain on the screen even after selecting `Done`.)
   - If a tracker is waiting: `Hold the outlined trackers in front of your chest with the cameras facing out`
   - If a tracker has a problem: `In the main window, check what to do for the outlined trackers`

> **Shortcut (starting with the tracker button)**
> On setups where OpenUT can read tracker button presses, you can press the power button briefly on the tracker you're holding instead of selecting `Start calibration` on the screen. (Press briefly, because pressing and holding turns the tracker off.) This is an unlisted shortcut, and you can normally start from the button on the screen.

### If calibration fails or positions are off

- If `Couldn't calibrate` appears, follow the instructions on the screen and try again from `Start calibration`.
- If `Couldn't save the result` appears, check your free disk space and select `Save again`.
- If positions drift after you're already in the `Calibrated` state, open the `OpenUT` tab and calibrate again in this order:
  1. Select `Start over` at the bottom right. (Calibration doesn't start yet at this point, and your current calibration is kept.)
  2. When the `Calibrate again` screen and steps appear, hold 1 tracker and a controller together in one hand, then select `Start calibration` at the bottom left.
  - To cancel, select `Back` at the bottom right to return to the `Calibrated` screen without changing anything.

### When tracking stops

When a tracker can no longer track its position with its cameras, OpenUT estimates and moves its position based on the movement of your headset and other trackers. Right after tracking stops, the position holds still, and it switches to estimation when the tracker's orientation changes. This is an experimental feature and is turned on by default.

While estimating, `Estimating` appears in that tracker's row in the main window. When camera tracking resumes, the status returns to its previous state such as `Connected`. During roughly the first 1 minute of use, or when calibration hasn't been done, OpenUT holds the position still without estimating when tracking stops and shows `Syncing`.

If positions drift, you can still cover the tracker's cameras with your hand for a few seconds and then release them as before. Even if the position looks restored in VR, check that the tracker's row in the main window has returned to its previous status to confirm camera tracking has resumed.

You can turn this off under the gear icon (settings) at the top right of the main window -> `General` -> `Estimate tracker positions when tracking is lost`. When turned off, the position holds still while tracking is stopped. The change takes effect immediately without restarting OpenUT.

---

## 3. Minimizing and notifications during VR

- **Minimize**: If you want to keep your desktop clear during VR, select the minimize button (`—`) at the top right of the main window. (The `×` button exits OpenUT.) OpenUT keeps running while minimized.
- **Notification settings**: You can turn notifications on or off under Settings (gear icon) -> `General` -> `Show notifications in VR` and `Show notifications on the desktop`.

---

## 4. Turn off trackers and exit

### Exit OpenUT and turn off trackers

1. Select the `×` button at the top right of the main window (or press `Alt` + `F4`, or close OpenUT from the taskbar).
2. When the `Some trackers are still on` dialog appears, select `Turn off and exit`.
3. OpenUT exits once all trackers turn off.
   - If `Couldn't turn off <n> trackers` (or `Couldn't turn off 1 tracker`) appears, turn off the listed trackers with their power buttons, then select `Exit`.

### Turn off trackers while keeping OpenUT open

- **Turn off 1 tracker**: In the main window list, select the power icon button on the row of the tracker you want to turn off.
- **Turn off all trackers**: Select `Turn all off` at the top right of the main window.
- If a tracker couldn't be turned off, `Couldn't turn off <tracker>` appears in the main window notice. Use the tracker's power button to turn it off.

### Restart OpenUT while keeping trackers on

1. Select the `×` button at the top right of the main window (or press `Alt` + `F4`, or close OpenUT from the taskbar).
2. Select `Restart OpenUT` in the dialog that appears.

### Exit when no trackers can be turned off

1. Select the `×` button at the top right of the main window (or press `Alt` + `F4`, or close OpenUT from the taskbar).
2. When the `Exit OpenUT?` dialog appears, select `Exit`.
