<!-- source: docs/guide/pairing.md sha256:affecae40862 -->

[日本語](../pairing.md) | English

# Pairing

This page explains how to pair VIVE Ultimate Trackers with a dongle (VIVE Wireless Dongle) and how to unpair them. You can pair up to 5 trackers to 1 dongle.

> **Note**
> - **Close VIVE Hub while using OpenUT.** If VIVE Hub is running, you can't start pairing.
> - Before starting pairing, make sure the dongle is connected to your PC.
> - **Unpairing is still unverified.** The steps below follow what's shown on the screen, but haven't been verified on real hardware yet.

---

## Pair new trackers

1. Select `Pair new` in the OpenUT main window.
2. The `Tracker pairing` dialog opens, and the dongle starts accepting trackers to pair.
   - The card with a blue dashed border (and a blinking light icon) on the right indicates that it's waiting for the next tracker.
3. Press the power button on the tracker you want to pair to turn it on (step `1`).
4. Press and hold the tracker's power button for 2 seconds (step `2`).
   - The tracker's light blinks blue, and pairing starts.
5. When pairing finishes, the tracker's light turns green, and a card with a green border (showing the serial number) appears in the dialog.
   - To pair another tracker, repeat steps 3 and 4.
6. After all the trackers you want to pair appear, select `Done` (or the `×` close button at the top right, or press `Esc`) to close the dialog.
   - When you close the dialog, the trackers appear in the main window list and tracking begins.

> **After 600 seconds (10 minutes)**
> If the dialog stays open for 600 seconds, `Pairing has timed out` / `To pair again, close this screen, then open it again` appears. To continue pairing, close the dialog and select `Pair new` again.

---

## When no slots are available

You can pair up to 5 trackers to a dongle. If all 5 slots are already full when you open `Pair new`, a message appears stating that no slots are available.

- **If 5 trackers are connected**: `You can pair up to 5 trackers` appears. Unpair a tracker you don't use.
- **If records for disconnected trackers remain**: `Unpair a tracker you don't use` appears, with a list of records for powered-off trackers below it. Select `Unpair` to the right of an unused record to free a slot and start new pairing.
- **If a message tells you to unpair unused trackers in VIVE Hub**: Exit OpenUT, open VIVE Hub, and unpair the trackers you don't need.

---

## Unpair a tracker (still unverified)

> **Note**: Unpairing is **still unverified**. Because it hasn't been verified on real hardware yet, if it doesn't work, exit OpenUT and unpair the tracker in VIVE Hub.

You can unpair a tracker from any of the following places. No confirmation dialog appears. It unpairs as soon as you select it.

- **Unpair from the main window list**: Select the unpair icon (`Unpair`) on the row of the tracker you want to unpair.
  - Trackers that are turned off (`Not connected`) can also be unpaired from the list if their serial number was confirmed during the current session.
- **Unpair from the pairing dialog**: Select the unpair icon (`Unpair`) at the top right of each tracker's card in the `Tracker pairing` dialog.
- **Unpair from the record list when no slots are available**: Select `Unpair` in the list of records shown when all slots are full.

---

## If pairing won't start

If a dialog explaining the reason appears when you select `Pair new`, follow the instructions shown.

- **`VIVE Hub is running`**: `Close VIVE Hub, then try again`.
- **`The dongle isn't connected`**: `Connect the dongle to your computer, then try again`.
- **`Tracker controls are unavailable because VIVE Hub started`** / **`Tracker controls are unavailable because the dongle was disconnected`** / **`Tracker controls are unavailable because of a problem communicating with the dongle`**: Fix the cause by following the on-screen instructions, then restart OpenUT (`Restart OpenUT`).

---

## Next steps

Once pairing is complete, continue to [Setup](setup.md) to create a tracking map of your room (if you already have one, continue to [Daily use](daily-use.md)).
