# The check script waited 45 minutes for a simulator that would never boot

- Pull requests: #159
- Files: `scripts/check-apple.sh`

## Symptom

`scripts/check-apple.sh` sat at "boot simulator" with no output, waited its 900 second limit, started over with a new simulator, and did the same three times. It held the simulator lock all along, so other runs on the machine waited too.

## Root cause

On an iOS 27.0 simulator the `CoreSimulatorBridge` process sometimes deadlocks in `NanoRegistry` while the device boots. `xcrun simctl bootstatus -b` then never returns. A new simulator is likely to hit the same thing, so retrying did not help.

## Dead ends

Creating a new simulator for each attempt and giving it more time. Both only made the wait longer.

## What we do now

The script samples the bridge process of the simulator it is booting, and only that one. If it is stuck in `NanoRegistry`, the script ends it, and `launchd_sim` starts another. A boot is limited to 300 seconds, and it counts only once the device is booted and has opened an app.

The app used for that check is closed again. One left in front never goes idle, and the first UI test waits two minutes for it.

## What guards it

No automated check. The hang does not happen on demand.

- `scripts/check-apple.sh`: run `scripts/check-apple.sh ui LibraryUITests` on a Mac and read the boot lines.

## Not covered

- Other `simctl` commands can hang on the same simulators, such as `simctl ui`, `status_bar` and `openurl`.
- A run that is killed outright can leave its simulator behind. The next run deletes it.

## Lesson

A retry that repeats the same steps only repeats the wait. Find what is stuck before waiting again.
