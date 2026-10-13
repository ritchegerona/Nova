//! In-process control surface for the NOVAVPN and NOVATOR modules.
//!
//! The modules themselves are self-contained libraries; this module is the
//! thin supervisor that lets the running application (and the agent) start,
//! stop and inspect them:
//!
//! - [`vpn`] owns one [`VpnEngine`] at a time, keeps its run loop alive and
//!   reports peer state.
//! - [`tor`] owns one managed `tor` daemon and reports bootstrap progress.
//!
//! Both are feature-gated (`vpn`, `tor`). When a feature is off the functions
//! stay callable and return a clear "not compiled in" error, so call sites
//! never need their own `cfg` branches.
//!
//! Every operation that touches the network runs off the UI thread: the
//! caller either awaits [`vpn::start`] / [`tor::start`] inside a task or uses
//! the blocking wrappers, which drive the same futures on a runtime handle.

#[cfg(feature = "tor")]
pub mod tor;
#[cfg(feature = "vpn")]
pub mod vpn;

/// Message shown when a module is not part of this build.
pub const NOT_COMPILED: &str =
    "this build has no privacy modules - rebuild with `cargo build --release --features \"vpn,tor\"`";

/// Whether an outbound tunnel (VPN or Tor) is currently up. Used by stealth
/// mode to refuse outbound assessment traffic that would otherwise leak the
/// operator's real address. Only compiled when a privacy module is present;
/// callers that need the stock-build behaviour branch on the same `cfg`.
#[cfg(any(feature = "vpn", feature = "tor"))]
pub fn tunnel_active() -> bool {
    #[cfg(feature = "tor")]
    {
        if tor::status().running {
            return true;
        }
    }
    #[cfg(feature = "vpn")]
    {
        // vpn::status is async; check it only when a runtime handle is current
        // (best-effort from the blocking pool, matching the _blocking helpers).
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            if handle.block_on(vpn::status()).running {
                return true;
            }
        }
    }
    false
}
