<!-- source: docs/guide/troubleshooting.md sha256:05c6713f1373 -->

[日本語](../troubleshooting.md) | English

# Troubleshooting

This page explains what to do when OpenUT doesn't work as expected, frequently asked questions, and how to create a report file and report a problem.

---

## What to do for on-screen messages

### Messages on a tracker row

If a status or message appears on a tracker row in the main window list, follow these steps.

- **`Getting ready` (`If "Getting ready" doesn't go away after a while, turn the tracker off and on again with its power button`)**
  1. If it stays on `Getting ready` after waiting a few seconds, press and hold that tracker's power button to turn it off.
  2. Press the power button again to turn it back on (the power button on the screen can't be selected while `Getting ready` is shown).

- **Standby (shown on screen: `Off` / `Press the tracker's power button to turn it on`)**
  - If tracking is lost for 15 minutes, the tracker automatically enters standby.
  - Moving the tracker doesn't wake it from standby. Press the tracker's power button to turn it on, as shown in the message.

- **Position stays lost (`No tracking for <duration>`)**
  - Make sure the cameras aren't covered and the room isn't too dark.

### Connection and problem messages

If a message appears at the top of the main window (in the status panel or message list), follow the steps for that message.

- **`Waiting for paired trackers` / `Turn on the trackers you want to use`**
  - Press the power button on each tracker you want to use to turn it on.

- **`No trackers connected` / `Turn the trackers off and on again. If they still don't connect, open "Pair new".`** (or `Turn the trackers off and on again`)
  1. Turn the trackers off and on again.
  2. If they still don't connect, open `Pair new` and pair them again (see [Pairing](pairing.md) for details).

- **`No trackers connected` / `Open "Pair new", then press and hold the tracker's power button for 2 seconds`**
  - Open `Pair new`, then press and hold the tracker's power button for 2 seconds (see [Pairing](pairing.md) for details).

- **`No paired trackers` / `Open "Pair new", then press and hold the tracker's power button for 2 seconds`**
  - This appears when using OpenUT for the first time or after unpairing. Follow the steps in [Pairing](pairing.md) to pair your trackers.
  - If `Pair the trackers in VIVE Hub, then restart OpenUT` appears, exit OpenUT, pair the trackers in VIVE Hub, and restart OpenUT.

- **`Some trackers connected before OpenUT started` / `Turn all trackers off and on again`**
  - This appears when a tracker was already turned on before you started OpenUT.
  - Turn all trackers off and on again.

- **`<tracker> can't connect to the other trackers` / `Turn it off and on again`**
  - Turn the shown tracker (you can identify it by the end of its serial number) off and on again.

- **`Tracking hasn't started` / `Turn only this tracker off and on again: <tracker>`** (or `Tracking still hasn't started`)
  - Turn only the tracker shown in the message (the tracker marked with a star) off and on again. Leave the other trackers and the dongle as they are.

- **`<tracker> is taking a while to get ready` / `Place it near this tracker and wait: <star tracker>`**
  - Place the tracker near the tracker marked with a star and wait.

- **`<tracker> hasn't started tracking` / `Hold it in front of your chest with the cameras facing out`**
  - Hold the tracker in front of your chest with the cameras facing out and wait.

- **`<tracker> disconnected` / `Make sure it's turned on`**
  1. Check whether the tracker is turned on.
  2. If it's turned off, press its power button to turn it on.

- **`Start VIVE Hub`**
  - This appears in VIVE Hub log monitoring mode (`--log-watch`) when VIVE Hub isn't running. Start VIVE Hub.

### When connection or setup gets stuck

- **If it keeps connecting and disconnecting**
  - Wait a few dozen seconds to see if the connection settles.

- **If the next area doesn't start during setup**
  1. Close the setup screen.
  2. Turn the trackers off and on again.
  3. Run the steps in [Setup](setup.md) again.

---

## Frequently asked questions

### When should I start or close VIVE Hub?

While using OpenUT for tracking, pairing, or setup, **close VIVE Hub**. When VIVE Hub is running, OpenUT can't send commands to the trackers.
Only start VIVE Hub when updating firmware or when you stop using OpenUT and switch back to VIVE Hub (see [Getting started](getting-started.md) for details).

### After restarting OpenUT, a tracker I turned off and on again won't connect

After restarting OpenUT, a tracker that was turned off and on again may not connect. In that case, **turn the tracker marked with a star off and on again**, as shown in the on-screen message.

### Where do I assign trackers to body parts (such as waist or feet)?

This is configured in SteamVR, not in OpenUT.

### A SmartScreen warning appears or Smart App Control blocks OpenUT at startup

Because closed beta releases aren't code-signed, Windows protection features may trigger. See [If a SmartScreen warning appears](getting-started.md#if-a-smartscreen-warning-appears) and [If Smart App Control blocks OpenUT](getting-started.md#if-smart-app-control-blocks-openut) in [Getting started](getting-started.md) for what to do.

### The model wobbles or rotates around a different axis when turned

In v0.1.2 and later, sending angular velocity to SteamVR is turned on by default. If rotation looks wrong, you can turn off angular velocity transmission using these steps to compare.

1. Exit OpenUT.
2. Open the default settings file `%APPDATA%\OpenUT\config.toml` in a text editor, set the following option, and save the file. If the file doesn't exist, create it with this content. If `[bridge]` already exists, only change or add `angular_velocity` inside it, and don't add a duplicate `[bridge]` section. If you specify another settings file with `--config`, edit that file instead.

   ```toml
   [bridge]
   angular_velocity = "off"
   ```

3. Start OpenUT and check how the model rotates with the same movement.

To return to the 0.1.4 default setting, exit OpenUT, remove the `angular_velocity` line or change its value to `"local"`, and restart OpenUT. To send angular velocity in the same coordinate system as 0.1.3, specify `"body"`. If you already had `"body"` or `"off"` set before updating, that setting is kept after updating.

When reporting a rotation issue, include whether you used `"off"` or `"body"`, the direction and speed you turned the tracker, and how it looked after stopping, along with the [report file](#how-to-create-a-report-file-and-report-a-problem).

---

## How to create a report file and report a problem

If a problem occurs, report it on a GitHub issue. You can report a problem without attaching the report file created under `Report a problem` in settings (normally, don't attach it to a public issue). Report files include records such as positions, and once attached to a public issue, they can't be taken back. Attach it only if you're comfortable sharing it publicly. **The file isn't sent automatically.**

### Create a report file

1. Select the gear icon (settings) at the top right of the OpenUT main window.
2. Select `Report a problem` from the left menu.
3. Select `Create` on the `Report file` row.
4. Once the file is created, File Explorer opens automatically with the created file (`OpenUT-report-<date-time>.zip`) selected.
   - If File Explorer doesn't open, open `%LOCALAPPDATA%\OpenUT\reports` and select the latest `.zip` file.

### Report a problem

1. On the same `Report a problem` screen, select `Open on GitHub` on the `Report the problem` row (if you can contact the owner directly, you may contact them directly).
2. When the GitHub issues page opens, create a new issue and include the following:
   - OpenUT version (you can check it under `About` in settings)
   - What you did
   - What happened (any message or symptom that appeared)
3. Only if you're comfortable sharing the report file publicly, attach the `.zip` file you created in "Create a report file" and then submit the issue (if you aren't attaching it, submit the issue as is).
