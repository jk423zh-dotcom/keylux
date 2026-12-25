//! AULA F75 Max (SONiX) USB-C protocol primitives.
//!
//! This is deliberately separate from `f75`: the F75 Max uses VID:PID
//! `0c45:800a`, 64-byte unnumbered HID reports, and a different command set.
//! Packet builders are pure and unit-testable. The explicit USB driver selects
//! only the descriptor-matched lighting collection; merely discovering or
//! opening it does not send reports.
//!
//! Wire details are based on the public Aula-Control F75 Max protocol
//! implementation.

use crate::color::Rgb;
use crate::device::{DeviceId, Frame, KeyPos, Link, RgbDevice};
use crate::transport::{DeviceCandidate, ScanOptions};
use crate::{Error, Result};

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
pub const ACK_POLL_MS: u64 = 15;
pub const LIVE_MAX_PACE: u32 = 4;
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
    #[error("LED index {0} is outside the valid F75 Max table or live-frame slots")]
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

/// Build the mode-selection sequence. With `persist_to_flash = false`,
/// the last report is APPLY and no flash-save command is included.
pub fn user_defined_mode_write_reports(
    brightness: u8,
    persist_to_flash: bool,
) -> Vec<Report> {
    let mut reports = vec![
        begin_report(),
        select_lighting_report(),
        user_defined_lighting_payload(brightness),
        apply_report(),
    ];
    if persist_to_flash {
        reports.push(save_report());
    }
    reports
}

/// Build the 576-byte indexed colour table. Each record is
/// `[LED index, red, green, blue]` at offset `index * 4`; unused records
/// remain zero. The final two bytes are the required AA 55 trailer.
pub fn build_key_colour_table(
    colours: &[(u8, [u8; 3])],
) -> std::result::Result<[u8; KEY_TABLE_LEN], BuildError> {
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
) -> std::result::Result<Vec<Report>, BuildError> {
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
    /// for every apply command in the combined mode-and-colour operation. The
    /// vendor client treats a missing apply acknowledgement as soft/unconfirmed
    /// because the device may be busy.
    pub apply_acknowledged: bool,
    /// Whether all requested flash-save reports were sent, one for each
    /// acknowledged configuration block. The keyboard does not acknowledge
    /// these reports, so this does not verify that data was stored.
    pub save_report_sent: bool,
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

    /// Open one already-discovered candidate path. The transport rechecks
    /// its VID/PID and descriptor, so stale paths fail closed.
    pub fn open_candidate(candidate: &DeviceCandidate) -> Result<Self> {
        let id = DeviceId::new(VENDOR_ID, PRODUCT_ID);
        if candidate.id != id || candidate.link != Link::Wired {
            return Err(Error::UnsupportedHardware(
                "candidate is not the wired AULA F75 Max (0c45:800a)",
            ));
        }
        let io = crate::transport::Transport::open_usage_collection_path(
            &candidate.path,
            id,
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

    /// Select user-defined/per-key mode. The optional flash-save report is
    /// separate and is sent only when `persist_to_flash` is true.
    pub fn set_user_defined_mode(&self, brightness: u8, persist_to_flash: bool) -> Result<bool> {
        let reports = user_defined_mode_write_reports(brightness, persist_to_flash);
        self.send_checked(&reports[0], ReplyKind::Ack, false, "begin lighting update")?;
        self.send_checked(&reports[1], ReplyKind::Ack, false, "select lighting block")?;
        self.send_only(&reports[2])?;
        let applied = self.send_checked(
            &reports[3],
            ReplyKind::Ack,
            true,
            "apply user-defined mode",
        )?;
        if should_send_flash_save(persist_to_flash, applied) {
            self.send_only(&reports[4])?;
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
        if should_send_flash_save(persist_to_flash, applied) {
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
        // The vendor saves these two configuration blocks separately:
        // mode is applied and saved first, then the per-key table is applied
        // and saved. Each flash command is sent only after its own apply ACK.
        let mode_ack = self.set_user_defined_mode(5, persist_to_flash)?;
        if !mode_ack {
            return Ok(ApplyResult {
                apply_acknowledged: false,
                save_report_sent: false,
            });
        }
        let colours_ack = self.set_key_colours(colours, persist_to_flash)?;
        Ok(ApplyResult {
            apply_acknowledged: mode_ack && colours_ack,
            save_report_sent: all_flash_saves_sent(persist_to_flash, mode_ack, colours_ack),
        })
    }

    /// Start the vendor's live-frame mode with caller-supplied local clock
    /// fields. This writes reports but never saves them to flash.
    pub fn start_live(&self, clock: LiveClock) -> Result<()> {
        self.start_live_with_pace(clock, 1)
    }

    fn start_live_with_pace(&self, clock: LiveClock, pace: u32) -> Result<()> {
        let pace = pace.clamp(1, LIVE_MAX_PACE);
        for report in live_begin_reports(clock) {
            self.io.send(&hidapi_feature_buffer(&report))?;
            std::thread::sleep(std::time::Duration::from_millis(live_delay_ms(7, pace)));
            // Live initialisation replies are not protocol acknowledgements.
            let _ = self.io.receive();
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        Ok(())
    }

    /// Send one volatile live frame. The protocol has a separate 8-page path;
    /// it must never be confused with the 9-page persistent colour table.
    pub fn stream_live_frame(&self, frame: &[u8; LIVE_FRAME_LEN]) -> Result<()> {
        self.stream_live_frame_with_pace(frame, 1)
    }

    fn stream_live_frame_with_pace(
        &self,
        frame: &[u8; LIVE_FRAME_LEN],
        pace: u32,
    ) -> Result<()> {
        let pace = pace.clamp(1, LIVE_MAX_PACE);
        let command = select_live_frame_report();
        self.io.send(&hidapi_feature_buffer(&command))?;
        std::thread::sleep(std::time::Duration::from_millis(live_delay_ms(7, pace)));
        let _ = self.io.receive();

        for page in live_frame_pages(frame) {
            self.io.send(&hidapi_feature_buffer(&page))?;
            std::thread::sleep(std::time::Duration::from_millis(live_delay_ms(3, pace)));
        }

        std::thread::sleep(std::time::Duration::from_millis(live_delay_ms(6, pace)));
        let apply = apply_report();
        self.io.send(&hidapi_feature_buffer(&apply))?;
        std::thread::sleep(std::time::Duration::from_millis(live_delay_ms(7, pace)));
        let _ = self.io.receive();
        Ok(())
    }

    fn send_only(&self, payload: &Report) -> Result<()> {
        // The next report (if any) owns the next 35 ms pre-send delay.
        // Do not add a second post-send pause here: the vendor step runner
        // waits once before each report, including fire-and-forget payloads.
        std::thread::sleep(std::time::Duration::from_millis(REPORT_GAP_MS));
        self.io.send(&hidapi_feature_buffer(payload))?;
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
        // The reference uses max(report delay, 15 ms) between reply polls.
        let poll_ms = REPORT_GAP_MS.max(ACK_POLL_MS);
        let mut last_reply: Option<Vec<u8>> = None;
        loop {
            std::thread::sleep(Duration::from_millis(poll_ms));
            match self.io.receive() {
                Ok(raw) => {
                    if let Some(reply) = normalize_feature_reply(&raw) {
                        let matches = match kind {
                            ReplyKind::Ack => acknowledgement_matches(payload, reply),
                            ReplyKind::Echo => reply == &payload[..],
                        };
                        if matches {
                            return Ok(true);
                        }
                        last_reply = Some(reply.to_vec());
                    } else {
                        last_reply = None;
                    }
                }
                Err(_) => {
                    // The vendor client retries GET_FEATURE until its bounded
                    // acknowledgement window expires; transient read failures
                    // are handled the same way here. Its final failed read is
                    // still a link failure, even for a soft apply acknowledgement.
                    last_reply = None;
                }
            }
            if Instant::now() >= deadline {
                // The reference client treats a missing final GET_FEATURE
                // response as a broken link even for soft apply. Only a
                // structurally valid but non-accepting reply is unconfirmed.
                if soft && last_reply.is_some() {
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
        4..=REPORT_LEN => Some(raw),
        HIDAPI_BUFFER_LEN if raw.first() == Some(&0) => Some(&raw[1..]),
        _ => None,
    }
}

/// The documented command acknowledgement has the same opcode as the sent
/// command and byte 3 set to 0x01. The reference driver accepts any reply long
/// enough to contain byte 3; data-page echo checks still require all 64 bytes.
pub fn acknowledgement_matches(sent: &Report, reply: &[u8]) -> bool {
    reply.len() > 3 && reply[1] == sent[1] && reply[3] == 0x01
}

fn live_delay_ms(base_ms: u64, pace: u32) -> u64 {
    base_ms.saturating_mul(u64::from(pace.clamp(1, LIVE_MAX_PACE)))
}

/// Lower-bound time spent in one live-frame transfer, excluding HID call
/// latency. The app's requested frame period cannot be shorter than this.
fn live_frame_transfer_ms(pace: u32) -> u64 {
    live_delay_ms(7, pace)
        + (LIVE_PAGE_COUNT as u64 * live_delay_ms(3, pace))
        + live_delay_ms(6, pace)
        + live_delay_ms(7, pace)
}

fn effective_frame_period_ms(min_gap: std::time::Duration, pace: u32) -> u64 {
    let min_gap_ms = min_gap
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    min_gap_ms.max(live_frame_transfer_ms(pace)).max(1)
}

fn should_send_flash_save(persist_to_flash: bool, apply_acknowledged: bool) -> bool {
    persist_to_flash && apply_acknowledged
}

fn all_flash_saves_sent(
    persist_to_flash: bool,
    mode_apply_acknowledged: bool,
    colours_apply_acknowledged: bool,
) -> bool {
    should_send_flash_save(persist_to_flash, mode_apply_acknowledged)
        && should_send_flash_save(persist_to_flash, colours_apply_acknowledged)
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
) -> std::result::Result<[u8; LIVE_FRAME_LEN], BuildError> {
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
        let rgb = colours
            .iter()
            .find(|(index, _)| *index == led)
            .map(|(_, rgb)| *rgb)
            .unwrap_or([0; 3]);
        let offset = slot * 4;
        frame[offset..offset + 4].copy_from_slice(&[led, rgb[0], rgb[1], rgb[2]]);
    }
    Ok(frame)
}

impl LiveClock {
    /// Current UTC time, converted without adding a platform-specific clock
    /// dependency. The F75 Max stores a wall-clock value; this driver uses UTC
    /// consistently because a portable local-time API is not available here.
    pub fn now_utc() -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};

        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self::from_unix_seconds(seconds)
    }

    fn from_unix_seconds(seconds: u64) -> Self {
        let days = seconds / 86_400;
        let day_seconds = seconds % 86_400;

        // Gregorian civil date from days since 1970-01-01 (UTC).
        let z = days as i64 + 719_468;
        let era = z / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let mut year = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = mp + if mp < 10 { 3 } else { -9 };
        if month <= 2 {
            year += 1;
        }

        Self {
            year_since_2000: year.saturating_sub(2000).clamp(0, 255) as u16,
            month: month as u8,
            day: day as u8,
            hour: (day_seconds / 3_600) as u8,
            minute: ((day_seconds % 3_600) / 60) as u8,
            second: (day_seconds % 60) as u8,
            weekday: ((days + 4) % 7) as u8,
        }
    }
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
/// the timestamp supplied by the caller; this function does not read the system clock.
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


/// Native F75 Max implementation of Keylux's generic RGB-device interface.
///
/// Discovery is opt-in through `ScanOptions::enable_f75_max`. Opening this
/// type is not sufficient to write; the app only reaches the driver after the
/// user enables F75 Max support. Generic connection setup is write-free;
/// animation uses the separate volatile live-frame protocol.
pub struct F75Max {
    io: F75MaxUsb,
    layout: Vec<KeyPos>,
    name: String,
    live_started: bool,
    last_frame: Option<Frame>,
    live_pace: u32,
    last_stream: Option<std::time::Instant>,
    min_gap: std::time::Duration,
}

impl F75Max {
    pub const MODEL: &'static str = "AULA F75 Max";
    pub const LED_COUNT: usize = 122;
    pub const MAX_FPS: u32 = 20;
    pub const MIN_FRAME_GAP_MS: u64 = 50;
    pub const KEEPALIVE_MS: u64 = 500;

    /// Descriptor-only scan. It does not open the interface or write reports.
    pub fn discover(opts: &ScanOptions) -> Result<Vec<DeviceCandidate>> {
        if !opts.enable_f75_max {
            return Ok(Vec::new());
        }
        match crate::transport::discover_usage_collections(
            DeviceId::new(VENDOR_ID, PRODUCT_ID),
            USAGE_PAGE,
            USAGE,
            Self::MODEL,
            Link::Wired,
        ) {
            // The app's picker identifies native devices by VID:PID. Refuse
            // ambiguous duplicate Max units here, but don't hide other native
            // keyboards; backend::unsupported_warnings reports the reason.
            Err(Error::AmbiguousHidCollection { .. }) => Ok(Vec::new()),
            result => result,
        }
    }

    fn with_io(io: F75MaxUsb) -> Self {
        Self {
            io,
            layout: f75_max_layout(),
            name: format!("{} ({})", Self::MODEL, Link::Wired.suffix()),
            live_started: false,
            last_frame: None,
            live_pace: 1,
            last_stream: None,
            min_gap: std::time::Duration::from_millis(Self::MIN_FRAME_GAP_MS),
        }
    }

    pub fn open() -> Result<Self> {
        Ok(Self::with_io(F75MaxUsb::open()?))
    }

    pub fn open_candidate(candidate: &DeviceCandidate) -> Result<Self> {
        Ok(Self::with_io(F75MaxUsb::open_candidate(candidate)?))
    }

    pub fn id(&self) -> DeviceId {
        DeviceId::new(VENDOR_ID, PRODUCT_ID)
    }

    pub fn link(&self) -> Link {
        Link::Wired
    }

    pub fn hid_path(&self) -> &str {
        self.io.hid_path()
    }

    fn key_frame_colours(&self, frame: &Frame) -> Vec<(u8, [u8; 3])> {
        f75_max_key_frame_colours(&self.layout, frame)
    }

    fn live_frame_colours(&self, frame: &Frame) -> Vec<(u8, [u8; 3])> {
        f75_max_live_frame_colours(&self.layout, frame)
    }

    fn respect_frame_gap(&self) {
        if let Some(last) = self.last_stream {
            let elapsed = last.elapsed();
            if elapsed < self.min_gap {
                std::thread::sleep(self.min_gap - elapsed);
            }
        }
    }
}

impl RgbDevice for F75Max {
    fn name(&self) -> &str {
        &self.name
    }

    fn led_count(&self) -> usize {
        Self::LED_COUNT
    }

    fn layout(&self) -> &[KeyPos] {
        &self.layout
    }

    fn max_fps(&self) -> u32 {
        (1_000 / effective_frame_period_ms(self.min_gap, self.live_pace)).max(1) as u32
    }

    fn ensure_per_key_mode(&mut self) -> Result<bool> {
        // The F75 Max has a separate volatile live-frame protocol (04 20).
        // Unlike static per-key colours, it does not require switching the
        // keyboard's normal lighting mode or touching its stored colour table.
        // This hook is called automatically by the generic engine on connect,
        // so keep it read/write-free. set_static() performs the explicit
        // persistent user-defined mode change when the user saves a still.
        Ok(false)
    }

    fn set_static(&mut self, frame: &Frame) -> Result<()> {
        if frame.len() != self.led_count() {
            return Err(Error::F75MaxProtocol(format!(
                "frame has {} LEDs; F75 Max expects {}",
                frame.len(),
                self.led_count()
            )));
        }
        // A static-mode command invalidates the current live session even if
        // a later acknowledgement or flash-save step fails. The next animation
        // must run the four-report live initialisation again.
        self.live_started = false;
        self.live_pace = 1;
        self.last_frame = None;
        let result = self
            .io
            .set_per_key_colours(&self.key_frame_colours(frame), true)?;
        if !result.apply_acknowledged || !result.save_report_sent {
            return Err(Error::F75MaxProtocol(
                "the keyboard did not confirm every static apply step, so Keylux did not send all flash-save commands".into(),
            ));
        }
        Ok(())
    }

    fn stream(&mut self, frame: &Frame) -> Result<()> {
        if frame.len() != self.led_count() {
            return Err(Error::F75MaxProtocol(format!(
                "frame has {} LEDs; F75 Max expects {}",
                frame.len(),
                self.led_count()
            )));
        }
        if self.last_frame.as_ref() == Some(frame)
            && self
                .last_stream
                .map(|last| last.elapsed().as_millis() < Self::KEEPALIVE_MS as u128)
                .unwrap_or(false)
        {
            return Ok(());
        }

        self.respect_frame_gap();
        if !self.live_started {
            if let Err(error) = self
                .io
                .start_live_with_pace(LiveClock::now_utc(), self.live_pace)
            {
                self.live_pace = (self.live_pace * 2).min(LIVE_MAX_PACE);
                return Err(error);
            }
            self.live_started = true;
        }
        let live = build_live_frame(&self.live_frame_colours(frame))
            .map_err(|e| Error::F75MaxProtocol(e.to_string()))?;
        // Pace frame starts, not frame ends: the 8-page transfer itself takes
        // roughly 50 ms at the vendor's documented delays. Measuring from the
        // end and sleeping another 50 ms would halve the actual frame rate.
        let frame_started = std::time::Instant::now();
        if let Err(error) = self.io.stream_live_frame_with_pace(&live, self.live_pace) {
            self.live_pace = (self.live_pace * 2).min(LIVE_MAX_PACE);
            return Err(error);
        }
        self.last_stream = Some(frame_started);
        self.last_frame = Some(frame.clone());
        Ok(())
    }

    fn set_max_fps(&mut self, fps: u32) {
        let fps = fps.clamp(1, Self::MAX_FPS);
        self.min_gap = std::time::Duration::from_millis(
            (1_000 / u64::from(fps)).max(Self::MIN_FRAME_GAP_MS),
        );
    }
}

fn f75_max_key_frame_colours(layout: &[KeyPos], frame: &Frame) -> Vec<(u8, [u8; 3])> {
    layout
        .iter()
        .map(|key| {
            let Rgb { r, g, b } = frame.get(key.led);
            (key.led as u8, [r, g, b])
        })
        .collect()
}

fn f75_max_live_frame_colours(layout: &[KeyPos], frame: &Frame) -> Vec<(u8, [u8; 3])> {
    let mut colours = f75_max_key_frame_colours(layout, frame);

    // Only the volatile live protocol has slots for the two non-key LEDs.
    for led in [97_usize, 98] {
        let Rgb { r, g, b } = frame.get(led);
        colours.push((led as u8, [r, g, b]));
    }
    colours
}

/// Geometry and LED indices from the vendor's F75 Max key layout. The two
/// non-key LEDs (97 and 98) are kept in the live-frame protocol but do not
/// have keyboard positions in the UI.
pub fn f75_max_layout() -> Vec<KeyPos> {
    let rows: Vec<Vec<(&str, u8, f32)>> = vec![
        vec![
            ("esc", 1, 1.0), ("f1", 2, 1.0), ("f2", 3, 1.0), ("f3", 4, 1.0),
            ("f4", 5, 1.0), ("f5", 6, 1.0), ("f6", 7, 1.0), ("f7", 8, 1.0),
            ("f8", 9, 1.0), ("f9", 10, 1.0), ("f10", 11, 1.0), ("f11", 12, 1.0),
            ("f12", 13, 1.0),
        ],
        vec![
            ("grave", 19, 1.0), ("1", 20, 1.0), ("2", 21, 1.0), ("3", 22, 1.0),
            ("4", 23, 1.0), ("5", 24, 1.0), ("6", 25, 1.0), ("7", 26, 1.0),
            ("8", 27, 1.0), ("9", 28, 1.0), ("0", 29, 1.0), ("minus", 30, 1.0),
            ("equal", 31, 1.0), ("backspace", 103, 2.0), ("delete", 119, 1.0),
        ],
        vec![
            ("tab", 37, 1.5), ("q", 38, 1.0), ("w", 39, 1.0), ("e", 40, 1.0),
            ("r", 41, 1.0), ("t", 42, 1.0), ("y", 43, 1.0), ("u", 44, 1.0),
            ("i", 45, 1.0), ("o", 46, 1.0), ("p", 47, 1.0), ("bracketleft", 48, 1.0),
            ("bracketright", 49, 1.0), ("backslash", 67, 1.5), ("pageup", 118, 1.0),
        ],
        vec![
            ("capslock", 55, 1.75), ("a", 56, 1.0), ("s", 57, 1.0), ("d", 58, 1.0),
            ("f", 59, 1.0), ("g", 60, 1.0), ("h", 61, 1.0), ("j", 62, 1.0),
            ("k", 63, 1.0), ("l", 64, 1.0), ("semicolon", 65, 1.0), ("quote", 66, 1.0),
            ("enter", 85, 2.25), ("pagedown", 121, 1.0),
        ],
        vec![
            ("shiftleft", 73, 2.25), ("z", 74, 1.0), ("x", 75, 1.0), ("c", 76, 1.0),
            ("v", 77, 1.0), ("b", 78, 1.0), ("n", 79, 1.0), ("m", 80, 1.0),
            ("comma", 81, 1.0), ("period", 82, 1.0), ("slash", 83, 1.0),
            ("shiftright", 84, 1.75), ("up", 101, 1.0), ("end", 120, 1.0),
        ],
        vec![
            ("ctrlleft", 91, 1.25), ("winleft", 92, 1.25), ("altleft", 93, 1.25),
            ("space", 94, 6.25), ("altright", 95, 1.25), ("fn", 96, 1.25),
            ("_", 0, 0.5), ("left", 99, 1.0), ("down", 100, 1.0), ("right", 102, 1.0),
        ],
    ];

    let mut layout = Vec::with_capacity(80);
    for (row, keys) in rows.iter().enumerate() {
        let mut x = 0.0_f32;
        for (name, led, width) in keys {
            if *led != 0 {
                layout.push(KeyPos {
                    name: (*name).to_string(),
                    row: row as u8,
                    x,
                    w: *width,
                    led: usize::from(*led),
                });
            }
            x += *width;
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f75_max_layout_has_eighty_unique_keys_with_correct_nav_gap() {
        let layout = f75_max_layout();
        assert_eq!(layout.len(), 80);
        let mut leds: Vec<_> = layout.iter().map(|key| key.led).collect();
        leds.sort_unstable();
        leds.dedup();
        assert_eq!(leds.len(), layout.len());
        let left = layout.iter().find(|key| key.name == "left").unwrap();
        let fn_key = layout.iter().find(|key| key.name == "fn").unwrap();
        assert!((left.x - (fn_key.x + fn_key.w + 0.5)).abs() < 0.001);
        assert_eq!(layout.iter().map(|key| key.led).max(), Some(121));
    }

    #[test]
    fn f75_max_open_refuses_non_wired_or_wrong_id_candidates_before_hid_access() {
        let receiver_candidate = DeviceCandidate {
            id: DeviceId::new(VENDOR_ID, PRODUCT_ID),
            link: Link::Dongle,
            model: F75Max::MODEL,
            path: "not-opened".into(),
            product: "AULA F75 Max".into(),
            confidence: crate::transport::Confidence::Known,
            confirmed: true,
        };
        assert!(matches!(
            F75Max::open_candidate(&receiver_candidate),
            Err(Error::UnsupportedHardware(_))
        ));

        let other_candidate = DeviceCandidate {
            id: DeviceId::new(0x258a, 0x010c),
            link: Link::Wired,
            model: F75Max::MODEL,
            path: "not-opened".into(),
            product: "Other AULA keyboard".into(),
            confidence: crate::transport::Confidence::Known,
            confirmed: true,
        };
        assert!(matches!(
            F75Max::open_candidate(&other_candidate),
            Err(Error::UnsupportedHardware(_))
        ));
    }

    #[test]
    fn f75_max_discovery_is_disabled_by_default_without_touching_hid() {
        assert!(F75Max::discover(&ScanOptions::default()).unwrap().is_empty());

        let mut opts = ScanOptions::default();
        opts.allow.extend([
            crate::compatibility::F75_MAX_WIRED,
            crate::compatibility::F75_MAX_DONGLE,
        ]);
        assert!(
            F75Max::discover(&opts).unwrap().is_empty(),
            "remembered IDs must not bypass the explicit F75 Max opt-in"
        );
    }

    #[test]
    fn live_frame_colour_mapping_includes_the_two_non_key_leds() {
        let layout = f75_max_layout();
        let frame = Frame::solid(F75Max::LED_COUNT, Rgb::new(12, 34, 56));
        let colours = f75_max_live_frame_colours(&layout, &frame);
        assert_eq!(colours.len(), 82);
        assert!(colours.contains(&(97, [12, 34, 56])));
        assert!(colours.contains(&(98, [12, 34, 56])));
    }

    #[test]
    fn utc_clock_conversion_handles_epoch_and_leap_years() {
        let epoch = LiveClock::from_unix_seconds(0);
        assert_eq!(epoch.year_since_2000, 0);
        assert_eq!((epoch.month, epoch.day, epoch.weekday), (1, 1, 4));

        let y2k = LiveClock::from_unix_seconds(946_684_800);
        assert_eq!(y2k.year_since_2000, 0);
        assert_eq!((y2k.month, y2k.day, y2k.weekday), (1, 1, 6));

        let leap_day = LiveClock::from_unix_seconds(1_709_164_800);
        assert_eq!(leap_day.year_since_2000, 24);
        assert_eq!((leap_day.month, leap_day.day, leap_day.weekday), (2, 29, 4));

        let new_year = LiveClock::from_unix_seconds(1_704_067_200);
        assert_eq!((new_year.year_since_2000, new_year.month, new_year.day), (24, 1, 1));
        assert_eq!(new_year.weekday, 1);
    }

    #[test]
    fn current_live_clock_is_in_valid_ranges() {
        let clock = LiveClock::now_utc();
        assert!(clock.year_since_2000 <= 255);
        assert!((1..=12).contains(&clock.month));
        assert!((1..=31).contains(&clock.day));
        assert!(clock.hour <= 23);
        assert!(clock.minute <= 59);
        assert!(clock.second <= 59);
        assert!(clock.weekday <= 6);
    }

    #[test]
    fn static_key_table_mapping_excludes_live_only_auxiliary_leds() {
        let layout = f75_max_layout();
        let frame = Frame::solid(F75Max::LED_COUNT, Rgb::WHITE);
        let colours = f75_max_key_frame_colours(&layout, &frame);
        assert_eq!(colours.len(), 80);
        assert!(!colours.iter().any(|(led, _)| *led == 97 || *led == 98));
    }

    #[test]
    fn live_mode_sequence_never_saves_flash_but_static_mode_sequence_does() {
        let volatile = user_defined_mode_write_reports(5, false);
        assert_eq!(volatile.len(), 4);
        assert_eq!(&volatile[0][..2], &[0x04, 0x18]);
        assert_eq!(&volatile[1][..2], &[0x04, 0x13]);
        assert_eq!(volatile[2][0], USER_DEFINED_MODE);
        assert_eq!(&volatile[3][..2], &[0x04, 0x02]);
        assert!(!volatile.iter().any(|report| report[1] == 0xf0));

        let persistent = user_defined_mode_write_reports(5, true);
        assert_eq!(persistent.len(), 5);
        assert_eq!(&persistent[4][..2], &[0x04, 0xf0]);
    }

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
    fn acknowledgement_accepts_short_valid_hid_replies() {
        let sent = select_lighting_report();
        let short = [0x00, 0x13, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert!(acknowledgement_matches(&sent, &short));
        assert!(!acknowledgement_matches(&sent, &short[..3]));
    }

    #[test]
    fn reply_normalizer_accepts_either_report_id_convention() {
        let payload = begin_report();
        assert_eq!(normalize_feature_reply(&payload).unwrap(), &payload);
        let wrapped = hidapi_feature_buffer(&payload);
        assert_eq!(normalize_feature_reply(&wrapped).unwrap(), &payload);
        assert!(normalize_feature_reply(&[0; REPORT_LEN + 1]).is_some());
        assert!(normalize_feature_reply(&[0; 9]).is_some());
        assert!(normalize_feature_reply(&[0; 3]).is_none());
        assert!(normalize_feature_reply(&[0; REPORT_LEN - 1]).is_some());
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
    fn live_start_does_not_select_or_save_the_normal_lighting_block() {
        let reports = live_begin_reports(LiveClock {
            year_since_2000: 26,
            month: 12,
            day: 25,
            hour: 12,
            minute: 0,
            second: 0,
            weekday: 5,
        });
        assert_eq!(reports.len(), 4);
        assert_eq!(&reports[0][..2], &[0x04, 0x18]);
        assert_eq!(&reports[1][..2], &[0x04, 0x28]);
        assert_eq!(&reports[3][..2], &[0x04, 0x02]);
        assert!(reports.iter().all(|r| !(r[0] == 0x04 && r[1] == 0x13)));
        assert!(reports.iter().all(|r| !(r[0] == 0x04 && r[1] == 0xf0)));
    }

    #[test]
    fn acknowledgement_polling_matches_vendor_minimum_and_report_pacing() {
        assert_eq!(ACK_POLL_MS, 15);
        assert_eq!(REPORT_GAP_MS.max(ACK_POLL_MS), 35);
    }

    #[test]
    fn flash_saves_require_explicit_intent_and_both_block_acknowledgements() {
        assert!(!all_flash_saves_sent(false, true, true));
        assert!(!all_flash_saves_sent(true, false, true));
        assert!(!all_flash_saves_sent(true, true, false));
        assert!(all_flash_saves_sent(true, true, true));
    }

    #[test]
    fn reported_live_fps_ceiling_includes_adaptive_transfer_pacing() {
        let min_gap = std::time::Duration::from_millis(50);
        assert_eq!(live_frame_transfer_ms(1), 44);
        assert_eq!(effective_frame_period_ms(min_gap, 1), 50);
        assert_eq!(effective_frame_period_ms(min_gap, 2), 88);
        assert_eq!(effective_frame_period_ms(min_gap, 4), 176);
        assert_eq!(1_000 / effective_frame_period_ms(min_gap, 1), 20);
        assert_eq!(1_000 / effective_frame_period_ms(min_gap, 2), 11);
        assert_eq!(1_000 / effective_frame_period_ms(min_gap, 4), 5);
    }

    #[test]
    fn live_delays_back_off_up_to_four_times_after_transport_errors() {
        assert_eq!(live_delay_ms(7, 1), 7);
        assert_eq!(live_delay_ms(3, 2), 6);
        assert_eq!(live_delay_ms(6, 4), 24);
        assert_eq!(live_delay_ms(7, 99), 28);
        assert_eq!(live_delay_ms(7, 0), 7);
    }

    #[test]
    fn live_selector_declares_exactly_eight_pages() {
        let report = select_live_frame_report();
        assert_eq!(&report[..2], &[0x04, 0x20]);
        assert_eq!(report[8], LIVE_PAGE_COUNT as u8);
    }

    #[test]
    fn every_layout_key_has_a_live_frame_slot() {
        let layout: Vec<u8> = f75_max_layout()
            .into_iter()
            .map(|key| key.led as u8)
            .collect();
        let mut live_keys: Vec<u8> = LIVE_LED_ORDER
            .iter()
            .copied()
            .filter(|led| *led != 97 && *led != 98)
            .collect();
        let mut layout_sorted = layout;
        layout_sorted.sort_unstable();
        live_keys.sort_unstable();
        assert_eq!(layout_sorted, live_keys);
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
