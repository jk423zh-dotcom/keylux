# AULA F75 Max porting notes

Status: wired USB-C protocol module, transport selection, common keyboard integration, and a default-off app opt-in are implemented. The code has not yet been compiled or hardware-tested.

## Hardware identity and Windows enumeration

The user's wired keyboard enumerates as USB VID:PID `0c45:800a`. Windows reports USB interfaces `MI_00` through `MI_03`, including:

- `USB\VID_0C45&PID_800A&MI_02`
- `USB\VID_0C45&PID_800A&MI_03`
- `HID\VID_0C45&PID_800A&MI_03...` named "HID-compliant vendor-defined device"

The full HID descriptor supplied by the user confirms MI_03 is Usage Page `0xff13`, with 64-byte Input, Output, and Feature reports and unnumbered reports (implicit ID 0). Interface 2 is a separate Usage Page `0xff68` collection. See the confirmed descriptor section below.

The public Aula-Control protocol reference identifies F75 Max USB-C as VID:PID `0c45:800a`, usage page `0xff13`, with 64-byte HID feature reports and report ID 0. It identifies `05ac:024f` as the 2.4 GHz receiver. F75 Max uses SONiX silicon and is a different protocol family from the F75/F75 Pro/F87 driver already in this repository.

## Confirmed HID descriptor from the user's USBTreeView report

The user supplied the complete USB descriptor for the wired keyboard. This resolves the earlier MI_03 uncertainty:

- USB device: VID:PID `0c45:800a`, product string `AULA F75Max`, revision `0108`.
- Configuration 1 exposes four interfaces (`MI_00` through `MI_03`).
- Interface 3 (`MI_03`) has a HID report descriptor beginning with Usage Page `0xff13`, Usage `0x01`, Application Collection.
- Within that collection, Usage `0x02` is Input (64-byte report), Usage `0x03` is Output (64-byte report), and Usage `0xff00` is Feature (64-byte report).
- No Report ID item appears in this collection, indicating unnumbered reports (implicit report ID 0).
- Interface 2 is a separate vendor-defined collection (Usage Page `0xff68`) and must not be mistaken for the lighting collection.

This directly confirms MI_03 is the `0xff13` vendor HID collection documented by the external F75 Max protocol reference. The wired lighting collection is confirmed. The descriptor does not validate every command or the LED-index map; those still require protocol tests.

## F75 Max USB-C protocol reference

The external Aula-Control implementation documents 64-byte feature reports (report ID 0). Command reports start with `04 <op>`. A command acknowledgement is read with a feature GET and has `01` at byte 3 when accepted. The implementation waits about 35 ms between ordinary reports; its session layer uses bounded polling for acknowledgements.

Per-key static colours:

1. Begin write: command `04 18`.
2. Select key-colour block: command `04 23`, with byte 8 set to 9 packets.
3. Send nine 64-byte data packets containing a 576-byte table. Each four-byte record is `index, red, green, blue`; the last two bytes of the table are `AA 55`.
4. Apply: command `04 02`.
5. Save: command `04 F0` when the change should persist in flash.

The F75 Max has a separate lighting configuration block. Its user-defined/per-key mode is mode `0x80`; selecting that mode and writing the key table are separate operations. The external reference says the keyboard cannot report its current lighting/settings back, so software must not claim it read back the resulting colours.

Live animation is a separate path: command `04 20`, eight 64-byte pages (512 bytes total) of four-byte `index, red, green, blue` records, then apply `04 02`. The documented live LED order is not simply ascending LED index; it follows the vendor layout, adds two non-key lights, and places left/down/right arrows last. Do not reuse the existing F75 streaming packet format or assume the F75 LED map applies.

The 2.4 GHz receiver uses a different 32-byte OUTPUT-report protocol and cannot carry the 576-byte per-key table. Initial Keylux support should target USB-C only.

## Safety constraints

- Do not route `0c45:800a` through the existing `f75::F75` driver or the F75 receiver driver. The compatibility guard deliberately blocks both legacy paths; only the exact-descriptor F75 Max opener may open this ID.
- Do not send write commands merely to probe or identify a device. Use HID descriptors and read-only enumeration/probing first.
- Do not send factory-reset, firmware-update, calibration, keymap-write, or undocumented commands.
- Keep the existing F75 implementation and device IDs unchanged.
- The wired lighting HID collection is confirmed as MI_03 by the supplied descriptor: Usage Page `0xff13`, unnumbered 64-byte Feature report. Do not confuse it with MI_02 (Usage Page `0xff68`).
- Descriptor confirmation identifies the endpoint, but does not prove every write command or LED map; packet builders, acknowledgement handling, and hardware tests are still required.
- The external reference is based on public notes and vendor-driver analysis. Its author reports later testing the application on a real F75 Max, but operations have different verification status. Key assignment is explicitly less verified and is out of scope.
- Respect the vendor implementation's report pacing; aggressive writes may interfere with keyboard responsiveness.

## Implemented so far

- Added `crates/aula-protocol/src/f75_max.rs` with separate F75 Max USB identity constants, 64-byte report payload type, zero report-ID framing helper for hidapi, begin/select/apply/save report builders, validated 576-byte per-key colour table construction, nine-page splitting, and a non-persistent static write-sequence builder.
- Added unit tests for command bytes and padding, report-ID framing, table record offsets/trailer, invalid and duplicate LED indices, nine-page sequence length, short acknowledgement parsing, live LED ordering, eight-page live frames, live-clock packet bounds and UTC date conversion, adaptive live delays, and the distinction between volatile and flash-persistent mode sequences.
- Added descriptor-specific HID collection opening. It matches the exact VID:PID plus Usage Page `0xff13` and Usage `0x01`, and sends no probe. This keeps the keyboard's `0xff68` screen collection separate. Command acknowledgements accept short GET_FEATURE replies containing the documented opcode and accepted byte; data-page echoes still require an exact 64-byte match. Polling uses the vendor's 15 ms minimum, while normal 35 ms report pacing remains the effective default. The current UI keys native devices by VID:PID, so discovery refuses multiple matching paths rather than offering indistinguishable duplicate entries. It reports a warning for duplicates without blocking other discovered keyboard models. When opening, it rechecks and opens the exact selected path.
- Added compatibility guards for both F75 Max IDs: `0c45:800a` is blocked from the legacy wired F75 and receiver protocols, while `05ac:024f` is blocked from the legacy receiver protocol. These guards apply even if either ID is present in the remembered-device allow-list. The dedicated exact-descriptor F75 Max USB-C opener is the only path that bypasses the wired-ID legacy-protocol block.
- Added an explicit `F75MaxUsb` handle with acknowledged nine-page per-key writes, a separate optional flash-save argument, and the vendor's volatile eight-page live-frame sender. Merely opening the handle does not change keyboard state; only explicit write methods send reports. Generic app connection is read/write-free for F75 Max. Live animation uses its separate `04 20` eight-page path, applies the vendor's 7/3/6 ms command/page/tail delays, and backs off up to four times after transport errors. It leaves the keyboard's normal lighting mode and stored per-key colour table untouched. The explicit static-save path sends a flash-save command after the mode block is applied, then another after the per-key colour block is applied. Each is sent only after its own apply acknowledgement. The keyboard does not acknowledge either save command, so storage itself is not independently verified. The live-stream clock currently uses UTC rather than the computer's local timezone.
- Added `F75Max` as its own `RgbDevice` backend, including an 80-key layout, 122 LED frame slots, a separate live LED order, pacing, and keepalive logic. The effective FPS ceiling accounts for adaptive live-transfer pacing after errors, but remains independent of the user's saved frame-rate preference. The engine updates the UI slider when that hardware ceiling changes. The F75 Max is routed by exact VID:PID to this driver and never through the legacy `f75::F75` implementation.
- Added a default-off `enable_f75_max` setting, a Keyboard settings checkbox, an engine toggle command, and CLI `--enable-f75-max` support. With the setting off, normal discovery excludes the F75 Max. Turning it on is an explicit opt-in: connection setup itself sends no reports. Live effects use the separate volatile frame path and leave normal lighting settings untouched. The explicit static-save operation selects user-defined mode and sends separate save commands after the mode and colour blocks are applied. The keyboard does not acknowledge those save commands, so stored data is not verified.
- Added the F75 Max variant to the generic `Keyboard` abstraction; the existing effect engine and UI can now use the standard device interface.
- Added a separate confirmation dialog for F75 Max static saves. It states that the save writes mode and key colours to flash, warns that prior custom lighting cannot be read back and flash-save commands are not acknowledged, and binds the pending frame to both the device ID and exact HID path. Disconnecting, replugging to a different HID path, changing devices, or disabling F75 Max support cancels the pending save. The engine rechecks both ID and path immediately before sending. A failed or partial static save invalidates the live-session state, so the next animation starts a fresh live session.
- Hardware writes have not been sent. Unit tests, formatting, and compilation have not been run because this editing environment has no Rust toolchain. GitHub Actions has not reported a run for the feature branch commits.

## Remaining work

1. Run CI (format, Clippy, workspace tests, and release build on Linux, Windows, and macOS). This editing environment has no Cargo toolchain, and commits made through the GitHub connection have not produced workflow runs. The workflow now has a manual trigger: GitHub → Actions → CI → Run workflow → select `feature/aula-f75-max`.
2. Review the F75 Max key/LED table against hardware before exposing animation as production-ready.
3. Perform an explicitly user-approved wired hardware test. The keyboard has no known lighting readback, so the prior custom lighting state cannot be restored automatically; explain this before the test and do not run it without permission.
4. Verify the returned acknowledgements and real LED response. The keyboard has no known colour readback command, so visual inspection is required.
5. Add the separate 2.4 GHz receiver only after its 32-byte output-report path is implemented and independently verified.

## References

- Keylux existing F75 protocol: `crates/aula-protocol/src/f75/protocol.rs`
- Keylux existing HID transport: `crates/aula-protocol/src/transport.rs`
- External F75 Max protocol reference: https://github.com/FaizAsta/Aula-Control/blob/main/docs/PROTOCOL.md
- External F75 Max implementation: https://github.com/FaizAsta/Aula-Control/blob/main/src/js/max.js

This is an early code port, not a hardware-validated release. Do not present the driver as confirmed working until the full build/test suite and physical keyboard validation pass.
