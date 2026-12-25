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

#[cfg(test)]
mod tests {
    use super::*;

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
