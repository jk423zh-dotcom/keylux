//! IDs that must be excluded from the legacy F75/receiver protocol families.
use crate::DeviceId;

/// Reported in issue #17; not confirmed to understand Sinowealth F75 commands.
pub const F75_WIRED_UNVERIFIED: DeviceId = DeviceId::new(0x1a2c, 0x9407);
/// Wired SONiX F75 Max identity. This ID must never be passed to either the
/// legacy wired F75 protocol or the F75 receiver protocol.
pub const F75_MAX_WIRED: DeviceId = DeviceId::new(0x0c45, 0x800a);
/// Separate F75 Max 2.4 GHz receiver; its 32-byte SONiX protocol is not yet ported.
pub const F75_MAX_DONGLE: DeviceId = DeviceId::new(0x05ac, 0x024f);

/// Why a USB ID must not be opened by the legacy F75 or receiver transports.
/// The wired F75 Max is intentionally listed here even though it has its own
/// dedicated driver, so old protocol discovery can never claim it accidentally.
pub fn unsupported_reason(id: DeviceId) -> Option<&'static str> {
    if id == F75_WIRED_UNVERIFIED {
        Some(
            "AULA F75 Wired variant (1a2c:9407) detected. Its lighting protocol is not yet supported; \
             per-key colors and animations are unavailable. Run `keylux diagnose --device 1a2c:9407` \
             and see docs/F75-WIRED.md (issue #17).",
        )
    } else if id == F75_MAX_WIRED {
        Some(
            "AULA F75 Max (0c45:800a) uses a separate SONiX protocol. Do not open it with the legacy \
             F75 or receiver transport; use the dedicated wired F75 Max driver.",
        )
    } else if id == F75_MAX_DONGLE {
        Some(
            "AULA F75 Max 2.4 GHz receiver (05ac:024f) uses a separate 32-byte SONiX protocol. \
             Receiver lighting control is not yet supported; connect the keyboard over USB-C \
             and enable the wired F75 Max driver instead.",
        )
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_variant_is_distinct_from_supported_hardware() {
        assert!(unsupported_reason(F75_WIRED_UNVERIFIED).is_some());
        assert!(unsupported_reason(F75_MAX_WIRED).is_some());
        assert!(unsupported_reason(F75_MAX_DONGLE).is_some());
        assert!(unsupported_reason(crate::f75::protocol::WIRED).is_none());
        assert!(unsupported_reason(DeviceId::new(0x1a2c, 0x9408)).is_none());
    }
}
