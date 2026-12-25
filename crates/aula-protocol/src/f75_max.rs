//! AULA F75 Max (SONiX) USB-C protocol primitives.
//!
//! This is deliberately separate from `f75`: the F75 Max uses VID:PID
//! `0c45:800a`, 64-byte unnumbered HID reports, and a different command set.
//! These builders are pure; they do not open a device or send reports.
//!
//! Wire details are based on the public Aula-Control F75 Max protocol
//! implementation. Hardware-specific command execution is not enabled here.

pub const VENDOR_ID: u16 = 0x0c45;
pub const PRODUCT_ID: u16 = 0x800a;
pub const REPORT_LEN: usize = 64;
pub const KEY_TABLE_LEN: usize = 9 * REPORT_LEN;
pub const KEY_TABLE_PAGES: usize = 9;
pub const TRAILER: [u8; 2] = [0xaa, 0x55];
pub const USAGE_PAGE: u16 = 0xff13;
pub const USAGE: u16 = 0x0001;
pub const HIDAPI_BUFFER_LEN: usize = REPORT_LEN + 1;
pub const REPORT_GAP_MS: u64 = 35;
pub const ACK_TIMEOUT_MS: u64 = 1_500;
pub const ACK_POLL_MS: u64 = 35;
pub const LIVE_PAGE_COUNT: usize = 8;
pub const LIVE_FRAME_LEN: usize = LIVE_PAGE_COUNT * REPORT_LEN;
pub const USER_DEFINED_MODE: u8 = 0x80;

/// One 64-byte report payload as defined by the F75 Max protocol reference.
/// The report ID is implicit (zero), so it is not part of this array.
pub type Report = [u8; REPORT_LEN];

/// Add the zero report-ID prefix required by hidapi's feature-report API.
/// The resulting 65-byte buffer represents one 64-byte unnumbered HID report.
pub fn hidapi_feature_buffer(payload: &Report) -> [u8; REPORT_LEN + 1] {
    let mut buffer = [0; REPORT_LEN + 1];
    buffer[1..].copy_from_slice(payload);
    buffer
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BuildError {
    #[error("LED index {0} is outside the per-key table")]
    LedOutOfRange(u8),
    #[error("LED index {0} appears more than once")]
    DuplicateLed(u8),
}

fn command(op: u8) -> Report {
    let mut report = [0; REPORT_LEN];
    report[0] = 0x04;
    report[1] = op;
    report
}

pub fn begin_report() -> Report {
    command(0x18)
}

pub fn select_key_colours_report() -> Report {
    let mut report = command(0x23);
    report[8] = KEY_TABLE_PAGES as u8;
    report
}

pub fn apply_report() -> Report {
    command(0x02)
}

/// Select the lighting block for a user-defined-mode update.
pub fn select_lighting_report() -> Report {
    let mut report = command(0x13);
    report[8] = 1;
    report
}

/// Build the raw lighting payload that selects per-key/user-defined mode.
pub fn user_defined_lighting_payload(brightness: u8) -> Report {
    let mut report = [0; REPORT_LEN];
    report[0] = USER_DEFINED_MODE;
    report[9] = brightness.clamp(1, 5);
    report[14..16].copy_from_slice(&TRAILER);
    report
}

/// Save the last applied settings to flash. This is intentionally exposed as
/// a separate operation so callers cannot accidentally persist every update.
pub fn save_report() -> Report {
    command(0xf0)
}

/// Build the 576-byte indexed colour table. Each record is
/// `[LED index, red, green, blue]` at offset `index * 4`; unused records
/// remain zero. The final two bytes are the required AA 55 trailer.
pub fn build_key_colour_table(
    colours: &[(u8, [u8; 3])],
) -> Result<[u8; KEY_TABLE_LEN], BuildError> {
    let mut table = [0; KEY_TABLE_LEN];
    let mut seen = [false; KEY_TABLE_LEN / 4];
    for &(led, rgb) in colours {
        let offset = usize::from(led) * 4;
        if led == 0 || offset + 3 >= KEY_TABLE_LEN - TRAILER.len() {
            return Err(BuildError::LedOutOfRange(led));
        }
        if seen[usize::from(led)] {
            return Err(BuildError::DuplicateLed(led));
        }
        seen[usize::from(led)] = true;
        table[offset..offset + 4].copy_from_slice(&[led, rgb[0], rgb[1], rgb[2]]);
    }
    table[KEY_TABLE_LEN - 2..].copy_from_slice(&TRAILER);
    Ok(table)
}

/// Split a validated table into the nine reports expected after command 04 23.
/// The returned reports are data pages, not command reports.
pub fn key_colour_pages(table: &[u8; KEY_TABLE_LEN]) -> [Report; KEY_TABLE_PAGES] {
    std::array::from_fn(|page| {
        let mut report = [0; REPORT_LEN];
        let start = page * REPORT_LEN;
        report.copy_from_slice(&table[start..start + REPORT_LEN]);
        report
    })
}

/// Build the non-persistent static per-key write sequence. The caller is
/// responsible for pacing, acknowledgement handling, and explicit user
/// consent before any hardware write. Saving to flash is a separate report.
pub fn key_colour_write_reports(
    colours: &[(u8, [u8; 3])],
) -> Result<Vec<Report>, BuildError> {
    let table = build_key_colour_table(colours)?;
    let mut reports = Vec::with_capacity(2 + KEY_TABLE_PAGES + 1);
    reports.push(begin_report());
    reports.push(select_key_colours_report());
    reports.extend(key_colour_pages(&table));
    reports.push(apply_report());
    Ok(reports)
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApplyResult {
    /// Whether the keyboard returned the documented accepted acknowledgement
    /// for the final apply command. The vendor client treats a missing apply
    /// acknowledgement as soft/unconfirmed because the device may be busy.
    pub apply_acknowledged: bool,
    /// Whether flash persistence was requested and its save report was sent.
    /// This does not mean the save was read back or independently verified.
    pub saved_to_flash: bool,
}

/// USB-C connection to the wired F75 Max RGB collection.
///
/// Opening this connection selects the descriptor Usage Page 0xff13 / Usage
/// 0x01 collection directly and sends no probe. All writes are explicit method
/// calls; discovery alone never changes keyboard state.
pub struct F75MaxUsb {
    io: crate::transport::Transport,
}

#[derive(Clone, Copy)]
enum ReplyKind {
    Ack,
    Echo,
}

impl F75MaxUsb {
    /// Open the F75 Max lighting collection only. The screen (0xff68) and any
    /// keyboard/system collections are not considered.
    pub fn open() -> Result<Self> {
        let io = crate::transport::Transport::open_usage_collection(
            crate::DeviceId::new(VENDOR_ID, PRODUCT_ID),
            USAGE_PAGE,
            USAGE,
            0,
            HIDAPI_BUFFER_LEN,
        )?;
        Ok(Self { io })
    }

    pub fn hid_path(&self) -> &str {
        &self.io.path
    }

    /// Select volatile user-defined/per-key mode. The optional save is a
    /// separate report and is never sent unless explicitly requested.
    pub fn set_user_defined_mode(&self, brightness: u8, persist_to_flash: bool) -> Result<bool> {
        self.send_checked(&begin_report(), ReplyKind::Ack, false, "begin lighting update")?;
        self.send_checked(&select_lighting_report(), ReplyKind::Ack, false, "select lighting block")?;
        self.send_only(&user_defined_lighting_payload(brightness))?;
        let applied = self.send_checked(
            &apply_report(),
            ReplyKind::Ack,
            true,
            "apply user-defined mode",
        )?;
        if persist_to_flash {
            self.send_only(&save_report())?;
        }
        Ok(applied)
    }

    /// Write only the per-key table, assuming the keyboard is already in
    /// user-defined mode. This is the volatile path unless flash saving is
    /// explicitly selected.
    pub fn set_key_colours(
        &self,
        colours: &[(u8, [u8; 3])],
        persist_to_flash: bool,
    ) -> Result<bool> {
        let reports = key_colour_write_reports(colours)
            .map_err(|e| Error::F75MaxProtocol(e.to_string()))?;

        self.send_checked(&reports[0], ReplyKind::Ack, false, "begin key-colour update")?;
        self.send_checked(&reports[1], ReplyKind::Ack, false, "select key-colour block")?;
        for (page, report) in reports[2..2 + KEY_TABLE_PAGES].iter().enumerate() {
            let name = format!("key-colour page {}/{}", page + 1, KEY_TABLE_PAGES);
            self.send_checked(report, ReplyKind::Echo, false, &name)?;
        }
        let applied = self.send_checked(
            &apply_report(),
            ReplyKind::Ack,
            true,
            "apply key colours",
        )?;
        if persist_to_flash {
            self.send_only(&save_report())?;
        }
        Ok(applied)
    }

    /// Convenience operation matching the vendor application: select
    /// user-defined mode, then write the indexed colour table.
    pub fn set_per_key_colours(
        &self,
        colours: &[(u8, [u8; 3])],
        persist_to_flash: bool,
    ) -> Result<ApplyResult> {
        let mode_ack = self.set_user_defined_mode(5, persist_to_flash)?;
        let colours_ack = self.set_key_colours(colours, persist_to_flash)?;
        Ok(ApplyResult {
            apply_acknowledged: mode_ack && colours_ack,
            saved_to_flash: persist_to_flash,
        })
    }

    /// Start the vendor's live-frame mode with caller-supplied local clock
    /// fields. This writes reports but never saves them to flash.
    pub fn start_live(&self, clock: LiveClock) -> Result<()> {
        for report in live_begin_reports(clock) {
            std::thread::sleep(std::time::Duration::from_millis(7));
            self.io.send(&hidapi_feature_buffer(&report))?;
            std::thread::sleep(std::time::Duration::from_millis(7));
            // Live initialisation replies are not protocol acknowledgements.
            let _ = self.io.receive();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        Ok(())
    }

    /// Send one volatile live frame. The protocol has a separate 8-page path;
    /// it must never be confused with the 9-page persistent colour table.
    pub fn stream_live_frame(&self, frame: &[u8; LIVE_FRAME_LEN]) -> Result<()> {
        let command = select_live_frame_report();
        std::thread::sleep(std::time::Duration::from_millis(7));
        self.io.send(&hidapi_feature_buffer(&command))?;
        std::thread::sleep(std::time::Duration::from_millis(7));
        let _ = self.io.receive();

        for page in live_frame_pages(frame) {
            self.io.send(&hidapi_feature_buffer(&page))?;
            std::thread::sleep(std::time::Duration::from_millis(3));
        }

        std::thread::sleep(std::time::Duration::from_millis(6));
        let apply = apply_report();
        self.io.send(&hidapi_feature_buffer(&apply))?;
        std::thread::sleep(std::time::Duration::from_millis(7));
        let _ = self.io.receive();
        Ok(())
    }

    fn send_only(&self, payload: &Report) -> Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(REPORT_GAP_MS));
        self.io.send(&hidapi_feature_buffer(payload))?;
        std::thread::sleep(std::time::Duration::from_millis(REPORT_GAP_MS));
        Ok(())
    }

    fn send_checked(
        &self,
        payload: &Report,
        kind: ReplyKind,
        soft: bool,
        step_name: &str,
    ) -> Result<bool> {
        use std::time::{Duration, Instant};
        std::thread::sleep(Duration::from_millis(REPORT_GAP_MS));
        self.io.send(&hidapi_feature_buffer(payload))?;

        let deadline = Instant::now() + Duration::from_millis(ACK_TIMEOUT_MS);
        let mut last_reply = None;
        loop {
            std::thread::sleep(Duration::from_millis(ACK_POLL_MS));
            match self.io.receive() {
                Ok(raw) => {
                    if let Some(reply) = normalize_feature_reply(&raw) {
                        let matches = match kind {
                            ReplyKind::Ack => acknowledgement_matches(payload, reply),
                            ReplyKind::Echo => reply == payload,
                        };
                        if matches {
                            return Ok(true);
                        }
                        last_reply = Some(reply.to_vec());
                    }
                }
                Err(_) => {
                    // The vendor client retries GET_FEATURE until its bounded
                    // acknowledgement window expires; transient read failures
                    // are handled the same way here.
                }
            }
            if Instant::now() >= deadline {
                if soft {
                    return Ok(false);
                }
                let detail = last_reply
                    .map(|bytes| format!("last reply: {}", hex_bytes(&bytes)))
                    .unwrap_or_else(|| "no readable reply".to_string());
                return Err(Error::F75MaxProtocol(format!(
                    "timed out waiting for {step_name} ({detail})"
                )));
            }
        }
    }
}

/// Normalize hidapi's report-ID-prefixed buffer to the 64-byte payload. Some
/// platform HID stacks may already return the payload without the ID.
pub fn normalize_feature_reply(raw: &[u8]) -> Option<&[u8]> {
    match raw.len() {
        REPORT_LEN => Some(raw),
        HIDAPI_BUFFER_LEN if raw.first() == Some(&0) => Some(&raw[1..]),
        _ => None,
    }
}

/// The documented command acknowledgement has the same opcode as the sent
/// command and byte 3 set to 0x01. Both slices are 64-byte payloads.
pub fn acknowledgement_matches(sent: &Report, reply: &[u8]) -> bool {
    reply.len() == REPORT_LEN && reply[1] == sent[1] && reply[3] == 0x01
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().take(12).map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// Vendor-documented live LED order (82 lights). It is deliberately not sorted
/// by index: two non-key lights and the left/down/right arrows are appended.
pub const LIVE_LED_ORDER: [u8; 82] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
    19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 103, 119,
    37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 67, 118,
    55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 85, 121,
    73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 101, 120,
    91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 102,
];

/// Build one live-animation frame (8 x 64 bytes) in the vendor's ordering.
/// Unknown/non-live LED indices are rejected instead of silently discarded.
pub fn build_live_frame(
    colours: &[(u8, [u8; 3])],
) -> Result<[u8; LIVE_FRAME_LEN], BuildError> {
    let mut frame = [0; LIVE_FRAME_LEN];
    let mut seen = [false; 256];
    for &(led, rgb) in colours {
        if !LIVE_LED_ORDER.contains(&led) {
            return Err(BuildError::LedOutOfRange(led));
        }
        if seen[usize::from(led)] {
            return Err(BuildError::DuplicateLed(led));
        }
        seen[usize::from(led)] = true;
    }
    for (slot, led) in LIVE_LED_ORDER.iter().copied().enumerate() {
        let rgb = colours.iter().find(|(index, _)| *index == led).map(|(_, rgb)| *rgb).unwrap_or([0; 3]);
        let offset = slot * 4;
        frame[offset..offset + 4].copy_from_slice(&[led, rgb[0], rgb[1], rgb[2]]);
    }
    Ok(frame)
}

/// Clock information used by the vendor's live-stream initialisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveClock {
    /// Calendar year minus 2000, clamped to the byte range by the builder.
    pub year_since_2000: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// Sunday = 0, Saturday = 6.
    pub weekday: u8,
}

/// Build the one-page clock payload used when the live stream is started.
pub fn live_clock_page(clock: LiveClock) -> Report {
    let mut report = [0; REPORT_LEN];
    report[..11].copy_from_slice(&[
        0x00,
        0x01,
        0x5a,
        clock.year_since_2000.min(255) as u8,
        clock.month.clamp(1, 12),
        clock.day.clamp(1, 31),
        clock.hour.min(23),
        clock.minute.min(59),
        clock.second.min(59),
        0x00,
        clock.weekday.min(6),
    ]);
    report[REPORT_LEN - 2..].copy_from_slice(&TRAILER);
    report
}

/// The vendor's four reports to initialise a live stream. The clock represents
/// local time supplied by the caller; this function does not read the system clock.
pub fn live_begin_reports(clock: LiveClock) -> [Report; 4] {
    let mut header = command(0x28);
    header[8] = 1;
    [begin_report(), header, live_clock_page(clock), apply_report()]
}

pub fn select_live_frame_report() -> Report {
    let mut report = command(0x20);
    report[8] = LIVE_PAGE_COUNT as u8;
    report
}

/// Split a 512-byte live frame into the eight data reports.
pub fn live_frame_pages(frame: &[u8; LIVE_FRAME_LEN]) -> [Report; LIVE_PAGE_COUNT] {
    std::array::from_fn(|page| {
        let mut report = [0; REPORT_LEN];
        let start = page * REPORT_LEN;
        report.copy_from_slice(&frame[start..start + REPORT_LEN]);
        report
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_defined_mode_payload_has_brightness_and_trailer() {
        let report = user_defined_lighting_payload(9);
        assert_eq!(report[0], USER_DEFINED_MODE);
        assert_eq!(report[9], 5);
        assert_eq!(&report[14..16], &TRAILER);
        assert!(report[16..].iter().all(|b| *b == 0));
        assert_eq!(&select_lighting_report()[..2], &[0x04, 0x13]);
        assert_eq!(select_lighting_report()[8], 1);
    }

    #[test]
    fn acknowledgement_parser_checks_opcode_and_status() {
        let sent = select_key_colours_report();
        let mut reply = [0; REPORT_LEN];
        reply[1] = 0x23;
        reply[3] = 1;
        assert!(acknowledgement_matches(&sent, &reply));
        reply[1] = 0x13;
        assert!(!acknowledgement_matches(&sent, &reply));
        reply[1] = 0x23;
        reply[3] = 0;
        assert!(!acknowledgement_matches(&sent, &reply));
    }

    #[test]
    fn reply_normalizer_accepts_either_report_id_convention() {
        let payload = begin_report();
        assert_eq!(normalize_feature_reply(&payload).unwrap(), &payload);
        let wrapped = hidapi_feature_buffer(&payload);
        assert_eq!(normalize_feature_reply(&wrapped).unwrap(), &payload);
        assert!(normalize_feature_reply(&[0; REPORT_LEN + 1]).is_some());
        assert!(normalize_feature_reply(&[0; REPORT_LEN - 1]).is_none());
    }

    #[test]
    fn live_clock_payload_is_bounded_and_has_trailer() {
        let report = live_clock_page(LiveClock {
            year_since_2000: 300,
            month: 13,
            day: 0,
            hour: 25,
            minute: 90,
            second: 90,
            weekday: 9,
        });
        assert_eq!(&report[..11], &[0, 1, 0x5a, 255, 12, 1, 23, 59, 59, 0, 6]);
        assert_eq!(&report[REPORT_LEN - 2..], &TRAILER);
        let begin = live_begin_reports(LiveClock {
            year_since_2000: 26, month: 12, day: 25, hour: 11, minute: 0, second: 0, weekday: 5
        });
        assert_eq!(&begin[0][..2], &[0x04, 0x18]);
        assert_eq!(&begin[1][..2], &[0x04, 0x28]);
        assert_eq!(begin[1][8], 1);
        assert_eq!(&begin[3][..2], &[0x04, 0x02]);
    }

    #[test]
    fn live_selector_declares_exactly_eight_pages() {
        let report = select_live_frame_report();
        assert_eq!(&report[..2], &[0x04, 0x20]);
        assert_eq!(report[8], LIVE_PAGE_COUNT as u8);
    }

    #[test]
    fn live_led_order_has_82_unique_indices_and_arrows_at_the_end() {
        let mut sorted = LIVE_LED_ORDER.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), LIVE_LED_ORDER.len());
        assert_eq!(&LIVE_LED_ORDER[LIVE_LED_ORDER.len() - 3..], &[99, 100, 102]);
        assert_eq!(&LIVE_LED_ORDER[LIVE_LED_ORDER.len() - 5..LIVE_LED_ORDER.len() - 3], &[97, 98]);
    }

    #[test]
    fn live_frame_uses_vendor_order_and_zero_fills_unused_records() {
        let frame = build_live_frame(&[(1, [10, 20, 30]), (102, [40, 50, 60])]).unwrap();
        assert_eq!(&frame[..4], &[1, 10, 20, 30]);
        let last = LIVE_LED_ORDER.len() - 1;
        assert_eq!(&frame[last * 4..last * 4 + 4], &[102, 40, 50, 60]);
        assert!(frame[LIVE_LED_ORDER.len() * 4..].iter().all(|b| *b == 0));
        let pages = live_frame_pages(&frame);
        assert_eq!(&pages[7][62..64], &[0, 0]);
    }

    #[test]
    fn live_frame_rejects_indices_without_a_live_slot() {
        assert_eq!(
            build_live_frame(&[(14, [1, 2, 3])]),
            Err(BuildError::LedOutOfRange(14))
        );
        assert_eq!(
            build_live_frame(&[(1, [1, 2, 3]), (1, [4, 5, 6])]),
            Err(BuildError::DuplicateLed(1))
        );
    }

    #[test]
    fn command_reports_have_the_expected_opcode_and_zero_padding() {
        let begin = begin_report();
        assert_eq!(&begin[..2], &[0x04, 0x18]);
        assert!(begin[2..].iter().all(|b| *b == 0));

        let select = select_key_colours_report();
        assert_eq!(&select[..2], &[0x04, 0x23]);
        assert_eq!(select[8], 9);
        assert!(select[9..].iter().all(|b| *b == 0));

        assert_eq!(&apply_report()[..2], &[0x04, 0x02]);
        assert_eq!(&save_report()[..2], &[0x04, 0xf0]);
    }

    #[test]
    fn hidapi_buffer_has_zero_report_id_prefix() {
        let payload = begin_report();
        let buffer = hidapi_feature_buffer(&payload);
        assert_eq!(buffer.len(), 65);
        assert_eq!(buffer[0], 0);
        assert_eq!(&buffer[1..3], &[0x04, 0x18]);
    }

    #[test]
    fn colour_table_uses_indexed_rgba_records_and_trailer() {
        let table = build_key_colour_table(&[
            (1, [0x11, 0x22, 0x33]),
            (103, [0xaa, 0xbb, 0xcc]),
        ])
        .unwrap();

        assert_eq!(&table[4..8], &[1, 0x11, 0x22, 0x33]);
        assert_eq!(&table[103 * 4..103 * 4 + 4], &[103, 0xaa, 0xbb, 0xcc]);
        assert_eq!(&table[8..12], &[0, 0, 0, 0]);
        assert_eq!(&table[KEY_TABLE_LEN - 2..], &TRAILER);
    }

    #[test]
    fn table_rejects_invalid_and_duplicate_indices() {
        assert_eq!(
            build_key_colour_table(&[(0, [1, 2, 3])]),
            Err(BuildError::LedOutOfRange(0))
        );
        assert_eq!(
            build_key_colour_table(&[(143, [1, 2, 3])]),
            Err(BuildError::LedOutOfRange(143))
        );
        assert_eq!(
            build_key_colour_table(&[(1, [1, 2, 3]), (1, [4, 5, 6])]),
            Err(BuildError::DuplicateLed(1))
        );
    }

    #[test]
    fn write_sequence_is_nine_data_pages_and_does_not_save_flash() {
        let reports = key_colour_write_reports(&[(1, [255, 0, 0])]).unwrap();
        assert_eq!(reports.len(), 2 + KEY_TABLE_PAGES + 1);
        assert_eq!(&reports[0][..2], &[0x04, 0x18]);
        assert_eq!(&reports[1][..2], &[0x04, 0x23]);
        assert!(reports[2..11].iter().all(|r| r.len() == REPORT_LEN));
        assert_eq!(&reports[11][..2], &[0x04, 0x02]);
        assert!(!reports.iter().any(|r| r[1] == 0xf0));
    }

    #[test]
    fn pages_preserve_exact_table_bytes() {
        let table = build_key_colour_table(&[(1, [7, 8, 9])]).unwrap();
        let pages = key_colour_pages(&table);
        assert_eq!(&pages[0][4..8], &[1, 7, 8, 9]);
        assert_eq!(&pages[8][62..64], &TRAILER);
    }
}
