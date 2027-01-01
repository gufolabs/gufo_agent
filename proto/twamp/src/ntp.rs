// ---------------------------------------------------------------------
// NTP protocol utilities
// ---------------------------------------------------------------------
// Copyright (C) 2021-2027, Gufo Labs
// See LICENSE for details
// ---------------------------------------------------------------------
use std::fmt::Display;
use std::ops::Sub;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Clone, Copy, Eq, PartialOrd)]
pub struct NtpTimeStamp(u64);

pub struct NtpDuration(u64);

const NTP_OFFSET: u64 = 2_208_988_800;
const NTP_NANOS: u64 = 1_000_000_000;
const NTP_NANOS_HALF: u64 = 500_000_000;
const NTP_NANOS_SCALE: u64 = 4_294_967_296; // 2^32 / 1e9

/// Nanoseconds to the 32-bit NTP fractional part, fixed point with rounding.
///
/// Max of the product is (1e9 - 1) * 2^32 < u64::MAX, no overflow.
#[inline]
fn ntp_frac(nanos: u32) -> u64 {
    (nanos as u64 * NTP_NANOS_SCALE + NTP_NANOS_HALF) / NTP_NANOS
}

impl NtpTimeStamp {
    pub fn now() -> NtpTimeStamp {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before Unix epoch");
        NtpTimeStamp(((now.as_secs() + NTP_OFFSET) << 32) + ntp_frac(now.subsec_nanos()))
    }
    pub fn secs(&self) -> u32 {
        (self.0 >> 32) as u32
    }
    pub fn fracs(&self) -> u32 {
        (self.0 & 0xffffffff) as u32
    }
}

impl NtpDuration {
    pub fn num_nanoseconds(&self) -> u64 {
        (self.0 >> 32) * 1_000_000_000
            + (((self.0 & 0xffffffff) as u64 * NTP_NANOS + NTP_NANOS_SCALE / 2) / NTP_NANOS_SCALE)
    }
}

/// NTP time anchor.
///
/// Anchors a single wall-clock reading to a monotonic instant. All stamps derived
/// from the same anchor lie on one monotonic scale, so deltas between them carry
/// no clock-source noise. Deriving a stamp is a single `clock_gettime` read plus
/// one fixed-point addition, no per-call wall-clock reads.
pub struct NtpTimeAnchor {
    base: u64,
    inst: Instant,
}

impl NtpTimeAnchor {
    pub fn new() -> NtpTimeAnchor {
        NtpTimeAnchor {
            base: NtpTimeStamp::now().0,
            inst: Instant::now(),
        }
    }
    /// Current NTP time since the anchor
    #[inline]
    pub fn now(&self) -> NtpTimeStamp {
        let el: Duration = self.inst.elapsed();
        NtpTimeStamp(self.base + ((el.as_secs() << 32) + ntp_frac(el.subsec_nanos())))
    }
}

impl Sub for NtpTimeStamp {
    type Output = NtpDuration;

    fn sub(self, rhs: Self) -> Self::Output {
        NtpDuration(self.0 - rhs.0)
    }
}

impl Sub for NtpDuration {
    type Output = NtpDuration;

    fn sub(self, rhs: Self) -> Self::Output {
        NtpDuration(self.0 - rhs.0)
    }
}

impl From<u64> for NtpTimeStamp {
    fn from(value: u64) -> Self {
        NtpTimeStamp(value)
    }
}

impl From<NtpTimeStamp> for u64 {
    fn from(value: NtpTimeStamp) -> Self {
        value.0
    }
}

impl Display for NtpTimeStamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::{NtpTimeAnchor, NtpTimeStamp};

    // fn get_utc_timestamp() -> UtcDateTime {
    //     Utc.timestamp_millis_opt(1613124000500).unwrap()
    // }

    fn get_ntp_timestamp() -> NtpTimeStamp {
        NtpTimeStamp::from((3822112800 << 32) + 2147483647)
    }

    #[test]
    fn test_secs() {
        let ts = get_ntp_timestamp();
        assert_eq!(ts.secs(), 3822112800);
    }
    #[test]
    fn test_fracs() {
        let ts = get_ntp_timestamp();
        assert_eq!(ts.fracs(), 2147483647);
    }
    #[test]
    fn test_now_fixed_point() {
        let ts = NtpTimeStamp::now();
        // 2026-12-29 is ~4.04e9 NTP seconds, well inside u64
        assert!(ts.0 >> 32 > 4_000_000_000);
    }
    #[test]
    fn test_anchor() {
        let a = NtpTimeAnchor::new();
        let t0 = a.now();
        let t1 = a.now();
        // Monotonic and bounded by a generous slack for this test
        assert!(t0 <= t1);
        let diff = t1 - t0;
        assert!(diff.num_nanoseconds() < 1_000_000);
        // Anchor must track the wall clock
        let wall = NtpTimeStamp::now();
        let delta = if wall >= t0 { wall - t0 } else { t0 - wall };
        assert!(delta.num_nanoseconds() < 1_000_000);
    }
}
