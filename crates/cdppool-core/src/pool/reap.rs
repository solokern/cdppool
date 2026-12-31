//! Ends browsers whose daemon was killed.

#![forbid(unsafe_code)]

use super::state::State;
use crate::{Error, Result, browser, sys, sys::Identity};
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

const GRACE: Duration = Duration::from_secs(3);

/// Ends every browser that uses the profile of this pool, and removes the profile. Returns how many
/// processes there were.
///
/// Only call this with the lock of the daemon in hand: then there is no daemon, and no process that
/// it finds has an owner.
pub(super) fn reap(state: &State) -> Result<usize> {
    state.retract();
    let profile = state.profile();
    let orphans = find(&profile)?;
    if !orphans.is_empty() {
        end(&profile)?;
    }
    state.remove_profile()?;
    Ok(orphans.len())
}

fn find(profile: &Path) -> Result<Vec<Identity>> {
    browser::belonging_to(profile).map_err(Error::io("cannot list the processes"))
}

fn end(profile: &Path) -> Result<()> {
    for signal in [sys::TERM, sys::KILL] {
        // Listed again each time, because a browser that ends may still start helpers.
        for orphan in find(profile)? {
            orphan.signal(signal);
        }
        let start = Instant::now();
        while start.elapsed() < GRACE {
            if find(profile)?.is_empty() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
    let left = find(profile)?.len();
    Err(Error::browser(format!(
        "{left} browser processes do not end"
    )))
}
