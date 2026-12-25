//! One native AULA keyboard, whichever supported link or family is attached.
//!
//! The F75, its 2.4 GHz receiver, and the wired SONiX F75 Max are separate
//! devices or protocol families, so each has a distinct driver. Callers that
//! just want "the keyboard" should not have to care which.

use crate::color::ChannelOrder;
use crate::device::{DeviceId, Frame, KeyPos, Link, RgbDevice};
use crate::dongle::{self, Dongle};
use crate::f75::F75;
use crate::f75_max::F75Max;
use crate::transport::{self, Choice, DeviceCandidate, ScanOptions};
use crate::{Error, Result};

/// A keyboard on either link.
pub enum Keyboard {
    Wired(F75),
    Wireless(Dongle),
    F75Max(F75Max),
}

impl Keyboard {
    /// Every supported native keyboard reachable right now.
    ///
    /// F75 candidates are read-only protocol-probed, receivers are matched by
    /// their separate USB identity, and F75 Max is matched by its exact
    /// descriptor usage page. F75 Max discovery is disabled by default.
    pub fn discover(opts: &ScanOptions) -> Result<Vec<DeviceCandidate>> {
        let mut found = F75::discover(opts)?;
        found.extend(dongle::discover(&opts.allow)?);
        found.extend(F75Max::discover(opts)?);
        Ok(found)
    }

    pub fn open_candidate(c: &DeviceCandidate, order: ChannelOrder) -> Result<Self> {
        if c.id == DeviceId::new(crate::f75_max::VENDOR_ID, crate::f75_max::PRODUCT_ID) {
            return F75Max::open_candidate(c).map(Keyboard::F75Max);
        }
        match c.link {
            Link::Dongle => Dongle::open_candidate(c).map(Keyboard::Wireless),
            _ => F75::open_candidate(c, order).map(Keyboard::Wired),
        }
    }

    /// Open the best keyboard available: wired first, then a receiver.
    pub fn open_best(opts: &ScanOptions) -> Result<Self> {
        let found = Self::discover(opts)?;
        match transport::choose(&found, None) {
            Choice::Use(i) => Self::open_candidate(&found[i], ChannelOrder::Rgb),
            _ => Err(Error::NotFound {
                searched: crate::f75::protocol::KNOWN.len()
                    + dongle::KNOWN.len()
                    + opts.allow.len()
                    + (if opts.enable_f75_max { 1 } else { 0 }),
            }),
        }
    }

    /// Open one specific keyboard, by id.
    pub fn open_id(id: DeviceId, opts: &ScanOptions) -> Result<Self> {
        let found = Self::discover(opts)?;
        match transport::choose(&found, Some(id)) {
            Choice::Use(i) => Self::open_candidate(&found[i], ChannelOrder::Rgb),
            _ => Err(Error::NotFound {
                searched: crate::f75::protocol::KNOWN.len()
                    + dongle::KNOWN.len()
                    + opts.allow.len()
                    + (if opts.enable_f75_max { 1 } else { 0 }),
            }),
        }
    }

    pub fn id(&self) -> DeviceId {
        match self {
            Keyboard::Wired(k) => k.id(),
            Keyboard::Wireless(k) => k.id(),
            Keyboard::F75Max(k) => k.id(),
        }
    }

    pub fn link(&self) -> Link {
        match self {
            Keyboard::Wired(k) => k.link(),
            Keyboard::Wireless(_) => Link::Dongle,
            Keyboard::F75Max(k) => k.link(),
        }
    }

    pub fn hid_path(&self) -> &str {
        match self {
            Keyboard::Wired(k) => k.hid_path(),
            Keyboard::Wireless(k) => k.hid_path(),
            Keyboard::F75Max(k) => k.hid_path(),
        }
    }

    /// Whether this keyboard will accept a lighting-mode change.
    ///
    /// Receiver configuration writes are disabled after reports of incorrect
    /// native effects and sustained typing unresponsiveness.
    pub fn can_change_mode(&self) -> bool {
        match self {
            Keyboard::Wired(k) => k.can_change_mode(),
            Keyboard::Wireless(_) => false,
            Keyboard::F75Max(_) => true,
        }
    }
}

impl RgbDevice for Keyboard {
    fn name(&self) -> &str {
        match self {
            Keyboard::Wired(k) => k.name(),
            Keyboard::Wireless(k) => k.name(),
            Keyboard::F75Max(k) => k.name(),
        }
    }

    fn led_count(&self) -> usize {
        match self {
            Keyboard::Wired(k) => k.led_count(),
            Keyboard::Wireless(k) => k.led_count(),
            Keyboard::F75Max(k) => k.led_count(),
        }
    }

    fn layout(&self) -> &[KeyPos] {
        match self {
            Keyboard::Wired(k) => k.layout(),
            Keyboard::Wireless(k) => k.layout(),
            Keyboard::F75Max(k) => k.layout(),
        }
    }

    fn max_fps(&self) -> u32 {
        match self {
            Keyboard::Wired(k) => k.max_fps(),
            Keyboard::Wireless(k) => k.max_fps(),
            Keyboard::F75Max(k) => k.max_fps(),
        }
    }

    fn ensure_per_key_mode(&mut self) -> Result<bool> {
        match self {
            Keyboard::Wired(k) => k.ensure_per_key_mode(),
            Keyboard::Wireless(k) => k.ensure_per_key_mode(),
            Keyboard::F75Max(k) => k.ensure_per_key_mode(),
        }
    }

    fn set_static(&mut self, frame: &Frame) -> Result<()> {
        match self {
            Keyboard::Wired(k) => k.set_static(frame),
            Keyboard::Wireless(k) => k.set_static(frame),
            Keyboard::F75Max(k) => k.set_static(frame),
        }
    }

    fn stream(&mut self, frame: &Frame) -> Result<()> {
        match self {
            Keyboard::Wired(k) => k.stream(frame),
            Keyboard::Wireless(k) => k.stream(frame),
            Keyboard::F75Max(k) => k.stream(frame),
        }
    }

    fn set_max_fps(&mut self, fps: u32) {
        match self {
            Keyboard::Wired(k) => k.set_max_fps(fps),
            Keyboard::Wireless(k) => k.set_max_fps(fps),
            Keyboard::F75Max(k) => k.set_max_fps(fps),
        }
    }
}
