//! Values that flags and configuration files have in common, with the range of each.

#![forbid(unsafe_code)]

use cdppool_core::MAX_PIXELS;
use std::time::Duration;

/// Why a value cannot be used, to be read after its name.
pub(crate) type Wrong = String;

/// Width or height of the window in CSS pixels.
pub(crate) fn edge(value: u64) -> Result<u32, Wrong> {
    within(value, 16, MAX_PIXELS)
}

/// The height of a picture in device pixels.
pub(crate) fn page_height(value: u64) -> Result<u32, Wrong> {
    within(value, 256, MAX_PIXELS)
}

pub(crate) fn scale(value: f64) -> Result<f64, Wrong> {
    if (0.25..=8.0).contains(&value) {
        Ok(value)
    } else {
        Err("takes a number from 0.25 to 8".to_owned())
    }
}

/// Seconds for a whole command.
pub(crate) fn timeout(seconds: f64) -> Result<Duration, Wrong> {
    if (0.1..=600.0).contains(&seconds) {
        Ok(Duration::from_secs_f64(seconds))
    } else {
        Err("takes seconds, from 0.1 to 600".to_owned())
    }
}

/// Minutes until an unused browser ends.
pub(crate) fn idle(minutes: f64) -> Result<Duration, Wrong> {
    if (0.01..=1440.0).contains(&minutes) {
        Ok(Duration::from_secs_f64(minutes * 60.0))
    } else {
        Err("takes minutes, from 0.01 to 1440".to_owned())
    }
}

/// Milliseconds after the page has loaded.
pub(crate) fn wait(value: u64) -> Result<Duration, Wrong> {
    within(value, 0, 60_000).map(|ms| Duration::from_millis(ms.into()))
}

fn within(value: u64, low: u32, high: u32) -> Result<u32, Wrong> {
    match u32::try_from(value) {
        Ok(size) if (low..=high).contains(&size) => Ok(size),
        _ => Err(format!("takes a whole number from {low} to {high}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_a_range() {
        assert_eq!((edge(16), edge(15).is_ok()), (Ok(16), false));
        assert_eq!((edge(16_384), edge(16_385).is_ok()), (Ok(16_384), false));
        assert!(edge(u64::MAX).is_err());
        assert_eq!((page_height(256), page_height(9).is_ok()), (Ok(256), false));
        assert_eq!(wait(0), Ok(Duration::ZERO));
        assert!(wait(60_001).is_err());
        assert_eq!(timeout(1.5), Ok(Duration::from_millis(1500)));
        assert_eq!(idle(0.5), Ok(Duration::from_secs(30)));
        for wrong in [0.0, -1.0, -0.0, f64::NAN, f64::INFINITY, 1e9] {
            assert!(scale(wrong).is_err(), "{wrong}");
            assert!(timeout(wrong).is_err(), "{wrong}");
            assert!(idle(wrong).is_err(), "{wrong}");
        }
    }
}
