//! Process-global stealth flag, read by subsystems that share no handle.
//!
//! When on, NOVA operates quietly during authorized assessment work: scans use
//! slow/low-noise timing, web tools send a common-browser User-Agent, and the
//! agent's own audit log and session history are not written to disk. Seeded
//! from `[hacker] stealth` at startup; flipped live by `/stealth` and the web
//! Settings toggle.

use std::sync::atomic::{AtomicBool, Ordering};

static STEALTH: AtomicBool = AtomicBool::new(false);

/// Turns stealth mode on or off process-wide.
pub fn set(on: bool) {
    STEALTH.store(on, Ordering::Relaxed);
}

/// Whether stealth mode is currently on.
pub fn on() -> bool {
    STEALTH.load(Ordering::Relaxed)
}

/// Common-browser User-Agent sent by the web tools while stealth is on, so
/// requests do not advertise NOVA by name.
pub const STEALTH_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
