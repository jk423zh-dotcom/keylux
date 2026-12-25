# AULA F75 Max porting notes

Status: protocol research only. This document does not claim that native F75 Max support has been implemented.

## Hardware identity

The user's wired keyboard enumerates as USB VID:PID `0c45:800a`. Windows reported these interfaces:

- `USB\VID_0C45&PID_800A&MI_02`
- `USB\VID_0C45&PID_800A&MI_03`
- HID collections under `MI_00` through `MI_03`

The public Aula-Control protocol reference identifies F75 Max USB-C as VID:PID `0c45:800a`, usage page `0xff13`, using 64-byte HID feature reports with report ID 0. The same source identifies `05ac:024f` as the 2.4 GHz receiver. The F75 Max is a different hardware/protocol family from the F75/F75 Pro/F87 protocol already implemented in this repository.

## F75 Max USB-C protocol reference

The external reference implementation describes the following high-level sequence for a key-colour write:

1. Begin: command `04 18`.
2. Select key-colour block: command `04 23`.
3. Send nine 64-byte data packets containing the 576-byte key-colour table (four-byte records: index, red, green, blue).
4. Apply: command `04 02`.
5. Save to flash: command `04 f0` only when persistence is intended.

The reference also documents a separate live-frame path (`04 20`) for animation. This is not the same protocol as the existing F75 520-byte feature-report transport.

## Safety constraints

- Do not route `0c45:800a` through the existing `f75::F75` driver.
- Do not send F75/F75 Max write commands merely to probe or identify a device.
- Do not send factory-reset, firmware-update, calibration, or undocumented commands.
- Keep the existing F75 implementation and device IDs unchanged.
- Before enabling writes, verify the exact HID collection (usage page, report ID, feature-report length) and implement packet/ack handling with tests.
- The external Aula-Control project warns that the keyboard cannot report its stored settings back; an acknowledgement is not a readback of the resulting colour table.
- The external reference says its F75 Max protocol is based on public notes and vendor-driver analysis. Its author reports later testing the application on an F75 Max, but individual operations (especially key assignment) have different verification status. Treat each operation according to its documented evidence.

## Required Rust integration work

1. Add a separate `f75_max` protocol module and a 64-byte feature-report transport path.
2. Identify the F75 Max vendor HID collection safely by descriptors; do not rely on the interface number alone.
3. Implement pure packet builders and parsers with unit tests before hardware writes.
4. Add an F75 Max-specific LED map. Do not reuse the existing F75 LED map.
5. Add a distinct device enum variant and route discovery/opening to the F75 Max driver.
6. Add an explicit opt-in hardware test path. Start with a reversible, low-risk static colour test; only add animation after static writes and timing are verified.
7. Run formatting, unit tests, and Windows build checks before producing any installer.

## References

- Keylux existing F75 protocol: `crates/aula-protocol/src/f75/protocol.rs`
- Keylux existing HID transport: `crates/aula-protocol/src/transport.rs`
- External F75 Max protocol reference: https://github.com/FaizAsta/Aula-Control/blob/main/docs/PROTOCOL.md
- External F75 Max implementation: https://github.com/FaizAsta/Aula-Control/blob/main/src/js/max.js

This note is a research record, not a working driver or a claim of successful hardware control.
